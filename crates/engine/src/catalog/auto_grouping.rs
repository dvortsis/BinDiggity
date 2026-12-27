//! Keeps sets up to date as files arrive.
//!
//! Every file is looked at once, in file ID order and in short steps. A step stores the
//! grouping keys of its files and works out again only the sets that share one of them,
//! by the same rules as a full refresh (`grouping_ops.rs`).

use super::SqliteCatalog;
use super::grouping_ops::{
    KEPT_SET, alloc_monotonic_ids, cleanup_deleted_membership_policy, delete_set, parse_stored_key,
    stored_key,
};
use super::repository::{persistence, publication};
use crate::grouping::{Evidence, GroupKey, keys, sort_members};
use crate::settings;
use bindiggity_contracts::{ContractError, FileId};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::time::Instant;

/// More files than this with the same key are left as they are. Nobody pages through such
/// a set, and each new member would mean reading all of them again.
pub const MAX_SET_FILES: usize = 100_000;

/// The version of the rules that this catalog was grouped by. File IDs and sets belong to
/// one catalog, so settings backups leave it out.
pub(crate) const RULES_KEY: &str = "catalog_grouping_rules";
/// Raise this when `grouping::keys` gives other keys. Every file is then looked at again.
const RULES: u32 = 3;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GroupingStep {
    /// Files that were looked at.
    pub files: usize,
    /// Whether any set changed.
    pub changed: bool,
    /// No file is waiting.
    pub finished: bool,
}

/// A key and the content type it belongs to. Sorts by strength within a type.
type TypedKey = (String, GroupKey);

fn hash(stored_key: &str) -> i64 {
    let digest = blake3::hash(stored_key.as_bytes());
    let mut first = [0; 8];
    first.copy_from_slice(&digest.as_bytes()[..8]);
    i64::from_le_bytes(first)
}

/// Drops the keys of files that are about to be deleted. `ids` selects their IDs.
pub(crate) fn forget_files(tx: &Connection, ids: &str) -> Result<(), ContractError> {
    let sql = format!(
        "SELECT file_id,content_type,display_filename,normalized_subject,normalized_sender
         FROM files WHERE file_id IN ({ids})"
    );
    let mut files = tx.prepare(&sql).map_err(persistence)?;
    let mut rows = files.query([]).map_err(persistence)?;
    let mut delete = tx
        .prepare("DELETE FROM grouping_keys WHERE key=? AND file_id=?")
        .map_err(persistence)?;
    while let Some(row) = rows.next().map_err(persistence)? {
        let (id, kind, evidence) = read_file(row).map_err(persistence)?;
        for key in keys(&evidence) {
            delete
                .execute(params![hash(&stored_key(&kind, &key)), id.get()])
                .map_err(persistence)?;
        }
    }
    Ok(())
}

fn read_file(row: &rusqlite::Row<'_>) -> rusqlite::Result<FileEvidence> {
    Ok((
        FileId(row.get(0)?),
        row.get(1)?,
        Evidence {
            collection_id: None,
            filename: row.get(2)?,
            subject: row.get(3)?,
            sender: row.get(4)?,
        },
    ))
}

/// A file with its content type and what its post says about it.
pub(crate) type FileEvidence = (FileId, String, Evidence);

pub(crate) fn file_evidence(
    db: &Connection,
    file: FileId,
) -> Result<Option<FileEvidence>, ContractError> {
    db.prepare_cached(
        "SELECT file_id,content_type,display_filename,normalized_subject,normalized_sender
         FROM files WHERE file_id=?",
    )
    .and_then(|mut q| q.query_row([file.get()], read_file).optional())
    .map_err(persistence)
}

/// Some files that were probably posted with this one: they support one of its grouping keys, or
/// the same sender posted them and their IDs are near. The caller has to compare the subjects.
pub(crate) fn likely_companions(
    db: &Connection,
    (file, _, evidence): &FileEvidence,
) -> Result<Vec<FileEvidence>, ContractError> {
    const PER_KEY: i64 = 20;
    const NEARBY_IDS: i64 = 200;
    let mut found = Vec::new();
    let mut by_key = db
        .prepare_cached(
            "SELECT f.file_id,f.content_type,f.display_filename,f.normalized_subject,f.normalized_sender
             FROM grouping_keys g CROSS JOIN files f ON f.file_id=g.file_id
             WHERE g.key=? AND g.file_id<>? LIMIT ?",
        )
        .map_err(persistence)?;
    for key in keys(evidence) {
        // An archive and the pictures or text files beside it are in different sets.
        for kind in ["photos", "videos", "archives", "nzb", "unidentified"] {
            let key = hash(&stored_key(kind, &key));
            let rows = by_key
                .query_map(params![key, file.get(), PER_KEY], read_file)
                .map_err(persistence)?;
            for row in rows {
                found.push(row.map_err(persistence)?);
            }
        }
    }
    let mut nearby = db
        .prepare_cached(
            "SELECT file_id,content_type,display_filename,normalized_subject,normalized_sender
             FROM files WHERE file_id BETWEEN ?1-?2 AND ?1+?2 AND file_id<>?1
               AND normalized_sender IS ?3",
        )
        .map_err(persistence)?;
    let rows = nearby
        .query_map(params![file.get(), NEARBY_IDS, evidence.sender], read_file)
        .map_err(persistence)?;
    for row in rows {
        found.push(row.map_err(persistence)?);
    }
    Ok(found)
}

/// Where a file is now.
struct Place {
    membership: i64,
    set: i64,
    /// `None` for a set that the user made.
    key: Option<GroupKey>,
    /// The user decided that the file is there.
    fixed: bool,
}

struct StoredSet {
    id: i64,
    membership_locked: bool,
    sequence_locked: bool,
    kept: bool,
}

fn stored_set(tx: &Connection, stored_key: &str) -> rusqlite::Result<Option<StoredSet>> {
    tx.prepare_cached(&format!(
        "SELECT s.set_id,s.membership_locked,s.sequence_locked,{KEPT_SET}
         FROM set_group_keys k CROSS JOIN sets s ON s.set_id=k.set_id WHERE k.group_key=?"
    ))?
    .query_row([stored_key], |r| {
        Ok(StoredSet {
            id: r.get(0)?,
            membership_locked: r.get(1)?,
            sequence_locked: r.get(2)?,
            kept: r.get(3)?,
        })
    })
    .optional()
}

fn places(tx: &Connection, kind: &str, file: FileId) -> rusqlite::Result<Vec<Place>> {
    tx.prepare_cached(&format!(
        "SELECT m.membership_id,m.set_id,k.group_key,s.membership_locked OR {KEPT_SET}
         FROM set_members m CROSS JOIN sets s ON s.set_id=m.set_id
         LEFT JOIN set_group_keys k ON k.set_id=m.set_id
         WHERE m.file_id=? AND s.content_type=?"
    ))?
    .query_map(params![file.get(), kind], |r| {
        let key: Option<String> = r.get(2)?;
        Ok(Place {
            membership: r.get(0)?,
            set: r.get(1)?,
            key: key.and_then(|k| parse_stored_key(kind, &k)),
            fixed: r.get(3)?,
        })
    })?
    .collect()
}

/// The files that support this key and are not blocked. `None` if there are too many.
fn block(
    tx: &Connection,
    kind: &str,
    key: &GroupKey,
    hashed: i64,
) -> rusqlite::Result<Option<BTreeMap<FileId, Evidence>>> {
    let size: usize = tx
        .prepare_cached("SELECT count(*) FROM (SELECT 1 FROM grouping_keys WHERE key=? LIMIT ?)")?
        .query_row(params![hashed, MAX_SET_FILES as i64 + 1], |r| {
            r.get::<_, i64>(0).map(|n| n as usize)
        })?;
    if size > MAX_SET_FILES {
        return Ok(None);
    }
    if size < 2 {
        return Ok(Some(BTreeMap::new()));
    }
    let mut stmt = tx.prepare_cached(
        "SELECT f.file_id,f.content_type,f.display_filename,f.normalized_subject,f.normalized_sender
         FROM grouping_keys g CROSS JOIN files f ON f.file_id=g.file_id
         WHERE g.key=?1 AND f.content_type=?2 AND NOT EXISTS (
            SELECT 1 FROM policy_rules p WHERE p.enabled=1 AND p.axis='block'
            AND p.target_kind='logical_file' AND p.target_id=f.file_id)",
    )?;
    let mut files = BTreeMap::new();
    let mut rows = stmt.query(params![hashed, kind])?;
    while let Some(row) = rows.next()? {
        let (id, _, evidence) = read_file(row)?;
        // Two keys can have the same hash.
        if keys(&evidence).contains(key) {
            files.insert(id, evidence);
        }
    }
    Ok(Some(files))
}

struct Regrouping<'a> {
    tx: &'a Transaction<'a>,
    revision: i64,
    waiting: BTreeSet<TypedKey>,
    changed: bool,
}

/// Works out again the sets that could hold these files.
pub(super) fn regroup_files(
    tx: &Transaction<'_>,
    revision: i64,
    files: &[FileId],
) -> Result<(), ContractError> {
    let mut work = Regrouping::new(tx, revision);
    for file in files {
        let found = tx
            .prepare_cached(
                "SELECT file_id,content_type,display_filename,normalized_subject,normalized_sender
                 FROM files WHERE file_id=?",
            )
            .and_then(|mut stmt| stmt.query_row([file.get()], read_file).optional())
            .map_err(persistence)?;
        if let Some((_, kind, evidence)) = found {
            let supported = keys(&evidence).into_iter();
            work.waiting
                .extend(supported.map(|key| (kind.clone(), key)));
        }
    }
    work.finish()
}

/// Takes files that the user put into the set `into` out of the sets that were found
/// automatically. A set that the user worked with keeps them.
pub(super) fn leave_automatic_sets(
    tx: &Transaction<'_>,
    revision: i64,
    kind: &str,
    files: &BTreeSet<FileId>,
    into: i64,
) -> Result<(), ContractError> {
    let mut work = Regrouping::new(tx, revision);
    for &file in files {
        for place in places(tx, kind, file).map_err(persistence)? {
            if let Some(key) = place.key.filter(|_| place.set != into && !place.fixed) {
                work.remove_membership(place.membership)?;
                work.waiting.insert((kind.to_owned(), key));
            }
        }
    }
    work.finish()
}

impl<'a> Regrouping<'a> {
    fn new(tx: &'a Transaction<'a>, revision: i64) -> Self {
        Self {
            tx,
            revision,
            waiting: BTreeSet::new(),
            changed: false,
        }
    }

    fn finish(&mut self) -> Result<(), ContractError> {
        while let Some((kind, key)) = self.waiting.pop_first() {
            self.regroup(&kind, &key)?;
        }
        Ok(())
    }
}

impl Regrouping<'_> {
    /// Files that left a set can join a weaker one.
    fn release(&mut self, kind: &str, left: &GroupKey, files: &[FileId]) -> rusqlite::Result<()> {
        for file in files {
            let evidence = self
                .tx
                .prepare_cached(
                    "SELECT file_id,content_type,display_filename,normalized_subject,normalized_sender
                     FROM files WHERE file_id=?",
                )?
                .query_row([file.get()], read_file)
                .optional()?;
            for key in evidence.iter().flat_map(|(_, _, e)| keys(e)) {
                if key > *left {
                    self.waiting.insert((kind.to_owned(), key));
                }
            }
        }
        Ok(())
    }

    /// A set whose key this file no longer supports comes from earlier rules. It goes on under
    /// the new key that all its members share. Otherwise it is worked out again, which ends
    /// it unless the user worked with it.
    fn update_key(&mut self, kind: &str, place: &Place, old: &GroupKey) -> rusqlite::Result<()> {
        let old_stored = stored_key(kind, old);
        let mut shared: Option<BTreeSet<GroupKey>> = None;
        {
            let mut members = self.tx.prepare_cached(
                "SELECT f.file_id,f.content_type,f.display_filename,f.normalized_subject,f.normalized_sender
                 FROM set_members m CROSS JOIN files f ON f.file_id=m.file_id WHERE m.set_id=?",
            )?;
            let mut rows = members.query([place.set])?;
            while let Some(row) = rows.next()? {
                let mut supported = BTreeSet::from_iter(keys(&read_file(row)?.2));
                if let Some(shared) = &shared {
                    supported.retain(|key| shared.contains(key));
                }
                supported.retain(|key| key.succeeds(old));
                let done = supported.is_empty();
                shared = Some(supported);
                if done {
                    break;
                }
            }
        }
        for new in shared.into_iter().flatten() {
            let stored = stored_key(kind, &new);
            if stored_set(self.tx, &stored)?.is_some() {
                continue;
            }
            self.tx.execute(
                "UPDATE set_group_keys SET group_key=? WHERE set_id=?",
                params![stored, place.set],
            )?;
            self.tx.execute(
                "UPDATE OR REPLACE grouping_rejections SET group_key=? WHERE group_key=?",
                [&stored, &old_stored],
            )?;
            // A title that somebody changed stays.
            self.tx.execute(
                "UPDATE sets SET title=? WHERE set_id=? AND title IS ?",
                params![new.display_title(), place.set, old.display_title()],
            )?;
            self.changed = true;
            self.waiting.insert((kind.to_owned(), new));
            return Ok(());
        }
        if !place.fixed {
            self.waiting.insert((kind.to_owned(), old.clone()));
        }
        Ok(())
    }

    fn members(&self, set: i64) -> rusqlite::Result<Vec<(FileId, i64, i64)>> {
        self.tx
            .prepare_cached(
                "SELECT file_id,membership_id,ordinal FROM set_members WHERE set_id=?
                 ORDER BY ordinal,membership_id",
            )?
            .query_map([set], |r| Ok((FileId(r.get(0)?), r.get(1)?, r.get(2)?)))?
            .collect()
    }

    fn remove_membership(&mut self, membership: i64) -> Result<(), ContractError> {
        cleanup_deleted_membership_policy(self.tx, membership)?;
        self.tx
            .prepare_cached("DELETE FROM set_members WHERE membership_id=?")
            .and_then(|mut stmt| stmt.execute([membership]))
            .map_err(persistence)?;
        self.changed = true;
        Ok(())
    }

    /// The largest weaker set that goes over into this one completely. It keeps its ID, and
    /// with it whatever refers to it.
    fn adopt(
        &mut self,
        key: &GroupKey,
        stored: &str,
        moving: &BTreeMap<i64, (GroupKey, Vec<i64>)>,
    ) -> Result<Option<i64>, ContractError> {
        let mut best: Option<(usize, i64)> = None;
        for (&set, (_, memberships)) in moving {
            let whole = self.members(set).map_err(persistence)?.len() == memberships.len();
            if whole && best.is_none_or(|(size, _)| memberships.len() > size) {
                best = Some((memberships.len(), set));
            }
        }
        let Some((_, set)) = best else {
            return Ok(None);
        };
        let run = |sql: &str, args: &[&dyn rusqlite::ToSql]| {
            self.tx.execute(sql, args).map_err(persistence)
        };
        run(
            "UPDATE set_group_keys SET group_key=? WHERE set_id=?",
            &[&stored, &set],
        )?;
        // A title that somebody changed stays.
        run(
            "UPDATE sets SET title=? WHERE set_id=? AND title IS ?",
            &[&key.display_title(), &set, &moving[&set].0.display_title()],
        )?;
        self.changed = true;
        Ok(Some(set))
    }

    fn regroup(&mut self, kind: &str, key: &GroupKey) -> Result<(), ContractError> {
        let stored = stored_key(kind, key);
        let set = stored_set(self.tx, &stored).map_err(persistence)?;
        if set.as_ref().is_some_and(|s| s.membership_locked) {
            return Ok(());
        }
        let Some(mut files) = block(self.tx, kind, key, hash(&stored)).map_err(persistence)? else {
            return Ok(());
        };
        if files.is_empty() && set.is_none() {
            return Ok(());
        }
        let rejected: HashSet<i64> = self
            .tx
            .prepare_cached("SELECT file_id FROM grouping_rejections WHERE group_key=?")
            .and_then(|mut stmt| stmt.query_map([&stored], |r| r.get(0))?.collect())
            .map_err(persistence)?;
        let own = set.as_ref().map(|s| s.id);
        let mut members = Vec::new();
        // Memberships in weaker sets, which end when the file comes here.
        let mut moving: BTreeMap<i64, (GroupKey, Vec<i64>)> = BTreeMap::new();
        for &file in files.keys() {
            if rejected.contains(&file.get()) {
                continue;
            }
            let elsewhere: Vec<Place> = places(self.tx, kind, file)
                .map_err(persistence)?
                .into_iter()
                .filter(|p| Some(p.set) != own)
                .collect();
            if elsewhere
                .iter()
                .any(|p| p.fixed || p.key.as_ref().is_none_or(|k| k < key))
            {
                continue;
            }
            members.push(file);
            for place in elsewhere {
                if let Some(weaker) = place.key {
                    let entry = moving.entry(place.set).or_insert((weaker, Vec::new()));
                    entry.1.push(place.membership);
                }
            }
        }
        let mut old = match own {
            Some(id) => self.members(id).map_err(persistence)?,
            None => Vec::new(),
        };
        if set.as_ref().is_some_and(|s| s.kept) {
            let found: HashSet<FileId> = members.iter().copied().collect();
            for &(file, ..) in old.iter().filter(|(file, ..)| !found.contains(file)) {
                members.push(file);
                let evidence = self
                    .tx
                    .query_row(
                        "SELECT file_id,content_type,display_filename,normalized_subject,normalized_sender
                         FROM files WHERE file_id=?",
                        [file.get()],
                        read_file,
                    )
                    .map_err(persistence)?;
                files.insert(file, evidence.2);
            }
        }
        if members.len() < 2 {
            if let Some(set) = set.filter(|s| !s.kept) {
                delete_set(self.tx, set.id)?;
                self.changed = true;
                let left: Vec<FileId> = old.iter().map(|m| m.0).collect();
                self.release(kind, key, &left).map_err(persistence)?;
            }
            return Ok(());
        }
        let arranged: Vec<FileId> = match &set {
            Some(s) if s.sequence_locked => old.iter().map(|m| m.0).collect(),
            _ => Vec::new(),
        };
        sort_members(&mut members, key, &arranged, &files);
        let id = match own {
            Some(id) => id,
            None => match self.adopt(key, &stored, &moving)? {
                Some(id) => {
                    moving.remove(&id);
                    old = self.members(id).map_err(persistence)?;
                    id
                }
                None => self.create(kind, key, &stored)?,
            },
        };
        for (weaker, memberships) in moving.into_values() {
            for membership in memberships {
                self.remove_membership(membership)?;
            }
            self.waiting.insert((kind.to_owned(), weaker));
        }
        self.write(kind, key, id, &old, &members)
    }

    fn create(&mut self, kind: &str, key: &GroupKey, stored: &str) -> Result<i64, ContractError> {
        let id = alloc_monotonic_ids(self.tx, "set_id", 1)?;
        self.tx
            .execute(
                "INSERT INTO sets(set_id,title,content_type,created_revision) VALUES(?,?,?,?)",
                params![id, key.display_title(), kind, self.revision],
            )
            .and_then(|_| {
                self.tx.execute(
                    "INSERT INTO set_group_keys(set_id,group_key) VALUES(?,?)",
                    params![id, stored],
                )
            })
            .map_err(persistence)?;
        self.changed = true;
        Ok(id)
    }

    /// Makes `members` the content of the set, in this order.
    fn write(
        &mut self,
        kind: &str,
        key: &GroupKey,
        set: i64,
        old: &[(FileId, i64, i64)],
        members: &[FileId],
    ) -> Result<(), ContractError> {
        let staying: HashSet<FileId> = members.iter().copied().collect();
        let mut left = Vec::new();
        for &(file, membership, _) in old.iter().filter(|(file, ..)| !staying.contains(file)) {
            self.remove_membership(membership)?;
            left.push(file);
        }
        self.release(kind, key, &left).map_err(persistence)?;
        let places: BTreeMap<FileId, (i64, i64)> =
            old.iter().map(|&(file, m, o)| (file, (m, o))).collect();
        let new = members.iter().filter(|f| !places.contains_key(f)).count();
        let mut next = alloc_monotonic_ids(self.tx, "membership_id", new)?;
        let mut insert = self
            .tx
            .prepare_cached(
                "INSERT INTO set_members(membership_id,set_id,file_id,ordinal,origin,membership_revision)
                 VALUES(?,?,?,?,'inferred',1)",
            )
            .map_err(persistence)?;
        let mut update = self
            .tx
            .prepare_cached(
                "UPDATE set_members SET ordinal=?,membership_revision=membership_revision+1
                 WHERE membership_id=?",
            )
            .map_err(persistence)?;
        for (ordinal, file) in (1i64..).zip(members) {
            match places.get(file) {
                Some(&(_, at)) if at == ordinal => continue,
                Some((membership, _)) => update.execute(params![ordinal, membership]),
                None => {
                    next += 1;
                    insert.execute(params![next - 1, set, file.get(), ordinal])
                }
            }
            .map_err(persistence)?;
            self.changed = true;
        }
        Ok(())
    }
}

/// Keeps the sets right while files change their type. Sets hold files of one type.
pub(super) struct Retyping<'a> {
    work: Regrouping<'a>,
    old: &'static str,
    new: &'static str,
    /// Files up to this ID have been grouped. The others come up by themselves.
    grouped: i64,
}

impl<'a> Retyping<'a> {
    pub fn new(
        tx: &'a Transaction<'a>,
        revision: i64,
        old: &'static str,
        new: &'static str,
    ) -> Result<Self, ContractError> {
        let grouped = tx
            .query_row("SELECT after_file_id FROM grouping_progress", [], |r| {
                r.get(0)
            })
            .map_err(persistence)?;
        Ok(Self {
            work: Regrouping::new(tx, revision),
            old,
            new,
            grouped,
        })
    }

    /// The sets of this type that keep the file, because the user worked with them.
    pub fn user_sets_of(tx: &Connection, kind: &str, file: i64) -> rusqlite::Result<Vec<i64>> {
        let places = places(tx, kind, FileId(file))?.into_iter();
        Ok(places
            .filter(|p| p.fixed || p.key.is_none())
            .map(|p| p.set)
            .collect())
    }

    /// Gives a set the new type. All its files have to change with it.
    pub fn change_set(&mut self, set: i64) -> Result<(), ContractError> {
        let tx = self.work.tx;
        tx.execute(
            "UPDATE sets SET content_type=?2 WHERE set_id=?1",
            params![set, self.new],
        )
        .map_err(persistence)?;
        let key: Option<String> = tx
            .query_row(
                "SELECT group_key FROM set_group_keys WHERE set_id=?1",
                [set],
                |r| r.get(0),
            )
            .optional()
            .map_err(persistence)?;
        if let Some(key) = key.and_then(|key| parse_stored_key(self.old, &key)) {
            // New files may have made a set with this key already. Then this one goes on as a
            // set that was made by hand.
            let stored = stored_key(self.new, &key);
            let taken = stored_set(tx, &stored).map_err(persistence)?.is_some();
            let stored = if taken {
                format!("manual:{set}")
            } else {
                stored
            };
            tx.execute(
                "UPDATE set_group_keys SET group_key=?2 WHERE set_id=?1",
                params![set, stored],
            )
            .map_err(persistence)?;
        }
        self.work.changed = true;
        Ok(())
    }

    /// Before the file changes: takes it out of the sets that were found automatically.
    pub fn leave(&mut self, file: i64) -> Result<(), ContractError> {
        let tx = self.work.tx;
        for place in places(tx, self.old, FileId(file)).map_err(persistence)? {
            if let Some(key) = place.key.filter(|_| !place.fixed) {
                self.work.remove_membership(place.membership)?;
                self.work.waiting.insert((self.old.to_owned(), key));
            }
        }
        forget_files(tx, &file.to_string())?;
        // What the user took out of a set stays out of the one that takes its place.
        tx.execute(
            "UPDATE OR REPLACE grouping_rejections
             SET group_key=?3||substr(group_key,length(?2)+1)
             WHERE file_id=?1 AND substr(group_key,1,length(?2)+1)=?2||':'",
            params![file, self.old, self.new],
        )
        .map_err(persistence)?;
        Ok(())
    }

    /// After the file has changed: it may belong to a set of its new type.
    pub fn arrive(&mut self, file: i64) -> Result<(), ContractError> {
        if file > self.grouped {
            return Ok(());
        }
        let Some((id, kind, evidence)) = file_evidence(self.work.tx, FileId(file))? else {
            return Ok(());
        };
        for key in keys(&evidence) {
            self.work
                .tx
                .prepare_cached("INSERT OR IGNORE INTO grouping_keys(key,file_id) VALUES(?,?)")
                .and_then(|mut q| q.execute(params![hash(&stored_key(&kind, &key)), id.get()]))
                .map_err(persistence)?;
            self.work.waiting.insert((kind.clone(), key));
        }
        Ok(())
    }

    /// Works out the sets again that lost or can take files.
    pub fn finish(mut self) -> Result<(), ContractError> {
        self.work.finish()
    }
}

impl SqliteCatalog {
    /// Groups the next files in one short transaction. Stopping between steps loses nothing.
    /// It takes at most `limit` files, and fewer on a slow drive.
    pub fn grouping_step(&self, limit: usize) -> Result<GroupingStep, ContractError> {
        let mut handle = self.lock_after_others()?;
        let began = Instant::now();
        let limit = limit.min(self.grouping_pace.next()).max(1);
        if settings::read(&handle.conn, RULES_KEY)? != Some(RULES) {
            let tx = handle
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(persistence)?;
            tx.execute("UPDATE grouping_progress SET after_file_id=0", [])
                .map_err(persistence)?;
            settings::write(&tx, RULES_KEY, &RULES.to_string())?;
            tx.commit().map_err(persistence)?;
        }
        let waiting = "SELECT p.after_file_id FROM grouping_progress p
            WHERE p.after_file_id<(SELECT max(file_id) FROM files)";
        let Some(after) = handle
            .conn
            .query_row(waiting, [], |r| r.get::<_, i64>(0))
            .optional()
            .map_err(persistence)?
        else {
            return Ok(GroupingStep {
                finished: true,
                ..Default::default()
            });
        };
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let files: Vec<(FileId, String, Evidence)> = tx
            .prepare(
                "SELECT file_id,content_type,display_filename,normalized_subject,normalized_sender
                 FROM files WHERE file_id>? ORDER BY file_id LIMIT ?",
            )
            .and_then(|mut stmt| {
                stmt.query_map(params![after, limit as i64], read_file)?
                    .collect()
            })
            .map_err(persistence)?;
        let revision = publication(&tx)
            .map_err(persistence)?
            .catalog_revision
            .checked_add(1)
            .ok_or_else(|| persistence("catalog revision overflow"))?;
        let mut work = Regrouping::new(&tx, revision);
        let mut rows = Vec::new();
        let mut seen = HashSet::new();
        for (id, kind, evidence) in &files {
            let supported = keys(evidence);
            for place in places(&tx, kind, *id).map_err(persistence)? {
                if let Some(old) = place.key.as_ref().filter(|key| !supported.contains(key))
                    && seen.insert(place.set)
                {
                    work.update_key(kind, &place, old).map_err(persistence)?;
                }
            }
            for key in supported {
                rows.push((hash(&stored_key(kind, &key)), id.get()));
                work.waiting.insert((kind.clone(), key));
            }
        }
        // In index order, so that a large table is written page by page.
        rows.sort_unstable();
        {
            let mut insert = tx
                .prepare("INSERT OR IGNORE INTO grouping_keys(key,file_id) VALUES(?,?)")
                .map_err(persistence)?;
            for row in rows {
                insert.execute(row).map_err(persistence)?;
            }
        }
        work.finish()?;
        let changed = work.changed;
        if changed {
            tx.execute(
                "UPDATE catalog_meta SET catalog_revision=? WHERE id=1",
                [revision],
            )
            .map_err(persistence)?;
        }
        let last = files.last().map_or(after, |f| f.0.get());
        tx.execute("UPDATE grouping_progress SET after_file_id=?", [last])
            .map_err(persistence)?;
        tx.commit().map_err(persistence)?;
        self.grouping_pace.took(files.len(), began.elapsed());
        Ok(GroupingStep {
            files: files.len(),
            changed,
            finished: files.len() < limit,
        })
    }
}

#[cfg(test)]
#[path = "auto_grouping_tests.rs"]
pub(super) mod tests;
