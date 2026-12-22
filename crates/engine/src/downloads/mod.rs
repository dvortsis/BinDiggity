//! Policy-enforced download orchestration: verified retrieval + atomic no-clobber publication.

use crate::catalog::SqliteCatalog;
use crate::nntp::Pool;
use crate::retrieval::retrieve_verified_file;
use crate::storage::{DestinationRoot, FilesystemIntentManager, PrivateRootManager};
use bindiggity_contracts::{ContractError, FileId};
use std::io::Cursor;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadOutcome {
    pub op_id: String,
    pub managed_rel_path: String,
    pub blake3_hex: String,
    pub byte_size: u64,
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
        None,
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
    cancel: Option<&AtomicBool>,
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
    if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
        return Err(ContractError::Persistence("cancelled by user".into()));
    }
    let payload = retrieve_verified_file(catalog, pools, file_id).await?;
    // Re-check right before publishing in case a personal block landed during NNTP retrieval.
    if !crate::policies::PolicyEngine(catalog)
        .evaluate_file_permissions(file_id)?
        .retrievable
    {
        return Err(ContractError::Unauthorized(format!(
            "file {} is personally blocked",
            file_id.get()
        )));
    }
    let intents = FilesystemIntentManager::new(root, catalog);
    if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
        return Err(ContractError::Persistence("cancelled by user".into()));
    }
    let op_id = intents.publish(
        file_id,
        dest_root,
        dest_rel_path,
        Cursor::new(&payload.bytes),
    )?;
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
        blake3_hex: payload.blake3_hex,
        byte_size: payload.bytes.len() as u64,
    })
}
