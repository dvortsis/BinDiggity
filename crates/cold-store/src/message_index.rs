//! Derived map from Message-ID to article ID.
//!
//! Message-IDs are random, so a B-tree over them rewrites a random page for every
//! article. This log-structured map writes them sequentially instead. It holds
//! only a hash of each Message-ID: a hit must be verified against the article it
//! names, which also makes left-over entries harmless.
use crate::{
    ColdStoreError,
    containment::{checked_path, environment, verify_no_reparse_tree},
};
use rocksdb::{
    BlockBasedIndexType, BlockBasedOptions, Cache, DB, DBCompressionType, Options, WriteBatch,
    WriteOptions,
};
use std::{fs, path::Path};

const KEY_BYTES: usize = 12;
/// Shorter than any hash key, so it cannot collide with one.
const STATE_KEY: &[u8] = b"state";
const CACHE_BYTES: usize = 64 << 20;
const WRITE_BUFFER_BYTES: usize = 32 << 20;

pub struct MessageIndex {
    db: DB,
}

fn key(message_id: &str) -> [u8; KEY_BYTES] {
    let mut key = [0; KEY_BYTES];
    key.copy_from_slice(&blake3::hash(message_id.as_bytes()).as_bytes()[..KEY_BYTES]);
    key
}

fn article(value: &[u8]) -> Option<i64> {
    let mut bytes = [0; 8];
    let start = bytes.len().checked_sub(value.len())?;
    bytes[start..].copy_from_slice(value);
    Some(i64::from_be_bytes(bytes))
}

impl MessageIndex {
    pub fn open(dir: &Path) -> Result<Self, ColdStoreError> {
        let root = checked_path(dir)?;
        fs::create_dir_all(&root)?;
        verify_no_reparse_tree(&root)?;
        let mut options = Options::default();
        options.set_env(&environment(&root)?);
        options.create_if_missing(true);
        options.set_write_buffer_size(WRITE_BUFFER_BYTES);
        options.set_max_background_jobs(2);
        options.set_level_compaction_dynamic_level_bytes(true);
        // Hashes do not compress.
        options.set_compression_type(DBCompressionType::None);
        options.set_max_open_files(256);
        let mut table = BlockBasedOptions::default();
        table.set_block_cache(&Cache::new_lru_cache(CACHE_BYTES));
        table.set_cache_index_and_filter_blocks(true);
        table.set_index_type(BlockBasedIndexType::TwoLevelIndexSearch);
        table.set_partition_filters(true);
        table.set_pin_top_level_index_and_filter(true);
        // Nearly every lookup is for an article that is not there.
        table.set_ribbon_filter(12.0);
        options.set_block_based_table_factory(&table);
        Ok(Self {
            db: DB::open(&options, &root)?,
        })
    }

    /// Remove an index that is not open.
    pub fn destroy(dir: &Path) -> Result<(), ColdStoreError> {
        let root = checked_path(dir)?;
        verify_no_reparse_tree(&root)?;
        let mut options = Options::default();
        options.set_env(&environment(&root)?);
        Ok(DB::destroy(&options, &root)?)
    }

    /// The bytes given to the last [`Self::add`] whose entries are all present.
    pub fn state(&self) -> Result<Option<Vec<u8>>, ColdStoreError> {
        Ok(self.db.get(STATE_KEY)?)
    }

    /// Add entries and, atomically with them, replace the state. There is no log:
    /// after a crash the state is an earlier one, and the caller adds again from there.
    pub fn add<'a>(
        &self,
        entries: impl IntoIterator<Item = (&'a str, i64)>,
        state: Option<&[u8]>,
    ) -> Result<(), ColdStoreError> {
        let mut batch = WriteBatch::default();
        for (message_id, article_id) in entries {
            let bytes = article_id.to_be_bytes();
            let skip = bytes.iter().take_while(|b| **b == 0).count();
            batch.put(key(message_id), &bytes[skip..]);
        }
        if let Some(state) = state {
            batch.put(STATE_KEY, state);
        }
        let mut options = WriteOptions::default();
        options.disable_wal(true);
        self.db.write_opt(batch, &options)?;
        Ok(())
    }

    /// The article each Message-ID may belong to, in the order given.
    pub fn candidates(&self, message_ids: &[&str]) -> Result<Vec<Option<i64>>, ColdStoreError> {
        self.db
            .multi_get(message_ids.iter().map(|id| key(id)))
            .into_iter()
            .map(|found| Ok(found?.as_deref().and_then(article)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_and_state_survive_a_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap().join("index");
        let ids = [1, 255, 256, 70_000, i64::MAX];
        let names: Vec<String> = ids.iter().map(|id| format!("<{id}@example>")).collect();
        {
            let index = MessageIndex::open(&root).unwrap();
            assert_eq!(index.state().unwrap(), None);
            index
                .add(names.iter().map(String::as_str).zip(ids), Some(b"one"))
                .unwrap();
            index.add([("<1@example>", 2)], None).unwrap();
        }
        let index = MessageIndex::open(&root).unwrap();
        assert_eq!(index.state().unwrap().as_deref(), Some(&b"one"[..]));
        let mut wanted: Vec<&str> = names.iter().map(String::as_str).collect();
        wanted.push("<absent@example>");
        assert_eq!(
            index.candidates(&wanted).unwrap(),
            [
                Some(2),
                Some(255),
                Some(256),
                Some(70_000),
                Some(i64::MAX),
                None
            ]
        );
    }
}
