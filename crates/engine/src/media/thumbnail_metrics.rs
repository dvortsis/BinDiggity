//! Per-coordinator totals only. No file identifiers or persistent state.
use super::{MediaCoordinator, check_access};
use bindiggity_contracts::{ContractError, FileId};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

#[derive(Default)]
pub(super) struct Metrics {
    pub(super) ram_hits: AtomicU64,
    pub(super) disk_exact_hits: AtomicU64,
    pub(super) disk_larger_hits: AtomicU64,
    pub(super) cold_photo: AtomicU64,
    pub(super) cold_video: AtomicU64,
    pub(super) decode_count: AtomicU64,
    pub(super) policy_checks: AtomicU64,
    pub(super) duration_lookups: AtomicU64,
    pub(super) cache_lookup_us: Timing,
    pub(super) disk_read_us: Timing,
    pub(super) decode_us: Timing,
    pub(super) total_us: Timing,
}

#[derive(Debug, Clone, Copy)]
pub struct ThumbnailMetrics {
    pub ram_hits: u64,
    pub disk_exact_hits: u64,
    pub disk_larger_hits: u64,
    pub cold_photo: u64,
    pub cold_video: u64,
    pub decode_count: u64,
    pub policy_checks: u64,
    pub duration_lookups: u64,
    pub cache_entries: usize,
    pub cache_bytes: u64,
    pub cache_lookup_us: Microseconds,
    pub disk_read_us: Microseconds,
    pub decode_us: Microseconds,
    pub total_us: Microseconds,
}

#[derive(Debug, Clone, Copy)]
pub struct Microseconds {
    pub cumulative: u64,
    pub max: u64,
}

#[derive(Default)]
pub(super) struct Timing {
    cumulative: AtomicU64,
    max: AtomicU64,
}

impl Timing {
    pub(super) fn start(&self) -> impl Drop + '_ {
        struct Timer<'a>(&'a Timing, Instant);
        impl Drop for Timer<'_> {
            fn drop(&mut self) {
                let us = self.1.elapsed().as_micros() as u64;
                self.0.cumulative.fetch_add(us, Relaxed);
                self.0.max.fetch_max(us, Relaxed);
            }
        }
        Timer(self, Instant::now())
    }

    fn snapshot(&self) -> Microseconds {
        let max = self.max.load(Relaxed);
        Microseconds {
            cumulative: self.cumulative.load(Relaxed),
            max,
        }
    }
}

impl Metrics {
    pub(super) fn decode<T>(&self, work: impl FnOnce() -> T) -> T {
        self.decode_count.fetch_add(1, Relaxed);
        let _timer = self.decode_us.start();
        work()
    }

    pub(super) fn check_access(
        &self,
        catalog: &crate::catalog::SqliteCatalog,
        id: FileId,
    ) -> Result<(), ContractError> {
        self.policy_checks.fetch_add(1, Relaxed);
        check_access(catalog, id)
    }
}

impl MediaCoordinator {
    /// Best-effort snapshot. Total time includes waiters and nested still requests.
    pub fn thumbnail_metrics(&self) -> ThumbnailMetrics {
        let m = &self.metrics;
        let cache = self.thumbnails.lock().unwrap();
        ThumbnailMetrics {
            ram_hits: m.ram_hits.load(Relaxed),
            disk_exact_hits: m.disk_exact_hits.load(Relaxed),
            disk_larger_hits: m.disk_larger_hits.load(Relaxed),
            cold_photo: m.cold_photo.load(Relaxed),
            cold_video: m.cold_video.load(Relaxed),
            decode_count: m.decode_count.load(Relaxed),
            policy_checks: m.policy_checks.load(Relaxed),
            duration_lookups: m.duration_lookups.load(Relaxed),
            cache_entries: cache.entries.len(),
            cache_bytes: cache.bytes,
            cache_lookup_us: m.cache_lookup_us.snapshot(),
            disk_read_us: m.disk_read_us.snapshot(),
            decode_us: m.decode_us.snapshot(),
            total_us: m.total_us.snapshot(),
        }
    }

    pub fn thumbnail_duration_ms(&self, id: FileId) -> Option<u64> {
        self.metrics.duration_lookups.fetch_add(1, Relaxed);
        self.known_facts(id).ok().flatten()?.duration_ms
    }
}
