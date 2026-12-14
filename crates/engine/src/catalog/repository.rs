use super::{ContainedCatalogHandle, open_contained_catalog};
use rusqlite::{Connection, TransactionBehavior};
use schmooze_contracts::{CURRENT_SEMANTIC_VERSION, ContractError, QueryPublicationMeta};
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

pub(crate) fn persistence(error: impl std::fmt::Display) -> ContractError {
    ContractError::Persistence(error.to_string())
}

pub struct SqliteCatalog {
    handle: Mutex<ContainedCatalogHandle>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct CheckpointMetrics {
    pub busy: bool,
    pub wal_frames: i64,
    pub checkpointed_frames: i64,
}

pub(crate) fn publication(conn: &Connection) -> rusqlite::Result<QueryPublicationMeta> {
    conn.query_row(
        "SELECT catalog_revision,policy_generation FROM catalog_meta WHERE id=1",
        [],
        |r| {
            Ok(QueryPublicationMeta {
                semantic_version: CURRENT_SEMANTIC_VERSION,
                catalog_revision: r.get(0)?,
                policy_generation: r.get(1)?,
            })
        },
    )
}

impl SqliteCatalog {
    pub fn open(catalog_dir: &Path) -> Result<Self, ContractError> {
        let mut handle = open_contained_catalog(catalog_dir)?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let empty: bool = tx
            .query_row("SELECT NOT EXISTS(SELECT 1 FROM sqlite_schema)", [], |r| {
                r.get(0)
            })
            .map_err(persistence)?;
        if empty {
            tx.execute_batch(include_str!("../../../../migrations/0001_init.sql"))
                .map_err(persistence)?;
            tx.execute(
                "INSERT INTO schema_migrations VALUES (1,'0001_init',unixepoch())",
                [],
            )
            .map_err(persistence)?;
        }
        publication(&tx).map_err(persistence)?;
        tx.commit().map_err(persistence)?;
        Ok(Self {
            handle: Mutex::new(handle),
        })
    }

    pub(crate) fn lock(&self) -> Result<MutexGuard<'_, ContainedCatalogHandle>, ContractError> {
        self.handle
            .lock()
            .map_err(|_| persistence("catalog lock poisoned"))
    }

    /// One passive attempt. Readers may leave frames outstanding for the next maintenance cycle.
    pub fn checkpoint_passive(&self) -> Result<CheckpointMetrics, ContractError> {
        self.lock()?
            .conn
            .query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |r| {
                Ok(CheckpointMetrics {
                    busy: r.get(0)?,
                    wal_frames: r.get(1)?,
                    checkpointed_frames: r.get(2)?,
                })
            })
            .map_err(persistence)
    }

    /// Actual allocated B-tree bytes, including indexes and FTS shadow tables.
    pub fn dbstat_bytes(&self) -> Result<Vec<(String, u64)>, ContractError> {
        let handle = self.lock()?;
        handle
            .conn
            .prepare("SELECT name,sum(pgsize) FROM dbstat GROUP BY name ORDER BY name")
            .and_then(|mut stmt| {
                stmt.query_map([], |r| {
                    let name: String = r.get(0)?;
                    let bytes: i64 = r.get(1)?;
                    Ok((name, u64::try_from(bytes).unwrap_or(0)))
                })?
                .collect()
            })
            .map_err(persistence)
    }
}
