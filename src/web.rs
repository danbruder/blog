//! HTTP: routes, the server-rendered public pages, feeds, redirects, the
//! analytics beacon, kudos, and admin login. Everything Google indexes is
//! plain HTML from here; Elm only runs on `/admin` and the games.

use crate::analytics::{Event, PAGE_VIEW};
use crate::app::App;
use crate::content::{self, Post};
use crate::{admin, assets, feeds, games, mcp, sea, util};
use askama::Template;
use axum::{
    extract::{ConnectInfo, Path, Request, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri},
    middleware::{self, Next},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
    Form, Json, Router,
};
use chrono::Datelike;
use serde::Deserialize;
use std::net::SocketAddr;

pub const SITE_TITLE: &str = "Dan Bruder | Engineering Director";
pub const DEFAULT_DESCRIPTION: &str =
    "Dan Bruder, engineering director working on making reality capture easy. Notes on software, engineering management, and side projects.";

pub const ADMIN_COOKIE: &str = "blog_admin";
/// Set on every browser that has ever logged in as admin, never cleared:
/// those browsers' visits aren't counted (same as the Elixir `admin_seen`).
pub const ADMIN_SEEN_COOKIE: &str = "blog_admin_seen";
pub const KUDOS_COOKIE: &str = "blog_kudos";
const ADMIN_SESSION_SECS: i64 = 60 * 60 * 24 * 30;
const FIVE_YEARS: i64 = 60 * 60 * 24 * 365 * 5;

/// The 36 old `/blog/:slug` URLs that moved to `/notes/:slug` in the
/// 2026-07 notes split. They 301 forever.
pub const MOVED_TO_NOTES: &[&str] = &[
    "typeerror-require-is-not-a-function-webpack-faunadb",
    "installing-react-easy-chart",
    "installing-golang-1-9-on-raspberry-pi-3b",
    "reload-environment-variables-on-windows",
    "find-the-pid-of-a-process-by-specific-port",
    "how-to-delete-a-git-tag",
    "syntax-checking-in-vim-for-rust",
    "set-up-correct-node-version-on-netlify",
    "creating-a-paginated-blog-list-in-gatsbyjs",
    "error-22001-string-data-right-truncation-value-too-long-for-type-character",
    "how-to-use-elixirs-with-statement",
    "example-using-dynamic-supervision-in-elixir-otp",
    "running-specific-tests-in-elixir",
    "free-up-space-by-removing-node-modules-recursively",
    "default-value-for-a-field-in-changeset-use-ecto-schema-default",
    "add-a-twitter-share-link-to-a-gatsby-blog",
    "is-tsop6-the-same-as-sot23-6",
    "infusionsoft-how-to-find-a-list-of-contacts-that-finished-a-sequence",
    "what-is-the-alpine-equivalent-to-build-essential",
    "store-json-blob-in-postgres-with-diesel",
    "elm-compiler-map-given-key-is-not-an-element-in-the-map",
    "pattern-matching-multiple-variants-in-rust",
    "rust-enums-as-constructors",
    "using-any-to-bind-a-where-in-diesel-sql-query",
    "using-a-shared-future-to-wait-on-a-remote-resource-from-multiple-tasks-in",
    "how-to-return-a-warp-filter-from-a-function-in-rust",
    "enable-vim-mode-in-xcode-13",
    "how-to-create-a-postgres-database-that-has-an-upper-case-letter-in-the-name",
    "invalid-tls-option-server-name-indication",
    "what-is-cte-in-postgres",
    "delete-files-older-than-7-days-with-bash",
    "difference-between-debouncing-and-throttling-rxjs",
    "creating-a-dynamic-background-image-with-css-painting-api",
    "js-equivalent-of-jquery-ready",
    "elixir-ls-and-coc-elixir-setup-on-macos",
    "where-is-info-plist-in-swiftui-project",
];

pub fn router(app: App) -> Router {
    Router::new()
        .route("/", get(writing))
        .route("/writing", get(writing))
        .route("/blog/{slug}", get(blog_post))
        .route("/notes", get(notes))
        .route("/notes/{slug}", get(note))
        .route("/podcasts", get(podcasts))
        .route("/projects", get(projects))
        .route("/games", get(games_index))
        .route("/games/snake", get(|s, h| game_page(s, h, "snake", "Snake")))
        .route("/games/sand", get(|s, h| game_page(s, h, "sand", "Sand")))
        .route("/sea", get(sea_page))
        .route("/sea/islands.json", get(sea::islands))
        .route("/snake", get(|| async { Redirect::permanent("/games/snake") }))
        .route("/rpsb", get(rpsb))
        .route("/rss.xml", get(feeds::rss))
        .route("/feed.xml", get(feeds::rss))
        .route("/atom.xml", get(|| async { Redirect::permanent("/rss.xml") }))
        .route("/sitemap.xml", get(feeds::sitemap))
        .route("/healthz", get(|| async { Json(serde_json::json!({"status": "ok"})) }))
        .route("/version", get(|| async { ([(header::CACHE_CONTROL, "no-store")], assets::BUILD) }))
        .route("/e", post(beacon))
        .route("/e/ping", post(ping))
        .route("/kudos", post(kudos))
        .route("/admin/login", get(login_page).post(login))
        .route("/admin/logout", post(logout).delete(logout).get(logout))
        .route("/admin", get(|s, h| admin_page(s, h, "posts", 0)))
        .route("/admin/posts/new", get(|s, h| admin_page(s, h, "new", 0)))
        .route("/admin/posts/{id}/edit", get(admin_edit))
        .route("/admin/viewers", get(|s, h| admin_page(s, h, "viewers", 0)))
        .route("/admin/analytics", get(|s, h| admin_page(s, h, "analytics", 0)))
        .route("/rpc/{method}", post(admin::rpc))
        .route("/mcp", post(mcp::handle))
        .route("/ws/snake", get(games::snake::ws))
        .route("/ws/sand", get(games::sand::ws))
        .route("/ws/sea", get(sea::ws))
        .fallback(fallback)
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        .with_state(app)
}

/// Runs on every request: strips trailing slashes (301, like a canonical
/// URL should), refuses cross-site writes, and marks the shadow copy
/// `noindex`.
async fn guard(State(app): State<App>, req: Request, next: Next) -> Response {
    let path = req.uri().path();
    if path.len() > 1 && path.ends_with('/') && req.method() == Method::GET {
        let trimmed = path.trim_end_matches('/');
        let to = match req.uri().query() {
            Some(q) => format!("{trimmed}?{q}"),
            None => trimmed.to_string(),
        };
        return Redirect::permanent(if to.is_empty() { "/" } else { &to }).into_response();
    }
    if !matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS) && path != "/mcp" && !same_origin(req.headers()) {
        return (StatusCode::FORBIDDEN, "cross-site request refused").into_response();
    }
    let mut res = next.run(req).await;
    if app.cfg.noindex {
        res.headers_mut().insert("x-robots-tag", HeaderValue::from_static("noindex, nofollow"));
    }
    res
}

/// Browsers always send `Origin` on cross-site POSTs; when it's there it
/// has to be this host.
fn same_origin(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) else { return true };
    let host = headers.get("x-forwarded-host").or(headers.get(header::HOST)).and_then(|v| v.to_str().ok());
    match (url::Url::parse(origin).ok(), host) {
        (Some(o), Some(h)) => {
            let o_host = match o.port() {
                Some(p) => format!("{}:{p}", o.host_str().unwrap_or_default()),
                None => o.host_str().unwrap_or_default().to_string(),
            };
            o_host.eq_ignore_ascii_case(h)
        }
        _ => false,
    }
}

// ---------------------------------------------------------------- layout

pub struct NavItem {
    pub label: &'static str,
    pub href: &'static str,
    pub count: String,
    pub active: bool,
}

/// Everything `base.html` and `site.html` need.
pub struct Layout {
    pub title: String,
    pub description: String,
    pub canonical_url: String,
    pub og_image: String,
    pub noindex: bool,
    pub build: &'static str,
    /// "1" if this browser's page views should be counted.
    pub track: &'static str,
    pub nav: Vec<NavItem>,
    pub viewers: usize,
    pub admin: bool,
    pub year: i32,
    pub flash: Option<String>,
    /// Whether Turbo Drive handles navigation on this page (see
    /// `turbo_drive`).
    pub turbo: bool,
}

/// Public content pages navigate with Turbo Drive (fetch + body swap, no
/// full reload). The Elm pages (admin, games), the Sea and /rpsb own their
/// page lifecycle (websockets, inline boot scripts), so they always get a
/// full page load. Keep in step with `FULL_LOAD` in assets/js/app.js.
pub fn turbo_drive(path: &str) -> bool {
    !(path == "/admin" || path.starts_with("/admin/") || path.starts_with("/games/") || path == "/sea" || path == "/rpsb")
}

pub fn is_admin(app: &App, headers: &HeaderMap) -> bool {
    app.signer
        .read(headers, ADMIN_COOKIE)
        .and_then(|v| v.parse::<i64>().ok())
        .is_some_and(|expires| expires > chrono::Utc::now().timestamp())
}

pub fn admin_seen(app: &App, headers: &HeaderMap) -> bool {
    app.signer.read(headers, ADMIN_SEEN_COOKIE).is_some() || is_admin(app, headers)
}

fn pad(n: i64) -> String {
    format!("{n:02}")
}

pub fn layout(app: &App, headers: &HeaderMap, path: &str, title: Option<String>, description: Option<String>) -> Layout {
    let conn = app.db.read();
    let posts = content::count_published(&conn, "post").unwrap_or(0);
    let notes = content::count_published(&conn, "note").unwrap_or(0);
    drop(conn);
    let active = |href: &str| {
        if href == "/writing" {
            path == "/" || path == "/writing" || path.starts_with("/blog")
        } else {
            path == href || path.starts_with(&format!("{href}/"))
        }
    };
    let nav = [
        ("Writing", "/writing", pad(posts)),
        ("Notes", "/notes", pad(notes)),
        ("Podcasts", "/podcasts", "01".to_string()),
        ("Projects", "/projects", "—".to_string()),
        ("Games", "/games", "02".to_string()),
    ]
    .into_iter()
    .map(|(label, href, count)| NavItem { label, href, count, active: active(href) })
    .collect();
    Layout {
        title: title.unwrap_or_else(|| SITE_TITLE.to_string()),
        description: description.filter(|d| !d.is_empty()).unwrap_or_else(|| DEFAULT_DESCRIPTION.to_string()),
        canonical_url: format!("{}{path}", app.cfg.site_url),
        og_image: format!("{}/images/my-face-new.jpg", app.cfg.site_url),
        noindex: app.cfg.noindex,
        build: assets::BUILD,
        track: if admin_seen(app, headers) { "0" } else { "1" },
        nav,
        viewers: app.presence.count(),
        admin: is_admin(app, headers),
        year: chrono::Utc::now().year(),
        flash: None,
        turbo: turbo_drive(path),
    }
}

pub fn render<T: Template>(t: T) -> Response {
    match t.render() {
        Ok(html) => Html(html).into_response(),
        Err(e) => {
            tracing::error!(error = %e, "template failed");
            (StatusCode::INTERNAL_SERVER_ERROR, "Something went wrong").into_response()
        }
    }
}

// ----------------------------------------------------------------- pages

pub struct DateText {
    pub iso: String,
    pub long: String,
}

pub struct ListItem {
    pub href: String,
    pub title: String,
    pub blurb: String,
    pub day: String,
    pub date: Option<DateText>,
    pub tag: Option<String>,
}

impl ListItem {
    fn from(p: &Post) -> ListItem {
        ListItem {
            href: p.path(),
            title: p.title.clone(),
            blurb: content::excerpt(&p.body, 120),
            day: p.published_at.map(|d| d.format("%b %-d").to_string()).unwrap_or_default(),
            date: p.published_at.map(|d| DateText { iso: d.format("%Y-%m-%d").to_string(), long: d.format("%b %-d %Y").to_string() }),
            tag: p.label(),
        }
    }
}

pub struct YearGroup {
    pub year: i32,
    pub posts: Vec<ListItem>,
}

#[derive(Template)]
#[template(path = "writing.html")]
struct WritingPage {
    l: Layout,
    groups: Vec<YearGroup>,
}

async fn writing(State(app): State<App>, headers: HeaderMap, uri: Uri) -> Response {
    let posts = content::list_published(&app.db.read(), "post").unwrap_or_default();
    let mut groups: Vec<YearGroup> = Vec::new();
    for p in &posts {
        let year = p.published_at.map(|d| d.year()).unwrap_or(0);
        match groups.iter_mut().find(|g| g.year == year) {
            Some(g) => g.posts.push(ListItem::from(p)),
            None => groups.push(YearGroup { year, posts: vec![ListItem::from(p)] }),
        }
    }
    groups.sort_by_key(|g| std::cmp::Reverse(g.year));
    render(WritingPage { l: layout(&app, &headers, uri.path(), Some("Writing | Dan Bruder".into()), None), groups })
}

#[derive(Template)]
#[template(path = "notes.html")]
struct NotesPage {
    l: Layout,
    notes: Vec<ListItem>,
}

async fn notes(State(app): State<App>, headers: HeaderMap) -> Response {
    let notes = content::list_published(&app.db.read(), "note").unwrap_or_default();
    render(NotesPage {
        l: layout(&app, &headers, "/notes", Some("Notes | Dan Bruder".into()), None),
        notes: notes.iter().map(ListItem::from).collect(),
    })
}

#[derive(Template)]
#[template(path = "post.html")]
struct PostPage {
    l: Layout,
    post: Post,
    path: String,
    date: Option<String>,
    reading_minutes: i64,
    body_html: String,
    stats: crate::analytics::PostStats,
    views_all_time: String,
    views_last_week: String,
    kudos_given: bool,
    back_href: &'static str,
    back_label: &'static str,
}

async fn blog_post(State(app): State<App>, headers: HeaderMap, Path(slug): Path<String>) -> Response {
    // Only when it isn't a post now: one of these was turned back into a
    // post, and redirecting it anyway looped with show_post's redirect.
    if MOVED_TO_NOTES.contains(&slug.as_str()) {
        let is_post = content::get_published_by_slug(&app.db.read(), &slug).ok().flatten().is_some_and(|p| p.kind == "post");
        if !is_post {
            return Redirect::permanent(&format!("/notes/{slug}")).into_response();
        }
    }
    show_post(app, headers, &format!("/blog/{slug}"), &slug).await
}

async fn note(State(app): State<App>, headers: HeaderMap, Path(slug): Path<String>) -> Response {
    show_post(app, headers, &format!("/notes/{slug}"), &slug).await
}

pub fn kudos_given(app: &App, headers: &HeaderMap) -> Vec<String> {
    app.signer.read(headers, KUDOS_COOKIE).and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default()
}

/// Either route serves any published post by slug, as before; views and
/// kudos are keyed by the post's own path (`Post::path`).
async fn show_post(app: App, headers: HeaderMap, path: &str, slug: &str) -> Response {
    let Some(post) = content::get_published_by_slug(&app.db.read(), slug).ok().flatten() else {
        return not_found(&app, &headers, path);
    };
    let post_path = post.path();
    // A post asked for under /notes (or a note under /blog): one URL per
    // page, so send readers and crawlers to the real one.
    if post_path != path {
        return Redirect::permanent(&post_path).into_response();
    }
    let stats = app.analytics.post_stats(&post_path).await;
    let is_note = post.kind == "note";
    render(PostPage {
        l: layout(&app, &headers, path, Some(post.title.clone()), Some(content::excerpt(&post.body, 160))),
        date: post.published_at.map(|d| d.format("%b %-d %Y").to_string()),
        reading_minutes: post.reading_minutes(),
        body_html: content::render_markdown(&post.body),
        views_all_time: util::format_count(stats.views_all_time),
        views_last_week: util::format_count(stats.views_last_week),
        stats,
        kudos_given: kudos_given(&app, &headers).contains(&post_path),
        path: post_path,
        back_href: if is_note { "/notes" } else { "/writing" },
        back_label: if is_note { "notes" } else { "writing" },
        post,
    })
}

#[derive(Template)]
#[template(path = "not_found.html")]
struct NotFoundPage {
    l: Layout,
}

/// A real 404 (the Elixir app redirected unknown slugs to the home page
/// with a flash, which search engines read as a soft 404).
pub fn not_found(app: &App, headers: &HeaderMap, path: &str) -> Response {
    let mut l = layout(app, headers, path, Some("Not found | Dan Bruder".into()), None);
    l.track = "0";
    let mut res = render(NotFoundPage { l });
    *res.status_mut() = StatusCode::NOT_FOUND;
    res
}

async fn fallback(State(app): State<App>, headers: HeaderMap, uri: Uri) -> Response {
    if let Some(res) = assets::serve(uri.path(), &headers) {
        return res;
    }
    not_found(&app, &headers, uri.path())
}

#[derive(Template)]
#[template(path = "podcasts.html")]
struct PodcastsPage {
    l: Layout,
}

async fn podcasts(State(app): State<App>, headers: HeaderMap) -> Response {
    render(PodcastsPage { l: layout(&app, &headers, "/podcasts", Some("Podcasts | Dan Bruder".into()), None) })
}

#[derive(Template)]
#[template(path = "projects.html")]
struct ProjectsPage {
    l: Layout,
}

async fn projects(State(app): State<App>, headers: HeaderMap) -> Response {
    render(ProjectsPage { l: layout(&app, &headers, "/projects", Some("Projects | Dan Bruder".into()), None) })
}

pub struct GameCard {
    pub name: &'static str,
    pub kind: &'static str,
    pub href: &'static str,
    pub slot: &'static str,
    pub fill: &'static str,
    pub desc: &'static str,
}

#[derive(Template)]
#[template(path = "games.html")]
struct GamesPage {
    l: Layout,
    games: Vec<GameCard>,
}

async fn games_index(State(app): State<App>, headers: HeaderMap) -> Response {
    let games = vec![
        GameCard {
            name: "SNAKE",
            kind: "Multiplayer",
            href: "/games/snake",
            slot: "snake board capture",
            fill: "repeating-linear-gradient(90deg,var(--color-paper-2) 0 10px,var(--color-paper-3) 10px 20px)",
            desc: "A single global board. Everyone who opens the page is a snake in the same game. No lobby, no rounds, just whatever is happening right now.",
        },
        GameCard {
            name: "SAND",
            kind: "Sandbox",
            href: "/games/sand",
            slot: "falling sand capture",
            fill: "repeating-linear-gradient(45deg,var(--color-paper-2) 0 10px,var(--color-paper-3) 10px 20px)",
            desc: "A shared falling-sand sandbox. Paint sand, water and fire, and watch what the other people on the page are doing to it.",
        },
    ];
    render(GamesPage { l: layout(&app, &headers, "/games", Some("Games | Dan Bruder".into()), None), games })
}

#[derive(Template)]
#[template(path = "game.html")]
struct GamePage {
    l: Layout,
    page: &'static str,
    game_name: &'static str,
}

async fn game_page(State(app): State<App>, headers: HeaderMap, page: &'static str, name: &'static str) -> Response {
    render(GamePage { l: layout(&app, &headers, &format!("/games/{page}"), Some(name.to_string()), None), page, game_name: name })
}

#[derive(Template)]
#[template(path = "sea.html")]
struct SeaPage {
    l: Layout,
}

async fn sea_page(State(app): State<App>, headers: HeaderMap) -> Response {
    render(SeaPage { l: layout(&app, &headers, "/sea", Some("Explore in 3D | Dan Bruder".into()), None) })
}

#[derive(Template)]
#[template(path = "rpsb.html")]
struct RpsbPage {
    l: Layout,
}

async fn rpsb(State(app): State<App>, headers: HeaderMap) -> Response {
    render(RpsbPage { l: layout(&app, &headers, "/rpsb", Some("Rock Paper Scissors Boat".into()), None) })
}

// ---------------------------------------------------- beacon and presence

#[derive(Deserialize)]
struct Beacon {
    path: String,
    #[serde(default)]
    referrer: Option<String>,
    #[serde(default)]
    sid: Option<String>,
}

fn clip(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// A page view, sent by app.js once the page has loaded — so, like the
/// LiveView websocket the Elixir app counted on, only browsers that run
/// JavaScript are counted, never plain crawlers. Also a presence beat.
async fn beacon(
    State(app): State<App>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(b): Json<Beacon>,
) -> Response {
    let path = clip(&b.path, 300);
    if !path.starts_with('/') {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let country = crate::geo::country(util::client_ip(&headers, Some(peer)));
    let sid = b.sid.as_deref().map(|s| clip(s, 64));
    if !admin_seen(&app, &headers) {
        app.analytics.track(Event::new(PAGE_VIEW, Some(path.clone()), b.referrer.map(|r| clip(&r, 1000)), sid.clone(), country.clone()));
    }
    let viewers = match &sid {
        Some(sid) => app.presence.beat(sid, &path, country),
        None => app.presence.count(),
    };
    Json(serde_json::json!({"viewers": viewers})).into_response()
}

#[derive(Deserialize)]
struct Ping {
    path: String,
    sid: String,
    /// Sent (with `keepalive`) when the tab goes away.
    #[serde(default)]
    leave: bool,
}

async fn ping(State(app): State<App>, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, Json(p): Json<Ping>) -> Response {
    if p.leave {
        app.presence.leave(&clip(&p.sid, 64));
        return StatusCode::NO_CONTENT.into_response();
    }
    let country = crate::geo::country(util::client_ip(&headers, Some(peer)));
    let viewers = app.presence.beat(&clip(&p.sid, 64), &clip(&p.path, 300), country);
    Json(serde_json::json!({"viewers": viewers})).into_response()
}

// ------------------------------------------------------------------ kudos

#[derive(Deserialize)]
struct KudosReq {
    path: Option<String>,
    #[serde(default)]
    session_id: Option<String>,
}

/// A reader held the thumbs-up for 3 seconds. Once per browser per post,
/// remembered in a signed cookie (a courtesy, not a security boundary).
async fn kudos(State(app): State<App>, headers: HeaderMap, Json(k): Json<KudosReq>) -> Response {
    let Some(path) = k.path.filter(|p| (p.starts_with("/blog/") || p.starts_with("/notes/")) && p.len() < 300) else {
        return (StatusCode::BAD_REQUEST, Json(serde_json::json!({"error": "invalid path"}))).into_response();
    };
    let mut given = kudos_given(&app, &headers);
    let already = given.contains(&path);
    if !already {
        app.analytics.track(Event::new(crate::analytics::KUDOS, Some(path.clone()), None, k.session_id.map(|s| clip(&s, 64)), None));
    }
    let stats = app.analytics.post_stats(&path).await;
    let mut res = Json(serde_json::json!({"kudos": stats.kudos, "already": already})).into_response();
    if !already {
        given.push(path);
        // Keep the cookie well under 4 KB.
        while serde_json::to_string(&given).map(|s| s.len()).unwrap_or(0) > 2_500 {
            given.remove(0);
        }
        let v = serde_json::to_string(&given).unwrap_or_default();
        res.headers_mut().append(header::SET_COOKIE, app.signer.set_cookie(KUDOS_COOKIE, &v, FIVE_YEARS, app.cfg.secure_cookies));
    }
    res
}

// ------------------------------------------------------------ admin login

#[derive(Template)]
#[template(path = "login.html")]
struct LoginPage {
    l: Layout,
    error: Option<String>,
}

async fn login_page(State(app): State<App>, headers: HeaderMap) -> Response {
    if is_admin(&app, &headers) {
        return Redirect::to("/admin").into_response();
    }
    let mut l = layout(&app, &headers, "/admin/login", Some("Admin login".into()), None);
    l.track = "0";
    render(LoginPage { l, error: None })
}

#[derive(Deserialize)]
struct LoginForm {
    password: String,
}

async fn login(State(app): State<App>, headers: HeaderMap, Form(f): Form<LoginForm>) -> Response {
    let ok = app.cfg.admin_password.as_deref().is_some_and(|pw| util::constant_time_eq(pw, &f.password));
    if !ok {
        // Slow down guessing a little.
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        let mut l = layout(&app, &headers, "/admin/login", Some("Admin login".into()), None);
        l.track = "0";
        let mut res = render(LoginPage { l, error: Some("Incorrect password".into()) });
        *res.status_mut() = StatusCode::UNAUTHORIZED;
        return res;
    }
    let expires = (chrono::Utc::now().timestamp() + ADMIN_SESSION_SECS).to_string();
    let mut res = Redirect::to("/admin").into_response();
    let h = res.headers_mut();
    h.append(header::SET_COOKIE, app.signer.set_cookie(ADMIN_COOKIE, &expires, ADMIN_SESSION_SECS, app.cfg.secure_cookies));
    h.append(header::SET_COOKIE, app.signer.set_cookie(ADMIN_SEEN_COOKIE, "1", FIVE_YEARS, app.cfg.secure_cookies));
    res
}

async fn logout(State(app): State<App>) -> Response {
    let mut res = Redirect::to("/").into_response();
    res.headers_mut().append(header::SET_COOKIE, app.signer.set_cookie(ADMIN_COOKIE, "", 0, app.cfg.secure_cookies));
    res
}

#[derive(Template)]
#[template(path = "admin.html")]
struct AdminPage {
    l: Layout,
    page: &'static str,
    id: i64,
}

async fn admin_page(State(app): State<App>, headers: HeaderMap, page: &'static str, id: i64) -> Response {
    if !is_admin(&app, &headers) {
        return Redirect::to("/admin/login").into_response();
    }
    let title = match page {
        "new" => "New post",
        "edit" => "Edit post",
        "viewers" => "Viewers",
        "analytics" => "Analytics",
        _ => "Admin",
    };
    let mut l = layout(&app, &headers, "/admin", Some(title.into()), None);
    l.track = "0";
    l.noindex = true;
    render(AdminPage { l, page, id })
}

async fn admin_edit(state: State<App>, headers: HeaderMap, Path(id): Path<i64>) -> Response {
    admin_page(state, headers, "edit", id).await
}
