//! A compact copy of what lists need to know about each file.
//!
//! Grouping, counting and sorting used to read a row of `files` and of three more tables for
//! every file, at random places of the drive. With millions of files that took many minutes. This
//! index has the same facts by columns, in blocks of files with neighbouring IDs, and a part of
//! each block for each type of file. A list of all photos reads about 20 bytes for each photo,
//! one after the other, and nothing of the other files. Most of that stays in memory.
//!
//! Lists are as fresh as the tables:
//!
//! - A stored block counts together with `file_index_changes`, which names the files that
//!   changed since. Their rows are read from the tables.
//! - Blocks that are not stored, which are above all those of the newest files, are read from
//!   the tables. If there are too many of them, lists wait for the background work that stores
//!   them ([`SqliteCatalog::file_index_step`]), or do without the index.
//! - Whoever writes with triggers off notes the changes with [`note_files`] or [`note_staged`].
//!
//! What the index can't answer, such as conditions on what was read from a downloaded picture,
//! goes the old way through SQL. `list.rs` decides that.
mod build;
mod columns;
mod list;
mod mask;
mod part;
#[cfg(test)]
mod tests;

pub use build::FileIndexStep;
pub(super) use list::{IndexedFiles, IndexedList};

use super::repository::persistence;
use bindiggity_contracts::{ContentType, ContractError};
use columns::Texts;
use part::{Columns, FileRow, KINDS, Part};
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

/// A block has 2 to the power of this many IDs.
const BLOCK_BITS: u32 = if cfg!(test) { 4 } else { 13 };
const BLOCK: i64 = 1 << BLOCK_BITS;
/// Of the columns and the size of a block. With another one, all blocks are stored anew.
const FORMAT: i64 = 1;
/// The row of `file_index_blocks` that tells the format.
const FORMAT_ROW: i64 = -1;
/// So many blocks are read from the tables rather than waiting until they are stored, which
/// takes about a second.
const MOST_UNSTORED: usize = if cfg!(test) { 100_000 } else { 64 };
/// With more changes than this, a block is read anew as a whole.
const MANY_CHANGES: usize = BLOCK as usize / 16;
/// Files with up to this distance between their IDs are read together, because they are on the
/// same pages of the drive.
const NEAR: i64 = 8;
/// What stays in memory at most. The photos, videos, archives and NZB files of a catalog with
/// 40 million files take about 250 MB.
const MOST_BYTES: usize = 384 << 20;
/// Parts that no list has used for this long make room for others.
const UNUSED: Duration = Duration::from_secs(60);
/// A list from the index usually takes less than this.
const MOMENT: Duration = Duration::from_millis(800);
/// All parts go when no list has used the index for this long.
const IDLE: Duration = Duration::from_secs(900);

/// The key of a part in `file_index`.
fn part_key(block: i64, kind: usize, columns: Columns) -> i64 {
    // Neighbours are read together: first the columns, then the type.
    (i64::from(columns.0.trailing_zeros()) << 56) | ((kind as i64) << 48) | block
}

/// What is known of one block in the snapshot of a reader.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Sign {
    version: i64,
    /// Which columns are stored.
    stored: u8,
    /// The newest file, for the last block only. All others are complete.
    until: Option<i64>,
    /// The files that changed since the block was stored, each with the number of its change.
    changes: Arc<Vec<(i64, i64)>>,
}

impl Sign {
    fn is_stored(&self) -> bool {
        Columns(self.stored).has(Columns::FIRST)
    }

    /// Whether the stored part and the rows of the changed files give the block.
    fn is_near(&self) -> bool {
        self.is_stored() && self.changes.len() <= MANY_CHANGES
    }

    /// The files that are different or new since `old`. `None` when that can't be told.
    fn since(&self, old: &Self) -> Option<Vec<i64>> {
        if self.version != old.version || self.is_near() != old.is_near() {
            return None;
        }
        let before: HashMap<i64, i64> = old.changes.iter().copied().collect();
        let now: HashMap<i64, i64> = self.changes.iter().copied().collect();
        // A reader with an older snapshot does not look back.
        if (before.iter()).any(|(file, change)| now.get(file).is_none_or(|new| new < change)) {
            return None;
        }
        if old
            .until
            .is_some_and(|old| self.until.is_some_and(|new| new < old))
        {
            return None;
        }
        Some(
            self.changes
                .iter()
                .filter(|(file, change)| before.get(file) != Some(change))
                .map(|(file, _)| *file)
                .collect(),
        )
    }
}

/// All blocks in the snapshot of a reader.
struct Blocks {
    all: Vec<Sign>,
}

impl Blocks {
    fn read(db: &Connection) -> Result<Self, ContractError> {
        let last: Option<i64> = db
            .query_row("SELECT max(file_id) FROM files", [], |r| r.get(0))
            .map_err(persistence)?;
        let count = last.map_or(0, |last| (last.max(0) >> BLOCK_BITS) + 1);
        // More than any catalog has. Such an ID can only come from a damaged one.
        if count > 1 << 24 {
            return Err(persistence("file IDs are out of range"));
        }
        let mut all = vec![Sign::default(); count as usize];
        let read = |all: &mut Vec<Sign>| -> rusqlite::Result<()> {
            let format: Option<i64> = db
                .prepare_cached("SELECT version FROM file_index_blocks WHERE block=?1")?
                .query_row([FORMAT_ROW], |r| r.get(0))
                .optional()?;
            let mut blocks = db.prepare_cached(
                "SELECT block,version,stored FROM file_index_blocks WHERE block>=0 AND block<?1",
            )?;
            let mut rows = blocks.query([count])?;
            while let Some(row) = rows.next()? {
                let sign = &mut all[row.get::<_, i64>(0)? as usize];
                sign.version = row.get(1)?;
                if format == Some(FORMAT) {
                    sign.stored = row.get(2)?;
                }
            }
            let mut changes = db.prepare_cached(
                "SELECT file_id,change FROM file_index_changes WHERE file_id>=0 ORDER BY file_id",
            )?;
            let mut rows = changes.query([])?;
            let mut open: Option<(i64, Vec<(i64, i64)>)> = None;
            let mut close = |open: Option<(i64, Vec<(i64, i64)>)>| {
                if let Some((block, changes)) = open
                    && let Some(sign) = all.get_mut(block as usize)
                {
                    sign.changes = Arc::new(changes);
                }
            };
            while let Some(row) = rows.next()? {
                let (file, change): (i64, i64) = (row.get(0)?, row.get(1)?);
                let block = file >> BLOCK_BITS;
                match &mut open {
                    Some((now, changes)) if *now == block => changes.push((file, change)),
                    _ => close(open.replace((block, vec![(file, change)]))),
                }
            }
            close(open);
            Ok(())
        };
        read(&mut all).map_err(persistence)?;
        if let Some(sign) = all.last_mut() {
            sign.until = last;
        }
        Ok(Self { all })
    }

    /// Blocks that have to be read from the tables.
    fn unstored(&self) -> usize {
        self.all.iter().filter(|sign| !sign.is_near()).count()
    }

    /// How much of what a list waits for is stored, in percent.
    fn percent_ready(&self) -> u64 {
        let left = self.unstored().saturating_sub(MOST_UNSTORED);
        let all = self.all.len().saturating_sub(MOST_UNSTORED).max(1);
        (all.saturating_sub(left) * 100 / all) as u64
    }
}

/// One block as a reader needs it.
#[derive(Clone, Default)]
struct Held {
    sign: Sign,
    /// The rows of the changed files. Those of deleted files are absent.
    changed: Arc<HashMap<i64, Option<FileRow>>>,
    parts: [Option<Arc<Part>>; KINDS.len()],
    used: Option<Instant>,
}

impl Held {
    fn bytes(&self) -> usize {
        let parts: usize = self
            .parts
            .iter()
            .flatten()
            .map(|part| part.held_bytes())
            .sum();
        size_of::<Self>() + parts + self.changed.len() * 400
    }
}

#[derive(Default)]
struct Cache {
    blocks: HashMap<i64, Held>,
    bytes: usize,
    used: Option<Instant>,
}

/// What of the index is in memory, and how the background work on it is getting on.
#[derive(Default)]
pub(super) struct FileIndex {
    cache: Mutex<Cache>,
    /// Lists that wait until enough blocks are stored.
    waiting: AtomicUsize,
    working: Mutex<build::Working>,
    /// Grows each time that no stored block lacks the sizes by the posts.
    sized: AtomicU64,
    /// Whether the last list could be made from the index at once.
    ready: AtomicBool,
}

impl FileIndex {
    fn cache(&self) -> MutexGuard<'_, Cache> {
        self.cache.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether the next list is likely to be ready in a moment.
    pub fn is_ready(&self) -> bool {
        self.ready.load(Ordering::Relaxed)
    }

    /// How long to wait for a list. When it can be made from memory, it is there before a first
    /// look at its newest files would be.
    pub fn patience(&self, wait: Duration) -> Duration {
        if self.is_ready() && !wait.is_zero() {
            return wait.max(MOMENT);
        }
        wait
    }

    /// Whoever leaves out sizes that are not stored yet finds them all once this has grown.
    pub fn sized(&self) -> u64 {
        self.sized.load(Ordering::Relaxed)
    }

    /// The catalog file was replaced, or nobody needs what is held any more.
    pub fn forget(&self) {
        *self.cache() = Cache::default();
    }

    fn forget_unused(&self) {
        let mut cache = self.cache();
        if cache.used.is_some_and(|used| used.elapsed() > IDLE) {
            *cache = Cache::default();
        }
    }

    /// One type of one block with at least these columns. `None` if it has no such files.
    fn part(
        &self,
        db: &Connection,
        blocks: &Blocks,
        block: i64,
        kind: usize,
        columns: Columns,
    ) -> Result<Option<Arc<Part>>, ContractError> {
        let sign = &blocks.all[block as usize];
        let mut columns = columns;
        if !sign.is_near() || !Columns(sign.stored).has(Columns::POSTED) {
            // There is no other place that has the sizes.
            columns = columns.without(Columns::POSTED);
        }
        let held = {
            let mut cache = self.cache();
            cache.used = Some(Instant::now());
            cache.blocks.get_mut(&block).map(|held| {
                held.used = Some(Instant::now());
                held.clone()
            })
        };
        let there =
            |held: &Held| (held.parts[kind].clone()).filter(|part| part.columns().has(columns));
        if let Some(held) = &held
            && held.sign == *sign
            && let Some(part) = there(held)
        {
            return Ok((part.len() > 0).then_some(part));
        }
        let columns = columns.with(Columns::FIRST);
        let mut new = match held {
            Some(held) if held.sign == *sign => held,
            Some(held) => match sign.since(&held.sign) {
                Some(changed) => self.renew(db, block, held, sign, &changed)?,
                None => Held::default(),
            },
            None => Held::default(),
        };
        new.sign = sign.clone();
        if there(&new).is_none() {
            if sign.is_near() {
                if new.changed.len() < sign.changes.len() {
                    let files: Vec<i64> = sign.changes.iter().map(|(file, _)| *file).collect();
                    new.changed = Arc::new(rows_of(db, &files)?);
                }
                let had = new.parts[kind]
                    .as_ref()
                    .map_or(Columns::FIRST, |p| p.columns());
                let part = stored_part(db, block, kind, sign, columns.with(had))?;
                let part = with_changes(part, block, kind, &new.changed, columns.with(had));
                new.parts[kind] = Some(Arc::new(part));
            } else {
                let mut wanted = columns;
                for part in new.parts.iter().flatten() {
                    wanted = wanted.with(part.columns());
                }
                wanted = wanted.without(Columns::POSTED);
                let rows = rows_between(db, block * BLOCK, (block + 1) * BLOCK - 1)?;
                new.parts = parts_of(block, &rows, |_| wanted).map(|part| Some(Arc::new(part)));
            }
        }
        new.used = Some(Instant::now());
        let part = new.parts[kind].clone();
        self.keep(block, new);
        Ok(part.filter(|part| part.len() > 0))
    }

    /// The names of the files of a part. They are read again each time, because they take much
    /// more memory than everything else, and [`Part::tested`] keeps what was found with them.
    fn names(
        &self,
        db: &Connection,
        blocks: &Blocks,
        block: i64,
        kind: usize,
        part: &Part,
    ) -> Result<part::Names, ContractError> {
        let sign = &blocks.all[block as usize];
        if sign.is_near() {
            let columns = Columns::FIRST.with(Columns::NAMES);
            let changed = match self.cache().blocks.get(&block) {
                Some(held) if held.sign == *sign => Some(held.changed.clone()),
                _ => None,
            };
            let changed = match changed {
                Some(changed) => changed,
                None => {
                    let files: Vec<i64> = sign.changes.iter().map(|(file, _)| *file).collect();
                    Arc::new(rows_of(db, &files)?)
                }
            };
            let stored = stored_part(db, block, kind, sign, columns)?;
            let whole = with_changes(stored, block, kind, &changed, columns);
            if let Some(names) = whole
                .names
                .filter(|names| names.subject.index.len() == part.len())
            {
                return Ok(names);
            }
        }
        read_names(db, &part.files(block * BLOCK))
    }

    /// The block after some of its files changed, with the same columns as before.
    fn renew(
        &self,
        db: &Connection,
        block: i64,
        old: Held,
        sign: &Sign,
        changed: &[i64],
    ) -> Result<Held, ContractError> {
        let mut rows = rows_of(db, changed)?;
        // New files at the end of the last block.
        if let Some(until) = old.sign.until {
            let end = (block + 1) * BLOCK - 1;
            for row in rows_between(db, until + 1, end)? {
                rows.insert(row.id, Some(row));
            }
        }
        let mut new = Held {
            sign: sign.clone(),
            ..old
        };
        for (kind, part) in new.parts.iter_mut().enumerate() {
            if let Some(part) = part {
                let first = block * BLOCK;
                let mut ids = part.ids.iter().flatten().map(|id| id + first);
                let concerned = rows.values().flatten().any(|row| row.kind == kind)
                    || ids.any(|id| rows.contains_key(&id));
                drop(ids);
                if concerned {
                    // The names of the files that stay are gone when nobody needed them, and
                    // then nothing can be worked out from them.
                    let columns = part.columns();
                    *part = Arc::new(with_changes_shared(part, block, kind, &rows, columns));
                }
            }
        }
        if sign.is_near() {
            let mut all = HashMap::clone(&new.changed);
            all.extend(rows);
            new.changed = Arc::new(all);
        } else {
            new.changed = Arc::default();
        }
        Ok(new)
    }

    fn keep(&self, block: i64, held: Held) {
        let mut cache = self.cache();
        let bytes = held.bytes();
        let before = cache.blocks.get(&block).map_or(0, Held::bytes);
        if cache.bytes - before + bytes > MOST_BYTES {
            // One list after the other must not push out what the next one needs. So only what
            // nobody used for a while goes, and otherwise the new block is not kept.
            let unused = |held: &Held| held.used.is_none_or(|used| used.elapsed() > UNUSED);
            let gone: Vec<i64> = (cache.blocks.iter())
                .filter(|(other, held)| **other != block && unused(held))
                .map(|(other, _)| *other)
                .collect();
            for other in gone {
                cache.bytes -= cache.blocks.remove(&other).map_or(0, |held| held.bytes());
            }
        }
        if cache.bytes - before + bytes > MOST_BYTES {
            cache.blocks.remove(&block);
            cache.bytes -= before;
            return;
        }
        cache.bytes = cache.bytes - before + bytes;
        cache.blocks.insert(block, held);
    }
}

/// The parts of a block for each type of file.
fn parts_of(
    block: i64,
    rows: &[FileRow],
    columns: impl Fn(usize) -> Columns,
) -> [Part; KINDS.len()] {
    std::array::from_fn(|kind| {
        let rows: Vec<&FileRow> = rows.iter().filter(|row| row.kind == kind).collect();
        Part::new(block * BLOCK, &rows, columns(kind))
    })
}

/// A part from the stored columns. What is not stored of the names is read from the files.
fn stored_part(
    db: &Connection,
    block: i64,
    kind: usize,
    sign: &Sign,
    columns: Columns,
) -> Result<Part, ContractError> {
    let read = |which: Columns| -> Result<Option<Vec<u8>>, ContractError> {
        db.prepare_cached("SELECT data FROM file_index WHERE part=?1")
            .and_then(|mut q| {
                q.query_row([part_key(block, kind, which)], |r| r.get(0))
                    .optional()
            })
            .map_err(persistence)
    };
    let damaged = || persistence("the index of files is damaged");
    let Some(first) = read(Columns::FIRST)? else {
        // The block has no files of this type.
        return Ok(Part::new(block * BLOCK, &[], columns));
    };
    let mut part = Part::read_first(&first).ok_or_else(damaged)?;
    if columns.has(Columns::POSTED)
        && Columns(sign.stored).has(Columns::POSTED)
        && let Some(posted) = read(Columns::POSTED)?
    {
        part.read_posted(&posted).ok_or_else(damaged)?;
    }
    if columns.has(Columns::PATTERNS)
        && let Some(patterns) = read(Columns::PATTERNS)?
    {
        part.read_patterns(&patterns).ok_or_else(damaged)?;
    }
    let patterns = columns.has(Columns::PATTERNS) && part.patterns.is_none();
    if columns.has(Columns::NAMES) || patterns {
        if let Some(names) = read(Columns::NAMES)? {
            part.read_names(&names).ok_or_else(damaged)?;
        } else {
            part.names = Some(read_names(db, &part.files(block * BLOCK))?);
        }
    }
    if patterns {
        part.add_patterns();
    }
    if !columns.has(Columns::NAMES) {
        part.names = None;
    }
    Ok(part)
}

/// Unidentified files have random letters for names as a rule. Storing them again would take more
/// space than all the rest, for lists that hardly say anything.
fn stores_names(kind: usize) -> bool {
    KINDS[kind] != ContentType::Unidentified
}

/// Reads the names of these files, which are in the order of their IDs, from the table.
fn read_names(db: &Connection, ids: &[i64]) -> Result<part::Names, ContractError> {
    let mut names: Vec<(Option<String>, Option<String>)> = vec![(None, None); ids.len()];
    let mut read = || -> rusqlite::Result<()> {
        let mut query = db.prepare_cached(
            "SELECT file_id,normalized_subject,display_filename FROM files
             WHERE file_id BETWEEN ?1 AND ?2 ORDER BY file_id",
        )?;
        for near in ids.chunk_by(|a, b| b - a <= NEAR) {
            let mut rows = query.query([near.first(), near.last()])?;
            while let Some(row) = rows.next()? {
                if let Ok(at) = ids.binary_search(&row.get(0)?) {
                    names[at] = (row.get(1)?, row.get(2)?);
                }
            }
        }
        Ok(())
    };
    read().map_err(persistence)?;
    Ok(part::Names {
        subject: Texts::new(names.iter().map(|n| n.0.as_deref())),
        filename: Texts::new(names.iter().map(|n| n.1.as_deref())),
    })
}

fn with_changes(
    part: Part,
    block: i64,
    kind: usize,
    changed: &HashMap<i64, Option<FileRow>>,
    columns: Columns,
) -> Part {
    if changed.is_empty() {
        return part;
    }
    with_changes_shared(&part, block, kind, changed, columns)
}

/// The part with these rows in place of the older ones.
fn with_changes_shared(
    part: &Part,
    block: i64,
    kind: usize,
    changed: &HashMap<i64, Option<FileRow>>,
    columns: Columns,
) -> Part {
    let first = block * BLOCK;
    let mut rows: Vec<FileRow> = (0..part.len())
        .filter(|&at| !changed.contains_key(&(first + part.id(at))))
        .map(|at| part.row(first, kind, at))
        .collect();
    let kept = rows.len();
    rows.extend(
        (changed.values().flatten())
            .filter(|row| row.kind == kind)
            .cloned(),
    );
    rows.sort_by_key(|row| row.id);
    let each: Vec<&FileRow> = rows.iter().collect();
    // Without the names of the files that stay, their patterns come from the old part.
    let lacks_names = columns.has(Columns::PATTERNS) && part.names.is_none() && kept > 0;
    let mut wanted = columns;
    if lacks_names {
        wanted = wanted.without(Columns::PATTERNS);
    }
    let mut new = Part::new(first, &each, wanted);
    if lacks_names && let Some(old) = &part.patterns {
        let places: HashMap<i64, usize> = (0..part.len())
            .map(|at| (first + part.id(at), at))
            .collect();
        let only: Vec<&FileRow> = changed
            .values()
            .flatten()
            .filter(|r| r.kind == kind)
            .collect();
        let fresh = Part::new(first, &only, Columns::FIRST.with(Columns::PATTERNS));
        let fresh_at: HashMap<i64, usize> = only
            .iter()
            .enumerate()
            .map(|(at, row)| (row.id, at))
            .collect();
        new.patterns = fresh.patterns.as_ref().map(|fresh| {
            std::array::from_fn(|which| {
                Texts::new(rows.iter().map(|row| match fresh_at.get(&row.id) {
                    Some(&at) => fresh[which].get(at),
                    None => places.get(&row.id).and_then(|&at| old[which].get(at)),
                }))
            })
        });
    }
    new
}

const FILE_COLUMNS: &str = "file_id,content_type,post_date_utc,known_bytes,normalized_sender,
    extension,completeness,availability,normalized_subject,display_filename";

fn file_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<FileRow> {
    let kind = row.get_ref(1)?.as_str()?;
    let kind = KINDS
        .iter()
        .position(|ty| crate::catalog::content_type_name(*ty) == kind);
    Ok(FileRow {
        id: row.get(0)?,
        kind: kind.ok_or(rusqlite::Error::InvalidQuery)?,
        date: row.get(2)?,
        bytes: row.get(3)?,
        sender: row.get(4)?,
        extension: row.get(5)?,
        completeness: row.get(6)?,
        availability: row.get(7)?,
        subject: row.get(8)?,
        filename: row.get(9)?,
        ..FileRow::default()
    })
}

/// The files with these IDs and all in between, in this order. Each table is read once from one
/// place to another, which a drive does much faster than single rows.
fn rows_between(db: &Connection, from: i64, to: i64) -> Result<Vec<FileRow>, ContractError> {
    let read = || -> rusqlite::Result<Vec<FileRow>> {
        let mut files: Vec<FileRow> = db
            .prepare_cached(&format!(
                "SELECT {FILE_COLUMNS} FROM files WHERE file_id BETWEEN ?1 AND ?2 ORDER BY file_id"
            ))?
            .query_map([from, to], file_row)?
            .collect::<rusqlite::Result<_>>()?;
        if files.is_empty() {
            return Ok(files);
        }
        fn each(
            db: &Connection,
            sql: &str,
            files: &mut [FileRow],
            (from, to): (i64, i64),
            mut add: impl FnMut(&mut FileRow, &rusqlite::Row<'_>) -> rusqlite::Result<()>,
        ) -> rusqlite::Result<()> {
            let mut query = db.prepare_cached(sql)?;
            let mut rows = query.query([from, to])?;
            let mut at = 0;
            while let Some(row) = rows.next()? {
                let id: i64 = row.get(0)?;
                while files.get(at).is_some_and(|file| file.id < id) {
                    at += 1;
                }
                match files.get_mut(at) {
                    Some(file) if file.id == id => add(file, row)?,
                    Some(_) => {}
                    None => break,
                }
            }
            Ok(())
        }
        each(
            db,
            "SELECT file_id,group_id FROM file_groups INDEXED BY idx_file_groups_file
             WHERE file_id BETWEEN ?1 AND ?2 ORDER BY file_id,group_id",
            &mut files,
            (from, to),
            |file, row| {
                file.groups.push(row.get(1)?);
                Ok(())
            },
        )?;
        each(
            db,
            "SELECT file_id,set_id,ordinal FROM set_members INDEXED BY idx_set_members_file
             WHERE file_id BETWEEN ?1 AND ?2 ORDER BY file_id,set_id",
            &mut files,
            (from, to),
            |file, row| {
                file.sets.push(row.get(1)?);
                if file.sets.len() == 1 {
                    file.ordinal = row.get(2)?;
                }
                Ok(())
            },
        )?;
        Ok(files)
    };
    read().map_err(persistence)
}

/// The rows of these files. Those that are gone have none.
fn rows_of(db: &Connection, files: &[i64]) -> Result<HashMap<i64, Option<FileRow>>, ContractError> {
    let mut found: HashMap<i64, Option<FileRow>> = files.iter().map(|&id| (id, None)).collect();
    let mut sorted = files.to_vec();
    sorted.sort_unstable();
    for near in sorted.chunk_by(|a, b| b - a <= NEAR) {
        for row in rows_between(db, near[0], near[near.len() - 1])? {
            if let Some(slot) = found.get_mut(&row.id) {
                *slot = Some(row);
            }
        }
    }
    Ok(found)
}

/// Notes that these files changed, for writes that leave out the triggers.
pub(super) fn note_files(
    tx: &Connection,
    files: impl IntoIterator<Item = i64>,
) -> rusqlite::Result<()> {
    let mut note = tx.prepare_cached(
        "INSERT INTO file_index_changes(file_id,change) VALUES(?1,1)
         ON CONFLICT(file_id) DO UPDATE SET change=change+1",
    )?;
    for file in files {
        note.execute([file])?;
    }
    Ok(())
}

/// The same for the files that a query lists as `file_id`, however many there are.
pub(super) fn note_staged(tx: &Connection, files: &str) -> rusqlite::Result<()> {
    // Of blocks that change a lot, only the block is noted.
    tx.execute(
        &format!(
            "INSERT INTO file_index_blocks(block,version,stored)
             SELECT file_id>>{BLOCK_BITS},1,0 FROM ({files}) GROUP BY 1 HAVING count(*)>{MANY_CHANGES}
             ON CONFLICT(block) DO UPDATE SET version=version+1,stored=0"
        ),
        [],
    )?;
    tx.execute(
        &format!(
            "INSERT INTO file_index_changes(file_id,change)
             SELECT file_id,1 FROM ({files}) WHERE file_id>>{BLOCK_BITS} NOT IN (
                SELECT file_id>>{BLOCK_BITS} FROM ({files}) GROUP BY 1 HAVING count(*)>{MANY_CHANGES})
             ON CONFLICT(file_id) DO UPDATE SET change=change+1"
        ),
        params![],
    )?;
    Ok(())
}
