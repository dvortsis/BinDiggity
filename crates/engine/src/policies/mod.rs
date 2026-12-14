//! Personal hide/block/protection/deletion policy engine (Phase 5).
//!
//! Rules live in `policy_rules`; rule-scoped exceptions live in `policy_rule_exceptions`
//! (schema 0004). Security denials (`block`) stay independent of presentation (`hide`) and
//! retention (`protect`, `auto_delete`) axes (`FIC-024..028`, `FIC-050..051`). Predicate rules
//! accept only the frozen `MemberExpr` grammar, never category or spam labels (`EFM-029`, `SEC-019`).

use crate::catalog::SqliteCatalog;
use crate::query::predicate_matching_file_ids;
use crate::storage::{Directory, OpenMode, PrivateRootManager};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use schmooze_contracts::{
    CURRENT_SEMANTIC_VERSION, ContractError, FileId, MemberExpr, QueryPublicationMeta,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::sync::Arc;

const AXES: [&str; 5] = ["hide", "block", "auto_delete", "protect", "group_exclude"];
const RULE_TARGETS: [&str; 5] = [
    "logical_file",
    "membership",
    "real_set",
    "source_observation",
    "predicate",
];
const EXCEPTION_TARGETS: [&str; 4] = [
    "logical_file",
    "membership",
    "real_set",
    "source_observation",
];
const MAX_PREDICATE_JSON_BYTES: usize = 64 * 1024;

pub(crate) fn persistence(error: impl std::fmt::Display) -> ContractError {
    ContractError::Persistence(error.to_string())
}

fn invalid(message: impl std::fmt::Display) -> ContractError {
    ContractError::InvalidQuery(message.to_string())
}

/// Current publication stamp (same statement as the catalog repository).
pub(crate) fn publication_meta(conn: &Connection) -> Result<QueryPublicationMeta, ContractError> {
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
    .map_err(persistence)
}

pub(crate) fn bump_catalog_revision(conn: &Connection) -> Result<(), ContractError> {
    conn.execute(
        "UPDATE catalog_meta SET catalog_revision=catalog_revision+1 WHERE id=1",
        [],
    )
    .map(drop)
    .map_err(persistence)
}

fn bump_policy_generation(conn: &Connection) -> Result<(), ContractError> {
    conn.execute(
        "UPDATE catalog_meta SET policy_generation=policy_generation+1 WHERE id=1",
        [],
    )
    .map(drop)
    .map_err(persistence)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicyRuleRow {
    pub rule_id: i64,
    pub axis: String,
    pub target_kind: String,
    pub target_id: Option<i64>,
    pub predicate_json: Option<String>,
    pub enabled: bool,
    pub rule_revision: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicyExceptionRow {
    pub exception_id: i64,
    pub rule_id: i64,
    pub target_kind: String,
    pub target_id: i64,
    pub created_at_utc: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilePermissions {
    pub file_id: FileId,
    pub visible: bool,
    pub retrievable: bool,
    pub protected: bool,
    pub auto_delete_allowed: bool,
    pub group_excluded: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeleteLocalCopyOutcome {
    pub local_copy_id: i64,
    pub file_id: FileId,
    pub deleted_file: bool,
    pub meta: QueryPublicationMeta,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PurgeFileOutcome {
    pub file_id: FileId,
    pub purged: bool,
    pub meta: QueryPublicationMeta,
}

/// Parses a predicate rule body. The JSON must be exactly the canonical `MemberExpr`
/// encoding, so unknown keys such as category or spam labels are rejected, not ignored.
pub fn parse_predicate_rule(json: &str) -> Result<MemberExpr, ContractError> {
    if json.len() > MAX_PREDICATE_JSON_BYTES {
        return Err(invalid("predicate rule exceeds 64 KiB"));
    }
    let raw: serde_json::Value =
        serde_json::from_str(json).map_err(|e| invalid(format!("predicate JSON: {e}")))?;
    let expr: MemberExpr = serde_json::from_value(raw.clone())
        .map_err(|e| invalid(format!("predicate is not a MemberExpr: {e}")))?;
    let canonical = serde_json::to_value(&expr).map_err(persistence)?;
    if canonical != raw {
        return Err(invalid(
            "predicate rules accept only canonical MemberExpr fields; category or spam labels are unsupported",
        ));
    }
    Ok(expr)
}

fn target_exists(conn: &Connection, kind: &str, id: i64) -> Result<bool, ContractError> {
    let sql = match kind {
        "logical_file" => "SELECT EXISTS(SELECT 1 FROM files WHERE file_id=?1)",
        "membership" => "SELECT EXISTS(SELECT 1 FROM set_members WHERE membership_id=?1)",
        "real_set" => "SELECT EXISTS(SELECT 1 FROM sets WHERE set_id=?1)",
        "source_observation" => {
            "SELECT EXISTS(SELECT 1 FROM article_locations WHERE location_id=?1)"
        }
        _ => return Ok(false),
    };
    conn.query_row(sql, [id], |r| r.get(0)).map_err(persistence)
}

const STRUCTURAL_MATCH: &str = "r.enabled=1 AND (
               (r.target_kind='logical_file' AND r.target_id=f.file_id)
               OR (r.target_kind='membership' AND EXISTS (
                     SELECT 1 FROM set_members m WHERE m.file_id=f.file_id AND m.membership_id=r.target_id)
                   AND NOT EXISTS (SELECT 1 FROM policy_rule_exceptions ex WHERE ex.rule_id=r.rule_id
                     AND ex.target_kind='membership' AND ex.target_id=r.target_id))
               OR (r.target_kind='real_set' AND EXISTS (
                     SELECT 1 FROM set_members m WHERE m.file_id=f.file_id AND m.set_id=r.target_id
                     AND NOT EXISTS (SELECT 1 FROM policy_rule_exceptions ex WHERE ex.rule_id=r.rule_id
                       AND ((ex.target_kind='membership' AND ex.target_id=m.membership_id)
                         OR (ex.target_kind='real_set' AND ex.target_id=m.set_id)))))
               OR (r.target_kind='source_observation' AND EXISTS (
                     SELECT 1 FROM file_segments s JOIN article_locations l ON l.article_id=s.article_id
                     WHERE s.file_id=f.file_id AND l.location_id=r.target_id
                       AND NOT EXISTS (SELECT 1 FROM policy_rule_exceptions ex WHERE ex.rule_id=r.rule_id
                         AND ex.target_kind='source_observation' AND ex.target_id=l.location_id)))
             ) AND NOT EXISTS (SELECT 1 FROM policy_rule_exceptions ex WHERE ex.rule_id=r.rule_id
               AND ex.target_kind='logical_file' AND ex.target_id=f.file_id)";

/// Axes of every enabled, non-excepted structural (non-predicate) rule reaching `file_id`
/// directly or through one of its memberships / real sets.
fn structural_axes(conn: &Connection, file_id: i64) -> Result<BTreeSet<String>, ContractError> {
    let mut stmt = conn
        .prepare(
            &format!("SELECT DISTINCT r.axis FROM files f JOIN policy_rules r WHERE f.file_id=?1 AND {STRUCTURAL_MATCH}"),
        )
        .map_err(persistence)?;
    let mut axes = BTreeSet::new();
    for axis in stmt
        .query_map([file_id], |r| r.get::<_, String>(0))
        .map_err(persistence)?
    {
        axes.insert(axis.map_err(persistence)?);
    }
    Ok(axes)
}

fn evaluate_permissions(
    conn: &Connection,
    file_id: FileId,
) -> Result<FilePermissions, ContractError> {
    let exists: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM files WHERE file_id=?1)",
            [file_id.get()],
            |r| r.get(0),
        )
        .map_err(persistence)?;
    if !exists {
        return Err(invalid(format!("unknown file_id {file_id}")));
    }
    let mut axes = structural_axes(conn, file_id.get())?;
    let mut stmt = conn
        .prepare(
            "SELECT r.axis,r.predicate_json FROM policy_rules r
             WHERE r.enabled=1 AND r.target_kind='predicate'
               AND NOT EXISTS (SELECT 1 FROM policy_rule_exceptions ex WHERE ex.rule_id=r.rule_id
                 AND ex.target_kind='logical_file' AND ex.target_id=?1)
             ORDER BY r.rule_id",
        )
        .map_err(persistence)?;
    let rules = stmt
        .query_map([file_id.get()], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
        })
        .map_err(persistence)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(persistence)?;
    for (axis, json) in rules {
        if axes.contains(&axis) {
            continue;
        }
        let applies = match json.as_deref().map(parse_predicate_rule) {
            Some(Ok(expr)) => !predicate_matching_file_ids(conn, &expr, Some(file_id))
                .map_err(persistence)?
                .is_empty(),
            // Fail closed: an unreadable predicate still denies and protects, but never
            // authorizes destructive automation.
            _ => axis != "auto_delete",
        };
        if applies {
            axes.insert(axis);
        }
    }
    let auto_delete_switch: bool = conn
        .query_row(
            "SELECT enabled FROM automation_switches WHERE switch_key='auto_delete_on_block'",
            [],
            |r| r.get::<_, i64>(0),
        )
        .optional()
        .map_err(persistence)?
        .is_some_and(|v| v == 1);
    let hidden = axes.contains("hide");
    let blocked = axes.contains("block");
    let protected = axes.contains("protect");
    Ok(FilePermissions {
        file_id,
        visible: !hidden && !blocked,
        retrievable: !blocked,
        protected,
        auto_delete_allowed: !protected && axes.contains("auto_delete") && auto_delete_switch,
        group_excluded: axes.contains("group_exclude"),
    })
}

/// Splits `downloads/<a>/<b>` into validated components below `<root>/downloads`.
fn managed_download_components(rel: &str) -> Result<Vec<&str>, ContractError> {
    let unsafe_path =
        || ContractError::UnsafePathRedirection(format!("unmanaged local copy path {rel:?}"));
    let rest = rel.strip_prefix("downloads/").ok_or_else(unsafe_path)?;
    let parts: Vec<&str> = rest.split('/').collect();
    if parts
        .iter()
        .any(|p| p.is_empty() || *p == "." || *p == ".." || p.contains(['\\', ':', '\0']))
    {
        return Err(unsafe_path());
    }
    Ok(parts)
}

pub struct PolicyEngine<'a>(pub &'a SqliteCatalog);

impl PolicyEngine<'_> {
    pub fn list_rules(&self) -> Result<Vec<PolicyRuleRow>, ContractError> {
        let handle = self.0.lock()?;
        let mut stmt = handle
            .conn
            .prepare(
                "SELECT rule_id,axis,target_kind,target_id,predicate_json,enabled,rule_revision
                 FROM policy_rules ORDER BY rule_id",
            )
            .map_err(persistence)?;
        stmt.query_map([], |r| {
            Ok(PolicyRuleRow {
                rule_id: r.get(0)?,
                axis: r.get(1)?,
                target_kind: r.get(2)?,
                target_id: r.get(3)?,
                predicate_json: r.get(4)?,
                enabled: r.get::<_, i64>(5)? == 1,
                rule_revision: r.get(6)?,
            })
        })
        .map_err(persistence)?
        .collect::<rusqlite::Result<_>>()
        .map_err(persistence)
    }

    pub fn list_exceptions(&self) -> Result<Vec<PolicyExceptionRow>, ContractError> {
        let handle = self.0.lock()?;
        let mut stmt = handle
            .conn
            .prepare(
                "SELECT exception_id,rule_id,target_kind,target_id,created_at_utc
                 FROM policy_rule_exceptions ORDER BY exception_id",
            )
            .map_err(persistence)?;
        stmt.query_map([], |r| {
            Ok(PolicyExceptionRow {
                exception_id: r.get(0)?,
                rule_id: r.get(1)?,
                target_kind: r.get(2)?,
                target_id: r.get(3)?,
                created_at_utc: r.get(4)?,
            })
        })
        .map_err(persistence)?
        .collect::<rusqlite::Result<_>>()
        .map_err(persistence)
    }

    pub fn create_rule(
        &self,
        axis: &str,
        target_kind: &str,
        target_id: Option<i64>,
        predicate_json: Option<&str>,
    ) -> Result<(i64, QueryPublicationMeta), ContractError> {
        if !AXES.contains(&axis) {
            return Err(invalid(format!("unsupported policy axis {axis:?}")));
        }
        if !RULE_TARGETS.contains(&target_kind) {
            return Err(invalid(format!(
                "unsupported policy target kind {target_kind:?}"
            )));
        }
        let stored_predicate = if target_kind == "predicate" {
            if target_id.is_some() {
                return Err(invalid("predicate rules take no target_id"));
            }
            let json = predicate_json.ok_or_else(|| invalid("predicate rule requires JSON"))?;
            let expr = parse_predicate_rule(json)?;
            Some(serde_json::to_string(&expr).map_err(persistence)?)
        } else {
            if predicate_json.is_some() {
                return Err(invalid("only predicate rules carry predicate JSON"));
            }
            None
        };
        let mut handle = self.0.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        if target_kind != "predicate" {
            let id = target_id.ok_or_else(|| invalid("structural rule requires target_id"))?;
            if !target_exists(&tx, target_kind, id)? {
                return Err(invalid(format!("unknown {target_kind} target {id}")));
            }
        }
        tx.execute(
            "INSERT INTO policy_rules(axis,target_kind,target_id,predicate_json,enabled,rule_revision)
             VALUES(?1,?2,?3,?4,1,1)",
            params![axis, target_kind, target_id, stored_predicate],
        )
        .map_err(persistence)?;
        let rule_id = tx.last_insert_rowid();
        bump_policy_generation(&tx)?;
        let meta = publication_meta(&tx)?;
        tx.commit().map_err(persistence)?;
        Ok((rule_id, meta))
    }

    /// Returns whether the enabled state changed; unchanged toggles keep `policy_generation`.
    pub fn toggle_rule(
        &self,
        rule_id: i64,
        enabled: bool,
    ) -> Result<(bool, QueryPublicationMeta), ContractError> {
        let mut handle = self.0.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let current: Option<i64> = tx
            .query_row(
                "SELECT enabled FROM policy_rules WHERE rule_id=?1",
                [rule_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(persistence)?;
        let Some(current) = current else {
            return Err(invalid(format!("unknown policy rule {rule_id}")));
        };
        let wanted = i64::from(enabled);
        let changed = current != wanted;
        if changed {
            tx.execute(
                "UPDATE policy_rules SET enabled=?2, rule_revision=rule_revision+1 WHERE rule_id=?1",
                params![rule_id, wanted],
            )
            .map_err(persistence)?;
            bump_policy_generation(&tx)?;
        }
        let meta = publication_meta(&tx)?;
        tx.commit().map_err(persistence)?;
        Ok((changed, meta))
    }

    /// Adds (idempotently) a rule-scoped exception and returns its `exception_id`.
    pub fn add_exception(
        &self,
        rule_id: i64,
        target_kind: &str,
        target_id: i64,
    ) -> Result<(i64, QueryPublicationMeta), ContractError> {
        if !EXCEPTION_TARGETS.contains(&target_kind) {
            return Err(invalid(format!(
                "unsupported exception target kind {target_kind:?}"
            )));
        }
        let mut handle = self.0.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let known: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM policy_rules WHERE rule_id=?1)",
                [rule_id],
                |r| r.get(0),
            )
            .map_err(persistence)?;
        if !known {
            return Err(invalid(format!("unknown policy rule {rule_id}")));
        }
        tx.execute(
            "INSERT INTO policy_rule_exceptions(rule_id,target_kind,target_id,created_at_utc)
             VALUES(?1,?2,?3,unixepoch()) ON CONFLICT(rule_id,target_kind,target_id) DO NOTHING",
            params![rule_id, target_kind, target_id],
        )
        .map_err(persistence)?;
        let exception_id: i64 = tx
            .query_row(
                "SELECT exception_id FROM policy_rule_exceptions
                 WHERE rule_id=?1 AND target_kind=?2 AND target_id=?3",
                params![rule_id, target_kind, target_id],
                |r| r.get(0),
            )
            .map_err(persistence)?;
        bump_policy_generation(&tx)?;
        let meta = publication_meta(&tx)?;
        tx.commit().map_err(persistence)?;
        Ok((exception_id, meta))
    }

    /// Files denied by enabled hide/block predicate rules across every content type and group
    /// (including unfollowed groups and NZB imports), minus rule-scoped `logical_file`
    /// exceptions. Feed into `QueryInputs::resolved_predicate_denials`. An unreadable
    /// predicate is an error so callers keep the fail-closed `None` path.
    pub fn resolve_predicate_denied_files(&self) -> Result<Vec<FileId>, ContractError> {
        let handle = self.0.lock()?;
        Self::predicate_denials(&handle.conn, true)
    }

    pub fn list_effective_blocked_file_ids(&self) -> Result<Vec<FileId>, ContractError> {
        let handle = self.0.lock()?;
        let conn = &handle.conn;
        let mut ids: BTreeSet<_> = Self::predicate_denials(conn, false)?.into_iter().collect();
        let mut stmt = conn
            .prepare_cached(&format!(
                "SELECT f.file_id FROM files f WHERE EXISTS
            (SELECT 1 FROM policy_rules r WHERE r.axis='block' AND {STRUCTURAL_MATCH})"
            ))
            .map_err(persistence)?;
        for row in stmt
            .query_map([], |r| Ok(FileId(r.get(0)?)))
            .map_err(persistence)?
        {
            ids.insert(row.map_err(persistence)?);
        }
        Ok(ids.into_iter().collect())
    }

    fn predicate_denials(
        conn: &Connection,
        include_hide: bool,
    ) -> Result<Vec<FileId>, ContractError> {
        let mut stmt = conn
            .prepare(
                "SELECT rule_id,predicate_json FROM policy_rules
                 WHERE enabled=1 AND (axis='block' OR (?1 AND axis='hide')) AND target_kind='predicate'
                 ORDER BY rule_id",
            )
            .map_err(persistence)?;
        let rules = stmt
            .query_map([include_hide], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?))
            })
            .map_err(persistence)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(persistence)?;
        let mut denied = BTreeSet::new();
        for (rule_id, json) in rules {
            let json =
                json.ok_or_else(|| invalid(format!("predicate rule {rule_id} has no body")))?;
            let expr = parse_predicate_rule(&json)?;
            let mut exceptions = conn
                .prepare_cached(
                    "SELECT target_id FROM policy_rule_exceptions
                     WHERE rule_id=?1 AND target_kind='logical_file'",
                )
                .map_err(persistence)?;
            let excepted = exceptions
                .query_map([rule_id], |r| r.get::<_, i64>(0))
                .map_err(persistence)?
                .collect::<rusqlite::Result<BTreeSet<_>>>()
                .map_err(persistence)?;
            for id in predicate_matching_file_ids(conn, &expr, None).map_err(persistence)? {
                if !excepted.contains(&id.get()) {
                    denied.insert(id);
                }
            }
        }
        Ok(denied.into_iter().collect())
    }

    pub fn evaluate_file_permissions(
        &self,
        file_id: FileId,
    ) -> Result<FilePermissions, ContractError> {
        let handle = self.0.lock()?;
        evaluate_permissions(&handle.conn, file_id)
    }

    /// Deletes one managed download copy. Protected files are refused; the path must stay
    /// strictly inside `<root>/downloads` and no link or reparse point is ever followed.
    pub fn delete_local_copy(
        &self,
        root: &PrivateRootManager,
        local_copy_id: i64,
    ) -> Result<DeleteLocalCopyOutcome, ContractError> {
        let mut handle = self.0.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let row: Option<(i64, String)> = tx
            .query_row(
                "SELECT file_id,managed_rel_path FROM local_copies WHERE local_copy_id=?1",
                [local_copy_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(persistence)?;
        let Some((raw_file_id, rel_path)) = row else {
            return Err(invalid(format!("unknown local copy {local_copy_id}")));
        };
        let file_id = FileId::new(raw_file_id).ok_or_else(|| persistence("invalid file_id"))?;
        if evaluate_permissions(&tx, file_id)?.protected {
            return Err(ContractError::Unauthorized(format!(
                "file {file_id} is protected from deletion"
            )));
        }
        let parts = managed_download_components(&rel_path)?;
        let (leaf, dirs) = parts
            .split_last()
            .ok_or_else(|| invalid("missing download name"))?;
        let mut parent = Arc::new(Directory::open(root.path())?).child("downloads", false)?;
        for dir in dirs {
            parent = parent.child(dir, false)?;
        }
        let deleted_file = parent.leaf(leaf, OpenMode::Read)?.is_some();
        tx.execute(
            "DELETE FROM local_copies WHERE local_copy_id=?1",
            [local_copy_id],
        )
        .map_err(persistence)?;
        bump_catalog_revision(&tx)?;
        let meta = publication_meta(&tx)?;
        tx.commit().map_err(persistence)?;
        if deleted_file {
            parent.remove(leaf)?;
        }
        Ok(DeleteLocalCopyOutcome {
            local_copy_id,
            file_id,
            deleted_file,
            meta,
        })
    }

    /// Reference-safe metadata purge (`EFM-031`, `FIC-027`). Refuses protected files, files with
    /// managed local copies or in-flight publication, and user-confirmed or locked memberships.
    /// Shared `articles` rows are kept because other logical files may reference them.
    pub fn purge_file_metadata(&self, file_id: FileId) -> Result<PurgeFileOutcome, ContractError> {
        let mut handle = self.0.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let id = file_id.get();
        if evaluate_permissions(&tx, file_id)?.protected {
            return Err(ContractError::Unauthorized(format!(
                "file {file_id} is protected from purge"
            )));
        }
        let count = |sql: &str| -> Result<i64, ContractError> {
            tx.query_row(sql, [id], |r| r.get(0)).map_err(persistence)
        };
        if count("SELECT count(*) FROM local_copies WHERE file_id=?1")? > 0 {
            return Err(ContractError::ExternalFileConflict(format!(
                "file {file_id} still has managed local copies"
            )));
        }
        if count(
            "SELECT count(*) FROM filesystem_operations
             WHERE file_id=?1 AND state IN ('staging','publishing')",
        )? > 0
        {
            return Err(ContractError::ExternalFileConflict(format!(
                "file {file_id} has in-flight filesystem operations"
            )));
        }
        if count(
            "SELECT count(*) FROM set_members m JOIN sets s ON s.set_id=m.set_id
             WHERE m.file_id=?1 AND (m.origin='user_confirmed' OR s.user_confirmed=1 OR s.membership_locked=1)",
        )? > 0
        {
            return Err(ContractError::Unauthorized(format!(
                "file {file_id} has user-confirmed or locked set membership"
            )));
        }
        if count("SELECT count(*) FROM bookmarks WHERE (target_kind='file' AND target_id=?1)
                OR (target_kind='set' AND target_id IN (SELECT set_id FROM set_members WHERE file_id=?1))")? > 0 {
            return Err(ContractError::Unauthorized(format!("file {file_id} is bookmarked directly or through a set")));
        }
        if count("SELECT count(*) FROM selection_manifest_items WHERE file_id=?1")? > 0 {
            return Err(ContractError::ExternalFileConflict(format!(
                "file {file_id} belongs to a selection manifest"
            )));
        }
        let fts: (Option<String>, Option<String>, Option<String>) = tx
            .query_row(
                "SELECT display_filename,normalized_subject,normalized_sender FROM files WHERE file_id=?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(persistence)?;
        for sql in [
            "DELETE FROM set_members WHERE file_id=?1",
            "DELETE FROM grouping_rejections WHERE file_id=?1",
            "DELETE FROM file_segments WHERE file_id=?1",
            "DELETE FROM archive_entries WHERE file_id=?1",
            "DELETE FROM filesystem_operations WHERE file_id=?1",
        ] {
            tx.execute(sql, [id]).map_err(persistence)?;
        }
        // `files_fts` is an external-content index without triggers: remove the exact old tokens.
        tx.execute(
            "INSERT INTO files_fts(files_fts,rowid,display_filename,normalized_subject,normalized_sender)
             VALUES('delete',?1,?2,?3,?4)",
            params![id, fts.0, fts.1, fts.2],
        )
        .map_err(persistence)?;
        tx.execute("DELETE FROM files WHERE file_id=?1", [id])
            .map_err(persistence)?;
        // File IDs may be reallocated after purge; drop file-targeted rules so they never
        // silently apply to an unrelated future file.
        let exceptions = tx
            .execute(
                "DELETE FROM policy_rule_exceptions WHERE target_kind='logical_file' AND target_id=?1",
                [id],
            )
            .map_err(persistence)?;
        let rules = tx
            .execute(
                "DELETE FROM policy_rules WHERE target_kind='logical_file' AND target_id=?1",
                [id],
            )
            .map_err(persistence)?;
        if exceptions + rules > 0 {
            bump_policy_generation(&tx)?;
        }
        bump_catalog_revision(&tx)?;
        let meta = publication_meta(&tx)?;
        tx.commit().map_err(persistence)?;
        Ok(PurgeFileOutcome {
            file_id,
            purged: true,
            meta,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::test_support::{count, seed_epoch, unique_temp_dir};
    use crate::catalog::{CatalogReadRepository, generate_synthetic_corpus};
    use crate::query::{QueryInputs, compile_with_inputs, execute};
    use schmooze_contracts::{
        AttributeKey, ContentType, FieldPredicate, Projection, QueryAst, QueryScope,
    };

    fn catalog_with_files(label: &str, n: usize) -> (SqliteCatalog, std::path::PathBuf) {
        let dir = unique_temp_dir(label);
        let catalog = SqliteCatalog::open(&dir.join("catalog")).unwrap();
        seed_epoch(&catalog);
        catalog
            .ingest_batch(&generate_synthetic_corpus(7, n))
            .unwrap();
        (catalog, dir)
    }

    fn filename_eq(name: &str) -> String {
        serde_json::to_string(&MemberExpr::Leaf(FieldPredicate::Eq {
            field: AttributeKey::Filename,
            value: name.into(),
        }))
        .unwrap()
    }

    fn visible_photo_ids(catalog: &SqliteCatalog, denials: Option<Vec<FileId>>) -> Vec<i64> {
        let ast = QueryAst {
            semantic_version: CURRENT_SEMANTIC_VERSION,
            content_type: ContentType::Photos,
            projection: Projection::Files,
            scope: QueryScope::FollowedGroups,
            set_gate: None,
            member_selector: None,
            hierarchy_keys: vec![],
            sort_keys: vec![],
            include_singletons_in_sets: false,
            hide_known_incomplete: false,
            evaluated_at_utc_secs: 0,
            timezone_offset_secs: 0,
            page_size: 100,
        };
        let inputs = QueryInputs {
            resolved_predicate_denials: denials,
            ..Default::default()
        };
        let request = compile_with_inputs(&ast, &inputs).unwrap();
        let handle = catalog.lock().unwrap();
        execute(&handle.conn, &request, |r| r.get::<_, i64>("file_id")).unwrap()
    }

    fn add_local_copy(catalog: &SqliteCatalog, file_id: i64, rel: &str) -> i64 {
        let handle = catalog.lock().unwrap();
        handle
            .conn
            .execute(
                "INSERT INTO local_copies(file_id,managed_rel_path,blake3_hex,byte_size,state,verified_at_utc)
                 VALUES(?1,?2,'00',1,'finalized',0)",
                params![file_id, rel],
            )
            .unwrap();
        handle.conn.last_insert_rowid()
    }

    #[test]
    fn rule_creation_toggle_and_invalid_predicates() {
        let (catalog, dir) = catalog_with_files("policy_rules", 2);
        let engine = PolicyEngine(&catalog);
        let before = catalog
            .current_publication_meta()
            .unwrap()
            .policy_generation;
        let (rule_id, meta) = engine
            .create_rule("block", "logical_file", Some(1), None)
            .unwrap();
        assert!(meta.policy_generation > before);
        let rules = engine.list_rules().unwrap();
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].rule_id, rule_id);
        assert!(rules[0].enabled);

        let (changed, _) = engine.toggle_rule(rule_id, false).unwrap();
        assert!(changed);
        let (changed, _) = engine.toggle_rule(rule_id, false).unwrap();
        assert!(!changed);
        assert_eq!(engine.list_rules().unwrap()[0].rule_revision, 2);

        for (axis, kind, target, json) in [
            ("spam", "logical_file", Some(1), None),
            ("hide", "category", Some(1), None),
            ("hide", "logical_file", Some(999), None),
            ("hide", "predicate", None, None),
            ("hide", "predicate", None, Some("{\"category\":\"spam\"}")),
            (
                "hide",
                "predicate",
                None,
                Some(
                    "{\"node\":\"leaf\",\"value\":{\"op\":\"eq\",\"field\":\"filename\",\"value\":\"a\"},\"spam_label\":true}",
                ),
            ),
            ("hide", "predicate", Some(1), Some(&*filename_eq("a"))),
        ] {
            let err = engine.create_rule(axis, kind, target, json).unwrap_err();
            assert!(matches!(err, ContractError::InvalidQuery(_)), "{err:?}");
        }
        assert!(matches!(
            engine.add_exception(9999, "logical_file", 1),
            Err(ContractError::InvalidQuery(_))
        ));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn predicate_hide_with_rule_scoped_exception_override() {
        let (catalog, dir) = catalog_with_files("policy_predicate", 3);
        let engine = PolicyEngine(&catalog);
        let name = catalog
            .get_file_display_filename(FileId(2))
            .unwrap()
            .unwrap();
        let (rule_id, _) = engine
            .create_rule("hide", "predicate", None, Some(&filename_eq(&name)))
            .unwrap();

        let denied = engine.resolve_predicate_denied_files().unwrap();
        assert_eq!(denied, vec![FileId(2)]);
        assert_eq!(visible_photo_ids(&catalog, Some(denied)), vec![1, 3]);
        // Unresolved predicate denials stay fail-closed.
        assert!(visible_photo_ids(&catalog, None).is_empty());
        assert!(!engine.evaluate_file_permissions(FileId(2)).unwrap().visible);
        assert!(
            engine
                .evaluate_file_permissions(FileId(2))
                .unwrap()
                .retrievable
        );

        engine.add_exception(rule_id, "logical_file", 2).unwrap();
        let denied = engine.resolve_predicate_denied_files().unwrap();
        assert!(denied.is_empty());
        assert_eq!(visible_photo_ids(&catalog, Some(denied)), vec![1, 2, 3]);
        assert!(engine.evaluate_file_permissions(FileId(2)).unwrap().visible);

        // Direct logical-file denials also honor rule-scoped exceptions.
        let (block_id, _) = engine
            .create_rule("block", "logical_file", Some(3), None)
            .unwrap();
        assert_eq!(visible_photo_ids(&catalog, Some(vec![])), vec![1, 2]);
        let perms = engine.evaluate_file_permissions(FileId(3)).unwrap();
        assert!(!perms.visible && !perms.retrievable);
        engine.add_exception(block_id, "logical_file", 3).unwrap();
        assert_eq!(visible_photo_ids(&catalog, Some(vec![])), vec![1, 2, 3]);
        assert_eq!(engine.list_exceptions().unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn protect_blocks_delete_and_purge_and_auto_delete() {
        let (catalog, dir) = catalog_with_files("policy_protect", 1);
        let engine = PolicyEngine(&catalog);
        let root = PrivateRootManager::open(&dir.join("root")).unwrap();
        engine
            .create_rule("protect", "logical_file", Some(1), None)
            .unwrap();
        engine
            .create_rule("auto_delete", "logical_file", Some(1), None)
            .unwrap();
        catalog
            .lock()
            .unwrap()
            .conn
            .execute(
                "UPDATE automation_switches SET enabled=1 WHERE switch_key='auto_delete_on_block'",
                [],
            )
            .unwrap();
        let perms = engine.evaluate_file_permissions(FileId(1)).unwrap();
        assert!(perms.protected && !perms.auto_delete_allowed);

        let copy = add_local_copy(&catalog, 1, "downloads/kept.jpg");
        std::fs::write(root.path().join("downloads").join("kept.jpg"), b"x").unwrap();
        assert!(matches!(
            engine.delete_local_copy(&root, copy),
            Err(ContractError::Unauthorized(_))
        ));
        assert!(root.path().join("downloads").join("kept.jpg").exists());
        assert!(matches!(
            engine.purge_file_metadata(FileId(1)),
            Err(ContractError::Unauthorized(_))
        ));
        assert_eq!(count(&catalog, "SELECT count(*) FROM files"), 1);
        drop(root);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn managed_delete_local_copy_stays_inside_downloads() {
        let (catalog, dir) = catalog_with_files("policy_delete", 2);
        let engine = PolicyEngine(&catalog);
        let root = PrivateRootManager::open(&dir.join("root")).unwrap();
        let downloads = root.path().join("downloads");
        std::fs::create_dir_all(downloads.join("sub")).unwrap();
        std::fs::write(downloads.join("sub").join("b.jpg"), b"data").unwrap();
        let copy = add_local_copy(&catalog, 2, "downloads/sub/b.jpg");
        let before = catalog.current_publication_meta().unwrap().catalog_revision;
        let outcome = engine.delete_local_copy(&root, copy).unwrap();
        assert!(outcome.deleted_file);
        assert_eq!(outcome.file_id, FileId(2));
        assert!(outcome.meta.catalog_revision > before);
        assert!(!downloads.join("sub").join("b.jpg").exists());
        assert_eq!(count(&catalog, "SELECT count(*) FROM local_copies"), 0);

        // Already-missing files still drop the stale row.
        let gone = add_local_copy(&catalog, 2, "downloads/missing.jpg");
        assert!(!engine.delete_local_copy(&root, gone).unwrap().deleted_file);

        std::fs::write(root.path().join("cache").join("c.jpg"), b"c").unwrap();
        for rel in [
            "cache/c.jpg",
            "downloads/../cache/c.jpg",
            "downloads/..\\cache\\c.jpg",
            "downloads/C:/c.jpg",
            "downloads/",
        ] {
            let copy = add_local_copy(&catalog, 1, rel);
            assert!(
                matches!(
                    engine.delete_local_copy(&root, copy),
                    Err(ContractError::UnsafePathRedirection(_))
                ),
                "{rel}"
            );
        }
        assert!(root.path().join("cache").join("c.jpg").exists());
        drop(root);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn purge_preserves_user_references_and_manifests() {
        let (catalog, _dir) = catalog_with_files("purge_refs", 4);
        let engine = PolicyEngine(&catalog);
        catalog.lock().unwrap().conn.execute_batch(
            "INSERT INTO sets(set_id,content_type,user_confirmed,created_revision) VALUES(1,'photos',1,1),(2,'photos',0,1);
             INSERT INTO set_members(set_id,file_id,ordinal,origin) VALUES(1,1,0,'inferred'),(2,2,0,'inferred');"
        ).unwrap();
        catalog.upsert_bookmark("set", 2, "keep", None).unwrap();
        catalog.upsert_bookmark("file", 3, "keep", None).unwrap();
        catalog
            .create_selection_manifest("download", &[FileId(4)])
            .unwrap();
        for id in 1..=3 {
            assert!(matches!(
                engine.purge_file_metadata(FileId(id)),
                Err(ContractError::Unauthorized(_))
            ));
        }
        assert!(matches!(
            engine.purge_file_metadata(FileId(4)),
            Err(ContractError::ExternalFileConflict(_))
        ));
        assert_eq!(
            count(&catalog, "SELECT count(*) FROM selection_manifest_items"),
            1
        );
        assert_eq!(count(&catalog, "SELECT count(*) FROM files"), 4);
    }

    #[test]
    fn delete_refuses_redirected_parent_and_preserves_bytes_on_failed_commit() {
        let (catalog, dir) = catalog_with_files("delete_failure", 1);
        let engine = PolicyEngine(&catalog);
        let root = PrivateRootManager::open(&dir.join("root")).unwrap();
        let external = dir.join("external");
        std::fs::create_dir(&external).unwrap();
        std::fs::write(external.join("keep"), b"outside").unwrap();
        let downloads = root.path().join("downloads");
        let redirect = downloads.join("redirect");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&external, &redirect).unwrap();
        #[cfg(windows)]
        assert!(
            std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&redirect)
                .arg(&external)
                .output()
                .unwrap()
                .status
                .success()
        );
        let copy = add_local_copy(&catalog, 1, "downloads/redirect/keep");
        assert!(matches!(
            engine.delete_local_copy(&root, copy),
            Err(ContractError::UnsafePathRedirection(_))
        ));
        assert_eq!(std::fs::read(external.join("keep")).unwrap(), b"outside");
        let copy = add_local_copy(&catalog, 1, "downloads/local");
        std::fs::write(downloads.join("local"), b"original").unwrap();
        catalog.lock().unwrap().conn.execute_batch("CREATE TABLE hold_copy(id INTEGER REFERENCES local_copies(local_copy_id) DEFERRABLE INITIALLY DEFERRED);
            INSERT INTO hold_copy SELECT local_copy_id FROM local_copies WHERE managed_rel_path='downloads/local';").unwrap();
        assert!(matches!(
            engine.delete_local_copy(&root, copy),
            Err(ContractError::Persistence(_))
        ));
        assert_eq!(std::fs::read(downloads.join("local")).unwrap(), b"original");
        assert_eq!(count(&catalog, "SELECT count(*) FROM local_copies"), 2);
    }

    #[test]
    fn reference_safe_purge_file_metadata() {
        let (catalog, dir) = catalog_with_files("policy_purge", 4);
        let engine = PolicyEngine(&catalog);
        catalog
            .lock()
            .unwrap()
            .conn
            .execute_batch(
                "INSERT INTO sets(set_id,content_type,created_revision) VALUES(1,'photos',1);
                 INSERT INTO set_members(set_id,file_id,ordinal,origin) VALUES(1,3,0,'user_confirmed');
                 INSERT INTO set_members(set_id,file_id,ordinal,origin) VALUES(1,4,1,'inferred');",
            )
            .unwrap();
        assert!(matches!(
            engine.purge_file_metadata(FileId(3)),
            Err(ContractError::Unauthorized(_))
        ));
        add_local_copy(&catalog, 2, "downloads/two.jpg");
        assert!(matches!(
            engine.purge_file_metadata(FileId(2)),
            Err(ContractError::ExternalFileConflict(_))
        ));

        engine
            .create_rule("block", "logical_file", Some(4), None)
            .unwrap();
        let outcome = engine.purge_file_metadata(FileId(4)).unwrap();
        assert!(outcome.purged);
        assert_eq!(
            count(&catalog, "SELECT count(*) FROM files WHERE file_id=4"),
            0
        );
        assert_eq!(
            count(
                &catalog,
                "SELECT count(*) FROM file_segments WHERE file_id=4"
            ),
            0
        );
        assert_eq!(
            count(&catalog, "SELECT count(*) FROM set_members WHERE file_id=4"),
            0
        );
        assert_eq!(
            count(
                &catalog,
                "SELECT count(*) FROM policy_rules WHERE target_id=4"
            ),
            0
        );
        // Shared articles survive; the FTS index stays consistent with `files`.
        assert_eq!(count(&catalog, "SELECT count(*) FROM articles"), 4);
        catalog
            .lock()
            .unwrap()
            .conn
            .execute(
                "INSERT INTO files_fts(files_fts,rank) VALUES('integrity-check',1)",
                [],
            )
            .unwrap();
        assert_eq!(count(&catalog, "SELECT count(*) FROM files_fts"), 3);
        assert!(matches!(
            engine.purge_file_metadata(FileId(4)),
            Err(ContractError::InvalidQuery(_))
        ));
        let _ = std::fs::remove_dir_all(dir);
    }
}
