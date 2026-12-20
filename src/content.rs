//! Posts, notes and pages: the single `posts` table, plus markdown
//! rendering and plain-text excerpts.
//!
//! Values are read and written in the formats ecto_sqlite3 uses, so rows
//! stay readable by the Elixir app during the rollback window: booleans as
//! 0/1, `published_at` as `YYYY-MM-DD`, timestamps as
//! `YYYY-MM-DDTHH:MM:SS` (UTC, no zone).

use anyhow::Result;
use chrono::{NaiveDate, NaiveDateTime, Utc};
use pulldown_cmark::{html, CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use regex::Regex;
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::Serialize;
use std::sync::LazyLock;

pub const KINDS: [&str; 3] = ["post", "page", "note"];
const TIMESTAMP_FORMAT: &str = "%Y-%m-%dT%H:%M:%S";

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Post {
    pub id: i64,
    pub title: String,
    pub slug: String,
    pub body: String,
    pub kind: String,
    pub published: bool,
    pub category: Option<String>,
    pub tags: Option<String>,
    pub published_at: Option<NaiveDate>,
    pub inserted_at: String,
    pub updated_at: String,
}

impl Post {
    /// The path the post is served at, and the `path` its page views and
    /// kudos are recorded under.
    pub fn path(&self) -> String {
        if self.kind == "note" {
            format!("/notes/{}", self.slug)
        } else {
            format!("/blog/{}", self.slug)
        }
    }

    pub fn reading_minutes(&self) -> i64 {
        let words = self.body.split_whitespace().count() as f64;
        ((words / 200.0).round() as i64).max(1)
    }

    /// The first of category or tags, for list labels and island colours.
    pub fn label(&self) -> Option<String> {
        if let Some(c) = self.category.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
            return Some(c.to_string());
        }
        self.tags.as_deref()?.split(',').map(str::trim).find(|t| !t.is_empty()).map(str::to_string)
    }
}

const COLUMNS: &str = "id, title, slug, body, kind, published, category, tags, published_at, inserted_at, updated_at";

fn from_row(r: &Row) -> rusqlite::Result<Post> {
    let published_at: Option<String> = r.get(8)?;
    Ok(Post {
        id: r.get(0)?,
        title: r.get(1)?,
        slug: r.get(2)?,
        body: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
        kind: r.get(4)?,
        published: r.get(5)?,
        category: r.get(6)?,
        tags: r.get(7)?,
        published_at: published_at.as_deref().and_then(parse_date),
        inserted_at: r.get(9)?,
        updated_at: r.get(10)?,
    })
}

fn parse_date(s: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(s.get(..10)?, "%Y-%m-%d").ok()
}

pub fn now_timestamp() -> String {
    Utc::now().naive_utc().format(TIMESTAMP_FORMAT).to_string()
}

/// Parses either Ecto format (`T` or space separator, optional fraction).
pub fn parse_timestamp(s: &str) -> Option<NaiveDateTime> {
    let s = s.replace(' ', "T");
    NaiveDateTime::parse_from_str(s.get(..19)?, TIMESTAMP_FORMAT).ok()
}

pub fn list_published(conn: &Connection, kind: &str) -> Result<Vec<Post>> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT {COLUMNS} FROM posts WHERE kind = ?1 AND published = 1 ORDER BY published_at DESC, id DESC"
    ))?;
    let rows = stmt.query_map([kind], from_row)?.collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

pub fn count_published(conn: &Connection, kind: &str) -> Result<i64> {
    Ok(conn.query_row("SELECT count(*) FROM posts WHERE kind = ?1 AND published = 1", [kind], |r| r.get(0))?)
}

pub fn list_all(conn: &Connection) -> Result<Vec<Post>> {
    let mut stmt = conn.prepare_cached(&format!("SELECT {COLUMNS} FROM posts ORDER BY published_at DESC, id DESC"))?;
    let rows = stmt.query_map([], from_row)?.collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

pub fn get(conn: &Connection, id: i64) -> Result<Option<Post>> {
    Ok(conn.query_row(&format!("SELECT {COLUMNS} FROM posts WHERE id = ?1"), [id], from_row).optional()?)
}

pub fn get_by_slug(conn: &Connection, slug: &str) -> Result<Option<Post>> {
    Ok(conn.query_row(&format!("SELECT {COLUMNS} FROM posts WHERE slug = ?1"), [slug], from_row).optional()?)
}

pub fn get_published_by_slug(conn: &Connection, slug: &str) -> Result<Option<Post>> {
    Ok(conn
        .query_row(&format!("SELECT {COLUMNS} FROM posts WHERE slug = ?1 AND published = 1"), [slug], from_row)
        .optional()?)
}

/// Everything an editor (admin form or MCP tool) can set on a post.
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct PostInput {
    pub title: Option<String>,
    pub slug: Option<String>,
    pub body: Option<String>,
    pub kind: Option<String>,
    pub published: Option<bool>,
    pub category: Option<String>,
    pub tags: Option<String>,
    /// `Some("")` clears it.
    pub published_at: Option<String>,
}

/// A validation failure, worded like the Ecto changeset errors the admin
/// and MCP clients used to get ("slug has already been taken").
#[derive(Debug, Clone, PartialEq)]
pub struct Invalid(pub Vec<(String, String)>);

impl std::fmt::Display for Invalid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let parts: Vec<String> = self.0.iter().map(|(field, msg)| format!("{field} {msg}")).collect();
        write!(f, "{}", parts.join("; "))
    }
}

impl std::error::Error for Invalid {}

static SLUG_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z0-9]+(?:-[a-z0-9]+)*$").unwrap());

fn blank_to_none(v: Option<String>) -> Option<String> {
    v.filter(|s| !s.trim().is_empty())
}

/// Applies `input` on top of `base` (or a fresh draft) and validates it the
/// way `Blog.Content.Post.changeset/2` did.
fn apply(base: Option<&Post>, input: PostInput) -> std::result::Result<Post, Invalid> {
    let mut p = base.cloned().unwrap_or(Post {
        id: 0,
        title: String::new(),
        slug: String::new(),
        body: String::new(),
        kind: "post".into(),
        published: true,
        category: None,
        tags: None,
        published_at: None,
        inserted_at: String::new(),
        updated_at: String::new(),
    });
    let mut errors = Vec::new();
    if let Some(v) = input.title {
        p.title = v.trim().to_string();
    }
    if let Some(v) = input.slug {
        p.slug = v.trim().to_string();
    }
    if let Some(v) = input.body {
        p.body = v;
    }
    if let Some(v) = input.kind {
        p.kind = v;
    }
    if let Some(v) = input.published {
        p.published = v;
    }
    if input.category.is_some() {
        p.category = blank_to_none(input.category);
    }
    if input.tags.is_some() {
        p.tags = blank_to_none(input.tags);
    }
    if let Some(v) = input.published_at {
        if v.trim().is_empty() {
            p.published_at = None;
        } else {
            match parse_date(v.trim()) {
                Some(d) if v.trim().len() == 10 => p.published_at = Some(d),
                _ => errors.push(("published_at".into(), "is invalid".into())),
            }
        }
    }
    if p.title.is_empty() {
        errors.push(("title".into(), "can't be blank".into()));
    }
    if p.slug.is_empty() {
        errors.push(("slug".into(), "can't be blank".into()));
    } else if !SLUG_RE.is_match(&p.slug) {
        errors.push(("slug".into(), "must be lowercase letters, numbers, and hyphens only".into()));
    }
    if !KINDS.contains(&p.kind.as_str()) {
        errors.push(("kind".into(), "is invalid".into()));
    }
    if errors.is_empty() {
        Ok(p)
    } else {
        Err(Invalid(errors))
    }
}

#[derive(Debug)]
pub enum SaveError {
    Invalid(Invalid),
    NotFound,
    Db(anyhow::Error),
}

impl std::fmt::Display for SaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SaveError::Invalid(i) => write!(f, "{i}"),
            SaveError::NotFound => write!(f, "not found"),
            SaveError::Db(e) => write!(f, "{e:#}"),
        }
    }
}

fn slug_taken(conn: &Connection, slug: &str, except_id: i64) -> Result<bool> {
    Ok(conn.query_row("SELECT count(*) FROM posts WHERE slug = ?1 AND id != ?2", params![slug, except_id], |r| {
        r.get::<_, i64>(0)
    })? > 0)
}

fn date_text(d: Option<NaiveDate>) -> Option<String> {
    d.map(|d| d.format("%Y-%m-%d").to_string())
}

pub fn create(conn: &Connection, input: PostInput) -> std::result::Result<Post, SaveError> {
    let p = apply(None, input).map_err(SaveError::Invalid)?;
    if slug_taken(conn, &p.slug, 0).map_err(SaveError::Db)? {
        return Err(SaveError::Invalid(Invalid(vec![("slug".into(), "has already been taken".into())])));
    }
    let now = now_timestamp();
    conn.execute(
        "INSERT INTO posts (title, slug, body, kind, published, category, tags, published_at, inserted_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)",
        params![p.title, p.slug, p.body, p.kind, p.published, p.category, p.tags, date_text(p.published_at), now],
    )
    .map_err(|e| SaveError::Db(e.into()))?;
    let id = conn.last_insert_rowid();
    get(conn, id).map_err(SaveError::Db)?.ok_or(SaveError::NotFound)
}

pub fn update(conn: &Connection, id: i64, input: PostInput) -> std::result::Result<Post, SaveError> {
    let existing = get(conn, id).map_err(SaveError::Db)?.ok_or(SaveError::NotFound)?;
    let p = apply(Some(&existing), input).map_err(SaveError::Invalid)?;
    if p == existing {
        return Ok(existing);
    }
    if slug_taken(conn, &p.slug, id).map_err(SaveError::Db)? {
        return Err(SaveError::Invalid(Invalid(vec![("slug".into(), "has already been taken".into())])));
    }
    conn.execute(
        "UPDATE posts SET title = ?1, slug = ?2, body = ?3, kind = ?4, published = ?5, category = ?6, tags = ?7,
         published_at = ?8, updated_at = ?9 WHERE id = ?10",
        params![p.title, p.slug, p.body, p.kind, p.published, p.category, p.tags, date_text(p.published_at), now_timestamp(), id],
    )
    .map_err(|e| SaveError::Db(e.into()))?;
    get(conn, id).map_err(SaveError::Db)?.ok_or(SaveError::NotFound)
}

pub fn delete(conn: &Connection, id: i64) -> Result<bool> {
    Ok(conn.execute("DELETE FROM posts WHERE id = ?1", [id])? > 0)
}

pub fn slugify(title: &str) -> String {
    static NOT_ALLOWED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^a-z0-9\s-]").unwrap());
    static SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());
    let lower = title.to_lowercase();
    let cleaned = NOT_ALLOWED.replace_all(&lower, "");
    SPACES.replace_all(cleaned.trim(), "-").into_owned()
}

// Legacy Zola shortcode, e.g. {{ youtube(id="xbeH4Dogn2A") }}. The id
// charset is restricted so nothing else can be smuggled into the iframe src.
static YOUTUBE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\{\{\s*youtube\(\s*id\s*=\s*["']([A-Za-z0-9_-]+)["']\s*\)\s*\}\}"#).unwrap());

fn youtube_embed(id: &str) -> String {
    format!(
        r#"<div class="youtube-embed"><iframe src="https://www.youtube-nocookie.com/embed/{id}" title="YouTube video player" loading="lazy" allow="accelerometer; autoplay; clipboard-write; encrypted-media; gyroscope; picture-in-picture; web-share" allowfullscreen></iframe></div>"#
    )
}

/// Renders a markdown body (legacy shortcodes expanded) to HTML.
///
/// Follows what Earmark (the Elixir renderer) produced, so existing posts
/// look the same: GitHub tables and strikethrough, smart quotes and
/// dashes, raw HTML passed through, fenced code as
/// `<pre><code class="lang">` (highlight.js reads that class) and inline
/// code as `<code class="inline">`.
pub fn render_markdown(body: &str) -> String {
    let body = YOUTUBE.replace_all(body, |c: &regex::Captures| youtube_embed(&c[1]));
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_SMART_PUNCTUATION;
    let mut in_code = false;
    let events = Parser::new_ext(&body, opts).map(|ev| match ev {
        Event::Code(code) => Event::Html(format!("<code class=\"inline\">{}</code>", crate::util::escape_html(&code)).into()),
        Event::Start(Tag::CodeBlock(kind)) => {
            in_code = true;
            let lang = match &kind {
                CodeBlockKind::Fenced(info) => info.split_whitespace().next().unwrap_or("").to_string(),
                CodeBlockKind::Indented => String::new(),
            };
            if lang.is_empty() {
                Event::Html("<pre><code>".into())
            } else {
                Event::Html(format!("<pre><code class=\"{}\">", crate::util::escape_html(&lang)).into())
            }
        }
        Event::End(TagEnd::CodeBlock) => {
            in_code = false;
            Event::Html("</code></pre>\n".into())
        }
        Event::Text(t) if in_code => Event::Html(crate::util::escape_html(&t).into()),
        other => other,
    });
    let mut out = String::new();
    html::push_html(&mut out, events);
    out
}

static ANY_SHORTCODE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{\{[^{}]*\}\}").unwrap());
static FENCED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)```.*?```").unwrap());
static INLINE_CODE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"`[^`]*`").unwrap());
static TAGS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]+>").unwrap());
static IMAGES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"!\[[^\]]*\]\([^)]*\)").unwrap());
static LINKS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[([^\]]*)\]\([^)]*\)").unwrap());
static LINE_MARKERS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^[#>\-\*\s]+").unwrap());
static EMPHASIS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[*_~`>#]").unwrap());
static WHITESPACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());
static LAST_WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+\S*$").unwrap());

/// Plain-text excerpt of a markdown body for `<meta description>` and list
/// blurbs: markdown stripped, whitespace collapsed, cut on a word boundary.
/// The same steps, in the same order, as `Blog.Content.excerpt/2`.
pub fn excerpt(body: &str, max: usize) -> String {
    let t = ANY_SHORTCODE.replace_all(body, " ");
    let t = FENCED.replace_all(&t, " ");
    let t = INLINE_CODE.replace_all(&t, " ");
    let t = TAGS.replace_all(&t, " ");
    let t = IMAGES.replace_all(&t, " ");
    let t = LINKS.replace_all(&t, "$1");
    let t = LINE_MARKERS.replace_all(&t, " ");
    let t = EMPHASIS.replace_all(&t, "");
    let t = WHITESPACE.replace_all(&t, " ");
    let text = t.trim();
    if text.chars().count() <= max {
        return text.to_string();
    }
    let cut: String = text.chars().take(max).collect();
    format!("{}…", LAST_WORD.replace(&cut, ""))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Db, APP_MIGRATIONS};

    fn input(title: &str, slug: &str) -> PostInput {
        PostInput { title: Some(title.into()), slug: Some(slug.into()), ..Default::default() }
    }

    #[test]
    fn create_update_and_validate() {
        let db = Db::temp(APP_MIGRATIONS);
        let conn = db.write();
        let p = create(&conn, PostInput { published_at: Some("2026-08-30".into()), ..input("Hello", "hello") }).unwrap();
        assert_eq!(p.kind, "post");
        assert!(p.published);
        assert_eq!(p.published_at, NaiveDate::from_ymd_opt(2026, 8, 30));
        assert!(parse_timestamp(&p.inserted_at).is_some());
        // Stored the way Ecto stores them.
        let raw: (String, i64) =
            conn.query_row("SELECT published_at, published FROM posts WHERE id = ?1", [p.id], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!(raw, ("2026-08-30".to_string(), 1));

        let err = create(&conn, input("Again", "hello")).unwrap_err();
        assert_eq!(err.to_string(), "slug has already been taken");
        let err = create(&conn, input("", "Bad Slug")).unwrap_err();
        assert_eq!(err.to_string(), "title can't be blank; slug must be lowercase letters, numbers, and hyphens only");

        let up = update(&conn, p.id, PostInput { body: Some("new body".into()), category: Some("".into()), ..Default::default() }).unwrap();
        assert_eq!(up.body, "new body");
        assert_eq!(up.title, "Hello");
        assert_eq!(up.category, None);
        assert!(delete(&conn, p.id).unwrap());
        assert!(get(&conn, p.id).unwrap().is_none());
    }

    #[test]
    fn reads_rows_written_by_ecto() {
        let db = Db::temp(APP_MIGRATIONS);
        let conn = db.write();
        conn.execute(
            "INSERT INTO posts (title, slug, body, kind, published, category, tags, published_at, inserted_at, updated_at)
             VALUES ('T', 't', 'b', 'note', 1, NULL, 'rust, elixir', '2021-04-03', '2021-04-03T10:00:00', '2021-04-03 10:00:00.123')",
            [],
        )
        .unwrap();
        let p = get_published_by_slug(&conn, "t").unwrap().unwrap();
        assert_eq!(p.path(), "/notes/t");
        assert_eq!(p.label().as_deref(), Some("rust"));
        assert!(parse_timestamp(&p.updated_at).is_some());
    }

    #[test]
    fn markdown_matches_earmark_conventions() {
        let html = render_markdown("Use `mix test` \"now\"\n\n```elixir\nIO.puts(\"<hi>\")\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n");
        assert!(html.contains("<code class=\"inline\">mix test</code>"), "{html}");
        assert!(html.contains("\u{201c}now\u{201d}"), "smart quotes: {html}");
        assert!(html.contains("<pre><code class=\"elixir\">IO.puts(&quot;&lt;hi&gt;&quot;)\n</code></pre>"), "{html}");
        assert!(html.contains("<table>"), "{html}");
        let yt = render_markdown("{{ youtube(id=\"xbeH4Dogn2A\") }}");
        assert!(yt.contains("youtube-nocookie.com/embed/xbeH4Dogn2A"), "{yt}");
        let evil = render_markdown("{{ youtube(id=\"x\\\" onload=\\\"y\") }}");
        assert!(!evil.contains("iframe"), "{evil}");
    }

    #[test]
    fn excerpts() {
        let body = "# Title\n\nSome **bold** [link](http://x) and `code`.\n\n```\nblock\n```\n![img](a.png) {{ youtube(id=\"a\") }} <b>hi</b>";
        assert_eq!(excerpt(body, 160), "Title Some bold link and . hi");
        let long = "word ".repeat(50);
        let e = excerpt(&long, 12);
        assert_eq!(e, "word word…");
        assert_eq!(excerpt("", 10), "");
    }

    #[test]
    fn slugs() {
        assert_eq!(slugify("Advice for new Managers!"), "advice-for-new-managers");
        assert_eq!(slugify("  Rust & Elm  "), "rust-elm");
    }
}
