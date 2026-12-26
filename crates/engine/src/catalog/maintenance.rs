//! Phase 5 workflow CRUD (saved searches, bookmarks, virtual scopes), provider contribution
//! statistics, reference-safe pruning (`SRL-024`, `SRL-025`) and routine SQLite maintenance.

use super::SqliteCatalog;
use super::group_removal::remove_eligible_files;
use super::read::content_type_name;
use super::repository::{persistence, publication};
use bindiggity_contracts::{
    ContractError, GroupId, ProviderEndpointId, QueryAst, QueryPublicationMeta,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedSearchRow {
    pub search_id: i64,
    pub name: String,
    pub query_ast_json: String,
    pub presentation: String,
    pub thread_config_json: Option<String>,
    pub created_at_utc: i64,
    pub updated_at_utc: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookmarkRow {
    pub bookmark_id: i64,
    pub target_kind: String,
    pub target_id: i64,
    pub label: String,
    pub note: Option<String>,
    pub created_at_utc: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VirtualScopeRow {
    pub scope_id: i64,
    pub name: String,
    pub query_ast_json: String,
    pub last_reviewed_revision: i64,
    pub new_since_reviewed_count: i64,
    pub created_at_utc: i64,
    pub updated_at_utc: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderContributionRow {
    pub endpoint_id: ProviderEndpointId,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub role: String,
    pub max_connections: u32,
    pub epoch_count: i64,
    pub location_count: i64,
    pub unscanned_or_partial_ranges: i64,
    pub unresolved_ranges: i64,
    pub pruned_ranges: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrunePlan {
    pub eligible_files: usize,
    pub eligible_articles: usize,
    pub affected_ranges: usize,
    pub skipped_protected_files: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PruneOutcome {
    pub deleted_files: usize,
    pub deleted_articles: usize,
    pub pruned_ranges: usize,
    pub meta: QueryPublicationMeta,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaintenanceOutcome {
    pub wal_busy: bool,
    pub wal_frames: i64,
    pub checkpointed_frames: i64,
    pub optimized: bool,
}

const MAX_NAME_CHARS: usize = 200;
const MAX_NOTE_CHARS: usize = 4000;

pub(crate) fn parse_query_ast(json: &str) -> Result<QueryAst, ContractError> {
    serde_json::from_str::<QueryAst>(json).map_err(|e| ContractError::InvalidQuery(e.to_string()))
}

fn validate_text(field: &str, value: &str, max_chars: usize) -> Result<(), ContractError> {
    if value.trim().is_empty() || value.chars().count() > max_chars {
        return Err(persistence(format!(
            "{field} must be non-empty and at most {max_chars} characters"
        )));
    }
    Ok(())
}

fn saved_search_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<SavedSearchRow> {
    Ok(SavedSearchRow {
        search_id: r.get(0)?,
        name: r.get(1)?,
        query_ast_json: r.get(2)?,
        presentation: r.get(3)?,
        thread_config_json: r.get(6)?,
        created_at_utc: r.get(4)?,
        updated_at_utc: r.get(5)?,
    })
}

/// How many rows of an index an analysis looks at for one table, about.
const ANALYZED_ROWS: u32 = 400;
/// Larger tables are not analyzed, because SQLite counts every entry of their indexes for that.
const MOST_COUNTED: i64 = if cfg!(test) { 1_500 } else { 200_000 };
/// An index with fewer different values than this gets more rows for each when its table grows,
/// such as one for newsgroups. Others get more values.
const FEW_VALUES: i64 = 1_000;

/// The number of rows, or `most` if there are more.
fn count_up_to(conn: &Connection, table: &str, most: i64) -> rusqlite::Result<i64> {
    let rows = format!("SELECT count(*) FROM (SELECT 1 FROM \"{table}\" LIMIT ?1)");
    conn.query_row(&rows, [most], |row| row.get(0))
}

/// Statistics of a large table for its present size. Reads a handful of pages.
fn adapt_statistics(conn: &mut Connection, table: &str) -> rusqlite::Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let known: Vec<(i64, String)> = tx
        .prepare("SELECT rowid,stat FROM sqlite_stat1 WHERE tbl=?1")?
        .query_map([table], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let has_rowids: bool = tx.query_row(
        "SELECT NOT wr FROM pragma_table_list WHERE schema='main' AND name=?1",
        [table],
        |row| row.get(0),
    )?;
    // Close enough, although some rows were removed.
    let last_row: Option<i64> = has_rowids
        .then(|| {
            let last_row = format!("SELECT max(rowid) FROM \"{table}\"");
            tx.query_row(&last_row, [], |row| row.get(0))
        })
        .transpose()?;
    for (id, stat) in known {
        let mut words = stat.split(' ');
        let Some(before) = words.next().and_then(|n| n.parse::<i64>().ok()) else {
            continue;
        };
        let before = before.max(1);
        let now = match last_row {
            Some(last) => last,
            // Its size has changed at least tenfold, or it would not be here.
            None => match count_up_to(&tx, table, before / 10 + 1)? {
                all if all <= before / 10 => all,
                _ => before.saturating_mul(10),
            },
        };
        let mut adapted = now.to_string();
        for word in words {
            // The numbers of rows with the same value are followed by words for special cases.
            let word = match word.parse::<i64>() {
                Ok(same) if same > 1 && before / same < FEW_VALUES => {
                    let same = i128::from(same) * i128::from(now) / i128::from(before);
                    same.max(1).to_string()
                }
                _ => word.to_owned(),
            };
            adapted.push(' ');
            adapted.push_str(&word);
        }
        tx.execute(
            "UPDATE sqlite_stat1 SET stat=?2 WHERE rowid=?1",
            params![id, adapted],
        )?;
    }
    let samples = "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='sqlite_stat4')";
    if tx.query_row(samples, [], |row| row.get(0))? {
        tx.execute("DELETE FROM sqlite_stat4 WHERE tbl=?1", [table])?;
    }
    // Only loads the statistics again.
    tx.execute_batch("ANALYZE sqlite_schema")?;
    tx.commit()
}

const SAVED_SEARCH_COLUMNS: &str =
    "search_id,name,query_ast_json,presentation,created_at_utc,updated_at_utc,thread_config_json";

fn bookmark_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<BookmarkRow> {
    Ok(BookmarkRow {
        bookmark_id: r.get(0)?,
        target_kind: r.get(1)?,
        target_id: r.get(2)?,
        label: r.get(3)?,
        note: r.get(4)?,
        created_at_utc: r.get(5)?,
    })
}

const BOOKMARK_COLUMNS: &str = "bookmark_id,target_kind,target_id,label,note,created_at_utc";

/// Distinct visible files of the scope's content type created after its last reviewed revision.
fn scope_new_count(
    conn: &Connection,
    ast: &QueryAst,
    last_reviewed_revision: i64,
) -> rusqlite::Result<i64> {
    conn.query_row(
        "SELECT count(DISTINCT f.file_id) FROM files f
         WHERE f.content_type=?1 AND f.created_revision>?2
           AND NOT EXISTS (
               SELECT 1 FROM policy_rules p
               WHERE p.enabled=1 AND p.axis IN ('hide','block')
                 AND p.target_kind='logical_file' AND p.target_id=f.file_id
           )",
        params![content_type_name(ast.content_type), last_reviewed_revision],
        |r| r.get(0),
    )
}

fn read_scope(conn: &Connection, scope_id: i64) -> Result<Option<VirtualScopeRow>, ContractError> {
    let row = conn
        .query_row(
            "SELECT scope_id,name,query_ast_json,last_reviewed_revision,created_at_utc,updated_at_utc
             FROM virtual_scopes WHERE scope_id=?1",
            [scope_id],
            |r| {
                Ok(VirtualScopeRow {
                    scope_id: r.get(0)?,
                    name: r.get(1)?,
                    query_ast_json: r.get(2)?,
                    last_reviewed_revision: r.get(3)?,
                    new_since_reviewed_count: 0,
                    created_at_utc: r.get(4)?,
                    updated_at_utc: r.get(5)?,
                })
            },
        )
        .optional()
        .map_err(persistence)?;
    row.map(|mut row| -> Result<VirtualScopeRow, ContractError> {
        let ast = parse_query_ast(&row.query_ast_json)?;
        row.new_since_reviewed_count =
            scope_new_count(conn, &ast, row.last_reviewed_revision).map_err(persistence)?;
        Ok(row)
    })
    .transpose()
}

/// Candidate files are restricted by age and group; `prune_eligible` then removes every file that is
/// still referenced by a local copy, a user-confirmed/locked/bookmarked set, a bookmark, an enabled
/// `protect` rule, a selection manifest, a filesystem intent, or an active retrieval/download job.
const PRUNE_SETUP_SQL: &str = "
    DROP TABLE IF EXISTS temp.prune_candidates;
    DROP TABLE IF EXISTS temp.prune_eligible;
    DROP TABLE IF EXISTS temp.prune_articles;
    DROP TABLE IF EXISTS temp.prune_ranges;
    CREATE TEMP TABLE prune_candidates(file_id INTEGER PRIMARY KEY);
    CREATE TEMP TABLE prune_eligible(file_id INTEGER PRIMARY KEY);
    CREATE TEMP TABLE prune_articles(article_id INTEGER PRIMARY KEY);
    CREATE TEMP TABLE prune_ranges(range_id INTEGER PRIMARY KEY);";

/// Files of the chosen age and newsgroup after a file ID.
const PRUNE_CANDIDATES_SQL: &str = "
    SELECT f.file_id FROM files f
    WHERE f.file_id>?3 AND (?1 IS NULL OR (f.post_date_utc IS NOT NULL AND f.post_date_utc < ?1))
      AND (?2 IS NULL OR EXISTS (
          SELECT 1 FROM file_segments s
          JOIN article_locations l ON l.article_id=s.article_id
          JOIN numbering_epochs e ON e.epoch_id=l.epoch_id
          WHERE s.file_id=f.file_id AND e.group_id=?2
      ))
    ORDER BY f.file_id LIMIT ?4";
/// Everything that is written waits for a step of a prune.
const PRUNE_STEP_FILES: i64 = 5_000;

pub(super) const PRUNE_ELIGIBLE_SQL: &str = "
    INSERT INTO temp.prune_eligible(file_id)
    SELECT c.file_id FROM temp.prune_candidates c
    WHERE NOT EXISTS (SELECT 1 FROM local_copies lc WHERE lc.file_id=c.file_id)
      AND NOT EXISTS (
          SELECT 1 FROM set_members m JOIN sets s ON s.set_id=m.set_id
          WHERE m.file_id=c.file_id
            AND (m.origin='user_confirmed' OR s.user_confirmed=1 OR s.membership_locked=1
                 OR EXISTS (SELECT 1 FROM bookmarks b WHERE b.target_kind='set' AND b.target_id=s.set_id))
      )
      AND NOT EXISTS (
          SELECT 1 FROM bookmarks b WHERE b.target_kind='file' AND b.target_id=c.file_id
      )
      AND NOT EXISTS (
          SELECT 1 FROM policy_rules p
          WHERE p.enabled=1 AND p.axis='protect' AND (
              p.target_kind='predicate'
              OR (p.target_kind='logical_file' AND p.target_id=c.file_id)
              OR (p.target_kind='membership' AND p.target_id IN
                  (SELECT membership_id FROM set_members WHERE file_id=c.file_id))
              OR (p.target_kind='real_set' AND p.target_id IN
                  (SELECT set_id FROM set_members WHERE file_id=c.file_id))
              OR (p.target_kind='source_observation' AND p.target_id IN
                  (SELECT l.location_id FROM file_segments s JOIN article_locations l ON l.article_id=s.article_id WHERE s.file_id=c.file_id))
          )
      )
      AND c.file_id NOT IN (SELECT file_id FROM selection_manifest_items)
      AND c.file_id NOT IN (SELECT file_id FROM filesystem_operations)
      AND 'dl:' || c.file_id NOT IN (
          SELECT dedupe_key FROM durable_jobs
          WHERE state IN ('queued','running','paused') AND kind IN ('file_retrieve','file_download')
            AND dedupe_key IS NOT NULL
      )
      AND CAST(c.file_id AS TEXT) NOT IN (
          SELECT CAST(json_extract(payload_json,'$.file_id') AS TEXT) FROM durable_jobs
          WHERE state IN ('queued','running','paused') AND kind IN ('file_retrieve','file_download')
            AND json_valid(payload_json) AND json_extract(payload_json,'$.file_id') IS NOT NULL
      )";

/// Articles whose every segment belongs to an eligible file; shared articles survive.
const PRUNE_ARTICLES_SQL: &str = "
    INSERT INTO temp.prune_articles(article_id)
    SELECT DISTINCT s.article_id FROM file_segments s
    WHERE s.file_id IN (SELECT file_id FROM temp.prune_eligible)
      AND NOT EXISTS (
          SELECT 1 FROM file_segments o
          WHERE o.article_id=s.article_id
            AND o.file_id NOT IN (SELECT file_id FROM temp.prune_eligible)
      )";

/// A range that is not read to its end stays as it is, or its missing posts would never be read.
/// It starts from the articles, because a catalog has many ranges with many posts each.
const PRUNE_RANGES_SQL: &str = "
    INSERT INTO temp.prune_ranges(range_id)
    SELECT DISTINCT r.range_id FROM (
        SELECT (SELECT CASE WHEN r.range_start<=l.article_number THEN r.range_id END FROM crawl_ranges r
                WHERE r.epoch_id=l.epoch_id AND r.range_end>=l.article_number
                ORDER BY r.range_end LIMIT 1) AS range_id
        FROM temp.prune_articles CROSS JOIN article_locations l USING(article_id)
    ) CROSS JOIN crawl_ranges r USING(range_id)
    WHERE r.state='processed'";

const PRUNE_TEARDOWN_SQL: &str = "
    DROP TABLE IF EXISTS temp.prune_candidates;
    DROP TABLE IF EXISTS temp.prune_eligible;
    DROP TABLE IF EXISTS temp.prune_articles;
    DROP TABLE IF EXISTS temp.prune_ranges;";

fn count_table(conn: &Connection, table: &str) -> rusqlite::Result<usize> {
    conn.query_row(&format!("SELECT count(*) FROM temp.{table}"), [], |r| {
        r.get::<_, i64>(0)
    })
    .map(|n| usize::try_from(n).unwrap_or(0))
}

/// Works out what goes with the staged candidates.
fn build_prune_sets(conn: &Connection) -> rusqlite::Result<PrunePlan> {
    conn.execute(PRUNE_ELIGIBLE_SQL, [])?;
    conn.execute(PRUNE_ARTICLES_SQL, [])?;
    conn.execute(PRUNE_RANGES_SQL, [])?;
    let candidates = count_table(conn, "prune_candidates")?;
    let eligible_files = count_table(conn, "prune_eligible")?;
    Ok(PrunePlan {
        eligible_files,
        eligible_articles: count_table(conn, "prune_articles")?,
        affected_ranges: count_table(conn, "prune_ranges")?,
        skipped_protected_files: candidates - eligible_files,
    })
}

impl SqliteCatalog {
    pub fn ui_preferences(&self) -> Result<serde_json::Value, ContractError> {
        let row: Option<String> = self
            .checkout_reader()?
            .query_row(
                "SELECT user_value_json FROM settings WHERE key='ui_preferences'",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(persistence)?
            .flatten();
        row.map(|v| serde_json::from_str(&v).map_err(persistence))
            .unwrap_or_else(|| Ok(serde_json::json!({})))
    }

    pub fn save_ui_preferences(&self, prefs: &serde_json::Value) -> Result<(), ContractError> {
        if !prefs.is_object() {
            return Err(ContractError::InvalidQuery(
                "UI preferences must be an object".into(),
            ));
        }
        self.lock()?.conn.execute("INSERT INTO settings(key,user_value_json,effective_value_json,updated_at_utc)
          VALUES('ui_preferences',?1,?1,unixepoch()) ON CONFLICT(key) DO UPDATE SET user_value_json=excluded.user_value_json,
          effective_value_json=excluded.effective_value_json,updated_at_utc=excluded.updated_at_utc",[prefs.to_string()]).map_err(persistence)?;
        Ok(())
    }

    pub fn quick_check(&self) -> Result<(), ContractError> {
        // Reads the whole catalog, so it runs beside the writer rather than in its place, and
        // ends early when its asker leaves.
        let result: String = self
            .open_counting_connection()?
            .query_row("PRAGMA quick_check", [], |r| r.get(0))
            .map_err(persistence)?;
        if result != "ok" {
            return Err(persistence(result));
        }
        Ok(())
    }

    pub fn list_saved_searches(&self) -> Result<Vec<SavedSearchRow>, ContractError> {
        let handle = self.checkout_reader()?;
        let mut stmt = handle
            .prepare(&format!(
                "SELECT {SAVED_SEARCH_COLUMNS} FROM saved_searches ORDER BY name, search_id"
            ))
            .map_err(persistence)?;
        stmt.query_map([], saved_search_from_row)
            .and_then(|rows| rows.collect())
            .map_err(persistence)
    }

    /// Updates `search_id` when given, otherwise inserts or replaces by unique `name`.
    pub fn upsert_saved_search(
        &self,
        search_id: Option<i64>,
        name: &str,
        query_ast_json: &str,
        presentation: &str,
    ) -> Result<SavedSearchRow, ContractError> {
        self.upsert_saved_search_with_thread_config(
            search_id,
            name,
            query_ast_json,
            presentation,
            None,
        )
    }

    pub fn upsert_saved_search_with_thread_config(
        &self,
        search_id: Option<i64>,
        name: &str,
        query_ast_json: &str,
        presentation: &str,
        thread_config_json: Option<&str>,
    ) -> Result<SavedSearchRow, ContractError> {
        if let Some(config) = thread_config_json {
            serde_json::from_str::<serde_json::Value>(config)
                .map_err(|e| ContractError::InvalidQuery(e.to_string()))?;
        }
        validate_text("saved search name", name, MAX_NAME_CHARS)?;
        validate_text("presentation", presentation, MAX_NAME_CHARS)?;
        parse_query_ast(query_ast_json)?;
        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let id: i64 = match search_id {
            Some(id) => {
                let changed = tx
                    .execute(
                        "UPDATE saved_searches SET name=?2,query_ast_json=?3,presentation=?4,thread_config_json=?5,
                             updated_at_utc=unixepoch() WHERE search_id=?1",
                        params![id, name, query_ast_json, presentation,thread_config_json],
                    )
                    .map_err(persistence)?;
                if changed == 0 {
                    return Err(persistence(format!("saved search {id} not found")));
                }
                id
            }
            None => tx
                .query_row(
                    "INSERT INTO saved_searches(name,query_ast_json,presentation,created_at_utc,updated_at_utc,thread_config_json)
                     VALUES(?1,?2,?3,unixepoch(),unixepoch(),?4)
                     ON CONFLICT(name) DO UPDATE SET query_ast_json=excluded.query_ast_json,
                         thread_config_json=excluded.thread_config_json,presentation=excluded.presentation,updated_at_utc=excluded.updated_at_utc
                     RETURNING search_id",
                    params![name, query_ast_json, presentation,thread_config_json],
                    |r| r.get(0),
                )
                .map_err(persistence)?,
        };
        let row = tx
            .query_row(
                &format!("SELECT {SAVED_SEARCH_COLUMNS} FROM saved_searches WHERE search_id=?1"),
                [id],
                saved_search_from_row,
            )
            .map_err(persistence)?;
        tx.commit().map_err(persistence)?;
        Ok(row)
    }

    pub fn delete_virtual_scope(&self, scope_id: i64) -> Result<bool, ContractError> {
        self.lock()?
            .conn
            .execute("DELETE FROM virtual_scopes WHERE scope_id=?", [scope_id])
            .map(|n| n > 0)
            .map_err(persistence)
    }

    pub fn delete_saved_search(&self, search_id: i64) -> Result<bool, ContractError> {
        let changed = self
            .lock()?
            .conn
            .execute("DELETE FROM saved_searches WHERE search_id=?1", [search_id])
            .map_err(persistence)?;
        Ok(changed > 0)
    }

    pub fn list_bookmarks(&self) -> Result<Vec<BookmarkRow>, ContractError> {
        let handle = self.checkout_reader()?;
        let mut stmt = handle
            .prepare(&format!(
                "SELECT {BOOKMARK_COLUMNS} FROM bookmarks ORDER BY created_at_utc DESC, bookmark_id DESC"
            ))
            .map_err(persistence)?;
        stmt.query_map([], bookmark_from_row)
            .and_then(|rows| rows.collect())
            .map_err(persistence)
    }

    /// Inserts or relabels the bookmark for an existing `file` or `set` target.
    pub fn upsert_bookmark(
        &self,
        target_kind: &str,
        target_id: i64,
        label: &str,
        note: Option<&str>,
    ) -> Result<BookmarkRow, ContractError> {
        let exists_sql = match target_kind {
            "file" => "SELECT EXISTS(SELECT 1 FROM files WHERE file_id=?1)",
            "set" => "SELECT EXISTS(SELECT 1 FROM sets WHERE set_id=?1)",
            other => {
                return Err(ContractError::InvalidQuery(format!(
                    "unknown bookmark target kind {other}"
                )));
            }
        };
        validate_text("bookmark label", label, MAX_NAME_CHARS)?;
        if note.is_some_and(|n| n.chars().count() > MAX_NOTE_CHARS) {
            return Err(persistence(format!(
                "bookmark note exceeds {MAX_NOTE_CHARS} characters"
            )));
        }
        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let exists: bool = tx
            .query_row(exists_sql, [target_id], |r| r.get(0))
            .map_err(persistence)?;
        if !exists {
            return Err(persistence(format!(
                "bookmark target {target_kind} {target_id} not found"
            )));
        }
        let row = tx
            .query_row(
                &format!(
                    "INSERT INTO bookmarks(target_kind,target_id,label,note,created_at_utc)
                     VALUES(?1,?2,?3,?4,unixepoch())
                     ON CONFLICT(target_kind,target_id) DO UPDATE SET label=excluded.label,
                         note=excluded.note
                     RETURNING {BOOKMARK_COLUMNS}"
                ),
                params![target_kind, target_id, label, note],
                bookmark_from_row,
            )
            .map_err(persistence)?;
        tx.commit().map_err(persistence)?;
        Ok(row)
    }

    pub fn delete_bookmark(&self, bookmark_id: i64) -> Result<bool, ContractError> {
        let changed = self
            .lock()?
            .conn
            .execute("DELETE FROM bookmarks WHERE bookmark_id=?1", [bookmark_id])
            .map_err(persistence)?;
        Ok(changed > 0)
    }

    pub fn list_virtual_scopes(&self) -> Result<Vec<VirtualScopeRow>, ContractError> {
        let handle = self.checkout_reader()?;
        let ids: Vec<i64> = handle
            .prepare("SELECT scope_id FROM virtual_scopes ORDER BY name, scope_id")
            .and_then(|mut stmt| stmt.query_map([], |r| r.get(0))?.collect())
            .map_err(persistence)?;
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(row) = read_scope(&handle, id)? {
                out.push(row);
            }
        }
        Ok(out)
    }

    /// Updates `scope_id` when given, otherwise inserts or replaces by unique `name`.
    /// Changing the query keeps the reviewed watermark so the badge only reflects new files.
    pub fn upsert_virtual_scope(
        &self,
        scope_id: Option<i64>,
        name: &str,
        query_ast_json: &str,
    ) -> Result<VirtualScopeRow, ContractError> {
        validate_text("virtual scope name", name, MAX_NAME_CHARS)?;
        parse_query_ast(query_ast_json)?;
        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let id: i64 = match scope_id {
            Some(id) => {
                let changed = tx
                    .execute(
                        "UPDATE virtual_scopes SET name=?2,query_ast_json=?3,updated_at_utc=unixepoch()
                         WHERE scope_id=?1",
                        params![id, name, query_ast_json],
                    )
                    .map_err(persistence)?;
                if changed == 0 {
                    return Err(persistence(format!("virtual scope {id} not found")));
                }
                id
            }
            None => tx
                .query_row(
                    "INSERT INTO virtual_scopes(name,query_ast_json,last_reviewed_revision,created_at_utc,updated_at_utc)
                     VALUES(?1,?2,0,unixepoch(),unixepoch())
                     ON CONFLICT(name) DO UPDATE SET query_ast_json=excluded.query_ast_json,
                         updated_at_utc=excluded.updated_at_utc
                     RETURNING scope_id",
                    params![name, query_ast_json],
                    |r| r.get(0),
                )
                .map_err(persistence)?,
        };
        let row = read_scope(&tx, id)?
            .ok_or_else(|| persistence(format!("virtual scope {id} vanished")))?;
        tx.commit().map_err(persistence)?;
        Ok(row)
    }

    /// Advances the reviewed watermark to the current `catalog_revision`.
    pub fn mark_virtual_scope_reviewed(
        &self,
        scope_id: i64,
    ) -> Result<VirtualScopeRow, ContractError> {
        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let changed = tx
            .execute(
                "UPDATE virtual_scopes SET
                     last_reviewed_revision=(SELECT catalog_revision FROM catalog_meta WHERE id=1),
                     updated_at_utc=unixepoch()
                 WHERE scope_id=?1",
                [scope_id],
            )
            .map_err(persistence)?;
        if changed == 0 {
            return Err(persistence(format!("virtual scope {scope_id} not found")));
        }
        let row = read_scope(&tx, scope_id)?
            .ok_or_else(|| persistence(format!("virtual scope {scope_id} vanished")))?;
        tx.commit().map_err(persistence)?;
        Ok(row)
    }

    pub fn provider_contribution_stats(
        &self,
    ) -> Result<Vec<ProviderContributionRow>, ContractError> {
        let handle = self.checkout_reader()?;
        let mut stmt = handle
            .prepare(
                "SELECT p.endpoint_id,p.name,p.host,p.port,p.role,p.max_connections,
                    (SELECT count(*) FROM numbering_epochs e WHERE e.endpoint_id=p.endpoint_id),
                    (SELECT count(*) FROM article_locations l
                        JOIN numbering_epochs e ON e.epoch_id=l.epoch_id
                        WHERE e.endpoint_id=p.endpoint_id),
                    (SELECT count(*) FROM crawl_ranges r
                        JOIN numbering_epochs e ON e.epoch_id=r.epoch_id
                        WHERE e.endpoint_id=p.endpoint_id AND r.state IN ('unscanned','partial')),
                    (SELECT count(*) FROM crawl_ranges r
                        JOIN numbering_epochs e ON e.epoch_id=r.epoch_id
                        WHERE e.endpoint_id=p.endpoint_id AND r.state='unresolved'),
                    (SELECT count(*) FROM crawl_ranges r
                        JOIN numbering_epochs e ON e.epoch_id=r.epoch_id
                        WHERE e.endpoint_id=p.endpoint_id AND r.state='pruned')
                 FROM provider_endpoints p ORDER BY p.endpoint_id",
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
                    r.get::<_, i64>(5)?,
                    [
                        r.get::<_, i64>(6)?,
                        r.get::<_, i64>(7)?,
                        r.get::<_, i64>(8)?,
                        r.get::<_, i64>(9)?,
                        r.get::<_, i64>(10)?,
                    ],
                ))
            })
            .map_err(persistence)?;
        let mut out = Vec::new();
        for row in rows {
            let (id, name, host, port, role, max_connections, counts) = row.map_err(persistence)?;
            let [
                epoch_count,
                location_count,
                unscanned_or_partial_ranges,
                unresolved_ranges,
                pruned_ranges,
            ]: [i64; 5] = counts;
            out.push(ProviderContributionRow {
                endpoint_id: ProviderEndpointId::new(id)
                    .ok_or_else(|| persistence("invalid endpoint_id"))?,
                name,
                host,
                port: u16::try_from(port).map_err(persistence)?,
                role,
                max_connections: u32::try_from(max_connections).map_err(persistence)?,
                epoch_count,
                location_count,
                unscanned_or_partial_ranges,
                unresolved_ranges,
                pruned_ranges,
            });
        }
        Ok(out)
    }

    /// Dry run of [`Self::execute_prune`]; counts are computed by the same SQL and never mutate.
    pub fn plan_prune(
        &self,
        older_than_utc: Option<i64>,
        group_id: Option<GroupId>,
    ) -> Result<PrunePlan, ContractError> {
        // Minutes in a huge catalog, so this must not hold up the writer.
        let mut db = self.open_counting_connection()?;
        let tx = db.transaction().map_err(persistence)?;
        tx.execute_batch(PRUNE_SETUP_SQL).map_err(persistence)?;
        tx.execute(
            &format!("INSERT INTO temp.prune_candidates(file_id) {PRUNE_CANDIDATES_SQL}"),
            params![older_than_utc, group_id.map(GroupId::get), 0, -1],
        )
        .map_err(persistence)?;
        build_prune_sets(&tx).map_err(persistence)
    }

    /// Reference-safe prune (`SRL-024`): removes unprotected files, their segments, and articles no
    /// other file still uses; covering crawl ranges become `pruned` (`SRL-025`) so they are not
    /// silently re-fetched. It goes in steps, so that other writes don't wait for all of it.
    /// `go_on` hears after each step how many files are gone, and ends the prune with `false`.
    pub fn execute_prune(
        &self,
        older_than_utc: Option<i64>,
        group_id: Option<GroupId>,
        mut go_on: impl FnMut(usize) -> bool,
    ) -> Result<PruneOutcome, ContractError> {
        let (mut deleted_files, mut deleted_articles, mut pruned_ranges) = (0, 0, 0);
        let mut after = 0;
        while go_on(deleted_files) {
            // Few old files among many others take long to find, so nobody waits for that. Age
            // and newsgroup of a file don't change, and the step checks all else.
            let candidates: Vec<i64> = {
                let db = self.open_counting_connection()?;
                db.prepare(PRUNE_CANDIDATES_SQL)
                    .and_then(|mut stmt| {
                        let group = group_id.map(GroupId::get);
                        stmt.query_map(
                            params![older_than_utc, group, after, PRUNE_STEP_FILES],
                            |r| r.get(0),
                        )?
                        .collect()
                    })
                    .map_err(persistence)?
            };
            let Some(&last) = candidates.last() else {
                break;
            };
            let mut handle = self.lock_after_others()?;
            let tx = handle
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(persistence)?;
            tx.execute_batch(PRUNE_SETUP_SQL).map_err(persistence)?;
            {
                let mut stage = tx
                    .prepare("INSERT INTO temp.prune_candidates(file_id) SELECT file_id FROM files WHERE file_id=?")
                    .map_err(persistence)?;
                for id in candidates {
                    stage.execute([id]).map_err(persistence)?;
                }
            }
            build_prune_sets(&tx).map_err(persistence)?;
            after = last;
            pruned_ranges += tx
                .execute(
                    "UPDATE crawl_ranges SET state='pruned',updated_at_utc=unixepoch()
                     WHERE range_id IN (SELECT range_id FROM temp.prune_ranges)",
                    [],
                )
                .map_err(persistence)?;
            let (files, articles) = remove_eligible_files(&tx)?;
            deleted_files += files.len();
            deleted_articles += articles;
            tx.execute_batch(PRUNE_TEARDOWN_SQL).map_err(persistence)?;
            tx.commit().map_err(persistence)?;
        }
        Ok(PruneOutcome {
            deleted_files,
            deleted_articles,
            pruned_ranges,
            meta: self.with_reader(|db| publication(db).map_err(persistence))?,
        })
    }

    /// Renews the statistics for the query planner of tables that have grown or shrunk tenfold.
    /// Nothing can be written meanwhile, so each table is a short step of its own.
    ///
    /// SQLite counts all entries of a table's indexes for this, whatever the analysis limit, and
    /// of a table without an index all rows. That kept everything else waiting for minutes, and a
    /// crawl that had read its last post did not end. So from a certain size on, what is known
    /// from when the table was smaller is only adapted to its new size.
    pub fn optimize_catalog(&self) -> Result<(), ContractError> {
        let due = {
            let handle = self.lock()?;
            // With 1 in the mask it only lists the statements that it would run.
            let mut list = handle
                .conn
                .prepare("PRAGMA optimize(0x10003)")
                .map_err(persistence)?;
            list.query_map([], |row| row.get::<_, String>(0))
                .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
                .map_err(persistence)?
        };
        for statement in due {
            let table = statement.rsplit('"').nth(1).unwrap_or_default();
            let mut handle = self.lock_after_others()?;
            let shadow: bool = handle
                .conn
                .prepare_cached(
                    "SELECT EXISTS(SELECT 1 FROM pragma_table_list
                     WHERE schema='main' AND name=?1 AND type='shadow')",
                )
                .and_then(|mut stmt| stmt.query_row([table], |row| row.get(0)))
                .map_err(persistence)?;
            if shadow {
                // The search index asks its tables in a fixed way.
                continue;
            }
            let rows = count_up_to(&handle.conn, table, MOST_COUNTED + 1).map_err(persistence)?;
            if rows > MOST_COUNTED {
                adapt_statistics(&mut handle.conn, table).map_err(persistence)?;
            } else {
                handle
                    .conn
                    .execute_batch(&format!(
                        "PRAGMA analysis_limit={ANALYZED_ROWS}; {statement}"
                    ))
                    .map_err(persistence)?;
            }
        }
        Ok(())
    }

    /// Passive WAL checkpoint followed by `PRAGMA optimize`.
    pub fn run_maintenance(&self) -> Result<MaintenanceOutcome, ContractError> {
        let checkpoint = self.checkpoint_passive()?;
        self.optimize_catalog()?;
        Ok(MaintenanceOutcome {
            wal_busy: checkpoint.busy,
            wal_frames: checkpoint.wal_frames,
            checkpointed_frames: checkpoint.checkpointed_frames,
            optimized: true,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::test_support::{count, seed_epoch, unique_temp_dir};
    use bindiggity_contracts::{
        CURRENT_SEMANTIC_VERSION, ContentType, FileId, Projection, QueryScope,
    };

    fn catalog(label: &str) -> SqliteCatalog {
        let cat = SqliteCatalog::open(&unique_temp_dir(label).join("catalog")).unwrap();
        seed_epoch(&cat);
        cat
    }

    fn ast_json(content_type: ContentType) -> String {
        serde_json::to_string(&QueryAst {
            semantic_version: CURRENT_SEMANTIC_VERSION,
            content_type,
            projection: Projection::Files,
            scope: QueryScope::FollowedGroups,
            set_gate: None,
            member_selector: None,
            hierarchy_keys: Vec::new(),
            sort_keys: Vec::new(),
            include_singletons_in_sets: false,
            hide_known_incomplete: false,
            evaluated_at_utc_secs: 0,
            timezone_offset_secs: 0,
            page_size: 50,
        })
        .unwrap()
    }

    fn exec(cat: &SqliteCatalog, sql: &str) {
        cat.lock().unwrap().conn.execute_batch(sql).unwrap();
    }

    /// File `id` with one segment backed by article `id` at article number `id` in epoch 1.
    fn seed_file(cat: &SqliteCatalog, id: i64, post_date: Option<i64>, revision: i64) {
        cat.lock()
            .unwrap()
            .conn
            .execute_batch(&format!(
                "INSERT INTO articles(article_id,message_id,raw_subject,post_date_utc)
                 VALUES({id},'<a{id}@x>','subject {id}',{date});
                 INSERT INTO article_locations(article_id,epoch_id,article_number,observed_at_utc)
                 VALUES({id},1,{id},1700000000);
                 INSERT INTO files(file_id,content_type,display_filename,normalized_subject,post_date_utc,
                     completeness,availability,created_revision)
                 VALUES({id},'photos','file{id}.jpg','subject {id}',{date},'structurally_complete','available',{revision});
                 INSERT INTO files_fts(rowid,display_filename,normalized_subject,normalized_sender)
                 VALUES({id},'file{id}.jpg','subject {id}',NULL);
                 INSERT INTO file_segments(file_id,article_id,part_number,range_start,range_end)
                 VALUES({id},{id},1,0,99);",
                date = post_date.map_or("NULL".to_owned(), |d| d.to_string()),
            ))
            .unwrap();
    }

    #[test]
    fn saved_search_and_bookmark_crud() {
        let cat = catalog("maint_crud");
        let photos = ast_json(ContentType::Photos);
        let a = cat
            .upsert_saved_search(None, "cats", &photos, "grid")
            .unwrap();
        let b = cat
            .upsert_saved_search(None, "cats", &photos, "list")
            .unwrap();
        assert_eq!(a.search_id, b.search_id, "name upsert keeps identity");
        assert_eq!(b.presentation, "list");
        let renamed = cat
            .upsert_saved_search(Some(a.search_id), "dogs", &photos, "grid")
            .unwrap();
        assert_eq!(renamed.name, "dogs");
        assert!(
            cat.upsert_saved_search(Some(999), "x", &photos, "grid")
                .is_err()
        );
        assert!(matches!(
            cat.upsert_saved_search(None, "bad", "{\"nope\":1}", "grid"),
            Err(ContractError::InvalidQuery(_))
        ));
        assert!(
            cat.upsert_saved_search(None, "  ", &photos, "grid")
                .is_err()
        );
        assert_eq!(cat.list_saved_searches().unwrap(), vec![renamed.clone()]);
        assert!(cat.delete_saved_search(renamed.search_id).unwrap());
        assert!(!cat.delete_saved_search(renamed.search_id).unwrap());
        assert!(cat.list_saved_searches().unwrap().is_empty());

        seed_file(&cat, 1, Some(1), 1);
        let bm = cat
            .upsert_bookmark("file", 1, "keeper", Some("note"))
            .unwrap();
        let again = cat.upsert_bookmark("file", 1, "relabel", None).unwrap();
        assert_eq!(bm.bookmark_id, again.bookmark_id);
        assert_eq!(again.label, "relabel");
        assert!(again.note.is_none());
        assert!(cat.upsert_bookmark("file", 42, "missing", None).is_err());
        assert!(cat.upsert_bookmark("article", 1, "kind", None).is_err());
        assert_eq!(cat.list_bookmarks().unwrap(), vec![again.clone()]);
        assert!(cat.delete_bookmark(again.bookmark_id).unwrap());
        assert!(cat.list_bookmarks().unwrap().is_empty());
    }

    #[test]
    fn deleting_a_location_or_an_nzb_file_does_not_read_the_whole_newsgroup() {
        let cat = catalog("location_delete_cost");
        for id in 1..=2_000 {
            seed_file(&cat, id, Some(id), 1);
        }
        let conn = &cat.lock().unwrap().conn;
        conn.execute_batch(
            "INSERT INTO nzb_file_groups(file_id,group_name)
             SELECT f.file_id, g.group_name FROM files f, newsgroups g WHERE f.file_id<=20;",
        )
        .unwrap();
        // As a prune or a purge does it: segments and files go before the locations.
        for (sql, rows) in [
            ("DELETE FROM file_segments WHERE file_id<=10", 10),
            ("DELETE FROM files WHERE file_id<=10", 10),
            ("DELETE FROM article_locations WHERE location_id<=11", 11),
            ("DELETE FROM nzb_file_groups WHERE file_id=11", 1),
        ] {
            let mut delete = conn.prepare(sql).unwrap();
            assert_eq!(delete.execute([]).unwrap(), rows, "{sql}");
            let steps = delete.get_status(rusqlite::StatementStatus::VmStep);
            assert!(steps < 5_000, "{sql}: {steps} steps");
        }
    }

    #[test]
    fn virtual_scope_new_count_increments_and_resets() {
        let cat = catalog("maint_scope");
        seed_file(&cat, 1, Some(10), 1);
        seed_file(&cat, 2, Some(10), 1);
        let scope = cat
            .upsert_virtual_scope(None, "photos", &ast_json(ContentType::Photos))
            .unwrap();
        assert_eq!(scope.new_since_reviewed_count, 2);
        let videos = cat
            .upsert_virtual_scope(None, "videos", &ast_json(ContentType::Videos))
            .unwrap();
        assert_eq!(videos.new_since_reviewed_count, 0);

        let reviewed = cat.mark_virtual_scope_reviewed(scope.scope_id).unwrap();
        assert_eq!(reviewed.new_since_reviewed_count, 0);
        assert_eq!(
            reviewed.last_reviewed_revision,
            count(&cat, "SELECT catalog_revision FROM catalog_meta")
        );

        let next = reviewed.last_reviewed_revision + 1;
        exec(
            &cat,
            &format!("UPDATE catalog_meta SET catalog_revision={next} WHERE id=1"),
        );
        seed_file(&cat, 3, Some(10), next);
        seed_file(&cat, 4, Some(10), next);
        cat.record_personal_block(FileId::new(4).unwrap()).unwrap();
        let listed = cat.list_virtual_scopes().unwrap();
        let photos = listed.iter().find(|s| s.name == "photos").unwrap();
        assert_eq!(photos.new_since_reviewed_count, 1, "blocked file excluded");
        assert_eq!(
            cat.mark_virtual_scope_reviewed(scope.scope_id)
                .unwrap()
                .new_since_reviewed_count,
            0
        );
        assert!(cat.mark_virtual_scope_reviewed(999).is_err());
        assert!(
            cat.upsert_virtual_scope(None, "broken", "not json")
                .is_err()
        );
    }

    #[test]
    fn provider_stats_count_epochs_locations_and_ranges() {
        let cat = catalog("maint_stats");
        seed_file(&cat, 1, Some(1), 1);
        exec(
            &cat,
            "INSERT INTO crawl_ranges(epoch_id,range_start,range_end,state,updated_at_utc) VALUES
                (1,1,10,'processed',1),(1,11,20,'unscanned',1),(1,21,30,'partial',1),
                (1,31,40,'unresolved',1),(1,41,50,'pruned',1);",
        );
        let stats = cat.provider_contribution_stats().unwrap();
        assert_eq!(stats.len(), 1);
        let s = &stats[0];
        assert_eq!(s.endpoint_id.get(), 1);
        assert_eq!(s.port, 563);
        assert_eq!(s.max_connections, 4);
        assert_eq!(
            (
                s.epoch_count,
                s.location_count,
                s.unscanned_or_partial_ranges,
                s.unresolved_ranges,
                s.pruned_ranges
            ),
            (1, 1, 2, 1, 1)
        );
    }

    #[test]
    fn prune_is_reference_safe_and_marks_ranges() {
        let cat = catalog("maint_prune");
        for id in 1..=9 {
            seed_file(&cat, id, Some(100), 1);
        }
        seed_file(&cat, 10, Some(5_000), 1); // too new
        seed_file(&cat, 11, None, 1); // unknown date is never age-eligible
        exec(
            &cat,
            "INSERT INTO crawl_ranges(range_id,epoch_id,range_start,range_end,state,updated_at_utc)
                VALUES(1,1,1,5,'processed',1),(2,1,6,20,'processed',1),(3,1,100,200,'processed',1);
             INSERT INTO local_copies(file_id,managed_rel_path,blake3_hex,byte_size,state,verified_at_utc)
                VALUES(2,'downloads/f2','00',1,'finalized',1);
             INSERT INTO sets(set_id,content_type,user_confirmed,created_revision) VALUES(1,'photos',0,1);
             INSERT INTO set_members(set_id,file_id,ordinal,origin) VALUES(1,3,1,'user_confirmed');
             INSERT INTO sets(set_id,content_type,membership_locked,created_revision) VALUES(2,'photos',1,1);
             INSERT INTO set_members(set_id,file_id,ordinal,origin) VALUES(2,4,1,'inferred');
             INSERT INTO bookmarks(target_kind,target_id,label,created_at_utc) VALUES('file',5,'b',1);
             INSERT INTO policy_rules(axis,target_kind,target_id,enabled) VALUES('protect','logical_file',6,1);
             INSERT INTO policy_rules(axis,target_kind,target_id,enabled) VALUES('protect','logical_file',7,0);
             INSERT INTO policy_rules(axis,target_kind,target_id,enabled) VALUES('block','logical_file',8,1);
             INSERT INTO sets(set_id,content_type,created_revision) VALUES(3,'photos',1);
             INSERT INTO set_members(set_id,file_id,ordinal,origin) VALUES(3,9,1,'inferred');
             -- file 1 also uses article 2, which protected file 2 owns, so it must survive.
             INSERT INTO file_segments(file_id,article_id,part_number,range_start,range_end)
                VALUES(1,2,2,100,199);",
        );

        let plan = cat.plan_prune(Some(1_000), None).unwrap();
        // Candidates 1..=9; protected 2 (local copy), 3 (user-confirmed), 4 (locked set),
        // 5 (bookmark), 6 (enabled protect rule). Eligible: 1, 7, 8, 9.
        assert_eq!(
            plan,
            PrunePlan {
                eligible_files: 4,
                eligible_articles: 4,
                affected_ranges: 2,
                skipped_protected_files: 5,
            }
        );
        let revision = count(&cat, "SELECT catalog_revision FROM catalog_meta");
        let generation = count(&cat, "SELECT policy_generation FROM catalog_meta");
        assert_eq!(
            count(&cat, "SELECT count(*) FROM files"),
            11,
            "plan is a dry run"
        );
        assert_eq!(
            count(
                &cat,
                "SELECT count(*) FROM files_fts WHERE files_fts MATCH '\"file7\"'"
            ),
            1
        );

        let outcome = cat.execute_prune(Some(1_000), None, |_| true).unwrap();
        assert_eq!(outcome.deleted_files, 4);
        assert_eq!(outcome.deleted_articles, 4);
        assert_eq!(outcome.pruned_ranges, 2);
        assert_eq!(outcome.meta.catalog_revision, revision + 1);
        assert_eq!(outcome.meta.policy_generation, generation + 1);

        let ids = |sql: &str| -> Vec<i64> {
            let handle = cat.lock().unwrap();
            let mut stmt = handle.conn.prepare(sql).unwrap();
            stmt.query_map([], |r| r.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        assert_eq!(
            ids("SELECT file_id FROM files ORDER BY file_id"),
            vec![2, 3, 4, 5, 6, 10, 11]
        );
        assert_eq!(
            ids("SELECT article_id FROM articles ORDER BY article_id"),
            vec![2, 3, 4, 5, 6, 10, 11],
            "shared article 2 survives"
        );
        assert_eq!(
            ids("SELECT range_id FROM crawl_ranges WHERE state='pruned' ORDER BY range_id"),
            vec![1, 2]
        );
        assert_eq!(
            count(&cat, "SELECT count(*) FROM set_members WHERE file_id=9"),
            0
        );
        assert_eq!(
            count(
                &cat,
                "SELECT count(*) FROM policy_rules WHERE target_id IN (7,8)"
            ),
            0
        );
        assert_eq!(
            count(
                &cat,
                "SELECT count(*) FROM files_fts WHERE files_fts MATCH '\"file7\"'"
            ),
            0,
            "FTS rebuilt after delete"
        );
        assert_eq!(
            count(
                &cat,
                "SELECT count(*) FROM files_fts WHERE files_fts MATCH '\"file2\"'"
            ),
            1
        );
        assert_eq!(
            count(&cat, "SELECT count(*) FROM pragma_foreign_key_check"),
            0
        );

        let again = cat.execute_prune(Some(1_000), None, |_| true).unwrap();
        assert_eq!(
            (
                again.deleted_files,
                again.deleted_articles,
                again.pruned_ranges
            ),
            (0, 0, 0)
        );
        assert_eq!(
            again.meta, outcome.meta,
            "no-op prune does not bump revisions"
        );

        assert_eq!(
            cat.plan_prune(None, Some(GroupId::new(2).unwrap()))
                .unwrap()
                .eligible_files,
            0
        );
        let by_group = cat
            .plan_prune(None, Some(GroupId::new(1).unwrap()))
            .unwrap();
        assert_eq!(
            by_group.eligible_files, 2,
            "undated and new files when no cutoff"
        );
        assert_eq!(by_group.skipped_protected_files, 5);
    }

    #[test]
    fn a_stopped_prune_keeps_what_it_has_not_reached() {
        let cat = catalog("maint_prune_stopped");
        for id in 1..=PRUNE_STEP_FILES + 3 {
            seed_file(&cat, id, Some(100), 1);
        }
        let mut told = Vec::new();
        let outcome = cat
            .execute_prune(Some(1_000), None, |files| {
                told.push(files);
                files == 0
            })
            .unwrap();
        assert_eq!(told, [0, PRUNE_STEP_FILES as usize]);
        assert_eq!(outcome.deleted_files as i64, PRUNE_STEP_FILES);
        assert_eq!(count(&cat, "SELECT count(*) FROM files"), 3);
        let rest = cat.execute_prune(Some(1_000), None, |_| true).unwrap();
        assert_eq!(rest.deleted_files, 3);
    }

    #[test]
    fn a_prune_leaves_unfinished_ranges_open_and_nothing_of_its_files_behind() {
        let cat = catalog("maint_prune_rest");
        let files = PRUNE_STEP_FILES + 3;
        for id in 1..=files {
            seed_file(&cat, id, Some(100), 1);
        }
        exec(
            &cat,
            "INSERT INTO crawl_ranges(range_id,epoch_id,range_start,range_end,state,updated_at_utc)
                VALUES(1,1,1,5,'processed',1),(2,1,6,20,'partial',1);
             INSERT INTO policy_rules(axis,target_kind,target_id,enabled) VALUES('block','source_observation',7,1);
             INSERT INTO sets(set_id,content_type,created_revision) VALUES(1,'photos',1);
             INSERT INTO set_members(set_id,file_id,ordinal,origin) VALUES(1,8,1,'inferred');",
        );
        assert_eq!(
            cat.plan_prune(Some(1_000), None).unwrap().eligible_files as i64,
            files
        );
        let outcome = cat.execute_prune(Some(1_000), None, |_| true).unwrap();
        assert_eq!(outcome.deleted_files as i64, files);
        assert_eq!(outcome.pruned_ranges, 1);
        assert_eq!(
            count(
                &cat,
                "SELECT count(*) FROM crawl_ranges WHERE range_id=2 AND state='partial'"
            ),
            1,
            "posts that were never read can still be read"
        );
        for table in ["files", "articles", "sets", "policy_rules"] {
            assert_eq!(count(&cat, &format!("SELECT count(*) FROM {table}")), 0);
        }
    }

    #[test]
    fn statistics_are_renewed_without_counting_a_whole_table() {
        let cat = catalog("maint_statistics");
        let posts = crate::catalog::generate_synthetic_corpus(1000, 500);
        cat.ingest_batch(&posts).unwrap();
        let statistics = |table: &str| -> Vec<String> {
            let handle = cat.lock().unwrap();
            let mut stmt = handle
                .conn
                .prepare("SELECT stat FROM sqlite_stat1 WHERE tbl=?1")
                .unwrap();
            let rows = stmt.query_map([table], |row| row.get(0)).unwrap();
            rows.map(Result::unwrap).collect()
        };
        cat.optimize_catalog().unwrap();
        assert!(!statistics("file_segments").is_empty());

        // Both tables were a hundred times smaller when they were last analyzed.
        cat.lock()
            .unwrap()
            .conn
            .execute_batch(
                "UPDATE sqlite_stat1 SET stat='5 1' WHERE tbl='file_segments';
                 DELETE FROM sqlite_stat1 WHERE tbl='articles';
                 INSERT INTO sqlite_stat1(tbl,idx,stat) VALUES('articles',NULL,'5');
                 ANALYZE sqlite_schema;",
            )
            .unwrap();
        cat.optimize_catalog().unwrap();
        assert!(statistics("file_segments").iter().all(|s| s != "5 1"));
        assert_eq!(statistics("articles"), ["500"]);

        // Now they are large.
        let posts = crate::catalog::generate_synthetic_corpus(1000, 3000);
        cat.ingest_batch(&posts).unwrap();
        cat.lock()
            .unwrap()
            .conn
            .execute_batch(
                "UPDATE sqlite_stat1 SET stat='200 100 1' WHERE tbl='article_locations'
                     AND idx LIKE 'sqlite_autoindex%';
                 UPDATE sqlite_stat1 SET stat='200' WHERE tbl='articles';
                 ANALYZE sqlite_schema;",
            )
            .unwrap();
        cat.optimize_catalog().unwrap();
        let articles: i64 = statistics("articles")[0].parse().unwrap();
        assert!(articles >= 3000);
        // An index with few newsgroups has more posts for each, but every number only once.
        let locations = statistics("article_locations");
        let expected = format!("{articles} {} 1", articles / 2);
        assert!(locations.contains(&expected), "{locations:?}");
    }

    #[test]
    fn run_maintenance_checkpoints_and_optimizes() {
        let cat = catalog("maint_optimize");
        seed_file(&cat, 1, Some(1), 1);
        let out = cat.run_maintenance().unwrap();
        assert!(out.optimized);
        assert!(!out.wal_busy);
        assert_eq!(out.wal_frames, out.checkpointed_frames);
    }
}
