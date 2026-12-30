use bindiggity_contracts::{FileId, QueryAst};
use bindiggity_engine::{
    archives::inspect_archive_bytes,
    catalog::{
        CatalogReadRepository, SqliteCatalog, generate_synthetic_corpus, open_contained_catalog,
    },
    grouping::{Evidence, GroupKey, PreviousGroup, group},
    jobs::{
        JobStore,
        coordinator::{CircuitState, EndpointCircuitBreaker},
        parse_binary_subject, parse_rfc5322_date,
    },
    nntp::{Endpoint, Pool},
    nzb::parse_nzb,
    policies::PolicyEngine,
    query::{QueryInputs, compile_query, compile_with_inputs},
    reconstruction::{YencDecoder, decode_mime, decode_uuencode},
    retrieval::retrieve_verified_range,
    storage::{
        FilesystemIntentManager, PrivateRootManager,
        lifecycle::{create_tier_a_backup, restore_tier_a_bundle},
        query_file_object_identity,
    },
};
use bindiggity_nntp_sim::{SimArticle, SimConfig, SimGroup, SimServer};
use proptest::prelude::*;
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};

struct TempDir(PathBuf);
impl TempDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("bindiggity-6b-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn catalog(tmp: &TempDir) -> SqliteCatalog {
    let cat = SqliteCatalog::open(&tmp.0.join("catalog")).unwrap();
    cat.ensure_provider_group_epoch("sim", "127.0.0.1", 563, "alt.test")
        .unwrap();
    cat
}

// For each format exercise raw noise, a truncated valid frame, and a corrupted frame.
proptest! {
    #![proptest_config(ProptestConfig{cases:96,rng_seed:proptest::test_runner::RngSeed::Fixed(0x6b),failure_persistence:None,..Default::default()})]
    #[test]
    fn bounded_parsers(noise in proptest::collection::vec(any::<u8>(),0..256), cut in any::<u16>()) {
        type Parser=fn(&[u8]);
        let parsers: &[(&[u8],Parser)]=&[
            (b"=ybegin line=128 size=1 name=a\n+\n=yend size=1",|raw|{
                let mut d=YencDecoder::new(Vec::new());
                for line in raw.split(|&b| b==b'\n'){if d.push_line(line).is_err(){break}}
                let _=d.finish();
            }),
            (b"begin 644 file\n#0V%T\n`\nend\n",|raw|{let _=decode_uuencode(raw);}),
            (b"Content-Type: image/png\r\nContent-Transfer-Encoding: base64\r\n\r\nYWJj",|raw|{let _=decode_mime(raw);}),
            (br#"<nzb><file subject="a"><groups><group>alt.test</group></groups><segments><segment number="1">a@x</segment></segments></file></nzb>"#,|raw|{let _=parse_nzb(raw);}),
            (b"PK\x05\x06\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0",|raw|{let _=inspect_archive_bytes(raw);}),
            (br#"post "sample.jpg" yEnc (1/2)"#, |raw| { let _ = parse_binary_subject(&String::from_utf8_lossy(raw)); }),
            (b"Sun, 13 Dec 2026 12:00:00 +0000", |raw| { let _ = parse_rfc5322_date(&String::from_utf8_lossy(raw)); }),
            (b"1 Jan -9223372036854775808 00:00 GMT", |raw| { let _ = parse_rfc5322_date(&String::from_utf8_lossy(raw)); }),
            (br#"{"semantic_version":1,"content_type":"photos","projection":"files","scope":{"scope":"followed_groups"},"hierarchy_keys":[],"sort_keys":[],"include_singletons_in_sets":true,"hide_known_incomplete":false,"evaluated_at_utc_secs":1700020000,"timezone_offset_secs":0,"page_size":25}"#, |raw| {
                if let Ok(ast) = serde_json::from_slice::<QueryAst>(raw) {
                    let _ = compile_with_inputs(&ast, &QueryInputs::default());
                }
            }),
        ];
        for &(seed,parse) in parsers {
            let at=usize::from(cut)%(seed.len()+1);
            // A busy computer can stop the test itself for that long. The same bytes take a slow
            // parser as long every time, so only the quickest of three tries counts.
            let quick = (0..3).any(|_| {
                let start = Instant::now();
                parse(seed);
                parse(&noise);
                parse(&seed[..at]);
                parse(&[&seed[..at],noise.as_slice(),&seed[at..]].concat());
                start.elapsed() < Duration::from_millis(250)
            });
            prop_assert!(quick, "parser exceeded 250 ms for seed {:?}", seed);
        }
    }
}

fn draw(state: &mut u64, limit: usize) -> usize {
    *state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
    ((*state >> 32) as usize) % limit
}

#[tokio::test]
async fn overlapping_multipart_range_oracle() {
    let tmp = TempDir::new();
    let cat = catalog(&tmp);
    let mut rng = 0x12346b;
    // The simulator transports UTF-8 lines. Pick binary values whose yEnc encoding is printable ASCII.
    let truth: Vec<u8> = (0..16384)
        .map(|_| (33 + draw(&mut rng, 90) as u8).wrapping_sub(42))
        .collect();
    let middle = 7000 + draw(&mut rng, 2000);
    let overlap = 1 + draw(&mut rng, 511);
    let mut articles = BTreeMap::new();
    let mut rows = generate_synthetic_corpus(6, 2);
    for (idx, span) in [middle..truth.len(), 0..middle + overlap]
        .into_iter()
        .enumerate()
    {
        let n = idx + 1;
        let data = &truth[span.clone()];
        let mut lines = vec![
            format!(
                "=ybegin part={n} total=2 line=128 size={} name=truth.bin",
                truth.len()
            ),
            format!("=ypart begin={} end={}", span.start + 1, span.end),
        ];
        for chunk in data.chunks(100) {
            let mut encoded = Vec::new();
            for b in chunk {
                let c = b.wrapping_add(42);
                if c == b'=' {
                    encoded.extend_from_slice(b"=}");
                } else {
                    encoded.push(c);
                }
            }
            lines.push(String::from_utf8(encoded).unwrap());
        }
        lines.push(format!(
            "=yend size={} part={n} pcrc32={:08x} crc32={:08x}",
            data.len(),
            crc32fast::hash(data),
            crc32fast::hash(&truth)
        ));
        let row = &mut rows[idx];
        row.file_id = FileId(1);
        row.part_number = n as i64;
        row.range_start = span.start as i64;
        row.range_end = span.end as i64;
        row.known_bytes = Some(truth.len() as i64);
        articles.insert(
            n as u64,
            SimArticle {
                article_number: n as u64,
                message_id: row.message_id.clone().unwrap(),
                subject: "truth.bin".into(),
                from: "poster".into(),
                date: "Sun, 13 Dec 2026 12:00:00 +0000".into(),
                declared_bytes: data.len() as u64,
                raw_body_lines: lines,
            },
        );
    }
    cat.ingest_batch(&rows).unwrap();
    let sim = SimServer::start(SimConfig {
        groups: [(
            "alt.test".into(),
            SimGroup {
                name: "alt.test".into(),
                articles,
            },
        )]
        .into(),
        ..Default::default()
    })
    .await
    .unwrap();
    let mut roots = rustls::RootCertStore::empty();
    roots
        .add(rustls_pki_types::CertificateDer::from(sim.cert_der.clone()))
        .unwrap();
    let pool = Pool::new(
        Endpoint {
            id: bindiggity_contracts::ProviderEndpointId(1),
            host: "127.0.0.1".into(),
            port: sim.addr.port(),
            server_name: "localhost".into(),
            credentials: None,
            compress: false,
            roots,
        },
        1.try_into().unwrap(),
    )
    .unwrap();
    for _ in 0..25 {
        let offset = draw(&mut rng, truth.len());
        let len = 1 + draw(&mut rng, truth.len() - offset);
        let (actual, size) = retrieve_verified_range(
            &cat,
            &[&pool],
            FileId(1),
            offset as u64,
            (offset + len - 1) as u64,
        )
        .await
        .unwrap();
        assert_eq!(size, truth.len() as u64);
        assert_eq!(actual, &truth[offset..offset + len]);
    }
}

#[test]
fn labeled_grouping_holdout() {
    let mut evidence = BTreeMap::new();
    let mut labels = Vec::new();
    for (idx, (name, ext)) in [
        ("foothills", "jpg"),
        ("waterfall", "mp4"),
        ("expedition", "rar"),
        ("handpicked", "jpg"),
    ]
    .into_iter()
    .enumerate()
    {
        let mut sequence = Vec::new();
        for n in 1..=6 {
            let id = FileId(idx as i64 * 10 + 7 - n);
            evidence.insert(
                id,
                Evidence {
                    filename: Some(format!("{name}_{n:02}.{ext}")),
                    subject: (idx == 0 && n == 6).then(|| "Nebula bridge [1/2]".into()),
                    ..Default::default()
                },
            );
            sequence.push(id);
        }
        labels.push(sequence);
    }
    for n in 1..=3 {
        evidence.insert(
            FileId(100 + n),
            Evidence {
                filename: Some(format!("image_{n}.jpg")),
                subject: (n == 1).then(|| "Nebula bridge [2/2]".into()),
                ..Default::default()
            },
        );
    }
    let key = GroupKey::NumberedStem("handpicked".into());
    let rejected = labels[3][1];
    labels[3] = vec![labels[3][4], labels[3][0]];
    let previous = BTreeMap::from([(
        key.clone(),
        PreviousGroup {
            members: labels[3].clone(),
            membership_locked: true,
            sequence_locked: true,
            kept: false,
            rejected: [rejected].into(),
        },
    )]);
    let groups = group(&evidence, &previous, 512).groups;
    assert_eq!(groups[&key], labels[3]);
    assert!(
        !groups
            .values()
            .flatten()
            .any(|id| id.0 >= 100 || *id == rejected)
    );
    let pairs = |groups: &[Vec<FileId>]| {
        let mut output = BTreeSet::new();
        for group in groups {
            for (i, &a) in group.iter().enumerate() {
                for &b in &group[i + 1..] {
                    output.insert((a, b));
                }
            }
        }
        output
    };
    let actual = pairs(&groups.into_values().collect::<Vec<_>>());
    let expected = pairs(&labels);
    let correct_order = actual.intersection(&expected).count();
    let correct_members = actual
        .iter()
        .filter(|&&(a, b)| expected.contains(&(a, b)) || expected.contains(&(b, a)))
        .count();
    assert!(correct_members * 100 >= 99 * actual.len());
    assert!(correct_members * 100 >= 95 * expected.len());
    assert!(correct_order * 100 >= 99 * correct_members);
}

fn ids(db: &rusqlite::Connection, sql: &str) -> BTreeSet<i64> {
    db.prepare(sql)
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn prune_reference_graph_and_backup() {
    let tmp = TempDir::new();
    let root = PrivateRootManager::open(&tmp.0.join("root")).unwrap();
    let cat = catalog(&tmp);
    cat.ingest_batch(&generate_synthetic_corpus(21, 9)).unwrap();
    let db = open_contained_catalog(&tmp.0.join("catalog")).unwrap();
    let bookmark = cat
        .upsert_bookmark("file", 3, "selected", Some("retain me"))
        .unwrap();
    db.conn.execute_batch("
        INSERT INTO sets(set_id,content_type,user_confirmed,created_revision) VALUES(1,'photos',1,1);
        INSERT INTO set_members(set_id,file_id,ordinal,origin) VALUES(1,2,1,'inferred');
        INSERT INTO local_copies(file_id,managed_rel_path,blake3_hex,byte_size,state,verified_at_utc) VALUES(4,'downloads/local','00',1,'finalized',1);
        INSERT INTO policy_rules(axis,target_kind,target_id,enabled) VALUES('protect','logical_file',5,1);
        INSERT INTO selection_manifests(manifest_id,digest_hex,action_kind,catalog_revision,policy_generation,created_at_utc) VALUES(1,'fixture','download',1,1,1);
        INSERT INTO selection_manifest_items VALUES(1,6);
        INSERT INTO file_segments(file_id,article_id,part_number,range_start,range_end) VALUES(2,7,2,0,5);
        INSERT INTO crawl_ranges(range_id,epoch_id,range_start,range_end,state,updated_at_utc)
        VALUES(1,1,1,3,'processed',1),(2,1,4,7,'processed',1),(3,1,8,9,'processed',1);
    ").unwrap();
    let (receipt, backup) = create_tier_a_backup(&root, &cat).unwrap();
    let disk = fs::read(root.path().join("backups").join(receipt.rel_path)).unwrap();
    assert_eq!(blake3::hash(&disk).to_hex().as_str(), receipt.blake3_hex);
    assert_eq!(disk, backup.as_bytes());
    cat.delete_bookmark(bookmark.bookmark_id).unwrap();
    assert!(restore_tier_a_bundle(&cat, &backup[..backup.len() / 2]).is_err());
    assert!(cat.list_bookmarks().unwrap().is_empty());
    assert_eq!(
        restore_tier_a_bundle(&cat, &backup)
            .unwrap()
            .restored_bookmarks,
        1
    );
    assert_eq!(
        cat.list_bookmarks().unwrap()[0].note.as_deref(),
        Some("retain me")
    );

    let retained = BTreeSet::from([2, 3, 4, 5, 6]);
    let eligible: BTreeSet<_> = (1..=9).filter(|n| !retained.contains(n)).collect();
    // Article 7 has an additional edge from retained file 2.
    let deleted_articles: BTreeSet<_> = eligible.iter().copied().filter(|&n| n != 7).collect();
    let ranges = [(1, 1..=3), (2, 4..=7), (3, 8..=9)];
    let touched: BTreeSet<_> = ranges
        .into_iter()
        .filter_map(|(id, span)| {
            deleted_articles
                .iter()
                .any(|n| span.contains(n))
                .then_some(id)
        })
        .collect();
    let plan = cat.plan_prune(None, None).unwrap();
    assert_eq!(
        (
            plan.eligible_files,
            plan.eligible_articles,
            plan.affected_ranges,
            plan.skipped_protected_files
        ),
        (
            eligible.len(),
            deleted_articles.len(),
            touched.len(),
            retained.len()
        )
    );
    assert_eq!(
        ids(&db.conn, "SELECT file_id FROM files"),
        (1..=9).collect()
    );
    let out = cat.execute_prune(None, None, |_| true).unwrap();
    assert_eq!(
        (out.deleted_files, out.deleted_articles, out.pruned_ranges),
        (eligible.len(), deleted_articles.len(), touched.len())
    );
    assert_eq!(ids(&db.conn, "SELECT file_id FROM files"), retained);
    assert_eq!(
        ids(&db.conn, "SELECT article_id FROM articles"),
        (1..=9).filter(|n| !deleted_articles.contains(n)).collect()
    );
    assert_eq!(
        ids(
            &db.conn,
            "SELECT range_id FROM crawl_ranges WHERE state='pruned'"
        ),
        touched
    );
    cat.quick_check().unwrap();
}

#[test]
fn interrupted_jobs_and_live_identity_recovery() {
    let tmp = TempDir::new();
    let root = PrivateRootManager::open(&tmp.0.join("root")).unwrap();
    let dir = root.path().join("downloads");
    let inflight = dir.join(".inflight");
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(&inflight).unwrap();
    }
    #[cfg(not(unix))]
    fs::create_dir_all(&inflight).unwrap();
    let bytes = b"restart payload";
    {
        let cat = catalog(&tmp);
        cat.ingest_batch(&generate_synthetic_corpus(22, 1)).unwrap();
        let db = open_contained_catalog(&tmp.0.join("catalog")).unwrap();
        db.conn.execute_batch("INSERT INTO durable_jobs(job_id,kind,state,payload_json,attempts,max_attempts,created_at_utc,updated_at_utc)
        VALUES(1,'header_crawl','running','{}',1,2,1,1),(2,'header_crawl','running','{}',2,2,1,1)").unwrap();
        for (op, state) in [
            ("partial", "staging"),
            ("owned", "publishing"),
            ("foreign", "publishing"),
        ] {
            let stage = inflight.join(op);
            fs::write(&stage, bytes).unwrap();
            let identity = query_file_object_identity(&fs::File::open(&stage).unwrap()).unwrap();
            match op {
                "owned" => fs::hard_link(&stage, dir.join(op)).unwrap(),
                "foreign" => fs::write(dir.join(op), bytes).unwrap(),
                _ => {}
            }
            db.conn.execute("INSERT INTO filesystem_operations(op_id,file_id,staging_rel_path,dest_root_kind,dest_rel_path,expected_blake3_hex,expected_size,staged_dev_or_vol,staged_ino_or_file_id,state,updated_at_utc)
            VALUES(?1,1,'.inflight/'||?1,'downloads',?1,?2,?3,?4,?5,?6,1)",rusqlite::params![op,blake3::hash(bytes).to_hex().as_str(),bytes.len() as i64,identity.volume_or_dev,identity.file_id_or_ino,state]).unwrap();
        }
    }
    let cat = SqliteCatalog::open(&tmp.0.join("catalog")).unwrap();
    let jobs = JobStore(&cat);
    assert_eq!(jobs.reconcile_interrupted_jobs().unwrap(), 2);
    assert_eq!(jobs.reconcile_interrupted_jobs().unwrap(), 0);
    let db = open_contained_catalog(&tmp.0.join("catalog")).unwrap();
    for (state, id) in [("queued", 1), ("failed", 2)] {
        assert_eq!(
            ids(
                &db.conn,
                &format!(
                    "SELECT job_id FROM durable_jobs WHERE state='{state}' AND failure_class='internal_persistence'"
                )
            ),
            [id].into()
        );
    }
    let intents = FilesystemIntentManager::new(&root, &cat);
    let counts = intents.reconcile_intents().unwrap();
    assert_eq!(
        (counts.finalized, counts.conflicts, counts.abandoned),
        (1, 1, 1)
    );
    intents.reconcile_intents().unwrap();
    let copies = cat.list_local_copies().unwrap();
    assert_eq!(copies.len(), 1);
    assert_eq!(copies[0].managed_rel_path, "downloads/owned");
    assert!(!dir.join("partial").exists());
    for name in ["owned", "foreign"] {
        assert_eq!(fs::read(dir.join(name)).unwrap(), bytes);
    }
    assert_eq!(fs::read_dir(&inflight).unwrap().count(), 0);
    cat.quick_check().unwrap();
}

#[test]
fn circuit_breaker_virtual_clock() {
    let mut breaker = EndpointCircuitBreaker::new(1, 2, 5);
    let mut now = 100;
    for delay in [2, 4, 5, 5] {
        breaker.record_failure(now);
        now += delay;
        assert_eq!(breaker.state(), CircuitState::Open { until_secs: now });
        assert!(!breaker.should_allow(now - 1));
        assert!(breaker.should_allow(now));
        assert_eq!(breaker.state(), CircuitState::HalfOpen);
        assert!(!breaker.should_allow(now));
    }
    breaker.record_success();
    assert_eq!(breaker.state(), CircuitState::Closed);
    assert!(breaker.should_allow(now));
}

#[test]
fn security_on_local_scale() {
    let tmp = TempDir::new();
    let cat = catalog(&tmp);
    let db = open_contained_catalog(&tmp.0.join("catalog")).unwrap();
    assert!(db.runtime.has_fts5);
    let (journal,sync,trusted):(String,i64,i64)=db.conn.query_row("SELECT journal_mode,synchronous,trusted_schema FROM pragma_journal_mode,pragma_synchronous,pragma_trusted_schema",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!((journal.as_str(), sync, trusted), ("wal", 2, 0));
    let corpus = generate_synthetic_corpus(0x6b, 10_000);
    let ingest = || {
        corpus
            .chunks(500)
            .map(|chunk| cat.ingest_batch(chunk).unwrap().inserted)
            .sum::<usize>()
    };
    let start = Instant::now();
    assert_eq!(ingest(), corpus.len());
    let ingest_ms = start.elapsed().as_millis();
    let publication = cat.current_publication_meta().unwrap();
    let replay_added = ingest();
    assert_eq!(replay_added, 0);
    assert_eq!(cat.current_publication_meta().unwrap(), publication);
    let ast:QueryAst=serde_json::from_value(json!({"semantic_version":1,"content_type":"photos","projection":"files","scope":{"scope":"followed_groups"},"hierarchy_keys":[],"sort_keys":[],"include_singletons_in_sets":true,"hide_known_incomplete":false,"evaluated_at_utc_secs":1700020000,"timezone_offset_secs":0,"page_size":25})).unwrap();
    let catalog_query = compile_with_inputs(
        &ast,
        &QueryInputs {
            unbounded: true,
            ..Default::default()
        },
    )
    .unwrap();
    let first_page = cat.execute_file_query_page(&catalog_query, 0).unwrap();
    assert_eq!(first_page.total_distinct, 10_000);
    assert_eq!(first_page.items.len(), 25);
    let query = compile_query(&ast).unwrap();
    let mut timings = Vec::new();
    for _ in 0..20 {
        let start = Instant::now();
        let page = cat.execute_file_query(&query).unwrap();
        timings.push(start.elapsed());
        assert_eq!(page.items.len(), 25);
    }
    timings.sort();
    let p95 = timings[18];
    cat.record_personal_block(FileId(42)).unwrap();
    let start = Instant::now();
    let blocked = PolicyEngine(&cat)
        .list_effective_blocked_file_ids()
        .unwrap();
    let policy_scan_ms = start.elapsed().as_millis();
    assert_eq!(blocked, [FileId(42)]);
    let db_bytes: u64 = cat
        .dbstat_bytes()
        .unwrap()
        .into_iter()
        .map(|(_, n)| n)
        .sum();
    assert!(db_bytes > 0);
    println!(
        "PHASE6_BENCH_JSON: {}",
        json!({"ingest_articles":corpus.len(),"ingest_ms":ingest_ms,"replay_added":replay_added,"query_p95_ms":p95.as_secs_f64()*1000.0,"policy_scan_ms":policy_scan_ms,"db_bytes":db_bytes})
    );
    assert!(p95 < Duration::from_millis(250), "p95 {p95:?}");
}
