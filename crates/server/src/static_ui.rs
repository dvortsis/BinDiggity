use crate::{AppState, api::auth_error_response, build_router};
use axum::{
    Json, Router,
    http::{HeaderMap, Method, StatusCode, Uri, header},
    response::IntoResponse,
};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
};

/// The only page from elsewhere that may be shown is the donation widget of the About page.
const CSP: &str = "default-src 'self'; img-src 'self' data: blob:; media-src 'self'; frame-src https://ko-fi.com; style-src 'self' 'unsafe-inline'; object-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'";

pub fn build_router_with_static_ui(state: Arc<AppState>, static_dir: Option<PathBuf>) -> Router {
    let root = static_dir
        .and_then(|dir| dir.canonicalize().ok())
        .filter(|dir| dir.is_dir());
    let auth = state.auth.clone();
    build_router(state).fallback(move |method: Method, uri: Uri, headers: HeaderMap| {
        let root = root.clone();
        let auth = auth.clone();
        async move {
            if let Err(err) = auth.validate_host_and_origin(&method, &headers) {
                return auth_error_response(err);
            }
            let path = uri.path();
            if path == "/api" || path.starts_with("/api/") {
                return (
                    StatusCode::NOT_FOUND,
                    Json(serde_json::json!({
                        "error": "not_found", "message": "unknown api route"
                    })),
                )
                    .into_response();
            }
            if method != Method::GET && method != Method::HEAD {
                return StatusCode::METHOD_NOT_ALLOWED.into_response();
            }
            let Some(root) = root else {
                return StatusCode::NOT_FOUND.into_response();
            };
            // Vite puts a content hash in every name under /assets, so a changed file
            // gets a new URL. Everything else, index.html included, is refetched.
            let cache = if path.starts_with("/assets/") {
                "private, max-age=31536000, immutable"
            } else {
                "no-store"
            };
            let result = tokio::task::spawn_blocking(move || read_asset(&root, uri.path())).await;
            let Ok(Some((mime, bytes))) = result else {
                return StatusCode::NOT_FOUND.into_response();
            };
            let mut response = (
                [
                    (header::CONTENT_TYPE, mime),
                    (header::CONTENT_SECURITY_POLICY, CSP),
                    (header::REFERRER_POLICY, "no-referrer"),
                    (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                    (header::X_FRAME_OPTIONS, "DENY"),
                    (header::CACHE_CONTROL, cache),
                ],
                bytes,
            )
                .into_response();
            if method == Method::HEAD {
                *response.body_mut() = axum::body::Body::empty();
            }
            response
        }
    })
}

// The installed distribution is read-only. Resolve existing ancestors before SPA fallback
// so an extensionless route through an external or dangling symlink is rejected too.
fn read_asset(root: &Path, path: &str) -> Option<(&'static str, Vec<u8>)> {
    let relative = path.strip_prefix('/')?;
    if relative.contains(['\\', '%', '\0', ':'])
        || relative.split('/').any(|s| s.ends_with(['.', ' ']))
    {
        return None;
    }
    let mut candidate = root.to_owned();
    for part in relative.split('/').filter(|s| !s.is_empty()) {
        candidate.push(part);
        match fs::symlink_metadata(&candidate) {
            Ok(_) => {
                candidate = candidate.canonicalize().ok()?;
                if !candidate.starts_with(root) {
                    return None;
                }
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return None,
        }
    }
    let extension = Path::new(relative).extension().and_then(|s| s.to_str());
    let mime = match extension {
        None => {
            candidate = root.join("index.html").canonicalize().ok()?;
            "text/html; charset=utf-8"
        }
        Some("html") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("webp") => "image/webp",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("json") => "application/json",
        Some("ico") => "image/x-icon",
        Some("txt") => "text/plain; charset=utf-8",
        _ => return None,
    };
    if !candidate.starts_with(root) || !candidate.is_file() {
        return None;
    }
    Some((mime, fs::read(candidate).ok()?))
}
