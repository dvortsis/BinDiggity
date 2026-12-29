//! Personal hide/block/protection/deletion policy engine (Phase 5).
//!
//! Rules live in `policy_rules`; rule-scoped exceptions live in `policy_rule_exceptions`
//! (schema 0004). Security denials (`block`) stay independent of presentation (`hide`) and
//! retention (`protect`, `auto_delete`) axes (`FIC-024..028`, `FIC-050..051`). Predicate rules
//! accept only the frozen `MemberExpr` grammar, never category or spam labels (`EFM-029`, `SEC-019`).

use crate::catalog::{Asker, LocalCopyRow, SqliteCatalog};
use crate::query::predicate_matching_file_ids;
use crate::storage::{Directory, OpenMode, PrivateRootManager};
use bindiggity_contracts::{
    CURRENT_SEMANTIC_VERSION, ContractError, FileId, MemberExpr, QueryPublicationMeta,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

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

pub(crate) fn inline_rules(conn: &Connection) -> Result<Vec<(i64, String)>, ContractError> {
    conn.prepare("SELECT rule_id,predicate_json FROM policy_rules WHERE enabled AND axis IN ('hide','block') AND target_kind='predicate' ORDER BY rule_id")
            .and_then(|mut s|s.query_map([],|r|Ok((r.get(0)?,r.get(1)?)))?.collect()).map_err(persistence)
}

pub(crate) fn bump_catalog_revision(conn: &Connection) -> Result<(), ContractError> {
    conn.execute(
        "UPDATE catalog_meta SET catalog_revision=catalog_revision+1 WHERE id=1",
        [],
    )
    .map(drop)
    .map_err(persistence)
}

pub(crate) fn bump_policy_generation(conn: &Connection) -> Result<(), ContractError> {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PolicySyncCursor {
    pub catalog_revision: i64,
    pub policy_generation: i64,
    pub max_file_id: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PolicySyncDelta {
    /// The cache already represents this snapshot.
    Unchanged { cursor: PolicySyncCursor },
    /// Insert currently blocked candidates and remove currently unblocked touched IDs.
    /// Both operations are idempotent, including removal of deleted files.
    Incremental {
        cursor: PolicySyncCursor,
        newly_blocked_file_ids: Vec<FileId>,
        unblocked_file_ids: Vec<FileId>,
    },
    /// Replace the entire cache with the blocked IDs in this snapshot.
    FullRebuild {
        cursor: PolicySyncCursor,
        blocked_file_ids: Vec<FileId>,
    },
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
    crate::query::check_predicate(&expr)?;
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

/// Every file that an enabled structural block rule names, before exceptions.
const BLOCK_TARGETS: &str = "
    SELECT target_id FROM policy_rules
      WHERE enabled=1 AND axis='block' AND target_kind='logical_file'
    UNION SELECT m.file_id FROM policy_rules r JOIN set_members m ON m.membership_id=r.target_id
      WHERE r.enabled=1 AND r.axis='block' AND r.target_kind='membership'
    UNION SELECT m.file_id FROM policy_rules r JOIN set_members m ON m.set_id=r.target_id
      WHERE r.enabled=1 AND r.axis='block' AND r.target_kind='real_set'
    UNION SELECT s.file_id FROM policy_rules r
      JOIN article_locations l ON l.location_id=r.target_id
      JOIN file_segments s ON s.article_id=l.article_id
      WHERE r.enabled=1 AND r.axis='block' AND r.target_kind='source_observation'";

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

pub(crate) fn evaluate_permissions(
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

fn managed_download_leaf<'a>(
    root: &PrivateRootManager,
    rel_path: &'a str,
) -> Result<(Arc<Directory>, &'a str), ContractError> {
    let parts = managed_download_components(rel_path)?;
    let (leaf, dirs) = parts
        .split_last()
        .ok_or_else(|| invalid("missing download name"))?;
    let mut parent = root.downloads_dir()?;
    for dir in dirs {
        parent = parent.child(dir, false)?;
    }
    Ok((parent, leaf))
}

/// Preserve the submitted JSON until canonical validation. Serde normally
/// discards unrecognized fields when deserializing the frozen MemberExpr.
pub fn deserialize_category_predicates<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Vec<MemberExpr>, D::Error> {
    let raw = Vec::<serde_json::Value>::deserialize(d)?;
    raw.into_iter()
        .map(|v| parse_predicate_rule(&v.to_string()).map_err(serde::de::Error::custom))
        .collect()
}

pub(crate) fn category_union(predicates: &[MemberExpr]) -> Result<MemberExpr, ContractError> {
    if predicates.is_empty() {
        return Err(invalid("at least one category predicate is required"));
    }
    for p in predicates {
        parse_predicate_rule(&serde_json::to_string(p).map_err(persistence)?)?;
    }
    let union = if predicates.len() == 1 {
        predicates[0].clone()
    } else {
        MemberExpr::Or(predicates.to_vec())
    };
    // Each one can be within the limits while all together are not.
    crate::query::check_predicate(&union)?;
    Ok(union)
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CategoryPolicyMode {
    #[default]
    PerCategory,
    Combined,
}

#[derive(Debug, Default, Deserialize, Serialize)]
pub struct CategoryPolicyRequest {
    pub action: String,
    #[serde(default, deserialize_with = "deserialize_category_predicates")]
    pub predicates: Vec<MemberExpr>,
    #[serde(default)]
    pub mode: CategoryPolicyMode,
    /// Exactly these files in place of predicates, for a group that no predicate can name.
    #[serde(default)]
    pub file_ids: Vec<FileId>,
    /// With `block`: whether to delete the downloaded copies of files that are blocked then.
    /// Without an answer the automation switch `auto_delete_on_block` decides.
    #[serde(default)]
    pub delete_local_copies: Option<bool>,
}

/// What a category rule would cover.
#[derive(Debug, Serialize)]
pub struct CategoryPolicyPlan {
    pub affected_files: u64,
    pub local_copies_count: u64,
    pub local_copies_bytes: u64,
    /// Copies of protected files, which are kept.
    pub protected_copies: u64,
}

/// A rule for each file. More than this makes the rules slow to go through.
pub const MAX_FILE_RULES: usize = 10_000;

impl CategoryPolicyRequest {
    /// The predicates as one. `None` when the request names files.
    fn union(&self) -> Result<Option<MemberExpr>, ContractError> {
        if self.file_ids.is_empty() {
            return category_union(&self.predicates).map(Some);
        }
        if !self.predicates.is_empty() {
            return Err(invalid("give predicates or files, not both"));
        }
        if self.file_ids.len() > MAX_FILE_RULES {
            return Err(invalid(format!(
                "this group has {} files, and at most {MAX_FILE_RULES} can be hidden or blocked one by one",
                self.file_ids.len()
            )));
        }
        Ok(None)
    }
}

/// Adds a block rule for each predicate that has none yet. The caller raises the policy generation.
pub(crate) fn add_block_rules(
    tx: &Connection,
    predicates: &[MemberExpr],
) -> Result<Vec<bindiggity_contracts::PolicyRuleId>, ContractError> {
    let mut added = Vec::new();
    for predicate in predicates {
        let json = serde_json::to_string(predicate).map_err(persistence)?;
        parse_predicate_rule(&json)?;
        let new = tx
            .execute(
                "INSERT INTO policy_rules(axis,target_kind,predicate_json,enabled,rule_revision)
                 SELECT 'block','predicate',?1,1,1 WHERE NOT EXISTS(SELECT 1 FROM policy_rules
                 WHERE enabled AND axis='block' AND target_kind='predicate' AND predicate_json=?1)",
                [json],
            )
            .map_err(persistence)?;
        if new > 0 {
            added.push(bindiggity_contracts::PolicyRuleId(tx.last_insert_rowid()));
        }
    }
    Ok(added)
}

#[derive(Debug, Serialize)]
pub struct CategoryPolicyOutcome {
    pub rule_ids: Vec<bindiggity_contracts::PolicyRuleId>,
    /// Unknown when counting them would have taken longer than a moment.
    pub affected_files: Option<u64>,
    /// Files whose downloaded copies were deleted, when that was asked for.
    pub deleted_copies: u64,
    /// Files with copies that stay on disk, because they are protected, changed or in use.
    pub kept_copies: u64,
    pub meta: QueryPublicationMeta,
}

/// A download whose content was found to be what the catalog says.
struct ManagedDownloadRemoval {
    parent: Arc<Directory>,
    leaf: String,
    /// Windows denies others to write or delete the file for the lifetime of this handle.
    #[cfg(windows)]
    opened: Option<std::fs::File>,
    /// Elsewhere it is opened again for the removal and must not have changed.
    #[cfg(unix)]
    checked: Option<FileState>,
    #[cfg(unix)]
    expected: (u64, String),
}

/// Every change of the content changes this, except one in the instant after the last change.
#[cfg(unix)]
#[derive(PartialEq, Eq)]
struct FileState {
    device: u64,
    inode: u64,
    size: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

#[cfg(unix)]
impl FileState {
    fn of(file: &std::fs::File) -> Result<Self, ContractError> {
        use std::os::unix::fs::MetadataExt;
        let m = file.metadata().map_err(persistence)?;
        Ok(Self {
            device: m.dev(),
            inode: m.ino(),
            size: m.size(),
            modified: (m.mtime(), m.mtime_nsec()),
            changed: (m.ctime(), m.ctime_nsec()),
        })
    }
}

/// Small enough to read again under the locks. For a longer file, reading it took longer than
/// the clock of the file system needs to go on.
#[cfg(unix)]
const READ_AGAIN: u64 = 32 << 20;

fn verify_copy(file: &std::fs::File, size: u64, digest: &str) -> Result<(), ContractError> {
    if file.metadata().map_err(persistence)?.len() == size {
        let mut hash = blake3::Hasher::new();
        hash.update_reader(file).map_err(persistence)?;
        if hash.finalize().to_hex().as_str() == digest {
            return Ok(());
        }
    }
    Err(ContractError::ExternalFileConflict(
        "managed download content has changed".into(),
    ))
}

impl ManagedDownloadRemoval {
    fn prepare(
        root: &PrivateRootManager,
        path: &str,
        size: u64,
        digest: &str,
    ) -> Result<Self, ContractError> {
        let (parent, leaf) = managed_download_leaf(root, path)?;
        let opened = parent.leaf(leaf, OpenMode::Remove)?;
        #[cfg(unix)]
        let checked = opened.as_ref().map(FileState::of).transpose()?;
        if let Some(file) = &opened {
            verify_copy(file, size, digest)?;
        }
        Ok(Self {
            parent,
            leaf: leaf.to_owned(),
            #[cfg(windows)]
            opened,
            #[cfg(unix)]
            checked,
            #[cfg(unix)]
            expected: (size, digest.to_owned()),
        })
    }

    fn remove(self) -> Result<bool, ContractError> {
        #[cfg(windows)]
        if let Some(file) = self.opened {
            self.parent.remove_opened(&self.leaf, file)?;
            return Ok(true);
        }
        #[cfg(unix)]
        if let Some(checked) = self.checked {
            let changed =
                || ContractError::ExternalFileConflict("managed download has changed".into());
            let file = (self.parent.leaf(&self.leaf, OpenMode::Remove)?).ok_or_else(changed)?;
            if FileState::of(&file)? != checked {
                return Err(changed());
            }
            if self.expected.0 <= READ_AGAIN {
                verify_copy(&file, self.expected.0, &self.expected.1)?;
            }
            self.parent.remove_opened(&self.leaf, file)?;
            return Ok(true);
        }
        if self.parent.leaf(&self.leaf, OpenMode::Read)?.is_some() {
            return Err(ContractError::ExternalFileConflict(
                "download appeared before removal".into(),
            ));
        }
        Ok(false)
    }
}

// Resolve deferred constraints before performing an irreversible unlink. The
// SQLite transaction retains the durable retry records if any unlink fails.
pub(crate) fn check_before_unlink(tx: &Connection) -> Result<(), ContractError> {
    // Immediate constraints fail at their own statement, so only deferred ones can be
    // open here. SQLite counts those; `foreign_key_check` would read the whole catalog.
    let (mut open, mut highest) = (0, 0);
    // SAFETY: the handle belongs to the borrowed connection and both outputs are live locals.
    let rc = unsafe {
        rusqlite::ffi::sqlite3_db_status(
            tx.handle(),
            rusqlite::ffi::SQLITE_DBSTATUS_DEFERRED_FKS,
            &mut open,
            &mut highest,
            0,
        )
    };
    if rc != rusqlite::ffi::SQLITE_OK || open != 0 {
        return Err(persistence("local removal would violate a foreign key"));
    }
    Ok(())
}

/// Downloads whose content was checked. That reads each of them to its end, so it is done
/// before the locks are taken that everything else waits for.
#[derive(Default)]
pub struct CheckedCopies(
    BTreeMap<i64, (LocalCopyRow, Result<ManagedDownloadRemoval, ContractError>)>,
);

impl CheckedCopies {
    /// Ends early, with the rest unchecked, as soon as `stop` says so.
    pub fn check(
        root: &PrivateRootManager,
        copies: Vec<LocalCopyRow>,
        mut stop: impl FnMut() -> bool,
    ) -> Self {
        let mut checked = Self::default();
        for copy in copies {
            if stop() {
                break;
            }
            let removal = ManagedDownloadRemoval::prepare(
                root,
                &copy.managed_rel_path,
                copy.byte_size,
                &copy.blake3_hex,
            );
            checked.0.insert(copy.local_copy_id, (copy, removal));
        }
        checked
    }

    /// Deletes `copies` and returns those that are still there. A copy that came or changed
    /// after the check is checked here. An error leaves that one copy for another try.
    pub fn unlink(mut self, root: &PrivateRootManager, copies: &[LocalCopyRow]) -> Vec<i64> {
        let late = copies
            .iter()
            .filter(|copy| (self.0.get(&copy.local_copy_id)).is_none_or(|(row, _)| row != *copy))
            .cloned()
            .collect();
        self.0.extend(Self::check(root, late, || false).0);
        copies
            .iter()
            .filter(|copy| {
                let removal = self.0.remove(&copy.local_copy_id);
                !removal.is_some_and(|(_, r)| r.and_then(ManagedDownloadRemoval::remove).is_ok())
            })
            .map(|copy| copy.local_copy_id)
            .collect()
    }
}

/// Checks and deletes at once, for callers that hold no lock or have few copies.
pub fn unlink_verified_copies(root: &PrivateRootManager, copies: &[LocalCopyRow]) -> Vec<i64> {
    CheckedCopies::default().unlink(root, copies)
}

fn authorize_copy_deletion(tx: &Connection, file_id: FileId) -> Result<(), ContractError> {
    if evaluate_permissions(tx, file_id)?.protected {
        return Err(ContractError::Unauthorized(format!(
            "file {file_id} is protected from deletion"
        )));
    }
    Ok(())
}

pub(crate) fn record_pending_deletions(
    db: &Connection,
    copies: &[LocalCopyRow],
) -> Result<(), ContractError> {
    let mut insert = db
        .prepare(
            "INSERT OR REPLACE INTO pending_local_deletions
        (managed_rel_path,local_copy_id,expected_blake3_hex,expected_size,created_at_utc)
        VALUES(?,?,?,?,unixepoch())",
        )
        .map_err(persistence)?;
    for copy in copies {
        insert
            .execute(params![
                copy.managed_rel_path,
                copy.local_copy_id,
                copy.blake3_hex,
                i64::try_from(copy.byte_size).map_err(persistence)?
            ])
            .map_err(persistence)?;
    }
    Ok(())
}

pub(crate) fn clear_pending_deletion(db: &Connection, path: &str) -> Result<(), ContractError> {
    db.execute(
        "DELETE FROM pending_local_deletions WHERE managed_rel_path=?",
        [path],
    )
    .map_err(persistence)?;
    Ok(())
}

pub struct SelectionCopyDeletion {
    pub deleted_file_ids: Vec<FileId>,
    pub failed_local_paths: Vec<String>,
}

/// What a rule says.
#[derive(Clone, Copy, Debug)]
pub struct RuleDraft<'a> {
    pub axis: &'a str,
    pub target_kind: &'a str,
    pub target_id: Option<i64>,
    pub predicate_json: Option<&'a str>,
    pub enabled: bool,
    /// All exceptions that the rule has afterwards. `None` leaves them as they are.
    pub exceptions: Option<&'a [(String, i64)]>,
}

/// The rule that a draft takes the place of.
#[derive(Clone, Copy, Debug)]
pub struct ExistingRule {
    pub rule_id: i64,
    /// The revision that the draft began with. A rule that has changed since is left alone.
    pub revision: Option<i64>,
}

const USELESS_EXCEPTION: &str =
    "this rule cannot have such an exception; delete it or switch it off instead";

/// The lists know no other pairs, so the rule would go on as if nothing was excepted.
fn exception_works(axis: &str, kind: &str, target: Option<i64>, except: &str, id: i64) -> bool {
    let same = (kind, target) == (except, Some(id));
    match kind {
        "predicate" => except == "logical_file",
        _ if matches!(axis, "hide" | "block") => same,
        "real_set" => same || matches!(except, "logical_file" | "membership"),
        _ => same || except == "logical_file",
    }
}

/// Gives a rule the exceptions of its draft, and checks those that it keeps against what it says now.
fn save_exceptions(
    tx: &Connection,
    rule_id: i64,
    draft: &RuleDraft<'_>,
) -> Result<(), ContractError> {
    let stored: Vec<(i64, (String, i64))> = tx
        .prepare(
            "SELECT exception_id,target_kind,target_id FROM policy_rule_exceptions WHERE rule_id=?",
        )
        .and_then(|mut q| {
            q.query_map([rule_id], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?
                .collect()
        })
        .map_err(persistence)?;
    let kept: Vec<_> = stored.iter().map(|(_, target)| target.clone()).collect();
    let wanted = draft.exceptions.unwrap_or(&kept);
    for (kind, id) in wanted {
        if !EXCEPTION_TARGETS.contains(&kind.as_str())
            || !exception_works(draft.axis, draft.target_kind, draft.target_id, kind, *id)
        {
            return Err(invalid(USELESS_EXCEPTION));
        }
    }
    for (exception, target) in &stored {
        if !wanted.contains(target) {
            tx.execute(
                "DELETE FROM policy_rule_exceptions WHERE exception_id=?",
                [exception],
            )
            .map_err(persistence)?;
        }
    }
    for (kind, id) in wanted {
        tx.execute(
            "INSERT INTO policy_rule_exceptions(rule_id,target_kind,target_id,created_at_utc)
             VALUES(?1,?2,?3,unixepoch()) ON CONFLICT(rule_id,target_kind,target_id) DO NOTHING",
            params![rule_id, kind, id],
        )
        .map_err(persistence)?;
    }
    Ok(())
}

pub struct PolicyEngine<'a>(pub &'a SqliteCatalog);

impl PolicyEngine<'_> {
    pub fn list_rules(&self) -> Result<Vec<PolicyRuleRow>, ContractError> {
        let handle = self.0.checkout_reader()?;
        let mut stmt = handle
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
        let handle = self.0.checkout_reader()?;
        let mut stmt = handle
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

    pub fn apply_category_policy(
        &self,
        req: &CategoryPolicyRequest,
    ) -> Result<CategoryPolicyOutcome, ContractError> {
        if !matches!(req.action.as_str(), "hide" | "block") {
            return Err(invalid("category action must be hide or block"));
        }
        let union = req.union()?;
        let predicates = match (&union, req.mode) {
            (Some(union), CategoryPolicyMode::Combined) => std::slice::from_ref(union),
            _ => &req.predicates[..],
        };
        let mut handle = self.0.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let mut rule_ids = Vec::new();
        for p in predicates {
            let json = serde_json::to_string(p).map_err(persistence)?;
            parse_predicate_rule(&json)?;
            tx.execute("INSERT INTO policy_rules(axis,target_kind,predicate_json,enabled,rule_revision) VALUES(?1,'predicate',?2,1,1)",params![req.action,json]).map_err(persistence)?;
            rule_ids.push(bindiggity_contracts::PolicyRuleId(tx.last_insert_rowid()));
        }
        for file in &req.file_ids {
            // Undoing this must not take away a rule from before.
            let new = tx
                .prepare_cached(
                    "INSERT INTO policy_rules(axis,target_kind,target_id,enabled,rule_revision)
                     SELECT ?1,'logical_file',file_id,1,1 FROM files WHERE file_id=?2
                     AND NOT EXISTS(SELECT 1 FROM policy_rules WHERE enabled AND axis=?1
                         AND target_kind='logical_file' AND target_id=?2)",
                )
                .and_then(|mut q| q.execute(params![req.action, file.get()]))
                .map_err(persistence)?;
            if new > 0 {
                rule_ids.push(bindiggity_contracts::PolicyRuleId(tx.last_insert_rowid()));
            }
        }
        bump_policy_generation(&tx)?;
        let meta = publication_meta(&tx)?;
        tx.commit().map_err(persistence)?;
        // The rule holds already, and nobody else has to wait for the count.
        drop(handle);
        Ok(CategoryPolicyOutcome {
            rule_ids,
            affected_files: match &union {
                Some(union) => self.count_for_a_moment(union)?,
                None => Some(req.file_ids.len() as u64),
            },
            deleted_copies: 0,
            kept_copies: 0,
            meta,
        })
    }

    /// Counts the files of a predicate, unless that takes long.
    fn count_for_a_moment(&self, union: &MemberExpr) -> Result<Option<u64>, ContractError> {
        const MOMENT: Duration = Duration::from_millis(700);
        let mut db = self.0.open_dedicated_read_connection()?;
        let until = Instant::now() + MOMENT;
        db.progress_handler(10_000, Some(move || Instant::now() > until))
            .map_err(persistence)?;
        match crate::query::predicate_match_count(&db, union) {
            Ok(files) => Ok(Some(files)),
            Err(err)
                if err.sqlite_error_code() == Some(rusqlite::ErrorCode::OperationInterrupted) =>
            {
                Ok(None)
            }
            Err(err) => Err(persistence(err)),
        }
    }

    /// The downloaded copies of files that a category covers.
    pub fn category_copies(
        &self,
        req: &CategoryPolicyRequest,
    ) -> Result<Vec<LocalCopyRow>, ContractError> {
        let union = req.union()?;
        let named: BTreeSet<FileId> = req.file_ids.iter().copied().collect();
        let mut copies = self.0.list_local_copies()?;
        let db = self.0.open_counting_connection()?;
        let asker = Asker::current();
        let mut covered: BTreeMap<FileId, bool> = BTreeMap::new();
        for copy in &copies {
            let file = copy.file_id;
            if covered.contains_key(&file) {
                continue;
            }
            Asker::check(asker.as_ref())?;
            let covers = match &union {
                Some(union) => !crate::query::predicate_matching_file_ids(&db, union, Some(file))
                    .map_err(persistence)?
                    .is_empty(),
                None => named.contains(&file),
            };
            covered.insert(file, covers);
        }
        copies.retain(|copy| covered[&copy.file_id]);
        Ok(copies)
    }

    /// Counts what a category rule covers, before it is made.
    pub fn plan_category_policy(
        &self,
        req: &CategoryPolicyRequest,
    ) -> Result<CategoryPolicyPlan, ContractError> {
        let copies = self.category_copies(req)?;
        let db = self.0.open_counting_connection()?;
        let mut plan = CategoryPolicyPlan {
            affected_files: match req.union()? {
                Some(union) => {
                    crate::query::predicate_match_count(&db, &union).map_err(persistence)?
                }
                None => req.file_ids.len() as u64,
            },
            local_copies_count: 0,
            local_copies_bytes: 0,
            protected_copies: 0,
        };
        for copy in copies {
            if evaluate_permissions(&db, copy.file_id)?.protected {
                plan.protected_copies += 1;
            } else {
                plan.local_copies_count += 1;
                plan.local_copies_bytes += copy.byte_size;
            }
        }
        Ok(plan)
    }

    /// Removes the rules that one action made. Returns how many there still were.
    pub fn delete_rules(
        &self,
        rules: &[bindiggity_contracts::PolicyRuleId],
    ) -> Result<(usize, QueryPublicationMeta), ContractError> {
        let mut h = self.0.lock()?;
        let tx = h
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let mut deleted = 0;
        for rule in rules {
            deleted += tx
                .prepare_cached("DELETE FROM policy_rules WHERE rule_id=?")
                .and_then(|mut q| q.execute([rule.get()]))
                .map_err(persistence)?;
        }
        if deleted > 0 {
            bump_policy_generation(&tx)?;
        }
        let meta = publication_meta(&tx)?;
        tx.commit().map_err(persistence)?;
        Ok((deleted, meta))
    }

    pub fn create_rule(
        &self,
        axis: &str,
        target_kind: &str,
        target_id: Option<i64>,
        predicate_json: Option<&str>,
    ) -> Result<(i64, QueryPublicationMeta), ContractError> {
        self.save_rule(
            None,
            &RuleDraft {
                axis,
                target_kind,
                target_id,
                predicate_json,
                enabled: true,
                exceptions: None,
            },
        )
    }

    /// Makes a rule, or changes `existing`, in one step with its exceptions. A file that the rule
    /// leaves out is therefore never hidden or blocked in between, and keeps its download.
    pub fn save_rule(
        &self,
        existing: Option<ExistingRule>,
        draft: &RuleDraft<'_>,
    ) -> Result<(i64, QueryPublicationMeta), ContractError> {
        let RuleDraft {
            axis,
            target_kind,
            target_id,
            ..
        } = *draft;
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
            let json =
                (draft.predicate_json).ok_or_else(|| invalid("predicate rule requires JSON"))?;
            let expr = parse_predicate_rule(json)?;
            Some(serde_json::to_string(&expr).map_err(persistence)?)
        } else {
            if draft.predicate_json.is_some() {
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
        let rule_id = if let Some(ExistingRule { rule_id, revision }) = existing {
            let current: i64 = tx
                .query_row(
                    "SELECT rule_revision FROM policy_rules WHERE rule_id=?1",
                    [rule_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(persistence)?
                .ok_or_else(|| invalid(format!("unknown policy rule {rule_id}")))?;
            if revision.is_some_and(|seen| seen != current) {
                return Err(ContractError::StaleRevision);
            }
            tx.execute(
                "UPDATE policy_rules SET axis=?2,target_kind=?3,target_id=?4,predicate_json=?5,
                 enabled=?6,rule_revision=rule_revision+1 WHERE rule_id=?1",
                params![
                    rule_id,
                    axis,
                    target_kind,
                    target_id,
                    stored_predicate,
                    draft.enabled
                ],
            )
            .map_err(persistence)?;
            rule_id
        } else {
            tx.execute(
                "INSERT INTO policy_rules(axis,target_kind,target_id,predicate_json,enabled,rule_revision)
                 VALUES(?1,?2,?3,?4,?5,1)",
                params![axis, target_kind, target_id, stored_predicate, draft.enabled],
            )
            .map_err(persistence)?;
            tx.last_insert_rowid()
        };
        save_exceptions(&tx, rule_id, draft)?;
        bump_policy_generation(&tx)?;
        let meta = publication_meta(&tx)?;
        tx.commit().map_err(persistence)?;
        Ok((rule_id, meta))
    }

    /// Returns whether the enabled state changed; unchanged toggles keep `policy_generation`.
    pub fn delete_rule(&self, rule_id: i64) -> Result<bool, ContractError> {
        let mut h = self.0.lock()?;
        let tx = h
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let changed = tx
            .execute("DELETE FROM policy_rules WHERE rule_id=?", [rule_id])
            .map_err(persistence)?
            > 0;
        if changed {
            bump_policy_generation(&tx)?;
        }
        tx.commit().map_err(persistence)?;
        Ok(changed)
    }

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
        let (axis, kind, target): (String, String, Option<i64>) = tx
            .query_row(
                "SELECT axis,target_kind,target_id FROM policy_rules WHERE rule_id=?1",
                [rule_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(persistence)?
            .ok_or_else(|| invalid(format!("unknown policy rule {rule_id}")))?;
        if !exception_works(&axis, &kind, target, target_kind, target_id) {
            return Err(invalid(USELESS_EXCEPTION));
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
    pub fn query_predicate_rules(
        &self,
    ) -> Result<(QueryPublicationMeta, Vec<(i64, String)>), ContractError> {
        let h = self.0.checkout_reader()?;
        let tx = h.unchecked_transaction().map_err(persistence)?;
        let meta = publication_meta(&tx)?;
        let rules = inline_rules(&tx)?;
        Ok((meta, rules))
    }

    pub fn resolve_predicate_denied_files(&self) -> Result<Vec<FileId>, ContractError> {
        let handle = self.0.checkout_reader()?;
        Ok(Self::predicate_denials(&handle, true, None)?
            .into_iter()
            .collect())
    }

    pub fn list_effective_blocked_file_ids(&self) -> Result<Vec<FileId>, ContractError> {
        let handle = self.0.checkout_reader()?;
        let tx = handle.unchecked_transaction().map_err(persistence)?;
        Ok(Self::effective_blocked_ids(&tx, None)?
            .into_iter()
            .collect())
    }

    /// Runs `apply` if the catalog and the rules are still as they were at `cursor`, and says
    /// whether they are. Nothing can change them until `apply` is done.
    pub fn if_current(
        &self,
        cursor: PolicySyncCursor,
        apply: impl FnOnce(),
    ) -> Result<bool, ContractError> {
        let writer = self.0.lock()?;
        let current = Self::cursor(&writer.conn)? == cursor;
        if current {
            apply();
        }
        Ok(current)
    }

    fn cursor(db: &Connection) -> Result<PolicySyncCursor, ContractError> {
        db.query_row(
            "SELECT catalog_revision,policy_generation,(SELECT COALESCE(MAX(file_id),0) FROM files)
             FROM catalog_meta WHERE id=1",
            [],
            |r| {
                Ok(PolicySyncCursor {
                    catalog_revision: r.get(0)?,
                    policy_generation: r.get(1)?,
                    max_file_id: r.get(2)?,
                })
            },
        )
        .map_err(persistence)
    }

    /// Whether [`Self::list_effective_blocked_file_ids`] would list this file.
    pub fn is_effectively_blocked(&self, file_id: FileId) -> Result<bool, ContractError> {
        let handle = self.0.checkout_reader()?;
        let tx = handle.unchecked_transaction().map_err(persistence)?;
        Ok(!Self::effective_blocked_ids(&tx, Some(&BTreeSet::from([file_id])))?.is_empty())
    }

    /// Those of the files that a rule blocks now.
    pub fn blocked_among(
        &self,
        files: &BTreeSet<FileId>,
    ) -> Result<BTreeSet<FileId>, ContractError> {
        let handle = self.0.checkout_reader()?;
        let tx = handle.unchecked_transaction().map_err(persistence)?;
        Self::effective_blocked_ids(&tx, Some(files))
    }

    /// Synchronize without assuming anything about mutations to existing files.
    pub fn sync_blocked_file_ids(
        &self,
        previous: Option<PolicySyncCursor>,
    ) -> Result<PolicySyncDelta, ContractError> {
        self.sync_blocked_file_ids_for_appended_only(previous, None)
    }

    /// `Some(ids)` certifies the complete set of existing files whose policy inputs
    /// changed in the revision immediately following `previous`, including indirect
    /// changes to memberships or sources, deletions, and inserts below the watermark.
    /// Pass an empty slice for a known append-only batch, or `None` if coverage is unknown.
    pub fn sync_blocked_file_ids_for_appended_only(
        &self,
        previous: Option<PolicySyncCursor>,
        modified_existing_file_ids: Option<&[FileId]>,
    ) -> Result<PolicySyncDelta, ContractError> {
        let handle = self.0.checkout_reader()?;
        let tx = handle.unchecked_transaction().map_err(persistence)?;
        let cursor = Self::cursor(&tx)?;
        if previous == Some(cursor) && cursor.max_file_id >= 0 {
            return Ok(PolicySyncDelta::Unchanged { cursor });
        }
        if let (Some(prev), Some(touched)) = (previous, modified_existing_file_ids)
            && prev.policy_generation == cursor.policy_generation
            && prev.catalog_revision.checked_add(1) == Some(cursor.catalog_revision)
            && (0..=cursor.max_file_id).contains(&prev.max_file_id)
        {
            let existing: BTreeSet<_> = touched
                .iter()
                .copied()
                .filter(|id| id.get() <= prev.max_file_id)
                .collect();
            let mut candidates = existing.clone();
            let mut stmt = tx
                .prepare_cached("SELECT file_id FROM files WHERE file_id>?1")
                .map_err(persistence)?;
            for row in stmt
                .query_map([prev.max_file_id], |r| Ok(FileId(r.get(0)?)))
                .map_err(persistence)?
            {
                candidates.insert(row.map_err(persistence)?);
            }
            let blocked = Self::effective_blocked_ids(&tx, Some(&candidates))?;
            return Ok(PolicySyncDelta::Incremental {
                cursor,
                unblocked_file_ids: existing.difference(&blocked).copied().collect(),
                newly_blocked_file_ids: blocked.into_iter().collect(),
            });
        }
        Ok(PolicySyncDelta::FullRebuild {
            cursor,
            blocked_file_ids: Self::effective_blocked_ids(&tx, None)?
                .into_iter()
                .collect(),
        })
    }

    fn effective_blocked_ids(
        conn: &Connection,
        candidates: Option<&BTreeSet<FileId>>,
    ) -> Result<BTreeSet<FileId>, ContractError> {
        let mut ids = Self::predicate_denials(conn, false, candidates)?;
        let sql = format!(
            "SELECT f.file_id FROM files f WHERE EXISTS
            (SELECT 1 FROM policy_rules r WHERE r.axis='block' AND {STRUCTURAL_MATCH})"
        );
        if let Some(candidates) = candidates {
            let mut stmt = conn
                .prepare_cached(&(sql + " AND f.file_id=?1"))
                .map_err(persistence)?;
            for &id in candidates {
                if stmt.exists([id.get()]).map_err(persistence)? {
                    ids.insert(id);
                }
            }
        } else {
            // Start from the rules' targets, so the cost follows the number of
            // blocked files and not the size of the catalog.
            let mut stmt = conn
                .prepare_cached(&format!("{sql} AND f.file_id IN ({BLOCK_TARGETS})"))
                .map_err(persistence)?;
            for row in stmt
                .query_map([], |r| Ok(FileId(r.get(0)?)))
                .map_err(persistence)?
            {
                ids.insert(row.map_err(persistence)?);
            }
        }
        Ok(ids)
    }

    fn predicate_denials(
        conn: &Connection,
        include_hide: bool,
        candidates: Option<&BTreeSet<FileId>>,
    ) -> Result<BTreeSet<FileId>, ContractError> {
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
        let mut exception = conn
            .prepare_cached(
                "SELECT 1 FROM policy_rule_exceptions WHERE rule_id=?1
             AND target_kind='logical_file' AND target_id=?2",
            )
            .map_err(persistence)?;
        for (rule_id, json) in rules {
            let json =
                json.ok_or_else(|| invalid(format!("predicate rule {rule_id} has no body")))?;
            let expr = parse_predicate_rule(&json)?;
            let matches = if let Some(candidates) = candidates {
                let mut matches = Vec::new();
                for &id in candidates {
                    matches.extend(
                        predicate_matching_file_ids(conn, &expr, Some(id)).map_err(persistence)?,
                    );
                }
                matches
            } else {
                predicate_matching_file_ids(conn, &expr, None).map_err(persistence)?
            };
            for id in matches {
                if !exception.exists([rule_id, id.get()]).map_err(persistence)? {
                    denied.insert(id);
                }
            }
        }
        Ok(denied)
    }

    pub fn evaluate_file_permissions(
        &self,
        file_id: FileId,
    ) -> Result<FilePermissions, ContractError> {
        let handle = self.0.checkout_reader()?;
        evaluate_permissions(&handle, file_id)
    }

    /// Finish durable unlink intents before workers begin publishing downloads.
    pub fn recover_pending_local_deletions(
        &self,
        root: &PrivateRootManager,
    ) -> Result<SelectionCopyDeletion, ContractError> {
        root.check_downloads_identity(self.0)?;
        let mut handle = self.0.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let pending = tx
            .prepare(
                "SELECT managed_rel_path,local_copy_id,expected_blake3_hex,expected_size
            FROM pending_local_deletions ORDER BY managed_rel_path",
            )
            .and_then(|mut stmt| {
                stmt.query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<i64>>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(persistence)?;
        let mut deleted_file_ids = Vec::new();
        let mut failed_local_paths = Vec::new();
        for (path, copy_id, digest, size) in pending {
            let current = tx
                .query_row(
                    "SELECT * FROM local_copies WHERE managed_rel_path=?",
                    [&path],
                    LocalCopyRow::from_row,
                )
                .optional()
                .map_err(persistence)?;
            let size = u64::try_from(size).map_err(persistence)?;
            // A newer publication at this path supersedes the old intent.
            let superseded = current.as_ref().is_some_and(|c| {
                copy_id.is_some_and(|id| id != c.local_copy_id)
                    || c.blake3_hex != digest
                    || c.byte_size != size
            });
            if !superseded {
                match ManagedDownloadRemoval::prepare(root, &path, size, &digest)
                    .and_then(ManagedDownloadRemoval::remove)
                {
                    Ok(_) => {
                        if let Some(row) = current {
                            tx.execute(
                                "DELETE FROM local_copies WHERE local_copy_id=?",
                                [row.local_copy_id],
                            )
                            .map_err(persistence)?;
                            deleted_file_ids.push(row.file_id);
                        }
                    }
                    Err(_) => failed_local_paths.push(path.clone()),
                }
            }
            clear_pending_deletion(&tx, &path)?;
        }
        if !deleted_file_ids.is_empty() {
            bump_catalog_revision(&tx)?;
        }
        tx.commit().map_err(persistence)?;
        Ok(SelectionCopyDeletion {
            deleted_file_ids,
            failed_local_paths,
        })
    }

    /// Deletes one managed download copy. Protected files are refused; the path must stay
    /// strictly inside `<root>/downloads` and no link or reparse point is ever followed.
    pub fn delete_local_copy(
        &self,
        root: &PrivateRootManager,
        local_copy_id: i64,
    ) -> Result<DeleteLocalCopyOutcome, ContractError> {
        let find = |db: &Connection| {
            let row = db
                .query_row(
                    "SELECT * FROM local_copies WHERE local_copy_id=?",
                    [local_copy_id],
                    LocalCopyRow::from_row,
                )
                .optional()
                .map_err(persistence)?
                .ok_or_else(|| invalid(format!("unknown local copy {local_copy_id}")))?;
            authorize_copy_deletion(db, row.file_id)?;
            Ok::<_, ContractError>(row)
        };
        let row = {
            let reader = self.0.checkout_reader()?;
            find(&reader)?
        };
        // This reads the whole file, so nothing may wait for it.
        let removal = ManagedDownloadRemoval::prepare(
            root,
            &row.managed_rel_path,
            row.byte_size,
            &row.blake3_hex,
        )?;
        let mut handle = self.0.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        if find(&tx)? != row {
            return Err(ContractError::StaleRevision);
        }
        let file_id = row.file_id;
        // Check deferred references before making deletion recoverable.
        tx.execute_batch("SAVEPOINT copy_preflight")
            .map_err(persistence)?;
        tx.execute(
            "DELETE FROM local_copies WHERE local_copy_id=?",
            [local_copy_id],
        )
        .map_err(persistence)?;
        check_before_unlink(&tx)?;
        tx.execute_batch("ROLLBACK TO copy_preflight; RELEASE copy_preflight")
            .map_err(persistence)?;
        record_pending_deletions(&tx, std::slice::from_ref(&row))?;
        tx.commit().map_err(persistence)?;

        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let removed = removal.remove();
        if removed.is_ok() {
            tx.execute(
                "DELETE FROM local_copies WHERE local_copy_id=?",
                [local_copy_id],
            )
            .map_err(persistence)?;
            bump_catalog_revision(&tx)?;
        }
        clear_pending_deletion(&tx, &row.managed_rel_path)?;
        let meta = publication_meta(&tx)?;
        tx.commit().map_err(persistence)?;
        let deleted_file = removed?;
        Ok(DeleteLocalCopyOutcome {
            local_copy_id,
            file_id,
            deleted_file,
            meta,
        })
    }

    /// Deletes the downloads of a frozen selection, a few at a time. Posts that arrive meanwhile
    /// don't matter, because the selection names its files, but each file is checked against the
    /// rules again (`FIC-044`). `go_on` hears after each step how many of all downloads were dealt
    /// with, and ends the deletion with `false`.
    pub fn delete_selection_local_copies(
        &self,
        root: &PrivateRootManager,
        manifest_id: i64,
        go_on: impl FnMut(usize, usize) -> bool,
    ) -> Result<SelectionCopyDeletion, ContractError> {
        let copies = {
            let db = self.0.checkout_reader()?;
            let action: String = db
                .query_row(
                    "SELECT action_kind FROM selection_manifests WHERE manifest_id=?",
                    [manifest_id],
                    |r| r.get(0),
                )
                .map_err(persistence)?;
            if action != "delete_local_copy" {
                return Err(invalid("not a local copy selection"));
            }
            let copies = db
                .prepare("SELECT c.* FROM selection_manifest_items i CROSS JOIN local_copies c USING(file_id) WHERE i.manifest_id=? ORDER BY local_copy_id")
                .and_then(|mut s| {
                    s.query_map([manifest_id], LocalCopyRow::from_row)?
                        .collect::<rusqlite::Result<Vec<_>>>()
                })
                .map_err(persistence)?;
            // Nothing goes when one of them is protected from the start.
            for copy in &copies {
                authorize_copy_deletion(&db, copy.file_id)?;
            }
            copies
        };
        self.delete_these_copies(root, copies, go_on)
    }

    /// Deletes these downloads, a few at a time. One that is protected, that changed or that
    /// cannot be deleted stays, and its path is returned. `go_on` works as above.
    pub fn delete_these_copies(
        &self,
        root: &PrivateRootManager,
        copies: Vec<LocalCopyRow>,
        mut go_on: impl FnMut(usize, usize) -> bool,
    ) -> Result<SelectionCopyDeletion, ContractError> {
        const STEP: usize = 50;
        const STEP_BYTES: u64 = 1 << 30;
        let mut copies = VecDeque::from(copies);
        let total = copies.len();
        let mut done = SelectionCopyDeletion {
            deleted_file_ids: Vec::new(),
            failed_local_paths: Vec::new(),
        };
        while !copies.is_empty() && go_on(total - copies.len(), total) {
            let (mut step, mut bytes) = (Vec::new(), 0);
            while step.len() < STEP
                && bytes < STEP_BYTES
                && let Some(copy) = copies.pop_front()
            {
                bytes += copy.byte_size;
                step.push(copy);
            }
            let mut before = total - copies.len() - step.len();
            let mut stopped = false;
            let checked = CheckedCopies::check(root, step.clone(), || {
                stopped = !go_on(before, total);
                before += 1;
                stopped
            });
            if stopped {
                break;
            }
            self.delete_copies(root, checked, &step, &mut done)?;
        }
        go_on(total - copies.len(), total);
        Ok(done)
    }

    /// Deletes those of the copies that are still what they were and may go.
    fn delete_copies(
        &self,
        root: &PrivateRootManager,
        checked: CheckedCopies,
        expected: &[LocalCopyRow],
        done: &mut SelectionCopyDeletion,
    ) -> Result<(), ContractError> {
        root.check_downloads_identity(self.0)?;
        let mut h = self.0.lock_after_others()?;
        let tx = h
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let mut copies = Vec::new();
        for copy in expected {
            let now = tx
                .prepare_cached("SELECT * FROM local_copies WHERE local_copy_id=?")
                .and_then(|mut s| {
                    s.query_row([copy.local_copy_id], LocalCopyRow::from_row)
                        .optional()
                })
                .map_err(persistence)?;
            match now {
                Some(now) if now == *copy && authorize_copy_deletion(&tx, copy.file_id).is_ok() => {
                    copies.push(now);
                }
                // Changed or protected since.
                Some(now) => done.failed_local_paths.push(now.managed_rel_path),
                None => {}
            }
        }
        if copies.is_empty() {
            return Ok(());
        }
        let delete_row = |tx: &Connection, copy: &LocalCopyRow| {
            tx.prepare_cached("DELETE FROM local_copies WHERE local_copy_id=?")
                .and_then(|mut s| s.execute([copy.local_copy_id]))
                .map_err(persistence)
        };
        // Preflight all row deletions, including deferred constraints, before touching disk.
        tx.execute_batch("SAVEPOINT copy_preflight")
            .map_err(persistence)?;
        for copy in &copies {
            delete_row(&tx, copy)?;
        }
        check_before_unlink(&tx)?;
        tx.execute_batch("ROLLBACK TO copy_preflight; RELEASE copy_preflight")
            .map_err(persistence)?;
        record_pending_deletions(&tx, &copies)?;
        tx.commit().map_err(persistence)?;
        let tx = h
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let failures: BTreeSet<_> = checked.unlink(root, &copies).into_iter().collect();
        let mut deleted = Vec::new();
        let mut failed = Vec::new();
        for row in copies {
            clear_pending_deletion(&tx, &row.managed_rel_path)?;
            if failures.contains(&row.local_copy_id) {
                failed.push(row.managed_rel_path);
            } else {
                delete_row(&tx, &row)?;
                deleted.push(row.file_id);
            }
        }
        if !deleted.is_empty() {
            bump_catalog_revision(&tx)?;
        }
        tx.commit().map_err(persistence)?;
        done.deleted_file_ids.extend(deleted);
        done.failed_local_paths.extend(failed);
        Ok(())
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
             WHERE file_id=?1 AND (state='publishing' OR (state='staging' AND op_id NOT IN (SELECT op_id FROM download_partials)))",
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
        crate::catalog::forget_files(&tx, &id.to_string())?;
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
        crate::catalog::preserve_file_id_floor(&tx)?;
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
    use bindiggity_contracts::{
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

    fn assert_rebuild(engine: &PolicyEngine<'_>, delta: PolicySyncDelta) -> PolicySyncCursor {
        let PolicySyncDelta::FullRebuild {
            cursor,
            blocked_file_ids,
        } = delta
        else {
            panic!("expected full rebuild, got {delta:?}");
        };
        assert_eq!(
            blocked_file_ids,
            engine.list_effective_blocked_file_ids().unwrap()
        );
        cursor
    }

    #[test]
    fn sync_initial_unchanged_and_append_only() {
        let (catalog, _dir) = catalog_with_files("policy_sync_append", 1);
        let engine = PolicyEngine(&catalog);
        engine
            .create_rule("block", "logical_file", Some(1), None)
            .unwrap();
        let (rule, _) = engine
            .create_rule(
                "block",
                "predicate",
                None,
                Some(&filename_eq("blocked.jpg")),
            )
            .unwrap();
        engine.add_exception(rule, "logical_file", 3).unwrap();
        let mut cache: BTreeSet<_> = engine
            .list_effective_blocked_file_ids()
            .unwrap()
            .into_iter()
            .collect();
        assert_eq!(cache, BTreeSet::from([FileId(1)]));
        let cursor = assert_rebuild(&engine, engine.sync_blocked_file_ids(None).unwrap());
        assert_eq!(cursor.max_file_id, 1);
        assert_eq!(
            engine.sync_blocked_file_ids(Some(cursor)).unwrap(),
            PolicySyncDelta::Unchanged { cursor }
        );

        let mut rows = generate_synthetic_corpus(7, 4);
        rows[1].filename = Some("blocked.jpg".into());
        rows[2].filename = Some("blocked.jpg".into());
        catalog.ingest_batch(&rows[1..]).unwrap();
        let delta = engine
            .sync_blocked_file_ids_for_appended_only(Some(cursor), Some(&[]))
            .unwrap();
        let PolicySyncDelta::Incremental {
            cursor: next,
            newly_blocked_file_ids,
            unblocked_file_ids,
        } = delta
        else {
            panic!("expected append delta, got {delta:?}");
        };
        assert_eq!(next.max_file_id, 4);
        assert_eq!(next.catalog_revision, cursor.catalog_revision + 1);
        assert_eq!(newly_blocked_file_ids, [FileId(2)]);
        assert!(unblocked_file_ids.is_empty());
        cache.extend(newly_blocked_file_ids);
        assert_eq!(
            Vec::from_iter(cache),
            engine.list_effective_blocked_file_ids().unwrap()
        );
        assert_eq!(
            engine.sync_blocked_file_ids(Some(next)).unwrap(),
            PolicySyncDelta::Unchanged { cursor: next }
        );
    }

    #[test]
    fn sync_touched_files_reconciles_membership_and_enrichment() {
        let (catalog, _dir) = catalog_with_files("policy_sync_touched", 4);
        let engine = PolicyEngine(&catalog);
        catalog
            .lock()
            .unwrap()
            .conn
            .execute_batch(
                "INSERT INTO sets(set_id,content_type,created_revision) VALUES(1,'photos',1);
             INSERT INTO set_members(set_id,file_id,ordinal,origin) VALUES(1,1,0,'inferred');",
            )
            .unwrap();
        engine
            .create_rule("block", "real_set", Some(1), None)
            .unwrap();
        let name = catalog
            .get_file_display_filename(FileId(2))
            .unwrap()
            .unwrap();
        engine
            .create_rule("block", "predicate", None, Some(&filename_eq(&name)))
            .unwrap();
        let cursor = assert_rebuild(&engine, engine.sync_blocked_file_ids(None).unwrap());
        let mut cache = BTreeSet::from([FileId(1), FileId(2)]);
        assert_eq!(
            Vec::from_iter(cache.iter().copied()),
            engine.list_effective_blocked_file_ids().unwrap()
        );
        {
            let mut handle = catalog.lock().unwrap();
            let tx = handle.conn.transaction().unwrap();
            tx.execute("UPDATE set_members SET file_id=3 WHERE file_id=1", [])
                .unwrap();
            tx.execute(
                "UPDATE files SET display_filename=?1 WHERE file_id=4",
                [&name],
            )
            .unwrap();
            tx.execute(
                "UPDATE files SET display_filename='renamed.jpg' WHERE file_id=2",
                [],
            )
            .unwrap();
            bump_catalog_revision(&tx).unwrap();
            tx.commit().unwrap();
        }
        let touched = [FileId(4), FileId(2), FileId(1), FileId(3), FileId(1)];
        let delta = engine
            .sync_blocked_file_ids_for_appended_only(Some(cursor), Some(&touched))
            .unwrap();
        let PolicySyncDelta::Incremental {
            newly_blocked_file_ids,
            unblocked_file_ids,
            ..
        } = delta
        else {
            panic!("expected touched delta, got {delta:?}");
        };
        assert_eq!(newly_blocked_file_ids, [FileId(3), FileId(4)]);
        assert_eq!(unblocked_file_ids, [FileId(1), FileId(2)]);
        cache.extend(newly_blocked_file_ids);
        for id in unblocked_file_ids {
            cache.remove(&id);
        }
        assert_eq!(
            Vec::from_iter(cache),
            engine.list_effective_blocked_file_ids().unwrap()
        );
        assert_rebuild(&engine, engine.sync_blocked_file_ids(Some(cursor)).unwrap());
    }

    #[test]
    fn sync_generation_changes_override_touched_ids() {
        let (catalog, _dir) = catalog_with_files("policy_sync_generation", 1);
        let engine = PolicyEngine(&catalog);
        let cursor = assert_rebuild(&engine, engine.sync_blocked_file_ids(None).unwrap());
        let (rule, _) = engine
            .create_rule("block", "logical_file", Some(1), None)
            .unwrap();
        let rebuild = |previous| {
            assert_rebuild(
                &engine,
                engine
                    .sync_blocked_file_ids_for_appended_only(Some(previous), Some(&[]))
                    .unwrap(),
            )
        };
        let next = rebuild(cursor);
        assert!(next.policy_generation > cursor.policy_generation);
        assert_eq!(
            engine.list_effective_blocked_file_ids().unwrap(),
            [FileId(1)]
        );
        engine.add_exception(rule, "logical_file", 1).unwrap();
        assert!(rebuild(next).policy_generation > next.policy_generation);
        assert!(engine.list_effective_blocked_file_ids().unwrap().is_empty());
    }

    #[test]
    fn sync_revision_gaps_and_invalid_watermarks_rebuild() {
        let (catalog, _dir) = catalog_with_files("policy_sync_gap", 2);
        let engine = PolicyEngine(&catalog);
        engine
            .create_rule("block", "logical_file", Some(2), None)
            .unwrap();
        let cursor = assert_rebuild(&engine, engine.sync_blocked_file_ids(None).unwrap());
        for (revision, max_file_id) in [
            (cursor.catalog_revision + 1, 2),
            (cursor.catalog_revision - 2, 1),
            (cursor.catalog_revision - 1, 3),
            (cursor.catalog_revision - 1, -1),
            (cursor.catalog_revision, 1),
        ] {
            let previous = PolicySyncCursor {
                catalog_revision: revision,
                max_file_id,
                ..cursor
            };
            let delta = engine
                .sync_blocked_file_ids_for_appended_only(Some(previous), Some(&[]))
                .unwrap();
            assert_eq!(assert_rebuild(&engine, delta), cursor);
        }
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
        let inline = denials
            .as_ref()
            .map(|_| PolicyEngine(catalog).query_predicate_rules().unwrap().1);
        let inputs = QueryInputs {
            resolved_predicate_denials: denials,
            ..Default::default()
        };
        let request = compile_with_inputs(&ast, &inputs).unwrap();
        let handle = catalog.lock().unwrap();
        let expected = execute(&handle.conn, &request, |r| r.get::<_, i64>("file_id")).unwrap();
        if let Some(rules) = inline {
            let sql = compile_with_inputs(
                &ast,
                &QueryInputs {
                    inline_predicate_rules: Some(rules),
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(
                expected,
                execute(&handle.conn, &sql, |r| r.get::<_, i64>("file_id")).unwrap()
            );
        }
        expected
    }

    fn add_local_copy(catalog: &SqliteCatalog, file_id: i64, rel: &str, content: &[u8]) -> i64 {
        let handle = catalog.lock().unwrap();
        handle
            .conn
            .execute(
                "INSERT INTO local_copies(file_id,managed_rel_path,blake3_hex,byte_size,state,verified_at_utc)
                 VALUES(?1,?2,?3,?4,'finalized',0)",
                params![file_id, rel,blake3::hash(content).to_hex().as_str(),content.len() as i64],
            )
            .unwrap();
        handle.conn.last_insert_rowid()
    }

    /// Finds the file with this name, and holds 100 patterns in all.
    fn hundred_patterns(name: &str) -> MemberExpr {
        let words = (0..99).map(|n| format!("absent word {n}"));
        MemberExpr::Or(
            words
                .chain([name.to_owned()])
                .map(|value| {
                    MemberExpr::Leaf(FieldPredicate::Matches {
                        field: AttributeKey::Filename,
                        value,
                    })
                })
                .collect(),
        )
    }

    fn name_files(catalog: &SqliteCatalog) {
        let sql = "UPDATE files SET display_filename='named-' || file_id || '.jpg'";
        catalog.lock().unwrap().conn.execute(sql, []).unwrap();
    }

    #[test]
    fn many_long_rules_hide_their_files_and_leave_the_search_its_own_allowance() {
        let (catalog, dir) = catalog_with_files("policy_pattern_rules", 6);
        name_files(&catalog);
        let engine = PolicyEngine(&catalog);
        for id in 1..=4 {
            let json = serde_json::to_string(&hundred_patterns(&format!("NAMED-{id}."))).unwrap();
            engine
                .create_rule("hide", "predicate", None, Some(&json))
                .unwrap();
        }
        let denied = (1..=4).map(FileId).collect();
        assert_eq!(visible_photo_ids(&catalog, Some(denied)), [5, 6]);

        // A search as long as is allowed still works beside them, and a longer one is refused.
        let search = |patterns: usize| {
            let word = MemberExpr::Leaf(FieldPredicate::Matches {
                field: AttributeKey::Filename,
                value: "named-6".into(),
            });
            let ast = QueryAst {
                semantic_version: CURRENT_SEMANTIC_VERSION,
                content_type: ContentType::Photos,
                projection: Projection::Files,
                scope: QueryScope::FollowedGroups,
                set_gate: None,
                member_selector: Some(MemberExpr::Or(vec![word; patterns])),
                hierarchy_keys: vec![],
                sort_keys: vec![],
                include_singletons_in_sets: false,
                hide_known_incomplete: false,
                evaluated_at_utc_secs: 0,
                timezone_offset_secs: 0,
                page_size: 100,
            };
            let inputs = QueryInputs {
                inline_predicate_rules: Some(engine.query_predicate_rules().unwrap().1),
                ..Default::default()
            };
            let request = compile_with_inputs(&ast, &inputs)?;
            let handle = catalog.lock().unwrap();
            Ok::<_, ContractError>(
                execute(&handle.conn, &request, |r| r.get::<_, i64>("file_id")).unwrap(),
            )
        };
        assert_eq!(search(256).unwrap(), [6]);
        assert!(matches!(search(257), Err(ContractError::InvalidQuery(_))));

        // A stored rule that cannot be read still stops every list.
        let broken = r#"{"node":"leaf","value":{"op":"matches","field":"filename","value":"*"}}"#;
        catalog
            .lock()
            .unwrap()
            .conn
            .execute(
                "UPDATE policy_rules SET predicate_json=? WHERE rule_id=1",
                [broken],
            )
            .unwrap();
        assert!(search(1).is_err());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn categories_with_too_many_patterns_together_are_refused_and_never_miscounted() {
        let (catalog, dir) = catalog_with_files("policy_pattern_categories", 4);
        name_files(&catalog);
        let engine = PolicyEngine(&catalog);
        let request = |count: i64, mode| CategoryPolicyRequest {
            action: "hide".into(),
            predicates: (1..=count)
                .map(|id| hundred_patterns(&format!("named-{id}.")))
                .collect(),
            mode,
            ..Default::default()
        };
        for mode in [
            CategoryPolicyMode::Combined,
            CategoryPolicyMode::PerCategory,
        ] {
            assert!(matches!(
                engine.apply_category_policy(&request(3, mode)),
                Err(ContractError::InvalidQuery(_))
            ));
        }
        assert!(engine.list_rules().unwrap().is_empty());
        let applied = engine
            .apply_category_policy(&request(2, CategoryPolicyMode::Combined))
            .unwrap();
        assert_eq!(applied.affected_files, Some(2));

        let too_many = MemberExpr::Or(vec![hundred_patterns("named-1."); 3]);
        let handle = catalog.lock().unwrap();
        assert!(crate::query::predicate_match_count(&handle.conn, &too_many).is_err());
        assert!(predicate_matching_file_ids(&handle.conn, &too_many, None).is_err());
        drop(handle);
        std::fs::remove_dir_all(dir).ok();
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
    fn a_changed_rule_keeps_its_number_and_takes_its_exceptions_along() {
        let (catalog, dir) = catalog_with_files("policy_change", 3);
        let engine = PolicyEngine(&catalog);
        let any = r#"{"node":"or","value":[]}"#;
        let all = r#"{"node":"and","value":[]}"#;
        let draft = RuleDraft {
            axis: "hide",
            target_kind: "predicate",
            target_id: None,
            predicate_json: Some(all),
            enabled: true,
            exceptions: None,
        };
        let except = |ids: &[i64]| -> Vec<(String, i64)> {
            ids.iter().map(|id| ("logical_file".into(), *id)).collect()
        };
        let excepted = || -> Vec<i64> {
            let all = engine.list_exceptions().unwrap();
            all.iter().map(|e| e.target_id).collect()
        };
        let two = except(&[1, 2]);
        let (rule_id, meta) = engine
            .save_rule(
                None,
                &RuleDraft {
                    exceptions: Some(&two),
                    ..draft
                },
            )
            .unwrap();
        for (file, shown) in [(1, true), (2, true), (3, false)] {
            let permissions = engine.evaluate_file_permissions(FileId(file)).unwrap();
            assert_eq!(permissions.visible, shown);
        }

        // Without a list the exceptions stay, and with one it is the whole list.
        let existing = |revision| {
            Some(ExistingRule {
                rule_id,
                revision: Some(revision),
            })
        };
        let block = RuleDraft {
            axis: "block",
            ..draft
        };
        let (same, changed) = engine.save_rule(existing(1), &block).unwrap();
        assert_eq!(same, rule_id);
        assert!(changed.policy_generation > meta.policy_generation);
        assert_eq!(excepted(), [1, 2]);
        let one = except(&[2, 3]);
        let off = RuleDraft {
            enabled: false,
            predicate_json: Some(any),
            exceptions: Some(&one),
            ..block
        };
        engine.save_rule(existing(2), &off).unwrap();
        assert_eq!(excepted(), [2, 3]);
        let rules = engine.list_rules().unwrap();
        assert_eq!(rules.len(), 1);
        assert_eq!(
            (
                rules[0].axis.as_str(),
                rules[0].enabled,
                rules[0].rule_revision
            ),
            ("block", false, 3)
        );
        assert_eq!(rules[0].predicate_json.as_deref(), Some(any));

        // Refused: a revision from before, a rule that is gone, and exceptions that would do nothing.
        assert!(matches!(
            engine.save_rule(existing(2), &draft),
            Err(ContractError::StaleRevision)
        ));
        let gone = ExistingRule {
            rule_id: 99,
            revision: None,
        };
        assert!(engine.save_rule(Some(gone), &draft).is_err());
        let one_file = RuleDraft {
            target_kind: "logical_file",
            target_id: Some(1),
            predicate_json: None,
            ..draft
        };
        assert!(engine.save_rule(existing(3), &one_file).is_err());
        assert_eq!(engine.list_rules().unwrap(), rules);
        assert_eq!(excepted(), [2, 3]);
        let none = RuleDraft {
            exceptions: Some(&[]),
            ..one_file
        };
        engine.save_rule(existing(3), &none).unwrap();
        assert!(excepted().is_empty());
        assert_eq!(engine.list_rules().unwrap()[0].target_id, Some(1));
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
    fn exceptions_that_would_do_nothing_are_refused() {
        let (catalog, _dir) = catalog_with_files("exception_pairs", 3);
        let engine = PolicyEngine(&catalog);
        catalog
            .lock()
            .unwrap()
            .conn
            .execute_batch(
                "INSERT INTO sets(set_id,content_type,created_revision) VALUES(1,'photos',1);
                 INSERT INTO set_members(membership_id,set_id,file_id,ordinal,origin) VALUES(5,1,1,1,'inferred');",
            )
            .unwrap();
        let rule = |axis, kind, id| engine.create_rule(axis, kind, Some(id), None).unwrap().0;
        let named = filename_eq("a.jpg");
        let by_name = (engine.create_rule("block", "predicate", None, Some(&named)))
            .unwrap()
            .0;
        let (block_set, delete_set) = (
            rule("block", "real_set", 1),
            rule("auto_delete", "real_set", 1),
        );
        for (rule, kind, id, works) in [
            (by_name, "logical_file", 1, true),
            (by_name, "real_set", 1, false),
            (block_set, "logical_file", 1, false),
            (block_set, "membership", 5, false),
            (block_set, "real_set", 1, true),
            (delete_set, "logical_file", 1, true),
            (delete_set, "membership", 5, true),
            (delete_set, "source_observation", 1, false),
        ] {
            let added = engine.add_exception(rule, kind, id);
            assert_eq!(added.is_ok(), works, "{kind} {id} on {rule}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_checked_download_that_changed_since_is_kept() {
        let dir = unique_temp_dir("managed_changed");
        let root = PrivateRootManager::open(&dir.join("root")).unwrap();
        let copy = |id: i64| LocalCopyRow {
            local_copy_id: id,
            file_id: FileId(id),
            managed_rel_path: format!("downloads/{id}"),
            blake3_hex: blake3::hash(b"original").to_hex().to_string(),
            byte_size: 8,
            state: "finalized".into(),
            verified_at_utc: 0,
        };
        let copies: Vec<_> = (1..=4).map(copy).collect();
        let path = |id: i64| root.path().join(format!("downloads/{id}"));
        for id in 1..=4 {
            std::fs::write(path(id), b"original").unwrap();
        }
        // 1 stays, 2 is written over, 3 goes, and 4 comes after the check.
        let checked = CheckedCopies::check(&root, copies[..3].to_vec(), || false);
        std::fs::write(path(2), b"replaced").unwrap();
        std::fs::remove_file(path(3)).unwrap();
        assert_eq!(checked.unlink(&root, &copies), [2, 3]);
        assert!(!path(1).exists() && !path(4).exists());
        assert_eq!(std::fs::read(path(2)).unwrap(), b"replaced");
        drop(root);
        std::fs::remove_dir_all(dir).unwrap();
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

        let copy = add_local_copy(&catalog, 1, "downloads/kept.jpg", b"x");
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
        let copy = add_local_copy(&catalog, 2, "downloads/sub/b.jpg", b"data");
        for replacement in [b"same".as_slice(), b"longer"] {
            std::fs::write(downloads.join("sub/b.jpg"), replacement).unwrap();
            assert!(matches!(
                engine.delete_local_copy(&root, copy),
                Err(ContractError::ExternalFileConflict(_))
            ));
            assert_eq!(
                std::fs::read(downloads.join("sub/b.jpg")).unwrap(),
                replacement
            );
            assert_eq!(count(&catalog, "SELECT count(*) FROM local_copies"), 1);
        }
        std::fs::write(downloads.join("sub/b.jpg"), b"data").unwrap();
        let before = catalog.current_publication_meta().unwrap().catalog_revision;
        let outcome = engine.delete_local_copy(&root, copy).unwrap();
        assert!(outcome.deleted_file);
        assert_eq!(outcome.file_id, FileId(2));
        assert!(outcome.meta.catalog_revision > before);
        assert!(!downloads.join("sub").join("b.jpg").exists());
        assert_eq!(count(&catalog, "SELECT count(*) FROM local_copies"), 0);

        // Already-missing files still drop the stale row.
        let gone = add_local_copy(&catalog, 2, "downloads/missing.jpg", b"x");
        assert!(!engine.delete_local_copy(&root, gone).unwrap().deleted_file);

        std::fs::write(root.path().join("cache").join("c.jpg"), b"c").unwrap();
        for rel in [
            "cache/c.jpg",
            "downloads/../cache/c.jpg",
            "downloads/..\\cache\\c.jpg",
            "downloads/C:/c.jpg",
            "downloads/",
        ] {
            let copy = add_local_copy(&catalog, 1, rel, b"x");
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
        let copy = add_local_copy(&catalog, 1, "downloads/redirect/keep", b"x");
        assert!(matches!(
            engine.delete_local_copy(&root, copy),
            Err(ContractError::UnsafePathRedirection(_))
        ));
        assert_eq!(std::fs::read(external.join("keep")).unwrap(), b"outside");
        let copy = add_local_copy(&catalog, 1, "downloads/local", b"original");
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
    fn recovery_finishes_interrupted_local_deletions_without_touching_replacements() {
        let (db, dir) = catalog_with_files("pending_unlinks", 4);
        let root = PrivateRootManager::open(&dir.join("root")).unwrap();
        for (id, name) in [
            (1, "gone"),
            (2, "present"),
            (3, "changed"),
            (4, "republished"),
        ] {
            let path = format!("downloads/{name}");
            add_local_copy(&db, id, &path, b"old");
            std::fs::write(root.path().join(path), b"old").unwrap();
        }
        let copies = db.list_local_copies().unwrap();
        {
            let mut handle = db.lock().unwrap();
            let tx = handle
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            record_pending_deletions(&tx, &copies).unwrap();
            tx.execute("UPDATE pending_local_deletions SET local_copy_id=NULL WHERE managed_rel_path='downloads/present'",[]).unwrap();
            tx.commit().unwrap();
        }
        std::fs::remove_file(root.path().join("downloads/gone")).unwrap();
        std::fs::write(root.path().join("downloads/changed"), b"new").unwrap();
        db.lock().unwrap().conn.execute("UPDATE local_copies SET local_copy_id=99 WHERE managed_rel_path='downloads/republished'",[]).unwrap();
        let before = db.current_publication_meta().unwrap().catalog_revision;
        drop(db);
        let db = SqliteCatalog::open(&dir.join("catalog")).unwrap();
        let recovered = PolicyEngine(&db)
            .recover_pending_local_deletions(&root)
            .unwrap();
        assert_eq!(recovered.deleted_file_ids, [FileId(1), FileId(2)]);
        assert_eq!(recovered.failed_local_paths, ["downloads/changed"]);
        assert_eq!(db.list_local_copies().unwrap().len(), 2);
        assert_eq!(
            count(
                &db,
                "SELECT count(*) FROM local_copies WHERE file_id IN (1,2)"
            ),
            0
        );
        assert_eq!(
            count(&db, "SELECT count(*) FROM pending_local_deletions"),
            0
        );
        assert!(!root.path().join("downloads/present").exists());
        assert_eq!(
            std::fs::read(root.path().join("downloads/changed")).unwrap(),
            b"new"
        );
        assert_eq!(
            std::fs::read(root.path().join("downloads/republished")).unwrap(),
            b"old"
        );
        assert!(
            PolicyEngine(&db)
                .recover_pending_local_deletions(&root)
                .unwrap()
                .deleted_file_ids
                .is_empty()
        );
        assert_eq!(
            db.current_publication_meta().unwrap().catalog_revision,
            before + 1
        );
        drop(root);
        drop(db);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn prepared_removal_keeps_its_file_identity() {
        let dir = unique_temp_dir("managed_identity");
        let root = PrivateRootManager::open(&dir.join("root")).unwrap();
        let path = root.path().join("downloads/leaf");
        std::fs::write(&path, b"original").unwrap();
        let removal = ManagedDownloadRemoval::prepare(
            &root,
            "downloads/leaf",
            8,
            blake3::hash(b"original").to_hex().as_str(),
        )
        .unwrap();
        let rename = std::fs::rename(&path, path.with_extension("old"));
        #[cfg(windows)]
        {
            assert!(rename.is_err());
            assert!(removal.remove().unwrap());
        }
        #[cfg(unix)]
        {
            rename.unwrap();
            std::fs::write(&path, b"replacement").unwrap();
            assert!(removal.remove().is_err());
            assert_eq!(std::fs::read(&path).unwrap(), b"replacement");
            std::fs::rename(root.path(), dir.join("moved")).unwrap();
            assert!(
                ManagedDownloadRemoval::prepare(
                    &root,
                    "downloads/leaf",
                    11,
                    blake3::hash(b"replacement").to_hex().as_str()
                )
                .unwrap()
                .remove()
                .unwrap()
            );
        }
        drop(root);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn failed_unlink_retains_retryable_copy_and_manifest() {
        let (catalog, dir) = catalog_with_files("readonly_delete", 2);
        let engine = PolicyEngine(&catalog);
        let root = PrivateRootManager::open(&dir.join("root")).unwrap();
        let path = root.path().join("downloads/readonly");
        std::fs::write(&path, b"keep").unwrap();
        let original = std::fs::metadata(&path).unwrap().permissions();
        let mut readonly = original.clone();
        readonly.set_readonly(true);
        std::fs::set_permissions(&path, readonly).unwrap();
        let copy = add_local_copy(&catalog, 1, "downloads/readonly", b"keep");
        add_local_copy(&catalog, 2, "downloads/other", b"other");
        let other = root.path().join("downloads/other");
        std::fs::write(&other, b"other").unwrap();
        assert!(engine.delete_local_copy(&root, copy).is_err());
        assert_eq!(count(&catalog, "SELECT count(*) FROM local_copies"), 2);
        let (manifest, _, _) = catalog
            .create_selection_manifest("delete_local_copy", &[FileId(1), FileId(2)])
            .unwrap();
        let partial = engine
            .delete_selection_local_copies(&root, manifest, |_, _| true)
            .unwrap();
        assert_eq!(partial.failed_local_paths, ["downloads/readonly"]);
        assert_eq!(partial.deleted_file_ids, [FileId(2)]);
        assert_eq!(std::fs::read(&path).unwrap(), b"keep");
        assert!(!other.exists());
        assert_eq!(
            catalog
                .list_local_copies()
                .unwrap()
                .iter()
                .map(|c| c.local_copy_id)
                .collect::<Vec<_>>(),
            [copy]
        );
        std::fs::set_permissions(&path, original).unwrap();
        engine
            .delete_selection_local_copies(&root, manifest, |_, _| true)
            .unwrap();
        assert_eq!(count(&catalog, "SELECT count(*) FROM local_copies"), 0);
    }

    #[test]
    fn copies_of_a_selection_go_step_by_step_while_the_catalog_changes() {
        let (catalog, dir) = catalog_with_files("selection_steps", 60);
        let engine = PolicyEngine(&catalog);
        let root = PrivateRootManager::open(&dir.join("root")).unwrap();
        for id in 1..=60 {
            let rel = format!("downloads/{id}.jpg");
            std::fs::write(root.path().join(&rel), b"x").unwrap();
            add_local_copy(&catalog, id, &rel, b"x");
        }
        let files: Vec<_> = (1..=60).map(FileId).collect();
        let (manifest, _, _) = catalog
            .create_selection_manifest("delete_local_copy", &files)
            .unwrap();
        // A crawl goes on during the deletion. A stop leaves the copies it has not reached.
        let crawl = "UPDATE catalog_meta SET catalog_revision=catalog_revision+1";
        catalog.lock().unwrap().conn.execute(crawl, []).unwrap();
        let first = engine
            .delete_selection_local_copies(&root, manifest, |done, total| {
                assert_eq!(total, 60);
                done < 50
            })
            .unwrap();
        assert_eq!(first.deleted_file_ids.len(), 50);
        assert_eq!(count(&catalog, "SELECT count(*) FROM local_copies"), 10);
        let rest = engine
            .delete_selection_local_copies(&root, manifest, |_, _| true)
            .unwrap();
        assert_eq!(rest.deleted_file_ids.len(), 10);
        drop((root, catalog));
        std::fs::remove_dir_all(dir).unwrap();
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
        add_local_copy(&catalog, 2, "downloads/two.jpg", b"x");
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
