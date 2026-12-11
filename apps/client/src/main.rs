mod config;
mod media;
mod outbox;

use config::ClientConfig;
use firstfm_core::tracker::ScrobbleTracker;
use sqlx::SqlitePool;
use std::{env, time::Duration};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt, EnvFilter};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    dotenvy::dotenv().ok();

    tracing_subscriber::registry()
        .with(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "firstfm_client=info".into()),
        )
        .with(tracing_subscriber::fmt::layer())
        .init();

    let cfg = ClientConfig::from_env(None, None)?;
    let pool = outbox::init_outbox(&cfg.outbox_path).await?;
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(8))
        .build()?;

    // Optional one-shot mode: `firstfm-client sync` flushes queued scrobbles and exits.
    if env::args().nth(1).as_deref() == Some("sync") {
        flush_outbox(&pool, &http, &cfg).await;
        pool.close().await;
        return Ok(());
    }

    tracing::info!(
        source = %cfg.source_name,
        hub = %cfg.hub_url,
        poll_ms = cfg.poll_interval_ms,
        "Starting FirstFM desktop media capture"
    );

    run_capture_loop(&pool, &http, &cfg).await;

    pool.close().await;
    tracing::info!("FirstFM client stopped cleanly");
    Ok(())
}

/// Polls OS media sessions on an interval, tracks scrobble thresholds, and syncs queued plays.
async fn run_capture_loop(pool: &SqlitePool, http: &reqwest::Client, cfg: &ClientConfig) {
    let mut tracker = ScrobbleTracker::new(&cfg.source_name);
    let mut last_seen: Option<(String, String, bool)> = None;

    let mut poll_ticker = tokio::time::interval(Duration::from_millis(cfg.poll_interval_ms));
    let mut sync_ticker = tokio::time::interval(Duration::from_secs(15));

    // Flush any leftover offline scrobbles immediately on startup.
    flush_outbox(pool, http, cfg).await;

    loop {
        tokio::select! {
            _ = poll_ticker.tick() => {
                let current = media::poll_now_playing().await;
                log_state_change(&current, &mut last_seen);

                if let Some(scrobble) = tracker.update(current) {
                    tracing::info!(
                        artist = %scrobble.artist,
                        track = %scrobble.track,
                        "Scrobble threshold reached"
                    );

                    if let Err(e) = outbox::enqueue_scrobble(pool, &scrobble).await {
                        tracing::error!("Failed writing scrobble to local outbox: {e}");
                    } else {
                        flush_outbox(pool, http, cfg).await;
                    }
                }
            }

            _ = sync_ticker.tick() => {
                if outbox::pending_count(pool).await.unwrap_or(0) > 0 {
                    flush_outbox(pool, http, cfg).await;
                }
            }

            _ = tokio::signal::ctrl_c() => {
                tracing::info!("Shutdown signal received");
                break;
            }
        }
    }
}

/// Logs transitions between playing, paused, and stopped tracks without spamming every poll tick.
fn log_state_change(
    current: &Option<firstfm_core::tracker::NowPlayingInput>,
    last_seen: &mut Option<(String, String, bool)>,
) {
    let summary = current
        .as_ref()
        .map(|np| (np.artist.clone(), np.track.clone(), np.is_playing));

    if summary != *last_seen {
        match &summary {
            Some((artist, track, true)) => {
                tracing::info!("Now playing: {artist} — {track}");
            }
            Some((artist, track, false)) => {
                tracing::debug!("Paused: {artist} — {track}");
            }
            None => {
                tracing::debug!("Playback stopped");
            }
        }
        *last_seen = summary;
    }
}

/// Attempts to upload all pending local outbox scrobbles to the hub and logs the outcome.
async fn flush_outbox(pool: &SqlitePool, http: &reqwest::Client, cfg: &ClientConfig) {
    match outbox::sync_to_hub(pool, http, cfg).await {
        Ok(res) if res.accepted > 0 => {
            tracing::info!("Synced {} new scrobble(s) to hub", res.accepted);
        }
        Ok(_) => {}
        Err(err) => {
            let pending = outbox::pending_count(pool).await.unwrap_or(0);
            tracing::warn!("Sync deferred ({pending} queued in outbox): {err}");
        }
    }
}
