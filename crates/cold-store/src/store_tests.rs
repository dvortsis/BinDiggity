use super::*;
use crate::{
    ColdStoreBudget,
    test_paths::{assert_external_intact, redirect_directory, redirect_file},
};
use tempfile::tempdir;

fn config() -> ColdStoreConfig {
    ColdStoreConfig {
        budget: ColdStoreBudget::Test,
    }
}

fn put(store: &ColdStore, family: Family, key: &[u8], value: &[u8]) {
    let mut batch = WriteBatch::default();
    batch.put_cf(&store.cf_handle(family), key, value);
    store.write_batch_sync(batch).unwrap();
}

#[test]
fn profiles_and_applied_table_options() {
    assert_eq!(
        ColdStoreBudget::Budget8GiB.limits(),
        (3_489_660_928, 536_870_912)
    );
    assert_eq!(
        ColdStoreBudget::Budget16GiB.limits(),
        (7_516_192_768, 805_306_368)
    );
    let dir = tempdir().unwrap();
    let store = ColdStore::open(dir.path(), config()).unwrap();
    for family in Family::all() {
        assert!(store.db.cf_handle(family.name()).is_some());
    }
    let opts = fs::read_dir(dir.path())
        .unwrap()
        .map(Result::unwrap)
        .find(|entry| entry.file_name().to_string_lossy().starts_with("OPTIONS-"))
        .unwrap();
    let text = fs::read_to_string(opts.path())
        .unwrap()
        .to_ascii_lowercase();
    assert!(text.contains("ribbon"));
    assert!(text.contains("partition_filters=true"));
    assert!(text.contains("compression=klz4compression"));
    assert!(text.contains("bottommost_compression=kzstd"));
}

#[test]
fn atomic_batches_snapshot_isolation_and_range_deletion() {
    let dir = tempdir().unwrap();
    let store = ColdStore::open(dir.path(), config()).unwrap();
    let key = 1u64.to_be_bytes();
    let mut initial = WriteBatch::default();
    initial.put_cf(&store.cf_handle(Family::Stage), key, b"before");
    initial.put_cf(&store.cf_handle(Family::Stage), 2u64.to_be_bytes(), b"last");
    store.write_batch_sync(initial).unwrap();
    let sequence = store.latest_sequence_number();
    let snap = store.snapshot();
    assert_eq!(sequence, store.latest_sequence_number());
    std::thread::scope(|scope| {
        scope
            .spawn(|| put(&store, Family::Stage, &key, b"after"))
            .join()
            .unwrap();
    });
    assert_eq!(
        snap.get_cf(&store.cf_handle(Family::Stage), key)
            .unwrap()
            .unwrap(),
        b"before"
    );
    assert_eq!(store.latest_sequence_number(), sequence + 1);
    let keys = [key, 2u64.to_be_bytes(), 3u64.to_be_bytes()];
    assert_eq!(
        store.multi_get_cf(Family::Stage, &keys).unwrap(),
        [Some(b"after".to_vec()), Some(b"last".to_vec()), None]
    );
    store
        .delete_range_cf(Family::Stage, &keys[0], &keys[1])
        .unwrap();
    assert_eq!(store.get_cf(Family::Stage, keys[0]).unwrap(), None);
    let rows: Vec<_> = store
        .iterator_cf(Family::Stage, IteratorMode::Start)
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(&*rows[0].0, &keys[1]);
}

#[test]
fn prefix_scan_bounds_and_opaque_message_ids() {
    let dir = tempdir().unwrap();
    let store = ColdStore::open(dir.path(), config()).unwrap();
    let mut batch = WriteBatch::default();
    for epoch in [1u64, 2, u64::MAX] {
        for number in [0u64, 255, 256] {
            let key = [epoch.to_be_bytes(), number.to_be_bytes()].concat();
            batch.put_cf(&store.cf_handle(Family::Loc), key, number.to_be_bytes());
        }
    }
    for mid in [b"<Case@x>", b"<case@x>"] {
        batch.put_cf(&store.cf_handle(Family::Mid), mid, mid);
    }
    store.write_batch_sync(batch).unwrap();
    for epoch in [1u64, 2, u64::MAX] {
        let values: Vec<_> = store
            .prefix_iterator_cf(Family::Loc, &epoch.to_be_bytes())
            .map(|row| row.unwrap().1.into_vec())
            .collect();
        assert_eq!(values, [0u64, 255, 256].map(|n| n.to_be_bytes().to_vec()));
    }
    for prefix in [b"<C", b"<c"] {
        assert_eq!(
            store
                .prefix_iterator_cf(Family::Mid, prefix)
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
                .len(),
            1
        );
    }
}

#[test]
fn checkpoint_restores_snapshot_and_reports_data_cache_activity() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("cold");
    let store = ColdStore::open(&root, config()).unwrap();
    let uuid = store
        .get_cf(Family::Default, CATALOG_UUID)
        .unwrap()
        .unwrap();
    put(&store, Family::Mid, b"<case@x>", &42u64.to_be_bytes());
    let checkpoint = root.join("checkpoints").join("snapshot");
    let seq = store.latest_sequence_number();
    store.create_checkpoint(&checkpoint).unwrap();
    assert!(checkpoint.join("CURRENT").is_file());
    assert!(store.create_checkpoint(&checkpoint).is_err());
    put(&store, Family::Mid, b"<case@x>", &99u64.to_be_bytes());
    let restored = ColdStore::open_read_only(&checkpoint, config()).unwrap();
    assert_eq!(
        restored
            .get_cf(Family::Default, CATALOG_UUID)
            .unwrap()
            .unwrap(),
        uuid
    );
    assert_eq!(restored.latest_sequence_number(), seq);
    let before = restored.block_cache_stats();
    for _ in 0..3 {
        assert_eq!(
            restored.get_cf(Family::Mid, b"<case@x>").unwrap().unwrap(),
            42u64.to_be_bytes()
        );
    }
    let after = restored.block_cache_stats();
    assert!(after.data.hits > before.data.hits);
    assert!(after.data.misses >= before.data.misses);
    assert!(after.index.hits >= before.index.hits && after.filter.misses >= before.filter.misses);
    assert_eq!(restored.pending_flush_and_compaction_bytes(), (0, 0));
    assert!(matches!(
        restored.write_batch_sync(WriteBatch::default()),
        Err(ColdStoreError::ReadOnly)
    ));
    assert_eq!(restored.latest_sequence_number(), seq);
    assert!(ColdStore::open_read_only(&dir.path().join("missing"), config()).is_err());
    assert!(!dir.path().join("missing").exists());
}

#[test]
fn redirected_root_and_internal_current_fail_before_open() {
    let dir = tempdir().unwrap();
    let external = dir.path().join("external");
    fs::create_dir(&external).unwrap();
    fs::write(external.join("sentinel"), b"external data").unwrap();
    let link = dir.path().join("alias");
    redirect_directory(&link, &external);
    let assert_rejected = |root: &Path| {
        assert!(matches!(
            ColdStore::open(root, config()),
            Err(ColdStoreError::UnsafePathRedirection(_))
        ));
        assert!(matches!(
            ColdStore::open_read_only(root, config()),
            Err(ColdStoreError::UnsafePathRedirection(_))
        ));
        assert_external_intact(&external);
    };
    assert_rejected(&link);

    let current_link = dir.path().join("CURRENT");
    if !redirect_file(&current_link, &external.join("sentinel")) {
        eprintln!("Skipping file symlink check: Windows file symlink creation is unavailable");
        return;
    }
    let db = dir.path().join("cold");
    drop(ColdStore::open(&db, config()).unwrap());
    let current = db.join("CURRENT");
    fs::remove_file(&current).unwrap();
    fs::rename(current_link, current).unwrap();
    assert_rejected(&db);
}

#[test]
fn checkpoint_and_native_file_creation_reject_redirects_after_open() {
    let dir = tempdir().unwrap();
    let external = dir.path().join("external");
    fs::create_dir(&external).unwrap();
    fs::write(external.join("sentinel"), b"external data").unwrap();
    let root = dir.path().join("cold");
    let store = ColdStore::open(&root, config()).unwrap();
    let redirected = root.join("redirected");
    redirect_directory(&redirected, &external);
    for path in [
        &redirected,
        &redirected.join("child"),
        &external.join("outside"),
        &root.join("../escape"),
    ] {
        assert!(matches!(
            store.create_checkpoint(path),
            Err(ColdStoreError::UnsafePathRedirection(_))
        ));
    }
    let namespace = root.join("checkpoints");
    for invalid in [
        "checkpoint",
        "CURRENT",
        "checkpoints/../escape",
        "checkpoints/deeper/name",
        "checkpoints/000123.log",
        "checkpoints/MANIFEST-123",
        "checkpoints/CURRENT",
        "checkpoints/archive",
        "checkpoints/LOG.old.123",
    ] {
        assert!(
            matches!(
                store.create_checkpoint(&root.join(invalid)),
                Err(ColdStoreError::UnsafePathRedirection(_))
            ),
            "{invalid}"
        );
    }
    assert!(!namespace.exists());
    fs::create_dir(&namespace).unwrap();
    let temp = root.join("snapshot.tmp");
    redirect_directory(&temp, &external);
    fs::rename(temp, namespace.join("snapshot.tmp")).unwrap();
    assert!(matches!(
        store.create_checkpoint(&namespace.join("snapshot")),
        Err(ColdStoreError::UnsafePathRedirection(_))
    ));
    // Call directly through the Env already installed on the live DB options.
    // No Rust open/checkpoint preflight runs between the redirection and this I/O.
    let writer = rocksdb::SstFileWriter::create(&store.options);
    let error = writer.open(redirected.join("redirect.sst")).unwrap_err();
    assert!(matches!(
        ColdStoreError::from(error),
        ColdStoreError::UnsafePathRedirection(_)
    ));
    assert_external_intact(&external);
}
