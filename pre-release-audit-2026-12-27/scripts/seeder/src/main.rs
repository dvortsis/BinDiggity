//! Standalone bulk catalog seeder for BinDiggity daily-use audits.
//!
//! Creates a valid schema-v20 `catalog.db` + populated RocksDB `message-index`
//! using only generic newsgroup names (`alt.binaries.test.*`).
//! Does not modify or link the application workspace.

use rocksdb::{
    BlockBasedIndexType, BlockBasedOptions, Cache, DB, DBCompressionType, Options, WriteBatch,
    WriteOptions,
};
use rusqlite::{Connection, params};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

const MIGRATIONS: [(i64, &str, &str); 20] = [
    (1, "0001_init", include_str!("../../../../migrations/0001_init.sql")),
    (2, "0002_durable_jobs", include_str!("../../../../migrations/0002_durable_jobs.sql")),
    (3, "0003_grouping_and_browsing", include_str!("../../../../migrations/0003_grouping_and_browsing.sql")),
    (4, "0004_complete_product", include_str!("../../../../migrations/0004_complete_product.sql")),
    (5, "0005_directory_facets_threading", include_str!("../../../../migrations/0005_directory_facets_threading.sql")),
    (6, "0006_file_segments_article_idx", include_str!("../../../../migrations/0006_file_segments_article_idx.sql")),
    (7, "0007_crawl_ingest_indexes", include_str!("../../../../migrations/0007_crawl_ingest_indexes.sql")),
    (8, "0008_unlimited_phase1", include_str!("../../../../migrations/0008_unlimited_phase1.sql")),
    (9, "0009_hybrid_cold_store", include_str!("../../../../migrations/0009_hybrid_cold_store.sql")),
    (12, "0012_downloads", include_str!("../../../../migrations/0012_downloads.sql")),
    (13, "0013_accounts_watches_presets", include_str!("../../../../migrations/0013_accounts_watches_presets.sql")),
    (14, "0014_scale_catalog", include_str!("../../../../migrations/0014_scale_catalog.sql")),
    (15, "0015_backup_origin", include_str!("../../../../migrations/0015_backup_origin.sql")),
    (16, "0016_archive_passwords", include_str!("../../../../migrations/0016_archive_passwords.sql")),
    (17, "0017_automatic_grouping", include_str!("../../../../migrations/0017_automatic_grouping.sql")),
    (18, "0018_unsettled_file_operations", include_str!("../../../../migrations/0018_unsettled_file_operations.sql")),
    (19, "0019_download_queue", include_str!("../../../../migrations/0019_download_queue.sql")),
    (20, "0020_watches_follow_sets", include_str!("../../../../migrations/0020_watches_follow_sets.sql")),
    (21, "0021_saved_search_words", include_str!("../../../../migrations/0021_saved_search_words.sql")),
    (22, "0022_nzb_type", include_str!("../../../../migrations/0022_nzb_type.sql")),
];

const BASE_EPOCH: i64 = 1_748_779_200; // 2025-06-01T12:00:00Z
const KEY_BYTES: usize = 12;
const STATE_KEY: &[u8] = b"state";
const ROCKS_BATCH: usize = 100_000;
const TX_ARTICLES: u64 = 200_000;

struct Args {
    out: PathBuf,
    posts: u64,
    max_schema: i64,
    massive_share_pct: u32,
    skip_message_index: bool,
    primary_port: u16,
    fill_port: u16,
}

fn parse_args() -> Result<Args, String> {
    let mut out = None;
    let mut posts = 100_000_000u64;
    let mut max_schema = 22i64;
    let mut massive_share_pct = 85u32;
    let mut skip_message_index = false;
    let mut primary_port = 15630u16;
    let mut fill_port = 15631u16;
    let mut it = env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--out" => out = Some(PathBuf::from(it.next().ok_or("--out needs a path")?)),
            "--posts" => {
                posts = it
                    .next()
                    .ok_or("--posts needs a number")?
                    .replace('_', "")
                    .parse()
                    .map_err(|_| "invalid --posts")?;
            }
            "--max-schema" => {
                max_schema = it
                    .next()
                    .ok_or("--max-schema needs a number")?
                    .parse()
                    .map_err(|_| "invalid --max-schema")?;
            }
            "--massive-pct" => {
                massive_share_pct = it
                    .next()
                    .ok_or("--massive-pct needs a number")?
                    .parse()
                    .map_err(|_| "invalid --massive-pct")?;
            }
            "--skip-message-index" => skip_message_index = true,
            "--primary-port" => {
                primary_port = it
                    .next()
                    .ok_or("--primary-port needs a port")?
                    .parse()
                    .map_err(|_| "invalid --primary-port")?;
            }
            "--fill-port" => {
                fill_port = it
                    .next()
                    .ok_or("--fill-port needs a port")?
                    .parse()
                    .map_err(|_| "invalid --fill-port")?;
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(Args {
        out: out.ok_or("--out <data-root> is required")?,
        posts,
        max_schema,
        massive_share_pct,
        skip_message_index,
        primary_port,
        fill_port,
    })
}

fn open_message_index(dir: &Path) -> DB {
    fs::create_dir_all(dir).expect("create message-index dir");
    let mut options = Options::default();
    options.create_if_missing(true);
    options.set_write_buffer_size(64 << 20);
    options.set_max_background_jobs(4);
    options.set_level_compaction_dynamic_level_bytes(true);
    options.set_compression_type(DBCompressionType::None);
    options.set_max_open_files(256);
    options.prepare_for_bulk_load();
    let mut table = BlockBasedOptions::default();
    table.set_block_cache(&Cache::new_lru_cache(64 << 20));
    table.set_cache_index_and_filter_blocks(true);
    table.set_index_type(BlockBasedIndexType::TwoLevelIndexSearch);
    table.set_partition_filters(true);
    table.set_pin_top_level_index_and_filter(true);
    table.set_ribbon_filter(12.0);
    options.set_block_based_table_factory(&table);
    DB::open(&options, dir).expect("open rocksdb message-index")
}

fn msg_key(message_id: &str) -> [u8; KEY_BYTES] {
    let mut key = [0u8; KEY_BYTES];
    key.copy_from_slice(&blake3::hash(message_id.as_bytes()).as_bytes()[..KEY_BYTES]);
    key
}

fn put_article_id(batch: &mut WriteBatch, message_id: &str, article_id: i64) {
    let bytes = article_id.to_be_bytes();
    let skip = bytes.iter().take_while(|b| **b == 0).count();
    batch.put(msg_key(message_id), &bytes[skip..]);
}

#[derive(Clone)]
struct SchemaObj {
    obj_type: String,
    name: String,
    sql: String,
}

fn main() {
    let args = parse_args().unwrap_or_else(|e| {
        eprintln!("error: {e}");
        std::process::exit(2);
    });
    let started = Instant::now();

    let catalog_dir = args.out.join("catalog");
    fs::create_dir_all(&catalog_dir).expect("create catalog dir");
    let db_path = catalog_dir.join("catalog.db");
    let msg_dir = catalog_dir.join("message-index");
    if db_path.exists() {
        fs::remove_file(&db_path).expect("remove old catalog.db");
    }
    let _ = fs::remove_file(catalog_dir.join("catalog.db-wal"));
    let _ = fs::remove_file(catalog_dir.join("catalog.db-shm"));
    if msg_dir.exists() {
        fs::remove_dir_all(&msg_dir).expect("remove old message-index");
    }

    let conn = Connection::open(&db_path).expect("open sqlite");
    conn.execute_batch(
        "PRAGMA page_size = 4096;
         PRAGMA foreign_keys = OFF;
         PRAGMA journal_mode = OFF;
         PRAGMA synchronous = OFF;
         PRAGMA temp_store = MEMORY;
         PRAGMA cache_size = -2097152;
         PRAGMA locking_mode = EXCLUSIVE;",
    )
    .expect("set bulk pragmas");

    for (ver, name, sql) in MIGRATIONS {
        if ver > args.max_schema {
            continue;
        }
        conn.execute_batch(sql)
            .unwrap_or_else(|e| panic!("migration {ver} ({name}) failed: {e}"));
        if ver == 22 {
            conn.execute_batch("PRAGMA writable_schema=RESET;")
                .expect("reset writable_schema");
            let sv: i64 = conn
                .query_row("PRAGMA schema_version", [], |r| r.get(0))
                .expect("read schema_version");
            conn.execute_batch(&format!("PRAGMA schema_version={}", sv + 1))
                .expect("bump schema_version");
        }
        conn.execute(
            "INSERT INTO schema_migrations VALUES (?1, ?2, unixepoch())",
            params![ver, name],
        )
        .expect("record migration");
    }
    let has_nzb_type = args.max_schema >= 22;

    // Capture exact indexes & triggers before dropping them for bulk load.
    let saved_objs: Vec<SchemaObj> = {
        let mut stmt = conn
            .prepare(
                "SELECT type, name, sql FROM sqlite_master
                 WHERE sql IS NOT NULL
                   AND type IN ('index', 'trigger')
                   AND name NOT LIKE 'sqlite_autoindex%'
                 ORDER BY CASE type WHEN 'index' THEN 0 ELSE 1 END, name",
            )
            .expect("query schema objects");
        stmt.query_map([], |r| {
            Ok(SchemaObj {
                obj_type: r.get(0)?,
                name: r.get(1)?,
                sql: r.get(2)?,
            })
        })
        .expect("map schema objects")
        .collect::<Result<Vec<_>, _>>()
        .expect("collect schema objects")
    };
    let owner_token: String = conn
        .query_row("SELECT token FROM message_index_owner WHERE id=1", [], |r| r.get(0))
        .expect("read owner token");

    for obj in &saved_objs {
        let drop_sql = if obj.obj_type == "index" {
            format!("DROP INDEX IF EXISTS \"{}\"", obj.name)
        } else {
            format!("DROP TRIGGER IF EXISTS \"{}\"", obj.name)
        };
        conn.execute_batch(&drop_sql).expect("drop obj");
    }

    // Providers, groups, epochs
    conn.execute_batch("BEGIN;").unwrap();
    conn.execute(
        "INSERT INTO provider_endpoints(endpoint_id, name, host, port, tls_mode, role, max_connections, config_generation)
         VALUES (1, 'sim-primary', '127.0.0.1', ?1, 'implicit_tls', 'primary', 8, 1),
                (2, 'sim-fill', '127.0.0.1', ?2, 'implicit_tls', 'fill', 4, 1)",
        params![args.primary_port as i64, args.fill_port as i64],
    )
    .expect("insert providers");

    // Seed 6 browsable groups (groups 1..=6). Group 1 holds ~85% of bulk posts by default.
    // alt.binaries.test.crawltarget is added live during crawl tests.
    let groups = [
        (1i64, "alt.binaries.test.massive", 1i64),
        (2, "alt.binaries.test.photos", 1),
        (3, "alt.binaries.test.videos", 1),
        (4, "alt.binaries.test.archives", 1),
        (5, "alt.binaries.test.nzbs", 1),
        (6, "alt.binaries.test.mixed", 1),
    ];
    for (gid, gname, followed) in groups {
        conn.execute(
            "INSERT INTO newsgroups(group_id, group_name, followed) VALUES (?1, ?2, ?3)",
            params![gid, gname, followed],
        )
        .expect("insert group");
    }
    for gid in 1..=6i64 {
        conn.execute(
            "INSERT INTO numbering_epochs(epoch_id, endpoint_id, group_id, epoch_seq, status, created_at_utc)
             VALUES (?1, 1, ?2, 1, 'active', ?3)",
            params![gid, gid, BASE_EPOCH],
        )
        .expect("insert primary epoch");
        conn.execute(
            "INSERT INTO numbering_epochs(epoch_id, endpoint_id, group_id, epoch_seq, status, created_at_utc)
             VALUES (?1, 2, ?2, 1, 'active', ?3)",
            params![gid + 10, gid, BASE_EPOCH],
        )
        .expect("insert fill epoch");
    }

    // 50 fixture senders matching nntp_sim.py + 4,950 synthetic senders = 5,000 total
    {
        let mut s_stmt = conn
            .prepare_cached("INSERT INTO senders(sender_id, normalized_sender) VALUES (?1, ?2)")
            .unwrap();
        for i in 1..=50i64 {
            s_stmt
                .execute(params![i, format!("poster{i:03}@test.invalid")])
                .unwrap();
        }
        for i in 51..=5000i64 {
            s_stmt
                .execute(params![i, format!("user{i:04}@test.invalid")])
                .unwrap();
        }
    }
    conn.execute_batch("COMMIT;").unwrap();

    let mut rocks = if args.skip_message_index {
        None
    } else {
        Some(open_message_index(&msg_dir))
    };
    let mut r_opts = WriteOptions::default();
    r_opts.disable_wal(true);
    let mut r_batch = WriteBatch::default();
    let mut r_batch_count = 0usize;

    let mut next_article_id: i64 = 1;
    let mut next_location_id: i64 = 1;
    let mut next_file_id: i64 = 1;
    let mut next_segment_id: i64 = 1;
    let mut next_set_id: i64 = 1;
    let mut next_membership_id: i64 = 1;
    let mut group_art_num = [0i64; 7]; // 1-indexed for groups 1..=6
    let mut group_file_counts = [[0i64; 5]; 7]; // [group_id][kind 0..=4]
    let nzb_ctype = if has_nzb_type { "nzb" } else { "archives" };
    let nzb_kind: i64 = if has_nzb_type { 4 } else { 2 };

    // Insert real downloadable/previewable fixtures matching nntp_sim.py article numbers 1..=64
    conn.execute_batch("BEGIN;").unwrap();
    {
        let mut ins_art = conn
            .prepare_cached(
                "INSERT INTO articles(article_id, message_id, raw_subject, raw_sender, post_date_utc, post_date_raw, declared_bytes, sender_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6, ?7)",
            )
            .unwrap();
        let mut ins_loc = conn
            .prepare_cached(
                "INSERT INTO article_locations(location_id, article_id, epoch_id, article_number, observed_at_utc)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )
            .unwrap();
        let mut ins_file = conn
            .prepare_cached(
                "INSERT INTO files(file_id, content_type, display_filename, extension, normalized_sender, normalized_subject, post_date_utc, known_bytes, completeness, availability, blake3_hex, created_revision, single_part)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'structurally_complete', 'available', NULL, 1, ?9)",
            )
            .unwrap();
        let mut ins_seg = conn
            .prepare_cached(
                "INSERT INTO file_segments(segment_id, file_id, article_id, part_number, range_start, range_end, variant_id, crc32_valid)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, NULL)",
            )
            .unwrap();
        let mut ins_fg = conn
            .prepare_cached(
                "INSERT INTO file_groups(group_id, kind, file_id, post_date_utc) VALUES (?1, ?2, ?3, ?4)",
            )
            .unwrap();

        // 64 single-part photos in group 2 (kind 0)
        for num in 1..=64i64 {
            let sid = ((num * 13) % 50) + 1;
            let sender = format!("poster{sid:03}@test.invalid");
            let fname = format!("photo_{num:03}_sample_{}.jpg", num % 4);
            let subj = format!("[Audit Photo {num:03}] \"{fname}\" yEnc (1/1)");
            let msgid = format!("<sim-photos-{num}@audit.test.invalid>");
            let ts = BASE_EPOCH + 30_000_000 + num;
            ins_art.execute(params![next_article_id, msgid, subj, sender, ts, 16_384i64, sid]).unwrap();
            ins_loc.execute(params![next_location_id, next_article_id, 2i64, num, ts]).unwrap();
            ins_file.execute(params![next_file_id, "photos", fname, "jpg", sender, subj, ts, 16_384i64, 1i64]).unwrap();
            ins_seg.execute(params![next_segment_id, next_file_id, next_article_id, 1i64, 0i64, 16_384i64]).unwrap();
            ins_fg.execute(params![2i64, 0i64, next_file_id, ts]).unwrap();
            if rocks.is_some() {
                put_article_id(&mut r_batch, &msgid, next_article_id);
                r_batch_count += 1;
            }
            group_file_counts[2][0] += 1;
            next_article_id += 1;
            next_location_id += 1;
            next_file_id += 1;
            next_segment_id += 1;
        }
        group_art_num[2] = 100;

        // 64 single-part videos (odd=webm, even=avi) in group 3 (kind 1)
        for num in 1..=64i64 {
            let sid = ((num * 13) % 50) + 1;
            let sender = format!("poster{sid:03}@test.invalid");
            let (key, ext) = if num % 2 == 0 {
                ("sample_mjpeg.avi", "avi")
            } else {
                ("sample_vp9.webm", "webm")
            };
            let fname = format!("video_{num:03}_{key}");
            let subj = format!("[Audit Video {num:03}] \"{fname}\" yEnc (1/1)");
            let msgid = format!("<sim-videos-{num}@audit.test.invalid>");
            let ts = BASE_EPOCH + 30_000_000 + num;
            ins_art.execute(params![next_article_id, msgid, subj, sender, ts, 131_072i64, sid]).unwrap();
            ins_loc.execute(params![next_location_id, next_article_id, 3i64, num, ts]).unwrap();
            ins_file.execute(params![next_file_id, "videos", fname, ext, sender, subj, ts, 131_072i64, 1i64]).unwrap();
            ins_seg.execute(params![next_segment_id, next_file_id, next_article_id, 1i64, 0i64, 131_072i64]).unwrap();
            ins_fg.execute(params![3i64, 1i64, next_file_id, ts]).unwrap();
            if rocks.is_some() {
                put_article_id(&mut r_batch, &msgid, next_article_id);
                r_batch_count += 1;
            }
            group_file_counts[3][1] += 1;
            next_article_id += 1;
            next_location_id += 1;
            next_file_id += 1;
            next_segment_id += 1;
        }
        group_art_num[3] = 100;

        // 4 x 16-part archives (2 MiB each) in group 4 (kind 2), article numbers 1..=64
        let total_size = 2_097_152i64;
        let part_size = total_size / 16;
        for fidx in 1..=4i64 {
            let sid = ((fidx * 13) % 50) + 1;
            let sender = format!("poster{sid:03}@test.invalid");
            let fname = format!("archive_bundle_{fidx:02}.bin");
            let subj = format!("[Audit Archive {fidx:02}] \"{fname}\" yEnc (1/16)");
            let ts = BASE_EPOCH + 30_000_000 + fidx;
            let fid = next_file_id;
            ins_file.execute(params![fid, "archives", fname, "bin", sender, subj, ts, total_size, 0i64]).unwrap();
            ins_fg.execute(params![4i64, 2i64, fid, ts]).unwrap();
            group_file_counts[4][2] += 1;
            next_file_id += 1;
            for part in 1..=16i64 {
                let num = (fidx - 1) * 16 + part;
                let msgid = format!("<sim-archives-{num}@audit.test.invalid>");
                let psubj = format!("[Audit Archive {fidx:02}] \"{fname}\" yEnc ({part}/16)");
                let start = (part - 1) * part_size;
                let end = if part == 16 { total_size } else { start + part_size };
                ins_art.execute(params![next_article_id, msgid, psubj, sender, ts, part_size, sid]).unwrap();
                ins_loc.execute(params![next_location_id, next_article_id, 4i64, num, ts]).unwrap();
                ins_seg.execute(params![next_segment_id, fid, next_article_id, part, start, end]).unwrap();
                if rocks.is_some() {
                    put_article_id(&mut r_batch, &msgid, next_article_id);
                    r_batch_count += 1;
                }
                next_article_id += 1;
                next_location_id += 1;
                next_segment_id += 1;
            }
        }
        group_art_num[4] = 100;

        // 64 single-part .nzb files in group 5 (kind 4 if schema >= 22 else kind 2)
        for num in 1..=64i64 {
            let sid = ((num * 13) % 50) + 1;
            let sender = format!("poster{sid:03}@test.invalid");
            let fname = format!("collection_{num:03}.nzb");
            let subj = format!("[Audit NZB {num:03}] \"{fname}\" yEnc (1/1)");
            let msgid = format!("<sim-nzbs-{num}@audit.test.invalid>");
            let ts = BASE_EPOCH + 30_000_000 + num;
            ins_art.execute(params![next_article_id, msgid, subj, sender, ts, 4_096i64, sid]).unwrap();
            ins_loc.execute(params![next_location_id, next_article_id, 5i64, num, ts]).unwrap();
            ins_file.execute(params![next_file_id, nzb_ctype, fname, "nzb", sender, subj, ts, 4_096i64, 1i64]).unwrap();
            ins_seg.execute(params![next_segment_id, next_file_id, next_article_id, 1i64, 0i64, 4_096i64]).unwrap();
            ins_fg.execute(params![5i64, nzb_kind, next_file_id, ts]).unwrap();
            if rocks.is_some() {
                put_article_id(&mut r_batch, &msgid, next_article_id);
                r_batch_count += 1;
            }
            group_file_counts[5][nzb_kind as usize] += 1;
            next_article_id += 1;
            next_location_id += 1;
            next_file_id += 1;
            next_segment_id += 1;
        }
        group_art_num[5] = 100;
        group_art_num[1] = 100;
        group_art_num[6] = 100;
    }
    conn.execute_batch("COMMIT;").unwrap();

    // Synthetic bulk loop: 200 articles per cycle -> 21 logical files per cycle.
    // 100M posts = 500,000 cycles -> 10.5M files, 100M articles, 100M locs, 100M segments.
    let target_posts = args.posts;
    let mut seeded_posts: u64 = (next_article_id - 1) as u64;
    let mut cycle_idx: u64 = 0;
    let mut tx_open = false;
    let mut tx_added: u64 = 0;
    let mut last_report = Instant::now();

    let mut ins_art = conn
        .prepare(
            "INSERT INTO articles(article_id, message_id, raw_subject, raw_sender, post_date_utc, post_date_raw, declared_bytes, sender_id)
             VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6, ?7)",
        )
        .unwrap();
    let mut ins_loc = conn
        .prepare(
            "INSERT INTO article_locations(location_id, article_id, epoch_id, article_number, observed_at_utc)
             VALUES (?1, ?2, ?3, ?4, ?5)",
        )
        .unwrap();
    let mut ins_file = conn
        .prepare(
            "INSERT INTO files(file_id, content_type, display_filename, extension, normalized_sender, normalized_subject, post_date_utc, known_bytes, completeness, availability, blake3_hex, created_revision, single_part)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'structurally_complete', 'available', NULL, 1, ?9)",
        )
        .unwrap();
    let mut ins_seg = conn
        .prepare(
            "INSERT INTO file_segments(segment_id, file_id, article_id, part_number, range_start, range_end, variant_id, crc32_valid)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, NULL)",
        )
        .unwrap();
    let mut ins_fg = conn
        .prepare(
            "INSERT INTO file_groups(group_id, kind, file_id, post_date_utc) VALUES (?1, ?2, ?3, ?4)",
        )
        .unwrap();
    let mut ins_set = conn
        .prepare(
            "INSERT INTO sets(set_id, title, content_type, user_confirmed, membership_locked, sequence_locked, set_tag, created_revision)
             VALUES (?1, ?2, ?3, 0, 0, 0, NULL, 1)",
        )
        .unwrap();
    let mut ins_sm = conn
        .prepare(
            "INSERT INTO set_members(membership_id, set_id, file_id, ordinal, origin, membership_revision)
             VALUES (?1, ?2, ?3, ?4, 'inferred', 1)",
        )
        .unwrap();
    let mut ins_sgk = conn
        .prepare("INSERT INTO set_group_keys(set_id, group_key) VALUES (?1, ?2)")
        .unwrap();

    // Spec per cycle (sum = 200 articles, 22 files):
    // 170 articles (85%) live in group 1 (`alt.binaries.test.massive`), remaining 30 (15%) spread across groups 2..=6.
    // (group_id, content_type, kind_code, ext, parts, count_files, bytes_per_part, is_obfuscated)
    let cycle_specs: [(i64, &str, i64, &str, i64, i64, i64, bool); 12] = [
        // Massive group (group 1): 170 articles (85%)
        (1, "photos", 0, "jpg", 1, 5, 320_000, false),       // 5
        (1, "photos", 0, "jpg", 4, 2, 350_000, false),       // 8
        (1, "videos", 1, "mp4", 25, 2, 700_000, false),      // 50
        (1, "videos", 1, "mkv", 20, 1, 700_000, false),      // 20
        (1, "archives", 2, "rar", 20, 4, 640_000, false),    // 80
        (1, nzb_ctype, nzb_kind, "nzb", 1, 2, 8_192, false), // 2
        (1, "unidentified", 3, "", 1, 5, 120_000, true),     // 5
        // Smaller groups (groups 2..=6): 30 articles (15%)
        (2, "photos", 0, "jpg", 1, 6, 320_000, false),       // 6
        (3, "videos", 1, "mp4", 8, 1, 700_000, false),       // 8
        (4, "archives", 2, "rar", 8, 1, 640_000, false),     // 8
        (5, nzb_ctype, nzb_kind, "nzb", 1, 4, 8_192, false), // 4
        (6, "unidentified", 3, "", 1, 4, 120_000, true),     // 4
    ];

    let sender_names: Vec<String> = (1..=5000i64)
        .map(|i| {
            if i <= 50 {
                format!("poster{i:03}@test.invalid")
            } else {
                format!("user{i:04}@test.invalid")
            }
        })
        .collect();
    let g_short = ["", "massive", "photos", "videos", "archives", "nzbs", "mixed"];
    let _ = args.massive_share_pct;

    let mut cur_photo_set: Option<i64> = None;
    let mut cur_photo_ord: i64 = 0;

    while seeded_posts < target_posts {
        if !tx_open {
            conn.execute_batch("BEGIN;").unwrap();
            tx_open = true;
            tx_added = 0;
        }

        let ts_base = BASE_EPOCH + ((cycle_idx as i64 * 17) % (730 * 86_400));
        for &(gid, ctype, kind, ext, parts, count_files, bpp, obf) in &cycle_specs {
            for f_local in 0..count_files {
                if seeded_posts >= target_posts {
                    break;
                }
                let sid = (((cycle_idx as i64) * 31 + f_local * 7 + gid * 11) % 5000) + 1;
                let sender = &sender_names[(sid - 1) as usize];
                let fid = next_file_id;
                let ts = ts_base + f_local * 3;
                let known_bytes = parts * bpp;
                let (fname, subj, ext_opt): (Option<String>, String, Option<&str>) = if obf {
                    let h = format!("{:016x}{:08x}", (fid as u64).wrapping_mul(0x9e3779b97f4a7c15u64), cycle_idx & 0xffffff);
                    (None, format!("{h} yEnc (1/1)"), None)
                } else {
                    let theme = match cycle_idx % 20 {
                        0 => "landscape",
                        1 => "architecture",
                        2 => "documentary",
                        3 => "concert",
                        4 => "wildlife",
                        5 => "astronomy",
                        6 => "archive",
                        7 => "tutorial",
                        8 => "travel",
                        9 => "science",
                        10 => "coastal",
                        11 => "mountain",
                        12 => "street",
                        13 => "classic",
                        14 => "studio",
                        15 => "festival",
                        16 => "timelapse",
                        17 => "robotics",
                        18 => "history",
                        _ => "sample",
                    };
                    let name = format!("{theme}_{}_{fid:08}.{ext}", g_short[gid as usize]);
                    let s = format!(
                        "[{theme} pack {:05}] \"{name}\" yEnc (1/{parts})",
                        cycle_idx / 10
                    );
                    (Some(name), s, Some(ext))
                };

                let single_part = if parts == 1 { 1i64 } else { 0i64 };
                ins_file
                    .execute(params![
                        fid,
                        ctype,
                        fname.as_deref(),
                        ext_opt,
                        sender,
                        subj,
                        ts,
                        known_bytes,
                        single_part
                    ])
                    .unwrap();
                ins_fg.execute(params![gid, kind, fid, ts]).unwrap();
                group_file_counts[gid as usize][kind as usize] += 1;
                next_file_id += 1;

                // Group half of photos into sets of 8 so grouped/set/threaded browsing is rich
                if ctype == "photos" && fid % 2 == 0 {
                    if cur_photo_set.is_none() || cur_photo_ord >= 8 {
                        let set_id = next_set_id;
                        next_set_id += 1;
                        let title = format!("Photo Collection {set_id:06}");
                        ins_set.execute(params![set_id, title, "photos"]).unwrap();
                        ins_sgk.execute(params![set_id, format!("photos:seed_{set_id}")]).unwrap();
                        cur_photo_set = Some(set_id);
                        cur_photo_ord = 0;
                    }
                    let set_id = cur_photo_set.unwrap();
                    cur_photo_ord += 1;
                    ins_sm
                        .execute(params![next_membership_id, set_id, fid, cur_photo_ord])
                        .unwrap();
                    next_membership_id += 1;
                }

                for p in 1..=parts {
                    if seeded_posts >= target_posts {
                        break;
                    }
                    group_art_num[gid as usize] += 1;
                    let anum = group_art_num[gid as usize];
                    let aid = next_article_id;
                    let msgid = format!("<s-{gid}-{aid}@audit.test.invalid>");
                    let start = (p - 1) * bpp;
                    let end = start + bpp;
                    ins_art
                        .execute(params![aid, msgid, subj, sender, ts, bpp, sid])
                        .unwrap();
                    ins_loc
                        .execute(params![next_location_id, aid, gid, anum, ts])
                        .unwrap();
                    ins_seg
                        .execute(params![next_segment_id, fid, aid, p, start, end])
                        .unwrap();
                    if rocks.is_some() {
                        put_article_id(&mut r_batch, &msgid, aid);
                        r_batch_count += 1;
                        if r_batch_count >= ROCKS_BATCH {
                            let state = format!("{owner_token}:{aid}");
                            r_batch.put(STATE_KEY, state.as_bytes());
                            rocks.as_ref().unwrap().write_opt(std::mem::take(&mut r_batch), &r_opts).unwrap();
                            r_batch_count = 0;
                        }
                    }
                    next_article_id += 1;
                    next_location_id += 1;
                    next_segment_id += 1;
                    seeded_posts += 1;
                    tx_added += 1;
                }
            }
        }
        cycle_idx += 1;

        if tx_added >= TX_ARTICLES {
            conn.execute_batch("COMMIT;").unwrap();
            tx_open = false;
            if last_report.elapsed().as_secs() >= 10 {
                let elapsed = started.elapsed().as_secs_f64();
                let rate = seeded_posts as f64 / elapsed.max(0.001);
                eprintln!(
                    "seeded {seeded_posts}/{target_posts} posts ({:.1}%), files={}, sets={}, rate={:.0} posts/s, elapsed={elapsed:.1}s",
                    (seeded_posts as f64 / target_posts as f64) * 100.0,
                    next_file_id - 1,
                    next_set_id - 1,
                    rate
                );
                last_report = Instant::now();
            }
        }
    }
    if tx_open {
        conn.execute_batch("COMMIT;").unwrap();
    }
    drop(ins_art);
    drop(ins_loc);
    drop(ins_file);
    drop(ins_seg);
    drop(ins_fg);
    drop(ins_set);
    drop(ins_sm);
    drop(ins_sgk);

    let last_article_id = next_article_id - 1;
    let last_file_id = next_file_id - 1;

    // Flush remaining RocksDB batch & compact message-index
    if let Some(db) = rocks.take() {
        let state = format!("{owner_token}:{last_article_id}");
        r_batch.put(STATE_KEY, state.as_bytes());
        db.write_opt(r_batch, &r_opts).unwrap();
        eprintln!("flushing & compacting RocksDB message-index...");
        db.flush().unwrap();
        db.compact_range::<&[u8], &[u8]>(None, None);
        drop(db);
    }

    // Metadata tables
    conn.execute_batch("BEGIN;").unwrap();
    for gid in 1..=6usize {
        for kind in 0..5usize {
            let cnt = group_file_counts[gid][kind];
            if cnt > 0 {
                conn.execute(
                    "INSERT INTO group_file_counts(group_id, kind, file_count) VALUES (?1, ?2, ?3)",
                    params![gid as i64, kind as i64, cnt],
                )
                .unwrap();
            }
        }
        conn.execute(
            "INSERT INTO crawl_ranges(epoch_id, range_start, range_end, state, updated_at_utc)
             VALUES (?1, 1, ?2, 'processed', unixepoch())",
            params![gid as i64, group_art_num[gid]],
        )
        .unwrap();
    }
    conn.execute(
        "UPDATE monotonic_id_floors SET next_id = ?1 WHERE entity_kind = 'set_id'",
        params![next_set_id],
    )
    .unwrap();
    conn.execute(
        "UPDATE monotonic_id_floors SET next_id = ?1 WHERE entity_kind = 'membership_id'",
        params![next_membership_id],
    )
    .unwrap();
    conn.execute(
        "UPDATE grouping_progress SET after_file_id = ?1 WHERE id = 1",
        params![last_file_id],
    )
    .unwrap();
    conn.execute(
        "UPDATE catalog_meta SET catalog_revision = 10, policy_generation = 1 WHERE id = 1",
        [],
    )
    .unwrap();
    conn.execute_batch("COMMIT;").unwrap();

    eprintln!("building FTS5 index (files_fts)...");
    let t_fts = Instant::now();
    conn.execute_batch("INSERT INTO files_fts(files_fts) VALUES('rebuild');")
        .expect("rebuild fts");
    eprintln!("FTS5 built in {:.1}s", t_fts.elapsed().as_secs_f64());

    // When seeding an older schema (<22), also add a couple of legacy archive policy rules
    // and a saved search targeting `.nzb` inside `archives` so upgrade tests verify rule migration.
    if !has_nzb_type {
        conn.execute_batch("BEGIN;").unwrap();
        conn.execute(
            "INSERT INTO policy_rules(axis, target_kind, target_id, predicate_json, enabled, rule_revision)
             VALUES ('hide', 'predicate', NULL, '{\"node\":\"leaf\",\"value\":{\"op\":\"eq\",\"field\":\"content_type\",\"value\":\"archives\"}}', 1, 1),
                    ('protect', 'predicate', NULL, '{\"node\":\"leaf\",\"value\":{\"op\":\"eq\",\"field\":\"extension\",\"value\":\"nzb\"}}', 1, 1)",
            [],
        )
        .expect("insert legacy policy rules");
        conn.execute_batch("COMMIT;").unwrap();
    }

    eprintln!("recreating {} indexes & triggers...", saved_objs.len());
    let t_idx = Instant::now();
    for obj in &saved_objs {
        if obj.obj_type == "index" {
            conn.execute_batch(&obj.sql)
                .unwrap_or_else(|e| panic!("recreate index {} failed: {e}", obj.name));
        }
    }
    for obj in &saved_objs {
        if obj.obj_type == "trigger" {
            conn.execute_batch(&obj.sql)
                .unwrap_or_else(|e| panic!("recreate trigger {} failed: {e}", obj.name));
        }
    }
    eprintln!("indexes & triggers recreated in {:.1}s", t_idx.elapsed().as_secs_f64());

    eprintln!("running ANALYZE...");
    let t_an = Instant::now();
    conn.execute_batch("ANALYZE;").expect("analyze");
    eprintln!("ANALYZE finished in {:.1}s", t_an.elapsed().as_secs_f64());

    // Switch back to production pragmas required by BinDiggity on a fresh connection.
    conn.execute_batch("PRAGMA locking_mode = NORMAL; PRAGMA foreign_keys = ON;")
        .expect("restore locking mode");
    drop(conn);
    let conn2 = Connection::open(&db_path).expect("reopen sqlite for WAL");
    conn2
        .execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = FULL;
             PRAGMA wal_checkpoint(TRUNCATE);",
        )
        .expect("restore WAL/FULL pragmas");
    drop(conn2);

    // Only ensure subdirectories exist when running standalone without app pre-init.
    for sub in ["runtime", "downloads", "cache", "backups", "scratch", "logs"] {
        let p = args.out.join(sub);
        if !p.exists() {
            fs::create_dir_all(&p).unwrap();
        }
    }

    let db_bytes = fs::metadata(&db_path).map(|m| m.len()).unwrap_or(0);
    let msg_bytes = dir_bytes(&msg_dir);
    let total_sec = started.elapsed().as_secs_f64();
    println!(
        "{{\"ok\":true,\"posts\":{seeded_posts},\"files\":{last_file_id},\"sets\":{},\"db_bytes\":{db_bytes},\"message_index_bytes\":{msg_bytes},\"elapsed_sec\":{total_sec:.2},\"message_index_built\":{}}}",
        next_set_id - 1,
        !args.skip_message_index
    );
}

fn dir_bytes(path: &Path) -> u64 {
    if !path.exists() {
        return 0;
    }
    let mut total = 0u64;
    let mut stack = vec![path.to_path_buf()];
    while let Some(p) = stack.pop() {
        if let Ok(entries) = fs::read_dir(&p) {
            for e in entries.flatten() {
                if let Ok(m) = e.metadata() {
                    if m.is_file() {
                        total += m.len();
                    } else if m.is_dir() {
                        stack.push(e.path());
                    }
                }
            }
        }
    }
    total
}
