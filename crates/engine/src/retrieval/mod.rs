//! Verified multi-provider article retrieval with primary -> fill fallback.
//!
//! [`retrieve_to_stage`] assembles a file of any size on disk. [`retrieve_verified_file`]
//! assembles a small one in memory for previews. [`reader`] serves byte ranges of large
//! files without fetching the rest.

mod assemble;
mod fetch;
pub mod reader;

pub use assemble::DownloadProgress;
pub(crate) use assemble::FREE_RESERVE;
pub use fetch::MAX_ARTICLE_BYTES;
pub(crate) use fetch::{FileStart, fetch_file_start};

use crate::catalog::SqliteCatalog;
use crate::nntp::Pool;
pub use crate::nntp::pools_for_post_age;

pub fn post_date_utc(catalog: &SqliteCatalog, file: FileId) -> Result<Option<i64>, ContractError> {
    use rusqlite::OptionalExtension;
    catalog.with_reader(|db| {
        db.query_row(
            "SELECT post_date_utc FROM files WHERE file_id=?",
            [file.get()],
            |r| r.get(0),
        )
        .optional()
        .map(Option::flatten)
        .map_err(|e| ContractError::Persistence(e.to_string()))
    })
}
use crate::reconstruction::{DecodeError, ExtentMap, Part, VariantId};
use crate::storage::{PrivateRootManager, StageDigest, StagedFile};
use bindiggity_contracts::{ContractError, FailureClass, FileId};
use fetch::{Decoded, SegmentError, fetch_mime, fetch_segment};
use std::sync::atomic::AtomicBool;

/// Largest file [`retrieve_verified_file`] assembles in memory (128 MiB). Downloads
/// and ranged reads have no such limit.
pub const MAX_IN_MEMORY_RETRIEVE_BYTES: u64 = 128 * 1024 * 1024;
/// Articles fetched at once for one in-memory file.
const MEMORY_LANES: usize = 16;

#[derive(Debug, Clone)]
pub struct VerifiedPayload {
    pub file_id: FileId,
    pub bytes: Vec<u8>,
    pub blake3_hex: String,
    pub variant_id: VariantId,
}

/// Fetches every missing part of `file_id` into `stage`, in parallel, trying the
/// pools in order for each article. Parts already in the stage are kept. On success
/// the stage is complete and the digest describes the bytes on disk. On failure the
/// verified parts stay recorded for the next attempt.
pub async fn retrieve_to_stage(
    root: &PrivateRootManager,
    catalog: &SqliteCatalog,
    pools: &[&Pool],
    file_id: FileId,
    stage: &mut StagedFile,
    cancel: &AtomicBool,
    report: &mut (dyn FnMut(DownloadProgress) + Send),
) -> Result<StageDigest, ContractError> {
    require_pools(pools)?;
    assemble::Assembly {
        root,
        catalog,
        pools: pools.iter().map(|p| (*p).clone()).collect(),
        cancel,
    }
    .run(file_id, stage, report)
    .await
}

fn require_pools(pools: &[&Pool]) -> Result<(), ContractError> {
    if pools.is_empty() {
        return Err(ContractError::Persistence(
            "no NNTP provider pools configured for retrieval".into(),
        ));
    }
    Ok(())
}

fn too_large(size: u64) -> ContractError {
    ContractError::Persistence(format!(
        "yEnc declared file_size {size} exceeds MAX_IN_MEMORY_RETRIEVE_BYTES ({MAX_IN_MEMORY_RETRIEVE_BYTES})"
    ))
}

/// [`fetch_verified_file`], and records in the catalog that the file is complete.
pub async fn retrieve_verified_file(
    catalog: &SqliteCatalog,
    pools: &[&Pool],
    file_id: FileId,
) -> Result<VerifiedPayload, ContractError> {
    let payload = fetch_verified_file(catalog, pools, file_id).await?;
    catalog.mark_file_reconstructed(
        file_id,
        &payload.blake3_hex,
        payload.bytes.len() as u64,
        "structurally_complete",
        "available",
    )?;
    Ok(payload)
}

/// Fetches every segment for `file_id` across `pools` (primary -> fill fallback on `SourceAbsent`,
/// `TransientRemote`, or segment-level `IntegrityOrSecurity`; never `UserOrConfigAction`),
/// verifies CRC32 + variant-isolated `ExtentMap` completeness, computes BLAKE3, and compares it
/// with the digest recorded for a complete file. Writes nothing to the catalog.
pub(crate) async fn fetch_verified_file(
    catalog: &SqliteCatalog,
    pools: &[&Pool],
    file_id: FileId,
) -> Result<VerifiedPayload, ContractError> {
    require_pools(pools)?;
    let segments = catalog.get_file_segments(file_id)?;
    let mut pools: Vec<Pool> = pools.iter().map(|p| (*p).clone()).collect();
    fetch::route_file(catalog, file_id, &mut pools)?;
    let name = catalog.get_file_display_filename(file_id)?;
    let payload = reconstruct(pools, file_id, segments, name).await?;
    catalog.check_digest(file_id, &payload.blake3_hex)?;
    Ok(payload)
}

/// Reconstruct using an owned catalog snapshot. The caller checks the digest
/// against the current catalog before accepting the result.
pub(crate) async fn reconstruct(
    pools: Vec<Pool>,
    file_id: FileId,
    segments: Vec<crate::catalog::FileSegmentRef>,
    name: Option<String>,
) -> Result<VerifiedPayload, ContractError> {
    require_pools(&pools.iter().collect::<Vec<_>>())?;
    if segments.is_empty() {
        return Err(ContractError::InvalidQuery(format!(
            "no segments found for file_id {}",
            file_id.get()
        )));
    }
    let gap = segments
        .windows(2)
        .any(|pair| pair[1].part_number - pair[0].part_number > 1);
    let ids: Vec<String> = segments.into_iter().map(|s| s.message_id).collect();
    let first = match fetch_segment(&pools, &ids[0]).await {
        Err(err) if err.class == FailureClass::IntegrityOrSecurity && ids.len() == 1 => {
            fetch_mime(&pools, &ids[0], name.as_deref(), err)
                .await
                .map(|data| Decoded::Yenc(whole_part(data.len()), data))
        }
        other => other,
    };
    if let Ok(Decoded::Yenc(part, _)) = &first
        && part.file_size > MAX_IN_MEMORY_RETRIEVE_BYTES
    {
        return Err(too_large(part.file_size));
    }
    if let Ok(Decoded::Uu(fragment)) = &first
        && (gap || fragment.name.is_none())
    {
        return Err(uu_parts_missing());
    }
    let parts = fetch_all(&pools, &ids, first).await?;

    let mut map: Option<(ExtentMap, VariantId)> = None;
    let mut failure = None;
    for (id, part) in ids.iter().zip(assemble_legacy(parts)?) {
        let (part, data) = match part {
            Ok(decoded) => decoded,
            Err(err) => {
                failure.get_or_insert(err.error);
                continue;
            }
        };
        if part.file_size > MAX_IN_MEMORY_RETRIEVE_BYTES {
            return Err(too_large(part.file_size));
        }
        let (em, vid) = map.get_or_insert_with(|| (ExtentMap::new(part.file_size), 0));
        *vid = em
            .insert(*vid, id, &part, &data)
            .map_err(|e| SegmentError::from(e).error)?;
    }

    let Some((em, vid)) = map else {
        return Err(failure
            .unwrap_or_else(|| ContractError::Persistence("no segments reconstructed".into())));
    };
    if !em.is_structurally_complete() || !em.is_variant_complete(vid) {
        return Err(failure.unwrap_or_else(|| {
            SegmentError::new(
                FailureClass::IntegrityOrSecurity,
                "the parts do not make up one complete file",
            )
            .error
        }));
    }

    let mut bytes = Vec::new();
    em.write_variant(vid, &mut bytes)
        .map_err(|e| ContractError::Persistence(format!("variant write failed: {e}")))?;
    let blake3_hex = blake3::hash(&bytes).to_hex().to_string();

    Ok(VerifiedPayload {
        file_id,
        bytes,
        blake3_hex,
        variant_id: vid,
    })
}

type Fetched = Result<Decoded, SegmentError>;
type DecodedPart = Result<(Part, Vec<u8>), SegmentError>;

/// Fetches the articles after the first in parallel and returns all in order.
async fn fetch_all(
    pools: &[Pool],
    ids: &[String],
    first: Fetched,
) -> Result<Vec<Fetched>, ContractError> {
    let mut out: Vec<Option<Fetched>> = ids.iter().map(|_| None).collect();
    if let Err(err) = &first
        && !err.is_local()
    {
        return first.map(|_| Vec::new()).map_err(|e| e.error);
    }
    out[0] = Some(first);
    let mut rest = (1..ids.len()).collect::<std::collections::VecDeque<_>>();
    let mut running = tokio::task::JoinSet::new();
    let mut buffered = 0u64;
    loop {
        let lanes = Pool::lanes(pools, MEMORY_LANES);
        while running.len() < lanes && !rest.is_empty() {
            let depth = (rest.len() / lanes).clamp(1, fetch::PIPELINE_DEPTH);
            let batch: Vec<usize> = rest.drain(..depth.min(rest.len())).collect();
            let wanted: Vec<String> = batch.iter().map(|&i| ids[i].clone()).collect();
            let pools = pools.to_vec();
            running.spawn(async move {
                let results = fetch::fetch_batch(&pools, &wanted, |_, d| Ok(d)).await;
                batch.into_iter().zip(results).collect::<Vec<_>>()
            });
        }
        if !rest.is_empty() {
            pools[0].note_shortage();
        }
        let Some(done) = running.join_next().await else {
            break;
        };
        for (i, result) in done.map_err(|e| ContractError::Persistence(e.to_string()))? {
            match result {
                Err(err) if !err.is_local() => return Err(err.error),
                Ok(decoded) => {
                    buffered += match &decoded {
                        Decoded::Yenc(_, data) => data.len(),
                        Decoded::Uu(fragment) => fragment.data.len(),
                    } as u64;
                    // Overlapping variants may exceed the file size, but not without bound.
                    if buffered > 2 * MAX_IN_MEMORY_RETRIEVE_BYTES {
                        return Err(too_large(buffered));
                    }
                    out[i] = Some(Ok(decoded));
                }
                err => out[i] = Some(err),
            }
        }
    }
    Ok(out.into_iter().flatten().collect())
}

fn whole_part(size: usize) -> Part {
    Part {
        file_size: size as u64,
        range: 0..size as u64,
        name: b"attachment".to_vec(),
        part_crc32: None,
        file_crc32: None,
    }
}

/// Uuencoded parts do not tell their place, so a gap shows only in the numbers of the posts, in
/// a first part without `begin` or in a last part without `end`.
fn uu_parts_missing() -> ContractError {
    SegmentError::new(
        FailureClass::SourceAbsent,
        "parts of this uuencoded file are missing",
    )
    .error
}

/// Gives uuencoded parts, which carry no offsets, their place in the file. Requires
/// `begin` in the first part, `end` in the last and every part in between.
fn assemble_legacy(parts: Vec<Fetched>) -> Result<Vec<DecodedPart>, ContractError> {
    if !matches!(parts.first(), Some(Ok(Decoded::Uu(_)))) {
        return Ok(parts
            .into_iter()
            .map(|p| p.and_then(Decoded::yenc))
            .collect());
    }
    let last = parts.len() - 1;
    let mut fragments = Vec::new();
    for (i, part) in parts.into_iter().enumerate() {
        match part.map_err(|e| e.error)? {
            Decoded::Uu(f) if f.name.is_some() == (i == 0) && f.ended == (i == last) => {
                fragments.push(f.data);
            }
            Decoded::Uu(f) if i == last && !f.ended => return Err(uu_parts_missing()),
            _ => return Err(SegmentError::from(DecodeError::Format).error),
        }
    }
    let size: usize = fragments.iter().map(Vec::len).sum();
    let mut at = 0;
    Ok(fragments
        .into_iter()
        .map(|data| {
            let range = at..at + data.len() as u64;
            at = range.end;
            Ok((
                Part {
                    range,
                    ..whole_part(size)
                },
                data,
            ))
        })
        .collect())
}

pub async fn retrieve_verified_range(
    catalog: &SqliteCatalog,
    pools: &[&Pool],
    file_id: FileId,
    start: u64,
    end_inclusive: u64,
) -> Result<(Vec<u8>, u64), ContractError> {
    if start > end_inclusive {
        return Err(ContractError::InvalidQuery("reversed byte range".into()));
    }
    if end_inclusive - start >= MAX_IN_MEMORY_RETRIEVE_BYTES {
        return Err(ContractError::InvalidQuery(
            "byte range exceeds the in-memory limit".into(),
        ));
    }
    let mut segments = catalog.get_file_segments(file_id)?;
    if segments.is_empty() {
        return Err(ContractError::InvalidQuery(format!(
            "no segments for file {file_id}"
        )));
    }
    if pools.is_empty() {
        return Err(ContractError::Persistence(
            "no NNTP provider pools configured".into(),
        ));
    }
    segments.sort_by_key(|s| s.range_start);
    let indexed = segments.len() > 1
        && segments.iter().all(|s| s.range_end > s.range_start)
        && segments.windows(2).all(|pair| {
            pair[0].range_end <= pair[1].range_start && pair[0].variant_id == pair[1].variant_id
        });
    let outside = || ContractError::InvalidQuery("range exceeds file size".into());
    if !indexed {
        let payload = retrieve_verified_file(catalog, pools, file_id).await?;
        let size = payload.bytes.len() as u64;
        if end_inclusive >= size {
            return Err(outside());
        }
        return Ok((
            payload.bytes[start as usize..=end_inclusive as usize].to_vec(),
            size,
        ));
    }

    let mut pools: Vec<Pool> = pools.iter().map(|p| (*p).clone()).collect();
    fetch::route_file(catalog, file_id, &mut pools)?;
    let mut bytes = Vec::new();
    let mut size = None;
    for seg in segments
        .iter()
        .filter(|s| s.range_end > start && s.range_start <= end_inclusive)
    {
        let (part, data) = fetch_segment(&pools, &seg.message_id)
            .await
            .and_then(Decoded::yenc)
            .map_err(|e| e.error)?;
        if end_inclusive >= part.file_size {
            return Err(outside());
        }
        if size
            .replace(part.file_size)
            .is_some_and(|n| n != part.file_size)
            || part.range != (seg.range_start..seg.range_end)
            || part.part_crc32.is_none()
        {
            return Err(ContractError::Persistence(
                "unverified or inconsistent segment metadata".into(),
            ));
        }
        let first = start.max(part.range.start);
        if first != start + bytes.len() as u64 {
            return Err(ContractError::Persistence(
                "missing segment in requested range".into(),
            ));
        }
        let last = (end_inclusive + 1).min(part.range.end);
        bytes.extend_from_slice(
            &data[(first - part.range.start) as usize..(last - part.range.start) as usize],
        );
    }
    let size = size.ok_or_else(|| {
        if start >= segments.last().unwrap().range_end {
            outside()
        } else {
            ContractError::Persistence("missing segment in requested range".into())
        }
    })?;
    if bytes.len() as u64 != end_inclusive - start + 1 {
        return Err(ContractError::Persistence(
            "incomplete requested range".into(),
        ));
    }
    Ok((bytes, size))
}
