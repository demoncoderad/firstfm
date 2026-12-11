use crate::{
    auth::{self, AuthUser},
    repo::{self, EntityLookup, ScrobbleFilter, TimeRange},
};
use axum::{
    extract::{Extension, Query, State},
    http::{header, HeaderMap, StatusCode},
    middleware,
    response::{Html, IntoResponse},
    routing::{get, post},
    Json, Router,
};
use firstfm_core::models::{
    Album, AlbumDetail, Artist, ArtistDetail, HubView, Scrobble, SyncBatchRequest,
    SyncBatchResponse, Track, TrackDetail,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::SqlitePool;
use std::time::{SystemTime, UNIX_EPOCH};
use tower_http::{cors::CorsLayer, trace::TraceLayer};
use uuid::Uuid;

pub fn build_router(pool: SqlitePool) -> Router {
    let protected_api = Router::new()
        .route("/sync", post(sync_batch))
        .route("/scrobbles/recent", get(recent_scrobbles))
        .route("/stats/artists", get(top_artists))
        .route("/stats/albums", get(top_albums))
        .route("/stats/tracks", get(top_tracks))
        .route("/track", get(track_detail))
        .route("/artist", get(artist_detail))
        .route("/album", get(album_detail))
        .route_layer(middleware::from_fn_with_state(
            pool.clone(),
            auth::require_auth,
        ));

    Router::new()
        .route("/", get(web_index))
        .route("/explore", get(web_explore))
        .route("/manifest.webmanifest", get(web_manifest))
        .route("/health", get(health))
        .route("/webhook/webscrobbler", post(webscrobbler_webhook))
        .route("/1/submit-listens", post(listenbrainz_submit))
        .route("/1/validate-token", get(listenbrainz_validate_token))
        .nest("/api", protected_api)
        .layer(CorsLayer::permissive())
        .layer(TraceLayer::new_for_http())
        .with_state(pool)
}

async fn health() -> Json<Value> {
    Json(json!({ "status": "ok" }))
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Resolves Last.fm-style `period` (`7day`, `1month`, `3month`, `6month`, `12month`, `overall`)
/// and/or explicit `from` & `to` Unix timestamps.
pub fn resolve_time_range(
    period: Option<&str>,
    from: Option<i64>,
    to: Option<i64>,
) -> Result<TimeRange, StatusCode> {
    let period_from = match period.map(str::trim).filter(|p| !p.is_empty()) {
        None => None,
        Some(p) if p.eq_ignore_ascii_case("overall") => None,
        Some(p) if p.eq_ignore_ascii_case("7day") => Some(now_unix_secs() - 7 * 86_400),
        Some(p) if p.eq_ignore_ascii_case("1month") => Some(now_unix_secs() - 30 * 86_400),
        Some(p) if p.eq_ignore_ascii_case("3month") => Some(now_unix_secs() - 90 * 86_400),
        Some(p) if p.eq_ignore_ascii_case("6month") => Some(now_unix_secs() - 180 * 86_400),
        Some(p) if p.eq_ignore_ascii_case("12month") => Some(now_unix_secs() - 365 * 86_400),
        Some(_) => return Err(StatusCode::BAD_REQUEST),
    };

    let resolved_from = from.or(period_from);
    if let (Some(f), Some(t)) = (resolved_from, to) {
        if f > t {
            return Err(StatusCode::BAD_REQUEST);
        }
    }

    Ok(TimeRange {
        from: resolved_from,
        to,
    })
}

#[derive(Deserialize)]
struct RecentQuery {
    limit: Option<i64>,
    period: Option<String>,
    from: Option<i64>,
    to: Option<i64>,
    artist_id: Option<i64>,
    album_id: Option<i64>,
    track_id: Option<i64>,
}

#[derive(Deserialize)]
struct StatsQuery {
    limit: Option<i64>,
    period: Option<String>,
    from: Option<i64>,
    to: Option<i64>,
    artist_id: Option<i64>,
    album_id: Option<i64>,
}

#[derive(Deserialize)]
struct EntityQuery {
    id: Option<i64>,
    name: Option<String>,
    artist: Option<String>,
    period: Option<String>,
    from: Option<i64>,
    to: Option<i64>,
    limit: Option<i64>,
}

impl EntityQuery {
    fn into_lookup(
        self,
    ) -> Result<
        (
            EntityLookup,
            Option<String>,
            Option<i64>,
            Option<i64>,
            Option<i64>,
        ),
        StatusCode,
    > {
        let lookup = if let Some(id) = self.id {
            EntityLookup::ById(id)
        } else if let Some(name) = self
            .name
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty())
        {
            EntityLookup::ByName {
                name,
                artist: self.artist,
            }
        } else {
            return Err(StatusCode::BAD_REQUEST);
        };
        Ok((lookup, self.period, self.from, self.to, self.limit))
    }
}

async fn sync_batch(
    State(pool): State<SqlitePool>,
    Extension(user): Extension<AuthUser>,
    Json(payload): Json<SyncBatchRequest>,
) -> Result<Json<SyncBatchResponse>, StatusCode> {
    let res = repo::ingest_batch(&pool, user.id, &payload.scrobbles)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(res))
}

async fn recent_scrobbles(
    State(pool): State<SqlitePool>,
    Extension(user): Extension<AuthUser>,
    Query(q): Query<RecentQuery>,
) -> Result<Json<HubView>, StatusCode> {
    let range = resolve_time_range(q.period.as_deref(), q.from, q.to)?;
    let limit = q.limit.unwrap_or(25).clamp(1, 200);
    let filter = ScrobbleFilter {
        range,
        artist_id: q.artist_id,
        album_id: q.album_id,
        track_id: q.track_id,
    };

    let view = repo::get_recent_view(&pool, user.id, filter, limit)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(view))
}

async fn top_artists(
    State(pool): State<SqlitePool>,
    Extension(user): Extension<AuthUser>,
    Query(q): Query<StatsQuery>,
) -> Result<Json<Vec<Artist>>, StatusCode> {
    let range = resolve_time_range(q.period.as_deref(), q.from, q.to)?;
    let limit = q.limit.unwrap_or(10).clamp(1, 100);
    let rows = repo::get_top_artists(&pool, user.id, range, limit)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(rows))
}

async fn top_albums(
    State(pool): State<SqlitePool>,
    Extension(user): Extension<AuthUser>,
    Query(q): Query<StatsQuery>,
) -> Result<Json<Vec<Album>>, StatusCode> {
    let range = resolve_time_range(q.period.as_deref(), q.from, q.to)?;
    let limit = q.limit.unwrap_or(10).clamp(1, 100);
    let rows = repo::get_top_albums(&pool, user.id, range, q.artist_id, limit)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(rows))
}

async fn top_tracks(
    State(pool): State<SqlitePool>,
    Extension(user): Extension<AuthUser>,
    Query(q): Query<StatsQuery>,
) -> Result<Json<Vec<Track>>, StatusCode> {
    let range = resolve_time_range(q.period.as_deref(), q.from, q.to)?;
    let limit = q.limit.unwrap_or(10).clamp(1, 100);
    let rows = repo::get_top_tracks(&pool, user.id, range, q.artist_id, q.album_id, limit)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(rows))
}

async fn track_detail(
    State(pool): State<SqlitePool>,
    Extension(user): Extension<AuthUser>,
    Query(q): Query<EntityQuery>,
) -> Result<Json<TrackDetail>, StatusCode> {
    let (lookup, period, from, to, limit) = q.into_lookup()?;
    let range = resolve_time_range(period.as_deref(), from, to)?;
    let limit = limit.unwrap_or(15).clamp(1, 100);

    repo::get_track_detail(&pool, user.id, lookup, range, limit)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .map(Json)
        .ok_or(StatusCode::NOT_FOUND)
}

async fn artist_detail(
    State(pool): State<SqlitePool>,
    Extension(user): Extension<AuthUser>,
    Query(q): Query<EntityQuery>,
) -> Result<Json<ArtistDetail>, StatusCode> {
    let (lookup, period, from, to, limit) = q.into_lookup()?;
    let range = resolve_time_range(period.as_deref(), from, to)?;
    let limit = limit.unwrap_or(10).clamp(1, 100);

    repo::get_artist_detail(&pool, user.id, lookup, range, limit)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .map(Json)
        .ok_or(StatusCode::NOT_FOUND)
}

async fn album_detail(
    State(pool): State<SqlitePool>,
    Extension(user): Extension<AuthUser>,
    Query(q): Query<EntityQuery>,
) -> Result<Json<AlbumDetail>, StatusCode> {
    let (lookup, period, from, to, _) = q.into_lookup()?;
    let range = resolve_time_range(period.as_deref(), from, to)?;

    repo::get_album_detail(&pool, user.id, lookup, range)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .map(Json)
        .ok_or(StatusCode::NOT_FOUND)
}

// --- Direct Scrobbler Integrations (Web Scrobbler & Pano Scrobbler) ---

#[derive(Deserialize)]
struct TokenQuery {
    token: Option<String>,
}

#[derive(Deserialize)]
struct WebScrobblerPayload {
    #[serde(rename = "eventName")]
    event_name: String,
    time: Option<i64>,
    data: Option<WebScrobblerData>,
}

#[derive(Deserialize)]
struct WebScrobblerData {
    song: Option<WebScrobblerSong>,
}

#[derive(Deserialize)]
struct WebScrobblerSong {
    processed: Option<WebScrobblerFields>,
    parsed: Option<WebScrobblerFields>,
}

#[derive(Deserialize)]
struct WebScrobblerFields {
    track: Option<String>,
    artist: Option<String>,
    album: Option<String>,
    duration: Option<f64>,
}

/// Converts millisecond Unix timestamps into seconds while leaving second-precision values intact.
fn normalize_unix_secs(ts: i64) -> i64 {
    if ts.abs() >= 10_000_000_000 {
        ts / 1000
    } else {
        ts
    }
}

async fn webscrobbler_webhook(
    State(pool): State<SqlitePool>,
    Query(q): Query<TokenQuery>,
    headers: HeaderMap,
    Json(payload): Json<WebScrobblerPayload>,
) -> Result<Json<Value>, StatusCode> {
    let token = extract_token(&headers, q.token.as_deref()).ok_or(StatusCode::UNAUTHORIZED)?;
    let user_id = resolve_user_id(&pool, &token).await?;

    if payload.event_name != "scrobble" {
        return Ok(Json(json!({ "status": "ignored" })));
    }

    let song = payload
        .data
        .and_then(|d| d.song)
        .ok_or(StatusCode::BAD_REQUEST)?;
    let fields = song
        .processed
        .or(song.parsed)
        .ok_or(StatusCode::BAD_REQUEST)?;

    let track = fields.track.unwrap_or_default();
    let artist = fields.artist.unwrap_or_default();
    if track.trim().is_empty() || artist.trim().is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }

    let played_at = payload
        .time
        .map(normalize_unix_secs)
        .unwrap_or_else(now_unix_secs);

    let scrobble = Scrobble {
        id: deterministic_scrobble_id(user_id, played_at, &artist, &track),
        track,
        artist,
        album: fields.album.filter(|a| !a.trim().is_empty()),
        duration_ms: fields.duration.map(|s| (s * 1000.0) as i64),
        played_at,
        source: "webscrobbler".to_string(),
    };

    repo::ingest_batch(&pool, user_id, &[scrobble])
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    Ok(Json(json!({ "status": "ok" })))
}

#[derive(Deserialize)]
struct ListenBrainzPayload {
    listen_type: String,
    payload: Vec<ListenBrainzItem>,
}

#[derive(Deserialize)]
struct ListenBrainzItem {
    listened_at: Option<i64>,
    track_metadata: ListenBrainzMeta,
}

#[derive(Deserialize)]
struct ListenBrainzMeta {
    artist_name: String,
    track_name: String,
    release_name: Option<String>,
    additional_info: Option<ListenBrainzInfo>,
}

#[derive(Deserialize)]
struct ListenBrainzInfo {
    duration_ms: Option<i64>,
}

async fn listenbrainz_submit(
    State(pool): State<SqlitePool>,
    headers: HeaderMap,
    Json(body): Json<ListenBrainzPayload>,
) -> Result<Json<Value>, StatusCode> {
    let token = extract_token(&headers, None).ok_or(StatusCode::UNAUTHORIZED)?;
    let user_id = resolve_user_id(&pool, &token).await?;

    if body.listen_type == "playing_now" {
        return Ok(Json(json!({ "status": "ok" })));
    }

    let mut batch = Vec::with_capacity(body.payload.len());
    for item in body.payload {
        let Some(played_at) = item.listened_at.map(normalize_unix_secs) else {
            continue;
        };
        let meta = item.track_metadata;
        let id = deterministic_scrobble_id(user_id, played_at, &meta.artist_name, &meta.track_name);
        batch.push(Scrobble {
            id,
            track: meta.track_name,
            artist: meta.artist_name,
            album: meta.release_name.filter(|a| !a.trim().is_empty()),
            duration_ms: meta.additional_info.and_then(|i| i.duration_ms),
            played_at,
            source: "panoscrobbler".to_string(),
        });
    }

    repo::ingest_batch(&pool, user_id, &batch)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    Ok(Json(json!({ "status": "ok" })))
}

fn extract_token(headers: &HeaderMap, query_token: Option<&str>) -> Option<String> {
    if let Some(auth_val) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    {
        let trimmed = auth_val.trim();
        if let Some(tok) = trimmed
            .strip_prefix("Bearer ")
            .or_else(|| trimmed.strip_prefix("Token "))
        {
            let tok = tok.trim();
            if !tok.is_empty() {
                return Some(tok.to_string());
            }
        }
    }
    query_token
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(ToOwned::to_owned)
}

async fn resolve_user_id(pool: &SqlitePool, token: &str) -> Result<i64, StatusCode> {
    sqlx::query_scalar::<_, i64>("SELECT id FROM users WHERE api_token = ?")
        .bind(token)
        .fetch_optional(pool)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::UNAUTHORIZED)
}

fn deterministic_scrobble_id(user_id: i64, played_at: i64, artist: &str, track: &str) -> Uuid {
    const OFFSET_BASIS: u128 = 0x6c62272e07bb0142_62b821756295c58d;
    const PRIME: u128 = 0x0000000001000000_000000000000013b;

    let mut hash = OFFSET_BASIS;
    for byte in user_id.to_le_bytes() {
        hash = (hash ^ byte as u128).wrapping_mul(PRIME);
    }
    for byte in played_at.to_le_bytes() {
        hash = (hash ^ byte as u128).wrapping_mul(PRIME);
    }
    for b in artist.trim().to_lowercase().as_bytes() {
        hash = (hash ^ *b as u128).wrapping_mul(PRIME);
    }
    hash = (hash ^ 0xff).wrapping_mul(PRIME);
    for b in track.trim().to_lowercase().as_bytes() {
        hash = (hash ^ *b as u128).wrapping_mul(PRIME);
    }
    Uuid::from_bytes(hash.to_be_bytes())
}

/// Serves the embedded single-page FirstFM web dashboard and PWA interface.
async fn web_index() -> Html<&'static str> {
    Html(include_str!("../web/index.html"))
}

/// Serves the Progressive Web App manifest so desktop and mobile browsers can install the UI.
async fn web_manifest() -> impl IntoResponse {
    let manifest = json!({
        "name": "FirstFM",
        "short_name": "FirstFM",
        "start_url": "/",
        "display": "standalone",
        "background_color": "#0d0f14",
        "theme_color": "#e11d48",
        "icons": []
    })
    .to_string();

    (
        [(header::CONTENT_TYPE, "application/manifest+json")],
        manifest,
    )
}

/// Validates a ListenBrainz-compatible API token for Pano Scrobbler and Web Scrobbler.
async fn listenbrainz_validate_token(
    State(pool): State<SqlitePool>,
    headers: HeaderMap,
) -> Result<Json<Value>, StatusCode> {
    let token = extract_token(&headers, None).ok_or(StatusCode::UNAUTHORIZED)?;
    let username =
        sqlx::query_scalar::<_, String>("SELECT username FROM users WHERE api_token = ?")
            .bind(&token)
            .fetch_optional(&pool)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
            .ok_or(StatusCode::UNAUTHORIZED)?;

    Ok(Json(json!({
        "code": 200,
        "message": "Token valid.",
        "valid": true,
        "user_name": username
    })))
}

/// Serves the embedded Statsguru-style stats explorer and filter builder page.
async fn web_explore() -> Html<&'static str> {
    Html(include_str!("../web/explore.html"))
}
