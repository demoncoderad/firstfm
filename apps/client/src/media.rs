use firstfm_core::tracker::NowPlayingInput;

/// Polls the active OS media session asynchronously without blocking Tokio worker threads.
pub async fn poll_now_playing() -> Option<NowPlayingInput> {
    tokio::task::spawn_blocking(poll_now_playing_sync)
        .await
        .ok()
        .flatten()
}

/// Reads the current track metadata and playback state from MPRIS on Linux (CachyOS).
#[cfg(target_os = "linux")]
fn poll_now_playing_sync() -> Option<NowPlayingInput> {
    use mpris::{PlaybackStatus, PlayerFinder};

    let finder = PlayerFinder::new().ok()?;
    let players = finder.iter_players().ok()?;

    let mut chosen = None;
    for player_res in players {
        let Ok(player) = player_res else { continue };
        let Ok(status) = player.get_playback_status() else {
            continue;
        };
        if status == PlaybackStatus::Stopped {
            continue;
        }
        let is_playing = status == PlaybackStatus::Playing;
        chosen = Some((player, is_playing));
        if is_playing {
            break;
        }
    }

    let (player, is_playing) = chosen?;
    let meta = player.get_metadata().ok()?;

    let track = meta.title()?.trim().to_string();
    let artist = meta
        .artists()?
        .into_iter()
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .collect::<Vec<_>>()
        .join(", ");

    if track.is_empty() || artist.is_empty() {
        return None;
    }

    let album = meta
        .album_name()
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .map(ToOwned::to_owned);

    let duration_ms = meta.length().map(|d| d.as_millis() as u64);

    Some(NowPlayingInput {
        track,
        artist,
        album,
        duration_ms,
        is_playing,
    })
}

/// Reads the current track metadata and playback state from Windows SMTC.
#[cfg(target_os = "windows")]
fn poll_now_playing_sync() -> Option<NowPlayingInput> {
    use windows::Media::Control::{
        GlobalSystemMediaTransportControlsSessionManager,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus,
    };

    let manager = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
        .ok()?
        .get()
        .ok()?;
    let session = manager.GetCurrentSession().ok()?;

    let playback = session.GetPlaybackInfo().ok()?;
    let status = playback.PlaybackStatus().ok()?;
    let is_playing = match status {
        GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing => true,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus::Paused => false,
        _ => return None,
    };

    let props = session.TryGetMediaPropertiesAsync().ok()?.get().ok()?;
    let track = props.Title().ok()?.to_string().trim().to_string();
    let artist = props.Artist().ok()?.to_string().trim().to_string();
    if track.is_empty() || artist.is_empty() {
        return None;
    }

    let album_raw = props.AlbumTitle().ok().map(|s| s.to_string()).unwrap_or_default();
    let album = if album_raw.trim().is_empty() {
        None
    } else {
        Some(album_raw.trim().to_string())
    };

    let duration_ms = session
        .GetTimelineProperties()
        .ok()
        .and_then(|t| t.EndTime().ok())
        .and_then(|ts| (ts.Duration > 0).then_some((ts.Duration / 10_000) as u64));

    Some(NowPlayingInput {
        track,
        artist,
        album,
        duration_ms,
        is_playing,
    })
}

/// Fallback stub for unsupported operating systems.
#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn poll_now_playing_sync() -> Option<NowPlayingInput> {
    None
}
