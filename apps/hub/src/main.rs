mod auth;
mod cli;
mod config;
mod db;
mod repo;
mod routes;

use clap::Parser;
use cli::{Cli, Command, UserCommand};
use config::Config;
use std::collections::HashMap;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt, EnvFilter};
use uuid::Uuid;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    dotenvy::dotenv().ok();

    tracing_subscriber::registry()
        .with(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "firstfm_hub=info,tower_http=info".into()),
        )
        .with(tracing_subscriber::fmt::layer())
        .init();

    let cli = Cli::parse();
    let mut cfg = Config::from_env(cli.db)?;
    let pool = db::init_db(&cfg).await?;

    match cli.command.unwrap_or(Command::Serve { port: None }) {
        Command::Serve { port } => {
            if let Some(p) = port {
                cfg.port = p;
            }

            let addr = format!("{}:{}", cfg.host, cfg.port);
            let listener = tokio::net::TcpListener::bind(&addr).await?;
            let app = routes::build_router(pool.clone());

            tracing::info!("Database ready at {}", cfg.database_path.display());
            tracing::info!("Listening on http://{addr}");
            tracing::info!(
                "Endpoints: POST /api/sync | POST /webhook/webscrobbler | POST /1/submit-listens"
            );

            axum::serve(listener, app)
                .with_graceful_shutdown(shutdown_signal())
                .await?;

            tracing::info!("Shutting down, closing SQLite pool...");
            pool.close().await;
        }

        Command::Stats {
            user,
            period,
            limit,
        } => {
            let username = user.as_deref().unwrap_or(&cfg.owner_username);
            let user_id = sqlx::query_scalar::<_, i64>("SELECT id FROM users WHERE username = ?")
                .bind(username)
                .fetch_optional(&pool)
                .await?
                .ok_or_else(|| format!("User '{username}' not found"))?;

            let limit = limit.clamp(1, 100);
            let range = routes::resolve_time_range(Some(&period), None, None).map_err(|_| {
                    format!("Invalid period '{period}'. Use: 7day, 1month, 3month, 6month, 12month, overall")
                })?;
            let filter = repo::ScrobbleFilter {
                range,
                ..Default::default()
            };
            let artists = repo::get_top_artists(&pool, user_id, range, limit).await?;
            let tracks = repo::get_top_tracks(&pool, user_id, range, None, None, limit).await?;
            let recent = repo::get_recent_view(&pool, user_id, filter, limit).await?;

            println!(
                "=== Stats for {username} ({}) ===",
                cfg.database_path.display()
            );

            println!("\nTop Artists:");
            if artists.is_empty() {
                println!("  (no scrobbles yet)");
            } else {
                for (i, a) in artists.iter().enumerate() {
                    println!("  {:>2}. {} ({} plays)", i + 1, a.name, a.play_count);
                }
            }

            println!("\nTop Tracks:");
            if tracks.is_empty() {
                println!("  (no scrobbles yet)");
            } else {
                for (i, t) in tracks.iter().enumerate() {
                    println!("  {:>2}. {} ({} plays)", i + 1, t.name, t.play_count);
                }
            }

            let artist_map: HashMap<i64, &str> = recent
                .artists
                .iter()
                .map(|a| (a.id, a.name.as_str()))
                .collect();
            let track_map: HashMap<i64, &str> = recent
                .tracks
                .iter()
                .map(|t| (t.id, t.name.as_str()))
                .collect();

            println!("\nRecent Scrobbles:");
            if recent.entries.is_empty() {
                println!("  (no scrobbles yet)");
            } else {
                for entry in &recent.entries {
                    let artist_name = artist_map
                        .get(&entry.artist_id)
                        .copied()
                        .unwrap_or("Unknown");
                    let track_name = track_map.get(&entry.track_id).copied().unwrap_or("Unknown");
                    println!(
                        "  - {} — {} [via {}]",
                        artist_name, track_name, entry.source
                    );
                }
            }

            pool.close().await;
        }

        Command::User { action } => match action {
            UserCommand::Add {
                username,
                token,
                public,
            } => {
                let api_token = token.unwrap_or_else(|| Uuid::now_v7().to_string());
                let is_public: i64 = if public { 1 } else { 0 };

                sqlx::query(
                    r#"
                    INSERT INTO users (username, api_token, is_public)
                    VALUES (?, ?, ?)
                    ON CONFLICT(username) DO UPDATE SET
                        api_token = excluded.api_token,
                        is_public = excluded.is_public
                    "#,
                )
                .bind(&username)
                .bind(&api_token)
                .bind(is_public)
                .execute(&pool)
                .await?;

                println!("Saved user '{username}'");
                println!("API Token: {api_token}");
                pool.close().await;
            }

            UserCommand::List => {
                let rows = sqlx::query_as::<_, (i64, String, i64)>(
                    "SELECT id, username, is_public FROM users ORDER BY id ASC",
                )
                .fetch_all(&pool)
                .await?;

                for (id, username, is_public) in rows {
                    let visibility = if is_public == 1 { "public" } else { "private" };
                    println!("#{id}: {username} ({visibility})");
                }
                pool.close().await;
            }
        },
    }

    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c()
            .await
            .expect("failed to install Ctrl+C handler");
    };

    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("failed to install SIGTERM handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
