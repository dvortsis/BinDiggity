//! Policy-enforced download orchestration: verified retrieval + atomic no-clobber publication.

use crate::catalog::SqliteCatalog;
use crate::nntp::Pool;
use crate::retrieval::{DownloadProgress, retrieve_to_stage};
use crate::storage::{DestinationRoot, FilesystemIntentManager, PrivateRootManager};
use bindiggity_contracts::{ContractError, FileId};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadOutcome {
    pub op_id: String,
    pub managed_rel_path: String,
    pub blake3_hex: String,
    pub byte_size: u64,
}

/// How the owner of a running download stops and observes it.
pub struct DownloadControl<'a> {
    /// Once set, the download records its finished parts and returns an error.
    pub cancel: &'a AtomicBool,
    pub report: &'a mut (dyn FnMut(DownloadProgress) + Send),
}

pub async fn download_and_publish(
    root: &PrivateRootManager,
    catalog: &SqliteCatalog,
    pools: &[&Pool],
    file_id: FileId,
    dest_root: DestinationRoot,
    dest_rel_path: &str,
) -> Result<DownloadOutcome, ContractError> {
    download_and_publish_cancellable(
        root,
        catalog,
        pools,
        file_id,
        dest_root,
        dest_rel_path,
        DownloadControl {
            cancel: &AtomicBool::new(false),
            report: &mut |_| {},
        },
    )
    .await
}

pub async fn download_and_publish_cancellable(
    root: &PrivateRootManager,
    catalog: &SqliteCatalog,
    pools: &[&Pool],
    file_id: FileId,
    dest_root: DestinationRoot,
    dest_rel_path: &str,
    control: DownloadControl<'_>,
) -> Result<DownloadOutcome, ContractError> {
    if !crate::policies::PolicyEngine(catalog)
        .evaluate_file_permissions(file_id)?
        .retrievable
    {
        return Err(ContractError::Unauthorized(format!(
            "file {} is personally blocked",
            file_id.get()
        )));
    }
    let DownloadControl { cancel, report } = control;
    if cancel.load(Ordering::Acquire) {
        return Err(ContractError::Persistence("cancelled by user".into()));
    }
    let intents = FilesystemIntentManager::new(root, catalog);
    let mut stage = intents.open_stage(file_id, dest_root, dest_rel_path)?;
    // On failure the stage is only dropped, not discarded: verified parts stay on
    // disk and the next attempt continues from them.
    let digest =
        retrieve_to_stage(root, catalog, pools, file_id, &mut stage, cancel, report).await?;
    // Re-check right before publishing in case a personal block landed during NNTP retrieval.
    if !crate::policies::PolicyEngine(catalog)
        .evaluate_file_permissions(file_id)?
        .retrievable
    {
        intents.discard_stage(stage)?;
        return Err(ContractError::Unauthorized(format!(
            "file {} is personally blocked",
            file_id.get()
        )));
    }
    if cancel.load(Ordering::Acquire) {
        return Err(ContractError::Persistence("cancelled by user".into()));
    }
    catalog.mark_file_reconstructed(
        file_id,
        &digest.blake3_hex,
        digest.size,
        "structurally_complete",
        "available",
    )?;
    let op_id = intents.publish_stage(stage, &digest)?;
    let expected_rel_path = format!("{}/{dest_rel_path}", dest_root.name());
    let managed_rel_path = catalog
        .get_local_copy_for_path(file_id, &expected_rel_path)?
        .ok_or_else(|| {
            ContractError::Persistence(format!(
                "missing finalized local copy for file {} at {}",
                file_id.get(),
                expected_rel_path
            ))
        })?;
    Ok(DownloadOutcome {
        op_id,
        managed_rel_path,
        blake3_hex: digest.blake3_hex,
        byte_size: digest.size,
    })
}
