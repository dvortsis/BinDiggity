//! Unified resource governance for massive grouping/list execution:
//! - `OptFlags`: independent kill-switches for each acceleration layer.
//! - `MemoryBudget`: shared reservation tracker across FileIndex, Aggregates,
//!   parent masks, branch directories, sender dictionary, and spill buffers.
//! - `ScratchSpace`: contained private scratch directory on the approved catalog
//!   volume (never OS `%TEMP%`) with fail-closed free-space reservations.
//! - `PopulationKind`: typed population wrapper so supersets never bypass
//!   policy visibility checks.

use bindiggity_contracts::ContractError;
use std::{
    fs::File,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
};

/// Default unified working-set budget (caches + active masks + spill buffers).
pub const DEFAULT_WORKING_MEMORY_BYTES: usize = 640 << 20;
/// Headroom reserved for active WAL growth alongside spill operations.
pub const SPILL_WAL_HEADROOM_BYTES: u64 = 128 << 20;
/// Directory name for disposable spill/sort runs inside the private catalog directory.
pub const SCRATCH_DIR_NAME: &str = "scratch";

/// Independent runtime switches so any optimization can be disabled cleanly
/// without schema downgrade or losing user-authored aliases.
#[derive(Debug)]
pub struct OptFlags {
    pub zone_maps: AtomicBool,
    pub candidate_planner: AtomicBool,
    pub optional_projections: AtomicBool,
    pub membership_reuse: AtomicBool,
    pub range_reads: AtomicBool,
    pub parallel_reduction: AtomicBool,
}

impl Default for OptFlags {
    fn default() -> Self {
        Self {
            zone_maps: AtomicBool::new(true),
            candidate_planner: AtomicBool::new(true),
            optional_projections: AtomicBool::new(true),
            membership_reuse: AtomicBool::new(true),
            range_reads: AtomicBool::new(true),
            // Stage 3: stays off until release benchmarks confirm CPU saturation.
            parallel_reduction: AtomicBool::new(false),
        }
    }
}

/// Shared memory reservation tracker across derived caches and active work.
#[derive(Debug)]
pub struct MemoryBudget {
    limit_bytes: AtomicUsize,
    active_bytes: AtomicUsize,
    cached_bytes: AtomicUsize,
}

impl Default for MemoryBudget {
    fn default() -> Self {
        Self::new(DEFAULT_WORKING_MEMORY_BYTES)
    }
}

impl MemoryBudget {
    pub fn new(limit_bytes: usize) -> Self {
        Self {
            limit_bytes: AtomicUsize::new(limit_bytes),
            active_bytes: AtomicUsize::new(0),
            cached_bytes: AtomicUsize::new(0),
        }
    }

    pub fn limit_bytes(&self) -> usize {
        self.limit_bytes.load(Ordering::Relaxed)
    }

    pub fn set_limit_bytes(&self, bytes: usize) {
        self.limit_bytes.store(bytes, Ordering::Relaxed);
    }

    pub fn active_bytes(&self) -> usize {
        self.active_bytes.load(Ordering::Relaxed)
    }

    pub fn cached_bytes(&self) -> usize {
        self.cached_bytes.load(Ordering::Relaxed)
    }

    pub fn total_bytes(&self) -> usize {
        self.active_bytes().saturating_add(self.cached_bytes())
    }

    /// Reserves `bytes` of active working memory, failing if it would exceed `limit_bytes`.
    pub fn try_reserve_active(self: &Arc<Self>, bytes: usize) -> Option<MemoryGuard> {
        loop {
            let cur = self.active_bytes.load(Ordering::Acquire);
            let cached = self.cached_bytes.load(Ordering::Acquire);
            let limit = self.limit_bytes.load(Ordering::Relaxed);
            if cur.saturating_add(cached).saturating_add(bytes) > limit {
                return None;
            }
            if self
                .active_bytes
                .compare_exchange_weak(
                    cur,
                    cur.saturating_add(bytes),
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok()
            {
                return Some(MemoryGuard {
                    budget: Arc::clone(self),
                    bytes,
                    cached: false,
                });
            }
        }
    }

    /// Accounts for cached bytes (may be reclaimed first under pressure).
    pub fn charge_cached(self: &Arc<Self>, bytes: usize) -> MemoryGuard {
        self.cached_bytes.fetch_add(bytes, Ordering::AcqRel);
        MemoryGuard {
            budget: Arc::clone(self),
            bytes,
            cached: true,
        }
    }

    /// Adjusts an existing cached reservation by `delta`.
    pub fn add_cached(&self, bytes: usize) {
        self.cached_bytes.fetch_add(bytes, Ordering::AcqRel);
    }

    pub fn release_cached(&self, bytes: usize) {
        let _ = self
            .cached_bytes
            .try_update(Ordering::AcqRel, Ordering::Acquire, |cur| {
                Some(cur.saturating_sub(bytes))
            });
    }
}

/// RAII handle that releases its reserved bytes on drop.
#[derive(Debug)]
pub struct MemoryGuard {
    budget: Arc<MemoryBudget>,
    bytes: usize,
    cached: bool,
}

impl MemoryGuard {
    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

impl Drop for MemoryGuard {
    fn drop(&mut self) {
        if self.cached {
            self.budget.release_cached(self.bytes);
        } else {
            let _ =
                self.budget
                    .active_bytes
                    .try_update(Ordering::AcqRel, Ordering::Acquire, |cur| {
                        Some(cur.saturating_sub(self.bytes))
                    });
        }
    }
}

/// Contained private scratch directory on the catalog volume with fail-closed
/// disk-space reservations. Never falls back to OS `%TEMP%`.
#[derive(Debug)]
pub struct ScratchSpace {
    root: PathBuf,
    reserved_bytes: AtomicU64,
    next_id: AtomicU64,
    /// Run startup cleanup once so later calls preserve active scratch files.
    init_once: Mutex<bool>,
}

impl ScratchSpace {
    pub fn new(catalog_dir: &Path) -> Self {
        Self {
            root: catalog_dir.join(SCRATCH_DIR_NAME),
            reserved_bytes: AtomicU64::new(0),
            next_id: AtomicU64::new(1),
            init_once: Mutex::new(false),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.root
    }

    pub fn reserved_bytes(&self) -> u64 {
        self.reserved_bytes.load(Ordering::Acquire)
    }

    /// Ensures the contained scratch directory exists and removes abandoned runs
    /// left by prior crashes. Never touches files outside `catalog_dir/scratch`.
    pub fn ensure_clean(&self) -> Result<(), ContractError> {
        let mut init = self.init_once.lock().unwrap_or_else(|e| e.into_inner());
        let parent = self
            .root
            .parent()
            .ok_or_else(|| ContractError::Persistence("scratch dir has no parent".into()))?;
        let base_dir = Arc::new(crate::storage::Directory::open(parent)?);
        let scratch_dir = base_dir.child(SCRATCH_DIR_NAME, true)?;
        if !*init {
            if let Ok(entries) = std::fs::read_dir(&self.root) {
                for entry in entries.flatten() {
                    let name = entry.file_name();
                    let Some(name_str) = name.to_str() else {
                        continue;
                    };
                    // Only remove opaque disposable run files we create.
                    if name_str.starts_with("run-")
                        && name_str.ends_with(".tmp")
                        && let Ok(Some(file)) =
                            scratch_dir.leaf(name_str, crate::storage::OpenMode::Remove)
                    {
                        let _ = scratch_dir.remove_opened(name_str, file);
                    }
                }
            }
            *init = true;
        }
        Ok(())
    }

    /// Reserves `bytes` on the scratch volume, failing closed if free space cannot
    /// be determined or would fall below `floor + reserved + WAL headroom`.
    pub fn try_reserve(self: &Arc<Self>, bytes: u64) -> Result<ScratchReservation, ContractError> {
        self.ensure_clean()?;
        let floor = if crate::qol::custom_free_space_enabled() {
            crate::qol::crawl_free_reserve_bytes()
        } else {
            crate::storage::lifecycle::LOW_DISK_BYTES
        };
        let parent = self
            .root
            .parent()
            .ok_or_else(|| ContractError::Persistence("scratch dir has no parent".into()))?;
        // Fail closed when volume_space errors (e.g. disconnected/unreadable volume).
        let (_, free) = crate::storage::lifecycle::volume_space(parent).map_err(|_| {
            ContractError::Persistence(
                "ResourcePressure: cannot verify free disk space for temporary grouping scratch storage".into(),
            )
        })?;
        loop {
            let cur = self.reserved_bytes.load(Ordering::Acquire);
            let needed = cur
                .saturating_add(bytes)
                .saturating_add(SPILL_WAL_HEADROOM_BYTES)
                .saturating_add(floor);
            if free < needed {
                return Err(ContractError::Persistence(format!(
                    "ResourcePressure: not enough free disk space for exact grouping (need {} MiB including reserve, {} MiB free)",
                    needed / (1024 * 1024),
                    free / (1024 * 1024)
                )));
            }
            if self
                .reserved_bytes
                .compare_exchange_weak(
                    cur,
                    cur.saturating_add(bytes),
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok()
            {
                return Ok(ScratchReservation {
                    scratch: Arc::clone(self),
                    bytes,
                });
            }
        }
    }

    /// Creates a new opaque disposable scratch file inside the contained directory.
    pub fn create_run_file(self: &Arc<Self>, prefix: &str) -> Result<ScratchFile, ContractError> {
        self.ensure_clean()?;
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let nonce = uuid::Uuid::new_v4().simple();
        let name = format!("run-{prefix}-{id}-{nonce}.tmp");
        let parent = self
            .root
            .parent()
            .ok_or_else(|| ContractError::Persistence("scratch dir has no parent".into()))?;
        let base_dir = Arc::new(crate::storage::Directory::open(parent)?);
        let scratch_dir = base_dir.child(SCRATCH_DIR_NAME, true)?;
        let file = scratch_dir
            .leaf(&name, crate::storage::OpenMode::New)?
            .ok_or_else(|| {
                ContractError::Persistence("failed to create scratch run file".into())
            })?;
        let path = self.root.join(&name);
        Ok(ScratchFile {
            scratch: Arc::clone(self),
            name,
            path,
            file: Some(file),
        })
    }
}

/// RAII reservation of disk space on the contained scratch volume.
#[derive(Debug)]
pub struct ScratchReservation {
    scratch: Arc<ScratchSpace>,
    bytes: u64,
}

impl Drop for ScratchReservation {
    fn drop(&mut self) {
        let _ =
            self.scratch
                .reserved_bytes
                .try_update(Ordering::AcqRel, Ordering::Acquire, |cur| {
                    Some(cur.saturating_sub(self.bytes))
                });
    }
}

/// Opaque disposable file deleted automatically when dropped (idempotent cleanup).
pub struct ScratchFile {
    scratch: Arc<ScratchSpace>,
    name: String,
    path: PathBuf,
    file: Option<File>,
}

impl ScratchFile {
    pub fn file_mut(&mut self) -> &mut File {
        self.file.as_mut().expect("scratch file open")
    }

    /// Release the flushed writer while retaining contained reopen and cleanup.
    pub fn close_writer(&mut self) {
        drop(self.file.take());
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn reopen_read(&self) -> Result<File, ContractError> {
        let parent = self
            .scratch
            .root
            .parent()
            .ok_or_else(|| ContractError::Persistence("scratch dir has no parent".into()))?;
        let base_dir = Arc::new(crate::storage::Directory::open(parent)?);
        let scratch_dir = base_dir.child(SCRATCH_DIR_NAME, false)?;
        scratch_dir
            .leaf(&self.name, crate::storage::OpenMode::Read)?
            .ok_or_else(|| ContractError::Persistence("scratch run file disappeared".into()))
    }
}

impl Drop for ScratchFile {
    fn drop(&mut self) {
        self.close_writer();
        if let Some(parent) = self.scratch.root.parent()
            && let Ok(base_dir) = crate::storage::Directory::open(parent).map(Arc::new)
            && let Ok(scratch_dir) = base_dir.child(SCRATCH_DIR_NAME, false)
            && let Ok(Some(file)) = scratch_dir.leaf(&self.name, crate::storage::OpenMode::Remove)
        {
            let _ = scratch_dir.remove_opened(&self.name, file);
        }
    }
}

/// Distinguishes candidate supersets from visibility-proven exact populations so
/// callers cannot accidentally bypass hide/block/scope checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PopulationStrength {
    /// Superset of matching files; MUST still run scope, completeness, hidden, and rule checks.
    CandidateSuperset,
    /// Exact visible population bound to `(catalog_revision, policy_generation, alias_generation)`.
    ExactPopulation,
    /// Partial/preview population (e.g., first look). Never reported as exact.
    PartialPopulation,
    /// Ordered result bound to a specific sort/null/presentation identity.
    OrderedResult,
}

/// Generation stamp binding any cached population, directory, mask, or result.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GenerationStamp {
    pub catalog_revision: i64,
    pub policy_generation: i64,
    pub alias_generation: i64,
}

/// Counters recorded per list/grouping scan for benchmarking and regression tests.
#[derive(Debug, Default)]
pub struct ScanTelemetry {
    pub first_decodes: AtomicU64,
    pub blocks_loaded: AtomicU64,
    pub blocks_skipped_zone_map: AtomicU64,
    pub blocks_skipped_dict: AtomicU64,
    pub candidates_considered: AtomicU64,
    pub rows_examined: AtomicU64,
    pub range_reads: AtomicU64,
    pub point_reads: AtomicU64,
}

impl ScanTelemetry {
    pub fn snapshot(&self) -> (u64, u64, u64, u64, u64, u64, u64, u64) {
        (
            self.first_decodes.load(Ordering::Relaxed),
            self.blocks_loaded.load(Ordering::Relaxed),
            self.blocks_skipped_zone_map.load(Ordering::Relaxed),
            self.blocks_skipped_dict.load(Ordering::Relaxed),
            self.candidates_considered.load(Ordering::Relaxed),
            self.rows_examined.load(Ordering::Relaxed),
            self.range_reads.load(Ordering::Relaxed),
            self.point_reads.load(Ordering::Relaxed),
        )
    }

    pub fn reset(&self) {
        self.first_decodes.store(0, Ordering::Relaxed);
        self.blocks_loaded.store(0, Ordering::Relaxed);
        self.blocks_skipped_zone_map.store(0, Ordering::Relaxed);
        self.blocks_skipped_dict.store(0, Ordering::Relaxed);
        self.candidates_considered.store(0, Ordering::Relaxed);
        self.rows_examined.store(0, Ordering::Relaxed);
        self.range_reads.store(0, Ordering::Relaxed);
        self.point_reads.store(0, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::test_support::unique_temp_dir;

    #[test]
    fn scratch_cleanup_preserves_run_notes() {
        let dir = unique_temp_dir("scratch_run_notes");
        let scratch = ScratchSpace::new(&dir);
        std::fs::create_dir_all(scratch.dir()).unwrap();
        let notes = scratch.dir().join("run-notes.txt");
        let abandoned = scratch.dir().join("run-tally-1.tmp");
        std::fs::write(&notes, b"keep").unwrap();
        std::fs::write(&abandoned, b"stale").unwrap();

        scratch.ensure_clean().unwrap();
        assert_eq!(std::fs::read(notes).unwrap(), b"keep");
        assert!(!abandoned.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn scratch_space_rejects_excessive_reservation_and_cleans_abandoned_runs() {
        let dir = unique_temp_dir("scratch_hardening");
        let scratch = Arc::new(ScratchSpace::new(&dir));
        // Seed an abandoned run file inside catalog_dir/scratch and a non-run file that must survive.
        let scratch_dir = dir.join(SCRATCH_DIR_NAME);
        std::fs::create_dir_all(&scratch_dir).unwrap();
        let abandoned = scratch_dir.join("run-abandoned-999.tmp");
        let unrelated = scratch_dir.join("keep-me.txt");
        std::fs::write(&abandoned, b"stale").unwrap();
        std::fs::write(&unrelated, b"keep").unwrap();

        scratch.ensure_clean().unwrap();
        assert!(!abandoned.exists(), "abandoned run file must be cleaned up");
        assert!(unrelated.exists(), "unrelated file must not be deleted");

        // Requesting an impossible reservation must fail closed with ResourcePressure.
        let err = scratch.try_reserve(u64::MAX / 2).unwrap_err();
        assert!(
            matches!(&err, ContractError::Persistence(msg) if msg.contains("ResourcePressure")),
            "expected ResourcePressure error, got: {err:?}"
        );
        assert_eq!(scratch.reserved_bytes(), 0);

        drop(scratch);
        let _ = std::fs::remove_dir_all(dir);
    }
}
