//! Which files the rules refuse, from the start on and after each change.
use super::*;
use crate::DeploymentMode;
use bindiggity_engine::catalog::generate_synthetic_corpus;
use bindiggity_engine::storage::DestinationRoot;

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
    fn sql(&self, sql: &str) {
        let file = self.root.path().join("catalog/catalog.db");
        let db = rusqlite::Connection::open(file).unwrap();
        db.execute_batch(sql).unwrap();
    }
}

#[test]
fn a_change_of_the_rules_counts_at_once() {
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
        let s = started();
        for id in 1..=3 {
            s.state.media.insert_bytes(FileId(id), vec![42]);
        }
        // Asked before, so that an answer that is kept too long shows.
        assert_eq!(s.blocked(), [true, false, false]);
        change(&PolicyEngine(&s.state.catalog));
        sync_policy(&s.state).unwrap();
        assert_eq!(s.blocked(), after, "change {n}");
        let kept = [1, 2, 3].map(|id| s.state.media.get(FileId(id)).is_some());
        assert_eq!(kept, after.map(|blocked| !blocked), "change {n}");
    }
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
    let copies: Vec<_> = (copies.iter())
        .map(|copy| (copy.local_copy_id, copy.file_id))
        .collect();
    let deleted = || {
        let copies = copies.clone();
        let result = crate::work::finish(&s.state, move |s, work| {
            Ok(crate::automation::delete_blocked_copies(
                s,
                copies.into_iter(),
                work,
            ))
        })
        .ok()
        .unwrap();
        (
            result["deleted_copies"].clone(),
            result["kept_copies"].clone(),
        )
    };
    s.sql("ALTER TABLE policy_rules RENAME TO away");
    assert_eq!(s.blocked(), [true; 3]);

    assert!(sync_policy(&s.state).is_err());
    assert_eq!(s.blocked(), [true; 3]);
    assert!(require_retrieval(&s.state, FileId(2)).is_err());
    // Refused is not the same as blocked by the user, so no copy goes.
    assert_eq!(deleted(), (json!(0), json!(0)));

    s.sql("ALTER TABLE away RENAME TO policy_rules");
    sync_policy(&s.state).unwrap();
    assert_eq!(s.blocked(), [true, false, false]);
    assert_eq!(deleted(), (json!(1), json!(0)));
    let left = [1, 2, 3].map(|id| {
        let name = format!("downloads/copy-{id}.jpg");
        s.root.path().join(name).exists()
    });
    assert_eq!(left, [false, true, true]);
}

#[tokio::test]
async fn thumbnail_duration_and_revocation_on_warm_and_stored_requests() {
    struct Picture(Arc<AuthManager>);
    impl ThumbnailDecoder for Picture {
        fn decode_thumbnail(
            &self,
            _: &[u8],
            edge: u32,
            _: std::time::Duration,
        ) -> Result<Vec<u8>, ContractError> {
            // The catalog still allows access. Only the final auth check can catch this.
            if edge == 16 {
                self.0.mark_policy_sync_failed();
            }
            Ok(vec![0xff, 0xd8, 0xff])
        }
    }
    let s = started();
    let state = &s.state;
    let id = FileId(2);
    s.sql("UPDATE files SET content_type='photos' WHERE file_id IN (2,3);
           INSERT INTO file_media_facts(file_id,container,duration_ms,duration_conflict,evidence,read_at_utc)
           VALUES(2,'matroska',754000,0,'verified_bytes',1)");
    FilesystemIntentManager::new(&s.root, &state.catalog)
        .publish(
            id,
            DestinationRoot::Downloads,
            "copy.jpg",
            &b"a picture"[..],
        )
        .unwrap();
    FilesystemIntentManager::new(&s.root, &state.catalog)
        .publish(
            FileId(3),
            DestinationRoot::Downloads,
            "other.jpg",
            &b"another picture"[..],
        )
        .unwrap();
    state.attach_thumbnail_decoder(Arc::new(Picture(state.auth.clone())));
    let mut headers = HeaderMap::new();
    headers.insert(header::HOST, "127.0.0.1:1".parse().unwrap());
    headers.insert(header::ORIGIN, "http://127.0.0.1:1".parse().unwrap());
    let session = state.auth.bootstrap_windows(&headers, "test").unwrap();
    headers.insert(
        header::COOKIE,
        format!("{}={}", state.auth.cookie_name(), session.token)
            .parse()
            .unwrap(),
    );
    headers.insert("x-csrf-token", session.csrf_token.parse().unwrap());
    let thumbnail = |file, query| {
        media_thumbnail_handler(
            State(state.clone()),
            Path(file),
            headers.clone(),
            Query(serde_json::from_value(query).unwrap()),
        )
    };
    let request = |query| thumbnail(2, query);
    let media = &state.media_coordinator;
    assert_eq!(media.cache_stats().thumbnail_budget_bytes, 32 * 1024 * 1024);
    let response = request(json!({})).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["x-media-duration-ms"], "754000");
    for stored in [false, true] {
        let response = request(json!({"stored":stored,"include_duration":false})).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(!response.headers().contains_key("x-media-duration-ms"));
    }
    assert_eq!(media.thumbnail_metrics().duration_lookups, 1);
    assert!(!state.auth.is_file_blocked(id));
    assert_eq!(
        block_file_handler(State(state.clone()), Path(2), headers.clone())
            .await
            .status(),
        StatusCode::OK
    );
    for stored in [false, true] {
        assert_eq!(
            request(json!({"stored":stored})).await.status(),
            StatusCode::FORBIDDEN
        );
    }
    assert_eq!(media.thumbnail_metrics().cache_entries, 0);
    assert_eq!(media.cache_stats().thumbnail_disk_entries, 0);

    assert_eq!(thumbnail(3, json!({})).await.status(), StatusCode::OK);
    assert_eq!(
        thumbnail(3, json!({"edge":16})).await.status(),
        StatusCode::FORBIDDEN
    );
    for stored in [false, true] {
        assert_eq!(
            thumbnail(3, json!({"stored":stored})).await.status(),
            StatusCode::FORBIDDEN
        );
    }
}
