use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// A single completed listen captured on any client before hub normalization.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Scrobble {
    pub id: Uuid,
    pub track: String,
    pub artist: String,
    pub album: Option<String>,
    pub duration_ms: Option<i64>,
    pub played_at: i64,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Artist {
    pub id: i64,
    pub name: String,
    pub play_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Album {
    pub id: i64,
    pub name: String,
    pub artist_id: i64,
    pub play_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Track {
    pub id: i64,
    pub name: String,
    pub artist_id: i64,
    pub album_id: Option<i64>,
    pub duration_ms: Option<i64>,
    pub play_count: i64,
}

/// A persisted play record in a user's history, linked to entities by ID.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScrobbleEntry {
    pub id: i64,
    pub scrobble_id: Uuid,
    pub track_id: i64,
    pub artist_id: i64,
    pub album_id: Option<i64>,
    pub played_at: i64,
    pub source: String,
}

/// Self-contained payload returned by hub endpoints so clients resolve IDs in one request.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HubView {
    pub entries: Vec<ScrobbleEntry>,
    pub artists: Vec<Artist>,
    pub albums: Vec<Album>,
    pub tracks: Vec<Track>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncBatchRequest {
    pub scrobbles: Vec<Scrobble>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncBatchResponse {
    pub accepted: usize,
    pub duplicates: usize,
    pub accepted_ids: Vec<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackDetail {
    pub track: Track,
    pub artist: Artist,
    pub album: Option<Album>,
    pub total_plays: i64,
    pub period_plays: i64,
    pub first_played_at: Option<i64>,
    pub last_played_at: Option<i64>,
    pub recent_plays: Vec<ScrobbleEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArtistDetail {
    pub artist: Artist,
    pub total_plays: i64,
    pub period_plays: i64,
    pub first_played_at: Option<i64>,
    pub last_played_at: Option<i64>,
    pub top_tracks: Vec<Track>,
    pub top_albums: Vec<Album>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlbumDetail {
    pub album: Album,
    pub artist: Artist,
    pub total_plays: i64,
    pub period_plays: i64,
    pub first_played_at: Option<i64>,
    pub last_played_at: Option<i64>,
    pub tracks: Vec<Track>,
}
