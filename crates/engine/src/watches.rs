//! Saved-search watches and their review inbox (CFW-010).
//!
//! A watch only looks at committed changes in the local catalog. It never starts a crawl or a
//! download. New files are read once each in `file_id` order. Triggers list the older files whose
//! searchable evidence changed since, and `watch_seen` keeps a file from being reported twice.

use crate::catalog::SqliteCatalog;
use crate::policies::evaluate_permissions;
use crate::query::{PopulationMode, QueryInputs, grouped_population};
use bindiggity_contracts::{ContractError, FileId, Projection, QueryAst};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params, params_from_iter};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

pub const MAX_WATCHES: usize = 100;
/// Inbox items kept for each watch. Reviewed items are dropped first.
pub const MAX_ITEMS_PER_WATCH: usize = 1000;
/// Existing matches remembered when a watch starts. A broader watch still reports every new file,
/// but not changes to files that were already in the catalog.
const MAX_SEED_MATCHES: usize = 200_000;
const SEED_TIME_LIMIT: Duration = Duration::from_secs(120);
const BATCH: usize = 2000;

fn persistence(err: impl std::fmt::Display) -> ContractError {
    ContractError::Persistence(err.to_string())
}

fn invalid(message: impl Into<String>) -> ContractError {
    ContractError::InvalidQuery(message.into())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WatchInput {
    pub name: String,
    pub query_ast: QueryAst,
    #[serde(default)]
    pub search_phrase: Option<String>,
    /// Also list the files that match already.
    #[serde(default)]
    pub include_existing: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SeedState {
    /// The files that match already are still being listed. Nothing is reported yet.
    Pending,
    Complete,
    /// Too many files matched already, so changes to those older files are not reported.
    TooLarge,
}

#[derive(Clone, Debug, Serialize)]
pub struct WatchRow {
    pub watch_id: i64,
    pub name: String,
    pub query_ast: QueryAst,
    pub search_phrase: Option<String>,
    pub enabled: bool,
    pub watch_revision: i64,
    pub include_existing: bool,
    pub seed_state: SeedState,
    /// Files and changes not looked at yet.
    pub backlog: u64,
    pub new_items: u64,
    /// Items removed because the inbox for this watch was full.
    pub dropped_items: u64,
    pub evaluated_at_utc: Option<i64>,
    pub last_error: Option<String>,
    #[serde(skip)]
    cursor: i64,
    #[serde(skip)]
    dirty_cursor: i64,
    #[serde(skip)]
    seed_file_id: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReviewItem {
    pub item_id: i64,
    pub watch_id: i64,
    pub watch_name: String,
    pub file_id: FileId,
    pub display_filename: Option<String>,
    pub normalized_subject: Option<String>,
    pub content_type: String,
    pub known_bytes: Option<i64>,
    pub post_date_utc: Option<i64>,
    /// `existing`, `new_file` or `new_evidence`.
    pub reason: String,
    pub state: String,
    pub created_at_utc: i64,
}

#[derive(Clone, Debug, Serialize)]
pub struct ReviewPage {
    pub items: Vec<ReviewItem>,
    pub next_before: Option<i64>,
}

/// New matches found for one watch in one evaluation, however many files that is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WatchNotice {
    pub watch_id: i64,
    pub name: String,
    pub new_items: usize,
}

const COLUMNS: &str = "watch_id,name,query_ast_json,search_phrase,enabled,watch_revision,
    include_existing,seed_state,dropped_items,evaluated_at_utc,last_error,cursor_file_id,
    dirty_cursor,seed_file_id,
    (SELECT count(*) FROM review_items i WHERE i.watch_id=w.watch_id AND i.state='new'),
    max(0,coalesce((SELECT max(file_id) FROM files),0)-w.cursor_file_id)
      + (SELECT count(*) FROM watch_dirty_files d WHERE d.change_id>w.dirty_cursor)";

fn watch_row(r: &Row<'_>) -> rusqlite::Result<WatchRow> {
    let ast: String = r.get(2)?;
    let seed: String = r.get(7)?;
    Ok(WatchRow {
        watch_id: r.get(0)?,
        name: r.get(1)?,
        query_ast: serde_json::from_str(&ast).map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, Box::new(e))
        })?,
        search_phrase: r.get(3)?,
        enabled: r.get(4)?,
        watch_revision: r.get(5)?,
        include_existing: r.get(6)?,
        seed_state: match seed.as_str() {
            "complete" => SeedState::Complete,
            "too_large" => SeedState::TooLarge,
            _ => SeedState::Pending,
        },
        dropped_items: r.get::<_, i64>(8)? as u64,
        evaluated_at_utc: r.get(9)?,
        last_error: r.get(10)?,
        cursor: r.get(11)?,
        dirty_cursor: r.get(12)?,
        seed_file_id: r.get(13)?,
        new_items: r.get::<_, i64>(14)? as u64,
        backlog: r.get::<_, i64>(15)? as u64,
    })
}

/// Watch queries ignore hide and block rules, so that lifting a rule later raises no alert for a
/// file that arrived long ago. The inbox applies the rules when it is read.
fn matching_sql(
    ast: &QueryAst,
    phrase: Option<&str>,
    candidates: Option<&[FileId]>,
) -> Result<(String, Vec<rusqlite::types::Value>), ContractError> {
    let inputs = QueryInputs {
        search_phrase: phrase,
        candidates,
        // The rules themselves have no say here. With them, files that are known only from an
        // NZB count as part of its newsgroups, as in the lists.
        inline_predicate_rules: Some(Vec::new()),
        ..Default::default()
    };
    let (ctes, args) = grouped_population(
        &ast.scope,
        Some(ast.content_type),
        ast.member_selector.as_ref(),
        ast.hide_known_incomplete,
        &inputs,
        PopulationMode::CategoryDelete,
    )?;
    Ok((format!("{ctes} SELECT file_id FROM matching"), args))
}

pub(crate) fn validated(
    input: &WatchInput,
) -> Result<(String, Option<String>, String), ContractError> {
    let name = input.name.trim();
    if name.is_empty() || name.chars().count() > 100 {
        return Err(invalid("a watch name needs 1 to 100 characters"));
    }
    if input.query_ast.projection != Projection::Files || input.query_ast.set_gate.is_some() {
        return Err(invalid(
            "a watch follows files, so remove the set filter and show files",
        ));
    }
    let phrase = input
        .search_phrase
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(str::to_owned);
    if phrase.as_ref().is_some_and(|p| p.len() > 500) {
        return Err(invalid("the search phrase is too long"));
    }
    crate::query::compile_query(&input.query_ast)?;
    let json = serde_json::to_string(&input.query_ast).map_err(persistence)?;
    Ok((name.to_owned(), phrase, json))
}

/// Starts the watch again from the current end of the catalog.
const RESTART: &str = "UPDATE watches SET watch_revision=watch_revision+1,seed_state='pending',
    seed_file_id=coalesce((SELECT max(file_id) FROM files),0),
    cursor_file_id=coalesce((SELECT max(file_id) FROM files),0),
    dirty_cursor=coalesce((SELECT seq FROM sqlite_sequence WHERE name='watch_dirty_files'),0),
    last_error=NULL,updated_at_utc=unixepoch() WHERE watch_id=?";

pub struct Watches<'a>(pub &'a SqliteCatalog);

impl Watches<'_> {
    pub fn list(&self) -> Result<Vec<WatchRow>, ContractError> {
        self.0.with_reader(|db| {
            db.prepare(&format!("SELECT {COLUMNS} FROM watches w ORDER BY name"))
                .and_then(|mut q| q.query_map([], watch_row)?.collect())
                .map_err(persistence)
        })
    }

    pub fn get(&self, watch_id: i64) -> Result<Option<WatchRow>, ContractError> {
        self.0.with_reader(|db| {
            db.query_row(
                &format!("SELECT {COLUMNS} FROM watches w WHERE watch_id=?"),
                [watch_id],
                watch_row,
            )
            .optional()
            .map_err(persistence)
        })
    }

    /// Creates a watch, or edits one. An edit of the query starts a new revision: files that
    /// match the new query already are not reported, and items already in the inbox stay there.
    pub fn save(&self, watch_id: Option<i64>, input: &WatchInput) -> Result<i64, ContractError> {
        let (name, phrase, json) = validated(input)?;
        let mut handle = self.0.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let taken: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM watches WHERE name=?1 AND watch_id IS NOT ?2)",
                params![name, watch_id],
                |r| r.get(0),
            )
            .map_err(persistence)?;
        if taken {
            return Err(invalid(format!("a watch named {name} already exists")));
        }
        let id = if let Some(id) = watch_id {
            let changed: Option<bool> = tx
                .query_row(
                    "SELECT query_ast_json<>?2 OR search_phrase IS NOT ?3 OR include_existing<>?4
                     FROM watches WHERE watch_id=?1",
                    params![id, json, phrase, input.include_existing],
                    |r| r.get(0),
                )
                .optional()
                .map_err(persistence)?;
            let changed = changed.ok_or_else(|| invalid(format!("unknown watch {id}")))?;
            tx.execute(
                "UPDATE watches SET name=?2,query_ast_json=?3,search_phrase=?4,include_existing=?5,
                    updated_at_utc=unixepoch() WHERE watch_id=?1",
                params![id, name, json, phrase, input.include_existing],
            )
            .map_err(persistence)?;
            if changed {
                restart(&tx, id)?;
            }
            id
        } else {
            let count: i64 = tx
                .query_row("SELECT count(*) FROM watches", [], |r| r.get(0))
                .map_err(persistence)?;
            if count >= MAX_WATCHES as i64 {
                return Err(invalid(format!("at most {MAX_WATCHES} watches can exist")));
            }
            tx.execute(
                "INSERT INTO watches(name,query_ast_json,search_phrase,include_existing,
                    watch_revision,seed_file_id,cursor_file_id,created_at_utc,updated_at_utc)
                 VALUES(?1,?2,?3,?4,0,0,0,unixepoch(),unixepoch())",
                params![name, json, phrase, input.include_existing],
            )
            .map_err(persistence)?;
            let id = tx.last_insert_rowid();
            restart(&tx, id)?;
            id
        };
        tx.commit().map_err(persistence)?;
        Ok(id)
    }

    /// Turning a watch off stops new items at once. Turning it on starts from that moment.
    pub fn set_enabled(&self, watch_id: i64, enabled: bool) -> Result<bool, ContractError> {
        let mut handle = self.0.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let changed = tx
            .execute(
                "UPDATE watches SET enabled=?2,updated_at_utc=unixepoch()
                 WHERE watch_id=?1 AND enabled<>?2",
                params![watch_id, enabled],
            )
            .map_err(persistence)?;
        if changed > 0 && enabled {
            restart(&tx, watch_id)?;
        }
        tx.commit().map_err(persistence)?;
        Ok(changed > 0)
    }

    pub fn delete(&self, watch_id: i64) -> Result<bool, ContractError> {
        self.0
            .lock()?
            .conn
            .execute("DELETE FROM watches WHERE watch_id=?", [watch_id])
            .map(|n| n > 0)
            .map_err(persistence)
    }

    /// Newest first, without files that a hide or block rule covers now.
    pub fn inbox(
        &self,
        watch_id: Option<i64>,
        include_reviewed: bool,
        before: Option<i64>,
        limit: usize,
    ) -> Result<ReviewPage, ContractError> {
        self.0.with_reader(|db| {
            let mut query = db
                .prepare(
                    "SELECT i.item_id,i.watch_id,w.name,i.file_id,f.display_filename,
                        f.normalized_subject,f.content_type,f.known_bytes,f.post_date_utc,
                        i.reason,i.state,i.created_at_utc
                     FROM review_items i JOIN watches w USING(watch_id) JOIN files f USING(file_id)
                     WHERE (?1 IS NULL OR i.watch_id=?1) AND (?2 OR i.state='new') AND i.item_id<?3
                     ORDER BY i.item_id DESC",
                )
                .map_err(persistence)?;
            let mut rows = query
                .query(params![
                    watch_id,
                    include_reviewed,
                    before.unwrap_or(i64::MAX)
                ])
                .map_err(persistence)?;
            let mut items: Vec<ReviewItem> = Vec::new();
            while let Some(r) = rows.next().map_err(persistence)? {
                let file_id = FileId(r.get(3).map_err(persistence)?);
                if !evaluate_permissions(db, file_id)?.visible {
                    continue;
                }
                if items.len() == limit {
                    let next_before = items.last().map(|i| i.item_id);
                    return Ok(ReviewPage { items, next_before });
                }
                items.push(review_item(r, file_id).map_err(persistence)?);
            }
            Ok(ReviewPage {
                items,
                next_before: None,
            })
        })
    }

    /// Marks items as reviewed. An empty list means every item, or every item of `watch_id`.
    pub fn mark_reviewed(
        &self,
        watch_id: Option<i64>,
        item_ids: &[i64],
    ) -> Result<usize, ContractError> {
        let ids = serde_json::to_string(item_ids).map_err(persistence)?;
        self.0
            .lock()?
            .conn
            .execute(
                "UPDATE review_items SET state='reviewed' WHERE state='new'
                 AND (?1 IS NULL OR watch_id=?1)
                 AND (?2 OR item_id IN (SELECT value FROM json_each(?3)))",
                params![watch_id, item_ids.is_empty(), ids],
            )
            .map_err(persistence)
    }

    /// Catches up with committed catalog changes for about `budget`, and returns one notice for
    /// each watch with new matches. Work left over continues at the next call.
    pub fn evaluate(&self, budget: Duration) -> Result<Vec<WatchNotice>, ContractError> {
        let started = Instant::now();
        let mut notices = Vec::new();
        let mut watches = self.list()?;
        // During a long crawl the first one can use up the budget every time.
        watches.sort_by_key(|watch| watch.evaluated_at_utc);
        for watch in watches {
            if !watch.enabled || (watch.backlog == 0 && watch.seed_state != SeedState::Pending) {
                continue;
            }
            if started.elapsed() >= budget {
                break;
            }
            let result = self.catch_up(watch.watch_id, started, budget);
            let error = result.as_ref().err().map(ToString::to_string);
            self.0
                .lock()?
                .conn
                .execute(
                    "UPDATE watches SET last_error=?2,evaluated_at_utc=unixepoch() WHERE watch_id=?1",
                    params![watch.watch_id, error],
                )
                .map_err(persistence)?;
            // One broken watch must not stop the others.
            if let Ok(new_items @ 1..) = result {
                notices.push(WatchNotice {
                    watch_id: watch.watch_id,
                    name: watch.name,
                    new_items,
                });
            }
        }
        self.prune_changes()?;
        Ok(notices)
    }

    fn catch_up(
        &self,
        watch_id: i64,
        started: Instant,
        budget: Duration,
    ) -> Result<usize, ContractError> {
        let mut found = 0;
        loop {
            // Read again for every batch, because the user can edit or stop the watch meanwhile.
            let Some(watch) = self.get(watch_id)?.filter(|w| w.enabled) else {
                return Ok(found);
            };
            if watch.seed_state == SeedState::Pending {
                self.seed(&watch)?;
            } else if watch.backlog == 0 {
                return Ok(found);
            } else {
                found += self.evaluate_batch(&watch)?;
            }
            if started.elapsed() >= budget {
                return Ok(found);
            }
        }
    }

    fn seed(&self, watch: &WatchRow) -> Result<(), ContractError> {
        let (sql, mut args) = matching_sql(&watch.query_ast, watch.search_phrase.as_deref(), None)?;
        args.push(watch.seed_file_id.into());
        let sql = format!(
            "{sql} WHERE file_id<=?{} LIMIT {}",
            args.len(),
            MAX_SEED_MATCHES + 1
        );
        let db = self.0.open_dedicated_read_connection()?;
        let matches = with_time_limit(&db, SEED_TIME_LIMIT, || {
            db.prepare(&sql).and_then(|mut q| {
                q.query_map(params_from_iter(args), |r| r.get::<_, i64>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
        });
        let (state, mut matches) = match matches {
            Ok(ids) if ids.len() <= MAX_SEED_MATCHES => ("complete", ids),
            Ok(ids) => ("too_large", ids),
            Err(rusqlite::Error::SqliteFailure(e, _))
                if e.code == rusqlite::ErrorCode::OperationInterrupted =>
            {
                ("too_large", Vec::new())
            }
            Err(e) => return Err(persistence(e)),
        };
        // The newest existing matches are the useful ones to list.
        matches.sort_unstable();
        let listed = if watch.include_existing {
            &matches[matches.len().saturating_sub(MAX_ITEMS_PER_WATCH)..]
        } else {
            &[]
        };
        let mut handle = self.0.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let current = tx
            .execute(
                "UPDATE watches SET seed_state=?3 WHERE watch_id=?1 AND watch_revision=?2",
                params![watch.watch_id, watch.watch_revision, state],
            )
            .map_err(persistence)?;
        if current == 0 {
            return Ok(());
        }
        if state == "complete" {
            insert_seen(&tx, watch.watch_id, &matches)?;
        }
        for id in listed {
            insert_item(&tx, watch, *id, "existing")?;
        }
        trim_items(&tx, watch.watch_id)?;
        tx.commit().map_err(persistence)
    }

    fn evaluate_batch(&self, watch: &WatchRow) -> Result<usize, ContractError> {
        // The candidates, their matches and both cursors come from one snapshot.
        let (new_files, changed, matches) = self.0.with_reader(|db| {
            let tx = db.unchecked_transaction().map_err(persistence)?;
            let new_files: Vec<i64> = tx
                .prepare("SELECT file_id FROM files WHERE file_id>?1 ORDER BY file_id LIMIT ?2")
                .and_then(|mut q| {
                    q.query_map(params![watch.cursor, BATCH as i64], |r| r.get(0))?
                        .collect()
                })
                .map_err(persistence)?;
            let changed: Vec<(i64, i64, bool)> = tx
                .prepare(
                    "SELECT change_id,file_id,is_new FROM watch_dirty_files WHERE change_id>?1
                     ORDER BY change_id LIMIT ?2",
                )
                .and_then(|mut q| {
                    q.query_map(params![watch.dirty_cursor, BATCH as i64], |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                    })?
                    .collect()
                })
                .map_err(persistence)?;
            let mut candidates = new_files.clone();
            candidates.extend(
                changed
                    .iter()
                    // Older files of a watch without a complete seed could have matched before.
                    .filter(|(_, file, is_new)| {
                        *is_new
                            || watch.seed_state == SeedState::Complete
                            || *file > watch.seed_file_id
                    })
                    .map(|(_, file, _)| *file),
            );
            candidates.sort_unstable();
            candidates.dedup();
            let candidates: Vec<_> = candidates.into_iter().map(FileId).collect();
            let (sql, args) = matching_sql(
                &watch.query_ast,
                watch.search_phrase.as_deref(),
                Some(&candidates),
            )?;
            let matches: Vec<i64> = tx
                .prepare(&format!("{sql} ORDER BY file_id"))
                .and_then(|mut q| q.query_map(params_from_iter(args), |r| r.get(0))?.collect())
                .map_err(persistence)?;
            Ok((new_files, changed, matches))
        })?;

        let mut handle = self.0.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        // An empty read means the newest files were purged, so the cursor returns to the end.
        let next_cursor = match new_files.last() {
            Some(&id) => id,
            None => tx
                .query_row("SELECT coalesce(max(file_id),0) FROM files", [], |r| {
                    r.get::<_, i64>(0)
                })
                .map_err(persistence)?
                .min(watch.cursor),
        };
        let current = tx
            .execute(
                "UPDATE watches SET cursor_file_id=?3,dirty_cursor=?4
                 WHERE watch_id=?1 AND watch_revision=?2 AND enabled=1",
                params![
                    watch.watch_id,
                    watch.watch_revision,
                    next_cursor,
                    changed.last().map_or(watch.dirty_cursor, |c| c.0)
                ],
            )
            .map_err(persistence)?;
        if current == 0 {
            return Ok(0);
        }
        let mut found = 0;
        for id in matches {
            if insert_seen(&tx, watch.watch_id, &[id])? == 0 {
                continue;
            }
            let is_new = new_files.binary_search(&id).is_ok()
                || changed.iter().any(|(_, file, new)| *file == id && *new);
            let reason = if is_new { "new_file" } else { "new_evidence" };
            insert_item(&tx, watch, id, reason)?;
            if evaluate_permissions(&tx, FileId(id))?.visible {
                found += 1;
            }
        }
        trim_items(&tx, watch.watch_id)?;
        tx.commit().map_err(persistence)?;
        Ok(found)
    }

    /// Removes the changes that every active watch has read.
    fn prune_changes(&self) -> Result<(), ContractError> {
        self.0
            .lock()?
            .conn
            .execute(
                "DELETE FROM watch_dirty_files WHERE change_id<=coalesce(
                    (SELECT min(dirty_cursor) FROM watches WHERE enabled=1),9223372036854775807)",
                [],
            )
            .map(drop)
            .map_err(persistence)
    }
}

fn review_item(r: &Row<'_>, file_id: FileId) -> rusqlite::Result<ReviewItem> {
    Ok(ReviewItem {
        item_id: r.get(0)?,
        watch_id: r.get(1)?,
        watch_name: r.get(2)?,
        file_id,
        display_filename: r.get(4)?,
        normalized_subject: r.get(5)?,
        content_type: r.get(6)?,
        known_bytes: r.get(7)?,
        post_date_utc: r.get(8)?,
        reason: r.get(9)?,
        state: r.get(10)?,
        created_at_utc: r.get(11)?,
    })
}

fn restart(tx: &Connection, watch_id: i64) -> Result<(), ContractError> {
    tx.execute(RESTART, [watch_id]).map_err(persistence)?;
    // Files already in the inbox stay accounted for.
    tx.execute(
        "DELETE FROM watch_seen WHERE watch_id=?1 AND file_id NOT IN
            (SELECT file_id FROM review_items WHERE watch_id=?1)",
        [watch_id],
    )
    .map(drop)
    .map_err(persistence)
}

fn insert_seen(tx: &Connection, watch_id: i64, files: &[i64]) -> Result<usize, ContractError> {
    let files = serde_json::to_string(files).map_err(persistence)?;
    // Joining `files` skips a file purged since it was read.
    tx.execute(
        "INSERT OR IGNORE INTO watch_seen(file_id,watch_id)
         SELECT f.file_id,?2 FROM json_each(?1) j CROSS JOIN files f ON f.file_id=j.value",
        params![files, watch_id],
    )
    .map_err(persistence)
}

fn insert_item(
    tx: &Connection,
    watch: &WatchRow,
    file_id: i64,
    reason: &str,
) -> Result<(), ContractError> {
    tx.execute(
        "INSERT OR IGNORE INTO review_items(watch_id,file_id,watch_revision,reason,created_at_utc)
         SELECT ?1,file_id,?3,?4,unixepoch() FROM files WHERE file_id=?2",
        params![watch.watch_id, file_id, watch.watch_revision, reason],
    )
    .map(drop)
    .map_err(persistence)
}

fn trim_items(tx: &Connection, watch_id: i64) -> Result<(), ContractError> {
    let dropped = tx
        .execute(
            "DELETE FROM review_items WHERE item_id IN (
                SELECT item_id FROM review_items WHERE watch_id=?1
                ORDER BY state='new' DESC, item_id DESC LIMIT -1 OFFSET ?2)",
            params![watch_id, MAX_ITEMS_PER_WATCH as i64],
        )
        .map_err(persistence)?;
    if dropped > 0 {
        tx.execute(
            "UPDATE watches SET dropped_items=dropped_items+?2 WHERE watch_id=?1",
            params![watch_id, dropped as i64],
        )
        .map_err(persistence)?;
    }
    Ok(())
}

/// Interrupts `db` when `work` runs longer than `limit`.
pub(crate) fn with_time_limit<T>(
    db: &Connection,
    limit: Duration,
    work: impl FnOnce() -> rusqlite::Result<T>,
) -> rusqlite::Result<T> {
    let interrupt = db.get_interrupt_handle();
    let (done, finished) = std::sync::mpsc::channel::<()>();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            if finished.recv_timeout(limit) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                interrupt.interrupt();
            }
        });
        let result = work();
        drop(done);
        result
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::test_support::{add_file, count, seed_epoch, unique_temp_dir};
    use bindiggity_contracts::*;

    const BUDGET: Duration = Duration::from_secs(30);

    fn catalog(label: &str) -> SqliteCatalog {
        let catalog = SqliteCatalog::open(&unique_temp_dir(label).join("catalog")).unwrap();
        seed_epoch(&catalog);
        catalog
    }

    fn sample(name: &str) -> WatchInput {
        WatchInput {
            name: name.into(),
            query_ast: QueryAst {
                semantic_version: 1,
                content_type: ContentType::Photos,
                projection: Projection::Files,
                scope: QueryScope::FollowedGroups,
                set_gate: None,
                member_selector: Some(MemberExpr::Leaf(FieldPredicate::Contains {
                    field: AttributeKey::Filename,
                    value: "sunset".into(),
                })),
                hierarchy_keys: vec![],
                sort_keys: vec![],
                include_singletons_in_sets: true,
                hide_known_incomplete: false,
                evaluated_at_utc_secs: 0,
                timezone_offset_secs: 0,
                page_size: 50,
            },
            search_phrase: None,
            include_existing: false,
        }
    }

    fn reasons(watches: &Watches<'_>) -> Vec<(i64, String)> {
        let page = watches.inbox(None, true, None, 100).unwrap();
        let mut found: Vec<_> = page
            .items
            .into_iter()
            .map(|i| (i.file_id.get(), i.reason))
            .collect();
        found.sort();
        found
    }

    #[test]
    fn existing_results_raise_nothing_and_each_arrival_is_reported_once() {
        let c = catalog("watch_acceptance");
        let watches = Watches(&c);
        for id in 1..=10 {
            add_file(&c, id, "photos", &format!("sunset-{id}.jpg"));
        }
        watches.save(None, &sample("Sunsets")).unwrap();
        assert!(watches.evaluate(BUDGET).unwrap().is_empty());
        assert!(reasons(&watches).is_empty());

        add_file(&c, 11, "photos", "sunset-11.jpg");
        add_file(&c, 12, "photos", "sunset-12.jpg");
        add_file(&c, 13, "photos", "harbour.jpg");
        let notices = watches.evaluate(BUDGET).unwrap();
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].new_items, 2);

        // A replayed crawl batch touches the same files again.
        c.lock()
            .unwrap()
            .conn
            .execute("UPDATE files SET known_bytes=known_bytes+1", [])
            .unwrap();
        assert!(watches.evaluate(BUDGET).unwrap().is_empty());
        let expected = [(11, "new_file".to_owned()), (12, "new_file".to_owned())];
        assert_eq!(reasons(&watches), expected);
        assert_eq!(count(&c, "SELECT count(*) FROM durable_jobs"), 0);
        assert_eq!(count(&c, "SELECT count(*) FROM watch_dirty_files"), 0);
    }

    #[test]
    fn a_file_cross_posted_into_a_watched_newsgroup_is_reported_once() {
        let c = catalog("watch_cross_post");
        let run = |sql: &str| c.lock().unwrap().conn.execute_batch(sql).unwrap();
        run(
            "INSERT INTO newsgroups(group_id,group_name) VALUES(2,'alt.binaries.second');
             INSERT INTO numbering_epochs(epoch_id,endpoint_id,group_id,epoch_seq,status,created_at_utc)
                VALUES(2,1,2,1,'active',1700000000);",
        );
        let watches = Watches(&c);
        let mut input = sample("Second");
        input.query_ast.scope = QueryScope::Group(GroupId::new(2).unwrap());
        watches.save(None, &input).unwrap();
        let post = |epoch: i64, number: i64| {
            let candidate = crate::catalog::CrawlCandidate {
                message_id: Some("<sunset@example.invalid>".into()),
                raw_subject: "sunset.jpg".into(),
                sender: Some("poster@example.invalid".into()),
                post_date_utc: Some(1),
                declared_bytes: Some(100),
                article_number: number,
                observed_at_utc: 1,
                filename: Some("sunset.jpg".into()),
                base_subject: "sunset.jpg".into(),
                content_type: ContentType::Photos,
                part_number: 1,
                total_parts: 1,
                range_start: 0,
                range_end: 100,
            };
            let range = [(number as u64, number as u64, "processed")];
            c.ingest_crawl_subranges(EpochId::new(epoch).unwrap(), &range, &[candidate])
                .unwrap();
        };
        post(1, 1);
        assert!(watches.evaluate(BUDGET).unwrap().is_empty());
        post(2, 7);
        assert_eq!(watches.evaluate(BUDGET).unwrap().len(), 1);
        post(2, 7);
        post(2, 8);
        assert!(watches.evaluate(BUDGET).unwrap().is_empty());
        assert_eq!(count(&c, "SELECT count(*) FROM files"), 1);
        assert_eq!(count(&c, "SELECT count(*) FROM review_items"), 1);
    }

    #[test]
    fn later_evidence_on_an_old_file_is_reported_as_new_evidence() {
        let c = catalog("watch_evidence");
        let watches = Watches(&c);
        add_file(&c, 1, "photos", "unnamed.bin");
        watches.save(None, &sample("Sunsets")).unwrap();
        watches.evaluate(BUDGET).unwrap();
        c.lock()
            .unwrap()
            .conn
            .execute(
                "UPDATE files SET display_filename='sunset.jpg' WHERE file_id=1",
                [],
            )
            .unwrap();
        assert_eq!(watches.evaluate(BUDGET).unwrap()[0].new_items, 1);
        assert_eq!(reasons(&watches), [(1, "new_evidence".to_owned())]);
    }

    #[test]
    fn a_file_that_joins_a_watched_set_later_is_reported() {
        let c = catalog("watch_sets");
        let watches = Watches(&c);
        let run = |sql: &str| c.lock().unwrap().conn.execute_batch(sql).unwrap();
        run(
            "INSERT INTO sets(set_id,content_type,created_revision) VALUES(1,'photos',1),(2,'photos',1)",
        );
        let mut input = sample("One set");
        input.query_ast.scope = QueryScope::Set(SetId::new(1).unwrap());
        watches.save(None, &input).unwrap();
        for id in 1..=3 {
            add_file(&c, id, "photos", &format!("sunset-{id}.jpg"));
        }
        assert!(watches.evaluate(BUDGET).unwrap().is_empty());

        run(
            "INSERT INTO set_members(set_id,file_id,ordinal,origin) VALUES(1,1,1,'inferred'),(2,2,1,'inferred')",
        );
        assert_eq!(watches.evaluate(BUDGET).unwrap()[0].new_items, 1);
        run("UPDATE set_members SET set_id=1,ordinal=2 WHERE file_id=2");
        assert_eq!(watches.evaluate(BUDGET).unwrap()[0].new_items, 1);
        let found: Vec<_> = reasons(&watches).into_iter().map(|(id, _)| id).collect();
        assert_eq!(found, [1, 2]);
    }

    #[test]
    fn a_file_known_only_from_an_nzb_reaches_a_watch_on_its_newsgroup() {
        let c = catalog("watch_nzb");
        let watches = Watches(&c);
        watches.save(None, &sample("Sunsets")).unwrap();
        let nzb = r#"<?xml version="1.0"?><nzb xmlns="http://www.newzbin.com/DTD/2003/nzb">
            <file poster="p@example.invalid" date="1700000000" subject="&quot;sunset.jpg&quot; yEnc (1/1)">
            <groups><group>alt.binaries.test</group></groups>
            <segments><segment bytes="100" number="1">sunset@example.invalid</segment></segments>
            </file></nzb>"#;
        crate::nzb::import_nzb_into_catalog(&c, nzb.as_bytes(), None).unwrap();
        assert_eq!(watches.evaluate(BUDGET).unwrap()[0].new_items, 1);
    }

    #[test]
    fn a_reused_file_id_counts_as_a_new_file() {
        let c = catalog("watch_reuse");
        let watches = Watches(&c);
        add_file(&c, 1, "photos", "sunset-old.jpg");
        watches.save(None, &sample("Sunsets")).unwrap();
        watches.evaluate(BUDGET).unwrap();
        c.lock()
            .unwrap()
            .conn
            .execute_batch(
                "DELETE FROM file_segments; DELETE FROM files; DELETE FROM article_locations;
                 DELETE FROM articles;",
            )
            .unwrap();
        add_file(&c, 1, "photos", "sunset-new.jpg");
        assert_eq!(watches.evaluate(BUDGET).unwrap()[0].new_items, 1);
        assert_eq!(reasons(&watches), [(1, "new_file".to_owned())]);
    }

    #[test]
    fn include_existing_lists_old_matches_without_a_notice() {
        let c = catalog("watch_existing");
        let watches = Watches(&c);
        add_file(&c, 1, "photos", "sunset.jpg");
        let input = WatchInput {
            include_existing: true,
            search_phrase: Some("sunset".into()),
            ..sample("Sunsets")
        };
        watches.save(None, &input).unwrap();
        assert!(watches.evaluate(BUDGET).unwrap().is_empty());
        assert_eq!(reasons(&watches), [(1, "existing".to_owned())]);
    }

    #[test]
    fn edits_and_restarts_keep_reported_files_quiet() {
        let c = catalog("watch_edit");
        let watches = Watches(&c);
        let id = watches.save(None, &sample("Sunsets")).unwrap();
        watches.evaluate(BUDGET).unwrap();
        add_file(&c, 1, "photos", "sunset.jpg");
        assert_eq!(watches.evaluate(BUDGET).unwrap().len(), 1);

        let mut wider = sample("Everything");
        wider.query_ast.member_selector = None;
        watches.save(Some(id), &wider).unwrap();
        assert_eq!(watches.get(id).unwrap().unwrap().watch_revision, 2);
        assert!(watches.evaluate(BUDGET).unwrap().is_empty());

        assert!(watches.set_enabled(id, false).unwrap());
        add_file(&c, 2, "photos", "while-off.jpg");
        assert!(watches.evaluate(BUDGET).unwrap().is_empty());
        assert!(watches.set_enabled(id, true).unwrap());
        assert!(watches.evaluate(BUDGET).unwrap().is_empty());
        add_file(&c, 3, "photos", "after.jpg");
        assert_eq!(watches.evaluate(BUDGET).unwrap()[0].new_items, 1);
        assert_eq!(reasons(&watches).len(), 2);
    }

    #[test]
    fn hidden_matches_stay_out_of_notices_and_the_inbox_until_unhidden() {
        let c = catalog("watch_hidden");
        let watches = Watches(&c);
        watches.save(None, &sample("Sunsets")).unwrap();
        watches.evaluate(BUDGET).unwrap();
        add_file(&c, 1, "photos", "sunset.jpg");
        let rule =
            "INSERT INTO policy_rules(axis,target_kind,target_id) VALUES('hide','logical_file',1)";
        c.lock().unwrap().conn.execute(rule, []).unwrap();
        assert!(watches.evaluate(BUDGET).unwrap().is_empty());
        assert!(reasons(&watches).is_empty());
        c.lock()
            .unwrap()
            .conn
            .execute("DELETE FROM policy_rules", [])
            .unwrap();
        assert!(watches.evaluate(BUDGET).unwrap().is_empty());
        assert_eq!(reasons(&watches).len(), 1);
    }

    #[test]
    fn the_inbox_is_bounded_and_drops_reviewed_items_first() {
        let c = catalog("watch_bounded");
        let watches = Watches(&c);
        let id = watches.save(None, &sample("Sunsets")).unwrap();
        watches.evaluate(BUDGET).unwrap();
        for file in 1..=3 {
            add_file(&c, file, "photos", "sunset.jpg");
        }
        watches.evaluate(BUDGET).unwrap();
        let page = watches.inbox(Some(id), false, None, 2).unwrap();
        assert_eq!(page.items.len(), 2);
        let rest = watches.inbox(Some(id), false, page.next_before, 2).unwrap();
        assert_eq!(rest.items.len(), 1);
        assert_eq!(rest.next_before, None);
        // Only the newest item is reviewed, so it goes before the two older unread ones.
        let newest = page.items[0].item_id;
        assert_eq!(watches.mark_reviewed(None, &[newest]).unwrap(), 1);
        for file in 4..=(MAX_ITEMS_PER_WATCH as i64 + 1) {
            add_file(&c, file, "photos", "sunset.jpg");
        }
        watches.evaluate(BUDGET).unwrap();
        let left = format!("SELECT count(*) FROM review_items WHERE item_id={newest}");
        assert_eq!(count(&c, &left), 0);
        assert_eq!(
            count(&c, "SELECT count(*) FROM review_items"),
            MAX_ITEMS_PER_WATCH as i64
        );
        assert_eq!(watches.get(id).unwrap().unwrap().dropped_items, 1);
    }

    #[test]
    fn a_candidate_batch_is_read_by_primary_key() {
        let c = catalog("watch_plan");
        let input = sample("Sunsets");
        let (sql, args) = matching_sql(
            &input.query_ast,
            Some("sunset"),
            Some(&[FileId(1), FileId(2)]),
        )
        .unwrap();
        let plan: Vec<String> = c
            .with_reader(|db| {
                db.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                    .and_then(|mut q| q.query_map(params_from_iter(args), |r| r.get(3))?.collect())
                    .map_err(persistence)
            })
            .unwrap();
        assert!(
            plan.iter()
                .any(|step| step.contains("SEARCH raw USING INTEGER PRIMARY KEY")),
            "{plan:#?}"
        );
        assert!(!plan.iter().any(|step| step.starts_with("SCAN raw")));
    }
}
