//! Sets that the user puts together from files of their choice.
//!
//! Automatic grouping takes no file out of such a set and puts none of its files elsewhere,
//! because the user confirmed the set (`KEPT_SET`).
use super::SqliteCatalog;
use super::auto_grouping::{MAX_SET_FILES, leave_automatic_sets, regroup_files};
use super::grouping_ops::{alloc_monotonic_ids, delete_set, parse_stored_key};
use super::repository::{persistence, publication};
use crate::grouping::{Evidence, GroupKey, sort_members, subject_pattern};
use bindiggity_contracts::{ContentType, ContractError, FileId, QueryPublicationMeta, SetId};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

/// A set that a file belongs to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FileSet {
    pub set_id: SetId,
    pub title: Option<String>,
    pub content_type: ContentType,
    /// Put together by the user, not found automatically.
    pub hand_made: bool,
    /// The files that can be browsed, and which of them this one is, from 1.
    pub files: u64,
    pub position: u64,
}

fn invalid(message: impl Into<String>) -> ContractError {
    ContractError::InvalidQuery(message.into())
}

fn hand_made(key: Option<&str>) -> bool {
    key.is_none_or(|key| key.starts_with("manual:"))
}

/// The content type of these files, which must be the same for all, and what sorts them.
fn read_files(
    tx: &Transaction<'_>,
    ids: &BTreeSet<FileId>,
) -> Result<(String, BTreeMap<FileId, Evidence>), ContractError> {
    let mut stmt = tx
        .prepare(
            "SELECT content_type,display_filename,normalized_subject,normalized_sender
             FROM files WHERE file_id=?",
        )
        .map_err(persistence)?;
    let mut kind: Option<String> = None;
    let mut files = BTreeMap::new();
    for &id in ids {
        let (found, evidence) = stmt
            .query_row([id.get()], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    Evidence {
                        collection_id: None,
                        filename: r.get(1)?,
                        subject: r.get(2)?,
                        sender: r.get(3)?,
                    },
                ))
            })
            .optional()
            .map_err(persistence)?
            .ok_or_else(|| invalid("some of these files are no longer in the catalog"))?;
        if kind.get_or_insert_with(|| found.clone()) != &found {
            return Err(invalid(
                "a set holds files of one kind: photos, videos, archives or other files",
            ));
        }
        files.insert(id, evidence);
    }
    let kind = kind.ok_or_else(|| invalid("choose at least one file"))?;
    Ok((kind, files))
}

/// The title that all of these files have in their subjects.
fn shared_title(files: &BTreeMap<FileId, Evidence>) -> Option<String> {
    let mut titles = files
        .values()
        .map(|e| subject_pattern(e.subject.as_deref(), e.filename.as_deref()));
    let first = titles.next()??;
    titles
        .all(|title| title.as_ref() == Some(&first))
        .then_some(first)
}

fn insert_members(
    tx: &Transaction<'_>,
    set: i64,
    members: &[(i64, FileId)],
) -> Result<(), ContractError> {
    let first = alloc_monotonic_ids(tx, "membership_id", members.len())?;
    let mut insert = tx
        .prepare(
            "INSERT INTO set_members(membership_id,set_id,file_id,ordinal,origin,membership_revision)
             VALUES(?,?,?,?,'user_confirmed',1)",
        )
        .map_err(persistence)?;
    for (membership, (ordinal, file)) in (first..).zip(members) {
        insert
            .execute(params![membership, set, file.get(), ordinal])
            .map_err(persistence)?;
    }
    Ok(())
}

impl SqliteCatalog {
    /// Changes sets in one transaction that publishes one revision.
    fn change_sets<T>(
        &self,
        change: impl FnOnce(&Transaction<'_>, i64) -> Result<T, ContractError>,
    ) -> Result<(T, QueryPublicationMeta), ContractError> {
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
        let value = change(&tx, revision)?;
        tx.execute(
            "UPDATE catalog_meta SET catalog_revision=? WHERE id=1",
            [revision],
        )
        .map_err(persistence)?;
        let meta = publication(&tx).map_err(persistence)?;
        tx.commit().map_err(persistence)?;
        self.aggregates.edited();
        Ok((value, meta))
    }

    /// Puts files together into a new set. They leave the sets that were found automatically,
    /// and stay in others that the user made. Without a title the set gets the one that all
    /// files have in their subjects.
    pub fn create_set(
        &self,
        file_ids: &[FileId],
        title: Option<&str>,
        tag: Option<&str>,
    ) -> Result<(SetId, QueryPublicationMeta), ContractError> {
        let ids: BTreeSet<FileId> = file_ids.iter().copied().collect();
        if ids.len() > MAX_SET_FILES {
            return Err(invalid(format!(
                "a set holds at most {MAX_SET_FILES} files"
            )));
        }
        self.change_sets(|tx, revision| {
            let (kind, files) = read_files(tx, &ids)?;
            let title = title
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_owned)
                .or_else(|| shared_title(&files));
            let set = alloc_monotonic_ids(tx, "set_id", 1)?;
            tx.execute(
                "INSERT INTO sets(set_id,title,content_type,set_tag,user_confirmed,created_revision) VALUES(?,?,?,?,1,?)",
                params![set, title, kind, tag.map(str::trim).filter(|t| !t.is_empty()), revision],
            )
            .and_then(|_| {
                tx.execute(
                    "INSERT INTO set_group_keys(set_id,group_key) VALUES(?,?)",
                    params![set, format!("manual:{set}")],
                )
            })
            .map_err(persistence)?;
            let mut members: Vec<FileId> = ids.iter().copied().collect();
            let by_name = GroupKey::SenderTitle(String::new(), String::new());
            sort_members(&mut members, &by_name, &[], &files);
            let members: Vec<_> = (1i64..).zip(members).collect();
            insert_members(tx, set, &members)?;
            leave_automatic_sets(tx, revision, &kind, &ids, set)?;
            Ok(SetId(set))
        })
    }

    /// Adds files to a set, which automatic grouping then never takes apart. In a set that the
    /// user arranged they come last. Returns how many were not in it before.
    pub fn add_set_members(
        &self,
        set_id: SetId,
        file_ids: &[FileId],
    ) -> Result<(usize, QueryPublicationMeta), ContractError> {
        let ids: BTreeSet<FileId> = file_ids.iter().copied().collect();
        let set = set_id.get();
        self.change_sets(|tx, revision| {
            let (kind, arranged, key) = tx
                .query_row(
                    "SELECT s.content_type,s.sequence_locked,k.group_key FROM sets s
                     LEFT JOIN set_group_keys k ON k.set_id=s.set_id WHERE s.set_id=?",
                    [set],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, bool>(1)?,
                            r.get::<_, Option<String>>(2)?,
                        ))
                    },
                )
                .optional()
                .map_err(persistence)?
                .ok_or_else(|| invalid("this set no longer exists"))?;
            let old: Vec<(FileId, i64)> = tx
                .prepare(
                    "SELECT file_id,ordinal FROM set_members WHERE set_id=? ORDER BY ordinal,membership_id",
                )
                .and_then(|mut q| {
                    q.query_map([set], |r| Ok((FileId(r.get(0)?), r.get(1)?)))?
                        .collect()
                })
                .map_err(persistence)?;
            let present: BTreeSet<FileId> = old.iter().map(|m| m.0).collect();
            let new: BTreeSet<FileId> = ids.difference(&present).copied().collect();
            if present.len() + new.len() > MAX_SET_FILES {
                return Err(invalid(format!("a set holds at most {MAX_SET_FILES} files")));
            }
            let all: BTreeSet<FileId> = ids.union(&present).copied().collect();
            let (found, files) = read_files(tx, &all)?;
            if found != kind {
                return Err(invalid(format!("this set holds only {kind}")));
            }
            tx.execute("UPDATE sets SET user_confirmed=1 WHERE set_id=?", [set])
                .map_err(persistence)?;
            let order = (key.as_deref())
                .and_then(|key| parse_stored_key(&kind, key))
                .unwrap_or_else(|| GroupKey::SenderTitle(String::new(), String::new()));
            let before: Vec<FileId> = if arranged {
                old.iter().map(|m| m.0).collect()
            } else {
                Vec::new()
            };
            let mut members: Vec<FileId> = all.iter().copied().collect();
            sort_members(&mut members, &order, &before, &files);
            let places: BTreeMap<FileId, i64> = old.into_iter().collect();
            let mut added = Vec::with_capacity(new.len());
            {
                let mut moved = tx
                    .prepare(
                        "UPDATE set_members SET ordinal=?,membership_revision=membership_revision+1
                         WHERE set_id=? AND file_id=?",
                    )
                    .map_err(persistence)?;
                for (ordinal, file) in (1i64..).zip(members) {
                    match places.get(&file) {
                        None => added.push((ordinal, file)),
                        Some(&at) if at != ordinal => {
                            moved
                                .execute(params![ordinal, set, file.get()])
                                .map_err(persistence)?;
                        }
                        Some(_) => {}
                    }
                }
            }
            insert_members(tx, set, &added)?;
            if let Some(key) = key {
                // The user changed their mind about files that they once removed.
                let mut forgive = tx
                    .prepare("DELETE FROM grouping_rejections WHERE group_key=? AND file_id=?")
                    .map_err(persistence)?;
                for file in &new {
                    forgive
                        .execute(params![key, file.get()])
                        .map_err(persistence)?;
                }
            }
            leave_automatic_sets(tx, revision, &kind, &new, set)?;
            Ok(new.len())
        })
    }

    /// Ends a set that the user made. Its files stay in the catalog and go back to the sets
    /// that are found automatically.
    pub fn dissolve_set(&self, set_id: SetId) -> Result<QueryPublicationMeta, ContractError> {
        let set = set_id.get();
        self.change_sets(|tx, revision| {
            let key = tx
                .query_row(
                    "SELECT k.group_key FROM sets s LEFT JOIN set_group_keys k ON k.set_id=s.set_id
                     WHERE s.set_id=?",
                    [set],
                    |r| r.get::<_, Option<String>>(0),
                )
                .optional()
                .map_err(persistence)?
                .ok_or_else(|| invalid("this set no longer exists"))?;
            if !hand_made(key.as_deref()) {
                return Err(invalid("only a set that you made can be taken apart"));
            }
            let files: Vec<FileId> = tx
                .prepare("SELECT file_id FROM set_members WHERE set_id=?")
                .and_then(|mut q| q.query_map([set], |r| r.get(0).map(FileId))?.collect())
                .map_err(persistence)?;
            tx.execute(
                "DELETE FROM bookmarks WHERE target_kind='set' AND target_id=?",
                [set],
            )
            .map_err(persistence)?;
            delete_set(tx, set)?;
            regroup_files(tx, revision, &files)
        })
        .map(|((), meta)| meta)
    }

    /// The sets that a file belongs to, those that the user made first.
    pub fn sets_of_file(&self, file_id: FileId) -> Result<Vec<FileSet>, ContractError> {
        let shown = |m: &str, f: &str| {
            format!(
                "f.content_type=s.content_type AND NOT EXISTS (
                    SELECT 1 FROM policy_rules p WHERE p.enabled AND p.axis IN ('hide','block') AND (
                        (p.target_kind='logical_file' AND p.target_id={f}) OR
                        (p.target_kind='membership' AND p.target_id={m}) OR
                        (p.target_kind='real_set' AND p.target_id=s.set_id)))"
            )
        };
        let sql = format!(
            "SELECT s.set_id,s.title,s.content_type,k.group_key,count(*),
                sum((o.ordinal,o.membership_id)<=(m.ordinal,m.membership_id)),
                total(o.membership_id=m.membership_id)
             FROM set_members m JOIN sets s ON s.set_id=m.set_id
             LEFT JOIN set_group_keys k ON k.set_id=s.set_id
             JOIN set_members o ON o.set_id=m.set_id JOIN files f ON f.file_id=o.file_id
             WHERE m.file_id=? AND {}
             GROUP BY s.set_id",
            shown("o.membership_id", "o.file_id")
        );
        let reader = self.checkout_reader()?;
        let mut sets: Vec<FileSet> = Vec::new();
        let mut stmt = reader.prepare(&sql).map_err(persistence)?;
        let mut rows = stmt.query([file_id.get()]).map_err(persistence)?;
        while let Some(row) = rows.next().map_err(persistence)? {
            // A hidden file has no place among the others.
            if row.get::<_, f64>(6).map_err(persistence)? == 0.0 {
                continue;
            }
            let key: Option<String> = row.get(3).map_err(persistence)?;
            sets.push(FileSet {
                set_id: SetId(row.get(0).map_err(persistence)?),
                title: row.get(1).map_err(persistence)?,
                content_type: super::read::content_type(row).map_err(persistence)?,
                hand_made: hand_made(key.as_deref()),
                files: row.get::<_, i64>(4).map_err(persistence)? as u64,
                position: row.get::<_, i64>(5).map_err(persistence)? as u64,
            });
        }
        sets.sort_by_key(|s| (!s.hand_made, s.set_id.get()));
        Ok(sets)
    }
}

#[cfg(test)]
#[path = "hand_made_sets_tests.rs"]
mod tests;
