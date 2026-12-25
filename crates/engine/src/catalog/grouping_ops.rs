//! Persistent deterministic grouping orchestration, manual set correction workflows,
//! and reversible personal hide policies (`FIC-*`, `AID-*`, `PRD-008`).

use super::SqliteCatalog;
use super::interface::CatalogFileRow;
use super::read::{content_type_name, file_row};
use super::repository::{persistence, publication};
use crate::grouping::{Evidence, GroupKey, PreviousGroup, group};
use bindiggity_contracts::{ContentType, ContractError, FileId, QueryPublicationMeta, SetId};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupingRefreshSummary {
    pub sets_created: usize,
    pub sets_updated: usize,
    pub sets_removed: usize,
    pub deferred_blocks: usize,
    pub meta: QueryPublicationMeta,
}

/// Whether the user worked with the set `s`: confirmed, arranged, tagged or bookmarked it, or made a
/// rule for it. Automatic grouping can add to such a set but never takes a file out of it.
pub(super) const KEPT_SET: &str = "(s.user_confirmed OR s.sequence_locked OR s.set_tag IS NOT NULL
    OR EXISTS (SELECT 1 FROM policy_rules r WHERE r.target_kind='real_set' AND r.target_id=s.set_id)
    OR EXISTS (SELECT 1 FROM bookmarks b WHERE b.target_kind='set' AND b.target_id=s.set_id))";

/// A grouping key as `set_group_keys` and `grouping_rejections` hold it.
pub(super) fn stored_key(content_type: &str, key: &GroupKey) -> String {
    format!("{content_type}:{}", key.encode())
}

pub(super) fn parse_stored_key(content_type: &str, stored: &str) -> Option<GroupKey> {
    GroupKey::decode(stored.strip_prefix(content_type)?.strip_prefix(':')?)
}

fn alloc_monotonic_id(
    tx: &rusqlite::Transaction<'_>,
    entity_kind: &str,
) -> Result<i64, ContractError> {
    alloc_monotonic_ids(tx, entity_kind, 1)
}

/// The first of `count` new IDs that follow each other.
pub(super) fn alloc_monotonic_ids(
    tx: &rusqlite::Transaction<'_>,
    entity_kind: &str,
    count: usize,
) -> Result<i64, ContractError> {
    let table_max: i64 = match entity_kind {
        "set_id" => tx
            .query_row("SELECT COALESCE(MAX(set_id), 0) FROM sets", [], |r| {
                r.get(0)
            })
            .map_err(persistence)?,
        "membership_id" => tx
            .query_row(
                "SELECT COALESCE(MAX(membership_id), 0) FROM set_members",
                [],
                |r| r.get(0),
            )
            .map_err(persistence)?,
        other => {
            return Err(persistence(format!(
                "unknown monotonic entity kind {other}"
            )));
        }
    };
    let floor: i64 = tx
        .query_row(
            "SELECT next_id FROM monotonic_id_floors WHERE entity_kind = ?1",
            [entity_kind],
            |r| r.get(0),
        )
        .optional()
        .map_err(persistence)?
        .unwrap_or(1);
    let next_id = floor.max(table_max + 1);
    tx.execute(
        "INSERT INTO monotonic_id_floors(entity_kind, next_id) VALUES(?1, ?2)
         ON CONFLICT(entity_kind) DO UPDATE SET next_id = excluded.next_id",
        params![entity_kind, next_id + count as i64],
    )
    .map_err(persistence)?;
    Ok(next_id)
}

pub(super) fn cleanup_deleted_membership_policy(
    tx: &rusqlite::Transaction<'_>,
    membership_id: i64,
) -> Result<(), ContractError> {
    tx.prepare_cached(
        "DELETE FROM policy_rules WHERE target_kind = 'membership' AND target_id = ?1",
    )
    .and_then(|mut stmt| stmt.execute([membership_id]))
    .map_err(persistence)?;
    Ok(())
}

fn cleanup_deleted_set_policies(
    tx: &rusqlite::Transaction<'_>,
    set_id: i64,
) -> Result<(), ContractError> {
    tx.execute(
        "DELETE FROM policy_rules
         WHERE target_kind = 'membership'
           AND target_id IN (SELECT membership_id FROM set_members WHERE set_id = ?1)",
        [set_id],
    )
    .map_err(persistence)?;
    tx.execute(
        "DELETE FROM policy_rules WHERE target_kind = 'real_set' AND target_id = ?1",
        [set_id],
    )
    .map_err(persistence)?;
    Ok(())
}

pub(super) fn delete_set(tx: &rusqlite::Transaction<'_>, set_id: i64) -> Result<(), ContractError> {
    cleanup_deleted_set_policies(tx, set_id)?;
    for table in ["set_members", "set_group_keys", "sets"] {
        tx.execute(&format!("DELETE FROM {table} WHERE set_id = ?1"), [set_id])
            .map_err(persistence)?;
    }
    Ok(())
}

fn reject_membership(
    tx: &rusqlite::Transaction<'_>,
    set_id: SetId,
    file_id: FileId,
) -> Result<(), ContractError> {
    let removed_mid: Option<i64> = tx
        .query_row(
            "SELECT membership_id FROM set_members WHERE set_id = ?1 AND file_id = ?2",
            params![set_id.get(), file_id.get()],
            |r| r.get(0),
        )
        .optional()
        .map_err(persistence)?;
    let Some(mid) = removed_mid else {
        return Err(ContractError::InvalidQuery(format!(
            "file {} is not a member of set {}",
            file_id.get(),
            set_id.get()
        )));
    };
    cleanup_deleted_membership_policy(tx, mid)?;
    tx.execute("DELETE FROM set_members WHERE membership_id = ?1", [mid])
        .map_err(persistence)?;
    let group_key: Option<String> = tx
        .query_row(
            "SELECT group_key FROM set_group_keys WHERE set_id = ?1",
            [set_id.get()],
            |r| r.get(0),
        )
        .optional()
        .map_err(persistence)?;
    if let Some(gk) = group_key {
        tx.execute(
            "INSERT OR IGNORE INTO grouping_rejections(group_key, file_id, rejected_at_utc)
                 VALUES(?1, ?2, unixepoch())",
            params![gk, file_id.get()],
        )
        .map_err(persistence)?;
    }
    Ok(())
}

impl SqliteCatalog {
    pub fn remove_selection_relationships(
        &self,
        manifest_id: i64,
        set_id: Option<SetId>,
    ) -> Result<usize, ContractError> {
        let mut h = self.lock()?;
        let tx = h
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let action = super::repository::current_manifest_action(&tx, manifest_id)?;
        if !matches!(
            action.as_str(),
            "remove_from_set" | "delete_set_relationship"
        ) {
            return Err(ContractError::InvalidQuery(
                "not a relationship selection".into(),
            ));
        }
        let sql = "SELECT i.file_id,min(m.set_id),count(m.set_id)
            FROM selection_manifest_items i LEFT JOIN set_members m
              ON m.file_id=i.file_id AND (?2 IS NULL OR m.set_id=?2)
            WHERE i.manifest_id=?1 GROUP BY i.file_id";
        let targets = tx
            .prepare(sql)
            .and_then(|mut stmt| {
                stmt.query_map(params![manifest_id, set_id.map(SetId::get)], |row| {
                    Ok((
                        FileId(row.get(0)?),
                        row.get::<_, Option<i64>>(1)?,
                        row.get::<_, i64>(2)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(persistence)?;
        for &(file, target, count) in &targets {
            let Some(set) = target.filter(|_| count == 1) else {
                return Err(ContractError::InvalidQuery("selection requires one target set per file; specify set_id for ambiguous memberships".into()));
            };
            reject_membership(&tx, SetId(set), file)?;
        }
        if !targets.is_empty() {
            crate::policies::bump_catalog_revision(&tx)?;
        }
        tx.commit().map_err(persistence)?;
        self.aggregates.edited();
        Ok(targets.len())
    }

    /// Runs deterministic evidence-based grouping over non-blocked files of `content_type`
    /// while preserving locked sets, sequence locks, and persistent rejections.
    pub fn refresh_grouping(
        &self,
        content_type: ContentType,
        block_cap: usize,
    ) -> Result<GroupingRefreshSummary, ContractError> {
        self.refresh_grouping_cancellable(content_type, block_cap, &AtomicBool::new(false))
    }

    /// Everything happens in one transaction, so a refresh that sees `cancel`
    /// rolls back and leaves the published sets untouched.
    pub fn refresh_grouping_cancellable(
        &self,
        content_type: ContentType,
        block_cap: usize,
        cancel: &AtomicBool,
    ) -> Result<GroupingRefreshSummary, ContractError> {
        let check_cancel = || {
            if cancel.load(Ordering::Acquire) {
                Err(persistence("cancelled by user"))
            } else {
                Ok(())
            }
        };
        let clamped_cap = block_cap.clamp(2, super::auto_grouping::MAX_SET_FILES);
        let ct_name = content_type_name(content_type);
        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let next_rev = publication(&tx)
            .map_err(persistence)?
            .catalog_revision
            .checked_add(1)
            .ok_or_else(|| persistence("catalog revision overflow"))?;

        let mut existing_sets = Vec::new();
        {
            let mut stmt = tx
                .prepare(&format!(
                    "SELECT s.set_id, {KEPT_SET}, s.membership_locked, s.sequence_locked, k.group_key
                     FROM sets s
                     LEFT JOIN set_group_keys k ON k.set_id = s.set_id
                     WHERE s.content_type = ?1
                     ORDER BY s.set_id"
                ))
                .map_err(persistence)?;
            let rows = stmt
                .query_map([ct_name], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)? != 0,
                        r.get::<_, i64>(2)? != 0,
                        r.get::<_, i64>(3)? != 0,
                        r.get::<_, Option<String>>(4)?,
                    ))
                })
                .map_err(persistence)?;
            for row in rows {
                existing_sets.push(row.map_err(persistence)?);
            }
        }

        let mut previous: BTreeMap<GroupKey, PreviousGroup> = BTreeMap::new();
        let mut existing_by_key: HashMap<String, (SetId, bool, bool, Vec<FileId>)> = HashMap::new();
        let mut non_keyed_members: HashSet<FileId> = HashSet::new();

        for (raw_set_id, kept, membership_locked, sequence_locked, raw_key) in existing_sets {
            check_cancel()?;
            let set_id = SetId(raw_set_id);
            let mut members = Vec::new();
            {
                let mut mstmt = tx
                    .prepare(
                        "SELECT file_id FROM set_members WHERE set_id = ?1 ORDER BY ordinal, membership_id",
                    )
                    .map_err(persistence)?;
                let mrows = mstmt
                    .query_map([raw_set_id], |r| r.get::<_, i64>(0))
                    .map_err(persistence)?;
                for mr in mrows {
                    members.push(FileId(mr.map_err(persistence)?));
                }
            }
            if let Some(key_str) = raw_key
                && let Some(gk) = parse_stored_key(ct_name, &key_str)
            {
                previous.insert(
                    gk,
                    PreviousGroup {
                        members: members.clone(),
                        membership_locked,
                        kept,
                        sequence_locked,
                        rejected: BTreeSet::new(),
                    },
                );
                existing_by_key.insert(key_str, (set_id, membership_locked, kept, members));
            } else {
                // Any legacy or manual set without a GroupKey keeps its existing members reserved.
                non_keyed_members.extend(members);
            }
        }

        // Load persistent rejections (including for groups whose sets temporarily disappeared).
        {
            let mut rstmt = tx
                .prepare("SELECT group_key, file_id FROM grouping_rejections")
                .map_err(persistence)?;
            let rrows = rstmt
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
                .map_err(persistence)?;
            for row in rrows {
                let (raw_key, raw_fid) = row.map_err(persistence)?;
                if let Some(gk) = parse_stored_key(ct_name, &raw_key) {
                    previous
                        .entry(gk)
                        .or_default()
                        .rejected
                        .insert(FileId(raw_fid));
                }
            }
        }

        let mut files: BTreeMap<FileId, Evidence> = BTreeMap::new();
        {
            let mut fstmt = tx
                .prepare(
                    "SELECT f.file_id, f.display_filename, f.normalized_subject, f.normalized_sender
                     FROM files f
                     WHERE f.content_type = ?1
                       AND NOT EXISTS (
                           SELECT 1 FROM policy_rules p
                           WHERE p.enabled = 1
                             AND p.axis = 'block'
                             AND p.target_kind = 'logical_file'
                             AND p.target_id = f.file_id
                       )
                     ORDER BY f.file_id",
                )
                .map_err(persistence)?;
            let frows = fstmt
                .query_map([ct_name], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, Option<String>>(3)?,
                    ))
                })
                .map_err(persistence)?;
            for (index, row) in frows.enumerate() {
                if index.is_multiple_of(1024) {
                    check_cancel()?;
                }
                let (raw_fid, filename, subject, sender) = row.map_err(persistence)?;
                let fid = FileId(raw_fid);
                if non_keyed_members.contains(&fid) {
                    continue;
                }
                files.insert(
                    fid,
                    Evidence {
                        collection_id: None,
                        filename,
                        subject,
                        sender,
                    },
                );
            }
        }

        let grouped = group(&files, &previous, clamped_cap);
        let mut sets_created = 0usize;
        let mut sets_updated = 0usize;
        let mut sets_removed = 0usize;
        let mut seen_keys = HashSet::new();

        for (gk, members) in &grouped.groups {
            check_cancel()?;
            let encoded = stored_key(ct_name, gk);
            seen_keys.insert(encoded.clone());
            if let Some((set_id, membership_locked, _kept, old_members)) =
                existing_by_key.get(&encoded)
            {
                if !*membership_locked && old_members != members {
                    let mut existing_mids: HashMap<FileId, i64> = HashMap::new();
                    {
                        let mut mstmt = tx
                            .prepare(
                                "SELECT file_id, membership_id FROM set_members WHERE set_id = ?1",
                            )
                            .map_err(persistence)?;
                        let mrows = mstmt
                            .query_map([set_id.get()], |r| {
                                Ok((FileId(r.get::<_, i64>(0)?), r.get::<_, i64>(1)?))
                            })
                            .map_err(persistence)?;
                        for mr in mrows {
                            let (fid, mid) = mr.map_err(persistence)?;
                            existing_mids.insert(fid, mid);
                        }
                    }
                    let new_set: HashSet<FileId> = members.iter().copied().collect();
                    for (&old_fid, &old_mid) in &existing_mids {
                        if !new_set.contains(&old_fid) {
                            cleanup_deleted_membership_policy(&tx, old_mid)?;
                            tx.execute(
                                "DELETE FROM set_members WHERE membership_id = ?1",
                                [old_mid],
                            )
                            .map_err(persistence)?;
                        }
                    }
                    for (idx, &fid) in members.iter().enumerate() {
                        let ordinal = (idx + 1) as i64;
                        if let Some(&mid) = existing_mids.get(&fid) {
                            tx.execute(
                                "UPDATE set_members
                                 SET ordinal = ?1, origin = 'inferred', membership_revision = membership_revision + 1
                                 WHERE membership_id = ?2",
                                params![ordinal, mid],
                            )
                            .map_err(persistence)?;
                        } else {
                            let new_mid = alloc_monotonic_id(&tx, "membership_id")?;
                            tx.execute(
                                "INSERT INTO set_members(membership_id,set_id,file_id,ordinal,origin,membership_revision)
                                 VALUES(?1,?2,?3,?4,'inferred',1)",
                                params![new_mid, set_id.get(), fid.get(), ordinal],
                            )
                            .map_err(persistence)?;
                        }
                    }
                    sets_updated += 1;
                }
            } else {
                let new_set_id = alloc_monotonic_id(&tx, "set_id")?;
                let title = gk.display_title();
                tx.execute(
                    "INSERT INTO sets(set_id,title,content_type,user_confirmed,membership_locked,sequence_locked,set_tag,created_revision)
                     VALUES(?1,?2,?3,0,0,0,NULL,?4)",
                    params![new_set_id, title, ct_name, next_rev],
                )
                .map_err(persistence)?;
                tx.execute(
                    "INSERT INTO set_group_keys(set_id,group_key) VALUES(?1,?2)",
                    params![new_set_id, encoded],
                )
                .map_err(persistence)?;
                for (idx, &fid) in members.iter().enumerate() {
                    let new_mid = alloc_monotonic_id(&tx, "membership_id")?;
                    tx.execute(
                        "INSERT INTO set_members(membership_id,set_id,file_id,ordinal,origin,membership_revision)
                         VALUES(?1,?2,?3,?4,'inferred',1)",
                        params![new_mid, new_set_id, fid.get(), (idx + 1) as i64],
                    )
                    .map_err(persistence)?;
                }
                sets_created += 1;
            }
        }

        for (encoded, (set_id, membership_locked, kept, _)) in &existing_by_key {
            check_cancel()?;
            if !*membership_locked && !*kept && !seen_keys.contains(encoded) {
                delete_set(&tx, set_id.get())?;
                sets_removed += 1;
            }
        }

        if sets_created + sets_updated + sets_removed > 0 {
            tx.execute(
                "UPDATE catalog_meta SET catalog_revision = ?1 WHERE id = 1",
                [next_rev],
            )
            .map_err(persistence)?;
        }
        let meta = publication(&tx).map_err(persistence)?;
        tx.commit().map_err(persistence)?;
        Ok(GroupingRefreshSummary {
            sets_created,
            sets_updated,
            sets_removed,
            deferred_blocks: grouped.deferred.len(),
            meta,
        })
    }

    pub fn update_set_metadata(
        &self,
        set_id: SetId,
        title: Option<Option<&str>>,
        set_tag: Option<Option<&str>>,
        user_confirmed: Option<bool>,
        membership_locked: Option<bool>,
        sequence_locked: Option<bool>,
    ) -> Result<QueryPublicationMeta, ContractError> {
        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        struct SetMetaRow {
            title: Option<String>,
            tag: Option<String>,
            user_confirmed: i64,
            membership_locked: i64,
            sequence_locked: i64,
        }
        let existing: Option<SetMetaRow> = tx
            .query_row(
                "SELECT title, set_tag, user_confirmed, membership_locked, sequence_locked
                 FROM sets WHERE set_id = ?1",
                [set_id.get()],
                |r| {
                    Ok(SetMetaRow {
                        title: r.get(0)?,
                        tag: r.get(1)?,
                        user_confirmed: r.get(2)?,
                        membership_locked: r.get(3)?,
                        sequence_locked: r.get(4)?,
                    })
                },
            )
            .optional()
            .map_err(persistence)?;
        let Some(cur) = existing else {
            return Err(ContractError::InvalidQuery(format!(
                "unknown set_id {}",
                set_id.get()
            )));
        };

        let new_title = match title {
            Some(v) => v.map(str::to_owned),
            None => cur.title,
        };
        let new_tag = match set_tag {
            Some(v) => v.map(str::to_owned),
            None => cur.tag,
        };
        let new_uc = user_confirmed.map(i64::from).unwrap_or(cur.user_confirmed);
        let new_ml = membership_locked
            .map(i64::from)
            .unwrap_or(cur.membership_locked);
        let new_sl = sequence_locked
            .map(i64::from)
            .unwrap_or(cur.sequence_locked);

        tx.execute(
            "UPDATE sets
             SET title=?2, set_tag=?3, user_confirmed=?4, membership_locked=?5, sequence_locked=?6
             WHERE set_id=?1",
            params![set_id.get(), new_title, new_tag, new_uc, new_ml, new_sl],
        )
        .map_err(persistence)?;
        tx.execute(
            "UPDATE catalog_meta SET catalog_revision = catalog_revision + 1 WHERE id = 1",
            [],
        )
        .map_err(persistence)?;
        let meta = publication(&tx).map_err(persistence)?;
        tx.commit().map_err(persistence)?;
        self.aggregates.edited();
        Ok(meta)
    }

    pub fn reject_set_member(
        &self,
        set_id: SetId,
        file_id: FileId,
    ) -> Result<QueryPublicationMeta, ContractError> {
        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        reject_membership(&tx, set_id, file_id)?;
        tx.execute(
            "UPDATE catalog_meta SET catalog_revision = catalog_revision + 1 WHERE id = 1",
            [],
        )
        .map_err(persistence)?;
        let meta = publication(&tx).map_err(persistence)?;
        tx.commit().map_err(persistence)?;
        self.aggregates.edited();
        Ok(meta)
    }

    pub fn reorder_set_members(
        &self,
        set_id: SetId,
        ordered_file_ids: &[FileId],
    ) -> Result<QueryPublicationMeta, ContractError> {
        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let exists: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sets WHERE set_id = ?1)",
                [set_id.get()],
                |r| r.get(0),
            )
            .map_err(persistence)?;
        if !exists {
            return Err(ContractError::InvalidQuery(format!(
                "unknown set_id {}",
                set_id.get()
            )));
        }

        let mut existing: HashMap<FileId, i64> = HashMap::new();
        let mut eligible: BTreeSet<FileId> = BTreeSet::new();
        let mut ineligible_in_order: Vec<(FileId, i64)> = Vec::new();
        {
            let mut stmt = tx
                .prepare(
                    "SELECT m.membership_id, m.file_id,
                            NOT EXISTS (
                                SELECT 1 FROM policy_rules p
                                WHERE p.enabled = 1 AND p.axis IN ('hide', 'block') AND (
                                    (p.target_kind = 'logical_file' AND p.target_id = m.file_id) OR
                                    (p.target_kind = 'membership' AND p.target_id = m.membership_id) OR
                                    (p.target_kind = 'real_set' AND p.target_id = m.set_id)
                                )
                            ) AS is_eligible
                     FROM set_members m
                     WHERE m.set_id = ?1
                     ORDER BY m.ordinal, m.membership_id",
                )
                .map_err(persistence)?;
            let rows = stmt
                .query_map([set_id.get()], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        FileId(r.get::<_, i64>(1)?),
                        r.get::<_, i64>(2)? != 0,
                    ))
                })
                .map_err(persistence)?;
            for row in rows {
                let (mid, fid, is_eligible) = row.map_err(persistence)?;
                existing.insert(fid, mid);
                if is_eligible {
                    eligible.insert(fid);
                } else {
                    ineligible_in_order.push((fid, mid));
                }
            }
        }

        let input_set: BTreeSet<FileId> = ordered_file_ids.iter().copied().collect();
        if input_set.len() != ordered_file_ids.len() {
            return Err(ContractError::InvalidQuery(
                "ordered_file_ids must not contain duplicates".into(),
            ));
        }
        let all_keys: BTreeSet<FileId> = existing.keys().copied().collect();
        let reordering_eligible_only = input_set == eligible && eligible.len() < all_keys.len();
        if input_set != all_keys && !reordering_eligible_only {
            return Err(ContractError::InvalidQuery(
                "ordered_file_ids must be an exact permutation of current or eligible set members"
                    .into(),
            ));
        }

        {
            let mut upd = tx
                .prepare_cached(
                    "UPDATE set_members
                     SET ordinal = ?1, origin = 'user_confirmed', membership_revision = membership_revision + 1
                     WHERE membership_id = ?2",
                )
                .map_err(persistence)?;
            let mut next_ord = 1i64;
            for fid in ordered_file_ids {
                let mid = existing[fid];
                upd.execute(params![next_ord, mid]).map_err(persistence)?;
                next_ord += 1;
            }
            if reordering_eligible_only {
                for (_fid, mid) in ineligible_in_order {
                    upd.execute(params![next_ord, mid]).map_err(persistence)?;
                    next_ord += 1;
                }
            }
        }

        tx.execute(
            "UPDATE sets SET sequence_locked = 1, user_confirmed = 1 WHERE set_id = ?1",
            [set_id.get()],
        )
        .map_err(persistence)?;
        tx.execute(
            "UPDATE catalog_meta SET catalog_revision = catalog_revision + 1 WHERE id = 1",
            [],
        )
        .map_err(persistence)?;
        let meta = publication(&tx).map_err(persistence)?;
        tx.commit().map_err(persistence)?;
        self.aggregates.edited();
        Ok(meta)
    }

    pub fn merge_sets(
        &self,
        target_set_id: SetId,
        source_set_ids: &[SetId],
        new_title: Option<&str>,
    ) -> Result<QueryPublicationMeta, ContractError> {
        if source_set_ids.is_empty() {
            return Err(ContractError::InvalidQuery(
                "source_set_ids must not be empty".into(),
            ));
        }
        let uniq_sources: BTreeSet<SetId> = source_set_ids.iter().copied().collect();
        if uniq_sources.len() != source_set_ids.len() || uniq_sources.contains(&target_set_id) {
            return Err(ContractError::InvalidQuery(
                "source_set_ids must be distinct and exclude target_set_id".into(),
            ));
        }

        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let target_ct: Option<String> = tx
            .query_row(
                "SELECT content_type FROM sets WHERE set_id = ?1",
                [target_set_id.get()],
                |r| r.get(0),
            )
            .optional()
            .map_err(persistence)?;
        let Some(target_ct) = target_ct else {
            return Err(ContractError::InvalidQuery(format!(
                "unknown target set_id {}",
                target_set_id.get()
            )));
        };

        let mut target_members: HashSet<FileId> = HashSet::new();
        {
            let mut stmt = tx
                .prepare("SELECT file_id FROM set_members WHERE set_id = ?1")
                .map_err(persistence)?;
            let rows = stmt
                .query_map([target_set_id.get()], |r| r.get::<_, i64>(0))
                .map_err(persistence)?;
            for row in rows {
                target_members.insert(FileId(row.map_err(persistence)?));
            }
        }
        let mut next_ordinal: i64 = tx
            .query_row(
                "SELECT COALESCE(MAX(ordinal), 0) + 1 FROM set_members WHERE set_id = ?1",
                [target_set_id.get()],
                |r| r.get(0),
            )
            .map_err(persistence)?;

        for &src_id in source_set_ids {
            let src_ct: Option<String> = tx
                .query_row(
                    "SELECT content_type FROM sets WHERE set_id = ?1",
                    [src_id.get()],
                    |r| r.get(0),
                )
                .optional()
                .map_err(persistence)?;
            let Some(src_ct) = src_ct else {
                return Err(ContractError::InvalidQuery(format!(
                    "unknown source set_id {}",
                    src_id.get()
                )));
            };
            if src_ct != target_ct {
                return Err(ContractError::InvalidQuery(
                    "cannot merge sets with different content_type".into(),
                ));
            }
            let mut src_files = Vec::new();
            {
                let mut stmt = tx
                    .prepare(
                        "SELECT file_id FROM set_members WHERE set_id = ?1 ORDER BY ordinal, membership_id",
                    )
                    .map_err(persistence)?;
                let rows = stmt
                    .query_map([src_id.get()], |r| r.get::<_, i64>(0))
                    .map_err(persistence)?;
                for row in rows {
                    src_files.push(FileId(row.map_err(persistence)?));
                }
            }
            cleanup_deleted_set_policies(&tx, src_id.get())?;
            tx.execute("DELETE FROM set_members WHERE set_id = ?1", [src_id.get()])
                .map_err(persistence)?;
            tx.execute(
                "DELETE FROM set_group_keys WHERE set_id = ?1",
                [src_id.get()],
            )
            .map_err(persistence)?;
            tx.execute("DELETE FROM sets WHERE set_id = ?1", [src_id.get()])
                .map_err(persistence)?;

            for fid in src_files {
                if target_members.insert(fid) {
                    let new_mid = alloc_monotonic_id(&tx, "membership_id")?;
                    tx.execute(
                        "INSERT INTO set_members(membership_id,set_id,file_id,ordinal,origin,membership_revision)
                         VALUES(?1,?2,?3,?4,'user_confirmed',1)",
                        params![new_mid, target_set_id.get(), fid.get(), next_ordinal],
                    )
                    .map_err(persistence)?;
                    next_ordinal += 1;
                }
            }
        }

        if let Some(title) = new_title {
            tx.execute(
                "UPDATE sets SET membership_locked = 1, user_confirmed = 1, title = ?2 WHERE set_id = ?1",
                params![target_set_id.get(), title],
            )
            .map_err(persistence)?;
        } else {
            tx.execute(
                "UPDATE sets SET membership_locked = 1, user_confirmed = 1 WHERE set_id = ?1",
                [target_set_id.get()],
            )
            .map_err(persistence)?;
        }
        tx.execute(
            "UPDATE catalog_meta SET catalog_revision = catalog_revision + 1 WHERE id = 1",
            [],
        )
        .map_err(persistence)?;
        let meta = publication(&tx).map_err(persistence)?;
        tx.commit().map_err(persistence)?;
        self.aggregates.edited();
        Ok(meta)
    }

    pub fn split_set(
        &self,
        source_set_id: SetId,
        file_ids: &[FileId],
        new_title: Option<&str>,
    ) -> Result<(SetId, QueryPublicationMeta), ContractError> {
        if file_ids.is_empty() {
            return Err(ContractError::InvalidQuery(
                "file_ids for split must not be empty".into(),
            ));
        }
        let uniq: BTreeSet<FileId> = file_ids.iter().copied().collect();
        if uniq.len() != file_ids.len() {
            return Err(ContractError::InvalidQuery(
                "file_ids for split must be distinct".into(),
            ));
        }

        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let src_info: Option<(String, Option<String>)> = tx
            .query_row(
                "SELECT content_type, title FROM sets WHERE set_id = ?1",
                [source_set_id.get()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(persistence)?;
        let Some((ct_name, src_title)) = src_info else {
            return Err(ContractError::InvalidQuery(format!(
                "unknown source set_id {}",
                source_set_id.get()
            )));
        };

        for &fid in file_ids {
            let member: bool = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM set_members WHERE set_id = ?1 AND file_id = ?2)",
                    params![source_set_id.get(), fid.get()],
                    |r| r.get(0),
                )
                .map_err(persistence)?;
            if !member {
                return Err(ContractError::InvalidQuery(format!(
                    "file {} is not a member of set {}",
                    fid.get(),
                    source_set_id.get()
                )));
            }
        }

        let source_group_key: Option<String> = tx
            .query_row(
                "SELECT group_key FROM set_group_keys WHERE set_id = ?1",
                [source_set_id.get()],
                |r| r.get(0),
            )
            .optional()
            .map_err(persistence)?;

        let next_rev = publication(&tx)
            .map_err(persistence)?
            .catalog_revision
            .checked_add(1)
            .ok_or_else(|| persistence("catalog revision overflow"))?;
        let derived_title = new_title
            .map(str::to_owned)
            .or_else(|| src_title.as_deref().map(|t| format!("{t} (split)")));

        let new_set_raw = alloc_monotonic_id(&tx, "set_id")?;
        let new_set_id = SetId::new(new_set_raw).ok_or_else(|| persistence("invalid set_id"))?;
        tx.execute(
            "INSERT INTO sets(set_id,title,content_type,user_confirmed,membership_locked,sequence_locked,set_tag,created_revision)
             VALUES(?1,?2,?3,1,1,0,NULL,?4)",
            params![new_set_raw, derived_title, ct_name, next_rev],
        )
        .map_err(persistence)?;
        tx.execute(
            "INSERT INTO set_group_keys(set_id,group_key) VALUES(?1,?2)",
            params![new_set_raw, format!("manual:{new_set_raw}")],
        )
        .map_err(persistence)?;

        for (idx, &fid) in file_ids.iter().enumerate() {
            let old_mid: Option<i64> = tx
                .query_row(
                    "SELECT membership_id FROM set_members WHERE set_id = ?1 AND file_id = ?2",
                    params![source_set_id.get(), fid.get()],
                    |r| r.get(0),
                )
                .optional()
                .map_err(persistence)?;
            if let Some(mid) = old_mid {
                cleanup_deleted_membership_policy(&tx, mid)?;
                tx.execute("DELETE FROM set_members WHERE membership_id = ?1", [mid])
                    .map_err(persistence)?;
            }
            let new_mid = alloc_monotonic_id(&tx, "membership_id")?;
            tx.execute(
                "INSERT INTO set_members(membership_id,set_id,file_id,ordinal,origin,membership_revision)
                 VALUES(?1,?2,?3,?4,'user_confirmed',1)",
                params![new_mid, new_set_raw, fid.get(), (idx + 1) as i64],
            )
            .map_err(persistence)?;
            if let Some(ref gk) = source_group_key {
                tx.execute(
                    "INSERT OR IGNORE INTO grouping_rejections(group_key,file_id,rejected_at_utc)
                     VALUES(?1,?2,unixepoch())",
                    params![gk, fid.get()],
                )
                .map_err(persistence)?;
            }
        }

        tx.execute(
            "UPDATE catalog_meta SET catalog_revision = ?1 WHERE id = 1",
            [next_rev],
        )
        .map_err(persistence)?;
        let meta = publication(&tx).map_err(persistence)?;
        tx.commit().map_err(persistence)?;
        self.aggregates.edited();
        Ok((new_set_id, meta))
    }

    /// Persists an enabled personal `hide` rule on `file_id` and advances `policy_generation`.
    pub fn record_personal_hide(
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
             SELECT 'hide','logical_file',?1,1,1
             WHERE NOT EXISTS (
                 SELECT 1 FROM policy_rules
                 WHERE axis='hide' AND target_kind='logical_file' AND target_id=?1 AND enabled=1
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

    /// Reverses personal `hide` on `file_id` (leaving `block` policies untouched) and advances `policy_generation`.
    pub fn clear_personal_hide(
        &self,
        file_id: FileId,
    ) -> Result<QueryPublicationMeta, ContractError> {
        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        tx.execute(
            "DELETE FROM policy_rules
             WHERE axis='hide' AND target_kind='logical_file' AND target_id=?1",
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

    /// Lists non-blocked files currently matching an enabled personal `hide` policy.
    pub fn list_hidden_files(&self) -> Result<Vec<CatalogFileRow>, ContractError> {
        let handle = self.checkout_reader()?;
        let mut stmt = handle
            .prepare(
                "SELECT f.*, 1 AS is_personally_hidden, 0 AS is_personally_blocked
                 FROM files f
                 -- From the few rules to their files, not through every file.
                 WHERE f.file_id IN (
                     SELECT p.target_id FROM policy_rules p
                     WHERE p.enabled = 1
                       AND p.axis = 'hide'
                       AND p.target_kind = 'logical_file'
                 )
                   AND NOT EXISTS (
                     SELECT 1 FROM policy_rules p
                     WHERE p.enabled = 1
                       AND p.axis = 'block'
                       AND p.target_kind = 'logical_file'
                       AND p.target_id = f.file_id
                 )
                 ORDER BY f.file_id DESC",
            )
            .map_err(persistence)?;
        let rows = stmt.query_map([], file_row).map_err(persistence)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(persistence)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::IngestRecord;
    use crate::catalog::test_support::unique_temp_dir;
    use bindiggity_contracts::EpochId;

    fn seed_photo_files(catalog: &SqliteCatalog, specs: &[(i64, &str, &str, &str)]) {
        let (_, _, epoch_id) = catalog
            .ensure_provider_group_epoch("p", "news.example", 563, "alt.binaries.photos")
            .unwrap();
        let records: Vec<IngestRecord> = specs
            .iter()
            .enumerate()
            .map(|(i, (fid, name, subj, sender))| IngestRecord {
                message_id: Some(format!("<g-{fid}@example.test>")),
                subject: (*subj).into(),
                sender: Some((*sender).into()),
                post_date_utc: Some(1_700_000_000 + i as i64),
                declared_bytes: Some(1024),
                epoch_id: EpochId(epoch_id.get()),
                article_number: (i + 1) as i64,
                observed_at_utc: 1_700_000_000,
                file_id: FileId(*fid),
                filename: Some((*name).into()),
                content_type: ContentType::Photos,
                known_bytes: Some(1024),
                part_number: 1,
                range_start: 0,
                range_end: 1024,
            })
            .collect();
        catalog.ingest_batch(&records).unwrap();
    }

    #[test]
    fn grouping_refresh_rejection_reorder_split_merge_and_hide_unhide() {
        let dir = unique_temp_dir("grouping_ops");
        let catalog = SqliteCatalog::open(&dir).unwrap();
        seed_photo_files(
            &catalog,
            &[
                (1, "alpine_02.jpg", "Alpine [2/3]", "alice@example.test"),
                (2, "alpine_01.jpg", "Alpine [1/3]", "alice@example.test"),
                (3, "alpine_03.jpg", "Alpine [3/3]", "alice@example.test"),
                (4, "aurora_01.jpg", "Aurora [1/2]", "alice@example.test"),
                (5, "aurora_02.jpg", "Aurora [2/2]", "alice@example.test"),
            ],
        );

        let sum1 = catalog.refresh_grouping(ContentType::Photos, 500).unwrap();
        assert_eq!(sum1.sets_created, 2);
        assert_eq!(sum1.sets_updated, 0);
        assert_eq!(sum1.sets_removed, 0);

        // Idempotent second refresh bumps nothing.
        let sum_idem = catalog.refresh_grouping(ContentType::Photos, 500).unwrap();
        assert_eq!(sum_idem.sets_created, 0);
        assert_eq!(sum_idem.sets_updated, 0);
        assert_eq!(sum_idem.sets_removed, 0);
        assert_eq!(sum_idem.meta.catalog_revision, sum1.meta.catalog_revision);

        // Locate Alpine set (contains FileId(1)) and reject FileId(3).
        let alpine_set_id = SetId(
            catalog
                .lock()
                .unwrap()
                .conn
                .query_row(
                    "SELECT set_id FROM set_members WHERE file_id = 1",
                    [],
                    |r| r.get(0),
                )
                .unwrap(),
        );
        catalog.reject_set_member(alpine_set_id, FileId(3)).unwrap();
        // Re-running grouping refresh MUST NOT bring FileId(3) back into Alpine.
        catalog.refresh_grouping(ContentType::Photos, 500).unwrap();
        let remaining: Vec<i64> = catalog
            .lock()
            .unwrap()
            .conn
            .prepare("SELECT file_id FROM set_members WHERE set_id = ?1 ORDER BY ordinal")
            .unwrap()
            .query_map([alpine_set_id.get()], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(remaining, vec![2, 1]);

        // Reorder reverses [1, 2] and locks sequence.
        catalog
            .reorder_set_members(alpine_set_id, &[FileId(1), FileId(2)])
            .unwrap();
        catalog.refresh_grouping(ContentType::Photos, 500).unwrap();
        let reordered: Vec<i64> = catalog
            .lock()
            .unwrap()
            .conn
            .prepare("SELECT file_id FROM set_members WHERE set_id = ?1 ORDER BY ordinal")
            .unwrap()
            .query_map([alpine_set_id.get()], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(reordered, vec![1, 2]);

        // Split FileId(2) into a new locked set and merge with Aurora.
        let (split_id, _) = catalog
            .split_set(alpine_set_id, &[FileId(2)], Some("Split Subset"))
            .unwrap();
        let aurora_set_id = SetId(
            catalog
                .lock()
                .unwrap()
                .conn
                .query_row(
                    "SELECT set_id FROM set_members WHERE file_id = 4",
                    [],
                    |r| r.get(0),
                )
                .unwrap(),
        );
        catalog
            .merge_sets(aurora_set_id, &[split_id], Some("Aurora Merged"))
            .unwrap();
        catalog.refresh_grouping(ContentType::Photos, 500).unwrap();
        let merged_members: Vec<i64> = catalog
            .lock()
            .unwrap()
            .conn
            .prepare("SELECT file_id FROM set_members WHERE set_id = ?1 ORDER BY ordinal")
            .unwrap()
            .query_map([aurora_set_id.get()], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(merged_members, vec![4, 5, 2]);

        // Reversible hide vs clear_personal_hide leaves block untouched.
        catalog.record_personal_block(FileId(5)).unwrap();
        catalog.record_personal_hide(FileId(1)).unwrap();
        let hidden_count: i64 = catalog
            .lock()
            .unwrap()
            .conn
            .query_row(
                "SELECT COUNT(*) FROM policy_rules WHERE enabled=1 AND axis='hide' AND target_id=1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(hidden_count, 1);
        catalog.clear_personal_hide(FileId(1)).unwrap();
        assert_eq!(catalog.list_blocked_file_ids().unwrap(), vec![FileId(5)]);

        drop(catalog);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
