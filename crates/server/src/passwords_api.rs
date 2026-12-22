//! Archive passwords that came with a post (see `bindiggity_engine::passwords`).
//!
//! A password never appears in a log, an error message or a URL.

use crate::api::{
    ApiError, ApiResult, AppState, decimal_id, file_id, json_ok, media_error, read_prefix,
    require_retrieval,
};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, header};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use bindiggity_contracts::{ContractError, FileId};
use bindiggity_engine::passwords::{self, MAX_TEXT_BYTES, PasswordSource};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

/// Longer names are ignored. File systems stop at 255 bytes.
pub(crate) const MAX_FILE_NAME_BYTES: usize = 1024;

pub(crate) fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/v1/files/{id}/passwords", get(list).post(add))
        .route("/api/v1/files/{id}/passwords/search", post(search))
        .route("/api/v1/files/{id}/passwords/{password}", delete(remove))
}

/// The name of an NZB that is sent as it is: `Content-Disposition: attachment; filename*=UTF-8''…`.
/// It can hold the archive password, so it is not in the URL, which proxies write to their logs.
pub(crate) fn sent_file_name(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(header::CONTENT_DISPOSITION)?.to_str().ok()?;
    let encoded = value
        .split(';')
        .find_map(|part| part.trim().strip_prefix("filename*=UTF-8''"))?;
    let mut bytes = Vec::with_capacity(encoded.len());
    let mut rest = encoded.as_bytes();
    while let Some((&first, tail)) = rest.split_first() {
        if first == b'%' {
            let hex = std::str::from_utf8(tail.get(..2)?).ok()?;
            bytes.push(u8::from_str_radix(hex, 16).ok()?);
            rest = &tail[2..];
        } else {
            bytes.push(first);
            rest = tail;
        }
    }
    String::from_utf8(bytes).ok()
}

fn listing(s: &AppState, id: FileId) -> ApiResult {
    Ok(json_ok(json!(passwords::list(&s.catalog, id)?)))
}

async fn list(State(s): State<Arc<AppState>>, Path(id): Path<String>) -> ApiResult {
    let id = file_id(&id)?;
    require_retrieval(&s, id)?;
    listing(&s, id)
}

#[derive(Deserialize)]
struct NewPassword {
    value: String,
}

async fn add(
    State(s): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(new): Json<NewPassword>,
) -> ApiResult {
    let id = file_id(&id)?;
    require_retrieval(&s, id)?;
    passwords::add(&s.catalog, id, &[new.value], PasswordSource::User, None)?;
    listing(&s, id)
}

async fn remove(
    State(s): State<Arc<AppState>>,
    Path((id, password)): Path<(String, String)>,
) -> ApiResult {
    let id = file_id(&id)?;
    require_retrieval(&s, id)?;
    if !passwords::remove(&s.catalog, id, decimal_id(&password)?)? {
        return Err(ApiError::Missing("this password was already removed"));
    }
    listing(&s, id)
}

/// Downloads the small text files that were posted with an archive and looks for a password.
async fn search(State(s): State<Arc<AppState>>, Path(id): Path<String>) -> ApiResult {
    let id = file_id(&id)?;
    require_retrieval(&s, id)?;
    let mut read = Vec::new();
    let mut failure: Option<ContractError> = None;
    for file in passwords::text_files(&s.catalog, id)? {
        if require_retrieval(&s, file.file_id).is_err() {
            continue;
        }
        match read_prefix(&s, file.file_id, MAX_TEXT_BYTES).await {
            Ok(bytes) => {
                let found = passwords::from_text_file(&bytes);
                passwords::add(
                    &s.catalog,
                    id,
                    &found,
                    PasswordSource::TextFile,
                    Some(&file.name),
                )?;
                read.push(file.name);
            }
            Err(err) => failure = Some(err),
        }
    }
    if let Some(err) = failure.filter(|_| read.is_empty()) {
        return Ok(media_error(err, false));
    }
    let known = passwords::list(&s.catalog, id)?;
    Ok(json_ok(json!({
        "searched": read,
        "passwords": known.passwords,
        "encrypted": known.encrypted,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_encoded_file_name_and_refuses_broken_ones() {
        let read = |value: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(header::CONTENT_DISPOSITION, value.parse().unwrap());
            sent_file_name(&headers)
        };
        assert_eq!(
            read("attachment; filename*=UTF-8''Stra%C3%9Fe%7B%7Ba%3Bb%7D%7D.nzb").as_deref(),
            Some("Straße{{a;b}}.nzb")
        );
        for broken in [
            "attachment",
            "attachment; filename*=UTF-8''%C",
            "filename*=UTF-8''%FF",
        ] {
            assert_eq!(read(broken), None, "{broken}");
        }
        assert_eq!(sent_file_name(&HeaderMap::new()), None);
    }
}
