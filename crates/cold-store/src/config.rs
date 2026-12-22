use crate::cf::Family;
use rocksdb::{
    BlockBasedIndexType, BlockBasedOptions, Cache, ColumnFamilyDescriptor, DBCompressionType, Env,
    Options, SliceTransform, WriteBufferManager,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum ColdStoreBudget {
    #[default]
    Budget8GiB,
    Budget16GiB,
    Test,
}

impl ColdStoreBudget {
    pub const fn limits(self) -> (usize, usize) {
        match self {
            Self::Budget8GiB => (3_489_660_928, 536_870_912),
            Self::Budget16GiB => (7_516_192_768, 805_306_368),
            Self::Test => (16 << 20, 8 << 20),
        }
    }
}

#[derive(Clone, Copy, Default, Debug, Serialize, Deserialize)]
pub struct ColdStoreConfig {
    pub budget: ColdStoreBudget,
}

impl ColdStoreConfig {
    pub(crate) fn options(
        self,
        env: &Env,
        writable: bool,
    ) -> (Options, Vec<ColumnFamilyDescriptor>) {
        let (cache_size, memtables) = self.budget.limits();
        let cache = Cache::new_lru_cache(cache_size);
        let buffers = WriteBufferManager::new_write_buffer_manager(memtables, true);
        let mut db = Options::default();
        db.set_env(env);
        db.enable_statistics();
        db.create_if_missing(writable);
        db.create_missing_column_families(writable);
        db.set_atomic_flush(true);
        db.set_write_buffer_manager(&buffers);
        let families = Family::all()
            .map(|family| {
                let mut options = Options::default();
                options.set_write_buffer_size((memtables / 8).min(64 << 20));
                options.set_compression_type(DBCompressionType::Lz4);
                options.set_bottommost_compression_type(DBCompressionType::Zstd);
                options.set_bottommost_compression_options(-14, 3, 0, 0, true);
                let mut table = BlockBasedOptions::default();
                table.set_block_cache(&cache);
                table.set_cache_index_and_filter_blocks(true);
                if family == Family::Mid {
                    table.set_index_type(BlockBasedIndexType::TwoLevelIndexSearch);
                    table.set_partition_filters(true);
                    table.set_pin_top_level_index_and_filter(true);
                    // Ribbon uses about 70-75% of the Bloom-equivalent bit budget.
                    table.set_ribbon_filter(12.0);
                }
                if family.has_prefix() {
                    options.set_prefix_extractor(SliceTransform::create_fixed_prefix(8));
                }
                options.set_block_based_table_factory(&table);
                ColumnFamilyDescriptor::new(family.name(), options)
            })
            .collect();
        (db, families)
    }
}
