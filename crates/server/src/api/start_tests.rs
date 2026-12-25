//! What may happen while the list of blocked files is being made.
use super::*;
use crate::DeploymentMode;
use bindiggity_engine::catalog::generate_synthetic_corpus;
use bindiggity_engine::storage::DestinationRoot;
use std::time::Duration;

struct Started {
    state: Arc<AppState>,
    root: Arc<PrivateRootManager>,
    folder: std::path::PathBuf,
}
impl Drop for Started {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// Three files. A rule for the sender blocks the first one.
fn started() -> Started {
    let folder = std::env::temp_dir().join(format!("bindiggity_start_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&folder).unwrap();
    let root = Arc::new(PrivateRootManager::open(&folder.join("root")).unwrap());
    let catalog = Arc::new(SqliteCatalog::open(&root.path().join("catalog")).unwrap());
    catalog
        .ensure_provider_group_epoch("sim", "localhost", 563, "alt.test")
        .unwrap();
    let files = generate_synthetic_corpus(6, 3);
    catalog.ingest_batch(&files).unwrap();
    let predicate = json!({"node":"leaf","value":{"op":"eq","field":"sender",
        "value":files[0].sender}});
    PolicyEngine(&catalog)
        .create_rule("block", "predicate", None, Some(&predicate.to_string()))
        .unwrap();
    let auth = AuthManager::new(DeploymentMode::WindowsLoopback {
        expected_host: "127.0.0.1:1".into(),
        expected_origin: "http://127.0.0.1:1".into(),
        bootstrap_nonce: "test".into(),
    });
    let state = AppState::new(catalog, auth, EventBus::new(16), MediaRegistry::new()).unwrap();
    state
        .attach_storage_and_pools(root.clone(), Vec::new())
        .unwrap();
    Started {
        state,
        root,
        folder,
    }
}

impl Started {
    fn blocked(&self) -> [bool; 3] {
        [1, 2, 3].map(|id| self.state.auth.is_file_blocked(FileId(id)))
    }
    fn listed(&self) -> Result<PolicySyncDelta, ContractError> {
        PolicyEngine(&self.state.catalog).sync_blocked_file_ids(None)
    }
    fn sql(&self, sql: &str) {
        let file = self.root.path().join("catalog/catalog.db");
        let db = rusqlite::Connection::open(file).unwrap();
        db.execute_batch(sql).unwrap();
    }
}

#[test]
fn a_change_made_while_the_list_is_read_is_not_undone_by_it() {
    type Change = fn(&PolicyEngine);
    let changes: [(Change, [bool; 3]); 5] = [
        (
            |rules| {
                rules
                    .create_rule("block", "logical_file", Some(2), None)
                    .unwrap();
            },
            [true, true, false],
        ),
        (
            |rules| {
                let other = generate_synthetic_corpus(6, 3)[2].sender.clone();
                let predicate =
                    json!({"node":"leaf","value":{"op":"matches","field":"sender","value":other}});
                rules
                    .create_rule("block", "predicate", None, Some(&predicate.to_string()))
                    .unwrap();
            },
            [true, false, true],
        ),
        (|rules| assert!(rules.delete_rule(1).unwrap()), [false; 3]),
        (
            |rules| {
                rules.toggle_rule(1, false).unwrap();
            },
            [false; 3],
        ),
        (
            |rules| {
                rules.add_exception(1, "logical_file", 1).unwrap();
            },
            [false; 3],
        ),
    ];
    for (n, (change, after)) in changes.into_iter().enumerate() {
        // The request that changes the rules ends before the list is used, or after it.
        for (request_first, listing) in [(true, true), (true, false), (false, true)] {
            let s = started();
            s.state.policy_sync.lock().unwrap().listing = listing;
            let old = s.listed();
            assert_eq!(s.blocked(), [true, false, false]);
            change(&PolicyEngine(&s.state.catalog));
            if request_first {
                sync_policy(&s.state).unwrap();
                assert_eq!(s.blocked(), after, "change {n}, at once");
                // It did not read the catalog while the list was being made.
                let read = s.state.policy_sync.lock().unwrap().policy_cursor.is_some();
                assert_eq!(read, !listing);
            }
            use_blocked_list(&s.state, old).unwrap();
            assert!(!s.state.policy_sync.lock().unwrap().listing);
            assert_eq!(s.blocked(), after, "change {n}, {request_first}");
            sync_policy(&s.state).unwrap();
            assert_eq!(s.blocked(), after, "change {n}, {request_first}");
        }
    }
}

#[test]
fn the_list_takes_over_without_a_change() {
    let s = started();
    use_blocked_list(&s.state, s.listed()).unwrap();
    // The rules can't be read any more, so these answers come from the list.
    s.sql("ALTER TABLE policy_rules RENAME TO away");
    assert_eq!(s.blocked(), [true, false, false]);
}

#[test]
fn everything_is_refused_until_the_rules_can_be_read_again() {
    let s = started();
    for id in 1..=3 {
        FilesystemIntentManager::new(&s.root, &s.state.catalog)
            .publish(
                FileId(id),
                DestinationRoot::Downloads,
                &format!("copy-{id}.jpg"),
                &b"a picture"[..],
            )
            .unwrap();
    }
    let copies = s.state.catalog.list_local_copies().unwrap();
    let copies = || copies.iter().map(|copy| (copy.local_copy_id, copy.file_id));
    s.sql("ALTER TABLE policy_rules RENAME TO away");
    assert_eq!(s.blocked(), [true; 3]);

    let weak = Arc::downgrade(&s.state);
    let listing = std::thread::spawn(move || keep_listing(&weak, Duration::from_millis(20)));
    std::thread::sleep(Duration::from_millis(200));
    assert!(!listing.is_finished());
    assert_eq!(s.blocked(), [true; 3]);
    assert!(require_retrieval(&s.state, FileId(2)).is_err());
    // Refused is not the same as blocked by the user, so no copy goes.
    assert_eq!(
        crate::automation::delete_blocked_copies(&s.state, copies()),
        (0, 0)
    );

    s.sql("ALTER TABLE away RENAME TO policy_rules");
    listing.join().unwrap();
    assert_eq!(s.blocked(), [true, false, false]);
    assert_eq!(
        crate::automation::delete_blocked_copies(&s.state, copies()),
        (1, 0)
    );
    let left = [1, 2, 3].map(|id| {
        let name = format!("downloads/copy-{id}.jpg");
        s.root.path().join(name).exists()
    });
    assert_eq!(left, [false, true, true]);
}
