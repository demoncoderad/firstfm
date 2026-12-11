CREATE TABLE IF NOT EXISTS users (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    username TEXT UNIQUE NOT NULL,
    api_token TEXT UNIQUE NOT NULL,
    is_public INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL DEFAULT (unixepoch())
);

CREATE TABLE IF NOT EXISTS artists (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    name_normalized TEXT UNIQUE NOT NULL
);

CREATE TABLE IF NOT EXISTS albums (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    name_normalized TEXT NOT NULL,
    artist_id INTEGER NOT NULL REFERENCES artists(id) ON DELETE CASCADE,
    UNIQUE(artist_id, name_normalized)
);

CREATE TABLE IF NOT EXISTS tracks (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    name_normalized TEXT NOT NULL,
    artist_id INTEGER NOT NULL REFERENCES artists(id) ON DELETE CASCADE,
    album_id INTEGER REFERENCES albums(id) ON DELETE SET NULL,
    duration_ms INTEGER
);

-- Prevents duplicate tracks while treating NULL album_id safely as 0
CREATE UNIQUE INDEX IF NOT EXISTS idx_tracks_unique
    ON tracks(artist_id, COALESCE(album_id, 0), name_normalized);

-- Speeds up fallback lookups when a client sends a track with no album tag
CREATE INDEX IF NOT EXISTS idx_tracks_artist_norm
    ON tracks(artist_id, name_normalized);

CREATE TABLE IF NOT EXISTS scrobbles (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    scrobble_id TEXT UNIQUE NOT NULL,
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
    played_at INTEGER NOT NULL,
    source TEXT NOT NULL,
    synced_at INTEGER NOT NULL DEFAULT (unixepoch())
);

-- Pre-sorts user history chronologically for feeds and time-windowed charts
CREATE INDEX IF NOT EXISTS idx_scrobbles_user_played
    ON scrobbles(user_id, played_at DESC);

-- Covering index so COUNT(*) aggregations never scan the full table
CREATE INDEX IF NOT EXISTS idx_scrobbles_user_track
    ON scrobbles(user_id, track_id);
