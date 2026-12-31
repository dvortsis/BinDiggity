//! Fetching and decoding single articles, with provider fallback.

use crate::nntp::{Error as NntpError, Pool, Selector};
use crate::reconstruction::{
    DecodeError, MimeLeaf, MimePayload, Part, UuFragment, decode_mime, decode_uu_fragment,
    decode_yenc_body,
};
use bindiggity_contracts::{ContractError, FailureClass};

/// Resolve routing once before any segment lanes are spawned. Unrestricted
/// providers require no catalog lookup.
pub(super) fn route_file(
    catalog: &crate::catalog::SqliteCatalog,
    file: bindiggity_contracts::FileId,
    pools: &mut Vec<Pool>,
) -> Result<(), ContractError> {
    if pools.len() > 1 && pools.iter().any(|p| p.max_retention_days().is_some()) {
        let date = super::post_date_utc(catalog, file)?;
        crate::nntp::filter_post_age(pools, date, jiff::Timestamp::now().as_second());
    }
    Ok(())
}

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

/// Providers that cannot be reached go last, so that no part waits for them while another
/// provider has it.
fn reachable_first(pools: &[Pool]) -> Vec<Pool> {
    let mut pools = pools.to_vec();
    pools.sort_by_key(Pool::is_unreachable);
    pools
}

/// Fetches one article from the first provider that has an intact copy.
pub(super) async fn fetch_segment(
    pools: &[Pool],
    message_id: &str,
) -> Result<Decoded, SegmentError> {
    fetch_as(pools, message_id, decode_body).await
}

/// The start of a file, from the article that has its first part.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct FileStart {
    /// The name that the article gives the file.
    pub name: Option<String>,
    /// Where in the file `data` begins. An article from the middle of a file has another place.
    pub offset: u64,
    pub file_bytes: u64,
    pub data: Vec<u8>,
    /// What was fetched for it.
    pub wire_bytes: u64,
}

fn decode_file_start(body: &[u8]) -> Result<FileStart, SegmentError> {
    let wire_bytes = body.len() as u64;
    // Some post the text of an NZB as the message itself.
    if !is_yenc(body) && crate::nzb::summary::is_nzb(body) {
        return Ok(FileStart {
            name: None,
            offset: 0,
            file_bytes: wire_bytes,
            data: body.to_vec(),
            wire_bytes,
        });
    }
    let text = |name: Vec<u8>| String::from_utf8_lossy(&name).into_owned();
    Ok(match decode_body(body)? {
        Decoded::Yenc(part, data) => FileStart {
            name: Some(text(part.name)),
            offset: part.range.start,
            file_bytes: part.file_size,
            data,
            wire_bytes,
        },
        Decoded::Uu(part) => FileStart {
            // Only the first part of an encoded file names it.
            offset: u64::from(part.name.is_none()),
            name: part.name.map(text),
            file_bytes: if part.ended {
                part.data.len() as u64
            } else {
                u64::MAX
            },
            data: part.data,
            wire_bytes,
        },
    })
}

/// Fetches the start of a file, whatever the file is.
pub(crate) async fn fetch_file_start(
    pools: &[Pool],
    message_id: &str,
) -> Result<FileStart, FailureClass> {
    fetch_as(pools, message_id, decode_file_start)
        .await
        .map_err(|err| err.class)
}

struct AbortOnDrop<T>(tokio::task::JoinHandle<T>);
impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        if !self.0.is_finished() {
            self.0.abort();
        }
    }
}

async fn fetch_as<T: Send + 'static>(
    pools: &[Pool],
    message_id: &str,
    decode: fn(&[u8]) -> Result<T, SegmentError>,
) -> Result<T, SegmentError> {
    let mut last = None;
    for pool in &reachable_first(pools) {
        for _ in 0..ATTEMPTS_PER_POOL {
            let (result, body) = match pool.acquire().await {
                // Client marks an unfinished pipeline dirty. Only fully drained sessions
                // go back to the idle pool when this task releases its slot.
                Ok(mut client) => {
                    let id = message_id.to_owned();
                    let mut read = AbortOnDrop(tokio::spawn(async move {
                        let mut body = None;
                        let result = client
                            .bodies(&[&id], MAX_ARTICLE_BYTES, |_, outcome| {
                                body = Some(outcome);
                                std::future::ready(())
                            })
                            .await;
                        (result, body)
                    }));
                    (&mut read.0)
                        .await
                        .map_err(|e| SegmentError::new(FailureClass::InternalPersistence, e))?
                }
                Err(err) => (Err(err), None),
            };
            let outcome = match (result, body) {
                (_, Some(outcome)) => outcome,
                (Err(err), None) => Err(err),
                (Ok(()), None) => Err(NntpError::Protocol),
            };
            let err = match outcome {
                Ok(body) => match blocking(move || decode(&body)).await? {
                    Ok(decoded) => return Ok(decoded),
                    Err(err) => err,
                },
                Err(err) => err.into(),
            };
            if !err.is_local() && !err.allowance {
                return Err(err);
            }
            let retry = err.class == FailureClass::TransientRemote && !pool.is_unreachable();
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

/// Finds the attachment that is the file called `wanted`: the one of that name, else the
/// only one with the same extension, else the only one there is.
fn pick_attachment(leaves: Vec<MimeLeaf>, wanted: Option<&str>) -> Result<Vec<u8>, DecodeError> {
    let extension = |name: &str| {
        name.rsplit_once('.')
            .map(|(_, extension)| extension.to_lowercase())
    };
    // A damaged attachment stays a candidate, so that no other one is taken in its place.
    let mut files: Vec<MimeLeaf> = leaves
        .into_iter()
        .filter(|leaf| match leaf.payload {
            MimePayload::Binary(_) => true,
            MimePayload::Text(_) => false,
            MimePayload::Unsupported(_) | MimePayload::Malformed => leaf.name.is_some(),
        })
        .collect();
    let only = |matches: &dyn Fn(&str) -> bool| {
        let mut found = files
            .iter()
            .enumerate()
            .filter(|(_, leaf)| leaf.name.as_deref().is_some_and(matches));
        found.next().filter(|_| found.next().is_none())
    };
    let index = match (files.len(), wanted) {
        (0, _) => return Err(DecodeError::Format),
        (1, _) => 0,
        (_, None) => return Err(DecodeError::SeveralFiles),
        (_, Some(wanted)) => only(&|name| name.to_lowercase() == wanted.to_lowercase())
            .or_else(|| {
                let wanted = extension(wanted)?;
                only(&|name| extension(name).as_ref() == Some(&wanted))
            })
            .map(|(index, _)| index)
            .ok_or(DecodeError::SeveralFiles)?,
    };
    match files.swap_remove(index).payload {
        MimePayload::Binary(data) => Ok(data),
        _ => Err(DecodeError::Format),
    }
}

/// Fetches a single-article MIME post, whose encoding is declared in headers that `BODY`
/// does not return, and decodes the attachment that is the file called `name`. `undecoded`
/// says why the body alone was not enough, and is returned when this does not help either.
pub(super) async fn fetch_mime(
    pools: &[Pool],
    message_id: &str,
    name: Option<&str>,
    undecoded: SegmentError,
) -> Result<Vec<u8>, SegmentError> {
    for pool in &reachable_first(pools) {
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
        let raw = match raw.map_err(SegmentError::from) {
            Ok(raw) => raw,
            Err(err) if err.is_local() || err.allowance => continue,
            Err(_) => break,
        };
        let name = name.map(str::to_owned);
        match blocking(move || pick_attachment(decode_mime(&raw)?, name.as_deref())).await? {
            Ok(data) => return Ok(data),
            Err(err @ DecodeError::SeveralFiles) => return Err(err.into()),
            Err(_) => {}
        }
    }
    Err(undecoded)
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
    let pools = &reachable_first(pools)[..];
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
    fn the_wanted_attachment_is_picked_or_none() {
        let leaf = |name: &str, data: &[u8]| MimeLeaf {
            name: Some(name.into()),
            payload: MimePayload::Binary(data.to_vec()),
        };
        let post = || vec![leaf("Kabul.MP4", b"video"), leaf("kabul.JPG", b"picture")];
        let pick = |leaves, name: &str| pick_attachment(leaves, Some(name));
        assert_eq!(pick(post(), "kabul.mp4").unwrap(), b"video");
        assert_eq!(pick(post(), "other name.jpg").unwrap(), b"picture");
        for unclear in [Some("kabul.avi"), Some("kabul"), None] {
            assert!(matches!(
                pick_attachment(post(), unclear),
                Err(DecodeError::SeveralFiles)
            ));
        }
        let mut twins = post();
        twins.push(leaf("second.mp4", b"other"));
        assert_eq!(pick(twins, "kabul.mp4").unwrap(), b"video");
        let mut twins = post();
        twins.push(leaf("second.mp4", b"other"));
        assert!(matches!(
            pick(twins, "x.mp4"),
            Err(DecodeError::SeveralFiles)
        ));
        // Another attachment never stands in for a damaged one.
        let mut damaged = post();
        damaged[0].payload = MimePayload::Malformed;
        assert!(matches!(
            pick(damaged, "kabul.mp4"),
            Err(DecodeError::Format)
        ));
        assert_eq!(
            pick(vec![leaf("a.bin", b"only")], "kabul.mp4").unwrap(),
            b"only"
        );
    }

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

#[cfg(test)]
#[tokio::test]
async fn cancelled_read_releases_its_slot_and_discards_partial_session() {
    use bindiggity_nntp_sim::{SimConfig, SimServer};
    use std::time::Duration;
    use tokio::{
        io::AsyncReadExt,
        net::{TcpListener, TcpStream},
        sync::oneshot,
        time::timeout,
    };
    let sim = SimServer::start(SimConfig::default()).await.unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let addr = sim.addr;
    let (stall, paused) = oneshot::channel();
    let (seen, body) = oneshot::channel();
    // Let the real TLS client initialize, then withhold the article response.
    let proxy = tokio::spawn(async move {
        let (mut down, _) = listener.accept().await.unwrap();
        let mut up = TcpStream::connect(addr).await.unwrap();
        tokio::select! {
            biased;
            _=paused=>{},
            _=tokio::io::copy_bidirectional(&mut down,&mut up)=>panic!("session closed before BODY"),
        }
        let mut buf = [0; 4096];
        assert!(down.read(&mut buf).await.unwrap() > 0);
        seen.send(()).unwrap();
        let (mut next, _) = listener.accept().await.unwrap();
        let mut upstream = TcpStream::connect(addr).await.unwrap();
        let _ = tokio::io::copy_bidirectional(&mut next, &mut upstream).await;
    });
    let mut roots = rustls::RootCertStore::empty();
    roots
        .add(rustls_pki_types::CertificateDer::from(sim.cert_der.clone()))
        .unwrap();
    let pool = Pool::new(
        crate::nntp::Endpoint {
            id: bindiggity_contracts::ProviderEndpointId(1),
            host: "127.0.0.1".into(),
            port,
            server_name: "localhost".into(),
            roots,
            credentials: None,
            compress: false,
        },
        std::num::NonZeroUsize::MIN,
    )
    .unwrap();
    drop(pool.acquire().await.unwrap());
    stall.send(()).unwrap();
    let pools = [pool.clone()];
    let mut read = Box::pin(fetch_segment(&pools, "<stall@example.test>"));
    tokio::select! {
        _=&mut read=>panic!("stalled read returned"),
        result=timeout(Duration::from_secs(3),body)=>result.unwrap().unwrap(),
    }
    assert_eq!(pool.load().active, 1);
    drop(read);
    timeout(Duration::from_secs(2), async {
        while pool.load().active != 0 {
            tokio::task::yield_now().await;
        }
        let mut fresh = pool.acquire().await.unwrap();
        let mut missing = false;
        fresh
            .bodies(
                &["<missing@example.test>"],
                MAX_ARTICLE_BYTES,
                |_, result| {
                    missing = matches!(result, Err(NntpError::Status(430)));
                    std::future::ready(())
                },
            )
            .await
            .unwrap();
        assert!(missing);
    })
    .await
    .unwrap();
    proxy.abort();
}
