use super::ingest::{IngestCounts, IngestRecord, MAX_INGEST_BATCH, ingest_one};
use super::{ContainedCatalogHandle, SqliteRuntimeInfo, content_type_name, open_contained_catalog};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use schmooze_contracts::{
    CURRENT_SEMANTIC_VERSION, ContentType, ContractError, EpochId, FileId, GroupId, MembershipId,
    ProviderEndpointId, QueryPublicationMeta, SetId,
};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

pub(crate) fn persistence(error: impl std::fmt::Display) -> ContractError {
    ContractError::Persistence(error.to_string())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalCopyRow {
    pub local_copy_id: i64,
    pub file_id: FileId,
    pub managed_rel_path: String,
    pub blake3_hex: String,
    pub byte_size: u64,
    pub state: String,
    pub verified_at_utc: i64,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderEndpointInput {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub tls_mode: String,
    pub role: String,
    pub max_connections: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderDeleteOutcome {
    Deleted,
    DisabledInUse,
    NotFound,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderEndpointRow {
    pub endpoint_id: ProviderEndpointId,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub tls_mode: String,
    pub role: String,
    pub max_connections: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewsgroupRow {
    pub group_id: GroupId,
    pub group_name: String,
    pub followed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileSegmentRef {
    pub segment_id: i64,
    pub message_id: String,
    pub part_number: i64,
    pub range_start: u64,
    pub range_end: u64,
    pub variant_id: i64,
    pub declared_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrawlCandidate {
    pub message_id: Option<String>,
    pub raw_subject: String,
    pub base_subject: String,
    pub sender: Option<String>,
    pub post_date_utc: Option<i64>,
    pub declared_bytes: Option<i64>,
    pub article_number: i64,
    pub observed_at_utc: i64,
    pub filename: Option<String>,
    pub content_type: ContentType,
    pub part_number: i64,
    pub total_parts: u32,
    pub range_start: i64,
    pub range_end: i64,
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
        let mut current_version: i64 = if empty {
            0
        } else {
            tx.query_row(
                "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
                [],
                |r| r.get(0),
            )
            .map_err(persistence)?
        };
        let migrations: [(i64, &str, &str); 4] = [
            (
                1,
                "0001_init",
                include_str!("../../../../migrations/0001_init.sql"),
            ),
            (
                2,
                "0002_durable_jobs",
                include_str!("../../../../migrations/0002_durable_jobs.sql"),
            ),
            (
                3,
                "0003_grouping_and_browsing",
                include_str!("../../../../migrations/0003_grouping_and_browsing.sql"),
            ),
            (
                4,
                "0004_complete_product",
                include_str!("../../../../migrations/0004_complete_product.sql"),
            ),
        ];
        const MAX_SCHEMA_VERSION: i64 = 4;
        if current_version > MAX_SCHEMA_VERSION {
            return Err(persistence(format!(
                "database schema version {current_version} is newer than supported version {MAX_SCHEMA_VERSION}"
            )));
        }
        for (version, name, sql) in migrations {
            if current_version < version {
                tx.execute_batch(sql).map_err(persistence)?;
                tx.execute(
                    "INSERT INTO schema_migrations VALUES (?1,?2,unixepoch())",
                    params![version, name],
                )
                .map_err(persistence)?;
                current_version = version;
            }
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
        crate::policies::PolicyEngine(self).list_effective_blocked_file_ids()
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

    pub fn upsert_provider_endpoint(
        &self,
        endpoint_id: Option<ProviderEndpointId>,
        input: &ProviderEndpointInput,
    ) -> Result<ProviderEndpointRow, ContractError> {
        let name = input.name.trim();
        let host = input.host.trim();
        if name.is_empty()
            || name.chars().count() > 128
            || host.is_empty()
            || host.len() > 253
            || host
                .chars()
                .any(|c| c.is_whitespace() || c.is_control() || "/\\?#@".contains(c))
            || (host.contains(':') && host.parse::<std::net::Ipv6Addr>().is_err())
            || input.port == 0
            || input.max_connections > 64
            || !matches!(input.tls_mode.as_str(), "implicit_tls" | "starttls")
            || !matches!(input.role.as_str(), "primary" | "fill" | "disabled")
        {
            return Err(ContractError::InvalidQuery(
                "invalid provider endpoint".into(),
            ));
        }
        let handle = self.lock()?;
        let endpoint_id = if let Some(id) = endpoint_id {
            let changed = handle
                .conn
                .execute(
                    "UPDATE provider_endpoints SET name=?1,host=?2,port=?3,tls_mode=?4,role=?5,
                 max_connections=?6,config_generation=config_generation+1 WHERE endpoint_id=?7",
                    params![
                        name,
                        host,
                        input.port,
                        input.tls_mode,
                        input.role,
                        input.max_connections,
                        id.get()
                    ],
                )
                .map_err(persistence)?;
            if changed == 0 {
                return Err(ContractError::InvalidQuery(
                    "provider endpoint not found".into(),
                ));
            }
            id
        } else {
            handle.conn.execute(
                "INSERT INTO provider_endpoints(name,host,port,tls_mode,role,max_connections,config_generation)
                 VALUES(?1,?2,?3,?4,?5,?6,1)",
                params![name, host, input.port, input.tls_mode, input.role, input.max_connections]
            ).map_err(persistence)?;
            ProviderEndpointId::new(handle.conn.last_insert_rowid())
                .ok_or_else(|| persistence("invalid endpoint_id"))?
        };
        Ok(ProviderEndpointRow {
            endpoint_id,
            name: name.into(),
            host: host.into(),
            port: input.port,
            tls_mode: input.tls_mode.clone(),
            role: input.role.clone(),
            max_connections: input.max_connections,
        })
    }

    pub fn delete_provider_endpoint(
        &self,
        endpoint_id: ProviderEndpointId,
    ) -> Result<ProviderDeleteOutcome, ContractError> {
        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let ids = [endpoint_id.get()];
        let in_use: Option<bool> = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM numbering_epochs WHERE endpoint_id=?1)
             FROM provider_endpoints WHERE endpoint_id=?1",
                ids,
                |r| r.get(0),
            )
            .optional()
            .map_err(persistence)?;
        let outcome = match in_use {
            None => ProviderDeleteOutcome::NotFound,
            Some(false) => {
                tx.execute("DELETE FROM provider_endpoints WHERE endpoint_id=?1", ids)
                    .map_err(persistence)?;
                ProviderDeleteOutcome::Deleted
            }
            Some(true) => {
                tx.execute(
                    "UPDATE provider_endpoints SET role='disabled',max_connections=0,
                            config_generation=config_generation+1 WHERE endpoint_id=?1",
                    ids,
                )
                .map_err(persistence)?;
                ProviderDeleteOutcome::DisabledInUse
            }
        };
        tx.commit().map_err(persistence)?;
        Ok(outcome)
    }

    pub fn ensure_followed_newsgroup(
        &self,
        endpoint_id: ProviderEndpointId,
        group_name: &str,
        followed: bool,
    ) -> Result<(GroupId, EpochId), ContractError> {
        let name = group_name.trim();
        if name.is_empty()
            || name.len() > 255
            || name.starts_with('.')
            || name.ends_with('.')
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-_+".contains(&b))
        {
            return Err(ContractError::InvalidQuery("invalid newsgroup name".into()));
        }
        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let id = endpoint_id.get();
        let exists: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM provider_endpoints WHERE endpoint_id=?1)",
                [id],
                |r| r.get(0),
            )
            .map_err(persistence)?;
        if !exists {
            return Err(ContractError::InvalidQuery(
                "provider endpoint not found".into(),
            ));
        }
        let group: i64 = tx
            .query_row(
                "INSERT INTO newsgroups(group_name,followed) VALUES(?1,?2)
             ON CONFLICT(group_name) DO UPDATE SET followed=excluded.followed RETURNING group_id",
                params![name, followed],
                |r| r.get(0),
            )
            .map_err(persistence)?;
        let active = tx.query_row(
            "SELECT epoch_id FROM numbering_epochs WHERE endpoint_id=?1 AND group_id=?2 AND status='active'
             ORDER BY epoch_seq DESC LIMIT 1", [id, group], |r| r.get(0)
        ).optional().map_err(persistence)?;
        let epoch = match active {
            Some(epoch) => epoch,
            None => tx.query_row(
                "INSERT INTO numbering_epochs(endpoint_id,group_id,epoch_seq,status,created_at_utc)
                 SELECT ?1,?2,COALESCE(MAX(epoch_seq),0)+1,'active',unixepoch()
                 FROM numbering_epochs WHERE endpoint_id=?1 AND group_id=?2 RETURNING epoch_id",
                [id, group], |r| r.get(0)
            ).map_err(persistence)?
        };
        tx.commit().map_err(persistence)?;
        Ok((
            GroupId::new(group).ok_or_else(|| persistence("invalid group_id"))?,
            EpochId::new(epoch).ok_or_else(|| persistence("invalid epoch_id"))?,
        ))
    }

    pub fn list_provider_endpoints(&self) -> Result<Vec<ProviderEndpointRow>, ContractError> {
        let handle = self.lock()?;
        let mut stmt = handle
            .conn
            .prepare(
                "SELECT endpoint_id,name,host,port,tls_mode,role,max_connections
                 FROM provider_endpoints ORDER BY endpoint_id",
            )
            .map_err(persistence)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, i64>(6)?,
                ))
            })
            .map_err(persistence)?;
        let mut out = Vec::new();
        for row in rows {
            let (id, name, host, port, tls_mode, role, max_conn) = row.map_err(persistence)?;
            out.push(ProviderEndpointRow {
                endpoint_id: ProviderEndpointId::new(id)
                    .ok_or_else(|| persistence("invalid endpoint_id"))?,
                name,
                host,
                port: u16::try_from(port).map_err(persistence)?,
                tls_mode,
                role,
                max_connections: u32::try_from(max_conn).map_err(persistence)?,
            });
        }
        Ok(out)
    }

    pub fn list_newsgroups(&self) -> Result<Vec<NewsgroupRow>, ContractError> {
        let handle = self.lock()?;
        let mut stmt = handle
            .conn
            .prepare("SELECT group_id,group_name,followed FROM newsgroups ORDER BY group_id")
            .map_err(persistence)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)? != 0,
                ))
            })
            .map_err(persistence)?;
        let mut out = Vec::new();
        for row in rows {
            let (id, group_name, followed) = row.map_err(persistence)?;
            out.push(NewsgroupRow {
                group_id: GroupId::new(id).ok_or_else(|| persistence("invalid group_id"))?,
                group_name,
                followed,
            });
        }
        Ok(out)
    }

    pub fn list_unresolved_ranges(
        &self,
        epoch_id: EpochId,
        limit: usize,
    ) -> Result<Vec<(u64, u64)>, ContractError> {
        let limit_i64 = i64::try_from(limit).map_err(persistence)?;
        let handle = self.lock()?;
        let mut stmt = handle
            .conn
            .prepare(
                "SELECT range_start, range_end
                 FROM crawl_ranges
                 WHERE epoch_id=?1 AND state='unresolved'
                 ORDER BY updated_at_utc ASC, range_start ASC
                 LIMIT ?2",
            )
            .map_err(persistence)?;
        let rows = stmt
            .query_map(params![epoch_id.get(), limit_i64], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
            })
            .map_err(persistence)?;
        let mut out = Vec::new();
        for row in rows {
            let (lo, hi) = row.map_err(persistence)?;
            out.push((
                u64::try_from(lo).map_err(persistence)?,
                u64::try_from(hi).map_err(persistence)?,
            ));
        }
        Ok(out)
    }

    pub fn mark_unresolved_range_pruned(
        &self,
        epoch_id: EpochId,
        range_start: u64,
        range_end: u64,
    ) -> Result<(), ContractError> {
        let lo = i64::try_from(range_start).map_err(persistence)?;
        let hi = i64::try_from(range_end).map_err(persistence)?;
        self.lock()?
            .conn
            .execute(
                "UPDATE crawl_ranges
                 SET state='pruned', updated_at_utc=unixepoch()
                 WHERE epoch_id=?1 AND range_start=?2 AND range_end=?3 AND state='unresolved'",
                params![epoch_id.get(), lo, hi],
            )
            .map_err(persistence)?;
        Ok(())
    }

    pub fn next_new_crawl_start(&self, epoch_id: EpochId) -> Result<Option<u64>, ContractError> {
        let max_hi: Option<i64> = self
            .lock()?
            .conn
            .query_row(
                "SELECT MAX(range_end) FROM crawl_ranges
                 WHERE epoch_id=?1 AND state IN ('processed','unresolved','pruned')",
                [epoch_id.get()],
                |r| r.get(0),
            )
            .map_err(persistence)?;
        max_hi
            .map(|hi| {
                u64::try_from(hi)
                    .map(|v| v.saturating_add(1))
                    .map_err(persistence)
            })
            .transpose()
    }

    pub fn ingest_crawl_batch(
        &self,
        epoch_id: EpochId,
        range_start: u64,
        range_end: u64,
        range_state: &str,
        candidates: &[CrawlCandidate],
    ) -> Result<IngestCounts, ContractError> {
        if candidates.len() > MAX_INGEST_BATCH {
            return Err(persistence("ingest batch exceeds 512 observations"));
        }
        if range_start == 0 || range_end < range_start {
            return Err(persistence("invalid crawl range bounds"));
        }
        let lo_i64 = i64::try_from(range_start).map_err(persistence)?;
        let hi_i64 = i64::try_from(range_end).map_err(persistence)?;
        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let revision = publication(&tx)
            .map_err(persistence)?
            .catalog_revision
            .checked_add(1)
            .ok_or_else(|| persistence("catalog revision overflow"))?;
        let mut next_file_id: i64 = tx
            .query_row("SELECT COALESCE(MAX(file_id), 0) + 1 FROM files", [], |r| {
                r.get(0)
            })
            .map_err(persistence)?;

        let mut counts = IngestCounts::default();
        for cand in candidates {
            let norm_subject = cand.base_subject.to_lowercase();
            let norm_sender = cand.sender.as_deref().map(str::to_lowercase);

            // Replay check first: existing (epoch_id, article_number, part_number) reuses its file_id.
            let existing_replay: Option<i64> = tx
                .prepare_cached(
                    "SELECT fs.file_id
                     FROM article_locations al
                     JOIN file_segments fs ON fs.article_id = al.article_id
                     WHERE al.epoch_id = ?1 AND al.article_number = ?2 AND fs.part_number = ?3
                     ORDER BY fs.segment_id
                     LIMIT 1",
                )
                .and_then(|mut q| {
                    q.query_row(
                        params![epoch_id.get(), cand.article_number, cand.part_number],
                        |r| r.get(0),
                    )
                    .optional()
                })
                .map_err(persistence)?;

            let file_id = if let Some(fid) = existing_replay {
                FileId::new(fid).ok_or_else(|| persistence("invalid file_id"))?
            } else if cand.total_parts > 1 {
                let matched: Option<i64> = if let Some(fname) = cand.filename.as_deref() {
                    tx.prepare_cached(
                        "SELECT f.file_id
                         FROM files f
                         JOIN file_segments s ON s.file_id = f.file_id
                         JOIN article_locations l ON l.article_id = s.article_id
                         WHERE l.epoch_id = ?1
                           AND f.display_filename = ?2
                           AND f.normalized_sender IS ?3
                           AND f.completeness != 'structurally_complete'
                           AND NOT EXISTS (
                               SELECT 1 FROM file_segments s2
                               WHERE s2.file_id = f.file_id
                                 AND s2.variant_id = 1
                                 AND s2.part_number = ?4
                           )
                         ORDER BY f.file_id DESC
                         LIMIT 1",
                    )
                    .and_then(|mut q| {
                        q.query_row(
                            params![
                                epoch_id.get(),
                                fname,
                                norm_sender.as_deref(),
                                cand.part_number
                            ],
                            |r| r.get(0),
                        )
                        .optional()
                    })
                    .map_err(persistence)?
                } else {
                    tx.prepare_cached(
                        "SELECT f.file_id
                         FROM files f
                         JOIN file_segments s ON s.file_id = f.file_id
                         JOIN article_locations l ON l.article_id = s.article_id
                         WHERE l.epoch_id = ?1
                           AND f.display_filename IS NULL
                           AND f.normalized_subject = ?2
                           AND f.normalized_sender IS ?3
                           AND f.completeness != 'structurally_complete'
                           AND NOT EXISTS (
                               SELECT 1 FROM file_segments s2
                               WHERE s2.file_id = f.file_id
                                 AND s2.variant_id = 1
                                 AND s2.part_number = ?4
                           )
                         ORDER BY f.file_id DESC
                         LIMIT 1",
                    )
                    .and_then(|mut q| {
                        q.query_row(
                            params![
                                epoch_id.get(),
                                &norm_subject,
                                norm_sender.as_deref(),
                                cand.part_number
                            ],
                            |r| r.get(0),
                        )
                        .optional()
                    })
                    .map_err(persistence)?
                };
                if let Some(fid) = matched {
                    FileId::new(fid).ok_or_else(|| persistence("invalid file_id"))?
                } else {
                    let fid =
                        FileId::new(next_file_id).ok_or_else(|| persistence("invalid file_id"))?;
                    next_file_id += 1;
                    fid
                }
            } else {
                let fid =
                    FileId::new(next_file_id).ok_or_else(|| persistence("invalid file_id"))?;
                next_file_id += 1;
                fid
            };

            let record = IngestRecord {
                message_id: cand.message_id.clone(),
                subject: cand.raw_subject.clone(),
                sender: cand.sender.clone(),
                post_date_utc: cand.post_date_utc,
                declared_bytes: cand.declared_bytes,
                epoch_id,
                article_number: cand.article_number,
                observed_at_utc: cand.observed_at_utc,
                file_id,
                filename: cand.filename.clone(),
                content_type: cand.content_type,
                known_bytes: (cand.total_parts == 1)
                    .then_some(cand.declared_bytes)
                    .flatten(),
                part_number: cand.part_number,
                range_start: cand.range_start,
                range_end: cand.range_end,
            };
            let before = tx.total_changes();
            ingest_one(&tx, &record, revision, Some(&norm_subject))?;
            if tx.total_changes() == before {
                counts.ignored += 1;
            } else {
                counts.inserted += 1;
            }
        }

        if counts.inserted > 0 {
            tx.execute(
                "UPDATE catalog_meta SET catalog_revision=? WHERE id=1",
                [revision],
            )
            .map_err(persistence)?;
        }

        if range_state == "processed" {
            tx.execute(
                "UPDATE crawl_ranges
                 SET state='processed', updated_at_utc=unixepoch()
                 WHERE epoch_id=?1 AND state='unresolved' AND range_start >= ?2 AND range_end <= ?3",
                params![epoch_id.get(), lo_i64, hi_i64],
            )
            .map_err(persistence)?;
        }
        let existing_range: Option<i64> = tx
            .query_row(
                "SELECT range_id FROM crawl_ranges
                 WHERE epoch_id=?1 AND range_start=?2 AND range_end=?3
                 ORDER BY range_id DESC LIMIT 1",
                params![epoch_id.get(), lo_i64, hi_i64],
                |r| r.get(0),
            )
            .optional()
            .map_err(persistence)?;
        if let Some(range_id) = existing_range {
            tx.execute(
                "UPDATE crawl_ranges SET state=?2, updated_at_utc=unixepoch() WHERE range_id=?1",
                params![range_id, range_state],
            )
            .map_err(persistence)?;
        } else {
            tx.execute(
                "INSERT INTO crawl_ranges(epoch_id,range_start,range_end,state,updated_at_utc)
                 VALUES(?1,?2,?3,?4,unixepoch())",
                params![epoch_id.get(), lo_i64, hi_i64, range_state],
            )
            .map_err(persistence)?;
        }
        tx.commit().map_err(persistence)?;
        Ok(counts)
    }

    pub fn get_file_segments(&self, file_id: FileId) -> Result<Vec<FileSegmentRef>, ContractError> {
        let handle = self.lock()?;
        let mut stmt = handle
            .conn
            .prepare(
                "SELECT s.segment_id,a.message_id,s.part_number,s.range_start,s.range_end,s.variant_id,a.declared_bytes
                 FROM file_segments s
                 JOIN articles a ON a.article_id=s.article_id
                 WHERE s.file_id=?1 AND a.message_id IS NOT NULL
                 ORDER BY s.variant_id, s.part_number, s.segment_id",
            )
            .map_err(persistence)?;
        let rows = stmt
            .query_map([file_id.get()], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, Option<i64>>(6)?,
                ))
            })
            .map_err(persistence)?;
        let mut out = Vec::new();
        for row in rows {
            let (segment_id, message_id, part_number, rs, re, variant_id, decl) =
                row.map_err(persistence)?;
            out.push(FileSegmentRef {
                segment_id,
                message_id,
                part_number,
                range_start: u64::try_from(rs).map_err(persistence)?,
                range_end: u64::try_from(re).map_err(persistence)?,
                variant_id,
                declared_bytes: decl
                    .map(|v| u64::try_from(v).map_err(persistence))
                    .transpose()?,
            });
        }
        Ok(out)
    }

    pub fn mark_file_reconstructed(
        &self,
        file_id: FileId,
        blake3_hex: &str,
        known_bytes: u64,
        completeness: &str,
        availability: &str,
    ) -> Result<QueryPublicationMeta, ContractError> {
        let bytes_i64 = i64::try_from(known_bytes).map_err(persistence)?;
        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let existing: Option<(Option<String>, String)> = tx
            .query_row(
                "SELECT blake3_hex, completeness FROM files WHERE file_id=?1",
                [file_id.get()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(persistence)?;
        let Some((existing_hash, existing_completeness)) = existing else {
            return Err(persistence(format!("unknown file_id {}", file_id.get())));
        };
        if existing_completeness == "structurally_complete"
            && existing_hash.as_deref().is_some_and(|h| h != blake3_hex)
        {
            return Err(persistence(format!(
                "integrity conflict for structurally_complete file_id {}: stored hash {} != {}",
                file_id.get(),
                existing_hash.as_deref().unwrap_or_default(),
                blake3_hex
            )));
        }
        let changed = tx
            .execute(
                "UPDATE files
                 SET blake3_hex=?2, known_bytes=?3, completeness=?4, availability=?5
                 WHERE file_id=?1",
                params![
                    file_id.get(),
                    blake3_hex,
                    bytes_i64,
                    completeness,
                    availability
                ],
            )
            .map_err(persistence)?;
        if changed == 0 {
            return Err(persistence(format!("unknown file_id {}", file_id.get())));
        }
        tx.execute(
            "UPDATE catalog_meta SET catalog_revision=catalog_revision+1 WHERE id=1",
            [],
        )
        .map_err(persistence)?;
        let meta = publication(&tx).map_err(persistence)?;
        tx.commit().map_err(persistence)?;
        Ok(meta)
    }

    pub fn list_local_copies(&self) -> Result<Vec<LocalCopyRow>, ContractError> {
        let handle = self.lock()?;
        let mut stmt = handle.conn.prepare(
            "SELECT local_copy_id, file_id, managed_rel_path, blake3_hex, byte_size, state, verified_at_utc
             FROM local_copies ORDER BY local_copy_id DESC"
        ).map_err(persistence)?;
        stmt.query_map([], |row| {
            Ok(LocalCopyRow {
                local_copy_id: row.get(0)?,
                file_id: FileId(row.get(1)?),
                managed_rel_path: row.get(2)?,
                blake3_hex: row.get(3)?,
                byte_size: {
                    let size: i64 = row.get(4)?;
                    u64::try_from(size)
                        .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(4, size))?
                },
                state: row.get(5)?,
                verified_at_utc: row.get(6)?,
            })
        })
        .map_err(persistence)?
        .collect::<rusqlite::Result<_>>()
        .map_err(persistence)
    }

    pub fn get_file_display_filename(
        &self,
        file_id: FileId,
    ) -> Result<Option<String>, ContractError> {
        self.lock()?
            .conn
            .query_row(
                "SELECT display_filename FROM files WHERE file_id=?1",
                [file_id.get()],
                |row| row.get(0),
            )
            .optional()
            .map(Option::flatten)
            .map_err(persistence)
    }

    pub fn get_local_copy_for_path(
        &self,
        file_id: FileId,
        managed_rel_path: &str,
    ) -> Result<Option<String>, ContractError> {
        self.lock()?
            .conn
            .query_row(
                "SELECT managed_rel_path FROM local_copies
                 WHERE file_id=?1 AND managed_rel_path=?2 AND state='finalized'
                 LIMIT 1",
                params![file_id.get(), managed_rel_path],
                |r| r.get(0),
            )
            .optional()
            .map_err(persistence)
    }
}
