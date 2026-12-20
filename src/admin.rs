//! The admin RPC API behind the Elm admin pages: `POST /rpc/{method}` with
//! a JSON object body, guarded by the admin cookie. Errors are 400
//! `{"error": "..."}`; validation failures 422 `{"errors": {field: msg}}`.

use crate::analytics::StatsOpts;
use crate::app::App;
use crate::content::{self, PostInput, SaveError};
use crate::web::is_admin;
use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};

fn err(status: StatusCode, msg: impl std::fmt::Display) -> Response {
    (status, Json(json!({"error": msg.to_string()}))).into_response()
}

fn arg<T: for<'de> Deserialize<'de>>(body: &Value) -> Result<T, Response> {
    serde_json::from_value(body.clone()).map_err(|e| err(StatusCode::BAD_REQUEST, format!("bad arguments: {e}")))
}

#[derive(Deserialize)]
struct Id {
    id: i64,
}

#[derive(Deserialize)]
struct Save {
    id: Option<i64>,
    #[serde(flatten)]
    input: PostInput,
}

#[derive(Deserialize)]
struct Body {
    body: String,
}

#[derive(Deserialize)]
struct Title {
    title: String,
}

#[derive(Deserialize, Default)]
struct AnalyticsArgs {
    range: Option<String>,
    referrer: Option<String>,
    path: Option<String>,
    country: Option<String>,
}

fn post_json(p: &content::Post) -> Value {
    json!({
        "id": p.id, "title": p.title, "slug": p.slug, "body": p.body, "kind": p.kind,
        "published": p.published, "category": p.category, "tags": p.tags,
        "published_at": p.published_at.map(|d| d.format("%Y-%m-%d").to_string()),
        "updated_at": p.updated_at, "path": p.path(),
    })
}

fn save_result(r: Result<content::Post, SaveError>) -> Response {
    match r {
        Ok(p) => Json(post_json(&p)).into_response(),
        Err(SaveError::Invalid(i)) => {
            let errors: serde_json::Map<String, Value> = i.0.into_iter().map(|(f, m)| (f, Value::String(m))).collect();
            (StatusCode::UNPROCESSABLE_ENTITY, Json(json!({"errors": errors}))).into_response()
        }
        Err(SaveError::NotFound) => err(StatusCode::NOT_FOUND, "no such post"),
        Err(SaveError::Db(e)) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")),
    }
}

/// `[from, to)` in microseconds for a range key, and its trend bucket.
pub fn range_bounds(range: &str, now_us: i64) -> (i64, i64, &'static str) {
    let day = 86_400 * 1_000_000i64;
    match range {
        "24h" => (now_us - day, now_us, "hour"),
        "30d" => (now_us - 30 * day, now_us, "day"),
        "90d" => (now_us - 90 * day, now_us, "day"),
        "all" => (1_577_836_800 * 1_000_000, now_us, "month"), // 2020-01-01
        _ => (now_us - 7 * day, now_us, "day"),
    }
}

pub async fn rpc(State(app): State<App>, headers: HeaderMap, Path(method): Path<String>, body: Option<Json<Value>>) -> Response {
    if !is_admin(&app, &headers) {
        return err(StatusCode::UNAUTHORIZED, "not logged in");
    }
    let body = body.map(|b| b.0).unwrap_or_else(|| json!({}));
    match call(&app, &method, &body).await {
        Ok(r) | Err(r) => r,
    }
}

async fn call(app: &App, method: &str, body: &Value) -> Result<Response, Response> {
    let ise = |e: anyhow::Error| err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}"));
    Ok(match method {
        "listPosts" => {
            let posts = content::list_all(&app.db.read()).map_err(ise)?;
            Json(json!(posts.iter().map(post_json).collect::<Vec<_>>())).into_response()
        }
        "getPost" => {
            let Id { id } = arg(body)?;
            match content::get(&app.db.read(), id).map_err(ise)? {
                Some(p) => Json(post_json(&p)).into_response(),
                None => err(StatusCode::NOT_FOUND, "no such post"),
            }
        }
        "savePost" => {
            let Save { id, input } = arg(body)?;
            let conn = app.db.write();
            save_result(match id {
                Some(id) => content::update(&conn, id, input),
                None => content::create(&conn, input),
            })
        }
        "deletePost" => {
            let Id { id } = arg(body)?;
            let deleted = content::delete(&app.db.write(), id).map_err(ise)?;
            Json(json!({"deleted": deleted})).into_response()
        }
        "preview" => {
            let Body { body } = arg(body)?;
            Json(json!({"html": content::render_markdown(&body)})).into_response()
        }
        "slugify" => {
            let Title { title } = arg(body)?;
            Json(json!({"slug": content::slugify(&title)})).into_response()
        }
        "analytics" => {
            let a: AnalyticsArgs = arg(body)?;
            let range = a.range.unwrap_or_else(|| "7d".into());
            let (from, to, bucket) = range_bounds(&range, crate::analytics::now_us());
            let referrer = a.referrer.unwrap_or_default();
            let opts = StatsOpts {
                direct: referrer == "direct",
                referrer_contains: Some(referrer).filter(|r| !r.is_empty() && r != "direct"),
                path: a.path.filter(|p| !p.is_empty()),
                country: a.country.filter(|c| !c.is_empty()),
                limit: Some(50),
                trend_bucket: Some(bucket.into()),
            };
            let report = app.analytics.stats(from, to, opts).await.map_err(ise)?;
            let kudos = app.analytics.kudos_summary(from, to).await.map_err(ise)?;
            let import = crate::import::status(&app.analytics.db, app.import_error.lock().unwrap().clone());
            Json(json!({"range": range, "bucket": bucket, "report": report, "kudos": kudos, "import": import})).into_response()
        }
        "viewers" => Json(json!({"pages": app.presence.pages()})).into_response(),
        other => err(StatusCode::BAD_REQUEST, format!("unknown method: {other}")),
    })
}
