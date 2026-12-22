//! Fetching and decoding single articles, with provider fallback.

use crate::nntp::{Error as NntpError, Pool, Selector};
use crate::reconstruction::{
    DecodeError, MimePayload, Part, UuFragment, decode_mime, decode_uu_fragment, decode_yenc_body,
};
use bindiggity_contracts::{ContractError, FailureClass};

/// Largest article body accepted from a provider. Real binary articles are below
/// 4 MiB; the limit bounds what one hostile response can make us buffer.
pub const MAX_ARTICLE_BYTES: usize = 32 * 1024 * 1024;
/// Commands sent together on one connection. Enough to hide the round trip, small
/// enough that a preview waiting for a connection gets one soon.
pub(super) const PIPELINE_DEPTH: usize = 4;
/// Attempts per pool for one segment. A pooled session can be closed by the
/// provider while idle, so one transient failure is retried on a new session.
const ATTEMPTS_PER_POOL: usize = 2;

#[derive(Debug)]
pub(super) struct SegmentError {
    pub class: FailureClass,
    pub error: ContractError,
    /// The provider's allowance is used up, so only the other providers can help.
    pub allowance: bool,
}

impl SegmentError {
    pub fn new(class: FailureClass, detail: impl std::fmt::Display) -> Self {
        Self {
            class,
            error: ContractError::Persistence(format!("{detail} ({class:?})")),
            allowance: false,
        }
    }
    /// Another article or provider can still supply the bytes.
    pub fn is_local(&self) -> bool {
        matches!(
            self.class,
            FailureClass::SourceAbsent
                | FailureClass::TransientRemote
                | FailureClass::IntegrityOrSecurity
        )
    }
}

impl From<NntpError> for SegmentError {
    fn from(err: NntpError) -> Self {
        let class = err.failure_class();
        Self {
            class,
            error: ContractError::Persistence(format!("NNTP retrieval error ({class:?}): {err}")),
            allowance: matches!(err, NntpError::AllowanceExhausted),
        }
    }
}

impl From<DecodeError> for SegmentError {
    fn from(err: DecodeError) -> Self {
        let class = FailureClass::IntegrityOrSecurity;
        Self {
            class,
            error: ContractError::Persistence(format!("segment decode failed ({class:?}): {err}")),
            allowance: false,
        }
    }
}

pub(super) enum Decoded {
    Yenc(Part, Vec<u8>),
    Uu(UuFragment),
}

impl Decoded {
    pub fn yenc(self) -> Result<(Part, Vec<u8>), SegmentError> {
        match self {
            Self::Yenc(part, data) => Ok((part, data)),
            Self::Uu(_) => Err(DecodeError::Format.into()),
        }
    }
}

fn is_yenc(body: &[u8]) -> bool {
    body.split(|&b| b == b'\n')
        .take(65)
        .any(|line| line.starts_with(b"=ybegin "))
}

pub(super) fn decode_body(body: &[u8]) -> Result<Decoded, SegmentError> {
    if is_yenc(body) {
        let (part, data) = decode_yenc_body(body, MAX_ARTICLE_BYTES as u64)?;
        return Ok(Decoded::Yenc(part, data));
    }
    let mut plain = Vec::with_capacity(body.len());
    for line in body.split_inclusive(|&b| b == b'\n') {
        plain.extend_from_slice(line.strip_prefix(b".").unwrap_or(line));
    }
    match decode_uu_fragment(&plain) {
        Err(DecodeError::Format) if is_prose(&plain) => Err(DecodeError::NoFile.into()),
        decoded => Ok(Decoded::Uu(decoded?)),
    }
}

/// Whether a body is ordinary text rather than what is left of an encoded file.
/// In doubt it is not, so that damage is never explained away.
fn is_prose(body: &[u8]) -> bool {
    let encoded = |line: &[u8]| {
        line.starts_with(b"=y")
            || line.starts_with(b"begin ")
            || line.len() >= 60
                && line
                    .iter()
                    .all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(b))
    };
    !body.trim_ascii().is_empty()
        && !body
            .iter()
            .any(|b| b.is_ascii_control() && !b"\r\n\t\x0c".contains(b))
        && !body
            .split(|&b| b == b'\n')
            .any(|line| encoded(line.trim_ascii_end()))
}

/// Runs CPU or disk work off the async workers.
pub(super) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, SegmentError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| SegmentError::new(FailureClass::InternalPersistence, e))
}

/// Fetches one article from the first provider that has an intact copy.
pub(super) async fn fetch_segment(
    pools: &[Pool],
    message_id: &str,
) -> Result<Decoded, SegmentError> {
    let mut last = None;
    for pool in pools {
        for _ in 0..ATTEMPTS_PER_POOL {
            let mut body = None;
            let result = match pool.acquire().await {
                Ok(mut client) => {
                    client
                        .bodies(&[message_id], MAX_ARTICLE_BYTES, |_, outcome| {
                            body = Some(outcome);
                            std::future::ready(())
                        })
                        .await
                }
                Err(err) => Err(err),
            };
            let outcome = match (result, body) {
                (_, Some(outcome)) => outcome,
                (Err(err), None) => Err(err),
                (Ok(()), None) => Err(NntpError::Protocol),
            };
            let err = match outcome {
                Ok(body) => match blocking(move || decode_body(&body)).await? {
                    Ok(decoded) => return Ok(decoded),
                    Err(err) => err,
                },
                Err(err) => err.into(),
            };
            if !err.is_local() && !err.allowance {
                return Err(err);
            }
            let retry = err.class == FailureClass::TransientRemote;
            // A corrupt or unreachable copy says more than "absent elsewhere". A provider
            // that could not be asked says the most: the article may well be there.
            if err.allowance
                || last
                    .as_ref()
                    .is_none_or(|e: &SegmentError| e.class == FailureClass::SourceAbsent)
            {
                last = Some(err);
            }
            if !retry {
                break;
            }
        }
    }
    Err(last.unwrap_or_else(|| {
        SegmentError::new(
            FailureClass::TransientRemote,
            format_args!("segment {message_id} unavailable"),
        )
    }))
}

/// Fetches a single-article MIME post, whose encoding is declared in headers that
/// `BODY` does not return, and decodes its one attachment.
pub(super) async fn fetch_mime(pools: &[Pool], message_id: &str) -> Result<Vec<u8>, SegmentError> {
    let mut last = None;
    for pool in pools {
        let raw = async {
            let mut client = pool.acquire().await?;
            let mut block = client.article(Selector::MessageId(message_id)).await?;
            let mut raw = Vec::new();
            while let Some(line) = block.next_line().await? {
                raw.extend_from_slice(&line);
                raw.extend_from_slice(b"\r\n");
                if raw.len() > MAX_ARTICLE_BYTES {
                    return Err(NntpError::Limit);
                }
            }
            Ok(raw)
        }
        .await;
        let decoded = match raw {
            Ok(raw) => {
                blocking(move || -> Result<Vec<u8>, DecodeError> {
                    let mut files =
                        decode_mime(&raw)?
                            .into_iter()
                            .filter_map(|leaf| match leaf.payload {
                                MimePayload::Binary(data) => Some(data),
                                _ => None,
                            });
                    match (files.next(), files.next()) {
                        (Some(data), None) => Ok(data),
                        // Several attachments: which one is meant is not known.
                        _ => Err(DecodeError::Format),
                    }
                })
                .await?
                .map_err(SegmentError::from)
            }
            Err(err) => Err(err.into()),
        };
        match decoded {
            Ok(data) => return Ok(data),
            Err(err) if err.is_local() || err.allowance => {
                if !last.as_ref().is_some_and(|e: &SegmentError| e.allowance) {
                    last = Some(err);
                }
            }
            Err(err) => return Err(err),
        }
    }
    Err(last
        .unwrap_or_else(|| SegmentError::new(FailureClass::TransientRemote, "article unavailable")))
}

/// Fetches up to [`PIPELINE_DEPTH`] articles over one connection of the first
/// provider, then retries whatever it could not supply article by article.
/// `handle` runs on the blocking pool with each decoded article.
pub(super) async fn fetch_batch<T, H>(
    pools: &[Pool],
    message_ids: &[String],
    handle: H,
) -> Vec<Result<T, SegmentError>>
where
    T: Send + 'static,
    H: Fn(usize, Decoded) -> Result<T, SegmentError> + Clone + Send + 'static,
{
    let mut done: Vec<Option<Result<T, SegmentError>>> = message_ids.iter().map(|_| None).collect();
    let mut absent = vec![false; message_ids.len()];
    if let Some(primary) = pools.first()
        && message_ids.len() > 1
        && let Ok(mut client) = primary.acquire().await
    {
        let ids: Vec<&str> = message_ids.iter().map(String::as_str).collect();
        // Decoding one article overlaps with receiving the next, never more.
        let mut decoding: Vec<(usize, tokio::task::JoinHandle<Result<T, SegmentError>>)> =
            Vec::new();
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        let receive = async move {
            let tx = &tx;
            // A broken session is not reported here: its unanswered commands are
            // retried below, where the error is classified.
            let _ = client
                .bodies(&ids, MAX_ARTICLE_BYTES, |i, outcome| async move {
                    let _ = tx.send((i, outcome)).await;
                })
                .await;
        };
        let decode = async {
            while let Some((i, outcome)) = rx.recv().await {
                if let Some((i, task)) = decoding.pop() {
                    done[i] = task.await.ok();
                }
                match outcome {
                    Ok(body) => {
                        let handle = handle.clone();
                        decoding.push((
                            i,
                            tokio::task::spawn_blocking(move || handle(i, decode_body(&body)?)),
                        ));
                    }
                    Err(err) => {
                        absent[i] = err.failure_class() == FailureClass::SourceAbsent;
                    }
                }
            }
            if let Some((i, task)) = decoding.pop() {
                done[i] = task.await.ok();
            }
        };
        tokio::join!(receive, decode);
    }
    let mut out = Vec::with_capacity(message_ids.len());
    for (i, result) in done.into_iter().enumerate() {
        let retry = match &result {
            None => true,
            Some(Err(err)) => err.class == FailureClass::IntegrityOrSecurity,
            Some(Ok(_)) => false,
        };
        if !retry {
            out.extend(result);
            continue;
        }
        // The first provider already answered for these; ask only the others.
        let rest = if absent[i] || result.is_some() {
            &pools[1..]
        } else {
            pools
        };
        if rest.is_empty() {
            out.push(result.unwrap_or_else(|| Err(NntpError::Status(430).into())));
            continue;
        }
        out.push(match fetch_segment(rest, &message_ids[i]).await {
            Ok(decoded) => {
                let handle = handle.clone();
                match blocking(move || handle(i, decoded)).await {
                    Ok(result) => result,
                    Err(err) => Err(err),
                }
            }
            // "Absent elsewhere" must not hide that a damaged copy exists.
            Err(err) if err.class == FailureClass::SourceAbsent => result.unwrap_or(Err(err)),
            Err(err) => Err(err),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_told_from_a_damaged_file() {
        let no_file = |body: &[u8]| {
            let err = decode_body(body).err().expect("nothing to decode");
            assert_eq!(err.class, FailureClass::IntegrityOrSecurity);
            err.error.to_string().contains("text and no file")
        };
        assert!(no_file(
            b"Great picture!\r\n\r\n> \"saturn.jpg\" yEnc (1/1)\r\n-- \r\nJ\xf6rg\r\n"
        ));
        assert!(!no_file(b""));
        assert!(!no_file(b"\r\n\r\n"));
        // yEnc without its header, a cut yEnc trailer, uuencode and base64 leftovers.
        assert!(!no_file(b"r)J\x01*:tpsp*+++\x8a\x8a*\x13\r\n"));
        assert!(!no_file(b"abc\r\n=yend size=3\r\n"));
        assert!(!no_file(b"begin 644 saturn.jpg\r\n"));
        assert!(!no_file("/9j/4AAQSkZJRgABAQEASABIAAD".repeat(3).as_bytes()));
    }
}
