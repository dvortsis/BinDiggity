use crate::{
    ColdStoreConfig, ColdStoreError,
    cf::{CATALOG_UUID, Family, LAST_APPLIED_BATCH_ID},
    containment::{checked_path, environment, verify_no_reparse_tree},
};
use rocksdb::{
    BoundColumnFamily, DB, DBIterator, FlushOptions, IteratorMode, Options, PrefixRange,
    ReadOptions, Snapshot, WriteBatch, WriteOptions, checkpoint::Checkpoint, statistics::Ticker,
};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CheckpointTiming {
    pub flush: Duration,
    pub checkpoint: Duration,
}

#[derive(Clone, Copy, Default, Debug, Eq, PartialEq)]
pub struct CacheCounters {
    pub hits: u64,
    pub misses: u64,
}
#[derive(Clone, Copy, Default, Debug, Eq, PartialEq)]
pub struct BlockCacheStats {
    pub data: CacheCounters,
    pub index: CacheCounters,
    pub filter: CacheCounters,
}

pub struct ColdStore {
    db: DB,
    options: Options,
    root: PathBuf,
    read_only: bool,
    checkpoint_lock: Mutex<()>,
}

impl ColdStore {
    pub fn verify_no_reparse_tree(dir: &Path) -> Result<(), ColdStoreError> {
        verify_no_reparse_tree(dir)
    }

    pub fn open(root_dir: &Path, config: ColdStoreConfig) -> Result<Self, ColdStoreError> {
        Self::open_impl(root_dir, config, false)
    }

    pub fn open_read_only(
        root_dir: &Path,
        config: ColdStoreConfig,
    ) -> Result<Self, ColdStoreError> {
        Self::open_impl(root_dir, config, true)
    }

    fn open_impl(
        root_dir: &Path,
        config: ColdStoreConfig,
        read_only: bool,
    ) -> Result<Self, ColdStoreError> {
        let root = checked_path(root_dir)?;
        verify_no_reparse_tree(&root)?;
        if read_only {
            // rust-rocksdb calls create_dir_all even on its read-only open path.
            fs::symlink_metadata(checked_path(&root.join("CURRENT"))?)?;
        }
        let env = environment(&root)?;
        let (options, families) = config.options(&env, !read_only);
        let db = if read_only {
            DB::open_cf_descriptors_read_only(&options, &root, families, false)?
        } else {
            DB::open_cf_descriptors(&options, &root, families)?
        };
        let store = Self {
            db,
            options,
            root,
            read_only,
            checkpoint_lock: Mutex::new(()),
        };
        match (
            store.db.get(CATALOG_UUID)?,
            store.db.get(LAST_APPLIED_BATCH_ID)?,
        ) {
            (Some(uuid), Some(batch))
                if uuid::Uuid::from_slice(&uuid).is_ok() && batch.len() == 8 => {}
            (None, None) if !read_only && store.latest_sequence_number() == 0 => {
                let mut metadata = WriteBatch::default();
                metadata.put(CATALOG_UUID, uuid::Uuid::new_v4().as_bytes());
                metadata.put(LAST_APPLIED_BATCH_ID, 0u64.to_be_bytes());
                store.write_batch_sync(metadata)?;
            }
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid cold-store catalog metadata",
                )
                .into());
            }
        }
        Ok(store)
    }

    pub fn cf_handle(&self, family: Family) -> Arc<BoundColumnFamily<'_>> {
        // Every open requires these descriptors. This API never drops a CF.
        self.db
            .cf_handle(family.name())
            .expect("opened column family")
    }

    fn require_writable(&self) -> Result<(), ColdStoreError> {
        if self.read_only {
            Err(ColdStoreError::ReadOnly)
        } else {
            Ok(())
        }
    }

    pub fn write_batch_sync(&self, batch: WriteBatch) -> Result<(), ColdStoreError> {
        self.require_writable()?;
        let mut options = WriteOptions::default();
        options.set_sync(true);
        self.db.write_opt(batch, &options)?;
        Ok(())
    }

    pub fn snapshot(&self) -> Snapshot<'_> {
        self.db.snapshot()
    }
    pub fn latest_sequence_number(&self) -> u64 {
        self.db.latest_sequence_number()
    }

    pub fn get_cf(
        &self,
        family: Family,
        key: impl AsRef<[u8]>,
    ) -> Result<Option<Vec<u8>>, ColdStoreError> {
        Ok(self.db.get_cf(&self.cf_handle(family), key)?)
    }

    pub fn multi_get_cf<K: AsRef<[u8]>>(
        &self,
        family: Family,
        keys: &[K],
    ) -> Result<Vec<Option<Vec<u8>>>, ColdStoreError> {
        let cf = self.cf_handle(family);
        self.db
            .multi_get_cf(keys.iter().map(|key| (&cf, key)))
            .into_iter()
            .map(|result| result.map_err(Into::into))
            .collect()
    }

    pub fn iterator_cf(&self, family: Family, mode: IteratorMode<'_>) -> DBIterator<'_> {
        self.db.full_iterator_cf(&self.cf_handle(family), mode)
    }

    pub fn prefix_iterator_cf(&self, family: Family, prefix: &[u8]) -> DBIterator<'_> {
        let mut opts = ReadOptions::default();
        opts.set_iterate_range(PrefixRange(prefix));
        if family.has_prefix() && prefix.len() >= 8 {
            opts.set_prefix_same_as_start(true);
        } else {
            opts.set_total_order_seek(true);
        }
        self.db.iterator_cf_opt(
            &self.cf_handle(family),
            opts,
            IteratorMode::From(prefix, rocksdb::Direction::Forward),
        )
    }

    /// Atomically delete [start, end) and sync the WAL before returning.
    pub fn delete_range_cf(
        &self,
        family: Family,
        start: &[u8],
        end: &[u8],
    ) -> Result<(), ColdStoreError> {
        let mut batch = WriteBatch::default();
        batch.delete_range_cf(&self.cf_handle(family), start, end);
        self.write_batch_sync(batch)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Check one path and its ancestors, including parents of a missing destination.
    pub fn checked_path(path: &Path) -> Result<PathBuf, ColdStoreError> {
        Ok(checked_path(path)?)
    }

    /// Reserve a single portable name in the checkpoint namespace, separate from DB files.
    pub fn create_checkpoint(
        &self,
        staging_dir: &Path,
    ) -> Result<CheckpointTiming, ColdStoreError> {
        self.require_writable()?;
        let _guard = self
            .checkpoint_lock
            .lock()
            .map_err(|_| io::Error::other("checkpoint lock poisoned"))?;
        let staging = checked_path(staging_dir)?;
        let checkpoints = self.root.join("checkpoints");
        let name = staging
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        if staging.parent() != Some(checkpoints.as_path())
            || name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            || name.to_ascii_uppercase().starts_with("MANIFEST-")
            || [
                "CURRENT", "archive", "LOG", "LOCK", "IDENTITY", "CON", "PRN", "AUX", "NUL",
            ]
            .iter()
            .any(|reserved| name.eq_ignore_ascii_case(reserved))
        {
            return Err(ColdStoreError::UnsafePathRedirection(staging));
        }
        match fs::create_dir(&checkpoints) {
            Ok(()) => {
                #[cfg(unix)]
                fs::File::open(&self.root)?.sync_all()?;
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
        let temp = staging.with_added_extension("tmp");
        for path in [&staging, &temp] {
            verify_no_reparse_tree(path)?;
            if path.try_exists()? {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    path.display().to_string(),
                )
                .into());
            }
        }
        let start = Instant::now();
        let handles: Vec<_> = Family::all().map(|family| self.cf_handle(family)).collect();
        let mut opts = FlushOptions::default();
        opts.set_wait(true);
        self.db
            .flush_cfs_opt(&handles.iter().collect::<Vec<_>>(), &opts)?;
        let flush = start.elapsed();
        let start = Instant::now();
        Checkpoint::new(&self.db)?.create_checkpoint(&staging)?;
        #[cfg(unix)]
        fs::File::open(&checkpoints)?.sync_all()?;
        let checkpoint = start.elapsed();
        verify_no_reparse_tree(&staging)?;
        tracing::debug!(?flush, ?checkpoint, "created cold-store checkpoint");
        Ok(CheckpointTiming { flush, checkpoint })
    }

    pub fn block_cache_stats(&self) -> BlockCacheStats {
        let pair = |hit, miss| CacheCounters {
            hits: self.options.get_ticker_count(hit),
            misses: self.options.get_ticker_count(miss),
        };
        BlockCacheStats {
            data: pair(Ticker::BlockCacheDataHit, Ticker::BlockCacheDataMiss),
            index: pair(Ticker::BlockCacheIndexHit, Ticker::BlockCacheIndexMiss),
            filter: pair(Ticker::BlockCacheFilterHit, Ticker::BlockCacheFilterMiss),
        }
    }

    /// Immutable memtable bytes awaiting flush and estimated compaction backlog, summed
    /// across CFs. Unknown properties saturate their respective counter (fail closed for drain gates).
    pub fn pending_flush_and_compaction_bytes(&self) -> (u64, u64) {
        let mut flush = 0u64;
        let mut compaction = 0u64;
        for family in Family::all() {
            let cf = self.cf_handle(family);
            let property = |key: &str| self.db.property_int_value_cf(&cf, key).ok().flatten();
            let immutable = property("rocksdb.cur-size-all-mem-tables")
                .zip(property("rocksdb.cur-size-active-mem-table"))
                .map(|(all, active)| all.saturating_sub(active));
            flush = flush.saturating_add(immutable.unwrap_or(u64::MAX));
            compaction = compaction.saturating_add(
                property("rocksdb.estimate-pending-compaction-bytes").unwrap_or(u64::MAX),
            );
        }
        (flush, compaction)
    }
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
