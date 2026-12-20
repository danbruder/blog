//! Route-level tests: what Google, feed readers, the admin and the
//! beacon see, end to end through the real router.

use crate::app::App;
use crate::content::{self, PostInput};
use crate::web;
use axum::{
    body::Body,
    extract::connect_info::MockConnectInfo,
    http::{header, Request, StatusCode},
    Router,
};
use http_body_util::BodyExt;
use std::net::SocketAddr;
use tower::ServiceExt;

fn seed(app: &App) {
    let conn = app.db.write();
    let post = |title: &str, slug: &str, kind: &str, published: bool, date: &str| PostInput {
        title: Some(title.into()),
        slug: Some(slug.into()),
        body: Some(format!("Hello from **{title}**. It's \"quoted\".\n\n```rust\nfn main() {{}}\n```\n")),
        kind: Some(kind.into()),
        published: Some(published),
        category: None,
        tags: Some("rust".into()),
        published_at: Some(date.into()),
    };
    content::create(&conn, post("First post", "first-post", "post", true, "2026-01-02")).unwrap();
    content::create(&conn, post("Draft", "draft", "post", false, "2026-02-02")).unwrap();
    content::create(&conn, post("A note", "a-note", "note", true, "2026-03-04")).unwrap();
}

fn router(app: &App) -> Router {
    web::router(app.clone()).layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 9))))
}

struct Res {
    status: StatusCode,
    headers: axum::http::HeaderMap,
    body: String,
}

async fn send(app: &App, req: Request<Body>) -> Res {
    let res = router(app).oneshot(req).await.unwrap();
    let status = res.status();
    let headers = res.headers().clone();
    let body = String::from_utf8_lossy(&res.into_body().collect().await.unwrap().to_bytes()).to_string();
    Res { status, headers, body }
}

async fn get(app: &App, path: &str) -> Res {
    send(app, Request::get(path).header(header::HOST, "danbruder.com").body(Body::empty()).unwrap()).await
}

async fn post_json(app: &App, path: &str, body: serde_json::Value, cookie: Option<&str>) -> Res {
    let mut req = Request::post(path).header(header::HOST, "danbruder.com").header(header::CONTENT_TYPE, "application/json");
    if let Some(c) = cookie {
        req = req.header(header::COOKIE, c);
    }
    send(app, req.body(Body::from(body.to_string())).unwrap()).await
}

fn location(r: &Res) -> &str {
    r.headers.get(header::LOCATION).and_then(|v| v.to_str().ok()).unwrap_or_default()
}

async fn login(app: &App) -> String {
    let r = send(
        app,
        Request::post("/admin/login")
            .header(header::HOST, "danbruder.com")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from("password=pw"))
            .unwrap(),
    )
    .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    r.headers
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|v| v.to_str().unwrap().split(';').next().unwrap().to_string())
        .collect::<Vec<_>>()
        .join("; ")
}

#[tokio::test]
async fn public_pages_are_server_rendered_for_search_engines() {
    let app = App::test();
    seed(&app);

    let home = get(&app, "/").await;
    assert_eq!(home.status, StatusCode::OK);
    assert!(home.body.contains("First post"));
    assert!(!home.body.contains("Draft"), "drafts never show");
    assert!(home.body.contains(r#"<link rel="canonical" href="https://danbruder.com/" />"#), "{}", &home.body[..2000.min(home.body.len())]);

    let post = get(&app, "/blog/first-post").await;
    assert_eq!(post.status, StatusCode::OK);
    assert!(post.body.contains("<title>First post"));
    assert!(post.body.contains(r#"href="https://danbruder.com/blog/first-post""#));
    assert!(post.body.contains("<strong>First post</strong>"));
    assert!(post.body.contains("It’s “quoted”"), "smart punctuation like Earmark");
    assert!(post.body.contains(r#"<code class="rust">"#));
    assert!(post.body.contains(r#"property="og:title""#));
    assert!(!post.body.contains("noindex"));
    assert!(!post.body.contains("phx-"), "no LiveView left");

    assert_eq!(get(&app, "/notes/a-note").await.status, StatusCode::OK);
    assert!(get(&app, "/notes").await.body.contains("A note"));
    for page in ["/writing", "/podcasts", "/projects", "/games", "/games/snake", "/games/sand", "/sea", "/rpsb"] {
        assert_eq!(get(&app, page).await.status, StatusCode::OK, "{page}");
    }
}

#[tokio::test]
async fn turbo_drive_only_on_content_pages() {
    let app = App::test();
    seed(&app);
    let reload = r#"<meta name="turbo-visit-control" content="reload" />"#;
    for page in ["/", "/writing", "/blog/first-post", "/notes", "/notes/a-note", "/podcasts", "/projects", "/games", "/no/such/page"] {
        let r = get(&app, page).await;
        assert!(!r.body.contains(reload) && !r.body.contains(r#"data-turbo="false""#), "{page} should use Turbo");
    }
    for page in ["/games/snake", "/games/sand", "/sea", "/rpsb", "/admin/login"] {
        let r = get(&app, page).await;
        assert!(r.body.contains(reload) && r.body.contains(r#"data-turbo="false""#), "{page} should full-load");
    }
}

#[tokio::test]
async fn missing_pages_drafts_and_old_urls() {
    let app = App::test();
    seed(&app);
    assert_eq!(get(&app, "/blog/draft").await.status, StatusCode::NOT_FOUND);
    assert_eq!(get(&app, "/blog/nope").await.status, StatusCode::NOT_FOUND);
    assert_eq!(get(&app, "/no/such/page").await.status, StatusCode::NOT_FOUND);
    let wrong = get(&app, "/notes/first-post").await;
    assert!(wrong.status.is_redirection(), "a post asked for as a note");
    assert_eq!(location(&wrong), "/blog/first-post");

    let moved = get(&app, "/blog/how-to-delete-a-git-tag").await;
    assert!(moved.status.is_redirection());
    assert_eq!(location(&moved), "/notes/how-to-delete-a-git-tag");

    // A moved slug that is a post again serves under /blog, no loop.
    content::create(
        &app.db.write(),
        PostInput {
            title: Some("Paint".into()),
            slug: Some("creating-a-dynamic-background-image-with-css-painting-api".into()),
            body: Some("x".into()),
            kind: Some("post".into()),
            published: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(get(&app, "/blog/creating-a-dynamic-background-image-with-css-painting-api").await.status, StatusCode::OK);
    let back = get(&app, "/notes/creating-a-dynamic-background-image-with-css-painting-api").await;
    assert_eq!(location(&back), "/blog/creating-a-dynamic-background-image-with-css-painting-api");

    let slash = get(&app, "/blog/first-post/").await;
    assert!(slash.status.is_redirection());
    assert_eq!(location(&slash), "/blog/first-post");
    assert_eq!(location(&get(&app, "/snake").await), "/games/snake");
    assert_eq!(location(&get(&app, "/atom.xml").await), "/rss.xml");
}

#[tokio::test]
async fn feeds_sitemap_and_health() {
    let app = App::test();
    seed(&app);
    let rss = get(&app, "/rss.xml").await;
    assert_eq!(rss.status, StatusCode::OK);
    assert!(rss.headers[header::CONTENT_TYPE].to_str().unwrap().contains("xml"));
    assert!(rss.body.contains("https://danbruder.com/blog/first-post"));
    assert!(!rss.body.contains("/blog/draft"));
    let sitemap = get(&app, "/sitemap.xml").await;
    assert!(sitemap.body.contains("<loc>https://danbruder.com/notes/a-note</loc>"));
    assert!(!sitemap.body.contains("draft"));
    assert_eq!(get(&app, "/healthz").await.status, StatusCode::OK);
    let islands = get(&app, "/sea/islands.json").await;
    let v: serde_json::Value = serde_json::from_str(&islands.body).unwrap();
    assert!(v["islands"].as_array().unwrap().iter().any(|i| i["path"] == "/blog/first-post"));
}

#[tokio::test]
async fn beacon_counts_readers_but_not_the_admin() {
    let app = App::test();
    seed(&app);
    let r = post_json(&app, "/e", serde_json::json!({"path": "/blog/first-post", "referrer": "https://news.ycombinator.com/", "sid": "tab1"}), None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.contains(r#""viewers":1"#));
    let cookie = login(&app).await;
    post_json(&app, "/e", serde_json::json!({"path": "/blog/first-post", "sid": "tab2"}), Some(&cookie)).await;
    app.analytics.flush().await;
    let stats = app.analytics.post_stats("/blog/first-post").await;
    assert_eq!(stats.views_all_time, 1);

    // Leaving drops the reader from "reading now".
    post_json(&app, "/e/ping", serde_json::json!({"path": "/", "sid": "tab1", "leave": true}), None).await;
    assert_eq!(app.presence.count(), 1);
}

#[tokio::test]
async fn kudos_once_per_browser() {
    let app = App::test();
    seed(&app);
    let r = post_json(&app, "/kudos", serde_json::json!({"path": "/blog/first-post"}), None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.contains(r#""kudos":1"#), "{}", r.body);
    let cookie = r.headers[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap().to_string();
    let again = post_json(&app, "/kudos", serde_json::json!({"path": "/blog/first-post"}), Some(&cookie)).await;
    assert!(again.body.contains(r#""already":true"#));
    assert!(again.body.contains(r#""kudos":1"#));
    let bad = post_json(&app, "/kudos", serde_json::json!({"path": "/admin"}), None).await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn admin_needs_login_and_cross_site_writes_are_refused() {
    let app = App::test();
    seed(&app);
    let r = get(&app, "/admin").await;
    assert_eq!(location(&r), "/admin/login");
    assert_eq!(post_json(&app, "/rpc/listPosts", serde_json::json!({}), None).await.status, StatusCode::UNAUTHORIZED);

    let wrong = send(
        &app,
        Request::post("/admin/login")
            .header(header::HOST, "danbruder.com")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from("password=nope"))
            .unwrap(),
    )
    .await;
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);

    let cookie = login(&app).await;
    let list = post_json(&app, "/rpc/listPosts", serde_json::json!({}), Some(&cookie)).await;
    assert_eq!(list.status, StatusCode::OK);
    assert!(list.body.contains("draft"));
    let admin = send(&app, Request::get("/admin").header(header::COOKIE, &cookie).body(Body::empty()).unwrap()).await;
    assert_eq!(admin.status, StatusCode::OK);
    assert!(admin.body.contains("noindex"));

    let evil = send(
        &app,
        Request::post("/rpc/deletePost")
            .header(header::HOST, "danbruder.com")
            .header(header::ORIGIN, "https://evil.example")
            .header(header::COOKIE, &cookie)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"id":1}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(evil.status, StatusCode::FORBIDDEN);
    assert!(content::get(&app.db.read(), 1).unwrap().is_some());
}

#[tokio::test]
async fn mcp_requires_the_token() {
    let app = App::test();
    seed(&app);
    let call = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
    assert_eq!(post_json(&app, "/mcp", call.clone(), None).await.status, StatusCode::UNAUTHORIZED);
    let r = send(
        &app,
        Request::post("/mcp")
            .header(header::AUTHORIZATION, "Bearer mcp-token")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(call.to_string()))
            .unwrap(),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.contains("list_posts") || r.body.contains("tools"), "{}", r.body);
}

#[tokio::test]
async fn game_sockets_speak_their_protocols() {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;
    let app = App::test();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let svc = web::router(app.clone()).into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, svc).await.unwrap() });

    let (mut snake, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws/snake")).await.unwrap();
    let hello = snake.next().await.unwrap().unwrap().into_text().unwrap();
    assert!(hello.contains(r#""t":"hello""#));
    let state = snake.next().await.unwrap().unwrap().into_text().unwrap();
    assert!(state.contains(r#""players""#));

    let (mut sand, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws/sand")).await.unwrap();
    let Message::Binary(grid) = sand.next().await.unwrap().unwrap() else { panic!("grid frame") };
    assert_eq!(grid.len(), crate::games::sand::WIDTH * crate::games::sand::HEIGHT);
    sand.send(Message::Text(r#"{"t":"paint","cells":[5],"element":3}"#.into())).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert_eq!(app.sand.grid()[5], 3);

    app.presence.beat("sailor-a", "/blog/x", Some("CA".into()));
    let (mut sea, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws/sea?sid=sailor-b")).await.unwrap();
    let roster = sea.next().await.unwrap().unwrap().into_text().unwrap();
    assert!(roster.contains(r#""event":"roster""#) && roster.contains("sailor-a") && roster.contains("🇨🇦"), "{roster}");
    let bottles = sea.next().await.unwrap().unwrap().into_text().unwrap();
    assert!(bottles.contains(r#""event":"bottles""#));
    let (mut other, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws/sea?sid=sailor-c")).await.unwrap();
    other.next().await;
    other.next().await;
    let arrived = sea.next().await.unwrap().unwrap().into_text().unwrap();
    assert!(arrived.contains(r#""event":"arrived""#) && arrived.contains("sailor-c"));
    other.send(Message::Text(r#"{"event":"pos","payload":{"x":1.5,"z":-2,"h":0.3}}"#.into())).await.unwrap();
    let pos = sea.next().await.unwrap().unwrap().into_text().unwrap();
    assert!(pos.contains(r#""event":"pos""#) && pos.contains(r#""x":1.5"#), "{pos}");
    other.close(None).await.unwrap();
    let gone = sea.next().await.unwrap().unwrap().into_text().unwrap();
    assert!(gone.contains(r#""event":"gone""#), "{gone}");
}
