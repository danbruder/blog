//! The "kudos given today" email: at 9pm America/New_York, every day with
//! at least one kudos, via Resend. Same window, subject and body as the
//! Elixir `Blog.Kudos` + its Oban cron job.

use crate::analytics::KudosSummary;
use crate::app::App;
use crate::content;
use crate::util::escape_html;
use chrono::{DateTime, Datelike, NaiveDate, NaiveTime, TimeZone, Utc};
use chrono_tz::America::New_York;
use std::time::Duration;

const SEND_HOUR: u32 = 21;

pub struct Email {
    pub subject: String,
    pub html: String,
    pub text: String,
}

/// UTC instant of local midnight for `date` in New York (DST-safe: the
/// clocks never change at midnight there, but take the earliest just in case).
fn local_midnight(date: NaiveDate) -> DateTime<Utc> {
    New_York.from_local_datetime(&date.and_time(NaiveTime::MIN)).earliest().expect("midnight exists").with_timezone(&Utc)
}

/// `[start of today in New York, now)`.
pub fn today_range(now: DateTime<Utc>) -> (DateTime<Utc>, DateTime<Utc>) {
    (local_midnight(now.with_timezone(&New_York).date_naive()), now)
}

/// The next 9pm New York time after `now`.
pub fn next_run(now: DateTime<Utc>) -> DateTime<Utc> {
    let local = now.with_timezone(&New_York);
    let mut date = local.date_naive();
    loop {
        let at = New_York
            .from_local_datetime(&date.and_hms_opt(SEND_HOUR, 0, 0).unwrap())
            .earliest()
            .expect("9pm exists")
            .with_timezone(&Utc);
        if at > now {
            return at;
        }
        date = date.succ_opt().unwrap();
    }
}

fn plural(n: i64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

pub fn build_email(summary: &KudosSummary, window_start: DateTime<Utc>, titles: &dyn Fn(&str) -> String, site_url: &str) -> Option<Email> {
    if summary.total == 0 {
        return None;
    }
    let d = window_start.with_timezone(&New_York).date_naive();
    let date = format!("{} {}, {}", d.format("%B"), d.day(), d.year());
    let lines: Vec<(String, String, i64)> = summary
        .by_path
        .iter()
        .map(|r| {
            let path = r.path.clone().unwrap_or_default();
            (titles(&path), format!("{site_url}{path}"), r.count)
        })
        .collect();
    let total = plural(summary.total, "kudo", "kudos");
    let text = format!(
        "{total} given on {date}:\n\n{}\n",
        lines.iter().map(|(t, u, c)| format!("  - {t} ({}) -- {u}", plural(*c, "kudo", "kudos"))).collect::<Vec<_>>().join("\n")
    );
    let items = lines
        .iter()
        .map(|(t, u, c)| format!("<li>\n  <a href=\"{}\">{}</a>\n  &mdash; {}\n</li>\n", escape_html(u), escape_html(t), plural(*c, "kudo", "kudos")))
        .collect::<String>();
    let html = format!(
        "<div style=\"font-family: sans-serif; max-width: 480px;\">\n  <h1 style=\"font-size: 1.25rem;\">\n    {}\n  </h1>\n  <p style=\"color: #666;\">{}</p>\n  <ul style=\"padding-left: 1.25rem;\">\n{items}  </ul>\n</div>\n",
        escape_html(&format!("{total} given today")),
        escape_html(&date)
    );
    Some(Email { subject: format!("{total} given today ({date})"), html, text })
}

fn post_title(app: &App, path: &str) -> String {
    let slug = path.strip_prefix("/blog/").or_else(|| path.strip_prefix("/notes/"));
    slug.and_then(|s| content::get_by_slug(&app.db.read(), s).ok().flatten()).map(|p| p.title).unwrap_or_else(|| path.to_string())
}

fn send(app: &App, email: &Email) -> anyhow::Result<()> {
    let (Some(key), Some(from)) = (&app.cfg.resend_api_key, &app.cfg.resend_from) else {
        anyhow::bail!("RESEND_API_KEY / RESEND_FROM_EMAIL not set");
    };
    let to = app.cfg.digest_to.as_deref().filter(|t| !t.is_empty()).ok_or_else(|| anyhow::anyhow!("no digest recipient"))?;
    let body = serde_json::json!({"from": from, "to": [to], "subject": email.subject, "html": email.html, "text": email.text});
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(10))).build().into();
    let res = agent.post("https://api.resend.com/emails").header("Authorization", &format!("Bearer {key}")).send_json(&body)?;
    anyhow::ensure!(res.status().is_success(), "resend answered HTTP {}", res.status());
    Ok(())
}

/// Builds and sends today's digest. `Ok(false)` when there were no kudos.
pub async fn deliver(app: &App, now: DateTime<Utc>) -> anyhow::Result<bool> {
    let (from, to) = today_range(now);
    let summary = app.analytics.kudos_summary(from.timestamp_micros(), to.timestamp_micros()).await?;
    let site = app.cfg.site_url.clone();
    let app2 = app.clone();
    let Some(email) = build_email(&summary, from, &|p| post_title(&app2, p), &site) else { return Ok(false) };
    let app2 = app.clone();
    tokio::task::spawn_blocking(move || send(&app2, &email)).await??;
    Ok(true)
}

/// Runs forever: sleep until 9pm New York, send (three tries, like the Oban
/// job's max_attempts), repeat.
pub async fn run(app: App) {
    loop {
        let now = Utc::now();
        let at = next_run(now);
        tokio::time::sleep((at - now).to_std().unwrap_or(Duration::from_secs(60))).await;
        for attempt in 1..=3 {
            match deliver(&app, Utc::now()).await {
                Ok(sent) => {
                    tracing::info!(sent, "kudos digest");
                    break;
                }
                Err(e) => {
                    tracing::error!(attempt, error = %format!("{e:#}"), "kudos digest failed");
                    tokio::time::sleep(Duration::from_secs(60 * attempt)).await;
                }
            }
        }
        // Never fire twice for the same 9pm.
        tokio::time::sleep(Duration::from_secs(90)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analytics::KudosRow;

    #[test]
    fn windows_and_schedule_follow_new_york_time() {
        // 2026-12-20 23:30 UTC is 18:30 in New York (EST, UTC-5).
        let now = Utc.with_ymd_and_hms(2026, 12, 20, 23, 30, 0).unwrap();
        let (from, _) = today_range(now);
        assert_eq!(from, Utc.with_ymd_and_hms(2026, 12, 20, 5, 0, 0).unwrap());
        assert_eq!(next_run(now), Utc.with_ymd_and_hms(2026, 12, 21, 2, 0, 0).unwrap());
        // Summer (EDT, UTC-4).
        let july = Utc.with_ymd_and_hms(2026, 7, 4, 12, 0, 0).unwrap();
        assert_eq!(next_run(july), Utc.with_ymd_and_hms(2026, 7, 5, 1, 0, 0).unwrap());
        // Just after 9pm: tomorrow.
        let after = Utc.with_ymd_and_hms(2026, 12, 21, 2, 0, 1).unwrap();
        assert_eq!(next_run(after), Utc.with_ymd_and_hms(2026, 12, 22, 2, 0, 0).unwrap());
    }

    #[test]
    fn email_body() {
        let start = Utc.with_ymd_and_hms(2026, 12, 20, 5, 0, 0).unwrap();
        assert!(build_email(&KudosSummary::default(), start, &|p| p.to_string(), "https://x").is_none());
        let s = KudosSummary { total: 3, by_path: vec![KudosRow { path: Some("/blog/a".into()), count: 2 }, KudosRow { path: Some("/notes/b".into()), count: 1 }] };
        let e = build_email(&s, start, &|p| if p == "/blog/a" { "A & B".into() } else { p.into() }, "https://danbruder.com").unwrap();
        assert_eq!(e.subject, "3 kudos given today (December 20, 2026)");
        assert!(e.text.contains("  - A & B (2 kudos) -- https://danbruder.com/blog/a"), "{}", e.text);
        assert!(e.text.contains("(1 kudo)"));
        assert!(e.html.contains("A &amp; B"));
    }
}
