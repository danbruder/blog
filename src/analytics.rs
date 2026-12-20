//! First-party analytics: page views and other visitor events in
//! `analytics.db`, never sent to a third party.
//!
//! Same model as the Elixir `Blog.Analytics` it replaces: one writer that
//! buffers events in memory and bulk-writes them every few seconds or every
//! 200 events, so tracking never blocks a request; reads flush first so
//! reports are always current; and the buffer is flushed on shutdown
//! (`Analytics::shutdown`), so a deploy loses nothing.

use crate::db::Db;
use anyhow::Result;
use rusqlite::{params_from_iter, types::Value};
use serde::Serialize;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

pub const PAGE_VIEW: &str = "page_view";
pub const KUDOS: &str = "kudos";
/// A gap longer than this between two views in one session is an abandoned
/// or backgrounded tab, not "time on page": left out of the average.
const MAX_DURATION_US: i64 = 30 * 60 * 1_000_000;
const FLUSH_INTERVAL: Duration = Duration::from_secs(5);
const FLUSH_MAX_BUFFER: usize = 200;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Event {
    pub occurred_at_us: i64,
    pub event_name: String,
    pub path: Option<String>,
    pub referrer: Option<String>,
    pub referrer_host: Option<String>,
    pub session_id: Option<String>,
    pub country: Option<String>,
    pub props: Option<String>,
}

impl Event {
    pub fn new(name: &str, path: Option<String>, referrer: Option<String>, session_id: Option<String>, country: Option<String>) -> Event {
        let referrer = referrer.filter(|r| !r.is_empty());
        Event {
            occurred_at_us: now_us(),
            event_name: name.to_string(),
            path,
            referrer_host: referrer.as_deref().and_then(referrer_host),
            referrer,
            session_id: session_id.filter(|s| !s.is_empty()),
            country,
            props: None,
        }
    }
}

pub fn now_us() -> i64 {
    chrono::Utc::now().timestamp_micros()
}

/// `https://www.Google.com/search?q=x` -> `google.com`.
pub fn referrer_host(referrer: &str) -> Option<String> {
    let host = url::Url::parse(referrer).ok()?.host_str()?.to_lowercase();
    Some(host.strip_prefix("www.").unwrap_or(&host).to_string())
}

enum Msg {
    Track(Event),
    Flush(oneshot::Sender<()>),
}

#[derive(Clone)]
pub struct Analytics {
    pub db: Db,
    tx: mpsc::Sender<Msg>,
}

impl Analytics {
    /// Starts the writer task. Returns the handle and the task, which ends
    /// (after a final flush) once every handle is dropped or `shutdown` runs.
    pub fn start(db: Db) -> (Analytics, tokio::task::JoinHandle<()>) {
        let (tx, mut rx) = mpsc::channel::<Msg>(10_000);
        let writer_db = db.clone();
        let task = tokio::spawn(async move {
            let mut buffer: Vec<Event> = Vec::new();
            let mut tick = tokio::time::interval(FLUSH_INTERVAL);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    msg = rx.recv() => match msg {
                        Some(Msg::Track(e)) => {
                            buffer.push(e);
                            if buffer.len() >= FLUSH_MAX_BUFFER {
                                flush(&writer_db, &mut buffer).await;
                            }
                        }
                        Some(Msg::Flush(done)) => {
                            flush(&writer_db, &mut buffer).await;
                            let _ = done.send(());
                        }
                        None => {
                            flush(&writer_db, &mut buffer).await;
                            return;
                        }
                    },
                    _ = tick.tick() => flush(&writer_db, &mut buffer).await,
                }
            }
        });
        (Analytics { db, tx }, task)
    }

    /// Records an event. Never blocks; drops the event if the writer is
    /// 10,000 events behind (it never should be).
    pub fn track(&self, e: Event) {
        if self.tx.try_send(Msg::Track(e)).is_err() {
            tracing::warn!("analytics buffer full; dropping an event");
        }
    }

    /// Writes everything buffered so far. Reads call this first.
    pub async fn flush(&self) {
        let (done, wait) = oneshot::channel();
        if self.tx.send(Msg::Flush(done)).await.is_ok() {
            let _ = wait.await;
        }
    }

    pub async fn post_stats(&self, path: &str) -> PostStats {
        self.flush().await;
        let db = self.db.clone();
        let path = path.to_string();
        tokio::task::spawn_blocking(move || post_stats(&db, &path, now_us()))
            .await
            .ok()
            .and_then(|r| r.map_err(|e| tracing::warn!(error = %format!("{e:#}"), "post stats failed")).ok())
            .unwrap_or_default()
    }

    pub async fn stats(&self, from_us: i64, to_us: i64, opts: StatsOpts) -> Result<Report> {
        self.flush().await;
        let db = self.db.clone();
        tokio::task::spawn_blocking(move || stats(&db, from_us, to_us, &opts)).await?
    }

    pub async fn kudos_summary(&self, from_us: i64, to_us: i64) -> Result<KudosSummary> {
        self.flush().await;
        let db = self.db.clone();
        tokio::task::spawn_blocking(move || kudos_summary(&db, from_us, to_us)).await?
    }
}

async fn flush(db: &Db, buffer: &mut Vec<Event>) {
    if buffer.is_empty() {
        return;
    }
    let rows = std::mem::take(buffer);
    let n = rows.len();
    let db = db.clone();
    let result = tokio::task::spawn_blocking(move || write_rows(&db, &rows)).await;
    match result {
        Ok(Ok(())) => {}
        Ok(Err(e)) => tracing::error!(error = %format!("{e:#}"), events = n, "failed to write analytics events"),
        Err(e) => tracing::error!(error = %e, events = n, "analytics writer panicked"),
    }
}

pub fn write_rows(db: &Db, rows: &[Event]) -> Result<()> {
    let mut conn = db.write();
    let tx = conn.transaction()?;
    {
        let mut stmt = tx.prepare_cached(
            "INSERT INTO events (occurred_at_us, event_name, path, referrer, referrer_host, session_id, country, props)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        )?;
        for e in rows {
            stmt.execute(rusqlite::params![
                e.occurred_at_us,
                e.event_name,
                e.path,
                e.referrer,
                e.referrer_host,
                e.session_id,
                e.country,
                e.props
            ])?;
        }
    }
    tx.commit()?;
    Ok(())
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct PostStats {
    pub views_all_time: i64,
    pub views_last_week: i64,
    pub kudos: i64,
}

pub fn post_stats(db: &Db, path: &str, now_us: i64) -> Result<PostStats> {
    let week_ago = now_us - 7 * 86_400 * 1_000_000;
    let conn = db.read();
    Ok(conn.query_row(
        "SELECT
           (SELECT count(*) FROM events WHERE event_name = ?1 AND path = ?2),
           (SELECT count(*) FROM events WHERE event_name = ?1 AND path = ?2 AND occurred_at_us >= ?3),
           (SELECT count(*) FROM events WHERE event_name = ?4 AND path = ?2)",
        rusqlite::params![PAGE_VIEW, path, week_ago, KUDOS],
        |r| Ok(PostStats { views_all_time: r.get(0)?, views_last_week: r.get(1)?, kudos: r.get(2)? }),
    )?)
}

#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct StatsOpts {
    /// Only views whose referrer host contains this (case-insensitive).
    pub referrer_contains: Option<String>,
    /// Only views with no referrer at all (wins over `referrer_contains`).
    #[serde(default)]
    pub direct: bool,
    pub path: Option<String>,
    /// A country code, or "Unknown" for views with no country.
    pub country: Option<String>,
    pub limit: Option<i64>,
    /// "hour", "day" (default) or "month".
    pub trend_bucket: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Summary {
    pub views: i64,
    pub sessions: i64,
    pub avg_duration_seconds: Option<f64>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct TrendPoint {
    /// Unix seconds at the start of the bucket.
    pub at: i64,
    pub views: i64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct TopPath {
    pub path: Option<String>,
    pub views: i64,
    pub sessions: i64,
    pub avg_duration_seconds: Option<f64>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct CountryRow {
    pub country: String,
    pub sessions: i64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ReferrerRow {
    pub source: String,
    pub sessions: i64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Report {
    pub summary: Summary,
    pub trend: Vec<TrendPoint>,
    pub top_paths: Vec<TopPath>,
    pub top_countries: Vec<CountryRow>,
    pub top_referrers: Vec<ReferrerRow>,
}

fn bucket_seconds(bucket: Option<&str>) -> i64 {
    match bucket {
        Some("hour") => 3_600,
        Some("month") => 30 * 86_400,
        _ => 86_400,
    }
}

/// Aggregated page-view stats for `[from_us, to_us)`; the same SQL, step
/// for step, as `Blog.Analytics.stats/3` ran in DuckDB.
pub fn stats(db: &Db, from_us: i64, to_us: i64, opts: &StatsOpts) -> Result<Report> {
    let limit = opts.limit.unwrap_or(20).clamp(1, 500);
    let bucket = bucket_seconds(opts.trend_bucket.as_deref());
    let mut params: Vec<Value> = vec![PAGE_VIEW.to_string().into(), from_us.into(), to_us.into()];
    let mut filter = String::new();
    if opts.direct {
        filter.push_str(" AND referrer_host IS NULL");
    } else if let Some(r) = opts.referrer_contains.as_deref().filter(|r| !r.is_empty()) {
        params.push(format!("%{}%", r.to_lowercase()).into());
        filter.push_str(&format!(" AND referrer_host LIKE ?{}", params.len()));
    }
    if let Some(p) = opts.path.as_deref().filter(|p| !p.is_empty()) {
        params.push(p.to_string().into());
        filter.push_str(&format!(" AND path = ?{}", params.len()));
    }
    match opts.country.as_deref().filter(|c| !c.is_empty()) {
        Some("Unknown") => filter.push_str(" AND country IS NULL"),
        Some(c) => {
            params.push(c.to_string().into());
            filter.push_str(&format!(" AND country = ?{}", params.len()));
        }
        None => {}
    }
    let ctes = format!(
        "WITH filtered AS (
           SELECT occurred_at_us, path, referrer_host, session_id, country FROM events
           WHERE event_name = ?1 AND occurred_at_us >= ?2 AND occurred_at_us < ?3{filter}
         ),
         with_duration AS (
           SELECT path, referrer_host, session_id, country,
                  LEAD(occurred_at_us) OVER (PARTITION BY session_id ORDER BY occurred_at_us) - occurred_at_us AS duration_us
           FROM filtered
         ),
         capped AS (
           SELECT path, referrer_host, session_id, country,
                  CASE WHEN duration_us > 0 AND duration_us <= {MAX_DURATION_US} THEN duration_us END AS duration_us
           FROM with_duration
         ) "
    );
    let conn = db.read();
    let p = || params_from_iter(params.iter());
    let us_to_s = |v: Option<f64>| v.map(|us| us / 1_000_000.0);

    let summary = conn.query_row(
        &format!("{ctes} SELECT (SELECT count(*) FROM filtered), (SELECT count(DISTINCT session_id) FROM filtered), (SELECT avg(duration_us) FROM capped)"),
        p(),
        |r| Ok(Summary { views: r.get(0)?, sessions: r.get(1)?, avg_duration_seconds: us_to_s(r.get(2)?) }),
    )?;

    let mut stmt = conn.prepare(&format!(
        "{ctes} SELECT occurred_at_us / {} AS bucket, count(*) FROM filtered GROUP BY bucket ORDER BY bucket",
        bucket * 1_000_000
    ))?;
    let rows: Vec<(i64, i64)> = stmt.query_map(p(), |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
    let trend = build_trend(&rows, from_us, to_us, bucket);

    let mut stmt = conn.prepare(&format!(
        "{ctes} SELECT path, count(*) AS views, count(DISTINCT session_id), avg(duration_us)
         FROM capped GROUP BY path ORDER BY views DESC, path ASC LIMIT {limit}"
    ))?;
    let top_paths = stmt
        .query_map(p(), |r| {
            Ok(TopPath { path: r.get(0)?, views: r.get(1)?, sessions: r.get(2)?, avg_duration_seconds: us_to_s(r.get(3)?) })
        })?
        .collect::<rusqlite::Result<_>>()?;

    let mut stmt = conn.prepare(&format!(
        "{ctes} SELECT coalesce(country, 'Unknown') AS c, count(DISTINCT session_id) AS sessions
         FROM filtered GROUP BY c ORDER BY sessions DESC, c ASC LIMIT {limit}"
    ))?;
    let top_countries =
        stmt.query_map(p(), |r| Ok(CountryRow { country: r.get(0)?, sessions: r.get(1)? }))?.collect::<rusqlite::Result<_>>()?;

    let mut stmt = conn.prepare(&format!(
        "{ctes} SELECT coalesce(referrer_host, 'Direct') AS s, count(DISTINCT session_id) AS sessions
         FROM filtered GROUP BY s ORDER BY sessions DESC, s ASC LIMIT {limit}"
    ))?;
    let top_referrers =
        stmt.query_map(p(), |r| Ok(ReferrerRow { source: r.get(0)?, sessions: r.get(1)? }))?.collect::<rusqlite::Result<_>>()?;

    Ok(Report { summary, trend, top_paths, top_countries, top_referrers })
}

/// Zero-fills every bucket across the window so the trend charts evenly,
/// but starts at the first bucket with data ("all time" asks from 2020,
/// whenever this filter's data actually begins). Same rule as Elixir's
/// `build_trend/4`.
fn build_trend(rows: &[(i64, i64)], from_us: i64, to_us: i64, bucket: i64) -> Vec<TrendPoint> {
    let from_s = from_us.div_euclid(1_000_000);
    let to_s = to_us.div_euclid(1_000_000);
    let requested_from = from_s.div_euclid(bucket);
    let to_bucket = ((to_s - 1).div_euclid(bucket)).max(requested_from);
    let first = rows.iter().map(|(b, _)| *b).min().map(|b| b.max(requested_from)).unwrap_or(requested_from).min(to_bucket);
    let counts: std::collections::HashMap<i64, i64> = rows.iter().copied().collect();
    (first..=to_bucket).map(|b| TrendPoint { at: b * bucket, views: counts.get(&b).copied().unwrap_or(0) }).collect()
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct KudosSummary {
    pub total: i64,
    pub by_path: Vec<KudosRow>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct KudosRow {
    pub path: Option<String>,
    pub count: i64,
}

pub fn kudos_summary(db: &Db, from_us: i64, to_us: i64) -> Result<KudosSummary> {
    let conn = db.read();
    let mut stmt = conn.prepare(
        "SELECT path, count(*) AS c FROM events WHERE event_name = ?1 AND occurred_at_us >= ?2 AND occurred_at_us < ?3
         GROUP BY path ORDER BY c DESC, path ASC",
    )?;
    let by_path: Vec<KudosRow> = stmt
        .query_map(rusqlite::params![KUDOS, from_us, to_us], |r| Ok(KudosRow { path: r.get(0)?, count: r.get(1)? }))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(KudosSummary { total: by_path.iter().map(|r| r.count).sum(), by_path })
}

/// The `limit` most-viewed paths in the last `hours` (for Sea's trending
/// islands).
#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::ANALYTICS_MIGRATIONS;

    const S: i64 = 1_000_000;

    fn ev(name: &str, at_s: i64, path: &str, sid: &str, referrer: Option<&str>, country: Option<&str>) -> Event {
        let mut e = Event::new(name, Some(path.into()), referrer.map(Into::into), Some(sid.into()), country.map(Into::into));
        e.occurred_at_us = at_s * S;
        e
    }

    #[test]
    fn referrer_hosts() {
        assert_eq!(referrer_host("https://www.Google.com/search?q=blog").as_deref(), Some("google.com"));
        assert_eq!(referrer_host("not a url"), None);
        assert_eq!(Event::new("x", None, Some(String::new()), None, None).referrer, None);
    }

    #[tokio::test]
    async fn buffered_writes_flush_before_reads() {
        let (a, task) = Analytics::start(Db::temp(ANALYTICS_MIGRATIONS));
        a.track(Event::new(PAGE_VIEW, Some("/blog/x".into()), None, Some("s".into()), None));
        a.track(Event::new(KUDOS, Some("/blog/x".into()), None, None, None));
        let s = a.post_stats("/blog/x").await;
        assert_eq!(s, PostStats { views_all_time: 1, views_last_week: 1, kudos: 1 });
        // Dropping the last handle flushes and ends the writer.
        a.track(Event::new(PAGE_VIEW, Some("/blog/x".into()), None, Some("s".into()), None));
        let db = a.db.clone();
        drop(a);
        task.await.unwrap();
        assert_eq!(post_stats(&db, "/blog/x", now_us()).unwrap().views_all_time, 2);
    }

    #[test]
    fn report_matches_the_elixir_queries() {
        let db = Db::temp(ANALYTICS_MIGRATIONS);
        let day = 86_400;
        let t0 = 20_000 * day; // a day boundary
        write_rows(
            &db,
            &[
                ev(PAGE_VIEW, t0 + 10, "/", "a", Some("https://www.google.com/"), Some("US")),
                ev(PAGE_VIEW, t0 + 40, "/blog/x", "a", None, Some("US")), // 30s on "/"
                ev(PAGE_VIEW, t0 + 4000, "/notes", "a", None, Some("US")), // >30min: not counted
                ev(PAGE_VIEW, t0 + day + 5, "/blog/x", "b", Some("https://news.ycombinator.com/"), None),
                ev(KUDOS, t0 + 50, "/blog/x", "a", None, None),
            ],
        )
        .unwrap();
        let r = stats(&db, t0 * S, (t0 + 3 * day) * S, &StatsOpts::default()).unwrap();
        assert_eq!(r.summary, Summary { views: 4, sessions: 2, avg_duration_seconds: Some(30.0) });
        assert_eq!(r.trend, vec![
            TrendPoint { at: t0, views: 3 },
            TrendPoint { at: t0 + day, views: 1 },
            TrendPoint { at: t0 + 2 * day, views: 0 },
        ]);
        assert_eq!(r.top_paths[0].path.as_deref(), Some("/blog/x"));
        assert_eq!(r.top_paths[0].views, 2);
        assert_eq!(r.top_countries, vec![CountryRow { country: "US".into(), sessions: 1 }, CountryRow { country: "Unknown".into(), sessions: 1 }]);
        assert_eq!(r.top_referrers.iter().map(|r| r.source.as_str()).collect::<Vec<_>>(), ["Direct", "google.com", "news.ycombinator.com"]);

        let only_google = stats(&db, t0 * S, (t0 + 3 * day) * S, &StatsOpts { referrer_contains: Some("GOOGLE".into()), ..Default::default() }).unwrap();
        assert_eq!(only_google.summary.views, 1);
        let direct = stats(&db, t0 * S, (t0 + 3 * day) * S, &StatsOpts { direct: true, ..Default::default() }).unwrap();
        assert_eq!(direct.summary.views, 2);
        let unknown = stats(&db, t0 * S, (t0 + 3 * day) * S, &StatsOpts { country: Some("Unknown".into()), ..Default::default() }).unwrap();
        assert_eq!(unknown.summary.views, 1);
        let path = stats(&db, t0 * S, (t0 + 3 * day) * S, &StatsOpts { path: Some("/blog/x".into()), ..Default::default() }).unwrap();
        assert_eq!(path.summary.views, 2);

        let k = kudos_summary(&db, t0 * S, (t0 + day) * S).unwrap();
        assert_eq!(k.total, 1);
        assert_eq!(k.by_path[0].path.as_deref(), Some("/blog/x"));
    }

    #[test]
    fn trend_starts_at_first_data_and_handles_empty() {
        let b = 86_400;
        let empty = build_trend(&[], 0, 3 * b * S, b);
        assert_eq!(empty.len(), 3);
        let t = build_trend(&[(2, 5)], 0, 3 * b * S, b);
        assert_eq!(t, vec![TrendPoint { at: 2 * b, views: 5 }]);
    }
}
