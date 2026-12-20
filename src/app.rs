//! Configuration (from the same environment variables the Elixir app read)
//! and the shared state every handler gets.

use crate::{analytics::Analytics, db::Db, games, presence::Presence, sea, util::Signer};
use std::sync::{Arc, Mutex};

fn env(key: &str) -> Option<String> {
    std::env::var(key).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

#[derive(Clone, Debug)]
pub struct Config {
    pub database_path: String,
    pub analytics_db_path: String,
    /// The Elixir app's DuckDB file, imported once (see import.rs).
    pub duckdb_source: String,
    pub duckdb_bin: String,
    pub port: String,
    /// `https://danbruder.com`: canonical URLs, feeds, digest links.
    pub site_url: String,
    pub secret_key_base: String,
    pub admin_password: Option<String>,
    pub mcp_api_token: Option<String>,
    pub resend_api_key: Option<String>,
    pub resend_from: Option<String>,
    pub digest_to: Option<String>,
    pub secure_cookies: bool,
    /// Set on the shadow copy so search engines never index it.
    pub noindex: bool,
}

impl Config {
    pub fn from_env() -> anyhow::Result<Config> {
        let database_path = env("DATABASE_PATH").unwrap_or_else(|| "data/app.db".into());
        let dir = std::path::Path::new(&database_path).parent().map(|p| p.display().to_string()).unwrap_or_default();
        let sibling = |name: &str| if dir.is_empty() { name.to_string() } else { format!("{dir}/{name}") };
        let host = env("PHX_HOST").unwrap_or_else(|| "localhost:4000".into());
        let scheme = env("SITE_SCHEME").unwrap_or_else(|| "https".into());
        let secret_key_base = env("SECRET_KEY_BASE").ok_or_else(|| anyhow::anyhow!("SECRET_KEY_BASE is missing"))?;
        anyhow::ensure!(secret_key_base.len() >= 32, "SECRET_KEY_BASE must be at least 32 characters");
        Ok(Config {
            analytics_db_path: env("ANALYTICS_DB_PATH").unwrap_or_else(|| sibling("analytics.db")),
            duckdb_source: env("ANALYTICS_PATH").unwrap_or_else(|| sibling("analytics.duckdb")),
            duckdb_bin: env("DUCKDB_BIN").unwrap_or_else(|| "duckdb".into()),
            database_path,
            port: env("PORT").unwrap_or_else(|| "4000".into()),
            secure_cookies: scheme == "https",
            site_url: format!("{scheme}://{host}"),
            secret_key_base,
            admin_password: env("ADMIN_PASSWORD"),
            mcp_api_token: env("MCP_API_TOKEN"),
            resend_api_key: env("RESEND_API_KEY"),
            resend_from: env("RESEND_FROM_EMAIL"),
            digest_to: env("KUDOS_DIGEST_TO_EMAIL").or_else(|| Some("danbruder@hey.com".into())),
            noindex: env("ROBOTS_NOINDEX").is_some_and(|v| v == "1" || v == "true"),
        })
    }

    #[cfg(test)]
    pub fn test() -> Config {
        Config {
            database_path: String::new(),
            analytics_db_path: String::new(),
            duckdb_source: String::new(),
            duckdb_bin: "duckdb".into(),
            port: "0".into(),
            site_url: "https://danbruder.com".into(),
            secret_key_base: "test-secret-test-secret-test-secret".into(),
            admin_password: Some("pw".into()),
            mcp_api_token: Some("mcp-token".into()),
            resend_api_key: None,
            resend_from: None,
            digest_to: Some("me@example.com".into()),
            secure_cookies: true,
            noindex: false,
        }
    }
}

#[derive(Clone)]
pub struct App {
    pub cfg: Arc<Config>,
    pub db: Db,
    pub analytics: Analytics,
    pub presence: Presence,
    pub signer: Signer,
    pub snake: games::snake::Snake,
    pub sand: games::sand::Sand,
    pub sea: sea::Sea,
    /// Why the DuckDB import failed on this start, if it did.
    pub import_error: Arc<Mutex<Option<String>>>,
}

impl App {
    pub fn new(cfg: Config, db: Db, analytics: Analytics) -> App {
        let presence = Presence::default();
        App {
            signer: Signer::new(&cfg.secret_key_base),
            cfg: Arc::new(cfg),
            db,
            analytics,
            sea: sea::Sea::new(presence.clone()),
            presence,
            snake: games::snake::Snake::start(),
            sand: games::sand::Sand::start(),
            import_error: Arc::default(),
        }
    }

    #[cfg(test)]
    pub fn test() -> App {
        use crate::db::{ANALYTICS_MIGRATIONS, APP_MIGRATIONS};
        let (analytics, _task) = Analytics::start(Db::temp(ANALYTICS_MIGRATIONS));
        App::new(Config::test(), Db::temp(APP_MIGRATIONS), analytics)
    }
}
