use super::*;
use crate::catalog::CrawlCandidate;
use crate::catalog::test_support::{count, seed_epoch, unique_temp_dir};
use crate::jobs::crawl::classify_subject;
use crate::nntp::Endpoint;
use bindiggity_contracts::{EpochId, ProviderEndpointId};
use bindiggity_nntp_sim::{SimArticle, SimConfig, SimGroup, SimHandle, SimServer};
use std::collections::BTreeMap;

struct Post {
    subject: String,
    /// `None` for a post that the provider no longer has.
    body: Option<Vec<String>>,
    bytes: usize,
}

/// One article with a whole file, or with the piece of a larger one that begins at `offset`.
fn yenc(name: &str, data: &[u8], offset: usize, file_bytes: usize) -> Vec<String> {
    let crc = crc32fast::hash(data);
    let mut lines = vec![format!(
        "=ybegin part={} total=2 line=128 size={file_bytes} name={name}",
        1 + usize::from(offset > 0)
    )];
    lines.push(format!(
        "=ypart begin={} end={}",
        offset + 1,
        offset + data.len()
    ));
    for line in data.chunks(128) {
        // The simulator takes text, so only small bytes can be used.
        lines.push(String::from_utf8(crate::reconstruction::encode_line(line)).unwrap());
    }
    lines.push(format!("=yend size={} pcrc32={crc:08x}", data.len()));
    lines
}

fn uuencoded(name: &str, data: &[u8]) -> Vec<String> {
    let char_of = |bits: u8| {
        if bits == 0 {
            '`'
        } else {
            char::from(bits + 32)
        }
    };
    let mut lines = vec![format!("begin 644 {name}")];
    for line in data.chunks(45) {
        let mut text = char_of(line.len() as u8).to_string();
        for three in line.chunks(3) {
            let at = |i: usize| three.get(i).copied().unwrap_or(0);
            text.push(char_of(at(0) >> 2));
            text.push(char_of((at(0) & 3) << 4 | at(1) >> 4));
            text.push(char_of((at(1) & 15) << 2 | at(2) >> 6));
            text.push(char_of(at(2) & 63));
        }
        lines.push(text);
    }
    lines.extend(["`".to_owned(), "end".to_owned()]);
    lines
}

fn nzb(title: &str) -> String {
    format!(
        "<?xml version=\"1.0\"?>\n<nzb xmlns=\"http://www.newzbin.com/DTD/2003/nzb\">\n\
         <head><meta type=\"title\">{title}</meta></head>\n\
         <file poster=\"p\" date=\"1700000000\" subject=\"&quot;a.rar&quot; yEnc (1/1)\">\n\
         <groups><group>alt.binaries.test</group></groups>\n\
         <segments><segment bytes=\"100\" number=\"1\">a@b</segment></segments></file>\n</nzb>\n"
    )
}

struct Fixture {
    checker: Arc<ContentChecker>,
    catalog: Arc<SqliteCatalog>,
    media: Arc<MediaCoordinator>,
    pool: Arc<Pool>,
    dir: std::path::PathBuf,
    sim: Option<SimHandle>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

async fn fixture(posts: Vec<Post>, connections: usize) -> Fixture {
    let dir = unique_temp_dir("content_checker");
    let catalog = Arc::new(SqliteCatalog::open(&dir).unwrap());
    seed_epoch(&catalog);
    let mut articles = BTreeMap::new();
    let mut rows = Vec::new();
    for (number, post) in (1u64..).zip(posts) {
        let message_id = format!("<{number}@example.test>");
        if let Some(raw_body_lines) = post.body {
            articles.insert(
                number,
                SimArticle {
                    article_number: number,
                    message_id: message_id.clone(),
                    subject: post.subject.clone(),
                    from: "poster".into(),
                    date: String::new(),
                    declared_bytes: post.bytes as u64,
                    raw_body_lines,
                },
            );
        }
        let parsed = classify_subject(post.subject.as_bytes(), Some(post.bytes as u64));
        rows.push(CrawlCandidate {
            message_id: Some(message_id),
            raw_subject: post.subject,
            base_subject: parsed.base_subject,
            sender: Some("poster".into()),
            post_date_utc: None,
            declared_bytes: Some(post.bytes as i64),
            article_number: number as i64,
            observed_at_utc: 1,
            filename: parsed.filename,
            content_type: parsed.content_type,
            part_number: i64::from(parsed.part_number),
            total_parts: parsed.total_parts,
            range_start: 0,
            range_end: post.bytes as i64,
        });
    }
    let last = rows.len() as u64;
    catalog
        .ingest_crawl_batch(EpochId(1), 1, last, "processed", &rows)
        .unwrap();
    let group = SimGroup {
        name: "alt.binaries.test".into(),
        articles,
    };
    let sim = SimServer::start(SimConfig {
        groups: [(group.name.clone(), group)].into(),
        ..Default::default()
    })
    .await
    .unwrap();
    let mut roots = rustls::RootCertStore::empty();
    roots
        .add(rustls_pki_types::CertificateDer::from(sim.cert_der.clone()))
        .unwrap();
    let endpoint = Endpoint {
        id: ProviderEndpointId(1),
        host: "127.0.0.1".into(),
        port: sim.addr.port(),
        server_name: "localhost".into(),
        roots,
        credentials: None,
        compress: false,
    };
    let pool = Arc::new(Pool::new(endpoint, connections.try_into().unwrap()).unwrap());
    let media = MediaCoordinator::new(catalog.clone(), 10_000_000, 8);
    media.replace_pools(vec![pool.clone()]);
    Fixture {
        checker: Arc::new(ContentChecker::new(catalog.clone(), media.clone())),
        catalog,
        media,
        pool,
        dir,
        sim: Some(sim),
    }
}

fn random(number: u8) -> String {
    blake3::hash(&[number]).to_hex()[..32].to_owned()
}

fn posts() -> Vec<Post> {
    let lines = |text: String| text.lines().map(str::to_owned).collect::<Vec<_>>();
    let file = nzb("Trip to Oslo");
    let piece = [5; 300];
    vec![
        Post {
            subject: random(1),
            body: Some(uuencoded(&random(1), file.as_bytes())),
            bytes: 5_000,
        },
        Post {
            subject: random(2),
            body: Some(lines(nzb("Trip to Rome"))),
            bytes: 5_000,
        },
        Post {
            subject: random(3),
            body: Some(yenc(&random(3), &piece, 700_000, 900_000)),
            bytes: 5_000,
        },
        Post {
            subject: random(4),
            body: None,
            bytes: 5_000,
        },
    ]
}

impl Fixture {
    fn names(&self) -> Vec<String> {
        let db = self.catalog.lock().unwrap();
        db.conn
            .prepare("SELECT content_type||' '||coalesce(display_filename,'-') FROM files ORDER BY file_id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    /// Runs the background work until nothing waits, or something holds it.
    async fn run(&self) -> usize {
        let stopping = AtomicBool::new(false);
        let changed = AtomicUsize::new(0);
        let note = |changes: &ContentChanges| {
            changed.fetch_add(changes.changed, Ordering::AcqRel);
        };
        for _ in 0..50 {
            let wait = self.checker.round(&stopping, &note).await.unwrap();
            if wait == RECHECK {
                break;
            }
        }
        changed.load(Ordering::Acquire)
    }

    fn switch(&self, key: &str, on: bool) {
        Coordinator(&self.catalog)
            .set_switch(key, on, None)
            .unwrap();
    }

    fn commands(&self) -> u64 {
        self.pool.load().completed_commands
    }
}

const AFTER: [&str; 4] = [
    "nzb Trip to Oslo.nzb",
    "nzb Trip to Rome.nzb",
    "unidentified -",
    "unidentified -",
];

#[tokio::test]
async fn scrambled_nzb_files_are_found_in_the_background() {
    let f = fixture(posts(), 4).await;
    assert_eq!(f.run().await, 2);
    assert_eq!(f.names(), AFTER);
    let status = f.checker.status().unwrap();
    assert_eq!(
        (status.enabled, status.hold, status.waiting),
        (true, None, 0)
    );
    assert_eq!((status.today.checked, status.today.nzb), (4, 2));
    assert!(status.today.bytes > 500);
    assert!(status.search.finished);
    assert_eq!(status.recent.len(), 2);
    let found = |file| {
        f.catalog
            .content_facts(FileId(file))
            .unwrap()
            .unwrap()
            .found
            .unwrap()
    };
    assert_eq!([found(3), found(4)], ["piece", "missing"]);
    // Nobody asks twice.
    let commands = f.commands();
    assert_eq!(f.run().await, 0);
    assert_eq!(f.commands(), commands);
}

#[tokio::test]
async fn it_waits_for_everything_that_a_person_asked_for() {
    let f = fixture(posts(), 4).await;
    let hold = |f: &Fixture| f.checker.status().unwrap().hold;
    let sql = |sql: &str| f.catalog.lock().unwrap().conn.execute_batch(sql).unwrap();
    f.switch("auto_identify", false);
    assert_eq!(f.run().await, 0);
    assert_eq!(hold(&f), Some(CheckHold::SwitchedOff));
    f.switch("auto_identify", true);
    f.switch("offline_mode", true);
    f.run().await;
    assert_eq!(hold(&f), Some(CheckHold::Offline));
    f.switch("offline_mode", false);
    f.switch("pause_all", true);
    f.run().await;
    assert_eq!(hold(&f), Some(CheckHold::Paused));
    f.switch("pause_all", false);
    sql(
        "INSERT INTO durable_jobs(kind,state,payload_json,created_at_utc,updated_at_utc)
         VALUES('file_download','running','{}',0,0)",
    );
    f.run().await;
    assert_eq!(hold(&f), Some(CheckHold::Downloads));
    sql("DELETE FROM durable_jobs");
    f.checker
        .save_settings(&CheckSettings {
            daily_bytes: Some(0),
            thorough: false,
        })
        .unwrap();
    f.run().await;
    assert_eq!(hold(&f), Some(CheckHold::DailyLimit));
    assert_eq!(f.commands(), 0, "nothing was fetched");
    assert_eq!(
        f.checker.status().unwrap().waiting,
        4,
        "but the files were looked for"
    );

    f.checker.save_settings(&CheckSettings::default()).unwrap();
    // A crawl leaves room for one connection, or for none.
    sql(
        "INSERT INTO durable_jobs(kind,state,payload_json,created_at_utc,updated_at_utc)
         VALUES('header_crawl','running','{}',0,0)",
    );
    let pools = [f.pool.clone()];
    assert_eq!(f.checker.free_lanes(&pools, false), 2);
    let one = f.pool.acquire().await.unwrap();
    assert_eq!(f.checker.free_lanes(&pools, true), 1);
    let two = f.pool.acquire().await.unwrap();
    assert_eq!(f.checker.free_lanes(&pools, true), 0);
    f.run().await;
    assert_eq!(hold(&f), Some(CheckHold::Crawl));
    drop((one, two));
    assert_eq!(f.run().await, 2);
}

#[tokio::test]
async fn chosen_files_are_checked_at_once() {
    let f = fixture(posts(), 4).await;
    f.switch("auto_identify", false);
    let files: Vec<FileId> = (1..=4).map(FileId).collect();
    let reports = AtomicUsize::new(0);
    let (summary, changes) = f
        .checker
        .check_files(
            &files,
            || false,
            |s| reports.store(s.checked, Ordering::Release),
        )
        .await
        .unwrap();
    let expected = CheckSummary {
        checked: 4,
        nzb: 2,
        named: 2,
        pieces: 1,
        missing: 1,
        ..Default::default()
    };
    assert_eq!((summary, changes.changed), (expected, 2));
    assert_eq!(reports.load(Ordering::Acquire), 4);
    assert_eq!(f.names(), AFTER);

    let (stopped, _) = f
        .checker
        .check_files(&files, || true, |_| ())
        .await
        .unwrap();
    assert_eq!(stopped, CheckSummary::default());
}

#[tokio::test]
async fn saved_files_are_read_from_the_disk_and_a_dead_provider_is_left_alone() {
    let mut f = fixture(posts(), 4).await;
    let root = Arc::new(crate::storage::PrivateRootManager::open(&f.dir.join("data")).unwrap());
    f.media
        .attach_storage_and_pools(root.clone(), vec![f.pool.clone()]);
    let text = nzb("Trip to Bergen");
    std::fs::create_dir_all(root.path().join("downloads")).unwrap();
    std::fs::write(root.path().join("downloads/one"), &text).unwrap();
    f.catalog
        .lock()
        .unwrap()
        .conn
        .execute(
            "INSERT INTO local_copies(file_id,managed_rel_path,blake3_hex,byte_size,state,verified_at_utc)
             VALUES(1,'downloads/one',?1,?2,'finalized',0)",
            rusqlite::params![blake3::hash(text.as_bytes()).to_hex().as_str(), text.len() as i64],
        )
        .unwrap();
    f.switch("offline_mode", true);
    assert_eq!(f.run().await, 1);
    assert_eq!(f.names()[0], "nzb Trip to Bergen.nzb");
    assert_eq!(f.commands(), 0);
    assert_eq!(f.checker.status().unwrap().today.bytes, 0);
    f.switch("offline_mode", false);

    // What could not be asked stays in the queue.
    f.sim = None;
    f.run().await;
    let status = f.checker.status().unwrap();
    assert_eq!(
        (status.hold, status.waiting),
        (Some(CheckHold::ProviderErrors), 3)
    );
    assert_eq!(count(&f.catalog, "SELECT count(*) FROM content_checks"), 1);
}
