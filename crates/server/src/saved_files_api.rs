//! Opening downloaded files outside BinDiggity.
//!
//! The page names a download by its number, never by a path. Only the Windows applications attach
//! a [`FileOpener`], because only there is the browser on the computer that has the files.
//! Elsewhere the browser saves its own copy.

use crate::api::{
    ApiError, ApiResult, AppState, auth_error_response, decimal_id, json_ok, require_retrieval,
    root,
};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, Method, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use bindiggity_contracts::ContractError;
use bindiggity_engine::catalog::LocalCopyRow;
use bindiggity_engine::downloads::opens_directly;
use bindiggity_engine::media::MediaReader;
use bindiggity_engine::storage::open_managed_file;
use serde::Deserialize;
use serde_json::json;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::Arc;

/// Hands files to the desktop of the computer that BinDiggity runs on.
pub trait FileOpener: Send + Sync {
    /// Opens a file with the program that the user chose for its type.
    fn open(&self, file: &std::path::Path) -> std::io::Result<()>;
    /// Shows a file in its folder, or opens a folder.
    fn show(&self, path: &std::path::Path) -> std::io::Result<()>;
}

pub(crate) fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/v1/downloads/location", get(location))
        .route("/api/v1/downloads/location/show", post(show_location))
        .route("/api/v1/downloads/{id}/open", post(open))
        .route("/api/v1/downloads/{id}/content", get(content))
}

/// The path as people know it, without the prefix that Windows uses for long ones.
fn readable(path: PathBuf) -> PathBuf {
    match path.to_str().and_then(|text| text.strip_prefix(r"\\?\")) {
        Some(rest) => match rest.strip_prefix(r"UNC\") {
            Some(share) => PathBuf::from(format!(r"\\{share}")),
            None => PathBuf::from(rest),
        },
        None => path,
    }
}

fn downloads_folder(s: &AppState) -> Result<PathBuf, ApiError> {
    Ok(readable(root(s)?.downloads_path().to_owned()))
}

fn opener(s: &AppState) -> Result<&dyn FileOpener, ApiError> {
    s.file_opener.get().map(AsRef::as_ref).ok_or_else(|| {
        ContractError::InvalidQuery(
            "Files can only be opened in the Windows app. Save a copy instead.".into(),
        )
        .into()
    })
}

fn opened(result: std::io::Result<()>) -> ApiResult {
    result.map_err(|err| {
        tracing::warn!(error = %err, "Windows could not open a downloaded file or its folder");
        ApiError::Unavailable("Windows could not open it.")
    })?;
    Ok(json_ok(json!({"opened": true})))
}

async fn location(State(s): State<Arc<AppState>>) -> ApiResult {
    Ok(json_ok(json!({
        "folder": downloads_folder(&s)?.to_string_lossy(),
        "opens_files": s.file_opener.get().is_some(),
    })))
}

async fn show_location(State(s): State<Arc<AppState>>) -> ApiResult {
    opened(opener(&s)?.show(&downloads_folder(&s)?))
}

/// The recorded copy and its file. Opening it checks every folder on the way for links.
fn saved(s: &AppState, id: &str) -> Result<(LocalCopyRow, std::fs::File, u64), ApiError> {
    let copy = s
        .catalog
        .local_copy(decimal_id(id)?)?
        .filter(|copy| copy.managed_rel_path.starts_with("downloads/"))
        .ok_or(ApiError::Missing(
            "This download is not in the list any more.",
        ))?;
    require_retrieval(s, copy.file_id)?;
    let (file, size) = open_managed_file(root(s)?.as_ref(), &copy.managed_rel_path)
        .ok()
        .flatten()
        .and_then(|file| {
            let meta = file.metadata().ok().filter(|meta| meta.is_file())?;
            Some((file, meta.len()))
        })
        .ok_or(ApiError::Missing(
            "The file is not in the downloads folder any more. It was moved, renamed or deleted.",
        ))?;
    Ok((copy, file, size))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenRequest {
    /// Shows the file in its folder instead of opening it.
    #[serde(default)]
    in_folder: bool,
}

async fn open(
    State(s): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<OpenRequest>,
) -> ApiResult {
    let opener = opener(&s)?;
    // Closed again before Windows gets the path, so that the other program can have the file.
    let (copy, ..) = saved(&s, &id)?;
    let path = readable(root(&s)?.resolve_managed_path(&copy.managed_rel_path)?);
    if req.in_folder {
        return opened(opener.show(&path));
    }
    if !opens_directly(&copy.managed_rel_path) {
        return Err(ContractError::InvalidQuery(
            "This type of file is not opened from here, because it could run something. Show it \
             in its folder instead."
                .into(),
        )
        .into());
    }
    opened(opener.open(&path))
}

/// The name for `Content-Disposition`, as RFC 8187 writes it.
fn attachment(name: &str) -> String {
    let mut value = String::from("attachment; filename*=UTF-8''");
    for byte in name.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'.' | b'-' | b'_' => {
                value.push(byte.into());
            }
            _ => write!(value, "%{byte:02X}").expect("writing to a string"),
        }
    }
    value
}

/// Sends the file for the browser to save, always as an attachment of no particular type.
async fn content(
    State(s): State<Arc<AppState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let session = match s.auth.authenticate(&Method::GET, &headers) {
        Ok(session) => session,
        Err(err) => return auth_error_response(err),
    };
    let (copy, file, size) = match saved(&s, &id) {
        Ok(saved) => saved,
        Err(err) => return err.into_response(),
    };
    let mut response = crate::range::serve_reader_with_range(
        s.auth.clone(),
        session.token,
        copy.file_id,
        MediaReader::from_file(file, size),
        &headers,
    );
    let name = copy.managed_rel_path.rsplit('/').next().unwrap_or("file");
    if response.status().is_success()
        && let Ok(value) = HeaderValue::from_str(&attachment(name))
    {
        response
            .headers_mut()
            .insert(header::CONTENT_DISPOSITION, value);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_shown_without_the_long_path_prefix() {
        for (path, shown) in [
            (r"\\?\D:\Data\downloads", r"D:\Data\downloads"),
            (r"\\?\UNC\nas\share\downloads", r"\\nas\share\downloads"),
            ("/data/downloads", "/data/downloads"),
        ] {
            assert_eq!(readable(path.into()), PathBuf::from(shown));
        }
    }

    #[test]
    fn a_name_cannot_leave_its_header() {
        assert_eq!(
            attachment("Straße \"1\"; x\r\n.jpg"),
            "attachment; filename*=UTF-8''Stra%C3%9Fe%20%221%22%3B%20x%0D%0A.jpg"
        );
    }
}
