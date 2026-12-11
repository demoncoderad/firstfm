use crate::models::Scrobble;
use chrono::Utc;
use uuid::Uuid;

const MIN_SCROBBLE_DURATION_MS: u64 = 30_000;
const MAX_SCROBBLE_THRESHOLD_MS: u64 = 240_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NowPlayingInput {
    pub track: String,
    pub artist: String,
    pub album: Option<String>,
    pub duration_ms: Option<u64>,
    pub is_playing: bool,
}

#[derive(Debug, Clone)]
struct ActiveSession {
    track: String,
    artist: String,
    album: Option<String>,
    duration_ms: Option<u64>,
    started_at: i64,
    accumulated_ms: u64,
    last_tick_ms: i64,
    is_playing: bool,
    scrobbled: bool,
}

/// Pure-Rust state machine implementing Last.fm scrobble thresholds:
/// track >= 30s, played for at least min(duration / 2, 4 minutes).
pub struct ScrobbleTracker {
    source: String,
    active: Option<ActiveSession>,
}

impl ScrobbleTracker {
    pub fn new(source: impl Into<String>) -> Self {
        Self {
            source: source.into(),
            active: None,
        }
    }

    pub fn update(&mut self, input: Option<NowPlayingInput>) -> Option<Scrobble> {
        self.update_at(input, Utc::now().timestamp_millis())
    }

    pub(crate) fn update_at(
        &mut self,
        input: Option<NowPlayingInput>,
        now_ms: i64,
    ) -> Option<Scrobble> {
        let Some(next) = input else {
            self.active = None;
            return None;
        };

        let track_trimmed = next.track.trim();
        let artist_trimmed = next.artist.trim();
        if track_trimmed.is_empty() || artist_trimmed.is_empty() {
            self.active = None;
            return None;
        }

        let same_track = self.active.as_ref().is_some_and(|cur| {
            cur.track.eq_ignore_ascii_case(track_trimmed)
                && cur.artist.eq_ignore_ascii_case(artist_trimmed)
        });

        if !same_track {
            self.active = Some(ActiveSession {
                track: track_trimmed.to_string(),
                artist: artist_trimmed.to_string(),
                album: next
                    .album
                    .map(|a| a.trim().to_string())
                    .filter(|a| !a.is_empty()),
                duration_ms: next.duration_ms,
                started_at: now_ms / 1000,
                accumulated_ms: 0,
                last_tick_ms: now_ms,
                is_playing: next.is_playing,
                scrobbled: false,
            });
            return None;
        }

        let session = self.active.as_mut()?;

        if session.duration_ms.is_none() {
            session.duration_ms = next.duration_ms;
        }

        if session.is_playing {
            let delta = (now_ms - session.last_tick_ms).max(0) as u64;
            session.accumulated_ms = session.accumulated_ms.saturating_add(delta);
        }
        session.last_tick_ms = now_ms;
        session.is_playing = next.is_playing;

        if session.scrobbled {
            return None;
        }

        let duration = session.duration_ms.unwrap_or(180_000);
        if duration < MIN_SCROBBLE_DURATION_MS {
            return None;
        }

        let threshold = (duration / 2).min(MAX_SCROBBLE_THRESHOLD_MS);
        if session.accumulated_ms >= threshold {
            session.scrobbled = true;
            return Some(Scrobble {
                id: Uuid::now_v7(),
                track: session.track.clone(),
                artist: session.artist.clone(),
                album: session.album.clone(),
                duration_ms: session.duration_ms.map(|d| d as i64),
                played_at: session.started_at,
                source: self.source.clone(),
            });
        }

        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_input(track: &str, duration_ms: u64, is_playing: bool) -> NowPlayingInput {
        NowPlayingInput {
            track: track.to_string(),
            artist: "LCD Soundsystem".to_string(),
            album: Some("Sound of Silver".to_string()),
            duration_ms: Some(duration_ms),
            is_playing,
        }
    }

    #[test]
    fn ignores_tracks_under_30_seconds() {
        let mut tracker = ScrobbleTracker::new("test");

        assert!(tracker
            .update_at(Some(sample_input("Short Interlude", 25_000, true)), 0)
            .is_none());
        assert!(tracker
            .update_at(Some(sample_input("Short Interlude", 25_000, true)), 20_000)
            .is_none());
        assert!(tracker
            .update_at(Some(sample_input("Short Interlude", 25_000, true)), 25_000)
            .is_none());
    }

    #[test]
    fn does_not_count_paused_time_and_scrobbles_after_resume() {
        let mut tracker = ScrobbleTracker::new("test");
        // 200s track -> requires 100s (100_000 ms) of active playback
        let duration = 200_000;

        // Start playing at t = 0s
        assert!(tracker
            .update_at(Some(sample_input("North American Scum", duration, true)), 0)
            .is_none());

        // Play for 60s, then pause at t = 60s
        assert!(tracker
            .update_at(
                Some(sample_input("North American Scum", duration, false)),
                60_000
            )
            .is_none());

        // Stay paused for 9 minutes (540s), resume at t = 600s -> must NOT scrobble yet
        assert!(tracker
            .update_at(
                Some(sample_input("North American Scum", duration, true)),
                600_000
            )
            .is_none());

        // Play 40s more (60s + 40s = 100s active) -> scrobbles at t = 640s
        let scrobble = tracker
            .update_at(
                Some(sample_input("North American Scum", duration, true)),
                640_000,
            )
            .expect("should scrobble once active playback reaches 100s");

        assert_eq!(scrobble.track, "North American Scum");
        assert_eq!(scrobble.played_at, 0);

        // Further ticks on the same listen must not double-scrobble
        assert!(tracker
            .update_at(
                Some(sample_input("North American Scum", duration, true)),
                650_000
            )
            .is_none());
    }

    #[test]
    fn caps_threshold_at_four_minutes_for_long_tracks() {
        let mut tracker = ScrobbleTracker::new("test");
        // 12-minute track (720s): half would be 6m, so threshold caps at 4m (240_000 ms)
        let duration = 720_000;

        assert!(tracker
            .update_at(Some(sample_input("45:33", duration, true)), 0)
            .is_none());

        // 1 second before the 4-minute mark
        assert!(tracker
            .update_at(Some(sample_input("45:33", duration, true)), 239_000)
            .is_none());

        // Exactly at 4 minutes (240_000 ms)
        let scrobble = tracker
            .update_at(Some(sample_input("45:33", duration, true)), 240_000)
            .expect("should scrobble at the 4-minute cap");

        assert_eq!(scrobble.track, "45:33");
    }
}
