use super::*;
use crate::catalog::SqliteCatalog;
use bindiggity_contracts::FileId;
use std::fs;
use std::io::Cursor;
use std::path::PathBuf;

fn unique_temp_dir(label: &str) -> PathBuf {
    let base = std::env::temp_dir().join(format!(
        "bindiggity_storage_{label}_{}_{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&base).unwrap();
    base
}

fn seed_file_row(catalog: &SqliteCatalog, file_id: i64) {
    catalog
        .lock()
        .unwrap()
        .conn
        .execute(
            "INSERT INTO files (file_id, content_type, completeness, availability, created_revision)
             VALUES (?1, 'photos', 'structurally_complete', 'available', 1)",
            [file_id],
        )
        .unwrap();
}

#[test]
fn private_root_creates_uuid_sentinel_and_rejects_second_instance_lock() {
    let parent = unique_temp_dir("root_lock");
    let root_path = parent.join("UsenetData");

    let mgr1 = PrivateRootManager::open(&root_path).unwrap();
    let uuid1 = mgr1.root_uuid().to_string();
    assert_eq!(uuid1.len(), 36);
    assert!(root_path.join(".bindiggity-root.json").exists());
    for sub in [
        "config",
        "credentials",
        "catalog",
        "cache",
        "staging",
        "downloads",
        "runtime",
        "scratch",
        "logs",
        "backups",
    ] {
        assert!(root_path.join(sub).is_dir(), "missing subdir {sub}");
    }

    // Second concurrent opener MUST fail closed on exclusive engine.lock
    let err = PrivateRootManager::open(&root_path)
        .err()
        .expect("second concurrent PrivateRootManager must fail closed");
    assert!(
        matches!(err, ContractError::PrivateRootInvalid(_)),
        "unexpected error: {err:?}"
    );

    drop(mgr1);

    // Reopen after drop preserves exact root UUID even if a crash left a hard-linked `.root-*.tmp`
    std::fs::hard_link(
        root_path.join(".bindiggity-root.json"),
        root_path.join(".root-stale-crash.tmp"),
    )
    .unwrap();
    let mgr2 = PrivateRootManager::open(&root_path).unwrap();
    assert_eq!(mgr2.root_uuid(), uuid1);
    assert!(!root_path.join(".root-stale-crash.tmp").exists());
    drop(mgr2);
    let _ = fs::remove_dir_all(&parent);
}

#[test]
fn private_root_reopens_legacy_marker_with_original_uuid() {
    let parent = unique_temp_dir("legacy_marker");
    let root_path = parent.join("UsenetData");
    let original_uuid = PrivateRootManager::open(&root_path)
        .unwrap()
        .root_uuid()
        .to_owned();
    fs::rename(
        root_path.join(PrivateRootManager::MARKER),
        root_path.join(".schmoozenet-root.json"),
    )
    .unwrap();

    let reopened = PrivateRootManager::open(&root_path).unwrap();
    assert_eq!(reopened.root_uuid(), original_uuid);
    drop(reopened);
    fs::remove_dir_all(parent).unwrap();
}

#[test]
fn intent_manager_publish_no_clobber_and_reconcile_crash_cases() {
    let parent = unique_temp_dir("intents");
    let root_path = parent.join("UsenetData");
    let mgr = PrivateRootManager::open(&root_path).unwrap();
    let catalog = SqliteCatalog::open(&root_path.join("catalog")).unwrap();
    seed_file_row(&catalog, 100);

    let intents = FilesystemIntentManager::new(&mgr, &catalog);
    fs::create_dir_all(root_path.join("downloads/photos")).unwrap();
    let payload = b"verified-photo-payload-bytes";
    let expected_hash = blake3::hash(payload).to_hex().to_string();

    // 1. Clean publication finalizes, enrolls local_copies, and unlinks .inflight residual
    let op1 = intents
        .publish(
            FileId::new(100).unwrap(),
            DestinationRoot::Downloads,
            "photos/img_001.jpg",
            Cursor::new(payload),
        )
        .unwrap();
    assert!(!root_path.join("downloads/.inflight").join(&op1).exists());
    assert_eq!(
        fs::read(root_path.join("downloads/photos/img_001.jpg")).unwrap(),
        payload
    );

    // 2. Pre-existing byte-identical file at destination triggers ExternalFileConflict without clobbering
    let existing_path = root_path.join("downloads/photos/external_same.jpg");
    fs::write(&existing_path, payload).unwrap();
    let err = intents
        .publish(
            FileId::new(100).unwrap(),
            DestinationRoot::Downloads,
            "photos/external_same.jpg",
            Cursor::new(payload),
        )
        .unwrap_err();
    assert!(matches!(err, ContractError::ExternalFileConflict(_)));
    assert_eq!(fs::read(&existing_path).unwrap(), payload);
    let staged = fs::read_dir(root_path.join("downloads/.inflight")).unwrap();
    assert_eq!(staged.count(), 0, "the refused copy takes up no space");

    // 3. Crashed `publishing` intent with MISSING `.inflight` & byte-identical file stays unowned
    let unowned_path = root_path.join("downloads/photos/unowned_same.jpg");
    fs::write(&unowned_path, payload).unwrap();
    catalog
        .lock()
        .unwrap()
        .conn
        .execute(
            "INSERT INTO filesystem_operations
             (op_id, file_id, staging_rel_path, dest_root_kind, dest_rel_path, expected_blake3_hex, expected_size, staged_dev_or_vol, staged_ino_or_file_id, state, updated_at_utc)
             VALUES ('crash-missing-stage', 100, '.inflight/crash-missing-stage', 'downloads', 'photos/unowned_same.jpg', ?1, ?2, 'vol', 'ino', 'publishing', 1)",
            rusqlite::params![expected_hash, payload.len() as i64],
        )
        .unwrap();

    // 4. Crashed `publishing` intent WITH live `.inflight` matching destination recovers cleanly
    let stage_dir = root_path.join("downloads/.inflight");
    fs::create_dir_all(&stage_dir).unwrap();
    let stage_file_path = stage_dir.join("crash-live-stage");
    fs::write(&stage_file_path, payload).unwrap();
    let live_id = publish_no_clobber_hardlink(
        &stage_dir,
        "crash-live-stage",
        &root_path.join("downloads"),
        std::path::Path::new("photos"),
        "recovered_live.jpg",
    )
    .unwrap();
    catalog
        .lock()
        .unwrap()
        .conn
        .execute(
            "INSERT INTO filesystem_operations
             (op_id, file_id, staging_rel_path, dest_root_kind, dest_rel_path, expected_blake3_hex, expected_size, staged_dev_or_vol, staged_ino_or_file_id, state, updated_at_utc)
             VALUES ('crash-live-stage', 100, '.inflight/crash-live-stage', 'downloads', 'photos/recovered_live.jpg', ?1, ?2, ?3, ?4, 'publishing', 1)",
            rusqlite::params![expected_hash, payload.len() as i64, live_id.volume_or_dev, live_id.file_id_or_ino],
        )
        .unwrap();

    let counts = intents.reconcile_intents().unwrap();
    assert_eq!(counts.finalized, 1);
    assert_eq!(counts.conflicts, 1);
    // The refused copy of step 2 was removed at once, so only the crashed one is left.
    assert_eq!(counts.residuals_removed, 1);
    assert!(!stage_file_path.exists());
    assert_eq!(
        fs::read(root_path.join("downloads/photos/recovered_live.jpg")).unwrap(),
        payload
    );

    // Confirm unowned_same.jpg was NEVER enrolled in local_copies
    let enrolled: i64 = catalog
        .lock()
        .unwrap()
        .conn
        .query_row(
            "SELECT COUNT(*) FROM local_copies WHERE managed_rel_path LIKE '%unowned_same.jpg%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(enrolled, 0);

    // 5. Redirected child directory (junction/symlink) fails closed (`UnsafePathRedirection`)
    let external = parent.join("external_escape");
    fs::create_dir_all(&external).unwrap();
    let redirect = root_path.join("downloads").join("redirected");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&external, &redirect).unwrap();
    #[cfg(windows)]
    {
        let out = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&redirect)
            .arg(&external)
            .output()
            .unwrap();
        assert!(out.status.success(), "mklink /J failed: {:?}", out);
    }
    let redir_err = intents
        .publish(
            FileId::new(100).unwrap(),
            DestinationRoot::Downloads,
            "redirected/escaped.jpg",
            Cursor::new(payload),
        )
        .unwrap_err();
    assert!(matches!(redir_err, ContractError::UnsafePathRedirection(_)));
    assert!(!external.join("escaped.jpg").exists());

    drop(catalog);
    drop(mgr);
    let _ = fs::remove_dir_all(&parent);
}
