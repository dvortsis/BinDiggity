//! The background work that stores the index, in short steps.

use super::{
    BLOCK, BlockMeta, Blocks, Columns, FORMAT, FORMAT_ROW, FileIndex, FileRow, KINDS,
    MOST_UNSTORED, Sign, part_key, parts_of, rows_between, stores_names, try_stored_part,
};
use crate::catalog::{SqliteCatalog, posted_size::look_up, repository::persistence};
use bindiggity_contracts::ContractError;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

/// Blocks that a crawl just filled are about to change again, because their files get parts and
/// sets. While there are fewer of them than this, they are left alone for some time.
const FEW_NEW: usize = if cfg!(test) { 1 } else { 17 };
const SETTLED: Duration = Duration::from_secs(30);
/// Changed files that lists read one by one. With more of them, their blocks are stored anew.
const MOST_CHANGES: usize = if cfg!(test) { 30 } else { 20_000 };
/// Connections that read at once while someone waits for a list.
const READERS: usize = 4;
/// A list waits for the background work if it was at it this short a time ago.
pub(super) const AT_WORK: Duration = Duration::from_secs(10);

/// How far the index is stored after a step.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FileIndexStep {
    /// Blocks of files that lists can use.
    pub stored: u64,
    pub blocks: u64,
    /// There is nothing to do until files change.
    pub finished: bool,
}

/// When the background work was last seen.
#[derive(Default)]
pub(super) struct Working {
    steps: usize,
    ended: Option<Instant>,
    /// The newest file, and since when.
    newest: Option<(i64, Instant)>,
}

struct AtWork<'a>(&'a FileIndex);

impl Drop for AtWork<'_> {
    fn drop(&mut self) {
        let mut working = self.0.working.lock().unwrap_or_else(|e| e.into_inner());
        working.steps -= 1;
        working.ended = Some(Instant::now());
    }
}

/// The columns of a block, ready to be stored.
pub(super) struct Made {
    block: i64,
    version: i64,
    columns: Columns,
    /// Clean-block zone map metadata written atomically with a full block store.
    meta: Option<BlockMeta>,
    /// The changes that these columns have.
    changes: Arc<Vec<(i64, i64)>>,
    data: Vec<(i64, Option<Vec<u8>>)>,
}

impl FileIndex {
    /// Whether waiting for more stored blocks makes sense.
    pub(super) fn is_at_work(&self) -> bool {
        let working = self.working.lock().unwrap_or_else(|e| e.into_inner());
        working.steps > 0 || working.ended.is_some_and(|ended| ended.elapsed() < AT_WORK)
    }

    fn work(&self) -> AtWork<'_> {
        self.working.lock().unwrap_or_else(|e| e.into_inner()).steps += 1;
        AtWork(self)
    }

    /// Whether no files were added for a while.
    fn is_settled(&self, newest: i64) -> bool {
        let mut working = self.working.lock().unwrap_or_else(|e| e.into_inner());
        match working.newest {
            Some((file, since)) if file == newest => since.elapsed() >= SETTLED,
            _ => {
                working.newest = Some((newest, Instant::now()));
                false
            }
        }
    }
}

fn needs_meta(blocks: &Blocks, block: i64) -> bool {
    blocks.metas[block as usize]
        .as_ref()
        .is_none_or(|m| m.base_version != blocks.all[block as usize].version)
}

/// Which blocks to store in full, and which only need optional columns.
fn choose(index: &FileIndex, blocks: &Blocks) -> (Vec<i64>, Vec<i64>) {
    // The last block gets more files.
    let complete = &blocks.all[..blocks.all.len().saturating_sub(1)];
    let numbered = || (0..).zip(complete);
    let mut store: Vec<i64> = numbered()
        .filter(|(_, sign)| !sign.is_near())
        .map(|(block, _)| block)
        .collect();
    let newest = blocks.all.last().and_then(|sign| sign.until).unwrap_or(0);
    let settled = index.is_settled(newest);
    if store.len() < FEW_NEW && !settled {
        store.clear();
    }
    let changes: usize = complete.iter().map(|sign| sign.changes.len()).sum();
    if store.is_empty() && changes > MOST_CHANGES {
        store = numbered()
            .filter(|(_, s)| !s.changes.is_empty())
            .map(|(b, _)| b)
            .collect();
        store.sort_by_key(|&block| std::cmp::Reverse(complete[block as usize].changes.len()));
        store.truncate(store.len().div_ceil(2));
    }
    let optional = numbered()
        .filter(|(block, sign)| {
            sign.is_near() && (!Columns(sign.stored).has(OPTIONAL) || needs_meta(blocks, *block))
        })
        .map(|(block, _)| block)
        .collect();
    (store, optional)
}

/// Reads a block from the tables and puts it into columns.
fn make(
    db: &Connection,
    blocks: &Blocks,
    block: i64,
    reuse_sizes: bool,
) -> Result<Made, ContractError> {
    let sign = &blocks.all[block as usize];
    let mut rows = rows_between(db, block * BLOCK, (block + 1) * BLOCK - 1)?;
    // The sizes by the posts take longest, so those of the files that stayed the same are kept.
    let sized = Columns(sign.stored).has(Columns::POSTED);
    if sized {
        keep_sizes(db, sign, block, &mut rows, reuse_sizes)?;
    }
    let with = |columns: Columns| match sized {
        true => columns.with(Columns::POSTED),
        false => columns,
    };
    let names = Columns::FIRST
        .with(Columns::NAMES)
        .with(Columns::PATTERNS)
        .with(Columns::SET_NUMBER);
    let mut data = Vec::new();
    for (kind, part) in parts_of(block, &rows, |kind| match stores_names(kind) {
        true => with(names),
        false => with(Columns::FIRST),
    })
    .iter()
    .enumerate()
    {
        let there = part.len() > 0;
        for (which, bytes) in [
            (Columns::FIRST, there.then(|| part.write_first())),
            (Columns::PATTERNS, part.write_patterns().filter(|_| there)),
            (
                Columns::SET_NUMBER,
                part.write_set_number().filter(|_| there),
            ),
            (Columns::NAMES, part.write_names().filter(|_| there)),
            (Columns::POSTED, part.write_posted().filter(|_| there)),
        ] {
            data.push((part_key(block, kind, which), bytes));
        }
    }
    // New base version will be sign.version + 1 when stored.
    let meta = BlockMeta::from_rows(sign.version + 1, &rows);
    Ok(Made {
        block,
        version: sign.version,
        columns: with(names),
        meta: Some(meta),
        changes: sign.changes.clone(),
        data,
    })
}

fn keep_sizes(
    db: &Connection,
    sign: &Sign,
    block: i64,
    rows: &mut [FileRow],
    reuse_sizes: bool,
) -> Result<(), ContractError> {
    let changed: HashSet<i64> = sign.changes.iter().map(|(file, _)| *file).collect();
    let mut sizes: HashMap<i64, i64> = HashMap::new();
    let columns = Columns::FIRST.with(Columns::POSTED);
    if reuse_sizes {
        for kind in 0..KINDS.len() {
            let Some(part) = try_stored_part(db, block, kind, sign, columns)? else {
                // A damaged base cannot associate stored sizes with authoritative IDs.
                continue;
            };
            for at in 0..part.len() {
                if let Some(size) = part.posted.as_ref().and_then(|posted| posted.get(at)) {
                    sizes.insert(block * BLOCK + part.id(at), size);
                }
            }
        }
    }
    for row in rows.iter_mut().filter(|row| row.bytes.is_none()) {
        row.posted = match sizes.get(&row.id).filter(|_| !changed.contains(&row.id)) {
            Some(size) => Some(*size),
            None => Some(look_up(db, row.id, "")?.unwrap_or(-1)),
        };
    }
    Ok(())
}

const OPTIONAL: Columns = Columns(Columns::POSTED.0 | Columns::SET_NUMBER.0);

/// Derive missing columns in base-row order. The change overlay stays separate.
fn make_optional(db: &Connection, blocks: &Blocks, block: i64) -> Result<Made, ContractError> {
    let sign = &blocks.all[block as usize];
    let backfill = needs_meta(blocks, block);
    let mut parts = Vec::new();
    let missing = OPTIONAL.without(Columns(sign.stored));
    // Whatever is stored about a file that changed is not used.
    let changed: HashSet<i64> = sign.changes.iter().map(|(file, _)| *file).collect();
    let mut data = Vec::new();
    for (kind, &content_type) in KINDS.iter().enumerate() {
        let set_numbers = missing.has(Columns::SET_NUMBER) && stores_names(kind);
        if !backfill && !set_numbers && !missing.has(Columns::POSTED) {
            continue;
        }
        // stored_part derives missing set numbers from FIRST and NAMES.
        let columns = if set_numbers {
            Columns::FIRST.with(Columns::SET_NUMBER)
        } else {
            Columns::FIRST
        };
        let Some(mut part) = try_stored_part(db, block, kind, sign, columns)? else {
            // Even POSTED reuse would decode the damaged FIRST again.
            return make(db, blocks, block, false);
        };
        // Empty kinds normally have no blob. Only unchanged rows must be in the base.
        if part.len() == 0
            && db
                .prepare_cached(
                    "SELECT EXISTS(SELECT 1 FROM files f WHERE content_type=?1
             AND file_id BETWEEN ?2 AND ?3
             AND NOT EXISTS(SELECT 1 FROM file_index_changes c WHERE c.file_id=f.file_id))",
                )
                .and_then(|mut q| {
                    q.query_row(
                        params![
                            crate::catalog::content_type_name(content_type),
                            block * BLOCK,
                            (block + 1) * BLOCK - 1
                        ],
                        |row| row.get::<_, bool>(0),
                    )
                })
                .map_err(persistence)?
        {
            return make(db, blocks, block, false);
        }
        if set_numbers {
            let bytes = part.write_set_number().filter(|_| part.len() > 0);
            data.push((part_key(block, kind, Columns::SET_NUMBER), bytes));
        }
        if missing.has(Columns::POSTED) {
            let mut sizes = Vec::with_capacity(part.len());
            for at in 0..part.len() {
                let file = block * BLOCK + part.id(at);
                sizes.push(if part.bytes.get(at).is_some() || changed.contains(&file) {
                    None
                } else {
                    Some(look_up(db, file, "")?.unwrap_or(-1))
                });
            }
            part.posted = Some(super::columns::Ints::new(&sizes));
            let bytes = part.write_posted().filter(|_| part.len() > 0);
            data.push((part_key(block, kind, Columns::POSTED), bytes));
        }
        if backfill {
            parts.push(part);
        }
    }
    Ok(Made {
        block,
        version: sign.version,
        columns: missing,
        meta: backfill.then(|| BlockMeta::from_parts(sign.version, &parts)),
        changes: Arc::default(),
        data,
    })
}

/// Stores the blocks that did not change as a whole meanwhile.
fn store(tx: &Connection, made: &[Made], optional_only: bool) -> rusqlite::Result<()> {
    let mut version = tx.prepare_cached("SELECT version FROM file_index_blocks WHERE block=?1")?;
    let mut put =
        tx.prepare_cached("INSERT OR REPLACE INTO file_index(part,data) VALUES(?1,?2)")?;
    let mut remove = tx.prepare_cached("DELETE FROM file_index WHERE part=?1")?;
    let mut note = tx.prepare_cached(
        "INSERT INTO file_index_blocks(block,version,stored) VALUES(?1,?2,?3)
         ON CONFLICT(block) DO UPDATE SET version=excluded.version,stored=excluded.stored",
    )?;
    let mut note_optional = tx.prepare_cached(
        "UPDATE file_index_blocks SET stored = stored | ?2 WHERE block=?1 AND version=?3",
    )?;
    let mut put_meta = tx.prepare_cached(
        "INSERT OR REPLACE INTO file_index_block_meta(
            block,base_version,kinds_mask,min_date,max_date,has_null_date,
            min_bytes,max_bytes,has_null_bytes,groups_overflow,group_ids_blob
         ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
    )?;
    let mut done =
        tx.prepare_cached("DELETE FROM file_index_changes WHERE file_id=?1 AND change=?2")?;
    for made in made {
        let now: Option<i64> = version.query_row([made.block], |r| r.get(0)).optional()?;
        if now.unwrap_or(0) != made.version {
            continue;
        }
        for (part, bytes) in &made.data {
            match bytes {
                Some(bytes) => put.execute(params![part, bytes])?,
                None => remove.execute([part])?,
            };
        }
        if let Some(meta) = &made.meta {
            put_meta.execute(params![
                made.block,
                meta.base_version,
                i64::from(meta.kinds_mask),
                meta.min_date,
                meta.max_date,
                i64::from(meta.has_null_date),
                meta.min_bytes,
                meta.max_bytes,
                i64::from(meta.has_null_bytes),
                i64::from(meta.groups_overflow),
                meta.encode_groups(),
            ])?;
        }
        if optional_only && !made.columns.has(Columns::FIRST) {
            // L2: Transactional OR only when base version still matches.
            // Never clear file_index_changes on optional-only backfill.
            if made.columns.0 != 0 {
                note_optional.execute(params![made.block, made.columns.0, made.version])?;
            }
        } else {
            let new_version = made.version + 1;
            note.execute(params![made.block, new_version, made.columns.0])?;
            for (file, change) in made.changes.iter() {
                done.execute([file, change])?;
            }
        }
    }
    Ok(())
}

impl SqliteCatalog {
    /// Whether a list waits for the index, so that the next step should follow at once.
    pub fn is_file_index_awaited(&self) -> bool {
        self.file_index.waiting.load(Ordering::Relaxed) > 0
    }

    /// Stores some blocks of the index of files that lists are made from. Lists are right
    /// without it, and this keeps other writes waiting for a moment only.
    pub fn file_index_step(&self) -> Result<FileIndexStep, ContractError> {
        let _priority =
            crate::storage::io_priority::BackgroundIoGuard::enter_below_normal_from_settings();
        let index = &self.file_index;
        index.forget_unused();
        let _at_work = index.work();
        let (blocks, format) = self.with_reader(|db| {
            let tx = db.unchecked_transaction().map_err(persistence)?;
            let format: Option<i64> = tx
                .query_row(
                    "SELECT version FROM file_index_blocks WHERE block=?1",
                    [FORMAT_ROW],
                    |r| r.get(0),
                )
                .optional()
                .map_err(persistence)?;
            Ok((Blocks::read(&tx)?, format))
        })?;
        if format != Some(FORMAT) {
            self.begin_file_index()?;
        }
        let (to_store, to_backfill) = choose(index, &blocks);
        let ready = format == Some(FORMAT) && blocks.unstored() <= MOST_UNSTORED;
        index.ready.store(ready, Ordering::Relaxed);
        let count = blocks.all.len();
        if to_backfill
            .iter()
            .all(|&block| Columns(blocks.all[block as usize].stored).has(Columns::POSTED))
        {
            index.sized.fetch_add(1, Ordering::Relaxed);
        }
        let optional_only = to_store.is_empty();
        // Skip optional backfill writes under low-disk pressure.
        if optional_only && crate::storage::lifecycle::disk_is_low(self.catalog_dir()) {
            return Ok(FileIndexStep {
                stored: (count - blocks.unstored()) as u64,
                blocks: count as u64,
                finished: true,
            });
        }
        let work = if optional_only {
            &to_backfill
        } else {
            &to_store
        };
        let mut step = FileIndexStep {
            stored: (count - blocks.unstored()) as u64,
            blocks: count as u64,
            finished: work.is_empty(),
        };
        if !work.is_empty() {
            let awaited = self.is_file_index_awaited();
            let readers = if awaited { READERS } else { 1 };
            let next = work.len().min(self.file_index_pace.next());
            let mut made = Vec::with_capacity(next);
            std::thread::scope(|scope| {
                let tasks: Vec<_> = work[..next]
                    .chunks(next.div_ceil(readers))
                    .map(|work| {
                        scope.spawn(|| {
                            let _priority =
                                crate::storage::io_priority::BackgroundIoGuard::enter_if(
                                    crate::qol::background_io_priority_enabled() && !awaited,
                                );
                            self.make_blocks(work, optional_only)
                        })
                    })
                    .collect();
                for task in tasks {
                    let part = task.join().map_err(|_| persistence("a reader panicked"))?;
                    made.extend(part?);
                }
                Ok::<_, ContractError>(())
            })?;
            self.let_checkpoint_catch_up();
            let took = self.store_blocks(&made, optional_only)?;
            self.file_index_pace.took(next, took);
            step.stored += if optional_only { 0 } else { next as u64 };
        }
        Ok(step)
    }

    /// Returns how long this kept other writes waiting.
    pub(super) fn store_blocks(
        &self,
        made: &[Made],
        optional_only: bool,
    ) -> Result<Duration, ContractError> {
        let mut handle = self.lock_after_others()?;
        let began = Instant::now();
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        store(&tx, made, optional_only).map_err(persistence)?;
        tx.commit().map_err(persistence)?;
        Ok(began.elapsed())
    }

    /// Reads these blocks on a connection of its own.
    pub(super) fn make_blocks(
        &self,
        work: &[i64],
        optional_only: bool,
    ) -> Result<Vec<Made>, ContractError> {
        let reader = self.open_dedicated_read_connection()?;
        let tx = reader.unchecked_transaction().map_err(persistence)?;
        let blocks = Blocks::read(&tx)?;
        let mut made = Vec::with_capacity(work.len());
        for &block in work {
            // The files at the end can be gone since these blocks were chosen.
            if block as usize + 1 >= blocks.all.len() {
                continue;
            }
            made.push(if optional_only {
                if !blocks.all[block as usize].is_stored() {
                    continue;
                }
                make_optional(&tx, &blocks, block)?
            } else {
                make(&tx, &blocks, block, true)?
            });
        }
        Ok(made)
    }

    /// Clears what another version of the application stored in its own way.
    fn begin_file_index(&self) -> Result<(), ContractError> {
        let mut handle = self.lock_after_others()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        tx.execute_batch(&format!(
            "UPDATE file_index_blocks SET version=version+1,stored=0 WHERE block>=0;
             DELETE FROM file_index;
             DELETE FROM file_index_block_meta;
             INSERT OR REPLACE INTO file_index_blocks(block,version,stored) VALUES({FORMAT_ROW},{FORMAT},0);"
        ))
        .map_err(persistence)?;
        tx.commit().map_err(persistence)
    }
}
