//! The blog's MCP server: `POST /mcp`, JSON-RPC 2.0 over plain HTTP (no
//! SSE), bearer-token auth with `MCP_API_TOKEN`. Same tools, arguments and
//! result shapes as the Elixir `Blog.MCP`, so existing clients keep working.

use crate::app::App;
use crate::content::{self, Post, PostInput, SaveError, KINDS};
use crate::util::constant_time_eq;
use axum::{
    extract::State,
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde_json::{json, Map, Value};

pub const PROTOCOL_VERSION: &str = "2024-11-05";

fn authorized(app: &App, headers: &HeaderMap) -> bool {
    let Some(token) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")) else {
        return false;
    };
    app.cfg.mcp_api_token.as_deref().is_some_and(|t| constant_time_eq(t, token))
}

pub async fn handle(State(app): State<App>, headers: HeaderMap, body: Option<Json<Value>>) -> Response {
    if !authorized(&app, &headers) {
        return (StatusCode::UNAUTHORIZED, Json(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32000, "message": "Unauthorized"}})))
            .into_response();
    }
    let req = body.map(|b| b.0).unwrap_or(Value::Null);
    let Some(id) = req.get("id").filter(|v| !v.is_null()).cloned() else {
        // A notification: nothing to answer.
        return StatusCode::ACCEPTED.into_response();
    };
    let Some(method) = req.get("method").and_then(Value::as_str) else {
        return Json(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32600, "message": "Invalid Request"}})).into_response();
    };
    let params = req.get("params").cloned().unwrap_or_else(|| json!({}));
    let out = match dispatch(&app, method, &params) {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err((code, message)) => json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}),
    };
    Json(out).into_response()
}

fn dispatch(app: &App, method: &str, params: &Value) -> Result<Value, (i64, String)> {
    match method {
        "initialize" => Ok(json!({
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "danbruder-blog", "version": env!("CARGO_PKG_VERSION")},
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tools()})),
        "tools/call" => {
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return Err((-32602, "Invalid params: \"name\" is required".into()));
            };
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            Ok(match call_tool(app, name, &args) {
                Ok(result) => json!({"content": [{"type": "text", "text": result.to_string()}]}),
                Err(message) => json!({"content": [{"type": "text", "text": message}], "isError": true}),
            })
        }
        other => Err((-32601, format!("Method not found: {other}"))),
    }
}

pub fn tools() -> Value {
    let id_or_slug = json!({"id": {"type": "integer"}, "slug": {"type": "string"}});
    json!([
        {
            "name": "list_posts",
            "description": "List blog content (posts, notes, or pages), optionally filtered by kind and publish status. Returns summaries without the markdown body.",
            "inputSchema": {"type": "object", "properties": {
                "kind": {"type": "string", "enum": KINDS, "description": "Only return content of this kind. Omit for all kinds."},
                "status": {"type": "string", "enum": ["all", "draft", "published"], "description": "Filter by publish status. Defaults to \"all\"."}
            }}
        },
        {
            "name": "get_post",
            "description": "Fetch a single post/note/page by id or slug, including its full markdown body.",
            "inputSchema": {"type": "object", "properties": {
                "id": {"type": "integer", "description": "Post id."},
                "slug": {"type": "string", "description": "Post slug."}
            }}
        },
        {
            "name": "create_post",
            "description": "Create a new post/note/page. Defaults to an unpublished draft -- pass published: true to publish immediately, or call publish_post afterwards.",
            "inputSchema": {"type": "object", "properties": {
                "title": {"type": "string"},
                "slug": {"type": "string", "description": "Lowercase letters, numbers, and hyphens only. Derived from the title if omitted."},
                "body": {"type": "string", "description": "Markdown body."},
                "kind": {"type": "string", "enum": KINDS, "description": "Defaults to \"post\"."},
                "category": {"type": "string"},
                "tags": {"type": "string", "description": "Comma-separated tags."},
                "published": {"type": "boolean", "description": "Defaults to false (draft)."},
                "published_at": {"type": "string", "description": "ISO 8601 date, e.g. 2026-08-30."}
            }, "required": ["title"]}
        },
        {
            "name": "update_post",
            "description": "Update fields on an existing post/note/page, identified by id or slug. Only the fields you pass are changed.",
            "inputSchema": {"type": "object", "properties": {
                "id": {"type": "integer", "description": "Id of the post to update."},
                "slug": {"type": "string", "description": "Current slug of the post to update."},
                "title": {"type": "string"},
                "new_slug": {"type": "string", "description": "New slug value to rename the post to."},
                "body": {"type": "string"},
                "kind": {"type": "string", "enum": KINDS},
                "category": {"type": "string"},
                "tags": {"type": "string"},
                "published": {"type": "boolean"},
                "published_at": {"type": "string", "description": "ISO 8601 date."}
            }}
        },
        {
            "name": "publish_post",
            "description": "Publish a draft, identified by id or slug. Sets published_at to today if it isn't already set.",
            "inputSchema": {"type": "object", "properties": {
                "id": {"type": "integer"}, "slug": {"type": "string"},
                "published_at": {"type": "string", "description": "ISO 8601 date to use instead of today."}
            }}
        },
        {
            "name": "unpublish_post",
            "description": "Revert a post to draft (hidden from the public site) without deleting it, identified by id or slug.",
            "inputSchema": {"type": "object", "properties": id_or_slug}
        },
        {
            "name": "delete_post",
            "description": "Permanently delete a post/note/page, identified by id or slug. This cannot be undone.",
            "inputSchema": {"type": "object", "properties": id_or_slug}
        },
        {
            "name": "preview_post",
            "description": "Render markdown to the same HTML the site would show, for previewing a body (or an existing post's current body) before publishing.",
            "inputSchema": {"type": "object", "properties": {
                "body": {"type": "string", "description": "Markdown to render. Takes precedence over id/slug."},
                "id": {"type": "integer"}, "slug": {"type": "string"}
            }}
        }
    ])
}

fn summary(p: &Post) -> Map<String, Value> {
    let v = json!({
        "id": p.id, "title": p.title, "slug": p.slug, "kind": p.kind, "published": p.published,
        "published_at": p.published_at.map(|d| d.format("%Y-%m-%d").to_string()),
        "category": p.category, "tags": p.tags,
        "updated_at": content::parse_timestamp(&p.updated_at).map(|t| t.format("%Y-%m-%dT%H:%M:%S").to_string()),
    });
    v.as_object().cloned().unwrap_or_default()
}

fn detail(p: &Post) -> Value {
    let mut m = summary(p);
    m.insert("body".into(), Value::String(p.body.clone()));
    Value::Object(m)
}

fn str_arg(args: &Value, key: &str) -> Option<String> {
    args.get(key).and_then(Value::as_str).map(str::to_string)
}

fn find(app: &App, args: &Value) -> Result<Post, String> {
    let conn = app.db.read();
    if let Some(id) = args.get("id").filter(|v| !v.is_null()) {
        let id = match id {
            Value::Number(n) => n.as_i64(),
            Value::String(s) => s.parse().ok(),
            _ => None,
        }
        .ok_or("id must be an integer")?;
        return content::get(&conn, id).map_err(|e| e.to_string())?.ok_or(format!("no post with id {id}"));
    }
    if let Some(slug) = str_arg(args, "slug") {
        return content::get_by_slug(&conn, &slug).map_err(|e| e.to_string())?.ok_or(format!("no post with slug {slug:?}"));
    }
    Err("id or slug is required".into())
}

fn saved(r: Result<Post, SaveError>) -> Result<Value, String> {
    r.map(|p| detail(&p)).map_err(|e| e.to_string())
}

fn input_from(args: &Value, slug_key: &str) -> PostInput {
    PostInput {
        title: str_arg(args, "title"),
        slug: str_arg(args, slug_key),
        body: str_arg(args, "body"),
        kind: str_arg(args, "kind"),
        published: args.get("published").and_then(Value::as_bool),
        category: str_arg(args, "category"),
        tags: str_arg(args, "tags"),
        published_at: str_arg(args, "published_at"),
    }
}

pub fn call_tool(app: &App, name: &str, args: &Value) -> Result<Value, String> {
    if !args.is_object() {
        return Err("arguments must be an object".into());
    }
    match name {
        "list_posts" => {
            let kind = str_arg(args, "kind");
            let status = str_arg(args, "status").unwrap_or_else(|| "all".into());
            if !["all", "draft", "published"].contains(&status.as_str()) {
                return Err(format!("invalid status: {status:?}"));
            }
            let posts = content::list_all(&app.db.read()).map_err(|e| e.to_string())?;
            Ok(Value::Array(
                posts
                    .iter()
                    .filter(|p| kind.as_deref().is_none_or(|k| p.kind == k))
                    .filter(|p| match status.as_str() {
                        "draft" => !p.published,
                        "published" => p.published,
                        _ => true,
                    })
                    .map(|p| Value::Object(summary(p)))
                    .collect(),
            ))
        }
        "get_post" => find(app, args).map(|p| detail(&p)),
        "create_post" => {
            let title = str_arg(args, "title").filter(|t| !t.is_empty()).ok_or("title is required")?;
            let mut input = input_from(args, "slug");
            input.slug = input.slug.or_else(|| Some(content::slugify(&title)));
            input.published = Some(input.published.unwrap_or(false));
            input.body = Some(input.body.unwrap_or_default());
            saved(content::create(&app.db.write(), input))
        }
        "update_post" => {
            let post = find(app, args)?;
            saved(content::update(&app.db.write(), post.id, input_from(args, "new_slug")))
        }
        "publish_post" => {
            let post = find(app, args)?;
            let date = str_arg(args, "published_at")
                .or(post.published_at.map(|d| d.format("%Y-%m-%d").to_string()))
                .unwrap_or_else(|| chrono::Utc::now().format("%Y-%m-%d").to_string());
            let input = PostInput { published: Some(true), published_at: Some(date), ..Default::default() };
            saved(content::update(&app.db.write(), post.id, input))
        }
        "unpublish_post" => {
            let post = find(app, args)?;
            saved(content::update(&app.db.write(), post.id, PostInput { published: Some(false), ..Default::default() }))
        }
        "delete_post" => {
            let post = find(app, args)?;
            content::delete(&app.db.write(), post.id).map_err(|e| e.to_string())?;
            Ok(json!({"deleted": true, "id": post.id, "slug": post.slug}))
        }
        "preview_post" => match str_arg(args, "body") {
            Some(body) => Ok(json!({"html": content::render_markdown(&body), "excerpt": content::excerpt(&body, 160)})),
            None => {
                let p = find(app, args)?;
                Ok(json!({"html": content::render_markdown(&p.body), "excerpt": content::excerpt(&p.body, 160)}))
            }
        },
        other => Err(format!("unknown tool: {other}")),
    }
}
