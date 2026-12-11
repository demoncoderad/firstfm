use crate::config::Config;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions};
use std::fs;
use std::time::Duration;

pub async fn init_db(cfg: &Config) -> Result<SqlitePool, Box<dyn std::error::Error>> {
    if let Some(parent) = cfg.database_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    let options = SqliteConnectOptions::new()
        .filename(&cfg.database_path)
        .create_if_missing(true)
        .foreign_keys(true)
        .journal_mode(SqliteJournalMode::Truncate)
        .busy_timeout(Duration::from_secs(5));

    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(options)
        .await?;

    sqlx::migrate!("./migrations").run(&pool).await?;

    sqlx::query(
        r#"
        INSERT INTO users (username, api_token, is_public)
        VALUES (?, ?, 0)
        ON CONFLICT(username) DO UPDATE SET api_token = excluded.api_token
        "#,
    )
    .bind(&cfg.owner_username)
    .bind(&cfg.owner_token)
    .execute(&pool)
    .await?;

    // Repair any legacy scrobbles stored in milliseconds instead of Unix seconds
    sqlx::query("UPDATE scrobbles SET played_at = played_at / 1000 WHERE played_at >= 10000000000")
        .execute(&pool)
        .await?;

    Ok(pool)
}
