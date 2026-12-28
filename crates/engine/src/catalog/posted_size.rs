//! About how large a file is by its posts, for files whose own size is not known yet.
//!
//! Finding it out takes a few reads from random places on the disk for each file. For a
//! newsgroup of 100,000 archives on a slow disk that is most of the time a grouped list takes.
//! So sizes are kept in memory once they are found, and a list that would have to wait too
//! long for them is shown without the rest while they are added up in the background.
use super::{
    SqliteCatalog,
    aggregate::{Held, Key, Rank},
    browse::PopulationSpec,
    repository::persistence,
};
use bindiggity_contracts::{ContractError, FileId, QueryPublicationMeta};
use rusqlite::Connection;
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
const GLANCE: Duration = Duration::from_millis(150);
const BLOCK: i64 = 1024;
/// Blocks held at most, which is 128 MiB or up to 16 million files.
const MAX_BLOCKS: usize = 16_384;
/// More new parts than this take longer to go through than the sizes are worth.
const MAX_NEW_PARTS: i64 = 3_000_000;
const MAX_CHANGED: usize = 500_000;
/// Files whose sizes are found before others may use the disk again.
const FILL_STEP: usize = 1_000;

pub(crate) fn posted_bytes(db: &Connection, file: FileId) -> Result<Option<i64>, ContractError> {
    look_up(
        db,
        file.get(),
        "AND EXISTS(SELECT 1 FROM files WHERE file_id=?1 AND known_bytes IS NULL)",
    )
}

pub(super) fn look_up(db: &Connection, file: i64, and: &str) -> Result<Option<i64>, ContractError> {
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

    /// Forgets the sizes of files that got parts, of which `last` is the newest.
    fn changed(&mut self, last: i64, files: impl IntoIterator<Item = i64>) {
        for file in files {
            if self.known(file).is_some()
                && let Some(slot) = self.slot(file)
            {
                *slot = 0;
            }
            let newest = self.changed.entry(file).or_default();
            *newest = last.max(*newest);
        }
        if self.changed.len() > MAX_CHANGED {
            self.changed.clear();
            self.floor = self.floor.max(last);
        }
        self.mark = self.mark.max(last);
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

    /// A committed crawl batch added parts to these files. `before` and `last` are the newest
    /// file segments without and with them.
    ///
    /// Without this, every list would look through all parts that came since the last one, and
    /// a fast crawl brings millions of them a minute.
    pub fn grew(&self, before: i64, last: i64, files: impl IntoIterator<Item = i64>) {
        let mut state = self.lock();
        // Deleting the last parts frees their IDs, and these parts may have taken them.
        state.mark = state.mark.min(before);
        // Nobody has asked for a size yet, or parts are missing that only a look will find.
        if !state.blocks.is_empty() && state.mark >= before && state.mark < last {
            state.changed(last, files);
        }
    }

    #[cfg(test)]
    pub fn slow(&self) {
        self.lock().slow = true;
    }
}

/// How complete the sizes of a cached list are.
#[derive(Clone, Debug, Default)]
pub(super) struct SizeProgress {
    /// Files whose size was not looked up, because that would have taken too long.
    missing: Vec<i64>,
    /// How many lists had been completed when this one was begun.
    fills: u64,
    /// The background work on the index of files finds the sizes of others. This is how often
    /// it had found all when the list was made.
    index: Option<u64>,
}

impl SizeProgress {
    pub fn is_complete(&self) -> bool {
        self.missing.is_empty() && self.index.is_none()
    }
}

impl Held for SizeProgress {
    fn held_bytes(&self) -> usize {
        self.missing.held_bytes()
    }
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
            shared.lock().changed(seen, changed);
        }
        Ok(Self {
            db,
            shared,
            seen,
            left: None,
            progress: SizeProgress {
                fills,
                ..SizeProgress::default()
            },
        })
    }

    /// Finds a few sizes at once, for a list that is only shown until the whole one is there.
    pub fn brief(db: &'a Connection, shared: &'a PostedSizes) -> Self {
        Self {
            db,
            shared,
            // Knows nothing of new parts, so it must not store anything.
            seen: -1,
            left: Some(GLANCE),
            progress: SizeProgress::default(),
        }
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

    /// Whether a size that is not in memory would be looked up.
    pub fn has_time(&self) -> bool {
        self.left.is_none_or(|left| !left.is_zero())
    }

    /// Leaves out a size that the index of files will have.
    pub fn wait_for(&mut self, found: u64) {
        self.progress.index = Some(found);
    }

    pub fn size(&mut self, file: i64) -> Result<Option<i64>, ContractError> {
        if let Some(size) = self.shared.lock().known(file) {
            return Ok(size);
        }
        if self.left.is_some_and(|left| left.is_zero()) {
            self.progress.missing.push(file);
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

/// Finds the sizes that a list was made without. What is found is kept, also when this stops.
fn fill(db: &Connection, files: &[i64], shared: &PostedSizes) -> Result<Filled, ContractError> {
    let mut files = files.to_vec();
    // Parts are stored about in the order of their files.
    files.sort_unstable();
    for step in files.chunks(FILL_STEP) {
        let began = Instant::now();
        let mut sizer = Sizer::patient(db, shared)?;
        for &file in step {
            sizer.size(file)?;
        }
        // A read that stays open for minutes keeps a crawl's log from being cleared, and the
        // parts that come meanwhile would be missing here.
        db.execute_batch("COMMIT; BEGIN").map_err(persistence)?;
        if step.len() == FILL_STEP {
            // Nobody waits for this. Whoever crawls or browses needs the disk more.
            std::thread::sleep(began.elapsed().min(Duration::from_secs(1)));
        }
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
        sizes: &SizeProgress,
    ) -> Result<bool, ContractError> {
        if sizes.is_complete() {
            return Ok(false);
        }
        if let Some(found) = sizes.index
            && self.file_index.sized() > found
        {
            self.aggregates.expire(list);
            return Ok(true);
        }
        if sizes.missing.is_empty() {
            return Ok(true);
        }
        let key = spec.key("posted-sizes", "", meta.policy_generation);
        let (files, shared) = (sizes.missing.clone(), Arc::clone(&self.posted_sizes));
        let filled =
            self.aggregates
                .get(key, Rank::Extra, meta.clone(), Duration::ZERO, move |db| {
                    fill(db, &files, &shared)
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
    use crate::catalog::{
        CrawlCandidate,
        browse_tests::{catalog, sql},
    };
    use bindiggity_contracts::ContentType;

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

    #[test]
    fn a_crawl_reports_which_files_grew() {
        let (fx, _, epochs) = catalog(20);
        let cat = &fx.catalog;
        let post = |part: i64, article: i64| {
            let row = CrawlCandidate {
                message_id: Some(format!("<part{part}@test>")),
                raw_subject: format!("\"long.rar\" yEnc ({part}/3)"),
                base_subject: "\"long.rar\" yEnc".into(),
                sender: Some("p@x".into()),
                post_date_utc: Some(1_700_000_000),
                declared_bytes: Some(100),
                article_number: article,
                observed_at_utc: 0,
                filename: Some("long.rar".into()),
                content_type: ContentType::Archives,
                part_number: part,
                total_parts: 3,
                range_start: (part - 1) * 100,
                range_end: part * 100,
            };
            let at = article as u64;
            cat.ingest_crawl_subranges(epochs[0], &[(at, at, "processed")], &[row])
                .unwrap();
        };
        let segments = || {
            cat.with_reader(|db| {
                let last = "SELECT max(segment_id) FROM file_segments";
                Ok(db.query_row(last, [], |r| r.get::<_, i64>(0)).unwrap())
            })
            .unwrap()
        };
        post(1, 900_001);
        let file = cat
            .with_reader(|db| {
                let last = "SELECT max(file_id) FROM files";
                Ok(db.query_row(last, [], |r| r.get::<_, i64>(0)).unwrap())
            })
            .unwrap();
        assert_eq!(size(cat, file), Some(100));
        post(2, 900_002);
        // The next list has no parts to look through.
        assert_eq!(cat.posted_sizes.lock().mark, segments());
        assert_eq!(cat.posted_sizes.lock().known(file), None);
        assert_eq!(size(cat, file), Some(200));
        // Without a list that knows all parts before, only a look can tell what grew.
        cat.posted_sizes.lock().mark -= 1;
        post(3, 900_003);
        assert_eq!(size(cat, file), Some(300));
    }
}
