//! Verified multi-provider article retrieval with primary -> fill fallback and ExtentMap reconstruction.

use crate::catalog::SqliteCatalog;
use crate::nntp::{Error as NntpError, Pool, Selector, YencBlockError};
use crate::reconstruction::{ExtentMap, Part, VariantId, YencDecoder};
use bindiggity_contracts::{ContractError, FailureClass, FileId};

/// Maximum single-file in-memory reconstruction size allowed by [`retrieve_verified_file`] (128 MiB).
pub const MAX_IN_MEMORY_RETRIEVE_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct VerifiedPayload {
    pub file_id: FileId,
    pub bytes: Vec<u8>,
    pub blake3_hex: String,
    pub variant_id: VariantId,
}

fn nntp_fail(err: NntpError) -> ContractError {
    ContractError::Persistence(format!(
        "NNTP retrieval error ({:?}): {err}",
        err.failure_class()
    ))
}

fn block_fail(err: YencBlockError) -> ContractError {
    ContractError::Persistence(format!(
        "segment decode failed ({:?}): {err}",
        err.failure_class()
    ))
}

/// Attempts per pool for one segment. A pooled session can be closed by the
/// provider while idle, so one transient failure is retried on a new session.
const SEGMENT_ATTEMPTS_PER_POOL: usize = 2;

async fn fetch_segment(
    pools: &[&Pool],
    message_id: &str,
) -> Result<(Part, Vec<u8>), ContractError> {
    let mut last_err: Option<ContractError> = None;

    for pool in pools {
        for attempt in 0..SEGMENT_ATTEMPTS_PER_POOL {
            let retry_transient = attempt + 1 < SEGMENT_ATTEMPTS_PER_POOL;
            let mut client = match pool.acquire().await {
                Ok(c) => c,
                Err(e)
                    if matches!(
                        e.failure_class(),
                        FailureClass::SourceAbsent | FailureClass::TransientRemote
                    ) =>
                {
                    last_err = Some(nntp_fail(e));
                    break;
                }
                // Another provider that the user configured may still have allowance.
                Err(e @ NntpError::AllowanceExhausted) => {
                    last_err = Some(nntp_fail(e));
                    break;
                }
                Err(e) => return Err(nntp_fail(e)),
            };
            // The session returns to the pool when `client` drops, unless a
            // partial response retired it. It is never closed per segment.
            let block = match client.body(Selector::MessageId(message_id)).await {
                Ok(b) => b,
                Err(e) if e.failure_class() == FailureClass::TransientRemote => {
                    last_err = Some(nntp_fail(e));
                    if retry_transient {
                        continue;
                    }
                    break;
                }
                Err(e)
                    if e.failure_class() == FailureClass::SourceAbsent
                        || matches!(e, NntpError::AllowanceExhausted) =>
                {
                    last_err = Some(nntp_fail(e));
                    break;
                }
                Err(e) => return Err(nntp_fail(e)),
            };
            let decoder =
                YencDecoder::new(Vec::new()).with_max_part_bytes(MAX_IN_MEMORY_RETRIEVE_BYTES);
            match block.decode_yenc(decoder).await {
                Ok(res) => return Ok(res),
                Err(e)
                    if matches!(
                        e.failure_class(),
                        FailureClass::SourceAbsent
                            | FailureClass::TransientRemote
                            | FailureClass::IntegrityOrSecurity
                    ) =>
                {
                    last_err = Some(block_fail(e));
                    break;
                }
                Err(e) => return Err(block_fail(e)),
            }
        }
    }

    Err(last_err
        .unwrap_or_else(|| ContractError::Persistence(format!("segment {message_id} unavailable"))))
}

/// Fetches every segment for `file_id` across `pools` (primary -> fill fallback on `SourceAbsent`,
/// `TransientRemote`, or segment-level `IntegrityOrSecurity`; never `UserOrConfigAction`),
/// verifies CRC32 + variant-isolated `ExtentMap` completeness, computes BLAKE3, and updates `files` in `SqliteCatalog`.
pub async fn retrieve_verified_file(
    catalog: &SqliteCatalog,
    pools: &[&Pool],
    file_id: FileId,
) -> Result<VerifiedPayload, ContractError> {
    if pools.is_empty() {
        return Err(ContractError::Persistence(
            "no NNTP provider pools configured for retrieval".into(),
        ));
    }
    let segments = catalog.get_file_segments(file_id)?;
    if segments.is_empty() {
        return Err(ContractError::InvalidQuery(format!(
            "no segments found for file_id {}",
            file_id.get()
        )));
    }

    let mut map: Option<(ExtentMap, VariantId)> = None;
    for seg in &segments {
        let (part, data) = fetch_segment(pools, &seg.message_id).await?;
        match &mut map {
            None => {
                if part.file_size > MAX_IN_MEMORY_RETRIEVE_BYTES {
                    return Err(ContractError::Persistence(format!(
                        "yEnc declared file_size {} exceeds MAX_IN_MEMORY_RETRIEVE_BYTES ({MAX_IN_MEMORY_RETRIEVE_BYTES})",
                        part.file_size
                    )));
                }
                let mut em = ExtentMap::new(part.file_size);
                let vid = em.insert(0, &seg.message_id, &part, &data).map_err(|e| {
                    ContractError::Persistence(format!("extent insert failed: {e}"))
                })?;
                map = Some((em, vid));
            }
            Some((em, vid)) => {
                let new_vid = em
                    .insert(*vid, &seg.message_id, &part, &data)
                    .map_err(|e| {
                        ContractError::Persistence(format!("extent insert failed: {e}"))
                    })?;
                *vid = new_vid;
            }
        }
    }

    let Some((em, vid)) = map else {
        return Err(ContractError::Persistence(
            "no segments reconstructed".into(),
        ));
    };
    if !em.is_structurally_complete() || !em.is_variant_complete(vid) {
        return Err(ContractError::Persistence(
            "reconstructed extent map is incomplete or ambiguous across variants".into(),
        ));
    }

    let mut bytes = Vec::new();
    em.write_variant(vid, &mut bytes)
        .map_err(|e| ContractError::Persistence(format!("variant write failed: {e}")))?;
    let blake3_hex = blake3::hash(&bytes).to_hex().to_string();
    catalog.mark_file_reconstructed(
        file_id,
        &blake3_hex,
        bytes.len() as u64,
        "structurally_complete",
        "available",
    )?;

    Ok(VerifiedPayload {
        file_id,
        bytes,
        blake3_hex,
        variant_id: vid,
    })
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

    let mut bytes = Vec::new();
    let mut size = None;
    for seg in segments
        .iter()
        .filter(|s| s.range_end > start && s.range_start <= end_inclusive)
    {
        let (part, data) = fetch_segment(pools, &seg.message_id).await?;
        if part.file_size > MAX_IN_MEMORY_RETRIEVE_BYTES {
            return Err(ContractError::Persistence(
                "declared file size exceeds retrieval limit".into(),
            ));
        }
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
