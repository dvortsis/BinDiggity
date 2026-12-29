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

#[test]
fn intents_publish_and_recover_without_hard_links() {
    let parent = unique_temp_dir("no_links");
    let features = volume::Features {
        hard_links: false,
        ..volume::Features::ALL
    };
    publish_and_recover_by_moving(&parent, |path| {
        PrivateRootManager::open_on(path, features).unwrap()
    });
}

/// CI names an exFAT drive in `BINDIGGITY_TEST_EXFAT`.
#[cfg(windows)]
#[test]
fn a_real_exfat_drive_works_once_the_user_agreed() {
    let Some(drive) = std::env::var_os("BINDIGGITY_TEST_EXFAT").map(PathBuf::from) else {
        eprintln!("skipped: BINDIGGITY_TEST_EXFAT is not set");
        return;
    };
    let volume = Volume::of(&drive).unwrap();
    assert_eq!(volume.file_system, "exFAT");
    assert!(!volume.has_permissions() && volume.is_usable_without_permissions());

    let parent = drive.join(random_uuid().unwrap());
    fs::create_dir(&parent).unwrap();
    let refused = PrivateRootManager::open(&parent.join("UsenetData"));
    let text = refused.err().expect("nobody agreed").to_string();
    assert!(text.contains("exFAT"), "{text}");
    assert_eq!(fs::read_dir(&parent).unwrap().count(), 0);

    let root = PrivateRootManager::open_without_permissions(&parent.join("Credentials")).unwrap();
    let id = bindiggity_contracts::ProviderEndpointId::new(1).unwrap();
    set_endpoint_credentials(
        &root,
        id,
        "host",
        563,
        "implicit_tls",
        "user",
        "private-pass",
    )
    .unwrap();
    let loaded = load_credentials(&root, None).unwrap();
    assert_eq!(&*loaded.entries[&id].password, "private-pass");
    drop(root);
    publish_and_recover_by_moving(&parent, |path| {
        PrivateRootManager::open_without_permissions(path).unwrap()
    });
}

/// As on exFAT, where a finished file is moved because it cannot have two names.
fn publish_and_recover_by_moving(
    parent: &std::path::Path,
    open: impl Fn(&std::path::Path) -> PrivateRootManager,
) {
    let root_path = parent.join("UsenetData");
    let root = open(&root_path);
    let uuid = root.root_uuid().to_owned();
    drop(root);
    let root = open(&root_path);
    assert_eq!(root.root_uuid(), uuid, "the marker got its name");

    let catalog = SqliteCatalog::open(&root_path.join("catalog")).unwrap();
    seed_file_row(&catalog, 100);
    let file = FileId::new(100).unwrap();
    let intents = FilesystemIntentManager::new(&root, &catalog);
    let downloads = root_path.join("downloads");
    let staging = downloads.join(".inflight");
    let payload = b"verified-photo-payload-bytes";
    let publish = |name: &str| {
        intents.publish(
            file,
            DestinationRoot::Downloads,
            name,
            Cursor::new(payload.as_slice()),
        )
    };
    let enrolled = |name: &str| -> bool {
        catalog
            .lock()
            .unwrap()
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM local_copies WHERE managed_rel_path=?)",
                [format!("downloads/{name}")],
                |r| r.get(0),
            )
            .unwrap()
    };

    publish("a.jpg").unwrap();
    assert_eq!(fs::read(downloads.join("a.jpg")).unwrap(), payload);
    assert!(enrolled("a.jpg"));
    // exFAT's rounded file times don't make it look changed since.
    assert!(
        crate::downloads::already_downloaded(&root, &catalog, file, "downloads/a.jpg").unwrap()
    );
    assert_eq!(fs::read_dir(&staging).unwrap().count(), 0);

    // A file of the user is never replaced.
    fs::write(downloads.join("mine.jpg"), b"mine").unwrap();
    assert!(matches!(
        publish("mine.jpg"),
        Err(ContractError::ExternalFileConflict(_))
    ));
    assert_eq!(fs::read(downloads.join("mine.jpg")).unwrap(), b"mine");
    assert_eq!(fs::read_dir(&staging).unwrap().count(), 0);

    // What a crash leaves: the state is `publishing`, and the bytes have one of the names.
    let crashed = |name: &str| -> String {
        let id = random_uuid().unwrap();
        catalog
            .lock()
            .unwrap()
            .conn
            .execute(
                "INSERT INTO filesystem_operations
                 (op_id,file_id,staging_rel_path,dest_root_kind,dest_rel_path,expected_blake3_hex,
                  expected_size,staged_dev_or_vol,staged_ino_or_file_id,state,updated_at_utc)
                 VALUES (?1,100,'.inflight/'||?1,'downloads',?2,?3,?4,'name',?1,'publishing',1)",
                rusqlite::params![
                    id,
                    name,
                    blake3::hash(payload).to_hex().as_str(),
                    payload.len() as i64
                ],
            )
            .unwrap();
        id
    };
    crashed("moved.jpg");
    fs::write(downloads.join("moved.jpg"), payload).unwrap();
    let id = crashed("not-moved.jpg");
    fs::write(staging.join(id), payload).unwrap();
    crashed("other-bytes.jpg");
    fs::write(downloads.join("other-bytes.jpg"), b"something else").unwrap();
    let id = crashed("taken.jpg");
    fs::write(staging.join(id), payload).unwrap();
    fs::write(downloads.join("taken.jpg"), payload).unwrap();
    crashed("nothing-left.jpg");

    let counts = intents.reconcile_intents().unwrap();
    assert_eq!(
        (counts.finalized, counts.conflicts, counts.abandoned),
        (2, 2, 1)
    );
    assert!(enrolled("moved.jpg") && enrolled("not-moved.jpg"));
    assert_eq!(fs::read(downloads.join("not-moved.jpg")).unwrap(), payload);
    assert!(!enrolled("other-bytes.jpg") && !enrolled("taken.jpg"));
    assert_eq!(
        fs::read(downloads.join("other-bytes.jpg")).unwrap(),
        b"something else"
    );
    assert_eq!(fs::read_dir(&staging).unwrap().count(), 0);

    // A download that is assembled out of order survives a restart and is then published.
    let stage = |bytes: &[u8], at: u64, stage: &mut StagedFile| {
        pio::write_all_at(&stage.file(), bytes, at).unwrap();
        stage.file().sync_data().unwrap();
        stage
            .record(
                at,
                StagedExtent {
                    end: at + bytes.len() as u64,
                    crc32: crc32fast::hash(bytes),
                    message_id: format!("part{at}@test"),
                },
            )
            .unwrap();
        intents.checkpoint_stage(stage).unwrap();
    };
    let mut first = intents
        .open_stage(file, DestinationRoot::Downloads, "big.rar")
        .unwrap();
    first.declare(payload.len() as u64, None);
    stage(&payload[10..], 10, &mut first);
    drop(first);
    intents.reconcile_intents().unwrap();
    let mut resumed = intents.resume_stage(file).unwrap().expect("a kept part");
    assert_eq!(resumed.covered(), payload.len() as u64 - 10);
    stage(&payload[..10], 0, &mut resumed);
    let digest = digest_stage(
        &resumed.file(),
        payload.len() as u64,
        resumed.extents(),
        &false.into(),
    )
    .unwrap();
    intents.publish_stage(resumed, &digest).unwrap();
    assert_eq!(fs::read(downloads.join("big.rar")).unwrap(), payload);
    assert!(enrolled("big.rar"));
    assert_eq!(fs::read_dir(&staging).unwrap().count(), 0);

    let (backup, _) = lifecycle::create_tier_b_backup(&root, &catalog).unwrap();
    let snapshot = root_path.join("backups").join(&backup.rel_path);
    drop(catalog);
    let done = lifecycle::restore_tier_b_backup(&root, &snapshot, None).unwrap();
    assert!(done.previous_catalog.is_some());
    SqliteCatalog::open(&root_path.join("catalog")).unwrap();

    drop(root);
    let _ = fs::remove_dir_all(parent);
}

#[test]
fn a_start_opens_no_folder_for_finished_files_but_clears_their_leftovers() {
    let parent = unique_temp_dir("settled");
    let root_path = parent.join("UsenetData");
    let mgr = PrivateRootManager::open(&root_path).unwrap();
    let catalog = SqliteCatalog::open(&root_path.join("catalog")).unwrap();
    seed_file_row(&catalog, 1);
    let intents = FilesystemIntentManager::new(&mgr, &catalog);
    let publish = |name: &str| {
        intents
            .publish(
                FileId(1),
                DestinationRoot::Downloads,
                name,
                Cursor::new(b"saved"),
            )
            .unwrap()
    };
    for folder in ["a", "b"] {
        fs::create_dir_all(root_path.join("downloads").join(folder)).unwrap();
    }
    let [_, left] = [publish("a/one.jpg"), publish("b/two.jpg")];
    // The state was saved, and the power failed before the stage was gone.
    let stage = root_path.join("downloads/.inflight").join(&left);
    fs::hard_link(root_path.join("downloads/b/two.jpg"), &stage).unwrap();

    let unsettled = |expected: &[&String]| {
        assert_eq!(
            intents.unsettled().unwrap().iter().collect::<Vec<_>>(),
            expected
        );
    };
    unsettled(&[&left]);
    intents.reconcile_intents().unwrap();
    unsettled(&[]);
    assert!(!stage.exists());
    for name in ["a/one.jpg", "b/two.jpg"] {
        let saved = fs::read(root_path.join("downloads").join(name)).unwrap();
        assert_eq!(saved, b"saved");
    }

    let plan: String = catalog
        .lock()
        .unwrap()
        .conn
        .query_row(
            "EXPLAIN QUERY PLAN SELECT op_id FROM filesystem_operations
             WHERE state IN ('staging','publishing')",
            [],
            |r| r.get(3),
        )
        .unwrap();
    assert!(
        plan.contains("idx_filesystem_operations_unsettled"),
        "{plan}"
    );
    drop(catalog);
    drop(mgr);
    let _ = fs::remove_dir_all(parent);
}

#[test]
fn copies_of_the_provider_accounts_left_by_a_crash_are_removed() {
    let dir = unique_temp_dir("stale_accounts");
    let root = dir.join("root");
    drop(PrivateRootManager::open(&root).unwrap());
    let stale = root.join("runtime/.providers-0123.tmp");
    let other = root.join("runtime/notes.tmp");
    fs::write(&stale, "secret").unwrap();
    fs::write(&other, "kept").unwrap();
    drop(PrivateRootManager::open(&root).unwrap());
    assert!(!stale.exists() && other.exists());
    let _ = fs::remove_dir_all(dir);
}

/// The catalog could not be written after the file had got its name, or the application stopped.
#[test]
fn a_new_try_finishes_an_interrupted_publication() {
    let parent = unique_temp_dir("intents_interrupted");
    let root_path = parent.join("UsenetData");
    let mgr = PrivateRootManager::open(&root_path).unwrap();
    let catalog = SqliteCatalog::open(&root_path.join("catalog")).unwrap();
    seed_file_row(&catalog, 100);
    let intents = FilesystemIntentManager::new(&mgr, &catalog);
    let file = FileId::new(100).unwrap();
    let payload = b"complete";
    let op = intents
        .publish(
            file,
            DestinationRoot::Downloads,
            "a.bin",
            Cursor::new(payload),
        )
        .unwrap();
    let published = root_path.join("downloads/a.bin");
    let staged = root_path.join("downloads/.inflight").join(&op);
    // As it was just before the end: the file has both names and isn't in the list of copies.
    fs::hard_link(&published, &staged).unwrap();
    catalog
        .lock()
        .unwrap()
        .conn
        .execute_batch(
            "DELETE FROM local_copies; UPDATE filesystem_operations SET state='publishing';",
        )
        .unwrap();
    let finish = |name| intents.finish_interrupted(file, DestinationRoot::Downloads, name);
    assert!(!finish("b.bin").unwrap());
    assert!(finish("a.bin").unwrap());
    assert!(!finish("a.bin").unwrap());
    assert!(!staged.exists());
    assert_eq!(fs::read(&published).unwrap(), payload);
    let copies: i64 = catalog
        .lock()
        .unwrap()
        .conn
        .query_row("SELECT count(*) FROM local_copies", [], |r| r.get(0))
        .unwrap();
    assert_eq!(copies, 1);
    drop(catalog);
    drop(mgr);
    let _ = fs::remove_dir_all(&parent);
}

#[test]
fn one_publication_that_cannot_be_recovered_does_not_hold_up_the_others() {
    let parent = unique_temp_dir("intents_one_fails");
    let root_path = parent.join("UsenetData");
    let mgr = PrivateRootManager::open(&root_path).unwrap();
    let catalog = SqliteCatalog::open(&root_path.join("catalog")).unwrap();
    seed_file_row(&catalog, 100);
    let intents = FilesystemIntentManager::new(&mgr, &catalog);
    let file = FileId::new(100).unwrap();
    let mut ops = Vec::new();
    for name in ["a.bin", "b.bin"] {
        let kind = DestinationRoot::Downloads;
        ops.push(
            intents
                .publish(file, kind, name, Cursor::new(name))
                .unwrap(),
        );
    }
    let inflight = root_path.join("downloads/.inflight");
    // A folder where the staged file should be makes the first one fail.
    fs::create_dir(inflight.join(&ops[0])).unwrap();
    fs::hard_link(root_path.join("downloads/b.bin"), inflight.join(&ops[1])).unwrap();
    let handle = catalog.lock().unwrap();
    for sql in [
        "DELETE FROM local_copies",
        "UPDATE filesystem_operations SET state='publishing',updated_at_utc=1",
    ] {
        handle.conn.execute(sql, []).unwrap();
    }
    drop(handle);
    let counts = intents.reconcile_intents().unwrap();
    assert_eq!(counts.finalized, 1);
    drop(catalog);
    drop(mgr);
    let _ = fs::remove_dir_all(&parent);
}

#[test]
fn a_finished_download_keeps_its_parts_when_its_folder_cannot_be_used() {
    use super::intents::{StagedExtent, digest_stage};
    let parent = unique_temp_dir("intents_no_folder");
    let root_path = parent.join("UsenetData");
    let mgr = PrivateRootManager::open(&root_path).unwrap();
    let catalog = SqliteCatalog::open(&root_path.join("catalog")).unwrap();
    seed_file_row(&catalog, 100);
    let intents = FilesystemIntentManager::new(&mgr, &catalog);
    let file = FileId::new(100).unwrap();
    let payload = b"complete";
    let kind = DestinationRoot::Downloads;
    let folder = root_path.join("downloads/show");
    fs::create_dir(&folder).unwrap();
    let publish = |folder_goes: bool| {
        let mut stage = intents.open_stage(file, kind, "show/a.bin").unwrap();
        if stage.covered() == 0 {
            use std::io::Write;
            stage.file().as_ref().write_all(payload).unwrap();
            stage.declare(payload.len() as u64, None);
            let extent = StagedExtent {
                end: payload.len() as u64,
                crc32: crc32fast::hash(payload),
                message_id: "a@example.invalid".into(),
            };
            stage.record(0, extent).unwrap();
            intents.checkpoint_stage(&mut stage).unwrap();
        }
        let digest = digest_stage(
            &stage.file(),
            payload.len() as u64,
            stage.extents(),
            &std::sync::atomic::AtomicBool::new(false),
        )
        .unwrap();
        if folder_goes {
            fs::remove_dir(&folder).unwrap();
        }
        intents.publish_stage(stage, &digest)
    };
    publish(true).unwrap_err();
    let kept = intents.partial_download(file).unwrap();
    assert!(kept.is_some(), "the parts are there for the next try");
    fs::create_dir(&folder).unwrap();
    publish(false).unwrap();
    assert_eq!(fs::read(folder.join("a.bin")).unwrap(), payload);
    drop(catalog);
    drop(mgr);
    let _ = fs::remove_dir_all(&parent);
}

mod locations_tests {
    use super::super::locations::{Role, blocking};
    use super::*;
    use std::sync::Arc;
    fn setup() -> (PathBuf, Arc<PrivateRootManager>, SqliteCatalog) {
        let base = unique_temp_dir("locations");
        let root = Arc::new(PrivateRootManager::open(&base.join("data")).unwrap());
        let cat = SqliteCatalog::open(&root.path().join("catalog")).unwrap();
        seed_file_row(&cat, 1);
        (base, root, cat)
    }
    fn request(
        root: &PrivateRootManager,
        cat: &SqliteCatalog,
        role: Role,
        parent: &std::path::Path,
    ) {
        let pick = root.preview_location(role, parent).unwrap();
        root.request_location(cat, role, Some(&pick), false, false)
            .unwrap();
    }
    #[cfg(windows)]
    #[test]
    fn startup_watch_follows_both_separate_folders() {
        let (base, mut root, cat) = setup();
        let watch = root.drive_watch().unwrap();
        assert_eq!(watch.folders.read().unwrap().len(), 1);
        for role in [Role::Downloads, Role::Cache] {
            request(&root, &cat, role, &base);
        }
        root.apply_locations(&cat).unwrap();
        assert!(!watch.is_gone());
        {
            let folders = watch.folders.read().unwrap();
            assert_eq!(folders.len(), 3);
            assert!(Arc::ptr_eq(&folders[1], &root.layout.downloads.directory));
            assert!(Arc::ptr_eq(&folders[2], &root.layout.cache.directory));
        }
        drop((watch, root, cat));
        let _ = fs::remove_dir_all(base);
    }
    #[test]
    fn startup_finishes_published_downloads_switch_after_commit_failure() {
        let (base, mut root, cat) = setup();
        request(&root, &cat, Role::Downloads, &base);
        cat.lock().unwrap().conn.commit_hook(Some(|| true)).unwrap();
        assert!(root.apply_locations(&cat).is_err());
        drop((root, cat));
        let mut root = Arc::new(PrivateRootManager::open(&base.join("data")).unwrap());
        let cat = SqliteCatalog::open(&root.path().join("catalog")).unwrap();
        assert!(root.downloads_is_separate());
        assert!(root.check_downloads_identity(&cat).is_err());
        root.apply_locations(&cat).unwrap();
        root.check_downloads_identity(&cat).unwrap();
        let config = fs::read_to_string(root.path().join("config/storage-locations.json")).unwrap();
        assert!(!config.contains("downloads_switch"));
        cat.lock()
            .unwrap()
            .conn
            .execute(
                "DELETE FROM settings WHERE key='storage_downloads_identity'",
                [],
            )
            .unwrap();
        assert!(root.apply_locations(&cat).is_err());
        drop((root, cat));
        let _ = fs::remove_dir_all(base);
    }
    #[test]
    fn restore_refuses_a_snapshot_from_before_a_switch() {
        let (base, mut root, cat) = setup();
        let (_, name) = lifecycle::create_tier_b_backup(&root, &cat).unwrap();
        let snapshot = root.path().join("backups").join(name);
        request(&root, &cat, Role::Downloads, &base);
        root.apply_locations(&cat).unwrap();
        drop(cat);
        let error = lifecycle::restore_tier_b_backup(&root, &snapshot, None).unwrap_err();
        assert!(
            error.to_string().contains("different Downloads folder"),
            "{error}"
        );
        let live = SqliteCatalog::open(&root.path().join("catalog")).unwrap();
        root.check_downloads_identity(&live).unwrap();
        drop((root, live));
        let _ = fs::remove_dir_all(base);
    }
    #[test]
    fn pending_deletion_blocks_switch_and_reset_clears_identity() {
        let (base, mut root, cat) = setup();
        request(&root, &cat, Role::Downloads, &base);
        root.apply_locations(&cat).unwrap();
        cat.lock().unwrap().conn.execute(
            "INSERT INTO pending_local_deletions(managed_rel_path,expected_blake3_hex,expected_size,created_at_utc)
             VALUES('downloads/file.jpg','abc',47,0)",[]).unwrap();
        assert_eq!(blocking(&cat).unwrap().deletion_bytes, 47);
        assert!(
            root.request_location(&cat, Role::Downloads, None, false, false)
                .is_err()
        );
        cat.lock()
            .unwrap()
            .conn
            .execute("DELETE FROM pending_local_deletions", [])
            .unwrap();
        root.request_location(&cat, Role::Downloads, None, false, false)
            .unwrap();
        root.apply_locations(&cat).unwrap();
        assert!(!root.downloads_is_separate());
        root.check_downloads_identity(&cat).unwrap();
        drop((cat, root));
        let _ = fs::remove_dir_all(base);
    }
    #[test]
    fn custom_locations_probe_their_own_features_and_reject_wrong_volume() {
        let base = unique_temp_dir("location_features");
        let mut root = Arc::new(
            PrivateRootManager::open_on(
                &base.join("data"),
                volume::Features {
                    hard_links: false,
                    permissions: true,
                },
            )
            .unwrap(),
        );
        let cat = SqliteCatalog::open(&root.path().join("catalog")).unwrap();
        request(&root, &cat, Role::Cache, &base);
        root.apply_locations(&cat).unwrap();
        assert!(!root.downloads_features().hard_links);
        assert!(root.cache_features().hard_links);
        let path = root.path().join("config/storage-locations.json");
        drop((cat, root));
        let mut config: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert!(config["cache"].get("features").is_none());
        config["cache"]["volume_guid"] = "wrong".into();
        config["cache"]["volume_serial"] = u64::MAX.into();
        fs::write(path, serde_json::to_vec(&config).unwrap()).unwrap();
        assert!(PrivateRootManager::open(&base.join("data")).is_err());
        let _ = fs::remove_dir_all(base);
    }
    #[test]
    fn separate_roots_resume_publish_and_restore_guard() {
        use std::io::Write;
        let (base, mut root, cat) = setup();
        for role in [Role::Downloads, Role::Cache] {
            request(&root, &cat, role, &base);
        }
        assert_eq!(root.downloads_path(), root.path().join("downloads"));
        root.apply_locations(&cat).unwrap();
        assert!(root.downloads_is_separate() && root.cache_is_separate());
        assert!(root.same_volume_as_data(Role::Cache));
        assert!(root.downloads_features().permissions);
        assert!(
            root.preview_location(Role::Cache, root.downloads_path())
                .is_err()
        );
        assert!(root.resolve_managed_path("downloads/../escape").is_err());
        let intents = FilesystemIntentManager::new(&root, &cat);
        let mut stage = intents
            .open_stage(FileId(1), DestinationRoot::Downloads, "file.jpg")
            .unwrap();
        stage.file().as_ref().write_all(b"abc").unwrap();
        stage.declare(3, None);
        stage
            .record(
                0,
                StagedExtent {
                    end: 3,
                    crc32: crc32fast::hash(b"abc"),
                    message_id: "a@example.invalid".into(),
                },
            )
            .unwrap();
        intents.checkpoint_stage(&mut stage).unwrap();
        drop(stage);
        assert_eq!(blocking(&cat).unwrap().partial_bytes, 3);
        assert!(
            root.request_location(&cat, Role::Downloads, None, false, false)
                .is_err()
        );
        assert!(!root.path().join("downloads/.inflight").exists());
        let size = lifecycle::collect_storage_contents(&root, &cat).unwrap();
        assert_eq!(size.staging_bytes, 0);
        assert_eq!(
            size.downloads_bytes,
            fs::metadata(root.downloads_path().join(".bindiggity-storage.json"))
                .unwrap()
                .len()
                + 3
        );
        let stage = intents.resume_stage(FileId(1)).unwrap().unwrap();
        let digest = digest_stage(&stage.file(), 3, stage.extents(), &false.into()).unwrap();
        intents.publish_stage(stage, &digest).unwrap();
        assert_eq!(
            read_managed_file_prefix(&root, "downloads/file.jpg", 8).unwrap(),
            b"abc"
        );
        assert_eq!(
            fs::read(root.resolve_managed_path("downloads/file.jpg").unwrap()).unwrap(),
            b"abc"
        );
        assert_eq!(blocking(&cat).unwrap().local_bytes, 3);
        assert!(
            root.request_location(&cat, Role::Downloads, None, false, false)
                .is_err()
        );
        drop(root);
        let root = PrivateRootManager::open(&base.join("data")).unwrap();
        root.check_downloads_identity(&cat).unwrap();
        cat.lock()
            .unwrap()
            .conn
            .execute(
                "DELETE FROM settings WHERE key='storage_downloads_identity'",
                [],
            )
            .unwrap();
        assert!(root.check_downloads_identity(&cat).is_err());
        drop((root, cat));
        let _ = fs::remove_dir_all(base);
    }
    #[test]
    fn startup_rechecks_downloads_and_holds_failed_purge() {
        let (base, mut root, cat) = setup();
        for role in [Role::Downloads, Role::Cache] {
            request(&root, &cat, role, &base);
        }
        FilesystemIntentManager::new(&root, &cat)
            .publish(
                FileId(1),
                DestinationRoot::Downloads,
                "late.jpg",
                Cursor::new(b"late"),
            )
            .unwrap();
        let shard = root.cache_path().join("thumbs/01");
        fs::create_dir_all(shard.join("blocked.jpg")).unwrap();
        fs::write(shard.join("old.jpg.1.tmp"), b"private").unwrap();
        root.apply_locations(&cat).unwrap();
        let status = root.location_status(&cat, true).unwrap();
        assert!(
            status["downloads"]["pending_error"]
                .as_str()
                .unwrap()
                .contains("4 bytes")
        );
        assert!(status["cache"]["pending_error"].is_string());
        assert!(!root.downloads_is_separate() && !root.cache_is_separate());
        fs::remove_dir(shard.join("blocked.jpg")).unwrap();
        fs::write(shard.join("old.jpg"), b"private").unwrap();
        root.cancel_location(Role::Downloads).unwrap();
        root.apply_locations(&cat).unwrap();
        assert!(root.cache_is_separate());
        assert_eq!(fs::read_dir(shard).unwrap().count(), 0);
        drop((root, cat));
        let _ = fs::remove_dir_all(base);
    }
    #[test]
    fn rejects_overlaps_other_catalog_and_missing_or_changed_marker() {
        let (base, mut root, cat) = setup();
        assert!(root.preview_location(Role::Downloads, root.path()).is_err());
        request(&root, &cat, Role::Downloads, &base);
        root.apply_locations(&cat).unwrap();
        let path = root.downloads_path().to_owned();
        let other = PrivateRootManager::open(&base.join("other")).unwrap();
        assert!(other.preview_location(Role::Downloads, &base).is_err());
        drop((root, cat, other));
        let moved = base.join("moved");
        fs::rename(&path, &moved).unwrap();
        assert!(PrivateRootManager::open(&base.join("data")).is_err());
        #[cfg(unix)]
        std::os::unix::fs::symlink(&moved, &path).unwrap();
        #[cfg(windows)]
        assert!(
            std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&path)
                .arg(&moved)
                .status()
                .unwrap()
                .success()
        );
        assert!(PrivateRootManager::open(&base.join("data")).is_err());
        #[cfg(windows)]
        fs::remove_dir(&path).unwrap();
        #[cfg(unix)]
        fs::remove_file(&path).unwrap();
        fs::rename(&moved, &path).unwrap();
        fs::write(path.join(".bindiggity-storage.json"), b"{}").unwrap();
        assert!(PrivateRootManager::open(&base.join("data")).is_err());
        let _ = fs::remove_dir_all(base);
    }
}
