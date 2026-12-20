//! SQLite, the same way jumpy and up do it: WAL, one writer connection and
//! a pool of read-only readers, versioned migrations run at start-up.
//!
//! Two files on the `/data` volume:
//!
//! * `app.db` is shared with the Elixir app this replaced. The `posts`
//!   table keeps Ecto's exact shape and value formats, and Ecto's own
//!   `schema_migrations` and `oban_jobs` tables are never touched, so the
//!   old image can be redeployed against the same file at any time. Our
//!   migrations are tracked in `_rust_migrations` (not `schema_migrations`,
//!   which is Ecto's).
//! * `analytics.db` holds visitor events (see `analytics.rs`), kept apart
//!   so tracking writes never contend with the CMS.

use anyhow::{Context, Result};
use r2d2_sqlite::SqliteConnectionManager;
use rusqlite::Connection;
use std::path::PathBuf;
use std::sync::Arc;

pub type Conn = r2d2::PooledConnection<SqliteConnectionManager>;
pub type Migrations = &'static [(&'static str, &'static str)];

/// Schema changes for `app.db`, in order. Never edit a shipped one.
pub const APP_MIGRATIONS: Migrations = &[("0001_posts", include_str!("migrations/app/0001_posts.sql"))];

/// Schema changes for `analytics.db`, in order. Never edit a shipped one.
pub const ANALYTICS_MIGRATIONS: Migrations = &[("0001_events", include_str!("migrations/analytics/0001_events.sql"))];

fn configure(conn: &Connection) -> rusqlite::Result<()> {
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA synchronous = NORMAL;")
}

#[derive(Clone)]
pub struct Db(Arc<Inner>);

struct Inner {
    writer: r2d2::Pool<SqliteConnectionManager>,
    readers: r2d2::Pool<SqliteConnectionManager>,
    temp: Option<PathBuf>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        if let Some(p) = &self.temp {
            for suffix in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{suffix}", p.display()));
            }
        }
    }
}

fn pool(path: &str, size: u32, read_only: bool) -> Result<r2d2::Pool<SqliteConnectionManager>> {
    let manager = SqliteConnectionManager::file(path).with_init(move |c| {
        configure(c)?;
        if read_only {
            c.execute_batch("PRAGMA query_only = ON;")?;
        }
        Ok(())
    });
    r2d2::Pool::builder()
        .max_size(size)
        .min_idle(Some(1))
        .connection_timeout(std::time::Duration::from_secs(30))
        .test_on_check_out(false)
        .build(manager)
        .with_context(|| format!("opening {path}"))
}

impl Db {
    pub fn open(path: &str, migrations: Migrations) -> Result<Db> {
        Self::open_inner(path, migrations, None)
    }

    fn open_inner(path: &str, migrations: Migrations, temp: Option<PathBuf>) -> Result<Db> {
        if let Some(dir) = std::path::Path::new(path).parent() {
            if !dir.as_os_str().is_empty() {
                std::fs::create_dir_all(dir).ok();
            }
        }
        let mut conn = Connection::open(path).with_context(|| format!("opening {path}"))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        configure(&conn)?;
        migrate(&mut conn, migrations)?;
        drop(conn);
        Ok(Db(Arc::new(Inner {
            writer: pool(path, 1, false)?,
            readers: pool(path, 4, true)?,
            temp,
        })))
    }

    #[cfg(test)]
    pub fn temp(migrations: Migrations) -> Db {
        let p = std::env::temp_dir().join(format!("blog-test-{}.db", crate::util::token(8)));
        Self::open_inner(p.to_str().unwrap(), migrations, Some(p.clone())).unwrap()
    }

    /// The one write connection. Never hold it across an `.await`.
    pub fn write(&self) -> Conn {
        self.0.writer.get().expect("database writer")
    }

    /// A read-only connection.
    pub fn read(&self) -> Conn {
        self.0.readers.get().expect("database reader")
    }
}

fn migrate(conn: &mut Connection, migrations: Migrations) -> Result<()> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS _rust_migrations (name TEXT PRIMARY KEY, applied_at TEXT NOT NULL)")?;
    for (name, sql) in migrations {
        let done: bool =
            conn.query_row("SELECT count(*) FROM _rust_migrations WHERE name = ?1", [name], |r| r.get::<_, i64>(0))? > 0;
        if done {
            continue;
        }
        let tx = conn.transaction()?;
        tx.execute_batch(sql).with_context(|| format!("migration {name}"))?;
        tx.execute("INSERT INTO _rust_migrations (name, applied_at) VALUES (?1, ?2)", rusqlite::params![name, now()])?;
        tx.commit()?;
        tracing::info!(%name, "migrated");
    }
    Ok(())
}

pub fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}
