use crate::config::ClientConfig;
use firstfm_core::models::{Scrobble, SyncBatchRequest, SyncBatchResponse};
use sqlx::{
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions},
    FromRow, QueryBuilder, Sqlite,
};
use std::{fs, path::Path, time::Duration};
use uuid::Uuid;

#[derive(FromRow)]
struct OutboxRow {
    id: String,
    track: String,
    artist: String,
    album: Option<String>,
    duration_ms: Option<i64>,
    played_at: i64,
    source: String,
}

/// Opens or creates the local SQLite outbox database and initializes its schema.
pub async fn init_outbox(path: &Path) -> Result<SqlitePool, Box<dyn std::error::Error>> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    let options = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Truncate)
        .busy_timeout(Duration::from_secs(5));

    let pool = SqlitePoolOptions::new()
        .max_connections(3)
        .connect_with(options)
        .await?;

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS outbox (
            id TEXT PRIMARY KEY,
            track TEXT NOT NULL,
            artist TEXT NOT NULL,
            album TEXT,
            duration_ms INTEGER,
            played_at INTEGER NOT NULL,
            source TEXT NOT NULL,
            synced INTEGER NOT NULL DEFAULT 0
        )
        "#,
    )
    .execute(&pool)
    .await?;

    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_outbox_unsynced ON outbox(synced, played_at ASC)",
    )
    .execute(&pool)
    .await?;

    Ok(pool)
}

/// Saves a newly completed scrobble to the local outbox so it is never lost while offline.
pub async fn enqueue_scrobble(pool: &SqlitePool, sc: &Scrobble) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"
        INSERT OR IGNORE INTO outbox (id, track, artist, album, duration_ms, played_at, source, synced)
        VALUES (?, ?, ?, ?, ?, ?, ?, 0)
        "#,
    )
    .bind(sc.id.to_string())
    .bind(&sc.track)
    .bind(&sc.artist)
    .bind(&sc.album)
    .bind(sc.duration_ms)
    .bind(sc.played_at)
    .bind(&sc.source)
    .execute(pool)
    .await?;

    Ok(())
}

/// Returns the total number of unsynced scrobbles currently queued in the local outbox.
pub async fn pending_count(pool: &SqlitePool) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar::<_, i64>("SELECT COUNT(id) FROM outbox WHERE synced = 0")
        .fetch_one(pool)
        .await
}

/// Fetches up to `limit` oldest unsynced scrobbles in chronological order for syncing or QR export.
pub async fn fetch_unsynced(pool: &SqlitePool, limit: i64) -> Result<Vec<Scrobble>, sqlx::Error> {
    let rows = sqlx::query_as::<_, OutboxRow>(
        r#"
        SELECT id, track, artist, album, duration_ms, played_at, source
        FROM outbox
        WHERE synced = 0
        ORDER BY played_at ASC
        LIMIT ?
        "#,
    )
    .bind(limit)
    .fetch_all(pool)
    .await?;

    let mut scrobbles = Vec::with_capacity(rows.len());
    for r in rows {
        let id = Uuid::parse_str(&r.id).map_err(|e| sqlx::Error::Decode(Box::new(e)))?;
        scrobbles.push(Scrobble {
            id,
            track: r.track,
            artist: r.artist,
            album: r.album,
            duration_ms: r.duration_ms,
            played_at: r.played_at,
            source: r.source,
        });
    }
    Ok(scrobbles)
}

/// Marks the given scrobble UUIDs as synced after the hub confirms ingestion.
pub async fn mark_synced(pool: &SqlitePool, ids: &[Uuid]) -> Result<u64, sqlx::Error> {
    if ids.is_empty() {
        return Ok(0);
    }

    let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new("UPDATE outbox SET synced = 1 WHERE id IN (");
    let mut sep = qb.separated(", ");
    for id in ids {
        sep.push_bind(id.to_string());
    }
    sep.push_unseparated(")");

    let res = qb.build().execute(pool).await?;
    Ok(res.rows_affected())
}

/// Uploads all pending outbox scrobbles to the hub's `/api/sync` endpoint in batches of 100.
pub async fn sync_to_hub(
    pool: &SqlitePool,
    http: &reqwest::Client,
    cfg: &ClientConfig,
) -> Result<SyncBatchResponse, String> {
    let url = format!("{}/api/sync", cfg.hub_url);
    let mut total_accepted = 0usize;
    let mut total_duplicates = 0usize;
    let mut all_accepted_ids = Vec::new();

    loop {
        let batch = fetch_unsynced(pool, 100)
            .await
            .map_err(|e| format!("Failed reading local outbox: {e}"))?;

        if batch.is_empty() {
            break;
        }

        let batch_len = batch.len();
        let response = http
            .post(&url)
            .bearer_auth(&cfg.api_token)
            .json(&SyncBatchRequest { scrobbles: batch })
            .send()
            .await
            .map_err(|e| format!("Hub unreachable at {url}: {e}"))?;

        if !response.status().is_success() {
            return Err(format!("Hub returned HTTP {}", response.status()));
        }

        let body: SyncBatchResponse = response
            .json()
            .await
            .map_err(|e| format!("Invalid JSON response from hub: {e}"))?;

        mark_synced(pool, &body.accepted_ids)
            .await
            .map_err(|e| format!("Failed marking outbox rows synced: {e}"))?;

        total_accepted += body.accepted;
        total_duplicates += body.duplicates;
        all_accepted_ids.extend(body.accepted_ids);

        if batch_len < 100 {
            break;
        }
    }

    Ok(SyncBatchResponse {
        accepted: total_accepted,
        duplicates: total_duplicates,
        accepted_ids: all_accepted_ids,
    })
}
