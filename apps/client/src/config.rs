use std::env;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct ClientConfig {
    pub hub_url: String,
    pub api_token: String,
    pub outbox_path: PathBuf,
    pub poll_interval_ms: u64,
    pub source_name: String,
}

impl ClientConfig {
    /// Loads client settings from CLI flags and `.env` / environment variables.
    pub fn from_env(
        hub_override: Option<String>,
        outbox_override: Option<PathBuf>,
    ) -> Result<Self, String> {
        let hub_url = hub_override
            .or_else(|| {
                env::var("FIRSTFM_HUB_URL")
                    .ok()
                    .filter(|s| !s.trim().is_empty())
            })
            .unwrap_or_else(|| "http://127.0.0.1:3000".to_string())
            .trim_end_matches('/')
            .to_string();

        let api_token = env::var("FIRSTFM_API_TOKEN")
            .or_else(|_| env::var("FIRSTFM_OWNER_TOKEN"))
            .map_err(|_| "Set FIRSTFM_API_TOKEN (or FIRSTFM_OWNER_TOKEN) in .env or environment")?;

        let outbox_path = outbox_override
            .or_else(|| {
                env::var("FIRSTFM_OUTBOX_PATH")
                    .ok()
                    .filter(|p| !p.trim().is_empty())
                    .map(PathBuf::from)
            })
            .unwrap_or_else(|| PathBuf::from("firstfm-outbox.db"));

        let poll_interval_ms = env::var("FIRSTFM_POLL_MS")
            .unwrap_or_else(|_| "2000".to_string())
            .parse::<u64>()
            .map_err(|e| format!("Invalid FIRSTFM_POLL_MS: {e}"))?
            .max(500);

        let default_source = if cfg!(target_os = "windows") {
            "windows-smtc"
        } else {
            "linux-mpris"
        };
        let source_name = env::var("FIRSTFM_SOURCE").unwrap_or_else(|_| default_source.to_string());

        Ok(Self {
            hub_url,
            api_token,
            outbox_path,
            poll_interval_ms,
            source_name,
        })
    }
}
