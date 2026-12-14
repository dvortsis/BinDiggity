//! Verified multi-provider article retrieval with primary -> fill fallback and ExtentMap reconstruction.

use crate::catalog::SqliteCatalog;
use crate::nntp::{Error as NntpError, Pool, Selector, YencBlockError};
use crate::reconstruction::{ExtentMap, VariantId, YencDecoder};
use schmooze_contracts::{ContractError, FailureClass, FileId};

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
        let mut last_err: Option<ContractError> = None;
        let mut decoded_segment = None;

        for pool in pools {
            let mut client = match pool.acquire().await {
                Ok(c) => c,
                Err(e)
                    if matches!(
                        e.failure_class(),
                        FailureClass::SourceAbsent | FailureClass::TransientRemote
                    ) =>
                {
                    last_err = Some(nntp_fail(e));
                    continue;
                }
                Err(e) => return Err(nntp_fail(e)),
            };
            let block = match client.body(Selector::MessageId(&seg.message_id)).await {
                Ok(b) => b,
                Err(e)
                    if matches!(
                        e.failure_class(),
                        FailureClass::SourceAbsent | FailureClass::TransientRemote
                    ) =>
                {
                    let _ = client.quit().await;
                    last_err = Some(nntp_fail(e));
                    continue;
                }
                Err(e) => return Err(nntp_fail(e)),
            };
            match block.decode_yenc(YencDecoder::new(Vec::new())).await {
                Ok(res) => {
                    let _ = client.quit().await;
                    decoded_segment = Some(res);
                    break;
                }
                Err(e)
                    if matches!(
                        e.failure_class(),
                        FailureClass::SourceAbsent
                            | FailureClass::TransientRemote
                            | FailureClass::IntegrityOrSecurity
                    ) =>
                {
                    last_err = Some(block_fail(e));
                    continue;
                }
                Err(e) => return Err(block_fail(e)),
            }
        }

        let Some((part, data)) = decoded_segment else {
            return Err(last_err.unwrap_or_else(|| {
                ContractError::Persistence(format!("segment {} unavailable", seg.message_id))
            }));
        };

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
