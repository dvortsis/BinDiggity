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
        Arc, LazyLock, Mutex, RwLock, RwLockReadGuard,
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
static INDEX_CLOCK: LazyLock<Instant> = LazyLock::new(Instant::now);
fn now_ms() -> u64 {
    INDEX_CLOCK.elapsed().as_millis() as u64
}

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

/// Maximum distinct `group_id`s stored per clean block zone map before marking overflow.
pub(super) const MAX_META_GROUPS: usize = 64;

/// Inclusive bounds from required predicates on one numeric column.
#[derive(Clone, Copy, Default)]
struct Bounds {
    min: Option<i64>,
    max: Option<i64>,
}

impl Bounds {
    fn excludes(self, min: Option<i64>, max: Option<i64>, has_null: bool) -> bool {
        let (Some(lo), Some(hi)) = (min, max) else {
            return false;
        };
        !has_null
            && lo <= hi
            && (self.min.is_some_and(|v| v > hi) || self.max.is_some_and(|v| v < lo))
    }
}

/// Clean-block zone map metadata loaded once per snapshot to skip impossible blocks
/// before decoding `FIRST` or optional columns (`L3`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct BlockMeta {
    pub base_version: i64,
    pub kinds_mask: u8,
    pub min_date: Option<i64>,
    pub max_date: Option<i64>,
    pub has_null_date: bool,
    pub min_bytes: Option<i64>,
    pub max_bytes: Option<i64>,
    pub has_null_bytes: bool,
    pub groups_overflow: bool,
    pub groups: Vec<i64>,
}

impl BlockMeta {
    pub(super) fn from_rows(base_version: i64, rows: &[FileRow]) -> Self {
        Self::from_values(
            base_version,
            rows.iter().map(|r| (r.kind, r.date, r.bytes, &r.groups)),
        )
    }

    fn from_parts(base_version: i64, parts: &[Part]) -> Self {
        Self::from_values(
            base_version,
            parts.iter().enumerate().flat_map(|(kind, part)| {
                (0..part.len()).map(move |at| {
                    (
                        kind,
                        part.date.get(at),
                        part.bytes.get(at),
                        part.groups.get(at),
                    )
                })
            }),
        )
    }

    fn from_values<'a>(
        base_version: i64,
        rows: impl Iterator<Item = (usize, Option<i64>, Option<i64>, &'a Vec<i64>)>,
    ) -> Self {
        let mut meta = Self {
            base_version,
            ..Self::default()
        };
        let mut groups = std::collections::BTreeSet::new();
        for (kind, date, bytes, row_groups) in rows {
            meta.kinds_mask |= 1u8 << kind;
            match date {
                Some(d) => {
                    meta.min_date = Some(meta.min_date.map_or(d, |m| m.min(d)));
                    meta.max_date = Some(meta.max_date.map_or(d, |m| m.max(d)));
                }
                None => meta.has_null_date = true,
            }
            match bytes {
                Some(b) => {
                    meta.min_bytes = Some(meta.min_bytes.map_or(b, |m| m.min(b)));
                    meta.max_bytes = Some(meta.max_bytes.map_or(b, |m| m.max(b)));
                }
                None => meta.has_null_bytes = true,
            }
            if !meta.groups_overflow {
                for &g in row_groups {
                    groups.insert(g);
                    if groups.len() > MAX_META_GROUPS {
                        meta.groups_overflow = true;
                        groups.clear();
                        break;
                    }
                }
            }
        }
        if !meta.groups_overflow {
            meta.groups = groups.into_iter().collect();
        }
        meta
    }

    pub fn encode_groups(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.groups.len() * 8);
        for &g in &self.groups {
            out.extend_from_slice(&g.to_le_bytes());
        }
        out
    }

    pub fn decode_groups(blob: &[u8]) -> Option<Vec<i64>> {
        if !blob.len().is_multiple_of(8) {
            return None;
        }
        Some(
            blob.as_chunks::<8>()
                .0
                .iter()
                .map(|c| i64::from_le_bytes(*c))
                .collect(),
        )
    }

    /// Conservatively returns true ONLY when no file in this clean block can possibly
    /// satisfy the requested kinds, scope and numeric predicates.
    pub(super) fn can_skip(
        &self,
        sign: &Sign,
        kinds: &[usize],
        scope: &std::collections::HashSet<i64>,
        date: Bounds,
        size: Bounds,
    ) -> bool {
        if !sign.is_near() || !sign.changes.is_empty() || self.base_version != sign.version {
            return false;
        }
        if !kinds.iter().any(|&k| (self.kinds_mask & (1u8 << k)) != 0) {
            return true;
        }
        if !self.groups_overflow && !self.groups.iter().any(|g| scope.contains(g)) {
            return true;
        }
        date.excludes(self.min_date, self.max_date, self.has_null_date)
            || size.excludes(self.min_bytes, self.max_bytes, self.has_null_bytes)
    }
}

/// All blocks in the snapshot of a reader.
struct Blocks {
    all: Vec<Sign>,
    /// Optional clean-block zone maps indexed by block number.
    metas: Vec<Option<BlockMeta>>,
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
        let mut metas = vec![None; count as usize];
        let read =
            |all: &mut Vec<Sign>, metas: &mut Vec<Option<BlockMeta>>| -> rusqlite::Result<()> {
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
                // Load clean-block zone maps when table exists; missing/stale entries fail open.
                if let Ok(mut mq) = db.prepare_cached(
                    "SELECT block,base_version,kinds_mask,min_date,max_date,has_null_date,
                        min_bytes,max_bytes,has_null_bytes,groups_overflow,group_ids_blob
                 FROM file_index_block_meta WHERE block>=0 AND block<?1",
                ) {
                    let mut rows = mq.query([count])?;
                    while let Some(row) = rows.next()? {
                        let b: i64 = row.get(0)?;
                        let overflow: i64 = row.get(9)?;
                        let blob: Vec<u8> = row.get(10)?;
                        let Some(groups) = BlockMeta::decode_groups(&blob) else {
                            continue;
                        };
                        if let Some(slot) = metas.get_mut(b as usize) {
                            *slot = Some(BlockMeta {
                                base_version: row.get(1)?,
                                kinds_mask: row.get::<_, i64>(2)? as u8,
                                min_date: row.get(3)?,
                                max_date: row.get(4)?,
                                has_null_date: row.get::<_, i64>(5)? != 0,
                                min_bytes: row.get(6)?,
                                max_bytes: row.get(7)?,
                                has_null_bytes: row.get::<_, i64>(8)? != 0,
                                groups_overflow: overflow != 0,
                                groups,
                            });
                        }
                    }
                }
                Ok(())
            };
        read(&mut all, &mut metas).map_err(persistence)?;
        if let Some(sign) = all.last_mut() {
            sign.until = last;
        }
        Ok(Self { all, metas })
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
    used: Arc<AtomicU64>,
    // Retain the charged size separately because lazy columns grow shared parts in place.
    charged: usize,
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
}

// Parts can outlive eviction. A late notification only rechecks the current block.
type DirtyBlocks = Arc<Mutex<std::collections::HashSet<i64>>>;

/// What of the index is in memory, and how the background work on it is getting on.
#[derive(Default)]
pub(super) struct FileIndex {
    cache: RwLock<Cache>,
    dirty_blocks: DirtyBlocks,
    #[cfg(test)]
    parallel_blocks: AtomicU64,
    last_used_ms: AtomicU64,
    pub sender_dict: Arc<super::senders::SenderDictionary>,
    pub opt_flags: Arc<super::resources::OptFlags>,
    pub memory_budget: Arc<super::resources::MemoryBudget>,
    membership: Mutex<list::Membership>,
    /// Lists that wait until enough blocks are stored.
    waiting: AtomicUsize,
    working: Mutex<build::Working>,
    /// Grows each time that no stored block lacks the sizes by the posts.
    sized: AtomicU64,
    /// Whether the last list could be made from the index at once.
    ready: AtomicBool,
    /// Share this handle with the catalog so scan counters have one reset point.
    pub telemetry: Arc<super::resources::ScanTelemetry>,
    /// Contained scratch storage for exact high-cardinality spill (L4).
    pub scratch: std::sync::OnceLock<Arc<super::resources::ScratchSpace>>,
}

impl FileIndex {
    #[cfg(test)]
    fn first_decodes(&self) -> u64 {
        self.telemetry.first_decodes.load(Ordering::Relaxed)
    }

    fn cache(&self) -> RwLockReadGuard<'_, Cache> {
        self.cache.read().unwrap_or_else(|e| e.into_inner())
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
        *self.cache.write().unwrap_or_else(|e| e.into_inner()) = Cache::default();
        *self.membership.lock().unwrap_or_else(|e| e.into_inner()) = list::Membership::default();
        self.sender_dict.clear();
    }

    fn forget_unused(&self) {
        if now_ms().saturating_sub(self.last_used_ms.load(Ordering::Relaxed))
            > IDLE.as_millis() as u64
        {
            self.forget();
            self.last_used_ms.store(now_ms(), Ordering::Relaxed);
        }
    }

    fn touch(&self, held: &Held) {
        let now = now_ms();
        self.last_used_ms.store(now, Ordering::Relaxed);
        held.used.store(now, Ordering::Relaxed);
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
        let there = |held: &Held| {
            held.parts[kind]
                .clone()
                .filter(|part| part.columns().has(columns))
        };
        let held = {
            let cache = self.cache();
            let held = cache.blocks.get(&block);
            if let Some(held) = held
                && held.sign == *sign
                && let Some(part) = there(held)
            {
                self.touch(held);
                return Ok((part.len() > 0).then_some(part));
            }
            held.cloned()
        };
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
                // L22: If this clean block's base `FIRST` is already decoded in memory,
                // attach ONLY the missing optional column blobs without re-decoding `FIRST`.
                if sign.changes.is_empty()
                    && let Some(existing) = new.parts[kind].clone()
                    && !columns.has(Columns::NAMES)
                {
                    attach_missing_optional(db, block, kind, sign, &existing, columns)?;
                } else {
                    let had = new.parts[kind]
                        .as_ref()
                        .map_or(Columns::FIRST, |p| p.columns());
                    let part = self.read_part(db, block, kind, sign, columns.with(had))?;
                    let part = with_changes(part, block, kind, &new.changed, columns.with(had));
                    new.parts[kind] = Some(Arc::new(part));
                }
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
        self.touch(&new);
        let part = new.parts[kind].clone();
        self.keep(block, new);
        Ok(part.filter(|part| part.len() > 0))
    }

    /// Count actual FIRST decodes by scans, excluding empty kinds and background builds.
    fn read_part(
        &self,
        db: &Connection,
        block: i64,
        kind: usize,
        sign: &Sign,
        columns: Columns,
    ) -> Result<Part, ContractError> {
        let part = stored_part(db, block, kind, sign, columns)?;
        if part.len() > 0 {
            self.telemetry.first_decodes.fetch_add(1, Ordering::Relaxed);
        }
        Ok(part)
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
            let stored = self.read_part(db, block, kind, sign, columns)?;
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
        let limit =
            (self.memory_budget.limit_bytes().saturating_mul(4) / 5).clamp(64 << 20, 512 << 20);
        self.keep_with_limit(block, held, limit);
    }

    fn keep_with_limit(&self, block: i64, mut held: Held, limit: usize) {
        let mut cache = self.cache.write().unwrap_or_else(|e| e.into_inner());
        if let Some(old) = cache.blocks.remove(&block) {
            cache.bytes -= old.charged;
            if held.sign == old.sign {
                // Concurrent readers can fill different kinds of the same block.
                for (part, previous) in held.parts.iter_mut().zip(old.parts) {
                    if part.is_none() {
                        *part = previous;
                    }
                }
            }
        }
        // Release the notification lock before taking any part's predicate lock.
        let dirty =
            std::mem::take(&mut *self.dirty_blocks.lock().unwrap_or_else(|e| e.into_inner()));
        for id in dirty {
            if let Some(entry) = cache.blocks.get_mut(&id) {
                let current = entry.bytes();
                let previous = std::mem::replace(&mut entry.charged, current);
                cache.bytes = cache.bytes - previous + current;
            }
        }
        for part in held.parts.iter().flatten() {
            part.track_growth(block, &self.dirty_blocks);
        }
        held.charged = held.bytes();
        let admit = held.charged <= limit;
        let remaining = if admit { limit - held.charged } else { limit };
        if cache.bytes > remaining {
            let mut oldest: Vec<_> = cache
                .blocks
                .iter()
                .map(|(&id, h)| (h.used.load(Ordering::Relaxed), id))
                .collect();
            oldest.sort_unstable();
            for (_, id) in oldest {
                if cache.bytes <= remaining {
                    break;
                }
                if let Some(old) = cache.blocks.remove(&id) {
                    cache.bytes -= old.charged;
                }
            }
        }
        if admit {
            cache.bytes += held.charged;
            cache.blocks.insert(block, held);
        }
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

/// Attaches missing optional column blobs (`POSTED`, `PATTERNS`, `SET_NUMBER`) to an
/// already-decoded clean `Part` without re-reading or re-decoding `FIRST` (L22).
fn attach_missing_optional(
    db: &Connection,
    block: i64,
    kind: usize,
    sign: &Sign,
    part: &Part,
    columns: Columns,
) -> Result<(), ContractError> {
    if part.len() == 0 {
        return Ok(());
    }
    let read = |which: Columns| -> Result<Option<Vec<u8>>, ContractError> {
        db.prepare_cached("SELECT data FROM file_index WHERE part=?1")
            .and_then(|mut q| {
                q.query_row([part_key(block, kind, which)], |r| r.get(0))
                    .optional()
            })
            .map_err(persistence)
    };
    if columns.has(Columns::POSTED)
        && Columns(sign.stored).has(Columns::POSTED)
        && part.posted_col().is_none()
        && let Some(bytes) = read(Columns::POSTED)?
        && let Some(col) = columns::Ints::read(&mut columns::Reader(&bytes))
        && col.len() == part.len()
        && part.posted_lazy.set(col).is_ok()
    {
        part.changed_size();
    }
    if columns.has(Columns::PATTERNS)
        && part.patterns_col().is_none()
        && let Some(bytes) = read(Columns::PATTERNS)?
    {
        let from = &mut columns::Reader(&bytes);
        if let (Some(a), Some(b), Some(c)) =
            (Texts::read(from), Texts::read(from), Texts::read(from))
            && a.index.len() == part.len()
            && b.index.len() == part.len()
            && c.index.len() == part.len()
            && part.patterns_lazy.set([a, b, c]).is_ok()
        {
            part.changed_size();
        }
    }
    if columns.has(Columns::SET_NUMBER)
        && Columns(sign.stored).has(Columns::SET_NUMBER)
        && part.set_number_col().is_none()
        && let Some(bytes) = read(Columns::SET_NUMBER)?
    {
        let from = &mut columns::Reader(&bytes);
        if from.u8() == Some(part::SET_NUMBER_VERSION)
            && let Some(col) = Texts::read(from)
            && col.index.len() == part.len()
            && from.0.is_empty()
            && part.set_number_lazy.set(col).is_ok()
        {
            part.changed_size();
        }
    }
    Ok(())
}

/// A part from the stored columns. What is not stored of the names is read from the files.
fn stored_part(
    db: &Connection,
    block: i64,
    kind: usize,
    sign: &Sign,
    columns: Columns,
) -> Result<Part, ContractError> {
    try_stored_part(db, block, kind, sign, columns)?
        .ok_or_else(|| persistence("the index of files is damaged"))
}

/// A malformed FIRST is recoverable by the builder. Keep SQL failures distinct.
fn try_stored_part(
    db: &Connection,
    block: i64,
    kind: usize,
    sign: &Sign,
    columns: Columns,
) -> Result<Option<Part>, ContractError> {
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
        return Ok(Some(Part::new(block * BLOCK, &[], columns)));
    };
    let Some(mut part) = Part::read_first(&first) else {
        return Ok(None);
    };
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
    if columns.has(Columns::SET_NUMBER)
        && Columns(sign.stored).has(Columns::SET_NUMBER)
        && let Some(set_nums) = read(Columns::SET_NUMBER)?
    {
        // Isolate corrupt/mismatched optional SET_NUMBER blob to safe on-demand fallback.
        let _ = part.read_set_number(&set_nums);
    }
    let patterns = columns.has(Columns::PATTERNS) && part.patterns.is_none();
    let set_number = columns.has(Columns::SET_NUMBER) && part.set_number.is_none();
    if columns.has(Columns::NAMES) || patterns || set_number {
        if let Some(names) = read(Columns::NAMES)? {
            part.read_names(&names).ok_or_else(damaged)?;
        } else {
            part.names = Some(read_names(db, &part.files(block * BLOCK))?);
        }
    }
    if patterns {
        part.add_patterns();
    }
    if set_number {
        part.add_set_number();
    }
    if !columns.has(Columns::NAMES) {
        part.names = None;
    }
    Ok(Some(part))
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
    // Without the names of the files that stay, their patterns and set numbers come from the old part.
    let lacks_names = (columns.has(Columns::PATTERNS) || columns.has(Columns::SET_NUMBER))
        && part.names.is_none()
        && kept > 0;
    let mut wanted = columns;
    if lacks_names {
        wanted = wanted
            .without(Columns::PATTERNS)
            .without(Columns::SET_NUMBER);
    }
    let mut new = Part::new(first, &each, wanted);
    if lacks_names && (part.patterns.is_some() || part.set_number.is_some()) {
        let places: HashMap<i64, usize> = (0..part.len())
            .map(|at| (first + part.id(at), at))
            .collect();
        let only: Vec<&FileRow> = changed
            .values()
            .flatten()
            .filter(|r| r.kind == kind)
            .collect();
        let fresh = Part::new(
            first,
            &only,
            Columns::FIRST
                .with(Columns::PATTERNS)
                .with(Columns::SET_NUMBER),
        );
        let fresh_at: HashMap<i64, usize> = only
            .iter()
            .enumerate()
            .map(|(at, row)| (row.id, at))
            .collect();
        if let Some(old) = &part.patterns {
            new.patterns = fresh.patterns.as_ref().map(|fresh| {
                std::array::from_fn(|which| {
                    Texts::new(rows.iter().map(|row| match fresh_at.get(&row.id) {
                        Some(&at) => fresh[which].get(at),
                        None => places.get(&row.id).and_then(|&at| old[which].get(at)),
                    }))
                })
            });
        }
        if columns.has(Columns::SET_NUMBER)
            && let Some(old) = &part.set_number
        {
            new.set_number = fresh.set_number.as_ref().map(|fresh| {
                Texts::new(rows.iter().map(|row| match fresh_at.get(&row.id) {
                    Some(&at) => fresh.get(at),
                    None => places.get(&row.id).and_then(|&at| old.get(at)),
                }))
            });
        }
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
