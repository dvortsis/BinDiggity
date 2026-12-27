//! NZB files as a type of their own, for catalogs from when they counted as archives.
//!
//! The migration changes nothing but the text of the schema and the stored searches and rules,
//! so a start stays short. The files follow later, in short steps between which crawls and
//! downloads can go on.

use super::auto_grouping::Retyping;
use super::repository::{persistence, publication};
use super::{SqliteCatalog, content_type_name};
use bindiggity_contracts::{
    AttributeKey, ContentType, ContractError, FieldPredicate, MemberExpr, QueryAst,
};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::time::Instant;

/// The number of the migration that this module runs.
pub(super) const MIGRATION: i64 = 22;

const OLD_TYPES: &str = "CHECK (content_type IN ('photos', 'videos', 'archives', 'unidentified'))";
const NEW_TYPES: &str =
    "CHECK (content_type IN ('photos', 'videos', 'archives', 'unidentified', 'nzb'))";
const OLD_KINDS: &str = "CHECK (kind BETWEEN 0 AND 3)";
const NEW_KINDS: &str = "CHECK (kind BETWEEN 0 AND 4)";
const OLD_NUMBERS: &str = "WHEN 'archives' THEN 2 ELSE 3 END";
const NEW_NUMBERS: &str = "WHEN 'archives' THEN 2 WHEN 'nzb' THEN 4 ELSE 3 END";

/// Every place that migration 22 changes: the table or trigger, the old text, the new text, and
/// how often it is there.
const PLACES: [(&str, &str, &str, usize); 13] = [
    ("files", OLD_TYPES, NEW_TYPES, 1),
    ("sets", OLD_TYPES, NEW_TYPES, 1),
    ("file_groups", OLD_KINDS, NEW_KINDS, 1),
    ("group_file_counts", OLD_KINDS, NEW_KINDS, 1),
    ("file_groups_segment_insert", OLD_NUMBERS, NEW_NUMBERS, 1),
    ("file_groups_location_insert", OLD_NUMBERS, NEW_NUMBERS, 1),
    ("file_groups_segment_delete", OLD_NUMBERS, NEW_NUMBERS, 1),
    ("file_groups_location_delete", OLD_NUMBERS, NEW_NUMBERS, 1),
    ("file_groups_file_update", OLD_NUMBERS, NEW_NUMBERS, 2),
    ("file_groups_segment_update", OLD_NUMBERS, NEW_NUMBERS, 2),
    ("file_groups_location_update", OLD_NUMBERS, NEW_NUMBERS, 2),
    ("file_groups_nzb_insert", OLD_NUMBERS, NEW_NUMBERS, 1),
    ("file_groups_newsgroup_insert", OLD_NUMBERS, NEW_NUMBERS, 1),
];

/// What the catalog says it is made of, by name.
fn schema(db: &Connection) -> rusqlite::Result<BTreeMap<String, String>> {
    db.prepare("SELECT name,sql FROM sqlite_schema WHERE sql IS NOT NULL")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect()
}

/// Runs migration 22. A schema that differs anywhere from what it expects is left as it is.
pub(super) fn migrate(tx: &Transaction<'_>, sql: &str) -> Result<(), ContractError> {
    let mut expected = schema(tx).map_err(persistence)?;
    for (name, old, new, times) in PLACES {
        let text = expected.get_mut(name).ok_or_else(|| {
            persistence(format!(
                "the catalog was not changed: it has no {name}, which it should have"
            ))
        })?;
        if text.matches(old).count() != times {
            return Err(persistence(format!(
                "the catalog was not changed: {name} differs from what this version expects"
            )));
        }
        *text = text.replace(old, new);
    }
    // The setting outlives the transaction, so it is always taken back.
    let run = tx.execute_batch(sql);
    let reset = || tx.execute_batch("PRAGMA writable_schema=RESET");
    reset().map_err(persistence)?;
    let check = || -> rusqlite::Result<bool> {
        run?;
        // Tells every connection to read the schema again.
        let version: i64 = tx.query_row("PRAGMA schema_version", [], |r| r.get(0))?;
        tx.execute_batch(&format!("PRAGMA schema_version={}", version + 1))?;
        Ok(schema(tx)? == expected)
    };
    match check() {
        Ok(true) => update_stored(tx).map_err(persistence),
        other => {
            reset().map_err(persistence)?;
            Err(match other {
                Err(err) => persistence(err),
                _ => persistence("the catalog's schema could not be changed for NZB files"),
            })
        }
    }
}

/// Stored rules go on to cover the files that they covered, and searches that only look for NZB
/// files go on to find them.
fn update_stored(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    let change = |table: &str, id: &str, column: &str, update: fn(&str) -> Option<String>| {
        let rows: Vec<(i64, String)> = tx
            .prepare(&format!(
                "SELECT {id},{column} FROM {table} WHERE {column} LIKE '%archives%'"
            ))?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (row, json) in rows {
            if let Some(json) = update(&json) {
                tx.execute(
                    &format!("UPDATE {table} SET {column}=?1 WHERE {id}=?2"),
                    params![json, row],
                )?;
            }
        }
        rusqlite::Result::Ok(())
    };
    change("policy_rules", "rule_id", "predicate_json", update_rule)?;
    change(
        "saved_searches",
        "search_id",
        "query_ast_json",
        update_search,
    )?;
    change(
        "virtual_scopes",
        "scope_id",
        "query_ast_json",
        update_search,
    )?;
    change("watches", "watch_id", "query_ast_json", update_search)
}

/// The rule for "archives" from before, as one for archives and NZB files. `None` if nothing in
/// it depends on that.
pub(crate) fn update_rule(json: &str) -> Option<String> {
    let mut expr: MemberExpr = serde_json::from_str(json).ok()?;
    if !cover_nzb(&mut expr) {
        return None;
    }
    serde_json::to_string(&expr).ok()
}

pub(crate) fn update_search(json: &str) -> Option<String> {
    let mut ast: QueryAst = serde_json::from_str(json).ok()?;
    if !update_ast(&mut ast) {
        return None;
    }
    serde_json::to_string(&ast).ok()
}

/// A search is for one type. One for archives that asks for .nzb files is now for that type.
pub(crate) fn update_ast(ast: &mut QueryAst) -> bool {
    let Some(selector) = &mut ast.member_selector else {
        return false;
    };
    if ast.content_type != ContentType::Archives || !wants_nzb(selector) {
        return false;
    }
    cover_nzb(selector);
    ast.content_type = ContentType::Nzb;
    true
}

/// Lets each condition that holds for archives hold for NZB files too.
fn cover_nzb(expr: &mut MemberExpr) -> bool {
    use FieldPredicate::{Contains, Eq, NoneInCollection};
    match expr {
        MemberExpr::And(all) | MemberExpr::Or(all) => {
            all.iter_mut().fold(false, |any, e| cover_nzb(e) | any)
        }
        MemberExpr::Not(inner) => cover_nzb(inner),
        MemberExpr::Leaf(leaf) => {
            let field = AttributeKey::ContentType;
            let value = "nzb".to_owned();
            let name = content_type_name(ContentType::Archives);
            let archives = |v: &str| v == name;
            let (also, any) = match leaf {
                Eq { field: f, value: v } if *f == field && archives(v) => {
                    (Eq { field, value }, true)
                }
                Contains { field: f, value: v } if *f == field && name.contains(v.as_str()) => {
                    (Eq { field, value }, true)
                }
                NoneInCollection { field: f, value: v } if *f == field && archives(v) => {
                    (NoneInCollection { field, value }, false)
                }
                _ => return false,
            };
            let both = vec![MemberExpr::Leaf(leaf.clone()), MemberExpr::Leaf(also)];
            *expr = if any {
                MemberExpr::Or(both)
            } else {
                MemberExpr::And(both)
            };
            true
        }
    }
}

/// Whether nothing but NZB files can match, going by the extension or the end of the name.
fn wants_nzb(expr: &MemberExpr) -> bool {
    use FieldPredicate::{Contains, Eq, Matches};
    match expr {
        MemberExpr::And(all) => all.iter().any(wants_nzb),
        MemberExpr::Or(any) => !any.is_empty() && any.iter().all(wants_nzb),
        MemberExpr::Not(_) => false,
        MemberExpr::Leaf(
            Eq { field, value } | Contains { field, value } | Matches { field, value },
        ) => {
            let value = value.trim_matches('*').to_ascii_lowercase();
            match field {
                AttributeKey::Extension => value.trim_start_matches('.') == "nzb",
                AttributeKey::Filename => value.ends_with(".nzb"),
                _ => false,
            }
        }
        MemberExpr::Leaf(_) => false,
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct NzbStep {
    /// Files that are now NZB files.
    pub moved: usize,
    /// Files that stay archives, because the user put them into a set with other archives.
    pub kept: usize,
    /// The last file that was looked at. The next step goes on after it.
    pub last: i64,
    pub finished: bool,
}

/// The files among `ids` that the user has in sets, with the sets and files that hang together
/// with them. Only a set of nothing but NZB files can change its type.
struct UserSets {
    /// Files and sets that change together.
    files: BTreeSet<i64>,
    sets: BTreeSet<i64>,
    kept: HashSet<i64>,
}

fn user_sets(tx: &Transaction<'_>, ids: &[i64]) -> rusqlite::Result<UserSets> {
    let mut found = UserSets {
        files: ids.iter().copied().collect(),
        sets: BTreeSet::new(),
        kept: HashSet::new(),
    };
    let mut seen = HashSet::new();
    let mut members = tx.prepare_cached(
        "SELECT f.file_id,f.content_type='archives' AND f.extension IS 'nzb'
         FROM set_members m CROSS JOIN files f ON f.file_id=m.file_id WHERE m.set_id=?",
    )?;
    for &id in ids {
        if !seen.insert(id) {
            continue;
        }
        let (mut files, mut sets) = (vec![id], BTreeSet::new());
        let (mut at, mut only_nzb) = (0, true);
        while let Some(&file) = files.get(at) {
            at += 1;
            for set in Retyping::user_sets_of(tx, "archives", file)? {
                if !sets.insert(set) {
                    continue;
                }
                let mut rows = members.query([set])?;
                while let Some(row) = rows.next()? {
                    let member = row.get(0)?;
                    if !row.get::<_, bool>(1)? {
                        only_nzb = false;
                    } else if seen.insert(member) {
                        files.push(member);
                    }
                }
            }
        }
        if only_nzb {
            found.files.extend(files);
            found.sets.extend(sets);
        } else {
            for file in files {
                found.files.remove(&file);
                found.kept.insert(file);
            }
        }
    }
    Ok(found)
}

impl SqliteCatalog {
    /// Gives the next known .nzb files after `after` their type, in one short transaction. It
    /// takes at most `limit` files, and fewer on a slow drive. Stopping between steps loses
    /// nothing, and once all are done, finding that out is one look into an index.
    pub fn nzb_step(&self, after: i64, limit: usize) -> Result<NzbStep, ContractError> {
        let limit = limit.min(self.nzb_pace.next()).max(1);
        let ids: Vec<i64> = self.with_reader(|db| {
            db.prepare_cached(
                "SELECT file_id FROM files INDEXED BY idx_files_browse_ext
                 WHERE content_type='archives' AND content_type<>'unidentified'
                   AND extension='nzb' AND file_id>?1 ORDER BY file_id LIMIT ?2",
            )
            .and_then(|mut q| {
                q.query_map(params![after, limit as i64], |r| r.get(0))?
                    .collect()
            })
            .map_err(persistence)
        })?;
        let Some(&last) = ids.last() else {
            return Ok(NzbStep {
                last: after,
                finished: true,
                ..Default::default()
            });
        };
        let mut handle = self.lock_after_others()?;
        let began = Instant::now();
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let revision = publication(&tx)
            .map_err(persistence)?
            .catalog_revision
            .checked_add(1)
            .ok_or_else(|| persistence("catalog revision overflow"))?;
        let found = user_sets(&tx, &ids).map_err(persistence)?;
        let mut sets = Retyping::new(&tx, revision, "archives", "nzb")?;
        let mut moved = 0;
        {
            let mut update = tx
                .prepare(
                    "UPDATE files SET content_type='nzb'
                     WHERE file_id=?1 AND content_type='archives'",
                )
                .map_err(persistence)?;
            for &set in &found.sets {
                sets.change_set(set)?;
            }
            for &file in &found.files {
                // Another write may have removed it meanwhile.
                let known = tx
                    .query_row(
                        "SELECT 1 FROM files WHERE file_id=?1 AND content_type='archives'",
                        [file],
                        |_| Ok(()),
                    )
                    .optional()
                    .map_err(persistence)?;
                if known.is_some() {
                    sets.leave(file)?;
                    moved += update.execute([file]).map_err(persistence)?;
                    sets.arrive(file)?;
                }
            }
        }
        sets.finish()?;
        if moved > 0 {
            tx.execute(
                "UPDATE catalog_meta SET catalog_revision=? WHERE id=1",
                [revision],
            )
            .map_err(persistence)?;
        }
        tx.commit().map_err(persistence)?;
        self.nzb_pace.took(ids.len(), began.elapsed());
        Ok(NzbStep {
            moved,
            kept: found.kept.len(),
            last,
            finished: false,
        })
    }
}

#[cfg(test)]
#[path = "nzb_files_tests.rs"]
mod tests;
