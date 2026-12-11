use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(
    name = "firstfm-hub",
    version,
    about = "Self-hosted cross-platform music scrobble hub"
)]
pub struct Cli {
    /// Path to the SQLite database file (overrides FIRSTFM_DB_PATH)
    #[arg(long, global = true, value_name = "PATH")]
    pub db: Option<PathBuf>,

    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Start the HTTP scrobble & stats server (default if no subcommand is given)
    Serve {
        /// Override listening port (overrides FIRSTFM_PORT)
        #[arg(long)]
        port: Option<u16>,
    },

    /// Print top artists, top tracks, and recent scrobbles in the terminal
    Stats {
        /// Username to inspect (defaults to FIRSTFM_OWNER_USER)
        #[arg(long)]
        user: Option<String>,

        /// Time window: 7day, 1month, 3month, 6month, 12month, or overall
        #[arg(long, default_value = "overall")]
        period: String,

        /// Number of items to show per section
        #[arg(long, default_value_t = 10)]
        limit: i64,
    },

    /// Manage hub users and API tokens
    User {
        #[command(subcommand)]
        action: UserCommand,
    },
}

#[derive(Debug, Subcommand)]
pub enum UserCommand {
    /// Create a new user or rotate an existing user's API token
    Add {
        /// Username to create or update
        username: String,

        /// Custom API token (auto-generates a UUIDv7 token if omitted)
        #[arg(long)]
        token: Option<String>,

        /// Allow public unauthenticated profile access
        #[arg(long, default_value_t = false)]
        public: bool,
    },

    /// List all registered users
    List,
}
