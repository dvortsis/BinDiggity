use super::{
    LocalCopyRow, SqliteCatalog, StepLimit,
    file_index::{note_files, note_staged},
    repository::{persistence, publication},
};
use crate::policies::{bump_catalog_revision, bump_policy_generation, evaluate_permissions};
use bindiggity_contracts::{ContractError, EpochId, FileId, GroupId, QueryPublicationMeta};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct GroupRemovalPlan {
    pub group_id: GroupId,
    pub group_name: String,
    pub exclusive_files: u64,
    pub shared_files_preserved: u64,
    pub exclusive_articles: u64,
    pub emptied_sets: u64,
    pub protected_files: u64,
    pub bookmarked_files: u64,
    pub local_copies_count: u64,
    pub local_copies_bytes: u64,
}
#[derive(Debug, Serialize)]
pub struct GroupRemovalDbOutcome {
    pub group_id: GroupId,
    pub group_name: String,
    pub deleted_files: usize,
    pub shared_files_preserved: u64,
    pub deleted_articles: usize,
    pub deleted_sets: usize,
    pub deleted_file_ids: Vec<FileId>,
    pub deleted_local_paths: Vec<String>,
    pub failed_local_paths: Vec<String>,
    #[serde(skip)]
    pub cancelled_jobs: Vec<bindiggity_contracts::JobId>,
    pub meta: QueryPublicationMeta,
}

/// Where the next step of a removal starts; the default is the start of the group.
#[derive(Debug, Clone, Copy, Default)]
pub struct GroupRemovalCursor {
    epoch_id: i64,
    article_number: i64,
}

#[derive(Debug)]
pub struct GroupRemovalStep {
    pub next: GroupRemovalCursor,
    pub deleted_file_ids: Vec<FileId>,
    pub deleted_articles: usize,
    pub deleted_sets: usize,
    pub cancelled_jobs: Vec<bindiggity_contracts::JobId>,
}

/// Groups with more articles than this are removed in steps.
const STEP_REMOVAL_ARTICLES: i64 = 2_000;

// `CROSS JOIN` keeps the order in which the tables are written. The planner knows how large each
// table is, but not that a group can be empty, and would read every file of the catalog instead.
const GROUP_FILES: &str =
    "SELECT DISTINCT seg.file_id FROM numbering_epochs e CROSS JOIN article_locations l USING(epoch_id)
 CROSS JOIN file_segments seg USING(article_id) WHERE e.group_id=?1";
const OTHER_GROUP: &str =
    "EXISTS (SELECT 1 FROM file_segments seg JOIN article_locations l USING(article_id)
 JOIN numbering_epochs e USING(epoch_id) WHERE seg.file_id=c.file_id AND e.group_id<>?1)";

fn name(db: &Connection, id: GroupId) -> Result<String, ContractError> {
    db.query_row(
        "SELECT group_name FROM newsgroups WHERE group_id=?",
        [id.get()],
        |r| r.get(0),
    )
    .map_err(persistence)
}
fn values<T: rusqlite::types::FromSql>(
    db: &Connection,
    sql: &str,
    args: impl rusqlite::Params,
) -> Result<Vec<T>, ContractError> {
    db.prepare(sql)
        .and_then(|mut s| s.query_map(args, |r| r.get(0))?.collect())
        .map_err(persistence)
}
fn count(db: &Connection, sql: &str) -> Result<u64, ContractError> {
    db.query_row(sql, [], |r| Ok(r.get::<_, i64>(0)? as u64))
        .map_err(persistence)
}

// A failure after the intent commit can leave staged TEMP tables on this
// connection. Every new plan starts with an empty workspace.
fn reset_removal_tables(db: &Connection) -> Result<(), ContractError> {
    db.execute_batch(
        "DROP TABLE IF EXISTS temp.removal_files; DROP TABLE IF EXISTS temp.removal_locations;
        DROP TABLE IF EXISTS temp.removal_articles; DROP TABLE IF EXISTS temp.removal_sets;
        DROP TABLE IF EXISTS temp.removal_targets;",
    )
    .map_err(persistence)
}
/// Mark the staged files that stay unless the user overrides, and stage the sets of the rest.
fn mark_protected(db: &Connection) -> Result<(), ContractError> {
    db.execute_batch("UPDATE removal_files AS c SET bookmarked=EXISTS(SELECT 1 FROM bookmarks b WHERE (b.target_kind='file' AND b.target_id=c.file_id)
            OR (b.target_kind='set' AND b.target_id IN (SELECT set_id FROM set_members WHERE file_id=c.file_id))) WHERE NOT shared;
        UPDATE removal_files AS c SET downloaded=EXISTS(SELECT 1 FROM local_copies WHERE file_id=c.file_id), protected=bookmarked
            OR c.file_id IN (SELECT file_id FROM selection_manifest_items WHERE file_id IS NOT NULL)
            OR c.file_id IN (SELECT file_id FROM filesystem_operations WHERE file_id IS NOT NULL AND (state='publishing' OR (state='staging' AND op_id NOT IN (SELECT op_id FROM download_partials))))
            OR EXISTS(SELECT 1 FROM set_members m JOIN sets s USING(set_id) WHERE m.file_id=c.file_id AND
            (m.origin='user_confirmed' OR s.user_confirmed OR s.membership_locked OR s.sequence_locked)) WHERE NOT shared;
        INSERT INTO removal_sets SELECT DISTINCT set_id FROM removal_files c CROSS JOIN set_members m USING(file_id) WHERE NOT c.shared;").map_err(persistence)?;
    if count(
        db,
        "SELECT EXISTS(SELECT 1 FROM policy_rules WHERE enabled AND axis='protect')",
    )? > 0
    {
        for id in values::<i64>(
            db,
            "SELECT file_id FROM removal_files WHERE NOT shared AND NOT protected",
            [],
        )? {
            if evaluate_permissions(db, FileId(id))?.protected {
                db.execute("UPDATE removal_files SET protected=1 WHERE file_id=?", [id])
                    .map_err(persistence)?;
            }
        }
    }
    Ok(())
}

fn candidates(db: &Connection, id: GroupId) -> Result<GroupRemovalPlan, ContractError> {
    reset_removal_tables(db)?;
    let group_name = name(db, id)?;
    db.execute_batch("CREATE TEMP TABLE removal_files(file_id INTEGER PRIMARY KEY, shared INTEGER, bookmarked INTEGER DEFAULT 0, protected INTEGER DEFAULT 0, downloaded INTEGER DEFAULT 0);
        CREATE TEMP TABLE removal_locations(location_id INTEGER PRIMARY KEY, article_id INTEGER);
        CREATE TEMP TABLE removal_articles(article_id INTEGER PRIMARY KEY);
        CREATE TEMP TABLE removal_sets(set_id INTEGER PRIMARY KEY);").map_err(persistence)?;
    db.execute(&format!("INSERT INTO removal_files(file_id,shared) SELECT c.file_id,{OTHER_GROUP} FROM ({GROUP_FILES}) c"),[id.get()]).map_err(persistence)?;
    db.execute("INSERT INTO removal_locations SELECT location_id,article_id FROM numbering_epochs CROSS JOIN article_locations USING(epoch_id) WHERE group_id=?",[id.get()]).map_err(persistence)?;
    db.execute_batch("INSERT INTO removal_articles SELECT article_id FROM removal_locations
        UNION SELECT seg.article_id FROM removal_files c CROSS JOIN file_segments seg USING(file_id) WHERE NOT c.shared;").map_err(persistence)?;
    mark_protected(db)?;
    let(local_copies_count,local_copies_bytes)=db.query_row("SELECT count(*),coalesce(sum(byte_size),0) FROM removal_files CROSS JOIN local_copies USING(file_id) WHERE NOT shared",[],|r|Ok((r.get::<_,i64>(0)? as u64,r.get::<_,i64>(1)? as u64))).map_err(persistence)?;
    Ok(GroupRemovalPlan {
        group_id: id,
        group_name,
        exclusive_files: count(db, "SELECT count(*) FROM removal_files WHERE NOT shared")?,
        shared_files_preserved: count(db, "SELECT count(*) FROM removal_files WHERE shared")?,
        exclusive_articles: count(
            db,
            "SELECT count(*) FROM removal_articles a WHERE NOT EXISTS(SELECT 1 FROM article_locations l WHERE l.article_id=a.article_id AND location_id NOT IN(SELECT location_id FROM removal_locations))",
        )?,
        emptied_sets: count(
            db,
            "SELECT count(*) FROM removal_sets s WHERE NOT EXISTS(SELECT 1 FROM set_members m WHERE m.set_id=s.set_id AND file_id NOT IN(SELECT file_id FROM removal_files WHERE NOT shared))",
        )?,
        protected_files: count(
            db,
            "SELECT count(*) FROM removal_files WHERE protected OR downloaded",
        )?,
        bookmarked_files: count(db, "SELECT count(*) FROM removal_files WHERE bookmarked")?,
        local_copies_count,
        local_copies_bytes,
    })
}

fn cancel_removal_jobs(
    tx: &Connection,
    crawl_jobs: &[i64],
) -> Result<Vec<bindiggity_contracts::JobId>, ContractError> {
    let ids = serde_json::to_string(crawl_jobs).map_err(persistence)?;
    let cancelled=values::<i64>(tx,
        "UPDATE durable_jobs SET state='cancelled',failure_class='user_cancelled',updated_at_utc=unixepoch()
         WHERE state IN ('queued','running','paused') AND
            (job_id IN (SELECT value FROM json_each(?1)) OR
            (kind IN ('file_retrieve','file_download') AND json_valid(payload_json) AND
             json_extract(payload_json,'$.file_id') IN (SELECT file_id FROM removal_files)))
         RETURNING job_id",[ids])?;
    Ok(cancelled
        .into_iter()
        .map(bindiggity_contracts::JobId)
        .collect())
}

fn stage_policy_targets(tx: &Connection) -> Result<(), ContractError> {
    tx.execute_batch("CREATE TEMP TABLE removal_targets(target_kind TEXT,target_id INTEGER, PRIMARY KEY(target_kind,target_id));
            INSERT INTO removal_targets SELECT 'membership',membership_id FROM set_members WHERE file_id IN (SELECT file_id FROM removal_files);
            INSERT INTO removal_targets SELECT 'logical_file',file_id FROM removal_files;
            INSERT INTO removal_targets SELECT 'real_set',set_id FROM removal_sets;").map_err(persistence)
}

// The caller has staged the eligible files, emptied sets, referenced articles,
// and structural policy targets inside the same immediate transaction.
fn delete_removal_rows(tx: &Connection) -> Result<(usize, usize, usize, usize), ContractError> {
    // Taking a file out of the search index costs more than indexing one again.
    // The projection has already lost the removed files, so these are the ones that stay.
    let rebuild_search = count(tx, "SELECT count(*) FROM removal_files")? * 3
        > count(
            tx,
            "SELECT coalesce(sum(file_count),0) FROM group_file_counts",
        )?;
    if !rebuild_search {
        tx.execute_batch(
            "INSERT INTO files_fts(files_fts,rowid,display_filename,normalized_subject,normalized_sender)
             SELECT 'delete',file_id,display_filename,normalized_subject,normalized_sender
             FROM files WHERE file_id IN (SELECT file_id FROM removal_files);",
        )
        .map_err(persistence)?;
    }
    super::forget_files(tx, "SELECT file_id FROM removal_files")?;
    for table in [
        "selection_manifest_items",
        "filesystem_operations",
        "local_copies",
        "archive_entries",
        "grouping_rejections",
        "set_members",
        "file_segments",
    ] {
        tx.execute(
            &format!("DELETE FROM {table} WHERE file_id IN(SELECT file_id FROM removal_files)"),
            [],
        )
        .map_err(persistence)?;
    }
    tx.execute_batch("DELETE FROM bookmarks WHERE (target_kind='file' AND target_id IN(SELECT file_id FROM removal_files)) OR
            (target_kind='set' AND target_id IN removal_sets);").map_err(persistence)?;
    let mut policies = 0;
    for table in ["policy_rule_exceptions", "policy_rules"] {
        policies += tx
            .execute(
                &format!("DELETE FROM {table} WHERE (target_kind,target_id) IN removal_targets"),
                [],
            )
            .map_err(persistence)?;
    }
    let deleted_sets = tx
        .execute("DELETE FROM sets WHERE set_id IN removal_sets", [])
        .map_err(persistence)?;
    super::preserve_file_id_floor(tx)?;
    let deleted_files = tx
        .execute(
            "DELETE FROM files WHERE file_id IN(SELECT file_id FROM removal_files)",
            [],
        )
        .map_err(persistence)?;
    // The trigger that does this is off here.
    tx.execute(
        "DELETE FROM archive_passwords WHERE password_id NOT IN (SELECT password_id FROM file_passwords)",
        [],
    )
    .map_err(persistence)?;
    if rebuild_search && deleted_files > 0 {
        tx.execute("INSERT INTO files_fts(files_fts) VALUES('rebuild')", [])
            .map_err(persistence)?;
    }
    // idx_file_segments_article keeps the segment lookup indexed for each candidate article.
    let deleted_articles=tx.execute("DELETE FROM articles WHERE article_id IN removal_articles AND NOT EXISTS(SELECT 1 FROM file_segments s WHERE s.article_id=articles.article_id)
            AND NOT EXISTS(SELECT 1 FROM article_locations l WHERE l.article_id=articles.article_id)",[]).map_err(persistence)?;
    Ok((deleted_files, deleted_sets, deleted_articles, policies))
}

/// Unfinished crawls of the group, while its epochs still exist.
fn group_crawls(db: &Connection, id: GroupId) -> Result<Vec<i64>, ContractError> {
    values::<i64>(
        db,
            "SELECT job_id FROM durable_jobs WHERE kind='header_crawl' AND state IN ('queued','running','paused')
             AND json_valid(payload_json) AND (
               json_extract(payload_json,'$.group_id') IN (SELECT group_id FROM newsgroups WHERE group_id=?1)
               OR json_extract(payload_json,'$.group_name')=?2 OR json_extract(payload_json,'$.epoch_id') IN
               (SELECT epoch_id FROM numbering_epochs WHERE group_id=?1))",rusqlite::params![id.get(), name(db, id)?],
    )
}

struct AppliedRemoval {
    files: usize,
    sets: usize,
    articles: usize,
    policies: usize,
}

/// Take the removed files, and with a group everything in it, out of the browse projection.
/// Returns whether other files of the group were in it.
fn delete_projection(tx: &Connection, group: Option<GroupId>) -> rusqlite::Result<bool> {
    tx.execute_batch(
        "WITH gone AS (SELECT group_id,kind,count(*) AS files FROM removal_files CROSS JOIN file_groups USING(file_id)
                       GROUP BY group_id,kind)
         UPDATE group_file_counts SET file_count=file_count-gone.files FROM gone
         WHERE group_file_counts.group_id=gone.group_id AND group_file_counts.kind=gone.kind;
         DELETE FROM file_groups WHERE file_id IN (SELECT file_id FROM removal_files);",
    )?;
    let Some(group) = group.map(GroupId::get) else {
        return Ok(false);
    };
    note_staged(
        tx,
        &format!("SELECT file_id FROM file_groups WHERE group_id={group}"),
    )?;
    let others = tx.execute("DELETE FROM file_groups WHERE group_id=?1", [group])?;
    tx.execute("DELETE FROM group_file_counts WHERE group_id=?1", [group])?;
    Ok(others > 0)
}

/// Files that stay but lost their last location are in the newsgroups that an NZB named again.
fn restore_nzb_groups(tx: &Connection) -> rusqlite::Result<()> {
    let added: Vec<(i64, i64, i64)> = tx
        .prepare(
            "INSERT INTO file_groups(group_id,kind,file_id,post_date_utc)
             SELECT ng.group_id,
                    CASE f.content_type WHEN 'photos' THEN 0 WHEN 'videos' THEN 1 WHEN 'archives' THEN 2 WHEN 'nzb' THEN 4 ELSE 3 END,
                    f.file_id,f.post_date_utc
             FROM nzb_file_groups n CROSS JOIN newsgroups ng ON ng.group_name=n.group_name
             CROSS JOIN files f ON f.file_id=n.file_id
             WHERE NOT EXISTS (SELECT 1 FROM file_groups g WHERE g.file_id=n.file_id AND g.group_id=ng.group_id)
               AND NOT EXISTS (SELECT 1 FROM file_segments s CROSS JOIN article_locations l ON l.article_id=s.article_id
                    WHERE s.file_id=n.file_id)
             RETURNING group_id,kind,file_id",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    note_files(tx, added.iter().map(|&(_, _, file)| file))?;
    for (group, kind, _) in added {
        tx.execute(
            "INSERT INTO group_file_counts(group_id,kind,file_count) VALUES(?,?,1)
             ON CONFLICT(group_id,kind) DO UPDATE SET file_count=file_count+1",
            [group, kind],
        )?;
    }
    Ok(())
}

/// `locations` also takes the staged article locations; a group always does.
fn apply_removal(
    tx: &Connection,
    group: Option<GroupId>,
    locations: bool,
) -> Result<AppliedRemoval, ContractError> {
    let _off = super::repository::WithoutTriggers::new(tx).map_err(persistence)?;
    note_staged(tx, "SELECT file_id FROM removal_files").map_err(persistence)?;
    let others = delete_projection(tx, group).map_err(persistence)?;
    tx.execute("DELETE FROM removal_sets WHERE EXISTS(SELECT 1 FROM set_members m WHERE m.set_id=removal_sets.set_id AND file_id NOT IN (SELECT file_id FROM removal_files))",[]).map_err(persistence)?;
    stage_policy_targets(tx)?;
    if locations || group.is_some() {
        tx.execute_batch("INSERT INTO removal_targets SELECT 'source_observation',location_id FROM removal_locations;
            DELETE FROM article_locations WHERE location_id IN(SELECT location_id FROM removal_locations);").map_err(persistence)?;
    }
    if let Some(id) = group {
        super::repository::preserve_group_epoch_floors(tx)?;
        for epoch in values::<i64>(
            tx,
            "SELECT epoch_id FROM numbering_epochs WHERE group_id=?",
            [id.get()],
        )? {
            tx.execute("DELETE FROM crawl_ranges WHERE epoch_id=?", [epoch])
                .map_err(persistence)?;
        }
        tx.execute("DELETE FROM numbering_epochs WHERE group_id=?", [id.get()])
            .map_err(persistence)?;
        tx.execute("DELETE FROM newsgroups WHERE group_id=?", [id.get()])
            .map_err(persistence)?;
    }
    let (files, sets, articles, policies) = delete_removal_rows(tx)?;
    if others {
        restore_nzb_groups(tx).map_err(persistence)?;
    }
    Ok(AppliedRemoval {
        files,
        sets,
        articles,
        policies,
    })
}

/// What one step of a removal needs, empty.
pub(super) fn create_step_tables(tx: &Connection) -> Result<(), ContractError> {
    reset_removal_tables(tx)?;
    tx.execute_batch(
        "CREATE TEMP TABLE removal_files(file_id INTEGER PRIMARY KEY, shared INTEGER, bookmarked INTEGER DEFAULT 0, protected INTEGER DEFAULT 0, downloaded INTEGER DEFAULT 0);
         CREATE TEMP TABLE removal_locations(location_id INTEGER PRIMARY KEY, article_id INTEGER);
         CREATE TEMP TABLE removal_articles(article_id INTEGER PRIMARY KEY);
         CREATE TEMP TABLE removal_sets(set_id INTEGER PRIMARY KEY);",
    )
    .map_err(persistence)
}

/// Remove every file in `removal_files`, and the sets in `removal_sets` that this empties.
/// A file goes whole, with its articles outside this step. An article that a remaining
/// file needs keeps its place in the group.
fn remove_staged_files(tx: &Connection) -> Result<(Vec<FileId>, AppliedRemoval), ContractError> {
    tx.execute_batch(
        "INSERT OR IGNORE INTO removal_locations SELECT l.location_id,l.article_id FROM removal_files
            CROSS JOIN file_segments seg USING(file_id) CROSS JOIN article_locations l USING(article_id);
         DELETE FROM removal_locations WHERE EXISTS(SELECT 1 FROM file_segments seg
            WHERE seg.article_id=removal_locations.article_id AND seg.file_id NOT IN (SELECT file_id FROM removal_files));
         INSERT INTO removal_articles SELECT article_id FROM removal_locations
            UNION SELECT seg.article_id FROM removal_files CROSS JOIN file_segments seg USING(file_id);",
    )
    .map_err(persistence)?;
    let ids = values::<i64>(tx, "SELECT file_id FROM removal_files ORDER BY file_id", [])?
        .into_iter()
        .map(FileId)
        .collect();
    Ok((ids, apply_removal(tx, None, true)?))
}

/// Remove the files in `temp.prune_eligible`, and mark their crawl ranges `pruned` so that
/// they are not presented as fully searchable. Returns the files and the number of articles.
pub(super) fn remove_expired_files(tx: &Connection) -> Result<(Vec<FileId>, usize), ContractError> {
    tx.execute_batch(
        "UPDATE crawl_ranges SET state='pruned',updated_at_utc=unixepoch()
         WHERE state='processed' AND range_id IN (
            SELECT (SELECT CASE WHEN r.range_start<=l.article_number THEN r.range_id END FROM crawl_ranges r
                    WHERE r.epoch_id=l.epoch_id AND r.range_end>=l.article_number
                    ORDER BY r.range_end LIMIT 1)
            FROM temp.prune_eligible CROSS JOIN file_segments seg USING(file_id)
            CROSS JOIN article_locations l USING(article_id));",
    )
    .map_err(persistence)?;
    remove_eligible_files(tx)
}

/// Remove the files in `temp.prune_eligible` and everything that only they needed. Returns the
/// files and the number of articles.
pub(super) fn remove_eligible_files(
    tx: &Connection,
) -> Result<(Vec<FileId>, usize), ContractError> {
    create_step_tables(tx)?;
    tx.execute_batch(
        "INSERT INTO removal_files(file_id,shared) SELECT file_id,0 FROM temp.prune_eligible;
         INSERT INTO removal_sets SELECT DISTINCT set_id FROM removal_files CROSS JOIN set_members USING(file_id);",
    )
    .map_err(persistence)?;
    let (ids, applied) = remove_staged_files(tx)?;
    if !ids.is_empty() {
        bump_catalog_revision(tx)?;
    }
    if applied.policies > 0 {
        bump_policy_generation(tx)?;
    }
    reset_removal_tables(tx)?;
    Ok((ids, applied.articles))
}

fn staged_copies(db: &Connection) -> Result<Vec<LocalCopyRow>, ContractError> {
    db.prepare("SELECT c.* FROM removal_files CROSS JOIN local_copies c USING(file_id) ORDER BY local_copy_id")
        .and_then(|mut s| s.query_map([], LocalCopyRow::from_row)?.collect())
        .map_err(persistence)
}

struct RemovalBatch {
    applied: AppliedRemoval,
    successful_paths: Vec<String>,
    failed_paths: Vec<String>,
    deleted_file_ids: Vec<FileId>,
}

// Preflight the full mutation for deferred constraints before unlink. Commit
// only successful candidates, retaining the group for retry on partial deletion.
fn remove_batch<'a>(
    db: &'a Connection,
    tx: Transaction<'a>,
    group: Option<GroupId>,
    release_copies: bool,
    unlink_copies: bool,
    remove_paths: impl FnOnce(&[LocalCopyRow]) -> Result<Vec<i64>, ContractError>,
) -> Result<(Transaction<'a>, RemovalBatch), ContractError> {
    let copies = staged_copies(&tx)?;
    if !copies.is_empty() && !release_copies {
        return Err(ContractError::ExternalFileConflict(
            "deleting these files requires deleting their local copy records".into(),
        ));
    }
    if !copies.is_empty() {
        tx.execute_batch("SAVEPOINT removal_preflight")
            .map_err(persistence)?;
        apply_removal(&tx, group, false)?;
        crate::policies::check_before_unlink(&tx)?;
        tx.execute_batch("ROLLBACK TO removal_preflight; RELEASE removal_preflight")
            .map_err(persistence)?;
    }
    // Keep the catalog mutex across both transactions. The first commit makes
    // every physical unlink recoverable. Metadata-only removal has no disk intent.
    let journaled = unlink_copies && !copies.is_empty();
    let tx = if journaled {
        crate::policies::record_pending_deletions(&tx, &copies)?;
        tx.commit().map_err(persistence)?;
        Transaction::new_unchecked(db, TransactionBehavior::Immediate).map_err(persistence)?
    } else {
        tx
    };
    let result = remove_paths(&copies);
    if journaled {
        for copy in &copies {
            crate::policies::clear_pending_deletion(&tx, &copy.managed_rel_path)?;
        }
    }
    let failures: std::collections::BTreeSet<_> = match result {
        Ok(failed) => failed.into_iter().collect(),
        Err(err) => {
            if journaled {
                tx.commit().map_err(persistence)?;
            }
            return Err(err);
        }
    };
    let mut successful_paths = Vec::new();
    let mut failed_paths = Vec::new();
    for copy in copies {
        if failures.contains(&copy.local_copy_id) {
            tx.execute(
                "DELETE FROM removal_files WHERE file_id=?",
                [copy.file_id.get()],
            )
            .map_err(persistence)?;
            failed_paths.push(copy.managed_rel_path);
        } else {
            if !failures.is_empty() {
                // Another copy of the same file may have failed.
                tx.execute(
                    "DELETE FROM local_copies WHERE local_copy_id=?",
                    [copy.local_copy_id],
                )
                .map_err(persistence)?;
            }
            successful_paths.push(copy.managed_rel_path);
        }
    }
    let applied = apply_removal(
        &tx,
        if failed_paths.is_empty() { group } else { None },
        false,
    )?;
    let deleted_file_ids = values::<i64>(
        &tx,
        "SELECT file_id FROM removal_files ORDER BY file_id",
        [],
    )?
    .into_iter()
    .map(FileId)
    .collect();
    Ok((
        tx,
        RemovalBatch {
            applied,
            successful_paths,
            failed_paths,
            deleted_file_ids,
        },
    ))
}

impl SqliteCatalog {
    pub fn group_removal_scope(
        &self,
        id: GroupId,
    ) -> Result<(String, Vec<EpochId>, Vec<FileId>), ContractError> {
        let mut h = self.lock()?;
        let tx = h.conn.transaction().map_err(persistence)?;
        Ok((
            name(&tx, id)?,
            values::<i64>(
                &tx,
                "SELECT epoch_id FROM numbering_epochs WHERE group_id=? ORDER BY epoch_id",
                [id.get()],
            )?
            .into_iter()
            .map(EpochId)
            .collect(),
            values::<i64>(
                &tx,
                &format!("{GROUP_FILES} ORDER BY seg.file_id"),
                [id.get()],
            )?
            .into_iter()
            .map(FileId)
            .collect(),
        ))
    }
    pub fn group_epochs(&self, id: GroupId) -> Result<(String, Vec<EpochId>), ContractError> {
        self.with_reader(|db| {
            let epochs = values::<i64>(
                db,
                "SELECT epoch_id FROM numbering_epochs WHERE group_id=? ORDER BY epoch_id",
                [id.get()],
            )?;
            Ok((name(db, id)?, epochs.into_iter().map(EpochId).collect()))
        })
    }

    /// The files that the lists show in a newsgroup.
    pub fn group_file_count(&self, id: GroupId) -> Result<u64, ContractError> {
        self.with_reader(|db| {
            db.query_row(
                "SELECT coalesce(sum(file_count),0) FROM group_file_counts WHERE group_id=?",
                [id.get()],
                |r| r.get::<_, i64>(0).map(|files| files.max(0) as u64),
            )
            .map_err(persistence)
        })
    }

    pub fn has_newsgroup(&self, id: GroupId) -> Result<bool, ContractError> {
        self.with_reader(|db| {
            db.query_row(
                "SELECT EXISTS(SELECT 1 FROM newsgroups WHERE group_id=?)",
                [id.get()],
                |r| r.get(0),
            )
            .map_err(persistence)
        })
    }

    pub fn file_is_in_group(&self, file: FileId, id: GroupId) -> Result<bool, ContractError> {
        self.with_reader(|db| {
            db.query_row(
                "SELECT EXISTS(SELECT 1 FROM file_groups WHERE file_id=? AND group_id=?)",
                [file.get(), id.get()],
                |r| r.get(0),
            )
            .map_err(persistence)
        })
    }

    pub fn plan_group_removal(&self, id: GroupId) -> Result<GroupRemovalPlan, ContractError> {
        // Minutes in a huge newsgroup, so this must not hold up the writer.
        let mut db = self.open_counting_connection()?;
        let tx = db.transaction().map_err(persistence)?;
        candidates(&tx, id)
    }
    /// Whether removing the group in one transaction would hold up every other write for long.
    pub fn group_removal_needs_steps(&self, id: GroupId) -> Result<bool, ContractError> {
        self.with_reader(|db| {
            db.query_row(
                "SELECT count(*) > ?2 FROM (SELECT 1 FROM numbering_epochs CROSS JOIN article_locations USING(epoch_id)
                 WHERE group_id=?1 LIMIT ?2+1)",
                [id.get(), STEP_REMOVAL_ARTICLES],
                |r| r.get(0),
            )
            .map_err(persistence)
        })
    }

    /// Stop collecting a group that is about to be removed, and take it out of the lists of
    /// followed ones. Returns the cancelled crawls.
    pub fn begin_group_removal(
        &self,
        id: GroupId,
    ) -> Result<Vec<bindiggity_contracts::JobId>, ContractError> {
        let mut h = self.lock()?;
        let tx = h
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        reset_removal_tables(&tx)?;
        tx.execute_batch("CREATE TEMP TABLE removal_files(file_id INTEGER PRIMARY KEY)")
            .map_err(persistence)?;
        let crawls = group_crawls(&tx, id)?;
        let cancelled = cancel_removal_jobs(&tx, &crawls)?;
        tx.execute(
            "UPDATE newsgroups SET followed=0 WHERE group_id=?",
            [id.get()],
        )
        .map_err(persistence)?;
        reset_removal_tables(&tx)?;
        bump_catalog_revision(&tx)?;
        tx.commit().map_err(persistence)?;
        Ok(cancelled)
    }

    /// Remove the ordinary files among the next `limit` articles of a group, in one short
    /// transaction. Files that are shared with another group or protected stay, whatever the
    /// user chose, for `execute_group_removal` to decide on at the end. Returns `None` after
    /// the last article. Stopping between steps leaves a valid, smaller group.
    pub fn remove_group_step(
        &self,
        id: GroupId,
        cursor: GroupRemovalCursor,
        limit: u32,
    ) -> Result<Option<GroupRemovalStep>, ContractError> {
        let mut h = self.lock_after_others()?;
        let tx = h
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        create_step_tables(&tx)?;
        let mut next = None;
        for epoch in values::<i64>(
            &tx,
            "SELECT epoch_id FROM numbering_epochs WHERE group_id=?1 AND epoch_id>=?2 ORDER BY epoch_id",
            [id.get(), cursor.epoch_id],
        )? {
            let after = if epoch == cursor.epoch_id {
                cursor.article_number
            } else {
                0
            };
            let last: Option<i64> = tx
                .query_row(
                    "SELECT max(article_number) FROM (SELECT article_number FROM article_locations
                     WHERE epoch_id=?1 AND article_number>?2 ORDER BY article_number LIMIT ?3)",
                    [epoch, after, i64::from(limit.max(1))],
                    |r| r.get(0),
                )
                .map_err(persistence)?;
            if let Some(last) = last {
                tx.execute(
                    "INSERT INTO removal_locations SELECT location_id,article_id FROM article_locations
                     WHERE epoch_id=?1 AND article_number>?2 AND article_number<=?3",
                    [epoch, after, last],
                )
                .map_err(persistence)?;
                next = Some(GroupRemovalCursor {
                    epoch_id: epoch,
                    article_number: last,
                });
                break;
            }
        }
        let Some(next) = next else {
            return Ok(None);
        };
        tx.execute(
            &format!(
                "INSERT INTO removal_files(file_id,shared) SELECT c.file_id,{OTHER_GROUP} FROM
                 (SELECT DISTINCT seg.file_id FROM removal_locations CROSS JOIN file_segments seg USING(article_id)) c"
            ),
            [id.get()],
        )
        .map_err(persistence)?;
        mark_protected(&tx)?;
        tx.execute(
            "DELETE FROM removal_files WHERE shared OR protected OR downloaded",
            [],
        )
        .map_err(persistence)?;
        let (deleted_file_ids, applied) = remove_staged_files(&tx)?;
        bump_catalog_revision(&tx)?;
        if applied.policies > 0 {
            bump_policy_generation(&tx)?;
        }
        let cancelled_jobs = cancel_removal_jobs(&tx, &[])?;
        reset_removal_tables(&tx)?;
        tx.commit().map_err(persistence)?;
        Ok(Some(GroupRemovalStep {
            next,
            deleted_file_ids,
            deleted_articles: applied.articles,
            deleted_sets: applied.sets,
            cancelled_jobs,
        }))
    }

    pub fn execute_group_removal(
        &self,
        id: GroupId,
        override_protections: bool,
        delete_local_copies_rows: bool,
    ) -> Result<GroupRemovalDbOutcome, ContractError> {
        self.remove_group_batch(
            id,
            override_protections,
            delete_local_copies_rows,
            false,
            |_| Ok(Vec::new()),
        )
    }
    pub fn execute_group_removal_checked(
        &self,
        id: GroupId,
        override_protections: bool,
        delete_local_copies_rows: bool,
        remove_paths: impl FnOnce(&[LocalCopyRow]) -> Result<Vec<i64>, ContractError>,
    ) -> Result<GroupRemovalDbOutcome, ContractError> {
        self.remove_group_batch(
            id,
            override_protections,
            delete_local_copies_rows,
            true,
            remove_paths,
        )
    }
    fn remove_group_batch(
        &self,
        id: GroupId,
        override_protections: bool,
        delete_local_copies_rows: bool,
        unlink_copies: bool,
        remove_paths: impl FnOnce(&[LocalCopyRow]) -> Result<Vec<i64>, ContractError>,
    ) -> Result<GroupRemovalDbOutcome, ContractError> {
        let h = self.lock()?;
        let tx = Transaction::new_unchecked(&h.conn, TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let plan = candidates(&tx, id)?;
        tx.execute(
            // A download is no other protection: who has it deleted wants its file gone too.
            "DELETE FROM removal_files WHERE shared OR (protected AND NOT ?1)
                OR (downloaded AND NOT ?1 AND NOT ?2)",
            [override_protections, delete_local_copies_rows],
        )
        .map_err(persistence)?;
        // Snapshot the affected crawls while the group's epochs still exist.
        let crawls = group_crawls(&tx, id)?;
        let (tx, batch) = remove_batch(
            &h.conn,
            tx,
            Some(id),
            delete_local_copies_rows,
            unlink_copies,
            remove_paths,
        )?;
        let AppliedRemoval {
            files: deleted_files,
            sets: deleted_sets,
            articles: deleted_articles,
            policies,
        } = batch.applied;
        let complete = batch.failed_paths.is_empty();
        tx.execute_batch("DROP TABLE removal_targets; DROP TABLE removal_sets; DROP TABLE removal_locations; DROP TABLE removal_articles;").map_err(persistence)?;
        if complete || deleted_files > 0 || !batch.successful_paths.is_empty() {
            bump_catalog_revision(&tx)?;
        }
        if policies > 0 {
            bump_policy_generation(&tx)?;
        }
        let meta = publication(&tx).map_err(persistence)?;
        let cancelled_jobs = cancel_removal_jobs(&tx, if complete { &crawls } else { &[] })?;
        tx.execute("DROP TABLE removal_files", [])
            .map_err(persistence)?;
        tx.commit().map_err(persistence)?;
        Ok(GroupRemovalDbOutcome {
            cancelled_jobs,
            group_id: id,
            group_name: plan.group_name,
            deleted_files,
            shared_files_preserved: plan.shared_files_preserved,
            deleted_articles,
            deleted_sets,
            deleted_file_ids: batch.deleted_file_ids,
            deleted_local_paths: batch.successful_paths,
            failed_local_paths: batch.failed_paths,
            meta,
        })
    }
}

#[derive(Debug, serde::Deserialize, Serialize)]
pub struct CategoryDeleteRequest {
    pub scope: bindiggity_contracts::QueryScope,
    pub content_type: Option<bindiggity_contracts::ContentType>,
    #[serde(deserialize_with = "crate::policies::deserialize_category_predicates")]
    pub predicates: Vec<bindiggity_contracts::MemberExpr>,
    pub delete_local_copies: Option<bool>,
    pub include_protected: Option<bool>,
    pub confirmed: Option<bool>,
    /// Only files in these groups, one inside the other. No predicate is needed then. A
    /// predicate cannot name some groups, such as a set or a subject pattern.
    #[serde(default)]
    pub within: Vec<super::threaded::ThreadPathSegment>,
    #[serde(default)]
    pub search_phrase: Option<String>,
    /// Ages and days in `within` depend on these.
    #[serde(default)]
    pub evaluated_at_utc_secs: i64,
    #[serde(default)]
    pub timezone_offset_secs: i32,
    /// Blocks everything that matches one of these, also files that arrive later.
    #[serde(
        default,
        deserialize_with = "crate::policies::deserialize_category_predicates"
    )]
    pub block_predicates: Vec<bindiggity_contracts::MemberExpr>,
}

#[derive(Debug, Serialize)]
pub struct CategoryDeletePlan {
    pub matching_files: u64,
    pub eligible_files: u64,
    pub skipped_protected_files: u64,
    pub local_copies_count: u64,
    pub local_copies_bytes: u64,
    pub affected_sets: u64,
}

/// The files that a deletion is about, as they were when it began. Files that arrive later are
/// not among them.
#[derive(Debug)]
pub struct CategoryFiles {
    pub file_ids: Vec<FileId>,
    pub skipped_protected_files: u64,
}

/// What one step of a deletion takes.
#[derive(Debug)]
pub struct CategoryDeleteBatch {
    /// How many of the files that were given, from the first on.
    pub files: usize,
    /// Their downloads, whose content has to be checked before the step.
    pub copies: Vec<LocalCopyRow>,
}

#[derive(Debug, Serialize)]
pub struct CategoryDeleteOutcome {
    pub deleted_files: usize,
    pub failed_local_paths: Vec<String>,
    pub deleted_articles: usize,
    pub deleted_sets: usize,
    pub skipped_protected_files: u64,
    pub block_rule_ids: Vec<bindiggity_contracts::PolicyRuleId>,
    pub meta: QueryPublicationMeta,
    #[serde(skip)]
    pub deleted_file_ids: Vec<FileId>,
    #[serde(skip)]
    pub cancelled_jobs: Vec<bindiggity_contracts::JobId>,
    /// How long it kept everyone else from writing.
    #[serde(skip)]
    pub took: std::time::Duration,
}

/// A deletion that has begun, so that it can go on after the application was closed.
#[derive(Debug, serde::Deserialize, Serialize)]
pub struct UnfinishedDeletion {
    pub request: CategoryDeleteRequest,
    /// The newest file there was when it began. Later ones stay.
    pub up_to: FileId,
    /// What the page calls it.
    #[serde(default)]
    pub label: Option<String>,
}

/// Belongs to the files of this catalog, so settings backups leave it out.
pub(crate) const DELETIONS_KEY: &str = "unfinished_deletions";
type Deletions = std::collections::BTreeMap<String, UnfinishedDeletion>;

/// Stages the files of a request, up to a file ID.
fn stage_category(
    tx: &Connection,
    req: &CategoryDeleteRequest,
    up_to: FileId,
) -> Result<(), ContractError> {
    super::threaded::check_path(&req.within)?;
    let selector = match req.predicates[..] {
        [] if !req.within.is_empty() => None,
        _ => Some(crate::policies::category_union(&req.predicates)?),
    };
    let (mut population, source) = super::browse::PopulationSpec {
        scope: req.scope.clone(),
        content_type: req.content_type,
        selector,
        hide_known_incomplete: false,
        search_phrase: req.search_phrase.clone(),
        rules: Vec::new(),
        now: req.evaluated_at_utc_secs,
        offset: req.timezone_offset_secs,
        mode: crate::query::PopulationMode::CategoryDelete,
        path: super::threaded::narrowing(&req.within),
    }
    .cheapest(tx)?;
    create_step_tables(tx)?;
    population
        .args
        .push(rusqlite::types::Value::Integer(up_to.get()));
    tx.execute(
        &format!(
            "{} INSERT INTO removal_files(file_id,shared) SELECT file_id,0 FROM {source} WHERE file_id<=?{}",
            population.sql,
            population.args.len()
        ),
        rusqlite::params_from_iter(&population.args),
    )
    .map(drop)
    .map_err(persistence)
}

/// Takes the staged files that stay off the list. It looks up each file, so that a step with
/// few files is quick in a catalog of any size.
fn drop_kept(tx: &Connection, req: &CategoryDeleteRequest) -> Result<(), ContractError> {
    if req.delete_local_copies != Some(true) {
        tx.execute(
            "DELETE FROM removal_files WHERE EXISTS (SELECT 1 FROM local_copies c WHERE c.file_id=removal_files.file_id)",
            [],
        )
        .map_err(persistence)?;
    }
    if req.include_protected == Some(true) {
        return Ok(());
    }
    tx.execute_batch("DELETE FROM removal_files WHERE
            EXISTS(SELECT 1 FROM bookmarks b WHERE b.target_kind='file' AND b.target_id=removal_files.file_id)
            OR EXISTS(SELECT 1 FROM set_members m CROSS JOIN sets s USING(set_id) WHERE m.file_id=removal_files.file_id
                AND (m.origin='user_confirmed' OR s.user_confirmed OR s.membership_locked OR s.sequence_locked
                OR EXISTS(SELECT 1 FROM bookmarks b WHERE b.target_kind='set' AND b.target_id=s.set_id)))
            OR file_id IN (SELECT file_id FROM filesystem_operations WHERE file_id IS NOT NULL
                AND (state='publishing' OR (state='staging' AND op_id NOT IN (SELECT op_id FROM download_partials))))
            OR file_id IN (SELECT i.file_id FROM catalog_meta c CROSS JOIN selection_manifests m
                ON c.id=1 AND c.catalog_revision=m.catalog_revision AND c.policy_generation=m.policy_generation
                CROSS JOIN selection_manifest_items i USING(manifest_id) WHERE i.file_id IS NOT NULL)").map_err(persistence)?;
    if count(
        tx,
        "SELECT EXISTS(SELECT 1 FROM policy_rules WHERE enabled AND axis='protect')",
    )? == 0
    {
        return Ok(());
    }
    let asker = super::Asker::current();
    for id in values::<i64>(tx, "SELECT file_id FROM removal_files", [])? {
        super::Asker::check(asker.as_ref())?;
        if evaluate_permissions(tx, FileId(id))?.protected {
            tx.prepare_cached("DELETE FROM removal_files WHERE file_id=?")
                .and_then(|mut stmt| stmt.execute([id]))
                .map_err(persistence)?;
        }
    }
    Ok(())
}

impl SqliteCatalog {
    /// Counts what a deletion would remove. It writes nothing and keeps nobody waiting, and ends
    /// early when its asker leaves.
    pub fn plan_category_delete(
        &self,
        req: &CategoryDeleteRequest,
    ) -> Result<CategoryDeletePlan, ContractError> {
        let mut db = self.open_counting_connection()?;
        let tx = db.transaction().map_err(persistence)?;
        stage_category(&tx, req, FileId(i64::MAX))?;
        let matching_files = count(&tx, "SELECT count(*) FROM removal_files")?;
        let (copies, bytes): (i64, i64) = tx
            .query_row(
                "SELECT count(*),coalesce(sum(byte_size),0) FROM local_copies CROSS JOIN removal_files USING(file_id)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(persistence)?;
        drop_kept(&tx, req)?;
        let eligible_files = count(&tx, "SELECT count(*) FROM removal_files")?;
        Ok(CategoryDeletePlan {
            matching_files,
            eligible_files,
            skipped_protected_files: matching_files - eligible_files,
            local_copies_count: copies as u64,
            local_copies_bytes: bytes as u64,
            affected_sets: count(
                &tx,
                "SELECT count(DISTINCT set_id) FROM removal_files CROSS JOIN set_members USING(file_id)",
            )?,
        })
    }

    /// Finds the files that a deletion is about. It ends early when its asker leaves.
    pub fn category_files(
        &self,
        req: &CategoryDeleteRequest,
        up_to: FileId,
    ) -> Result<CategoryFiles, ContractError> {
        if req.confirmed != Some(true) {
            return Err(ContractError::InvalidQuery("confirmation required".into()));
        }
        let mut db = self.open_counting_connection()?;
        let tx = db.transaction().map_err(persistence)?;
        stage_category(&tx, req, up_to)?;
        let matching = count(&tx, "SELECT count(*) FROM removal_files")?;
        drop_kept(&tx, req)?;
        let file_ids: Vec<_> = values::<i64>(
            &tx,
            "SELECT file_id FROM removal_files ORDER BY file_id",
            [],
        )?
        .into_iter()
        .map(FileId)
        .collect();
        Ok(CategoryFiles {
            skipped_protected_files: matching - file_ids.len() as u64,
            file_ids,
        })
    }

    /// How many of the files the next step can take without making others wait for long. This
    /// also reads what the step needs from the disk while everyone else can still write.
    pub fn category_delete_batch(
        &self,
        files: &[FileId],
        delete_local_copies: bool,
        limit: StepLimit,
    ) -> Result<CategoryDeleteBatch, ContractError> {
        const MOST_COPIES: usize = 50;
        const MOST_COPY_BYTES: u64 = 1 << 30;
        self.with_reader(|db| {
            let mut segments = db
                .prepare_cached(
                    "SELECT count(*), count(l.location_id) FROM file_segments s
                     LEFT JOIN article_locations l ON l.article_id=s.article_id WHERE s.file_id=?",
                )
                .map_err(persistence)?;
            let mut downloads = db
                .prepare_cached("SELECT * FROM local_copies WHERE file_id=? ORDER BY local_copy_id")
                .map_err(persistence)?;
            let (mut batch, mut articles, mut bytes) = (
                CategoryDeleteBatch {
                    files: 0,
                    copies: Vec::new(),
                },
                0,
                0,
            );
            for file in files.iter().take(limit.files.max(1)) {
                articles += segments
                    .query_row([file.get()], |r| r.get::<_, i64>(0))
                    .map_err(persistence)?;
                if delete_local_copies {
                    let copies = downloads
                        .query_map([file.get()], LocalCopyRow::from_row)
                        .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
                        .map_err(persistence)?;
                    bytes += copies.iter().map(|copy| copy.byte_size).sum::<u64>();
                    batch.copies.extend(copies);
                }
                batch.files += 1;
                if articles >= limit.articles
                    || batch.copies.len() >= MOST_COPIES
                    || bytes >= MOST_COPY_BYTES
                {
                    break;
                }
            }
            Ok(batch)
        })
    }

    /// Adds the block rules of a deletion, before its files go.
    pub fn block_with_deletion(
        &self,
        req: &CategoryDeleteRequest,
    ) -> Result<Vec<bindiggity_contracts::PolicyRuleId>, ContractError> {
        if req.block_predicates.is_empty() {
            return Ok(Vec::new());
        }
        let mut h = self.lock()?;
        let tx = h
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let rules = crate::policies::add_block_rules(&tx, &req.block_predicates)?;
        if !rules.is_empty() {
            bump_policy_generation(&tx)?;
        }
        tx.commit().map_err(persistence)?;
        Ok(rules)
    }

    /// Deletes one batch of files in a transaction of its own. Each file is checked again: one
    /// that was protected or downloaded since the start stays. Stopping between batches leaves a
    /// valid catalog.
    pub fn delete_category_files(
        &self,
        req: &CategoryDeleteRequest,
        files: &[FileId],
        remove_paths: impl FnOnce(&[LocalCopyRow]) -> Result<Vec<i64>, ContractError>,
    ) -> Result<CategoryDeleteOutcome, ContractError> {
        let h = self.lock_after_others()?;
        let started = std::time::Instant::now();
        let tx = Transaction::new_unchecked(&h.conn, TransactionBehavior::Immediate)
            .map_err(persistence)?;
        create_step_tables(&tx)?;
        {
            let mut stage = tx
                .prepare_cached(
                    "INSERT INTO removal_files(file_id,shared) SELECT file_id,0 FROM files WHERE file_id=?",
                )
                .map_err(persistence)?;
            for file in files {
                stage.execute([file.get()]).map_err(persistence)?;
            }
        }
        let found = count(&tx, "SELECT count(*) FROM removal_files")?;
        drop_kept(&tx, req)?;
        let skipped_protected_files = found - count(&tx, "SELECT count(*) FROM removal_files")?;
        tx.execute_batch(
            "INSERT INTO removal_sets SELECT DISTINCT set_id FROM removal_files CROSS JOIN set_members USING(file_id);
             INSERT INTO removal_articles SELECT DISTINCT seg.article_id FROM removal_files CROSS JOIN file_segments seg USING(file_id)
             WHERE NOT EXISTS(SELECT 1 FROM article_locations l WHERE l.article_id=seg.article_id);",
        )
        .map_err(persistence)?;
        let (tx, batch) = remove_batch(
            &h.conn,
            tx,
            None,
            req.delete_local_copies == Some(true),
            true,
            remove_paths,
        )?;
        if batch.applied.files > 0 || !batch.successful_paths.is_empty() {
            bump_catalog_revision(&tx)?;
        }
        if batch.applied.policies > 0 {
            bump_policy_generation(&tx)?;
        }
        let meta = publication(&tx).map_err(persistence)?;
        let cancelled_jobs = cancel_removal_jobs(&tx, &[])?;
        reset_removal_tables(&tx)?;
        tx.commit().map_err(persistence)?;
        Ok(CategoryDeleteOutcome {
            meta,
            took: started.elapsed(),
            deleted_files: batch.applied.files,
            deleted_articles: batch.applied.articles,
            deleted_sets: batch.applied.sets,
            deleted_file_ids: batch.deleted_file_ids,
            block_rule_ids: Vec::new(),
            failed_local_paths: batch.failed_paths,
            cancelled_jobs,
            skipped_protected_files,
        })
    }

    /// The ID of the newest file, for a deletion that begins now.
    pub fn newest_file(&self) -> Result<FileId, ContractError> {
        self.with_reader(|db| {
            db.query_row("SELECT coalesce(max(file_id),0) FROM files", [], |r| {
                r.get(0)
            })
            .map(FileId)
            .map_err(persistence)
        })
    }

    pub fn unfinished_deletions(&self) -> Result<Deletions, ContractError> {
        let all = self.with_reader(read_deletions)?;
        serde_json::from_value(all.into()).map_err(persistence)
    }

    /// Notes that a deletion began, or with `None` that it is over.
    pub fn note_deletion(
        &self,
        key: &str,
        deletion: Option<&UnfinishedDeletion>,
    ) -> Result<(), ContractError> {
        let mut h = self.lock()?;
        let tx = h
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let mut all = read_deletions(&tx)?;
        match deletion {
            Some(deletion) => all.insert(
                key.to_owned(),
                serde_json::to_value(deletion).map_err(persistence)?,
            ),
            None => all.remove(key),
        };
        let json = serde_json::to_string(&all).map_err(persistence)?;
        crate::settings::write(&tx, DELETIONS_KEY, &json)?;
        tx.commit().map_err(persistence)
    }

    /// The downloads of files that no other newsgroup has.
    pub fn group_copies(&self, id: GroupId) -> Result<Vec<LocalCopyRow>, ContractError> {
        self.with_reader(|db| {
            db.prepare(&format!(
                "SELECT c.* FROM local_copies c WHERE NOT {OTHER_GROUP} AND EXISTS (
                    SELECT 1 FROM file_segments seg JOIN article_locations l USING(article_id)
                    JOIN numbering_epochs e USING(epoch_id) WHERE seg.file_id=c.file_id AND e.group_id=?1)"
            ))
            .and_then(|mut s| s.query_map([id.get()], LocalCopyRow::from_row)?.collect())
            .map_err(persistence)
        })
    }
}

fn read_deletions(
    db: &Connection,
) -> Result<serde_json::Map<String, serde_json::Value>, ContractError> {
    db.query_row(
        "SELECT effective_value_json FROM settings WHERE key=?1",
        [DELETIONS_KEY],
        |r| r.get::<_, String>(0),
    )
    .optional()
    .map_err(persistence)?
    .map_or_else(
        || Ok(Default::default()),
        |json| serde_json::from_str(&json).map_err(persistence),
    )
}

#[cfg(test)]
impl SqliteCatalog {
    /// A whole deletion in one step.
    pub(crate) fn execute_category_delete(
        &self,
        req: &CategoryDeleteRequest,
        remove_paths: impl FnOnce(&[LocalCopyRow]) -> Result<Vec<i64>, ContractError>,
    ) -> Result<CategoryDeleteOutcome, ContractError> {
        let files = self.category_files(req, self.newest_file()?)?;
        let block_rule_ids = self.block_with_deletion(req)?;
        let mut outcome = self.delete_category_files(req, &files.file_ids, remove_paths)?;
        outcome.block_rule_ids = block_rule_ids;
        outcome.skipped_protected_files += files.skipped_protected_files;
        Ok(outcome)
    }
}
