//! Streamed, resumable downloads and ranged reads (F-001, MRC-005 to MRC-009).

mod support;

use bindiggity_contracts::{ContractError, FileId, ProviderEndpointId};
use bindiggity_engine::accounts::{ProviderAccounts, UsagePolicyInput};
use bindiggity_engine::catalog::{ProviderEndpointInput, SqliteCatalog};
use bindiggity_engine::downloads::{
    DownloadControl, already_downloaded, download_and_publish, download_and_publish_cancellable,
};
use bindiggity_engine::media::MediaCoordinator;
use bindiggity_engine::nntp::NetworkGovernor;
use bindiggity_engine::retrieval::{retrieve_to_stage, retrieve_verified_file};
use bindiggity_engine::storage::{DestinationRoot, FilesystemIntentManager, PrivateRootManager};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use support::{Posted, Server, Synthetic, register, register_synthetic, temp_root};

const PART: usize = 64 * 1024;

struct Fixture {
    root: Arc<PrivateRootManager>,
    catalog: Arc<SqliteCatalog>,
    dir: PathBuf,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let dir = temp_root(label);
        let root = PrivateRootManager::open(&dir).unwrap();
        let catalog = SqliteCatalog::open(&dir.join("catalog")).unwrap();
        Self {
            root: Arc::new(root),
            catalog: Arc::new(catalog),
            dir,
        }
    }
    fn inflight(&self) -> usize {
        std::fs::read_dir(self.dir.join("downloads/.inflight")).map_or(0, Iterator::count)
    }
    fn count(&self, sql: &str) -> i64 {
        support::open_db(&self.dir)
            .query_row(sql, [], |r| r.get(0))
            .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn serve(file: &Arc<Synthetic>, absent: impl IntoIterator<Item = usize>) -> Arc<support::BodyFn> {
    let (file, absent) = (file.clone(), absent.into_iter().collect::<HashSet<_>>());
    Arc::new(move |id| {
        let i = file.index(id).filter(|i| !absent.contains(i))?;
        Some(file.body(i))
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn parallel_download_falls_back_per_article_and_leaves_no_staging() {
    let fx = Fixture::new("dl_parallel");
    let file = Synthetic::new("movie.bin", 200 * PART as u64 + 777, PART);
    let id = register_synthetic(&fx.dir, 1, &file);
    // The first provider lacks every seventh part and has a damaged copy of part 5.
    let broken = {
        let (file, base) = (file.clone(), serve(&file, (0..201).step_by(7)));
        Arc::new(move |id: &str| {
            let mut body = base(id)?;
            if file.index(id) == Some(5) {
                let at = body.len() / 2;
                body[at] = if body[at] == b'a' { b'b' } else { b'a' };
            }
            Some(body)
        })
    };
    let primary = Server::start(Duration::from_millis(1), broken).await;
    let fill = Server::start(Duration::ZERO, serve(&file, [])).await;
    let (a, b) = (primary.pool(1, 8), fill.pool(2, 2));
    let out = download_and_publish(
        &fx.root,
        &fx.catalog,
        &[&a, &b],
        id,
        DestinationRoot::Downloads,
        "movie.bin",
    )
    .await
    .unwrap();
    assert_eq!(out.byte_size, file.size);
    let path = fx.dir.join("downloads/movie.bin");
    file.assert_file(&path);
    assert_eq!(
        blake3::hash(&std::fs::read(&path).unwrap())
            .to_hex()
            .to_string(),
        out.blake3_hex
    );
    assert_eq!(fx.inflight(), 0);
    assert_eq!(fx.count("SELECT count(*) FROM download_partials"), 0);
    assert!(primary.stats.connections.load(Ordering::SeqCst) > 1);
    let expected: HashSet<String> = (0..201).step_by(7).chain([5]).map(|i| file.id(i)).collect();
    assert_eq!(
        fill.requested(),
        expected,
        "fill serves only what is needed"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_destination_is_checked_before_anything_is_fetched() {
    let fx = Fixture::new("dl_again");
    let file = Synthetic::new("song.mp3", 5 * PART as u64, PART);
    let id = register_synthetic(&fx.dir, 1, &file);
    let server = Server::start(Duration::ZERO, serve(&file, [])).await;
    let pool = server.pool(1, 4);
    let pools = [&pool];
    let download = |name| {
        download_and_publish(
            &fx.root,
            &fx.catalog,
            &pools,
            id,
            DestinationRoot::Downloads,
            name,
        )
    };
    let there = || already_downloaded(&fx.root, &fx.catalog, id, "downloads/song.mp3").unwrap();
    assert!(!there());
    let first = download("song.mp3").await.unwrap();
    assert!(first.op_id.is_some() && there());
    let fetched = server.stats.bodies.load(Ordering::SeqCst);

    let again = download("song.mp3").await.unwrap();
    assert_eq!((again.op_id, &again.blake3_hex), (None, &first.blake3_hex));

    // Written again with the same content: only the full check can tell.
    let path = fx.dir.join("downloads/song.mp3");
    let later = std::time::SystemTime::now() + Duration::from_secs(60);
    let touch = || {
        let copy = std::fs::File::options().write(true).open(&path).unwrap();
        copy.set_modified(later).unwrap();
    };
    touch();
    assert!(!there());
    assert_eq!(download("song.mp3").await.unwrap().op_id, None);

    // Changed by the user, or somebody else's file: kept, and nothing is fetched for it.
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[0] ^= 1;
    std::fs::write(&path, &bytes).unwrap();
    touch();
    std::fs::write(fx.dir.join("downloads/other.mp3"), b"mine").unwrap();
    for name in ["song.mp3", "other.mp3"] {
        let err = download(name).await.unwrap_err();
        assert!(
            matches!(err, ContractError::ExternalFileConflict(_)),
            "{err}"
        );
    }
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    assert_eq!(server.stats.bodies.load(Ordering::SeqCst), fetched);
    assert_eq!(fx.inflight(), 0);

    // Deleted outside the app: fetched again.
    std::fs::remove_file(&path).unwrap();
    assert!(!there());
    assert!(download("song.mp3").await.unwrap().op_id.is_some());
    file.assert_file(&path);
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_parts_are_kept_and_only_they_are_fetched_after_a_restart() {
    let mut fx = Fixture::new("dl_resume");
    let file = Synthetic::new("set.rar", 60 * PART as u64, PART);
    let id = register_synthetic(&fx.dir, 1, &file);
    let first = Server::start(Duration::ZERO, serve(&file, [3, 40])).await;
    let err = download_and_publish(
        &fx.root,
        &fx.catalog,
        &[&first.pool(1, 4)],
        id,
        DestinationRoot::Downloads,
        "set.rar",
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(
        err.contains("SourceAbsent") && err.contains("2 missing"),
        "{err}"
    );
    assert!(!fx.dir.join("downloads/set.rar").exists());
    assert_eq!(fx.inflight(), 1);

    // Restart: reopen the root and catalog, and run startup reconciliation.
    let dir = std::mem::take(&mut fx.dir);
    drop(fx);
    let fx = Fixture {
        root: Arc::new(PrivateRootManager::open(&dir).unwrap()),
        catalog: Arc::new(SqliteCatalog::open(&dir.join("catalog")).unwrap()),
        dir,
    };
    let intents = FilesystemIntentManager::new(&fx.root, &fx.catalog);
    assert_eq!(intents.reconcile_intents().unwrap().abandoned, 0);
    assert_eq!(fx.inflight(), 1);

    let second = Server::start(Duration::ZERO, serve(&file, [])).await;
    download_and_publish(
        &fx.root,
        &fx.catalog,
        &[&second.pool(1, 4)],
        id,
        DestinationRoot::Downloads,
        "renamed/../set.rar".rsplit('/').next().unwrap(),
    )
    .await
    .unwrap();
    file.assert_file(&fx.dir.join("downloads/set.rar"));
    assert_eq!(second.requested(), [file.id(3), file.id(40)].into());
    assert_eq!(fx.inflight(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn bytes_damaged_on_disk_between_attempts_are_fetched_again() {
    let fx = Fixture::new("dl_damage");
    let file = Synthetic::new("a.bin", 20 * PART as u64, PART);
    let id = register_synthetic(&fx.dir, 1, &file);
    let partial = Server::start(Duration::ZERO, serve(&file, [19])).await;
    download_and_publish(
        &fx.root,
        &fx.catalog,
        &[&partial.pool(1, 2)],
        id,
        DestinationRoot::Downloads,
        "a.bin",
    )
    .await
    .unwrap_err();
    let staged = std::fs::read_dir(fx.dir.join("downloads/.inflight"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    {
        use std::io::{Seek, SeekFrom, Write};
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .open(&staged)
            .unwrap();
        f.seek(SeekFrom::Start(7 * PART as u64 + 100)).unwrap();
        f.write_all(b"bit rot").unwrap();
    }
    let full = Server::start(Duration::ZERO, serve(&file, [])).await;
    download_and_publish(
        &fx.root,
        &fx.catalog,
        &[&full.pool(1, 2)],
        id,
        DestinationRoot::Downloads,
        "a.bin",
    )
    .await
    .unwrap();
    file.assert_file(&fx.dir.join("downloads/a.bin"));
    assert_eq!(full.requested(), [file.id(7), file.id(19)].into());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_download_keeps_its_parts_and_reports_bytes() {
    let fx = Fixture::new("dl_cancel");
    let file = Synthetic::new("b.bin", 300 * PART as u64, PART);
    let id = register_synthetic(&fx.dir, 1, &file);
    let server = Server::start(Duration::from_millis(3), serve(&file, [])).await;
    let pool = server.pool(1, 4);
    let cancel = AtomicBool::new(false);
    let seen = Mutex::new(Vec::new());
    let err = download_and_publish_cancellable(
        &fx.root,
        &fx.catalog,
        &[&pool],
        id,
        DestinationRoot::Downloads,
        "b.bin",
        DownloadControl {
            cancel: &cancel,
            report: &mut |p| {
                seen.lock().unwrap().push(p);
                if p.bytes_done > 40 * PART as u64 {
                    cancel.store(true, Ordering::Release);
                }
            },
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(&err, ContractError::Persistence(m) if m.contains("cancelled")));
    let seen = seen.into_inner().unwrap();
    assert!(seen.windows(2).all(|w| w[0].bytes_done <= w[1].bytes_done));
    assert_eq!(seen.last().unwrap().bytes_total, Some(file.size));
    let kept = fx.count("SELECT count(*) FROM download_partial_extents");
    assert!(kept >= 40, "{kept} parts kept");

    server.stats.requests.lock().unwrap().clear();
    download_and_publish(
        &fx.root,
        &fx.catalog,
        &[&pool],
        id,
        DestinationRoot::Downloads,
        "b.bin",
    )
    .await
    .unwrap();
    file.assert_file(&fx.dir.join("downloads/b.bin"));
    assert_eq!(server.requested().len() as i64, 300 - kept);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_running_download_asks_for_and_uses_a_higher_connection_limit() {
    let fx = Fixture::new("dl_grow");
    let file = Synthetic::new("g.bin", 400 * PART as u64, PART);
    let id = register_synthetic(&fx.dir, 1, &file);
    let server = Server::start(Duration::from_millis(5), serve(&file, [])).await;
    let pool = server.pool(1, 8);
    pool.set_active_limit(2);
    let cancel = AtomicBool::new(false);
    let (mut before, mut after) = (0, 0);
    download_and_publish_cancellable(
        &fx.root,
        &fx.catalog,
        &[&pool],
        id,
        DestinationRoot::Downloads,
        "g.bin",
        DownloadControl {
            cancel: &cancel,
            report: &mut |p| {
                let load = pool.load();
                if p.parts_done < 60 {
                    before = before.max(load.active);
                } else if load.active_limit == 2 {
                    assert!(load.shortages > 0, "it never said that it needs more");
                    pool.set_active_limit(6);
                } else {
                    after = after.max(load.active);
                }
            },
        },
    )
    .await
    .unwrap();
    assert!(before <= 2, "{before} connections under a limit of 2");
    assert!(after > 2, "the raised limit was not used");
    file.assert_file(&fx.dir.join("downloads/g.bin"));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_outage_stops_early_as_transient_and_discard_frees_the_space() {
    let fx = Fixture::new("dl_outage");
    let file = Synthetic::new("c.bin", 400 * PART as u64, PART);
    let id = register_synthetic(&fx.dir, 1, &file);
    let server = Server::start(Duration::ZERO, serve(&file, [])).await;
    server.stats.drop_after.store(50, Ordering::SeqCst);
    let err = download_and_publish(
        &fx.root,
        &fx.catalog,
        &[&server.pool(1, 4)],
        id,
        DestinationRoot::Downloads,
        "c.bin",
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(err.contains("TransientRemote"), "{err}");
    assert!(
        server.requested().len() < 200,
        "stops instead of asking for all"
    );
    assert_eq!(fx.inflight(), 1);
    let intents = FilesystemIntentManager::new(&fx.root, &fx.catalog);
    assert_eq!(intents.discard_partials(id).unwrap(), 1);
    assert_eq!(fx.inflight(), 0);

    // Kept parts do not stop the user from deleting the file, and are swept after it.
    server.stats.drop_after.store(80, Ordering::SeqCst);
    let pool = server.pool(1, 4);
    let retry = download_and_publish(
        &fx.root,
        &fx.catalog,
        &[&pool],
        id,
        DestinationRoot::Downloads,
        "c.bin",
    )
    .await;
    assert!(retry.is_err());
    assert_eq!(fx.inflight(), 1);
    support::open_db(&fx.dir)
        .execute("DELETE FROM filesystem_operations", [])
        .unwrap();
    assert_eq!(fx.count("SELECT count(*) FROM download_partials"), 0);
    assert_eq!(intents.sweep_orphaned_stages().unwrap(), 1);
    assert_eq!(fx.inflight(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn contradicting_overlap_and_wrong_size_never_publish() {
    let yenc = |begin: usize, data: &[u8], size: usize| {
        let mut b = format!(
            "=ybegin part=1 total=2 line=128 size={size} name=x\r\n=ypart begin={} end={}\r\n",
            begin + 1,
            begin + data.len()
        )
        .into_bytes();
        b.extend(data.iter().map(|c| c.wrapping_add(42)));
        b.extend_from_slice(
            format!(
                "\r\n=yend size={} part=1 pcrc32={:08x}\r\n",
                data.len(),
                crc32fast::hash(data)
            )
            .as_bytes(),
        );
        b
    };
    for (label, second, wanted) in [
        ("agree", yenc(4, b"efghij", 10), None),
        ("contradict", yenc(4, b"eXghij", 10), Some("contradict")),
        ("size", yenc(6, b"ghij", 11), Some("1 damaged")),
    ] {
        let fx = Fixture::new(label);
        let id = register(&fx.dir, 1, "x", &[("<1@x>".into(), 6), ("<2@x>".into(), 6)]);
        let first = yenc(0, b"abcdef", 10);
        let server = Server::start(
            Duration::ZERO,
            Arc::new(move |id| {
                Some(if id == "<1@x>" {
                    first.clone()
                } else {
                    second.clone()
                })
            }),
        )
        .await;
        let result = download_and_publish(
            &fx.root,
            &fx.catalog,
            &[&server.pool(1, 2)],
            id,
            DestinationRoot::Downloads,
            "x",
        )
        .await;
        let path = fx.dir.join("downloads/x");
        match wanted {
            None => {
                result.unwrap();
                assert_eq!(std::fs::read(path).unwrap(), b"abcdefghij");
            }
            Some(text) => {
                let err = result.unwrap_err().to_string();
                assert!(err.contains(text), "{label}: {err}");
                assert!(!path.exists());
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn legacy_uuencode_and_mime_posts_download() {
    let fx = Fixture::new("dl_legacy");
    let line = |data: &[u8]| {
        let mut out = vec![32 + data.len() as u8];
        for g in data.chunks(3) {
            let b = [g[0], *g.get(1).unwrap_or(&0), *g.get(2).unwrap_or(&0)];
            for v in [
                b[0] >> 2,
                (b[0] & 3) << 4 | b[1] >> 4,
                (b[1] & 15) << 2 | b[2] >> 6,
                b[2] & 63,
            ] {
                out.push(if v == 0 { b'`' } else { 32 + v });
            }
        }
        out.extend_from_slice(b"\r\n");
        out
    };
    let data: Vec<u8> = (0..45 * 40 + 7u32).map(|i| (i * 31 % 251) as u8).collect();
    let lines: Vec<Vec<u8>> = data.chunks(45).map(line).collect();
    let mut parts = [b"begin 644 old.jpg\r\n".to_vec(), Vec::new(), Vec::new()];
    for (i, l) in lines.iter().enumerate() {
        let part = &mut parts[(i / 15).min(2)];
        if l[0] == b'.' {
            part.push(b'.');
        }
        part.extend_from_slice(l);
    }
    parts[2].extend_from_slice(b"`\r\nend\r\n");
    let missing_end = AtomicBool::new(true);
    let flag = Arc::new(missing_end);
    let server = {
        let flag = flag.clone();
        Server::start(
            Duration::ZERO,
            Arc::new(move |id| match id {
                "<u1@x>" => Some(parts[0].clone()),
                "<u2@x>" => Some(parts[1].clone()),
                "<u3@x>" if !flag.load(Ordering::SeqCst) => Some(parts[2].clone()),
                "<m@x>" => Some(
                    b"From: a@b.test\r\nSubject: s\r\nMIME-Version: 1.0\r\nContent-Type: application/octet-stream; name=\"data.bin\"\r\nContent-Transfer-Encoding: base64\r\n\r\nAQIDBA==\r\n"
                        .to_vec(),
                ),
                _ => None,
            }),
        )
        .await
    };
    let pool = server.pool(1, 4);
    let uu = register(
        &fx.dir,
        1,
        "old.jpg",
        &[
            ("<u1@x>".into(), 900),
            ("<u2@x>".into(), 900),
            ("<u3@x>".into(), 900),
        ],
    );
    let get = async |id, name| {
        download_and_publish(
            &fx.root,
            &fx.catalog,
            &[&pool],
            id,
            DestinationRoot::Downloads,
            name,
        )
        .await
    };
    // Without its last part the file must not be mistaken for a shorter complete one.
    assert!(get(uu, "old.jpg").await.is_err());
    assert!(get(uu, "old.jpg").await.is_err());
    let missing = |err: String| assert!(err.contains("SourceAbsent"), "{err}");
    flag.store(false, Ordering::SeqCst);
    get(uu, "old.jpg").await.unwrap();
    assert_eq!(
        std::fs::read(fx.dir.join("downloads/old.jpg")).unwrap(),
        data
    );

    let mime = register(&fx.dir, 2, "data.bin", &[("<m@x>".into(), 200)]);
    get(mime, "data.bin").await.unwrap();
    assert_eq!(
        std::fs::read(fx.dir.join("downloads/data.bin")).unwrap(),
        [1, 2, 3, 4]
    );

    // A root without the finished copies, so that this reads from the provider.
    let empty = Fixture::new("dl_legacy_empty");
    let media = MediaCoordinator::new(fx.catalog.clone(), 1 << 20, 1 << 20);
    media.attach_storage_and_pools(empty.root.clone(), vec![Arc::new(pool.clone())]);
    assert_eq!(*media.get_or_retrieve(uu).await.unwrap(), data);

    // Nor may a gap in the posts be joined, or a missing part be called damage.
    media.purge_all();
    let elsewhere = register(&fx.dir, 3, "spare", &[]);
    let catalog = support::open_db(&fx.dir);
    let move_part = |part: i64, to: FileId| {
        let sql = "UPDATE file_segments SET file_id=?1 WHERE part_number=?2 AND file_id<>?1";
        assert_eq!(catalog.execute(sql, [to.get(), part]).unwrap(), 1);
    };
    // The other post has a first part too.
    catalog
        .execute("DELETE FROM file_segments WHERE file_id=?1", [mime.get()])
        .unwrap();
    for part in 1..=3 {
        move_part(part, elsewhere);
        missing(get(uu, "gap.jpg").await.unwrap_err().to_string());
        missing(media.get_or_retrieve(uu).await.unwrap_err().to_string());
        move_part(part, uu);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn ranged_reads_of_a_huge_file_fetch_only_the_articles_they_touch() {
    let fx = Fixture::new("dl_reader");
    // 8 GiB, which could neither be held nor downloaded within this test.
    let part = 1024 * 1024;
    let file = Synthetic::new("huge.mkv", 8 * 1024 * 1024 * 1024 + 5, part);
    let id = register_synthetic(&fx.dir, 1, &file);
    let server = Server::start(Duration::ZERO, serve(&file, [])).await;
    let media = MediaCoordinator::new(fx.catalog.clone(), 16 * 1024 * 1024, 1 << 20);
    media.attach_storage_and_pools(fx.root.clone(), vec![Arc::new(server.pool(1, 4))]);
    let reader = media.open_reader(id).await.unwrap();
    assert!(reader.is_remote());
    assert_eq!(reader.len(), file.size);
    let at = 5000 * part as u64 + (part as u64 - 10);
    let tail = reader.read_at(at, 100).await.unwrap();
    assert_eq!(tail[..], file.data(5000)[part - 10..]);
    let next = reader.read_at(at + 10, 16).await.unwrap();
    assert_eq!(&next[..], b"0000000000005001");
    let end = reader.read_at(file.size - 5, 100).await.unwrap();
    assert_eq!(end[..], b"0000000000008192"[..5]);
    assert!(reader.read_at(file.size, 10).await.unwrap().is_empty());
    assert!(server.requested().len() < 20);

    fx.catalog.record_personal_block(id).unwrap();
    assert!(matches!(
        reader.read_at(100 * part as u64, 10).await,
        Err(ContractError::Unauthorized(_))
    ));
    assert!(media.open_reader(id).await.is_err());
}

/// Two configured accounts, of which the first may transfer `allowance` bytes.
fn accounts(fx: &Fixture, governor: &NetworkGovernor, allowance: u64) -> [ProviderEndpointId; 2] {
    let ids = ["primary", "fill"].map(|role| {
        let input = ProviderEndpointInput {
            name: role.into(),
            host: format!("{role}.example"),
            port: 563,
            tls_mode: "implicit_tls".into(),
            role: role.into(),
            max_connections: 8,
        };
        let saved = fx.catalog.upsert_provider_endpoint(None, &input).unwrap();
        saved.endpoint_id
    });
    set_allowance(fx, governor, ids[0], Some(allowance));
    ids
}

fn set_allowance(
    fx: &Fixture,
    governor: &NetworkGovernor,
    id: ProviderEndpointId,
    allowance_bytes: Option<u64>,
) {
    let accounts = ProviderAccounts {
        catalog: &fx.catalog,
        governor,
    };
    accounts.save().unwrap();
    let policy = UsagePolicyInput {
        allowance_bytes,
        reset_at_utc: None,
        reset_timezone: None,
        allow_optional: false,
        reported_remaining_bytes: None,
    };
    accounts.set_policy(id, &policy, 1).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn pipelined_parts_stop_at_the_allowance_and_continue_elsewhere_or_later() {
    const ALLOWANCE: u64 = 6 * 1024 * 1024;
    let fx = Fixture::new("dl_allowance");
    let file = Synthetic::new("a.bin", 200 * PART as u64, PART);
    let id = register_synthetic(&fx.dir, 1, &file);
    let governor = Arc::new(NetworkGovernor::default());
    let [first, second] = accounts(&fx, &governor, ALLOWANCE);
    let server = Server::start(Duration::ZERO, serve(&file, [])).await;
    let pool = server.pool(first.get(), 4);
    pool.attach_governor(governor.clone());
    let get = |pools: Vec<bindiggity_engine::nntp::Pool>, name: &'static str| {
        let fx = &fx;
        async move {
            let refs: Vec<_> = pools.iter().collect();
            let to = DestinationRoot::Downloads;
            download_and_publish(&fx.root, &fx.catalog, &refs, id, to, name).await
        }
    };

    let err = get(vec![pool.clone()], "a.bin").await.unwrap_err();
    let err = err.to_string();
    assert!(
        err.contains("allowance") && err.contains("UserOrConfigAction"),
        "{err}"
    );
    let used = pool.meter().observed();
    assert!(used > 0 && used <= ALLOWANCE, "{used}");
    assert_eq!(pool.meter().reserved(), 0);
    let kept = server.requested();
    assert!(!kept.is_empty() && kept.len() < 100, "{}", kept.len());
    assert_eq!(fx.inflight(), 1, "the finished parts stay");

    let other = Server::start(Duration::ZERO, serve(&file, [])).await;
    let fill = other.pool(second.get(), 4);
    fill.attach_governor(governor.clone());
    get(vec![pool.clone(), fill], "a.bin").await.unwrap();
    file.assert_file(&fx.dir.join("downloads/a.bin"));
    assert!(pool.meter().observed() <= ALLOWANCE);
    assert!(
        other.requested().is_disjoint(&kept),
        "nothing is paid twice"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn pipelined_parts_obey_the_bandwidth_cap() {
    let fx = Fixture::new("dl_bandwidth");
    let file = Synthetic::new("a.bin", 48 * PART as u64, PART);
    let id = register_synthetic(&fx.dir, 1, &file);
    let governor = Arc::new(NetworkGovernor::default());
    governor.set_bandwidth(Some(2 * 1024 * 1024));
    let server = Server::start(Duration::ZERO, serve(&file, [])).await;
    let pool = server.pool(1, 4);
    pool.attach_governor(governor);
    let started = std::time::Instant::now();
    download_and_publish(
        &fx.root,
        &fx.catalog,
        &[&pool],
        id,
        DestinationRoot::Downloads,
        "a.bin",
    )
    .await
    .unwrap();
    // 3 MiB at 2 MiB/s. The last reads of each connection are charged to later ones.
    let took = started.elapsed();
    assert!(took >= Duration::from_millis(1200), "{took:?}");
    file.assert_file(&fx.dir.join("downloads/a.bin"));
}

/// Other downloads can fill the drive while one is interrupted.
#[tokio::test]
async fn a_resumed_download_needs_room_for_what_is_left() {
    let fx = Fixture::new("resume_space");
    let posted = Posted::new("a.bin", vec![7; 2_500], 1000);
    let id = posted.register(&fx.dir, 1);
    let asked = Arc::new(AtomicBool::new(false));
    let seen = asked.clone();
    let server = Server::start(
        Duration::ZERO,
        Arc::new(move |_| {
            seen.store(true, Ordering::Release);
            None
        }),
    )
    .await;
    let pool = server.pool(1, 2);
    let intents = FilesystemIntentManager::new(&fx.root, &fx.catalog);
    let mut stage = intents
        .open_stage(id, DestinationRoot::Downloads, "a.bin")
        .unwrap();
    stage.declare(1 << 60, None);
    let cancel = AtomicBool::new(false);
    let err = retrieve_to_stage(
        &fx.root,
        &fx.catalog,
        &[&pool],
        id,
        &mut stage,
        &cancel,
        &mut |_| {},
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(err.contains("not enough free disk space"), "{err}");
    assert!(!asked.load(Ordering::Acquire), "nothing is fetched first");
}

/// Real posts name the checksum of the whole file in the last part only, and some posting
/// programs flip all its bits or drop its leading zeros.
#[tokio::test]
async fn whole_file_checksum_variants_are_accepted_and_wrong_ones_refused() {
    let data: Vec<u8> = (0..2_500u32).map(|i| (i * 7 + i / 256) as u8).collect();
    let real = crc32fast::hash(&data);
    for (label, declared, accepted) in [
        ("crc_plain", real, true),
        ("crc_flipped", !real, true),
        ("crc_wrong", real ^ 1, false),
        ("crc_flipped_wrong", !real ^ 1, false),
    ] {
        let fx = Fixture::new(label);
        let posted = Posted::new("photo.jpg", data.clone(), 1000);
        let id = posted.register(&fx.dir, 1);
        let mut articles = posted.articles();
        let (_, last) = articles.last_mut().unwrap();
        last.truncate(last.len() - 2);
        last.extend_from_slice(format!(" crc32={declared:x}\r\n").as_bytes());
        let server = Server::start(
            Duration::ZERO,
            Arc::new(move |id| articles.iter().find(|(i, _)| i == id).map(|a| a.1.clone())),
        )
        .await;
        let pool = server.pool(1, 2);
        let preview = retrieve_verified_file(&fx.catalog, &[&pool], id).await;
        let download = download_and_publish(
            &fx.root,
            &fx.catalog,
            &[&pool],
            id,
            DestinationRoot::Downloads,
            "photo.jpg",
        )
        .await;
        let path = fx.dir.join("downloads/photo.jpg");
        if accepted {
            assert_eq!(preview.unwrap().bytes, data, "{label}");
            download.unwrap();
            assert_eq!(std::fs::read(path).unwrap(), data, "{label}");
        } else {
            let err = preview.unwrap_err().to_string();
            assert!(err.contains("IntegrityOrSecurity"), "{label}: {err}");
            let err = download.unwrap_err().to_string();
            assert!(
                err.contains("checksum the poster declared"),
                "{label}: {err}"
            );
            assert!(!path.exists());
        }
    }
}

/// A post with a text, a video and a picture, built like the real ones.
#[tokio::test]
async fn a_post_with_two_attachments_yields_the_one_that_is_named() {
    // "AAEC" repeated is 0, 1, 2 repeated, and "/9j/" repeated is ff d8 ff repeated.
    let attachment = |kind: &str, name: &str, base64: &str| {
        let line = base64.repeat(15);
        format!(
            "--b\r\nContent-Type: {kind}; name=\"{name}\"\r\nContent-Transfer-Encoding: base64\r\n\
             Content-Disposition: attachment; filename=\"{name}\"\r\n\r\n{line}\r\n{line}\r\n"
        )
    };
    let mut post =
        b"Subject: x\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b\"\r\n\r\n\
        --b\r\nContent-Type: text/plain; charset=\"us-ascii\"\r\n\r\nJ\xf6rg\r\n"
            .to_vec();
    for part in [
        attachment("application/octet-stream", "trip.mp4", "AAEC"),
        attachment("image/jpeg", "trip.jpg", "/9j/"),
    ] {
        post.extend_from_slice(part.as_bytes());
    }
    post.extend_from_slice(b"--b--\r\n");
    let server = Server::start(Duration::ZERO, Arc::new(move |_| Some(post.clone()))).await;
    let pool = server.pool(1, 2);
    for (name, wanted) in [
        ("trip.mp4", Some([0u8, 1, 2].repeat(30))),
        ("trip.jpg", Some([0xffu8, 0xd8, 0xff].repeat(30))),
        ("trip.avi", None),
    ] {
        let fx = Fixture::new("attachments");
        let id = register(&fx.dir, 1, name, &[("<1@x>".into(), 400)]);
        let preview = retrieve_verified_file(&fx.catalog, &[&pool], id).await;
        let download = download_and_publish(
            &fx.root,
            &fx.catalog,
            &[&pool],
            id,
            DestinationRoot::Downloads,
            name,
        )
        .await;
        match wanted {
            Some(data) => {
                assert_eq!(preview.unwrap().bytes, data, "{name}");
                download.unwrap();
                let saved = std::fs::read(fx.dir.join("downloads").join(name)).unwrap();
                assert_eq!(saved, data, "{name}");
            }
            None => {
                for err in [
                    preview.unwrap_err().to_string(),
                    download.unwrap_err().to_string(),
                ] {
                    assert!(err.contains("several files"), "{err}");
                }
            }
        }
    }
}
