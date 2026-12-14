use super::{ContainedCatalogHandle, SqliteRuntimeInfo, content_type_name, open_contained_catalog};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use schmooze_contracts::{
    CURRENT_SEMANTIC_VERSION, ContentType, ContractError, EpochId, FileId, GroupId, MembershipId,
    ProviderEndpointId, QueryPublicationMeta, SetId,
};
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

    pub fn runtime_info(&self) -> Result<SqliteRuntimeInfo, ContractError> {
        Ok(self.lock()?.runtime.clone())
    }

    /// Idempotently enrolls a provider endpoint, newsgroup, and active epoch `1` for ingestion.
    pub fn ensure_provider_group_epoch(
        &self,
        provider_name: &str,
        host: &str,
        port: u16,
        group_name: &str,
    ) -> Result<(ProviderEndpointId, GroupId, EpochId), ContractError> {
        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;

        let endpoint_raw: i64 = match tx
            .query_row(
                "SELECT endpoint_id FROM provider_endpoints WHERE name=?1 AND host=?2 AND port=?3 LIMIT 1",
                params![provider_name, host, i64::from(port)],
                |r| r.get(0),
            )
            .optional()
            .map_err(persistence)?
        {
            Some(id) => id,
            None => {
                tx.execute(
                    "INSERT INTO provider_endpoints(name,host,port,tls_mode,role,max_connections)
                     VALUES(?1,?2,?3,'implicit_tls','primary',4)",
                    params![provider_name, host, i64::from(port)],
                )
                .map_err(persistence)?;
                tx.last_insert_rowid()
            }
        };

        tx.execute(
            "INSERT INTO newsgroups(group_name,followed) VALUES(?1,1) ON CONFLICT(group_name) DO NOTHING",
            [group_name],
        )
        .map_err(persistence)?;
        let group_raw: i64 = tx
            .query_row(
                "SELECT group_id FROM newsgroups WHERE group_name=?1",
                [group_name],
                |r| r.get(0),
            )
            .map_err(persistence)?;

        tx.execute(
            "INSERT INTO numbering_epochs(endpoint_id,group_id,epoch_seq,status,created_at_utc)
             VALUES(?1,?2,1,'active',unixepoch())
             ON CONFLICT(endpoint_id,group_id,epoch_seq) DO NOTHING",
            params![endpoint_raw, group_raw],
        )
        .map_err(persistence)?;
        let epoch_raw: i64 = tx
            .query_row(
                "SELECT epoch_id FROM numbering_epochs WHERE endpoint_id=?1 AND group_id=?2 AND epoch_seq=1",
                params![endpoint_raw, group_raw],
                |r| r.get(0),
            )
            .map_err(persistence)?;

        tx.commit().map_err(persistence)?;
        Ok((
            ProviderEndpointId::new(endpoint_raw)
                .ok_or_else(|| persistence("invalid endpoint_id"))?,
            GroupId::new(group_raw).ok_or_else(|| persistence("invalid group_id"))?,
            EpochId::new(epoch_raw).ok_or_else(|| persistence("invalid epoch_id"))?,
        ))
    }

    /// Persists an enabled personal `block` rule on `file_id` and advances `policy_generation`.
    pub fn record_personal_block(
        &self,
        file_id: FileId,
    ) -> Result<QueryPublicationMeta, ContractError> {
        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        tx.execute(
            "INSERT INTO policy_rules(axis,target_kind,target_id,enabled,rule_revision)
             SELECT 'block','logical_file',?1,1,1
             WHERE NOT EXISTS (
                 SELECT 1 FROM policy_rules
                 WHERE axis='block' AND target_kind='logical_file' AND target_id=?1 AND enabled=1
             )",
            [file_id.get()],
        )
        .map_err(persistence)?;
        tx.execute(
            "UPDATE catalog_meta SET policy_generation=policy_generation+1 WHERE id=1",
            [],
        )
        .map_err(persistence)?;
        let meta = publication(&tx).map_err(persistence)?;
        tx.commit().map_err(persistence)?;
        Ok(meta)
    }

    pub fn list_blocked_file_ids(&self) -> Result<Vec<FileId>, ContractError> {
        let handle = self.lock()?;
        let mut stmt = handle
            .conn
            .prepare(
                "SELECT DISTINCT target_id FROM policy_rules
                 WHERE enabled=1 AND axis='block' AND target_kind='logical_file' AND target_id IS NOT NULL",
            )
            .map_err(persistence)?;
        let rows = stmt
            .query_map([], |r| r.get::<_, i64>(0))
            .map_err(persistence)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(
                FileId::new(row.map_err(persistence)?)
                    .ok_or_else(|| persistence("invalid blocked file_id"))?,
            );
        }
        Ok(out)
    }

    /// Freezes a deduplicated canonical set of `file_ids` into `selection_manifests`.
    pub fn create_selection_manifest(
        &self,
        action_kind: &str,
        file_ids: &[FileId],
    ) -> Result<(i64, String, QueryPublicationMeta), ContractError> {
        if action_kind.is_empty() {
            return Err(ContractError::InvalidQuery("empty action_kind".into()));
        }
        let mut sorted: Vec<i64> = file_ids.iter().map(|id| id.get()).collect();
        sorted.sort_unstable();
        sorted.dedup();

        let mut hasher = blake3::Hasher::new();
        hasher.update(action_kind.as_bytes());
        hasher.update(&[0]);
        for id in &sorted {
            hasher.update(&id.to_le_bytes());
        }
        let digest_hex = hasher.finalize().to_hex().to_string();

        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let meta = publication(&tx).map_err(persistence)?;
        tx.execute(
            "INSERT INTO selection_manifests(digest_hex,action_kind,catalog_revision,policy_generation,created_at_utc)
             VALUES(?1,?2,?3,?4,unixepoch())",
            params![digest_hex, action_kind, meta.catalog_revision, meta.policy_generation],
        )
        .map_err(persistence)?;
        let manifest_id = tx.last_insert_rowid();
        {
            let mut stmt = tx
                .prepare("INSERT INTO selection_manifest_items(manifest_id,file_id) VALUES(?1,?2)")
                .map_err(persistence)?;
            for id in &sorted {
                stmt.execute(params![manifest_id, id])
                    .map_err(persistence)?;
            }
        }
        tx.commit().map_err(persistence)?;
        Ok((manifest_id, digest_hex, meta))
    }

    pub fn list_selection_manifest_items(
        &self,
        manifest_id: i64,
    ) -> Result<Vec<FileId>, ContractError> {
        let handle = self.lock()?;
        let mut stmt = handle
            .conn
            .prepare(
                "SELECT file_id FROM selection_manifest_items WHERE manifest_id=?1 ORDER BY file_id",
            )
            .map_err(persistence)?;
        let rows = stmt
            .query_map([manifest_id], |r| r.get::<_, i64>(0))
            .map_err(persistence)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(
                FileId::new(row.map_err(persistence)?)
                    .ok_or_else(|| persistence("invalid file_id in manifest"))?,
            );
        }
        Ok(out)
    }

    pub fn upsert_set_with_members(
        &self,
        set_id: SetId,
        title: &str,
        content_type: ContentType,
        members: &[(MembershipId, FileId, i64)],
    ) -> Result<(), ContractError> {
        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let rev = publication(&tx).map_err(persistence)?.catalog_revision;
        tx.execute(
            "INSERT INTO sets(set_id,title,content_type,set_tag,created_revision)
             VALUES(?1,?2,?3,NULL,?4)
             ON CONFLICT(set_id) DO UPDATE SET title=excluded.title",
            params![set_id.0, title, content_type_name(content_type), rev],
        )
        .map_err(persistence)?;
        for (mid, fid, ordinal) in members {
            tx.execute(
                "INSERT INTO set_members(membership_id,set_id,file_id,ordinal,origin)
                 VALUES(?1,?2,?3,?4,'inferred')
                 ON CONFLICT(set_id,file_id) DO NOTHING",
                params![mid.get(), set_id.0, fid.get(), ordinal],
            )
            .map_err(persistence)?;
        }
        tx.commit().map_err(persistence)
    }

    pub fn record_publishing_intent(
        &self,
        op_id: &str,
        file_id: FileId,
        dest_rel_path: &str,
        payload: &[u8],
        dev_or_vol: &str,
        ino_or_file_id: &str,
    ) -> Result<(), ContractError> {
        let expected_blake3_hex = blake3::hash(payload).to_hex().to_string();
        let expected_size = i64::try_from(payload.len()).map_err(persistence)?;
        self.lock()?
            .conn
            .execute(
                "INSERT INTO filesystem_operations
                 (op_id,file_id,staging_rel_path,dest_root_kind,dest_rel_path,expected_blake3_hex,expected_size,staged_dev_or_vol,staged_ino_or_file_id,state,updated_at_utc)
                 VALUES (?1,?2,?3,'downloads',?4,?5,?6,?7,?8,'publishing',1)",
                params![
                    op_id,
                    file_id.get(),
                    format!(".inflight/{op_id}"),
                    dest_rel_path,
                    expected_blake3_hex,
                    expected_size,
                    dev_or_vol,
                    ino_or_file_id,
                ],
            )
            .map_err(persistence)?;
        Ok(())
    }

    pub fn count_local_copies_matching(&self, like_pattern: &str) -> Result<i64, ContractError> {
        self.lock()?
            .conn
            .query_row(
                "SELECT COUNT(*) FROM local_copies WHERE managed_rel_path LIKE ?1",
                [like_pattern],
                |r| r.get(0),
            )
            .map_err(persistence)
    }
}
