//! Gives the free space inside the catalog file back to the disk.
//!
//! The catalog is copied without its free pages, the copy is checked, and then the two files
//! change places while no connection is open. Reading goes on during the copy; writing is
//! refused at once, so that nothing waits for minutes.
//!
//! The file names alone say how far an interrupted run got, so a restart can finish or undo it:
//!
//! | `catalog.db` | `.before-compact` | meaning                                     | at start      |
//! |--------------|-------------------|---------------------------------------------|---------------|
//! | present      | missing           | not switched; a `.compact` file is partial  | delete copy   |
//! | missing      | present           | stopped between the renames; copy was checked | finish or undo |
//! | present      | present           | switched                                    | delete old    |
use super::{
    SqliteCatalog,
    containment::{CATALOG_FILE, open_contained_file},
    repository::persistence,
};
use crate::settings;
use crate::storage::{
    Directory, OpenMode,
    lifecycle::{LOW_DISK_BYTES, volume_space},
};
use bindiggity_contracts::ContractError;
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use std::{
    cell::Cell,
    collections::BTreeMap,
    path::Path,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};

const COPY: &str = "catalog.db.compact";
const OLD: &str = "catalog.db.before-compact";
const SPEED_KEY: &str = "catalog_compact_speed";
/// Bytes of finished catalog per second, until a run on this computer has been timed.
const ASSUMED_SPEED: u64 = 40_000_000;
/// Compacting is refused when less than one part in this many would come back.
const MIN_SHARE: u64 = 10;
/// How long the check of the copy takes compared to making it.
const CHECK_SHARE: f64 = 0.5;
const PROGRESS_OPS: i32 = 20_000;

/// Why compacting is not offered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CompactRefusal {
    LittleToGain,
    LowSpace,
    /// Files of an earlier run are still there. The next start clears them up.
    Unfinished,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CompactPlan {
    pub catalog_bytes: u64,
    pub reclaimable_bytes: u64,
    pub after_bytes: u64,
    pub needed_bytes: u64,
    pub free_bytes: u64,
    pub estimated_seconds: u64,
    pub refusal: Option<CompactRefusal>,
}

impl CompactPlan {
    pub fn check(&self) -> Result<(), ContractError> {
        match self.refusal {
            None => Ok(()),
            Some(CompactRefusal::LowSpace) => Err(persistence(format!(
                "ResourcePressure: compacting needs {} free bytes",
                self.needed_bytes
            ))),
            Some(CompactRefusal::LittleToGain) => Err(ContractError::InvalidQuery(
                "Compacting would give back too little space.".into(),
            )),
            Some(CompactRefusal::Unfinished) => Err(ContractError::InvalidQuery(
                "Restart BinDiggity to finish the last compaction first.".into(),
            )),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct CompactOutcome {
    pub before_bytes: u64,
    pub after_bytes: u64,
    pub seconds: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CompactPhase {
    Copying,
    Checking,
    /// Too late to cancel.
    Switching,
}

/// How far a run is, and the way to cancel it.
pub struct CompactRun {
    state: Mutex<RunState>,
    #[cfg(test)]
    pub(super) at_step: Option<Box<dyn Fn(Step) + Send + Sync>>,
}

struct RunState {
    phase: CompactPhase,
    cancelled: bool,
    copied: u64,
    expected: u64,
    phase_started: Instant,
    copy_took: Duration,
}

/// The points at which a crash leaves different files behind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Checked,
    Closed,
    OldMoved,
    CopyMoved,
    Reopened,
}

impl Default for CompactRun {
    fn default() -> Self {
        Self {
            state: Mutex::new(RunState {
                phase: CompactPhase::Copying,
                cancelled: false,
                copied: 0,
                expected: 0,
                phase_started: Instant::now(),
                copy_took: Duration::ZERO,
            }),
            #[cfg(test)]
            at_step: None,
        }
    }
}

impl CompactRun {
    fn state(&self) -> MutexGuard<'_, RunState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `false` when it is too late, because the files are changing places.
    pub fn cancel(&self) -> bool {
        let mut state = self.state();
        if state.phase == CompactPhase::Switching {
            return false;
        }
        state.cancelled = true;
        true
    }

    pub fn is_cancelled(&self) -> bool {
        self.state().cancelled
    }

    /// The phase, and how much of the whole run is done in percent.
    pub fn progress(&self) -> (CompactPhase, u8) {
        let state = self.state();
        let copy_share = 1.0 / (1.0 + CHECK_SHARE);
        let done = match state.phase {
            CompactPhase::Copying => {
                copy_share * (state.copied as f64 / state.expected.max(1) as f64).min(1.0)
            }
            // The check does not say how far it is, so this goes by how long the copy took.
            CompactPhase::Checking => {
                let expected = state.copy_took.as_secs_f64() * CHECK_SHARE;
                let done = state.phase_started.elapsed().as_secs_f64() / expected.max(0.1);
                copy_share + (1.0 - copy_share) * done.min(1.0)
            }
            CompactPhase::Switching => 1.0,
        };
        (state.phase, (done * 100.0).min(99.0) as u8)
    }

    fn go_on(&self) -> Result<(), ContractError> {
        if self.is_cancelled() {
            return Err(persistence("compacting was cancelled"));
        }
        Ok(())
    }

    /// Fails when the run was cancelled before this.
    fn enter(&self, phase: CompactPhase) -> Result<(), ContractError> {
        let mut state = self.state();
        if !state.cancelled {
            if phase == CompactPhase::Checking {
                state.copy_took = state.phase_started.elapsed();
            }
            state.phase = phase;
            state.phase_started = Instant::now();
        }
        drop(state);
        self.go_on()
    }

    fn reached(&self, _step: Step) {
        #[cfg(test)]
        if let Some(at_step) = &self.at_step {
            at_step(_step);
        }
    }
}

/// What must be the same in the copy as in the catalog.
#[derive(Debug, PartialEq, Eq)]
struct Contents {
    identity: Identity,
    schema_version: i64,
    rows: BTreeMap<String, i64>,
    next_ids: BTreeMap<String, i64>,
}

#[derive(Debug, PartialEq, Eq)]
struct Identity {
    /// Random, made once for each catalog.
    token: String,
    revision: i64,
}

impl Identity {
    fn read(db: &Connection) -> rusqlite::Result<Self> {
        db.query_row(
            "SELECT token,(SELECT catalog_revision FROM catalog_meta WHERE id=1)
             FROM message_index_owner",
            [],
            |r| {
                Ok(Self {
                    token: r.get(0)?,
                    revision: r.get(1)?,
                })
            },
        )
    }

    fn of_file(catalog_dir: &Path, leaf: &str) -> Result<Self, ContractError> {
        // Not read-only, so that closing it also removes the log files SQLite makes beside it.
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let (db, _) = open_contained_file(catalog_dir, leaf, flags)?;
        let identity = Self::read(&db).map_err(persistence)?;
        db.close().map_err(|(_, err)| persistence(err))?;
        Ok(identity)
    }
}

impl Contents {
    fn read(db: &Connection) -> rusqlite::Result<Self> {
        let tables: Vec<String> = db
            .prepare("SELECT name FROM sqlite_schema WHERE type='table' AND rootpage>0")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let rows = tables
            .into_iter()
            .map(|table| {
                let quoted = table.replace('"', "\"\"");
                let rows =
                    db.query_row(&format!("SELECT count(*) FROM \"{quoted}\""), [], |r| {
                        r.get(0)
                    })?;
                Ok((table, rows))
            })
            .collect::<rusqlite::Result<_>>()?;
        Ok(Self {
            identity: Identity::read(db)?,
            schema_version: db.query_row(
                "SELECT max(version) FROM schema_migrations",
                [],
                |r| r.get(0),
            )?,
            rows,
            next_ids: db
                .prepare("SELECT name,seq FROM sqlite_sequence")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?,
        })
    }
}

/// Changes to the catalog since it was opened, from this connection and from others.
fn change_marks(db: &Connection) -> rusqlite::Result<(u64, i64)> {
    let others = db.query_row("PRAGMA data_version", [], |r| r.get(0))?;
    Ok((db.total_changes(), others))
}

fn exists(catalog_dir: &Path, leaf: &str) -> bool {
    std::fs::symlink_metadata(catalog_dir.join(leaf)).is_ok()
}

/// On Windows a virus scanner or the search index can hold a file open for a moment.
fn patiently(mut change: impl FnMut() -> Result<(), ContractError>) -> Result<(), ContractError> {
    let started = Instant::now();
    loop {
        match change() {
            Err(_) if cfg!(windows) && started.elapsed() < Duration::from_secs(10) => {
                std::thread::sleep(Duration::from_millis(100));
            }
            result => return result,
        }
    }
}

fn discard(catalog_dir: &Path, dir: &Directory, leaf: &str) -> Result<(), ContractError> {
    for suffix in ["-journal", "-wal", "-shm", ""] {
        let name = format!("{leaf}{suffix}");
        if exists(catalog_dir, &name) {
            patiently(|| dir.remove(&name))?;
        }
    }
    Ok(())
}

/// Closing the last connection empties the log. One that is left with content belongs to the
/// file that is about to be moved, and must not be lost or applied to another file.
fn remove_empty_log(catalog_dir: &Path, dir: &Directory) -> Result<(), ContractError> {
    let wal = format!("{CATALOG_FILE}-wal");
    if std::fs::metadata(catalog_dir.join(&wal)).is_ok_and(|log| log.len() > 0) {
        return Err(persistence("the catalog's log was not written back"));
    }
    for name in [wal, format!("{CATALOG_FILE}-shm")] {
        if exists(catalog_dir, &name) {
            patiently(|| dir.remove(&name))?;
        }
    }
    Ok(())
}

/// Finishes or undoes a run that a crash or a power failure interrupted. Call this before the
/// catalog is opened.
pub(super) fn finish_interrupted(catalog_dir: &Path) -> Result<(), ContractError> {
    if !exists(catalog_dir, OLD) && !exists(catalog_dir, COPY) {
        return Ok(());
    }
    let dir = Directory::open(catalog_dir)?;
    if exists(catalog_dir, OLD) && !exists(catalog_dir, CATALOG_FILE) {
        remove_empty_log(catalog_dir, &dir)?;
        // The old file is only moved after the copy was checked and written to the disk.
        let next = if exists(catalog_dir, COPY) { COPY } else { OLD };
        patiently(|| dir.replace(next, CATALOG_FILE))?;
        tracing::info!(file = next, "finished an interrupted compaction");
    }
    if exists(catalog_dir, OLD) {
        let old = Identity::of_file(catalog_dir, OLD)?;
        let new = Identity::of_file(catalog_dir, CATALOG_FILE)?;
        if new.token != old.token || new.revision < old.revision {
            return Err(persistence(format!(
                "{CATALOG_FILE} does not continue {OLD}. Both files were kept. Move one of them \
                 out of the catalog folder and start again"
            )));
        }
        discard(catalog_dir, &dir, OLD)?;
    }
    discard(catalog_dir, &dir, COPY)
}

fn refuse(catalog: u64, reclaimable: u64, needed: u64, free: u64) -> Option<CompactRefusal> {
    if reclaimable < catalog.div_ceil(MIN_SHARE) {
        Some(CompactRefusal::LittleToGain)
    } else if free < needed {
        Some(CompactRefusal::LowSpace)
    } else {
        None
    }
}

impl SqliteCatalog {
    /// What compacting would do now.
    pub fn compact_plan(&self) -> Result<CompactPlan, ContractError> {
        let (catalog_bytes, reclaimable_bytes, speed) = self.with_reader(|db| {
            let (all, free) = db
                .query_row(
                    "SELECT page_count*page_size,freelist_count*page_size
                     FROM pragma_page_count, pragma_freelist_count, pragma_page_size",
                    [],
                    |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
                )
                .map_err(persistence)?;
            let speed = settings::read::<u64>(db, SPEED_KEY)?.filter(|&speed| speed > 0);
            Ok((
                all.unsigned_abs(),
                free.unsigned_abs(),
                speed.unwrap_or(ASSUMED_SPEED),
            ))
        })?;
        let after_bytes = catalog_bytes - reclaimable_bytes;
        let needed_bytes = after_bytes + LOW_DISK_BYTES;
        let (_, free_bytes) = volume_space(self.catalog_dir())?;
        let refusal = if exists(self.catalog_dir(), OLD) {
            Some(CompactRefusal::Unfinished)
        } else if reclaimable_bytes < self.config.compact_min_bytes {
            Some(CompactRefusal::LittleToGain)
        } else {
            refuse(catalog_bytes, reclaimable_bytes, needed_bytes, free_bytes)
        };
        Ok(CompactPlan {
            catalog_bytes,
            reclaimable_bytes,
            after_bytes,
            needed_bytes,
            free_bytes,
            estimated_seconds: after_bytes.div_ceil(speed),
            refusal,
        })
    }

    /// Rewrites the catalog without its free space. Reads go on, except for a moment at the end.
    /// Writes are refused, so stop everything that writes first. On an error or a cancelled run
    /// the catalog is as it was.
    pub fn compact(&self, run: &Arc<CompactRun>) -> Result<CompactOutcome, ContractError> {
        let started = Instant::now();
        let copying = self.whole_copy()?;
        let plan = self.compact_plan()?;
        plan.check()?;
        let refused = self.refuse_writes();
        let catalog_dir = self.catalog_dir();
        let dir = Directory::open(catalog_dir)?;
        discard(catalog_dir, &dir, COPY)?;
        self.copy_and_switch(run, &dir, plan.after_bytes)
            .inspect_err(|_| {
                if let Err(err) = discard(catalog_dir, &dir, COPY) {
                    tracing::warn!(error = %err, "unable to delete the unfinished catalog copy");
                }
            })?;
        // The catalog is in use again. A file that stays behind is deleted at the next start.
        if let Err(err) = discard(catalog_dir, &dir, OLD) {
            tracing::warn!(error = %err, "unable to delete the catalog from before compacting");
        }
        drop((refused, copying));
        let took = started.elapsed();
        let after_bytes = std::fs::metadata(self.db_path())
            .map_err(persistence)?
            .len();
        let speed = (after_bytes as f64 / took.as_secs_f64().max(0.001)) as u64;
        if let Err(err) = self
            .lock()
            .and_then(|db| settings::write(&db.conn, SPEED_KEY, &speed.max(1).to_string()))
        {
            tracing::warn!(error = %err, "unable to save the speed of compacting");
        }
        Ok(CompactOutcome {
            before_bytes: plan.catalog_bytes,
            after_bytes,
            seconds: took.as_secs(),
        })
    }

    fn copy_and_switch(
        &self,
        run: &Arc<CompactRun>,
        dir: &Directory,
        expected_bytes: u64,
    ) -> Result<(), ContractError> {
        let marks = {
            let writer = self.writer()?;
            // A reader may keep part of the log. The copy reads it from there.
            writer
                .conn
                .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
                .map_err(persistence)?;
            change_marks(&writer.conn).map_err(persistence)?
        };
        let contents = self.write_copy(run, dir, expected_bytes)?;
        run.enter(CompactPhase::Checking)?;
        self.check_copy(run, &contents)?;
        dir.leaf(COPY, OpenMode::Update)?
            .ok_or_else(|| persistence("the catalog copy vanished"))?
            .sync_all()
            .map_err(persistence)?;
        dir.sync()?;
        run.reached(Step::Checked);

        let _aggregates = self.aggregates.close();
        let _readers = self.close_readers(|| run.go_on())?;
        {
            let writer = self.writer()?;
            if change_marks(&writer.conn).map_err(persistence)? != marks {
                return Err(persistence("the catalog changed while it was copied"));
            }
        }
        run.enter(CompactPhase::Switching)?;
        let catalog_dir = self.catalog_dir();
        let moved = Cell::new(0);
        self.with_catalog_closed(
            || {
                remove_empty_log(catalog_dir, dir)?;
                run.reached(Step::Closed);
                patiently(|| dir.replace(CATALOG_FILE, OLD))?;
                moved.set(1);
                run.reached(Step::OldMoved);
                patiently(|| dir.replace(COPY, CATALOG_FILE))?;
                moved.set(2);
                run.reached(Step::CopyMoved);
                Ok(())
            },
            || {
                if moved.get() == 2 {
                    for suffix in ["-wal", "-shm"] {
                        discard(catalog_dir, dir, &format!("{CATALOG_FILE}{suffix}"))?;
                    }
                    patiently(|| dir.replace(CATALOG_FILE, COPY))?;
                }
                if moved.get() > 0 {
                    patiently(|| dir.replace(OLD, CATALOG_FILE))?;
                }
                Ok(())
            },
        )?;
        run.reached(Step::Reopened);
        Ok(())
    }

    fn write_copy(
        &self,
        run: &Arc<CompactRun>,
        dir: &Directory,
        expected_bytes: u64,
    ) -> Result<Contents, ContractError> {
        run.state().expected = expected_bytes;
        // Owner-only and never through a link. SQLite accepts an empty file as the target.
        drop(dir.leaf(COPY, OpenMode::New)?);
        let copy = self.catalog_dir().join(COPY);
        let target = copy
            .to_str()
            .ok_or_else(|| persistence("the catalog folder has a name that is not valid text"))?
            .to_owned();
        let mut reader = self.open_dedicated_read_connection()?;
        // The connection itself is read-only, so this only opens the way to the new file.
        reader
            .pragma_update(None, "query_only", false)
            .map_err(persistence)?;
        let watched = run.clone();
        let mut looked = Instant::now();
        reader
            .progress_handler(
                PROGRESS_OPS,
                Some(move || {
                    if looked.elapsed() > Duration::from_millis(200) {
                        looked = Instant::now();
                        let copied = std::fs::metadata(&copy).map_or(0, |file| file.len());
                        watched.state().copied = copied;
                    }
                    watched.is_cancelled()
                }),
            )
            .map_err(persistence)?;
        let _priority = crate::storage::io_priority::BackgroundIoGuard::enter_from_settings();
        let result = reader
            .execute("VACUUM INTO ?1", [&target])
            .and_then(|_| Contents::read(&reader));
        // A cancelled run fails with whatever SQLite was doing.
        run.go_on()?;
        result.map_err(|err| match err.sqlite_error_code() {
            Some(rusqlite::ErrorCode::DiskFull) => {
                persistence(format!("ResourcePressure: the disk is full: {err}"))
            }
            _ => persistence(err),
        })
    }

    fn check_copy(&self, run: &Arc<CompactRun>, expected: &Contents) -> Result<(), ContractError> {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let (mut copy, _) = open_contained_file(self.catalog_dir(), COPY, flags)?;
        super::grouped::register_functions(&copy).map_err(persistence)?;
        copy.pragma_update(None, "trusted_schema", false)
            .map_err(persistence)?;
        let watched = run.clone();
        copy.progress_handler(PROGRESS_OPS, Some(move || watched.is_cancelled()))
            .map_err(persistence)?;
        let checked = copy
            .query_row("PRAGMA quick_check(1)", [], |r| r.get::<_, String>(0))
            .and_then(|verdict| Ok((verdict, Contents::read(&copy)?)));
        run.go_on()?;
        let (verdict, contents) = checked.map_err(persistence)?;
        if verdict != "ok" {
            return Err(persistence(format!(
                "the catalog copy is damaged: {verdict}"
            )));
        }
        if contents != *expected {
            return Err(persistence("the catalog copy differs from the catalog"));
        }
        copy.close().map_err(|(_, err)| persistence(err))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compacting_needs_enough_to_gain_and_room_for_the_copy() {
        use CompactRefusal::*;
        assert_eq!(refuse(100, 9, 91, 1000), Some(LittleToGain));
        assert_eq!(refuse(100, 10, 90, 90), None);
        // A full disk gets the reason, not an offer that would fail.
        assert_eq!(refuse(100, 50, 50, 49), Some(LowSpace));
    }
}
