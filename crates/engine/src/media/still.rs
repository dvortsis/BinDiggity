//! One picture of a video, shown as its thumbnail.
//!
//! A finished download or a file in memory is used as it is. For any other video only the first
//! megabytes are fetched, two videos at a time, and only while the user allows it.

use super::playback::{MediaInput, PlaybackEngine};
use super::{Bytes, MediaCoordinator, Note, Purpose, blocking, is_lasting_failure, probe};
use crate::catalog::SqliteCatalog;
use crate::jobs::coordinator::Coordinator;
use crate::jobs::schedule::ScheduleStore;
use crate::retrieval::reader::MediaReader;
use bindiggity_contracts::{ContractError, FileId};
use serde::{Deserialize, Serialize};
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::Arc;
use std::time::{Duration, Instant};

const POLICY_KEY: &str = "thumbnail_policy";
/// The most that is fetched of a video that nobody opened.
pub const MAX_STILL_FETCH: u64 = 8_000_000;
/// Enough to see whether the rest is worth fetching.
const HEAD: u64 = 1_000_000;
/// Stills made at once.
pub(super) const MAX_STILLS: usize = 2;
const TIMEOUT: Duration = Duration::from_secs(20);
/// Skips a black or a title opening.
const OPENING_MS: u64 = 5_000;
const MAX_SKIP_MS: u64 = 60_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThumbnailPolicy {
    /// Fetch the start of videos that are only shown in a list.
    pub remote_stills: bool,
}

impl Default for ThumbnailPolicy {
    fn default() -> Self {
        Self {
            remote_stills: true,
        }
    }
}

impl ThumbnailPolicy {
    pub fn load(catalog: &SqliteCatalog) -> Result<Self, ContractError> {
        catalog.with_reader(|db| Ok(crate::settings::read(db, POLICY_KEY)?.unwrap_or_default()))
    }

    pub fn save(&self, catalog: &SqliteCatalog) -> Result<(), ContractError> {
        let json =
            serde_json::to_string(self).map_err(|e| ContractError::Persistence(e.to_string()))?;
        crate::settings::write(&catalog.lock()?.conn, POLICY_KEY, &json)
    }
}

/// The start of a file whose real size is known.
struct Start<'a> {
    bytes: &'a [u8],
    size: u64,
    at: u64,
}

impl<'a> Start<'a> {
    fn new(bytes: &'a [u8], size: u64) -> Self {
        Self { bytes, size, at: 0 }
    }
}

impl Read for Start<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let at = usize::try_from(self.at).unwrap_or(usize::MAX);
        let read = self.bytes.get(at..).unwrap_or_default().read(buf)?;
        self.at += read as u64;
        Ok(read)
    }
}

impl Seek for Start<'_> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.at = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::End(by) => self.size.checked_add_signed(by),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
        }
        .ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.at)
    }
}

/// How much of an MP4 file is needed to have its index, as far as the first bytes tell. `None`
/// for other files, which can be read from the start.
fn index_end(start: &[u8]) -> Option<u64> {
    let number = |at: usize, len: usize| {
        let bytes = start.get(at..at.checked_add(len)?)?;
        Some(bytes.iter().fold(0u64, |n, b| n << 8 | u64::from(*b)))
    };
    if start.get(4..8) != Some(b"ftyp") {
        return None;
    }
    let mut at = 0u64;
    loop {
        let here = usize::try_from(at).ok()?;
        let Some(kind) = start.get(here.checked_add(4)?..here.checked_add(8)?) else {
            return Some(at);
        };
        let len = match number(here, 4)? {
            // It lasts until the end of the file.
            0 => return Some(u64::MAX),
            1 => number(here + 8, 8).unwrap_or(u64::MAX),
            len => len,
        };
        let end = at.saturating_add(len.max(8));
        if kind == b"moov" {
            return Some(end);
        }
        at = end;
    }
}

fn no_picture() -> ContractError {
    ContractError::InvalidQuery("no picture could be read from this video".into())
}

fn make_still(
    engine: &dyn PlaybackEngine,
    input: &MediaInput,
    complete: bool,
) -> Result<Vec<u8>, ContractError> {
    let duration = complete
        .then(|| engine.inspect(input, TIMEOUT).ok()?.duration_ms)
        .flatten();
    let skip = duration.map_or(OPENING_MS, |ms| (ms / 10).min(MAX_SKIP_MS));
    // The pictures that decode by themselves are quick to read, but there may be none after the
    // opening. A file that is shorter than expected is taken from its beginning.
    for (skip_ms, key_pictures) in [(skip, true), (skip, false), (0, false)] {
        let still = engine.still(input, skip_ms, key_pictures, TIMEOUT)?;
        if super::thumbnail_type(&still) == Some("image/jpeg") {
            return Ok(still);
        }
    }
    Err(no_picture())
}

impl MediaCoordinator {
    /// A JPEG of at most 512 by 512. `encoded` is the posted size of the file. `keep` stores the
    /// picture, also when nobody waits for it any more.
    pub(super) async fn load_still(
        &self,
        file_id: FileId,
        encoded: u64,
        keep: impl FnOnce(Vec<u8>) -> Result<Vec<u8>, ContractError> + Send + 'static,
    ) -> Result<Vec<u8>, ContractError> {
        let engine = self.playback_engine().ok_or_else(|| {
            ContractError::MandatorySandboxUnavailable("no sandboxed video tools attached".into())
        })?;
        // While it fetches, the permit is dropped with this future when nobody waits for the
        // picture any more. The video tool can't be stopped, so then it keeps the permit.
        let slot = Arc::clone(&self.stills)
            .acquire_owned()
            .await
            .map_err(|e| ContractError::Persistence(e.to_string()))?;
        let (input, complete) = self
            .still_input(file_id, encoded)
            .await
            .inspect_err(|err| {
                if is_lasting_failure(err) {
                    self.failed_thumbnails.note(file_id, err, Instant::now());
                }
            })?;
        let metrics = self.metrics.clone();
        blocking(move || {
            let _slot = slot;
            let still = metrics.decode(|| make_still(&*engine, &input, complete));
            drop(input);
            engine.drop_unused_copies();
            keep(still?)
        })
        .await
        .inspect_err(|err| {
            if !matches!(err, ContractError::Unauthorized(_)) {
                self.failed_thumbnails.note(file_id, err, Instant::now());
            }
        })
    }

    /// Also tells whether the input is the whole file.
    async fn still_input(
        &self,
        file_id: FileId,
        encoded: u64,
    ) -> Result<(MediaInput, bool), ContractError> {
        if let Some(file) = self.finished_copy(file_id).await? {
            return Ok((MediaInput::File(file), true));
        }
        let held = self.payloads.lock().unwrap().hit(file_id);
        if let Some(bytes) = held {
            return Ok((MediaInput::Memory(bytes), true));
        }
        self.may_fetch_still()?;
        if (1..=MAX_STILL_FETCH).contains(&encoded) {
            let bytes = self.retrieve_for(file_id, Purpose::Optional).await?;
            return Ok((MediaInput::Memory(bytes), true));
        }
        let (bytes, complete) = self.fetch_start(file_id).await?;
        self.check_access(file_id)?;
        Ok((MediaInput::Memory(bytes), complete))
    }

    fn may_fetch_still(&self) -> Result<(), ContractError> {
        let held = if !ThumbnailPolicy::load(&self.catalog)?.remote_stills {
            "thumbnails of videos that are not downloaded are switched off"
        } else if Coordinator(&self.catalog).is_paused_all()?
            || ScheduleStore(&self.catalog)
                .load()?
                .optional_hold(jiff::Timestamp::now().as_second())
                .is_some()
        {
            "optional work is paused"
        } else {
            return Ok(());
        };
        Err(ContractError::Persistence(held.into()))
    }

    async fn fetch_start(&self, file_id: FileId) -> Result<(Bytes, bool), ContractError> {
        let pools: Vec<_> = self
            .background_pools()
            .iter()
            .map(|pool| pool.for_viewer())
            .collect();
        if pools.is_empty() {
            return Err(ContractError::Persistence(
                "provider accounts are reserved for requested downloads".into(),
            ));
        }
        let reader = MediaReader::open_remote(
            self.catalog.clone(),
            pools,
            self.articles.clone(),
            file_id,
            1,
        )
        .await?;
        let size = reader.len();
        let head = reader.read_start(HEAD).await?;
        let codec = probe::probe_media(&mut Start::new(&head, size)).and_then(|f| f.video_codec);
        // An index at the end is out of reach, and the shipped tools cannot decode AV1.
        if index_end(&head).is_some_and(|end| end > MAX_STILL_FETCH.min(size))
            || codec.as_deref() == Some("av1")
        {
            return Err(no_picture());
        }
        let start = reader.read_start(MAX_STILL_FETCH).await?;
        if index_end(&start).is_none_or(|end| end <= start.len() as u64) {
            let facts = probe::probe_media(&mut Start::new(&start, size));
            self.notes.add(
                file_id,
                Note {
                    verified: None,
                    facts,
                },
            );
        }
        let complete = start.len() as u64 == size;
        Ok((Arc::new(start), complete))
    }
}

#[cfg(test)]
#[path = "still_tests.rs"]
mod tests;
