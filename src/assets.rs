//! Static files: `dist/` (the built frontend) and `static/` (images,
//! models). Release builds embed both (see build.rs), gzipped text served
//! to browsers that accept it, with an ETag per build. Debug builds read
//! them from disk on each request.

use axum::{
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};

/// Changes every release build; pages poll `/version` and cache-bust
/// asset URLs with it.
pub const BUILD: &str = match option_env!("BLOG_BUILD_ID") {
    Some(id) => id,
    None => "dev",
};

#[cfg(embed_frontend)]
mod files {
    include!(concat!(env!("OUT_DIR"), "/embedded.rs"));

    pub fn get(path: &str) -> Option<(Vec<u8>, Option<&'static [u8]>)> {
        FILES.iter().find(|(p, _, _)| *p == path).map(|(_, body, gz)| (body.to_vec(), *gz))
    }
}

#[cfg(not(embed_frontend))]
mod files {
    pub fn get(path: &str) -> Option<(Vec<u8>, Option<&'static [u8]>)> {
        let rel = path.trim_start_matches('/');
        if rel.split('/').any(|seg| seg == ".." || seg.is_empty()) {
            return None;
        }
        for root in ["dist", "static"] {
            if let Ok(body) = std::fs::read(std::path::Path::new(root).join(rel)) {
                return Some((body, None));
            }
        }
        None
    }
}

fn content_type(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("") {
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "glb" => "model/gltf-binary",
        "txt" => "text/plain; charset=utf-8",
        "woff2" => "font/woff2",
        _ => "application/octet-stream",
    }
}

pub fn serve(path: &str, req: &HeaderMap) -> Option<Response> {
    let (body, gz) = files::get(path)?;
    let etag = format!("\"{BUILD}\"");
    if BUILD != "dev" && req.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()) == Some(etag.as_str()) {
        return Some(StatusCode::NOT_MODIFIED.into_response());
    }
    let gzip_ok = req.get(header::ACCEPT_ENCODING).and_then(|v| v.to_str().ok()).is_some_and(|v| v.contains("gzip"));
    let (body, gzipped) = match gz.filter(|_| gzip_ok) {
        Some(gz) => (gz.to_vec(), true),
        None => (body, false),
    };
    let mut res = body.into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type(path)));
    h.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    if gzipped {
        h.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    }
    if BUILD == "dev" {
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    } else {
        h.insert(header::ETAG, HeaderValue::from_str(&etag).unwrap());
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=3600"));
    }
    Some(res)
}
