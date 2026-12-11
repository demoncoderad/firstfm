use std::env;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct Config {
    pub host: String,
    pub port: u16,
    pub database_path: PathBuf,
    pub owner_username: String,
    pub owner_token: String,
}

impl Config {
    pub fn from_env(db_override: Option<PathBuf>) -> Result<Self, String> {
        let host = env::var("FIRSTFM_HOST").unwrap_or_else(|_| "0.0.0.0".to_string());

        let port = env::var("FIRSTFM_PORT")
            .unwrap_or_else(|_| "3000".to_string())
            .parse::<u16>()
            .map_err(|e| format!("Invalid FIRSTFM_PORT: {e}"))?;

        let database_path = db_override
            .or_else(|| {
                env::var("FIRSTFM_DB_PATH")
                    .ok()
                    .filter(|p| !p.trim().is_empty())
                    .map(PathBuf::from)
            })
            .unwrap_or_else(|| PathBuf::from("firstfm.db"));

        let owner_username =
            env::var("FIRSTFM_OWNER_USER").unwrap_or_else(|_| "minley".to_string());

        let owner_token = env::var("FIRSTFM_OWNER_TOKEN")
            .map_err(|_| "FIRSTFM_OWNER_TOKEN must be set in .env or environment")?;

        Ok(Self {
            host,
            port,
            database_path,
            owner_username,
            owner_token,
        })
    }
}
