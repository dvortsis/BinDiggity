//! About how large a file is by its posts, for files whose own size is not known yet.
//!
//! Finding it out takes a few reads from random places on the disk for each file. For a
//! newsgroup of 100,000 archives on a slow disk that is most of the time a grouped list takes.
//! So sizes are kept in memory once they are found, and a list that would have to wait too
//! long for them is shown without the rest while they are added up in the background.
use super::{
    SqliteCatalog,
    aggregate::{Held, Key},
    browse::{PopulationSpec, ScopeSize},
    repository::persistence,
};
use crate::query::Drive;
use bindiggity_contracts::{ContractError, FileId, QueryPublicationMeta};
use rusqlite::{Connection, params_from_iter};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};

/// Null when nothing can be said about the size.
///
/// All parts but the last are equally large, so this reads two rows where a sum would read
/// thousands. Sizes come from strangers, and the cast keeps one that is too large a number.
const POSTED_BYTES: &str = "SELECT CAST(nullif((a.range_end-a.range_start)*(z.part_number-1)+(z.range_end-z.range_start),0) AS INTEGER)
    FROM file_segments z CROSS JOIN file_segments a
    WHERE z.segment_id=(SELECT s.segment_id FROM file_segments s
        WHERE s.file_id=?1 AND s.variant_id=1 ORDER BY s.part_number DESC LIMIT 1)
      AND a.segment_id=(SELECT s.segment_id FROM file_segments s
        WHERE s.file_id=?1 AND s.variant_id=1 ORDER BY s.part_number LIMIT 1)";

/// How long a list may take to look up sizes that are not in memory.
const PATIENCE: Duration = Duration::from_millis(500);
const BLOCK: i64 = 1024;
/// Blocks held at most, which is 128 MiB or up to 16 million files.
const MAX_BLOCKS: usize = 16_384;
/// More new parts than this take longer to go through than the sizes are worth.
const MAX_NEW_PARTS: i64 = 3_000_000;
const MAX_CHANGED: usize = 500_000;

pub(crate) fn posted_bytes(db: &Connection, file: FileId) -> Result<Option<i64>, ContractError> {
    look_up(
        db,
        file.get(),
        "AND EXISTS(SELECT 1 FROM files WHERE file_id=?1 AND known_bytes IS NULL)",
    )
}

fn look_up(db: &Connection, file: i64, and: &str) -> Result<Option<i64>, ContractError> {
    let found = db
        .prepare_cached(&format!("{POSTED_BYTES} {and}"))
        .and_then(|mut q| {
            q.query_map([file], |r| r.get::<_, Option<i64>>(0))?
                .next()
                .transpose()
        });
    Ok(found.map_err(persistence)?.flatten())
}

#[derive(Default)]
struct State {
    /// By file ID: the size, -1 when nothing can be said about it, and 0 while it was not
    /// looked up.
    blocks: HashMap<i64, Box<[i64; BLOCK as usize]>>,
    /// The last file segment that was taken into account.
    mark: i64,
    /// Files that got more parts, with the mark that covers these parts. Who reads an older
    /// state of the catalog must not store a size for them.
    changed: HashMap<i64, i64>,
    /// Who reads a state older than this mark must not store anything.
    floor: i64,
    /// How often the sizes of a whole list were completed.
    fills: u64,
    /// Leaves out every size that is not in memory, as if the disk were very slow.
    #[cfg(test)]
    slow: bool,
}

impl State {
    fn slot(&mut self, file: i64) -> Option<&mut i64> {
        let (block, at) = (file.div_euclid(BLOCK), file.rem_euclid(BLOCK) as usize);
        if self.blocks.len() >= MAX_BLOCKS && !self.blocks.contains_key(&block) {
            return None;
        }
        let block = self
            .blocks
            .entry(block)
            .or_insert_with(|| Box::new([0; BLOCK as usize]));
        Some(&mut block[at])
    }

    fn known(&self, file: i64) -> Option<Option<i64>> {
        let block = self.blocks.get(&file.div_euclid(BLOCK))?;
        match block[file.rem_euclid(BLOCK) as usize] {
            0 => None,
            size => Some((size > 0).then_some(size)),
        }
    }
}

/// The sizes found so far. IDs of deleted files are not used again, so nothing is removed.
#[derive(Default)]
pub(super) struct PostedSizes(Mutex<State>);

impl PostedSizes {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[cfg(test)]
    pub fn slow(&self) {
        self.lock().slow = true;
    }
}

/// How complete the sizes of a cached list are.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct SizeProgress {
    /// Files whose size was not looked up, because that would have taken too long.
    missing: u64,
    /// How many lists had been completed when this one was begun.
    fills: u64,
}

/// Finds the sizes for one pass over a list.
pub(super) struct Sizer<'a> {
    db: &'a Connection,
    shared: &'a PostedSizes,
    /// The last file segment that this pass can see.
    seen: i64,
    /// Time left for lookups. Without a limit, every size is found.
    left: Option<Duration>,
    pub progress: SizeProgress,
}

impl<'a> Sizer<'a> {
    /// Finds every size, however long that takes.
    pub fn patient(db: &'a Connection, shared: &'a PostedSizes) -> Result<Self, ContractError> {
        let seen: i64 = db
            .query_row(
                "SELECT coalesce(max(segment_id),0) FROM file_segments",
                [],
                |r| r.get(0),
            )
            .map_err(persistence)?;
        let (mark, fills) = {
            let mut state = shared.lock();
            if state.blocks.is_empty() || seen - state.mark > MAX_NEW_PARTS {
                state.blocks.clear();
                state.changed.clear();
                (state.mark, state.floor) = (seen, seen);
            }
            // Deleting the last parts frees their IDs for new ones.
            state.mark = state.mark.min(seen);
            (state.mark, state.fills)
        };
        if seen > mark {
            let changed: Vec<i64> = db
                .prepare("SELECT DISTINCT file_id FROM file_segments WHERE segment_id>?")
                .and_then(|mut q| q.query_map([mark], |r| r.get(0))?.collect())
                .map_err(persistence)?;
            let mut state = shared.lock();
            for file in changed {
                if state.known(file).is_some()
                    && let Some(slot) = state.slot(file)
                {
                    *slot = 0;
                }
                let newest = state.changed.entry(file).or_default();
                *newest = seen.max(*newest);
            }
            if state.changed.len() > MAX_CHANGED {
                state.changed.clear();
                state.floor = state.floor.max(seen);
            }
            state.mark = state.mark.max(seen);
        }
        Ok(Self {
            db,
            shared,
            seen,
            left: None,
            progress: SizeProgress { missing: 0, fills },
        })
    }

    /// Leaves sizes out when finding them would hold up the list.
    pub fn hurried(db: &'a Connection, shared: &'a PostedSizes) -> Result<Self, ContractError> {
        let mut sizer = Self::patient(db, shared)?;
        sizer.left = Some(PATIENCE);
        #[cfg(test)]
        if shared.lock().slow {
            sizer.left = Some(Duration::ZERO);
        }
        Ok(sizer)
    }

    pub fn size(&mut self, file: i64) -> Result<Option<i64>, ContractError> {
        if let Some(size) = self.shared.lock().known(file) {
            return Ok(size);
        }
        if self.left.is_some_and(|left| left.is_zero()) {
            self.progress.missing += 1;
            return Ok(None);
        }
        let began = Instant::now();
        let size = look_up(self.db, file, "")?;
        if let Some(left) = &mut self.left {
            *left = left.saturating_sub(began.elapsed());
        }
        let mut state = self.shared.lock();
        let current = self.seen >= state.floor
            && (state.changed.get(&file)).is_none_or(|&mark| self.seen >= mark);
        if current && let Some(slot) = state.slot(file) {
            *slot = size.unwrap_or(-1);
        }
        Ok(size)
    }
}

/// The number of this fill among all.
struct Filled(u64);

impl Held for Filled {
    fn held_bytes(&self) -> usize {
        size_of::<Self>()
    }
}

fn fill(
    db: &Connection,
    spec: &PopulationSpec,
    shared: &PostedSizes,
) -> Result<Filled, ContractError> {
    let drive = match ScopeSize::read(db, &spec.scope, spec.content_type)? {
        Some(size) => size.drive(db, spec.search_phrase.as_deref())?,
        None => Drive::Files,
    };
    let (pop, source) = spec.build(drive)?;
    let mut files: Vec<i64> = db
        .prepare(&format!(
            "{} SELECT f.file_id FROM {source} f WHERE f.known_bytes IS NULL",
            pop.sql
        ))
        .and_then(|mut q| {
            q.query_map(params_from_iter(&pop.args), |r| r.get(0))?
                .collect()
        })
        .map_err(persistence)?;
    // Parts are stored about in the order of their files.
    files.sort_unstable();
    let mut sizer = Sizer::patient(db, shared)?;
    for file in files {
        sizer.size(file)?;
    }
    let mut state = shared.lock();
    state.fills += 1;
    Ok(Filled(state.fills))
}

impl SqliteCatalog {
    /// Whether a list lacks sizes that will be there if it is asked for again. Finds them in
    /// the background, and then has the list with this key made anew.
    pub(super) fn sizes_pending(
        &self,
        spec: &PopulationSpec,
        meta: &QueryPublicationMeta,
        list: &Key,
        sizes: SizeProgress,
    ) -> Result<bool, ContractError> {
        if sizes.missing == 0 {
            return Ok(false);
        }
        let key = spec.key("posted-sizes", "", meta.policy_generation);
        let (owned, shared) = (spec.clone(), Arc::clone(&self.posted_sizes));
        let filled = self
            .aggregates
            .get(key, meta.clone(), Duration::ZERO, move |db| {
                fill(db, &owned, &shared)
            })?;
        let Some(filled) = filled else {
            return Ok(true);
        };
        let newer = filled.value.0 > sizes.fills;
        if newer {
            self.aggregates.expire(list);
        }
        Ok(newer)
    }

    /// Sizes by the posts, for those of the files whose own size is not known.
    pub fn posted_sizes(
        &self,
        files: impl IntoIterator<Item = FileId>,
    ) -> Result<HashMap<i64, i64>, ContractError> {
        let db = self.checkout_reader()?;
        let mut sizes = HashMap::new();
        for file in files {
            if let Some(bytes) = posted_bytes(&db, file)? {
                sizes.insert(file.get(), bytes);
            }
        }
        Ok(sizes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::browse_tests::{catalog, sql};

    fn size(cat: &SqliteCatalog, file: i64) -> Option<i64> {
        let db = cat.checkout_reader().unwrap();
        Sizer::patient(&db, &cat.posted_sizes)
            .unwrap()
            .size(file)
            .unwrap()
    }

    #[test]
    fn sizes_are_kept_until_a_file_gets_more_parts() {
        let (fx, _, _) = catalog(20);
        let cat = &fx.catalog;
        let add = |file: i64, part: i64| {
            sql(
                cat,
                &format!(
                    "INSERT INTO file_segments(file_id,article_id,part_number,range_start,range_end)
                     SELECT file_id,article_id,{part},0,100 FROM file_segments WHERE file_id={file} LIMIT 1;"
                ),
            )
        };
        sql(cat, "UPDATE file_segments SET range_start=0,range_end=100;");
        assert_eq!((size(cat, 1), size(cat, 2)), (Some(100), Some(100)));
        assert_eq!(size(cat, 999), None);
        // Nothing in the application changes a part, so this shows what is read again.
        sql(
            cat,
            "UPDATE file_segments SET range_end=50 WHERE file_id=2;",
        );
        add(1, 3);
        assert_eq!((size(cat, 1), size(cat, 2)), (Some(300), Some(100)));

        // A pass that began before a part arrived must not store the size without it.
        let db = cat.checkout_reader().unwrap();
        let before = db.unchecked_transaction().unwrap();
        let mut old = Sizer::patient(&before, &cat.posted_sizes).unwrap();
        add(3, 2);
        assert_eq!(size(cat, 1), Some(300));
        assert_eq!(old.size(3).unwrap(), Some(100));
        assert_eq!(old.size(4).unwrap(), Some(100));
        assert_eq!(size(cat, 3), Some(200));
        // It may store what has not changed.
        sql(
            cat,
            "UPDATE file_segments SET range_end=50 WHERE file_id=4;",
        );
        assert_eq!(size(cat, 4), Some(100));
    }
}
