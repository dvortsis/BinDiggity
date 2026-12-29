//! Random access to a file of any size without holding it in memory.

use super::fetch::{Decoded, SegmentError, blocking, fetch_segment};
use crate::catalog::SqliteCatalog;
use crate::nntp::Pool;
use crate::storage::pio;
use bindiggity_contracts::{ContractError, FailureClass, FileId};
use bytes::Bytes;
use std::collections::VecDeque;
use std::fs::File;
use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::OnceCell;

const MAX_LOCAL_READ: usize = 1024 * 1024;
/// Articles requested ahead of a sequential reader.
const READ_AHEAD: usize = 4;
/// Articles tried for the geometry when the first ones are missing.
pub(crate) const PROBES: usize = 4;
/// Neighbours tried when a part is not where equal part sizes would put it.
const MAX_LOCATE_STEPS: usize = 16;

/// A verified article: its decoded bytes and their place in the file.
struct Article {
    file_size: u64,
    range: Range<u64>,
    data: Bytes,
}

type Slot = Arc<OnceCell<Arc<Article>>>;

/// Recently decoded articles, shared by all readers. One slot per article makes
/// concurrent readers of the same bytes share a single fetch.
pub struct ArticleCache {
    slots: Mutex<VecDeque<((FileId, usize), Slot)>>,
    budget: u64,
}

impl ArticleCache {
    pub fn new(budget: u64) -> Arc<Self> {
        Arc::new(Self {
            slots: Mutex::default(),
            budget,
        })
    }

    fn slot(&self, key: (FileId, usize)) -> Slot {
        let mut slots = self.slots.lock().expect("article cache lock");
        let slot = match slots.iter().position(|(k, _)| *k == key) {
            Some(at) => slots.remove(at).expect("cached slot").1,
            None => Slot::default(),
        };
        slots.push_back((key, slot.clone()));
        slot
    }

    /// Drops the least recently used articles beyond the budget, and slots whose
    /// fetch failed or was abandoned.
    fn trim(&self) {
        let mut slots = self.slots.lock().expect("article cache lock");
        slots.retain(|(_, slot)| slot.initialized() || Arc::strong_count(slot) > 1);
        let mut bytes = 0;
        let mut keep = 0;
        for (_, slot) in slots.iter().rev() {
            bytes += slot.get().map_or(0, |a| a.data.len() as u64);
            if bytes > self.budget && keep > 0 {
                break;
            }
            keep += 1;
        }
        let excess = slots.len() - keep;
        slots.drain(..excess);
    }

    pub fn files(&self) -> Vec<FileId> {
        let slots = self.slots.lock().expect("article cache lock");
        slots.iter().map(|((id, _), _)| *id).collect()
    }

    pub fn purge(&self, matches: impl Fn(FileId) -> bool) {
        self.slots
            .lock()
            .expect("article cache lock")
            .retain(|((id, _), _)| !matches(*id));
    }
}

struct Remote {
    catalog: Arc<SqliteCatalog>,
    pools: Vec<Pool>,
    cache: Arc<ArticleCache>,
    file_id: FileId,
    message_ids: Vec<String>,
    size: u64,
    part_size: u64,
    /// Part after the last one served, to recognize sequential reading.
    expected: AtomicUsize,
}

enum Source {
    Memory(Arc<Vec<u8>>),
    Local { file: Arc<File>, size: u64 },
    Remote(Arc<Remote>),
}

/// A readable file. Cloning is cheap and clones share their cache.
#[derive(Clone)]
pub struct MediaReader(Arc<Source>);

impl MediaReader {
    pub fn from_bytes(bytes: Arc<Vec<u8>>) -> Self {
        Self(Arc::new(Source::Memory(bytes)))
    }

    pub fn from_file(file: File, size: u64) -> Self {
        Self(Arc::new(Source::Local {
            file: Arc::new(file),
            size,
        }))
    }

    /// Learns the size and part layout from one article and serves the rest on demand. Tries
    /// the first `probes` articles for it.
    pub(crate) async fn open_remote(
        catalog: Arc<SqliteCatalog>,
        mut pools: Vec<Pool>,
        cache: Arc<ArticleCache>,
        file_id: FileId,
        probes: usize,
    ) -> Result<Self, ContractError> {
        super::fetch::route_file(&catalog, file_id, &mut pools)?;
        let mut message_ids: Vec<(i64, i64, String)> = catalog
            .get_file_segments(file_id)?
            .into_iter()
            .map(|s| (s.part_number, s.variant_id, s.message_id))
            .collect();
        message_ids.sort();
        message_ids.dedup_by_key(|(part, ..)| *part);
        if message_ids.is_empty() {
            return Err(ContractError::InvalidQuery(format!(
                "no segments for file {file_id}"
            )));
        }
        // Offsets are derived from the part number, so parts must be numbered 1..n.
        let numbered = message_ids
            .iter()
            .enumerate()
            .all(|(i, (part, ..))| *part == i as i64 + 1);
        let mut remote = Remote {
            catalog,
            pools,
            cache,
            file_id,
            message_ids: message_ids.into_iter().map(|(.., id)| id).collect(),
            size: 0,
            part_size: 0,
            expected: AtomicUsize::new(0),
        };
        let mut failure = None;
        for index in 0..remote.message_ids.len().min(probes) {
            match remote.article(index).await {
                Ok(article) => {
                    let len = article.range.end - article.range.start;
                    let regular = numbered
                        && len > 0
                        && len.checked_mul(index as u64) == Some(article.range.start);
                    if !regular && remote.message_ids.len() > 1 {
                        return Err(ContractError::Persistence(
                            "this file has no regular part layout; download it to open it".into(),
                        ));
                    }
                    remote.size = article.file_size;
                    remote.part_size = len.max(1);
                    return Ok(Self(Arc::new(Source::Remote(Arc::new(remote)))));
                }
                Err(err) if err.is_local() => {
                    failure.get_or_insert(err);
                }
                Err(err) => return Err(err.error),
            }
        }
        Err(failure.map_or_else(
            || ContractError::Persistence("no readable article".into()),
            |e| e.error,
        ))
    }

    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> u64 {
        match &*self.0 {
            Source::Memory(bytes) => bytes.len() as u64,
            Source::Local { size, .. } => *size,
            Source::Remote(remote) => remote.size,
        }
    }

    /// Whether reads may go to a provider.
    pub fn is_remote(&self) -> bool {
        matches!(&*self.0, Source::Remote(_))
    }

    /// Fetches whole articles from the start of a remote file, `limit` bytes at most unless the
    /// first article is larger. Dropping the future stops it. Ends early at a missing article.
    pub(crate) async fn read_start(&self, limit: u64) -> Result<Vec<u8>, ContractError> {
        let Source::Remote(remote) = &*self.0 else {
            let len = limit.min(MAX_LOCAL_READ as u64) as usize;
            return self.read_at(0, len).await.map(Vec::from);
        };
        let count = usize::try_from(limit / remote.part_size)
            .unwrap_or(usize::MAX)
            .clamp(1, remote.message_ids.len());
        let mut start = Vec::new();
        for index in (0..count).step_by(2) {
            let second = async {
                match index + 1 < count {
                    true => Some(remote.article(index + 1).await),
                    false => None,
                }
            };
            let (first, second) = tokio::join!(remote.article(index), second);
            for article in [Some(first), second].into_iter().flatten() {
                match article {
                    Ok(article) if article.range.start == start.len() as u64 => {
                        start.extend_from_slice(&article.data);
                    }
                    Err(err) if start.is_empty() || !err.is_local() => return Err(err.error),
                    _ => return Ok(start),
                }
            }
        }
        Ok(start)
    }

    /// Reads verified bytes at `offset`. May return fewer than `max_len`; returns
    /// none only at or after the end of the file.
    pub async fn read_at(&self, offset: u64, max_len: usize) -> Result<Bytes, ContractError> {
        let left = self.len().saturating_sub(offset);
        let len = left.min(max_len as u64) as usize;
        if len == 0 {
            return Ok(Bytes::new());
        }
        match &*self.0 {
            Source::Memory(bytes) => {
                let start = offset as usize;
                Ok(Bytes::copy_from_slice(&bytes[start..start + len]))
            }
            Source::Local { file, .. } => {
                let file = file.clone();
                let mut buf = vec![0; len.min(MAX_LOCAL_READ)];
                blocking(move || pio::read_exact_at(&file, &mut buf, offset).map(|()| buf))
                    .await
                    .map_err(|e| e.error)?
                    .map(Bytes::from)
                    .map_err(|e| ContractError::Persistence(format!("local copy: {e}")))
            }
            Source::Remote(remote) => {
                let (index, article) = remote.locate(offset).await.map_err(|e| e.error)?;
                remote.read_ahead(index);
                let start = (offset - article.range.start) as usize;
                let end = article.data.len().min(start + len);
                Ok(article.data.slice(start..end))
            }
        }
    }
}

impl Remote {
    fn check_allowed(&self) -> Result<(), SegmentError> {
        let refuse = |error| SegmentError {
            class: FailureClass::UserOrConfigAction,
            error,
            allowance: false,
        };
        let permitted = crate::policies::PolicyEngine(&self.catalog)
            .evaluate_file_permissions(self.file_id)
            .map_err(refuse)?
            .retrievable;
        if !permitted {
            return Err(refuse(ContractError::Unauthorized(format!(
                "file {} is personally blocked",
                self.file_id
            ))));
        }
        if crate::jobs::coordinator::Coordinator(&self.catalog)
            .is_offline()
            .map_err(refuse)?
        {
            return Err(refuse(ContractError::Persistence(
                "offline mode enabled; network retrieval disabled".into(),
            )));
        }
        Ok(())
    }

    async fn article(&self, index: usize) -> Result<Arc<Article>, SegmentError> {
        let slot = self.cache.slot((self.file_id, index));
        let result = slot
            .get_or_try_init(|| async {
                self.check_allowed()?;
                let decoded = fetch_segment(&self.pools, &self.message_ids[index]).await?;
                let Decoded::Yenc(part, data) = decoded else {
                    // The other articles are the same, so none of them is worth a try.
                    return Err(SegmentError::new(
                        FailureClass::UserOrConfigAction,
                        "a uuencoded file has no offsets; download it to open it",
                    ));
                };
                if self.size != 0 && part.file_size != self.size {
                    return Err(SegmentError::new(
                        FailureClass::IntegrityOrSecurity,
                        "article belongs to a file of a different size",
                    ));
                }
                Ok(Arc::new(Article {
                    file_size: part.file_size,
                    range: part.range,
                    data: data.into(),
                }))
            })
            .await
            .cloned();
        drop(slot);
        self.cache.trim();
        result
    }

    /// Part sizes are a hint. The offsets inside the fetched article decide.
    async fn locate(&self, offset: u64) -> Result<(usize, Arc<Article>), SegmentError> {
        let last = self.message_ids.len() - 1;
        let mut index = usize::try_from(offset / self.part_size)
            .unwrap_or(last)
            .min(last);
        for _ in 0..MAX_LOCATE_STEPS {
            let article = self.article(index).await?;
            if article.range.contains(&offset) {
                return Ok((index, article));
            }
            index = if offset < article.range.start && index > 0 {
                index - 1
            } else if offset >= article.range.end && index < last {
                index + 1
            } else {
                break;
            };
        }
        Err(SegmentError::new(
            FailureClass::SourceAbsent,
            format_args!("no article covers byte {offset}"),
        ))
    }

    fn read_ahead(self: &Arc<Self>, index: usize) {
        let expected = self.expected.swap(index + 1, Ordering::AcqRel);
        // `expected == index + 1` is another read inside the same article.
        if expected != index {
            return;
        }
        let end = self.message_ids.len().min(index + 1 + READ_AHEAD);
        for next in index + 1..end {
            let remote = self.clone();
            tokio::spawn(async move {
                // A failure is reported when, and only if, the reader gets there.
                let _ = remote.article(next).await;
            });
        }
    }
}
