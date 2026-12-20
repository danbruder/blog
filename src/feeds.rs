//! The RSS feed (`/rss.xml`, `/feed.xml`) and the sitemap, byte-for-byte
//! the shape the Elixir `FeedController` produced.

use crate::app::App;
use crate::content::{self, Post};
use axum::{extract::State, http::header, response::IntoResponse};
use chrono::NaiveTime;

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn rss_item(base: &str, p: &Post) -> String {
    let link = format!("{base}/blog/{}", p.slug);
    let pub_date = p
        .published_at
        .map(|d| format!("      <pubDate>{}</pubDate>\n", d.and_time(NaiveTime::MIN).format("%a, %d %b %Y %H:%M:%S +0000")))
        .unwrap_or_default();
    format!(
        "    <item>\n      <title>{}</title>\n      <link>{link}</link>\n      <guid isPermaLink=\"true\">{link}</guid>\n{pub_date}    <content:encoded><![CDATA[{}]]></content:encoded>\n    </item>\n",
        escape(&p.title),
        content::render_markdown(&p.body).replace("]]>", "]]]]><![CDATA[>")
    )
}

pub fn build_rss(base: &str, posts: &[Post]) -> String {
    let items: Vec<String> = posts.iter().map(|p| rss_item(base, p)).collect();
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rss version=\"2.0\" xmlns:content=\"http://purl.org/rss/1.0/modules/content/\" xmlns:atom=\"http://www.w3.org/2005/Atom\">\n  <channel>\n    <title>Dan Bruder</title>\n    <link>{base}/</link>\n    <atom:link href=\"{base}/rss.xml\" rel=\"self\" type=\"application/rss+xml\" />\n    <description>Notes on software, engineering management, and side projects.</description>\n    <language>en</language>\n{}\n  </channel>\n</rss>\n",
        items.join("\n")
    )
}

pub fn build_sitemap(base: &str, posts: &[Post]) -> String {
    let mut urls = vec![format!("{base}/")];
    urls.extend(posts.iter().map(|p| format!("{base}{}", p.path())));
    let body: Vec<String> = urls.iter().map(|u| format!("  <url><loc>{u}</loc></url>")).collect();
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n{}\n</urlset>\n",
        body.join("\n")
    )
}

pub async fn rss(State(app): State<App>) -> impl IntoResponse {
    let posts = content::list_published(&app.db.read(), "post").unwrap_or_default();
    ([(header::CONTENT_TYPE, "application/rss+xml; charset=utf-8")], build_rss(&app.cfg.site_url, &posts))
}

/// Posts, then notes (the Elixir sitemap listed posts only, which left
/// the notes, including the 36 that moved there, for crawlers to find).
pub async fn sitemap(State(app): State<App>) -> impl IntoResponse {
    let conn = app.db.read();
    let mut posts = content::list_published(&conn, "post").unwrap_or_default();
    posts.extend(content::list_published(&conn, "note").unwrap_or_default());
    drop(conn);
    ([(header::CONTENT_TYPE, "application/xml; charset=utf-8")], build_sitemap(&app.cfg.site_url, &posts))
}
