//! One-time move of the Elixir app's analytics from DuckDB
//! (`/data/analytics.duckdb`) into SQLite (`/data/analytics.db`).
//!
//! Runs at start-up, before the server listens, and only until it has
//! succeeded once (the `duckdb_import` row marks that). The DuckDB file is
//! copied to a scratch directory (with its `.wal`, if any) and only the
//! copy is opened by the `duckdb` CLI; the original is never changed or
//! deleted, so a failed or interrupted import can simply run again.
//!
//! Steps:
//! 1. Ask DuckDB for a fingerprint of `events`: row count, min/max time,
//!    sums of the timestamps, bytes of text and NULLs per column, and a
//!    count per (event, day).
//! 2. Export every row to JSON lines (JSON keeps NULL and "" apart).
//! 3. In one SQLite transaction: load the rows into a staging table,
//!    compute the same fingerprint there, and only if the two are
//!    identical copy them into `events` and write the marker row.
//!
//! If anything differs or fails, the transaction rolls back, nothing is
//! written, and the reason is logged and shown on the admin analytics page.
//! The site keeps serving either way; new events are recorded as usual and
//! the import is retried on the next start.

use crate::db::Db;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fingerprint {
    pub rows: i64,
    pub min_us: Option<i64>,
    pub max_us: Option<i64>,
    pub sum_seconds: i64,
    pub sum_micros: i64,
    pub text_bytes: i64,
    pub nulls: BTreeMap<String, i64>,
    /// "event_name|day" -> count
    pub per_day: BTreeMap<String, i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum Outcome {
    AlreadyDone,
    NoSource,
    Imported { rows: i64 },
}

const TEXT_COLUMNS: [&str; 7] = ["event_name", "path", "referrer", "referrer_host", "session_id", "country", "props"];

/// The SQL for the fingerprint, in either dialect. DuckDB's `/` is float
/// division (`//` is integer) and its byte length is `strlen`; SQLite's `/`
/// on integers is integer division and bytes are `length(CAST(x AS BLOB))`.
fn fingerprint_sql(table: &str, duck: bool) -> (String, String) {
    let div = if duck { "//" } else { "/" };
    let bytes = |c: &str| if duck { format!("coalesce(strlen({c}), 0)") } else { format!("coalesce(length(CAST({c} AS BLOB)), 0)") };
    let text_bytes = TEXT_COLUMNS.iter().map(|c| bytes(c)).collect::<Vec<_>>().join(" + ");
    let nulls = TEXT_COLUMNS
        .iter()
        .map(|c| format!("CAST(coalesce(sum(CASE WHEN {c} IS NULL THEN 1 ELSE 0 END), 0) AS BIGINT) AS null_{c}"))
        .collect::<Vec<_>>()
        .join(", ");
    let totals = format!(
        "SELECT CAST(count(*) AS BIGINT) AS rows, min(occurred_at_us) AS min_us, max(occurred_at_us) AS max_us,
                CAST(coalesce(sum(occurred_at_us {div} 1000000), 0) AS BIGINT) AS sum_seconds,
                CAST(coalesce(sum(occurred_at_us % 1000000), 0) AS BIGINT) AS sum_micros,
                CAST(coalesce(sum({text_bytes}), 0) AS BIGINT) AS text_bytes, {nulls}
         FROM {table}"
    );
    let per_day = format!(
        "SELECT event_name, occurred_at_us {div} 86400000000 AS day, CAST(count(*) AS BIGINT) AS n
         FROM {table} GROUP BY event_name, day ORDER BY event_name, day"
    );
    (totals, per_day)
}

fn fingerprint_from(totals: &serde_json::Value, per_day: &[serde_json::Value]) -> Result<Fingerprint> {
    let int = |v: &serde_json::Value, k: &str| -> Result<i64> {
        match &v[k] {
            serde_json::Value::Number(n) => n.as_i64().with_context(|| format!("{k} is not an integer")),
            serde_json::Value::String(s) => s.parse().with_context(|| format!("{k} is not an integer")),
            other => bail!("{k} missing ({other})"),
        }
    };
    let opt = |v: &serde_json::Value, k: &str| -> Result<Option<i64>> { if v[k].is_null() { Ok(None) } else { int(v, k).map(Some) } };
    let mut nulls = BTreeMap::new();
    for c in TEXT_COLUMNS {
        nulls.insert(c.to_string(), int(totals, &format!("null_{c}"))?);
    }
    let mut days = BTreeMap::new();
    for row in per_day {
        let name = row["event_name"].as_str().context("event_name")?;
        days.insert(format!("{name}|{}", int(row, "day")?), int(row, "n")?);
    }
    Ok(Fingerprint {
        rows: int(totals, "rows")?,
        min_us: opt(totals, "min_us")?,
        max_us: opt(totals, "max_us")?,
        sum_seconds: int(totals, "sum_seconds")?,
        sum_micros: int(totals, "sum_micros")?,
        text_bytes: int(totals, "text_bytes")?,
        nulls,
        per_day: days,
    })
}

fn duckdb(bin: &str, file: &Path, sql: &str) -> Result<Vec<serde_json::Value>> {
    let out = Command::new(bin)
        .arg("-json")
        .arg(file)
        .arg("-c")
        .arg(sql)
        .output()
        .with_context(|| format!("running {bin}"))?;
    if !out.status.success() {
        bail!("duckdb failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    let text = String::from_utf8(out.stdout)?;
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }
    serde_json::from_str(&text).with_context(|| format!("parsing duckdb output: {}", text.chars().take(200).collect::<String>()))
}

#[derive(Deserialize)]
struct Row {
    occurred_at_us: i64,
    event_name: String,
    path: Option<String>,
    referrer: Option<String>,
    referrer_host: Option<String>,
    session_id: Option<String>,
    country: Option<String>,
    props: Option<String>,
}

pub fn is_done(db: &Db) -> Result<bool> {
    Ok(db.read().query_row("SELECT count(*) FROM duckdb_import", [], |r| r.get::<_, i64>(0))? > 0)
}

/// What the admin analytics page shows about the import.
#[derive(Debug, Clone, Serialize)]
pub struct Status {
    pub done: bool,
    pub imported_at: Option<String>,
    pub rows: Option<i64>,
    pub error: Option<String>,
}

pub fn status(db: &Db, last_error: Option<String>) -> Status {
    let row = db
        .read()
        .query_row("SELECT imported_at, rows FROM duckdb_import WHERE id = 1", [], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
        .ok();
    Status { done: row.is_some(), imported_at: row.as_ref().map(|r| r.0.clone()), rows: row.map(|r| r.1), error: last_error }
}

pub fn run(db: &Db, source: &Path, duckdb_bin: &str, scratch: &Path) -> Result<Outcome> {
    if is_done(db)? {
        return Ok(Outcome::AlreadyDone);
    }
    if !source.exists() {
        return Ok(Outcome::NoSource);
    }
    // Work on a copy (with its write-ahead log, if the old app left one),
    // so DuckDB never opens the original at all, not even read-only.
    let work = scratch.join(format!("duckdb-import-{}", crate::util::token(6)));
    std::fs::create_dir_all(&work).with_context(|| format!("creating {}", work.display()))?;
    let result = (|| {
        let copy = work.join("analytics.duckdb");
        std::fs::copy(source, &copy).with_context(|| format!("copying {}", source.display()))?;
        let wal = PathBuf::from(format!("{}.wal", source.display()));
        if wal.exists() {
            std::fs::copy(&wal, work.join("analytics.duckdb.wal")).context("copying the DuckDB WAL")?;
        }
        let (totals_sql, per_day_sql) = fingerprint_sql("events", true);
        let totals = duckdb(duckdb_bin, &copy, &totals_sql)?;
        let per_day = duckdb(duckdb_bin, &copy, &per_day_sql)?;
        let expected = fingerprint_from(totals.first().context("no fingerprint row from duckdb")?, &per_day)?;
        let export = work.join("events.jsonl");
        let export_sql = format!(
            "COPY (SELECT * FROM events ORDER BY occurred_at_us) TO '{}' (FORMAT JSON)",
            export.display().to_string().replace('\'', "''")
        );
        duckdb(duckdb_bin, &copy, &export_sql)?;
        load_and_verify(db, &export, &expected, source)
    })();
    let _ = std::fs::remove_dir_all(&work);
    result
}

fn load_and_verify(db: &Db, export: &Path, expected: &Fingerprint, source: &Path) -> Result<Outcome> {
    let mut conn = db.write();
    let tx = conn.transaction()?;
    tx.execute_batch(
        "CREATE TEMP TABLE import_staging (occurred_at_us INTEGER NOT NULL, event_name TEXT NOT NULL, path TEXT, referrer TEXT,
           referrer_host TEXT, session_id TEXT, country TEXT, props TEXT)",
    )?;
    {
        let file = std::fs::File::open(export).with_context(|| format!("opening {}", export.display()))?;
        let mut stmt = tx.prepare(
            "INSERT INTO import_staging (occurred_at_us, event_name, path, referrer, referrer_host, session_id, country, props)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        )?;
        for (i, line) in std::io::BufReader::new(file).lines().enumerate() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            let r: Row = serde_json::from_str(&line).with_context(|| format!("export line {}", i + 1))?;
            stmt.execute(rusqlite::params![
                r.occurred_at_us,
                r.event_name,
                r.path,
                r.referrer,
                r.referrer_host,
                r.session_id,
                r.country,
                r.props
            ])?;
        }
    }
    let actual = sqlite_fingerprint(&tx, "temp.import_staging")?;
    if &actual != expected {
        let report = format!(
            "imported rows don't match DuckDB: expected {}, got {}",
            serde_json::to_string(expected)?,
            serde_json::to_string(&actual)?
        );
        tx.rollback()?;
        bail!(report);
    }
    tx.execute("INSERT INTO events SELECT * FROM temp.import_staging", [])?;
    tx.execute(
        "INSERT INTO duckdb_import (id, imported_at, source, rows, report) VALUES (1, ?1, ?2, ?3, ?4)",
        rusqlite::params![crate::db::now(), source.display().to_string(), actual.rows, serde_json::to_string(&actual)?],
    )?;
    tx.execute_batch("DROP TABLE temp.import_staging")?;
    tx.commit()?;
    Ok(Outcome::Imported { rows: actual.rows })
}

pub fn sqlite_fingerprint(conn: &rusqlite::Connection, table: &str) -> Result<Fingerprint> {
    let (totals_sql, per_day_sql) = fingerprint_sql(table, false);
    let mut stmt = conn.prepare(&totals_sql)?;
    let names: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();
    let totals = stmt.query_row([], |r| {
        let mut m = serde_json::Map::new();
        for (i, n) in names.iter().enumerate() {
            let v: Option<i64> = r.get(i)?;
            m.insert(n.clone(), v.map(Into::into).unwrap_or(serde_json::Value::Null));
        }
        Ok(serde_json::Value::Object(m))
    })?;
    let mut stmt = conn.prepare(&per_day_sql)?;
    let per_day = stmt
        .query_map([], |r| Ok(serde_json::json!({"event_name": r.get::<_, String>(0)?, "day": r.get::<_, i64>(1)?, "n": r.get::<_, i64>(2)?})))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    fingerprint_from(&totals, &per_day)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::ANALYTICS_MIGRATIONS;

    fn duckdb_bin() -> Option<String> {
        let bin = std::env::var("DUCKDB_BIN").unwrap_or_else(|_| "duckdb".into());
        Command::new(&bin).arg("--version").output().ok().filter(|o| o.status.success()).map(|_| bin)
    }

    fn write_jsonl(dir: &Path, lines: &[&str]) -> PathBuf {
        let p = dir.join("events.jsonl");
        std::fs::write(&p, lines.join("\n")).unwrap();
        p
    }

    const LINES: [&str; 3] = [
        r#"{"occurred_at_us":1734700000000000,"event_name":"page_view","path":"/","referrer":"","referrer_host":null,"session_id":"s1","country":"US","props":null}"#,
        r#"{"occurred_at_us":1734700000000001,"event_name":"kudos","path":"/blog/a","referrer":null,"referrer_host":null,"session_id":null,"country":null,"props":"{\"a\":1}"}"#,
        r#"{"occurred_at_us":1734790000123456,"event_name":"page_view","path":"/notes/ü","referrer":"https://g.co/","referrer_host":"g.co","session_id":"s2","country":"DE","props":null}"#,
    ];

    fn expected_for(lines: &[&str]) -> Fingerprint {
        // Compute the expected fingerprint independently by loading the same
        // rows into a scratch table.
        let db = Db::temp(ANALYTICS_MIGRATIONS);
        let rows: Vec<crate::analytics::Event> = lines
            .iter()
            .map(|l| {
                let r: Row = serde_json::from_str(l).unwrap();
                crate::analytics::Event {
                    occurred_at_us: r.occurred_at_us,
                    event_name: r.event_name,
                    path: r.path,
                    referrer: r.referrer,
                    referrer_host: r.referrer_host,
                    session_id: r.session_id,
                    country: r.country,
                    props: r.props,
                }
            })
            .collect();
        crate::analytics::write_rows(&db, &rows).unwrap();
        let conn = db.read();
        sqlite_fingerprint(&conn, "events").unwrap()
    }

    #[test]
    fn loads_rows_exactly_and_marks_done() {
        let dir = tempfile::tempdir().unwrap();
        let export = write_jsonl(dir.path(), &LINES);
        let expected = expected_for(&LINES);
        assert_eq!(expected.rows, 3);
        assert_eq!(expected.nulls["referrer"], 1, "\"\" is not NULL");

        let db = Db::temp(ANALYTICS_MIGRATIONS);
        // An event recorded before the import must survive it.
        crate::analytics::write_rows(&db, &[crate::analytics::Event::new("page_view", Some("/new".into()), None, None, None)]).unwrap();
        assert_eq!(load_and_verify(&db, &export, &expected, Path::new("x.duckdb")).unwrap(), Outcome::Imported { rows: 3 });
        assert!(is_done(&db).unwrap());
        let n: i64 = db.read().query_row("SELECT count(*) FROM events", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 4);
        let empty: String =
            db.read().query_row("SELECT referrer FROM events WHERE session_id = 's1'", [], |r| r.get(0)).unwrap();
        assert_eq!(empty, "");
    }

    #[test]
    fn a_mismatch_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let export = write_jsonl(dir.path(), &LINES[..2]); // one row lost on the way
        let expected = expected_for(&LINES);
        let db = Db::temp(ANALYTICS_MIGRATIONS);
        let err = load_and_verify(&db, &export, &expected, Path::new("x.duckdb")).unwrap_err();
        assert!(err.to_string().contains("don't match"), "{err}");
        assert!(!is_done(&db).unwrap());
        let n: i64 = db.read().query_row("SELECT count(*) FROM events", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
    }

    #[test]
    fn end_to_end_with_the_duckdb_cli() {
        let Some(bin) = duckdb_bin() else {
            eprintln!("duckdb CLI not found; skipping (set DUCKDB_BIN)");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("analytics.duckdb");
        // The table exactly as Blog.Analytics created it.
        let create = "CREATE TABLE events (occurred_at_us BIGINT NOT NULL, event_name VARCHAR NOT NULL, path VARCHAR, referrer VARCHAR,
            referrer_host VARCHAR, session_id VARCHAR, country VARCHAR, props VARCHAR);
            INSERT INTO events VALUES
              (1734700000000000, 'page_view', '/', '', NULL, 's1', 'US', NULL),
              (1734700000000001, 'kudos', '/blog/a', NULL, NULL, NULL, NULL, '{\"a\":1}'),
              (1734790000123456, 'page_view', '/notes/ü', 'https://g.co/', 'g.co', 's2', 'DE', NULL);";
        let ok = Command::new(&bin).arg(&source).arg("-c").arg(create).status().unwrap();
        assert!(ok.success());
        let db = Db::temp(ANALYTICS_MIGRATIONS);
        assert_eq!(run(&db, &source, &bin, dir.path()).unwrap(), Outcome::Imported { rows: 3 });
        assert_eq!(run(&db, &source, &bin, dir.path()).unwrap(), Outcome::AlreadyDone);
        let conn = db.read();
        assert_eq!(sqlite_fingerprint(&conn, "events").unwrap(), expected_for(&LINES));
        // Left exactly as it was.
        assert!(source.exists());
    }

    #[test]
    fn no_source_is_not_an_error() {
        let db = Db::temp(ANALYTICS_MIGRATIONS);
        assert_eq!(run(&db, Path::new("/nonexistent/analytics.duckdb"), "duckdb", Path::new("/tmp")).unwrap(), Outcome::NoSource);
    }
}
