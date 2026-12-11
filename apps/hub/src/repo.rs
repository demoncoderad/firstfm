use firstfm_core::models::{
    Album, AlbumDetail, Artist, ArtistDetail, HubView, Scrobble, ScrobbleEntry, SyncBatchResponse,
    Track, TrackDetail,
};
use sqlx::{FromRow, QueryBuilder, Sqlite, SqlitePool};
use std::collections::HashSet;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, Default)]
pub struct TimeRange {
    pub from: Option<i64>,
    pub to: Option<i64>,
}

impl TimeRange {
    pub fn _is_bounded(&self) -> bool {
        self.from.is_some() || self.to.is_some()
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ScrobbleFilter {
    pub range: TimeRange,
    pub artist_id: Option<i64>,
    pub album_id: Option<i64>,
    pub track_id: Option<i64>,
}

#[derive(Debug, Clone)]
pub enum EntityLookup {
    ById(i64),
    ByName {
        name: String,
        artist: Option<String>,
    },
}

/// Converts millisecond Unix timestamps into seconds while leaving second-precision values intact.
fn normalize_unix_secs(ts: i64) -> i64 {
    if ts.abs() >= 10_000_000_000 {
        ts / 1000
    } else {
        ts
    }
}

fn normalize(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

pub async fn ingest_batch(
    pool: &SqlitePool,
    user_id: i64,
    scrobbles: &[Scrobble],
) -> Result<SyncBatchResponse, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let mut accepted_ids = Vec::new();
    let mut duplicates: usize = 0;

    for sc in scrobbles {
        let track_name = sc.track.trim();
        let artist_name = sc.artist.trim();
        if track_name.is_empty() || artist_name.is_empty() {
            continue;
        }

        let artist_norm = normalize(artist_name);
        let artist_id: i64 = sqlx::query_scalar(
            r#"
            INSERT INTO artists (name, name_normalized)
            VALUES (?, ?)
            ON CONFLICT(name_normalized) DO UPDATE SET name = artists.name
            RETURNING id
            "#,
        )
        .bind(artist_name)
        .bind(&artist_norm)
        .fetch_one(&mut *tx)
        .await?;

        let album_id: Option<i64> = match sc.album.as_deref().map(str::trim) {
            Some(album_name) if !album_name.is_empty() => {
                let album_norm = normalize(album_name);
                let id: i64 = sqlx::query_scalar(
                    r#"
                    INSERT INTO albums (name, name_normalized, artist_id)
                    VALUES (?, ?, ?)
                    ON CONFLICT(artist_id, name_normalized) DO UPDATE SET name = albums.name
                    RETURNING id
                    "#,
                )
                .bind(album_name)
                .bind(&album_norm)
                .bind(artist_id)
                .fetch_one(&mut *tx)
                .await?;
                Some(id)
            }
            _ => None,
        };

        let track_norm = normalize(track_name);
        let track_id = resolve_track(
            &mut tx,
            track_name,
            &track_norm,
            artist_id,
            album_id,
            sc.duration_ms,
        )
        .await?;

        let res = sqlx::query(
            r#"
            INSERT INTO scrobbles (scrobble_id, user_id, track_id, played_at, source)
            VALUES (?, ?, ?, ?, ?)
            ON CONFLICT(scrobble_id) DO NOTHING
            "#,
        )
        .bind(sc.id.to_string())
        .bind(user_id)
        .bind(track_id)
        .bind(normalize_unix_secs(sc.played_at))
        .bind(&sc.source)
        .execute(&mut *tx)
        .await?;

        if res.rows_affected() == 1 {
            accepted_ids.push(sc.id);
        } else {
            duplicates += 1;
        }
    }

    tx.commit().await?;

    Ok(SyncBatchResponse {
        accepted: accepted_ids.len(),
        duplicates,
        accepted_ids,
    })
}

async fn resolve_track(
    tx: &mut sqlx::Transaction<'_, Sqlite>,
    track_name: &str,
    track_norm: &str,
    artist_id: i64,
    album_id: Option<i64>,
    duration_ms: Option<i64>,
) -> Result<i64, sqlx::Error> {
    if let Some(aid) = album_id {
        if let Some(id) = sqlx::query_scalar::<_, i64>(
            "SELECT id FROM tracks WHERE artist_id = ? AND album_id = ? AND name_normalized = ?",
        )
        .bind(artist_id)
        .bind(aid)
        .bind(track_norm)
        .fetch_optional(&mut **tx)
        .await?
        {
            return Ok(id);
        }

        if let Some(loose_id) = sqlx::query_scalar::<_, i64>(
            "SELECT id FROM tracks WHERE artist_id = ? AND album_id IS NULL AND name_normalized = ?",
        )
        .bind(artist_id)
        .bind(track_norm)
        .fetch_optional(&mut **tx)
        .await?
        {
            sqlx::query(
                "UPDATE tracks SET album_id = ?, duration_ms = COALESCE(duration_ms, ?) WHERE id = ?",
            )
            .bind(aid)
            .bind(duration_ms)
            .bind(loose_id)
            .execute(&mut **tx)
            .await?;
            return Ok(loose_id);
        }

        sqlx::query_scalar(
            r#"
            INSERT INTO tracks (name, name_normalized, artist_id, album_id, duration_ms)
            VALUES (?, ?, ?, ?, ?)
            RETURNING id
            "#,
        )
        .bind(track_name)
        .bind(track_norm)
        .bind(artist_id)
        .bind(aid)
        .bind(duration_ms)
        .fetch_one(&mut **tx)
        .await
    } else {
        if let Some(existing_id) = sqlx::query_scalar::<_, i64>(
            r#"
            SELECT id FROM tracks
            WHERE artist_id = ? AND name_normalized = ?
            ORDER BY album_id IS NULL ASC, id ASC
            LIMIT 1
            "#,
        )
        .bind(artist_id)
        .bind(track_norm)
        .fetch_optional(&mut **tx)
        .await?
        {
            return Ok(existing_id);
        }

        sqlx::query_scalar(
            r#"
            INSERT INTO tracks (name, name_normalized, artist_id, album_id, duration_ms)
            VALUES (?, ?, ?, NULL, ?)
            RETURNING id
            "#,
        )
        .bind(track_name)
        .bind(track_norm)
        .bind(artist_id)
        .bind(duration_ms)
        .fetch_one(&mut **tx)
        .await
    }
}

#[derive(FromRow)]
struct EntryRow {
    id: i64,
    scrobble_id: String,
    track_id: i64,
    artist_id: i64,
    album_id: Option<i64>,
    played_at: i64,
    source: String,
}

#[derive(FromRow)]
struct ArtistRow {
    id: i64,
    name: String,
    play_count: i64,
}

#[derive(FromRow)]
struct AlbumRow {
    id: i64,
    name: String,
    artist_id: i64,
    play_count: i64,
}

#[derive(FromRow)]
struct TrackRow {
    id: i64,
    name: String,
    artist_id: i64,
    album_id: Option<i64>,
    duration_ms: Option<i64>,
    play_count: i64,
}

fn push_time_bounds<'a>(qb: &mut QueryBuilder<'a, Sqlite>, range: TimeRange) {
    if let Some(from) = range.from {
        qb.push(" AND s.played_at >= ");
        qb.push_bind(from);
    }
    if let Some(to) = range.to {
        qb.push(" AND s.played_at <= ");
        qb.push_bind(to);
    }
}

pub async fn get_recent_view(
    pool: &SqlitePool,
    user_id: i64,
    filter: ScrobbleFilter,
    limit: i64,
) -> Result<HubView, sqlx::Error> {
    let entries = fetch_entries(pool, user_id, filter, limit).await?;

    let mut track_ids = HashSet::new();
    let mut artist_ids = HashSet::new();
    let mut album_ids = HashSet::new();

    for e in &entries {
        track_ids.insert(e.track_id);
        artist_ids.insert(e.artist_id);
        if let Some(aid) = e.album_id {
            album_ids.insert(aid);
        }
    }

    let artists = fetch_artists_by_ids(pool, user_id, &artist_ids).await?;
    let albums = fetch_albums_by_ids(pool, user_id, &album_ids).await?;
    let tracks = fetch_tracks_by_ids(pool, user_id, &track_ids).await?;

    Ok(HubView {
        entries,
        artists,
        albums,
        tracks,
    })
}

async fn fetch_entries(
    pool: &SqlitePool,
    user_id: i64,
    filter: ScrobbleFilter,
    limit: i64,
) -> Result<Vec<ScrobbleEntry>, sqlx::Error> {
    let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new(
        "SELECT s.id, s.scrobble_id, s.track_id, t.artist_id, t.album_id, s.played_at, s.source \
         FROM scrobbles s \
         JOIN tracks t ON t.id = s.track_id \
         WHERE s.user_id = ",
    );
    qb.push_bind(user_id);
    push_time_bounds(&mut qb, filter.range);

    if let Some(artist_id) = filter.artist_id {
        qb.push(" AND t.artist_id = ");
        qb.push_bind(artist_id);
    }
    if let Some(album_id) = filter.album_id {
        qb.push(" AND t.album_id = ");
        qb.push_bind(album_id);
    }
    if let Some(track_id) = filter.track_id {
        qb.push(" AND s.track_id = ");
        qb.push_bind(track_id);
    }

    qb.push(" ORDER BY s.played_at DESC LIMIT ");
    qb.push_bind(limit);

    let rows = qb.build_query_as::<EntryRow>().fetch_all(pool).await?;
    let mut entries = Vec::with_capacity(rows.len());
    for r in rows {
        let scrobble_id =
            Uuid::parse_str(&r.scrobble_id).map_err(|e| sqlx::Error::Decode(Box::new(e)))?;
        entries.push(ScrobbleEntry {
            id: r.id,
            scrobble_id,
            track_id: r.track_id,
            artist_id: r.artist_id,
            album_id: r.album_id,
            played_at: r.played_at,
            source: r.source,
        });
    }
    Ok(entries)
}

async fn fetch_artists_by_ids(
    pool: &SqlitePool,
    user_id: i64,
    ids: &HashSet<i64>,
) -> Result<Vec<Artist>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new(
        "SELECT ar.id, ar.name, COUNT(s.id) AS play_count \
         FROM artists ar \
         LEFT JOIN tracks t ON t.artist_id = ar.id \
         LEFT JOIN scrobbles s ON s.track_id = t.id AND s.user_id = ",
    );
    qb.push_bind(user_id);
    qb.push(" WHERE ar.id IN (");
    let mut sep = qb.separated(", ");
    for id in ids {
        sep.push_bind(*id);
    }
    sep.push_unseparated(") GROUP BY ar.id, ar.name");

    let rows = qb.build_query_as::<ArtistRow>().fetch_all(pool).await?;
    Ok(rows
        .into_iter()
        .map(|r| Artist {
            id: r.id,
            name: r.name,
            play_count: r.play_count,
        })
        .collect())
}

async fn fetch_albums_by_ids(
    pool: &SqlitePool,
    user_id: i64,
    ids: &HashSet<i64>,
) -> Result<Vec<Album>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new(
        "SELECT al.id, al.name, al.artist_id, COUNT(s.id) AS play_count \
         FROM albums al \
         LEFT JOIN tracks t ON t.album_id = al.id \
         LEFT JOIN scrobbles s ON s.track_id = t.id AND s.user_id = ",
    );
    qb.push_bind(user_id);
    qb.push(" WHERE al.id IN (");
    let mut sep = qb.separated(", ");
    for id in ids {
        sep.push_bind(*id);
    }
    sep.push_unseparated(") GROUP BY al.id, al.name, al.artist_id");

    let rows = qb.build_query_as::<AlbumRow>().fetch_all(pool).await?;
    Ok(rows
        .into_iter()
        .map(|r| Album {
            id: r.id,
            name: r.name,
            artist_id: r.artist_id,
            play_count: r.play_count,
        })
        .collect())
}

async fn fetch_tracks_by_ids(
    pool: &SqlitePool,
    user_id: i64,
    ids: &HashSet<i64>,
) -> Result<Vec<Track>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new(
        "SELECT t.id, t.name, t.artist_id, t.album_id, t.duration_ms, COUNT(s.id) AS play_count \
         FROM tracks t \
         LEFT JOIN scrobbles s ON s.track_id = t.id AND s.user_id = ",
    );
    qb.push_bind(user_id);
    qb.push(" WHERE t.id IN (");
    let mut sep = qb.separated(", ");
    for id in ids {
        sep.push_bind(*id);
    }
    sep.push_unseparated(") GROUP BY t.id, t.name, t.artist_id, t.album_id, t.duration_ms");

    let rows = qb.build_query_as::<TrackRow>().fetch_all(pool).await?;
    Ok(rows
        .into_iter()
        .map(|r| Track {
            id: r.id,
            name: r.name,
            artist_id: r.artist_id,
            album_id: r.album_id,
            duration_ms: r.duration_ms,
            play_count: r.play_count,
        })
        .collect())
}

pub async fn get_top_artists(
    pool: &SqlitePool,
    user_id: i64,
    range: TimeRange,
    limit: i64,
) -> Result<Vec<Artist>, sqlx::Error> {
    let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new(
        "SELECT ar.id, ar.name, COUNT(s.id) AS play_count \
         FROM scrobbles s \
         JOIN tracks t ON t.id = s.track_id \
         JOIN artists ar ON ar.id = t.artist_id \
         WHERE s.user_id = ",
    );
    qb.push_bind(user_id);
    push_time_bounds(&mut qb, range);
    qb.push(" GROUP BY ar.id, ar.name ORDER BY play_count DESC LIMIT ");
    qb.push_bind(limit);

    let rows = qb.build_query_as::<ArtistRow>().fetch_all(pool).await?;
    Ok(rows
        .into_iter()
        .map(|r| Artist {
            id: r.id,
            name: r.name,
            play_count: r.play_count,
        })
        .collect())
}

pub async fn get_top_albums(
    pool: &SqlitePool,
    user_id: i64,
    range: TimeRange,
    artist_id: Option<i64>,
    limit: i64,
) -> Result<Vec<Album>, sqlx::Error> {
    let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new(
        "SELECT al.id, al.name, al.artist_id, COUNT(s.id) AS play_count \
         FROM scrobbles s \
         JOIN tracks t ON t.id = s.track_id \
         JOIN albums al ON al.id = t.album_id \
         WHERE s.user_id = ",
    );
    qb.push_bind(user_id);
    push_time_bounds(&mut qb, range);
    if let Some(aid) = artist_id {
        qb.push(" AND al.artist_id = ");
        qb.push_bind(aid);
    }
    qb.push(" GROUP BY al.id, al.name, al.artist_id ORDER BY play_count DESC LIMIT ");
    qb.push_bind(limit);

    let rows = qb.build_query_as::<AlbumRow>().fetch_all(pool).await?;
    Ok(rows
        .into_iter()
        .map(|r| Album {
            id: r.id,
            name: r.name,
            artist_id: r.artist_id,
            play_count: r.play_count,
        })
        .collect())
}

pub async fn get_top_tracks(
    pool: &SqlitePool,
    user_id: i64,
    range: TimeRange,
    artist_id: Option<i64>,
    album_id: Option<i64>,
    limit: i64,
) -> Result<Vec<Track>, sqlx::Error> {
    let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new(
        "SELECT t.id, t.name, t.artist_id, t.album_id, t.duration_ms, COUNT(s.id) AS play_count \
         FROM scrobbles s \
         JOIN tracks t ON t.id = s.track_id \
         WHERE s.user_id = ",
    );
    qb.push_bind(user_id);
    push_time_bounds(&mut qb, range);
    if let Some(aid) = artist_id {
        qb.push(" AND t.artist_id = ");
        qb.push_bind(aid);
    }
    if let Some(alid) = album_id {
        qb.push(" AND t.album_id = ");
        qb.push_bind(alid);
    }
    qb.push(
        " GROUP BY t.id, t.name, t.artist_id, t.album_id, t.duration_ms \
          ORDER BY play_count DESC LIMIT ",
    );
    qb.push_bind(limit);

    let rows = qb.build_query_as::<TrackRow>().fetch_all(pool).await?;
    Ok(rows
        .into_iter()
        .map(|r| Track {
            id: r.id,
            name: r.name,
            artist_id: r.artist_id,
            album_id: r.album_id,
            duration_ms: r.duration_ms,
            play_count: r.play_count,
        })
        .collect())
}

/// Fetches all-time play count alongside period-bounded plays and first/last timestamps for a track.
async fn fetch_track_stats(
    pool: &SqlitePool,
    user_id: i64,
    track_id: i64,
    range: TimeRange,
) -> Result<(i64, i64, Option<i64>, Option<i64>), sqlx::Error> {
    let total_plays = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(id) FROM scrobbles WHERE user_id = ? AND track_id = ?",
    )
    .bind(user_id)
    .bind(track_id)
    .fetch_one(pool)
    .await?;

    let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new(
        "SELECT COUNT(s.id), MIN(s.played_at), MAX(s.played_at) \
         FROM scrobbles s WHERE s.user_id = ",
    );
    qb.push_bind(user_id);
    qb.push(" AND s.track_id = ");
    qb.push_bind(track_id);
    push_time_bounds(&mut qb, range);

    let (period_plays, first_played_at, last_played_at) = qb
        .build_query_as::<(i64, Option<i64>, Option<i64>)>()
        .fetch_one(pool)
        .await?;

    Ok((total_plays, period_plays, first_played_at, last_played_at))
}

/// Fetches all-time play count alongside period-bounded plays and first/last timestamps for an artist.
async fn fetch_artist_stats(
    pool: &SqlitePool,
    user_id: i64,
    artist_id: i64,
    range: TimeRange,
) -> Result<(i64, i64, Option<i64>, Option<i64>), sqlx::Error> {
    let total_plays = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(s.id) FROM scrobbles s \
         JOIN tracks t ON t.id = s.track_id \
         WHERE s.user_id = ? AND t.artist_id = ?",
    )
    .bind(user_id)
    .bind(artist_id)
    .fetch_one(pool)
    .await?;

    let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new(
        "SELECT COUNT(s.id), MIN(s.played_at), MAX(s.played_at) \
         FROM scrobbles s JOIN tracks t ON t.id = s.track_id \
         WHERE s.user_id = ",
    );
    qb.push_bind(user_id);
    qb.push(" AND t.artist_id = ");
    qb.push_bind(artist_id);
    push_time_bounds(&mut qb, range);

    let (period_plays, first_played_at, last_played_at) = qb
        .build_query_as::<(i64, Option<i64>, Option<i64>)>()
        .fetch_one(pool)
        .await?;

    Ok((total_plays, period_plays, first_played_at, last_played_at))
}

/// Fetches all-time play count alongside period-bounded plays and first/last timestamps for an album.
async fn fetch_album_stats(
    pool: &SqlitePool,
    user_id: i64,
    album_id: i64,
    range: TimeRange,
) -> Result<(i64, i64, Option<i64>, Option<i64>), sqlx::Error> {
    let total_plays = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(s.id) FROM scrobbles s \
         JOIN tracks t ON t.id = s.track_id \
         WHERE s.user_id = ? AND t.album_id = ?",
    )
    .bind(user_id)
    .bind(album_id)
    .fetch_one(pool)
    .await?;

    let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new(
        "SELECT COUNT(s.id), MIN(s.played_at), MAX(s.played_at) \
         FROM scrobbles s JOIN tracks t ON t.id = s.track_id \
         WHERE s.user_id = ",
    );
    qb.push_bind(user_id);
    qb.push(" AND t.album_id = ");
    qb.push_bind(album_id);
    push_time_bounds(&mut qb, range);

    let (period_plays, first_played_at, last_played_at) = qb
        .build_query_as::<(i64, Option<i64>, Option<i64>)>()
        .fetch_one(pool)
        .await?;

    Ok((total_plays, period_plays, first_played_at, last_played_at))
}

// --- Entity-Specific Detail Queries (track.getInfo / artist.getInfo / album.getInfo) ---

pub async fn get_track_detail(
    pool: &SqlitePool,
    user_id: i64,
    lookup: EntityLookup,
    range: TimeRange,
    recent_limit: i64,
) -> Result<Option<TrackDetail>, sqlx::Error> {
    let track_id = match lookup {
        EntityLookup::ById(id) => {
            sqlx::query_scalar::<_, i64>("SELECT id FROM tracks WHERE id = ?")
                .bind(id)
                .fetch_optional(pool)
                .await?
        }
        EntityLookup::ByName { name, artist } => {
            let track_norm = normalize(&name);
            match artist.as_deref().map(str::trim).filter(|a| !a.is_empty()) {
                Some(artist_name) => {
                    let artist_norm = normalize(artist_name);
                    sqlx::query_scalar::<_, i64>(
                        r#"
                        SELECT t.id
                        FROM tracks t
                        JOIN artists ar ON ar.id = t.artist_id
                        LEFT JOIN scrobbles s ON s.track_id = t.id AND s.user_id = ?
                        WHERE ar.name_normalized = ? AND t.name_normalized = ?
                        GROUP BY t.id
                        ORDER BY COUNT(s.id) DESC, t.id ASC
                        LIMIT 1
                        "#,
                    )
                    .bind(user_id)
                    .bind(artist_norm)
                    .bind(track_norm)
                    .fetch_optional(pool)
                    .await?
                }
                None => {
                    sqlx::query_scalar::<_, i64>(
                        r#"
                        SELECT t.id
                        FROM tracks t
                        LEFT JOIN scrobbles s ON s.track_id = t.id AND s.user_id = ?
                        WHERE t.name_normalized = ?
                        GROUP BY t.id
                        ORDER BY COUNT(s.id) DESC, t.id ASC
                        LIMIT 1
                        "#,
                    )
                    .bind(user_id)
                    .bind(track_norm)
                    .fetch_optional(pool)
                    .await?
                }
            }
        }
    };

    let Some(track_id) = track_id else {
        return Ok(None);
    };

    let mut track_set = HashSet::new();
    track_set.insert(track_id);
    let Some(track) = fetch_tracks_by_ids(pool, user_id, &track_set)
        .await?
        .into_iter()
        .next()
    else {
        return Ok(None);
    };

    let mut artist_set = HashSet::new();
    artist_set.insert(track.artist_id);
    let artist = fetch_artists_by_ids(pool, user_id, &artist_set)
        .await?
        .into_iter()
        .next()
        .ok_or(sqlx::Error::RowNotFound)?;

    let album = if let Some(album_id) = track.album_id {
        let mut album_set = HashSet::new();
        album_set.insert(album_id);
        fetch_albums_by_ids(pool, user_id, &album_set)
            .await?
            .into_iter()
            .next()
    } else {
        None
    };

    let (total_plays, period_plays, first_played_at, last_played_at) =
        fetch_track_stats(pool, user_id, track_id, range).await?;

    let recent_plays = fetch_entries(
        pool,
        user_id,
        ScrobbleFilter {
            range,
            track_id: Some(track_id),
            ..Default::default()
        },
        recent_limit,
    )
    .await?;

    Ok(Some(TrackDetail {
        track,
        artist,
        album,
        total_plays,
        period_plays,
        first_played_at,
        last_played_at,
        recent_plays,
    }))
}

pub async fn get_artist_detail(
    pool: &SqlitePool,
    user_id: i64,
    lookup: EntityLookup,
    range: TimeRange,
    limit: i64,
) -> Result<Option<ArtistDetail>, sqlx::Error> {
    let artist_id = match lookup {
        EntityLookup::ById(id) => {
            sqlx::query_scalar::<_, i64>("SELECT id FROM artists WHERE id = ?")
                .bind(id)
                .fetch_optional(pool)
                .await?
        }
        EntityLookup::ByName { name, .. } => {
            let norm = normalize(&name);
            sqlx::query_scalar::<_, i64>("SELECT id FROM artists WHERE name_normalized = ?")
                .bind(norm)
                .fetch_optional(pool)
                .await?
        }
    };

    let Some(artist_id) = artist_id else {
        return Ok(None);
    };

    let mut artist_set = HashSet::new();
    artist_set.insert(artist_id);
    let Some(artist) = fetch_artists_by_ids(pool, user_id, &artist_set)
        .await?
        .into_iter()
        .next()
    else {
        return Ok(None);
    };

    let (total_plays, period_plays, first_played_at, last_played_at) =
        fetch_artist_stats(pool, user_id, artist_id, range).await?;

    let top_tracks = get_top_tracks(pool, user_id, range, Some(artist_id), None, limit).await?;
    let top_albums = get_top_albums(pool, user_id, range, Some(artist_id), limit).await?;

    Ok(Some(ArtistDetail {
        artist,
        total_plays,
        period_plays,
        first_played_at,
        last_played_at,
        top_tracks,
        top_albums,
    }))
}

pub async fn get_album_detail(
    pool: &SqlitePool,
    user_id: i64,
    lookup: EntityLookup,
    range: TimeRange,
) -> Result<Option<AlbumDetail>, sqlx::Error> {
    let album_id = match lookup {
        EntityLookup::ById(id) => {
            sqlx::query_scalar::<_, i64>("SELECT id FROM albums WHERE id = ?")
                .bind(id)
                .fetch_optional(pool)
                .await?
        }
        EntityLookup::ByName { name, artist } => {
            let album_norm = normalize(&name);
            match artist.as_deref().map(str::trim).filter(|a| !a.is_empty()) {
                Some(artist_name) => {
                    let artist_norm = normalize(artist_name);
                    sqlx::query_scalar::<_, i64>(
                        r#"
                        SELECT al.id
                        FROM albums al
                        JOIN artists ar ON ar.id = al.artist_id
                        WHERE ar.name_normalized = ? AND al.name_normalized = ?
                        LIMIT 1
                        "#,
                    )
                    .bind(artist_norm)
                    .bind(album_norm)
                    .fetch_optional(pool)
                    .await?
                }
                None => {
                    sqlx::query_scalar::<_, i64>(
                        r#"
                        SELECT al.id
                        FROM albums al
                        LEFT JOIN tracks t ON t.album_id = al.id
                        LEFT JOIN scrobbles s ON s.track_id = t.id AND s.user_id = ?
                        WHERE al.name_normalized = ?
                        GROUP BY al.id
                        ORDER BY COUNT(s.id) DESC, al.id ASC
                        LIMIT 1
                        "#,
                    )
                    .bind(user_id)
                    .bind(album_norm)
                    .fetch_optional(pool)
                    .await?
                }
            }
        }
    };

    let Some(album_id) = album_id else {
        return Ok(None);
    };

    let mut album_set = HashSet::new();
    album_set.insert(album_id);
    let Some(album) = fetch_albums_by_ids(pool, user_id, &album_set)
        .await?
        .into_iter()
        .next()
    else {
        return Ok(None);
    };

    let mut artist_set = HashSet::new();
    artist_set.insert(album.artist_id);
    let artist = fetch_artists_by_ids(pool, user_id, &artist_set)
        .await?
        .into_iter()
        .next()
        .ok_or(sqlx::Error::RowNotFound)?;

    let (total_plays, period_plays, first_played_at, last_played_at) =
        fetch_album_stats(pool, user_id, album_id, range).await?;

    let tracks = get_top_tracks(pool, user_id, range, None, Some(album_id), 200).await?;

    Ok(Some(AlbumDetail {
        album,
        artist,
        total_plays,
        period_plays,
        first_played_at,
        last_played_at,
        tracks,
    }))
}
