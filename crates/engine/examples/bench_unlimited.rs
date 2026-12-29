//! Catalog benchmark for `--backend sqlite` (native SQLite) and `--backend hybrid`
//! (SQLite hot catalog plus RocksDB cold store, see `mod hybrid`). Storage and row
//! counts describe the initial corpus before the concurrency and removal probes.
//! Peak is the largest observed sum of catalog.db, -wal and -shm (and, for hybrid,
//! the cold-store directory) after commits and maintenance operations.
#![recursion_limit = "256"]
use bindiggity_contracts::{
    AttributeKey, ContentType, ContractError, EpochId, FieldPredicate, GroupId, MemberExpr,
    NullOrdering, Projection, QueryAst, QueryScope, SortDirection, SortKey,
};
use bindiggity_engine::{
    catalog::{
        AggregateWait, CatalogRuntimeConfig, CrawlCandidate, FileBrowseRequest, MAX_INGEST_BATCH,
        SqliteCatalog,
        threaded::{
            ThreadGroupKey, ThreadLevelSpec, ThreadNodesRequest, ThreadPathSegment, ThreadSortBy,
        },
    },
    jobs::crawl::isolate_unresolved_subranges,
    nzb::import_nzb_into_catalog,
    policies::PolicyEngine,
};
use serde_json::{Value, json};
use std::{
    env,
    fmt::Write as _,
    fs, io,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
const SAMPLES: usize = 20;

struct Options {
    scale: u64,
    profile: String,
    ram_budget_gib: u32,
    backend: String,
    page_size: u32,
    batch_size: usize,
    workers: usize,
    dir: PathBuf,
    keep_dir: bool,
    /// Print read and disk figures each time the catalog reaches 1, 2 or 5 times a power of ten.
    growth: bool,
    skip_removal: bool,
    /// Time first requests, exact counts and removal steps on a catalog that already exists.
    probe: Option<PathBuf>,
}

impl Options {
    fn parse() -> Result<Self> {
        let mut options = Self {
            scale: 100_000,
            profile: "mixed".into(),
            ram_budget_gib: 8,
            backend: "sqlite".into(),
            page_size: 4096,
            batch_size: 5000,
            workers: 1,
            dir: env::temp_dir(),
            keep_dir: false,
            growth: false,
            skip_removal: false,
            probe: None,
        };
        let mut args = env::args().skip(1);
        while let Some(flag) = args.next() {
            if flag == "--keep-dir" {
                options.keep_dir = true;
                continue;
            }
            if flag == "--growth" {
                options.growth = true;
                continue;
            }
            if flag == "--skip-removal" {
                options.skip_removal = true;
                continue;
            }
            let value = args
                .next()
                .ok_or_else(|| format!("missing value for {flag}"))?;
            match flag.as_str() {
                "--scale" => {
                    options.scale = match value.as_str() {
                        "100k" => 100_000,
                        "1m" => 1_000_000,
                        "10m" => 10_000_000,
                        "100m" => 100_000_000,
                        _ => value.parse()?,
                    }
                }
                "--profile" if matches!(value.as_str(), "mixed" | "multipart" | "opaque") => {
                    options.profile = value
                }
                "--ram-budget-gib" if matches!(value.as_str(), "8" | "16") => {
                    options.ram_budget_gib = value.parse()?
                }
                "--backend" if matches!(value.as_str(), "sqlite" | "hybrid") => {
                    options.backend = value
                }
                "--page-size" if matches!(value.as_str(), "4096" | "8192") => {
                    options.page_size = value.parse()?
                }
                "--workers" if matches!(value.as_str(), "1" | "2" | "4" | "8") => {
                    options.workers = value.parse()?
                }
                "--batch-size" => {
                    options.batch_size = value.parse::<usize>()?.clamp(1, MAX_INGEST_BATCH)
                }
                "--dir" => options.dir = PathBuf::from(value),
                "--probe" => options.probe = Some(PathBuf::from(value)),
                _ => return Err(format!("invalid argument {flag} {value}").into()),
            }
        }
        if !(1..=i64::MAX as u64 / 2).contains(&options.scale) {
            return Err("scale is outside the supported article number range".into());
        }
        Ok(options)
    }
}

// SplitMix64's counter permutation gives stable IDs independent of batching.
fn random(mut n: u64) -> u64 {
    n = n.wrapping_add(0x9e3779b97f4a7c15);
    n = (n ^ (n >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    n = (n ^ (n >> 27)).wrapping_mul(0x94d049bb133111eb);
    n ^ (n >> 31)
}

fn article_number(i: u64) -> u64 {
    1 + i + i / 91 + i / 997
}

fn candidate(profile: &str, i: u64) -> CrawlCandidate {
    let (offset, parts, readable) = match profile {
        "multipart" => (i % 25, 25, true),
        "mixed" if i % 100 < 50 => (i % 25, 25, true),
        // 141 pairs and 718 singletons per 1000 observations.
        "opaque" if i % 1000 < 282 => (i % 2, 2, false),
        _ => (0, 1, false),
    };
    let first = i - offset;
    let filename = readable.then(|| format!("Coastal Survey {first:09}.jpg"));
    let base = filename
        .clone()
        .unwrap_or_else(|| format!("{:016x}", random(first)));
    let raw_subject = if readable {
        format!("\"{base}\" yEnc ({}/{parts})", offset + 1)
    } else {
        base.clone()
    };
    let bytes = 128_000 + (random(first) % 512_000) as i64;
    let message = format!(
        "<{:016x}{:016x}{:010x}@bench.invalid>",
        random(i),
        random(i ^ 0x1234),
        random(i ^ 0xabcd) & 0xffffffffff
    );
    CrawlCandidate {
        message_id: Some(message),
        raw_subject,
        base_subject: base,
        sender: Some(format!("poster-{}@bench.invalid", first % 97)),
        post_date_utc: Some(1_700_000_000 + i as i64),
        declared_bytes: Some(bytes),
        article_number: article_number(i) as i64,
        observed_at_utc: 1_700_000_001 + i as i64,
        filename,
        content_type: if readable {
            ContentType::Photos
        } else {
            ContentType::Unidentified
        },
        part_number: offset as i64 + 1,
        total_parts: parts,
        range_start: offset as i64 * bytes,
        range_end: (offset as i64 + 1) * bytes - 1,
    }
}

#[derive(Default)]
struct CorpusStats {
    duplicates: usize,
    crossposts: usize,
    nzb_first: usize,
    malformed: usize,
    peak: u64,
}

#[derive(Clone, Copy)]
struct Footprint {
    db: u64,
    wal: u64,
    shm: u64,
}

impl Footprint {
    fn measure(dir: &Path) -> io::Result<Self> {
        fn sidecar(path: PathBuf) -> io::Result<u64> {
            match fs::metadata(path) {
                Ok(m) => Ok(m.len()),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(0),
                Err(e) => Err(e),
            }
        }
        Ok(Self {
            db: fs::metadata(dir.join("catalog.db"))?.len(),
            wal: sidecar(dir.join("catalog.db-wal"))?,
            shm: sidecar(dir.join("catalog.db-shm"))?,
        })
    }
    fn total(self) -> u64 {
        self.db + self.wal + self.shm
    }
}

struct Batch {
    rows: Vec<CrawlCandidate>,
    ranges: Vec<(u64, u64, &'static str)>,
    nzb: String,
    malformed: usize,
}

impl Batch {
    fn new(profile: &str, start: u64, end: u64) -> Self {
        let mut rows = Vec::with_capacity((end - start) as usize);
        let mut bad = Vec::new();
        let mut nzb = String::new();
        for i in start..end {
            let row = candidate(profile, i);
            if i.is_multiple_of(1000) {
                let id = row.message_id.as_deref().unwrap().trim_matches(['<', '>']);
                write!(nzb, r#"<file poster="{}" date="{}" subject="{}"><groups><group>alt.bench</group></groups><segments><segment bytes="{}" number="1">{id}</segment></segments></file>"#,
                    row.sender.as_deref().unwrap(), row.observed_at_utc, row.raw_subject.replace('"', "&quot;"), row.declared_bytes.unwrap()).unwrap();
            }
            if i > 0 && i.is_multiple_of(997) {
                // This numbered OVER line was malformed. Other missing numbers are server holes.
                bad.push(article_number(i) - 1);
            }
            rows.push(row);
        }
        let lo = if start == 0 {
            1
        } else {
            article_number(start - 1) + 1
        };
        Self {
            rows,
            ranges: isolate_unresolved_subranges(lo, article_number(end - 1), &bad),
            nzb,
            malformed: bad.len(),
        }
    }

    fn ingest(
        &self,
        cat: &SqliteCatalog,
        primary: EpochId,
        second: EpochId,
        start: u64,
        stats: &mut CorpusStats,
    ) -> Result<()> {
        if !self.nzb.is_empty() {
            let xml = format!("<nzb>{}</nzb>", self.nzb);
            stats.nzb_first +=
                import_nzb_into_catalog(cat, xml.as_bytes(), None)?.imported_segments;
        }
        cat.ingest_crawl_subranges(primary, &self.ranges, &self.rows)?;
        stats.malformed += self.malformed;
        // The crawl meets some articles again, and others in a second newsgroup.
        for (epoch, salt, percent) in [(primary, 202, 2), (second, 303, 3)] {
            let again: Vec<_> = (start..)
                .zip(&self.rows)
                .filter(|(i, _)| random(i ^ salt) % 100 < percent)
                .map(|(_, row)| row.clone())
                .collect();
            let counts = cat.ingest_crawl_subranges(epoch, &self.ranges, &again)?;
            stats.duplicates += counts.ignored;
            stats.crossposts += counts.inserted;
        }
        Ok(())
    }
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

fn percentile(samples: &[Duration], pct: usize) -> f64 {
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    ms(sorted[(pct * sorted.len()).div_ceil(100) - 1])
}

fn cancel_ack(cat: &SqliteCatalog) -> Result<Duration> {
    let reader = cat.checkout_reader()?;
    let interrupt = reader.interrupt_handle();
    let (start, started) = mpsc::channel();
    reader.create_scalar_function(
        "bench_scan_started",
        0,
        rusqlite::functions::FunctionFlags::SQLITE_UTF8,
        move |_| {
            let _ = start.send(());
            Ok(0i64)
        },
    )?;
    thread::scope(|scope| -> Result<Duration> {
        let scan = scope.spawn(move || -> Result<Instant> {
            let query = reader.query_row(
                "WITH RECURSIVE scan(n) AS (SELECT bench_scan_started()
                UNION ALL SELECT n+1 FROM scan WHERE n<1000000000) SELECT sum(n) FROM scan",
                [],
                |r| r.get::<_, i64>(0),
            );
            let ack = Instant::now();
            if query.err().and_then(|e| e.sqlite_error_code())
                != Some(rusqlite::ErrorCode::OperationInterrupted)
            {
                return Err("scan did not acknowledge SQLITE_INTERRUPT".into());
            }
            reader.remove_function("bench_scan_started", 0)?;
            Ok(ack)
        });
        started.recv_timeout(Duration::from_secs(5))?;
        let sent = Instant::now();
        interrupt.interrupt();
        Ok(scan.join().expect("scan panicked")? - sent)
    })
}

struct ReadMetrics {
    browse: Vec<Duration>,
    next_page: Vec<Duration>,
    /// One evaluation of the whole newsgroup, which requests do not wait for.
    count: Duration,
    expand: Vec<Duration>,
    commits: u64,
    peak: u64,
}

fn read_under_ingest(
    cat: &SqliteCatalog,
    group: GroupId,
    epoch: EpochId,
    options: &Options,
    dir: &Path,
) -> Result<ReadMetrics> {
    let (_, rules) = PolicyEngine(cat).query_predicate_rules()?;
    let ast = QueryAst {
        semantic_version: 1,
        content_type: if options.profile == "opaque" {
            ContentType::Unidentified
        } else {
            ContentType::Photos
        },
        projection: Projection::Files,
        scope: QueryScope::Group(group),
        set_gate: None,
        member_selector: None,
        hierarchy_keys: vec![],
        sort_keys: vec![],
        include_singletons_in_sets: false,
        hide_known_incomplete: false,
        evaluated_at_utc_secs: 1_700_000_000,
        timezone_offset_secs: 0,
        page_size: 50,
    };
    let request = FileBrowseRequest {
        ast: &ast,
        search_phrase: None,
        max_crosspost_groups: None,
        branch: None,
        cursor: None,
    };
    // What the HTTP handlers use.
    let wait = AggregateWait::default();
    let mut tree = ThreadNodesRequest {
        scope: ast.scope.clone(),
        content_type: Some(ast.content_type),
        member_selector: None,
        search_phrase: None,
        max_crosspost_groups: None,
        hide_known_incomplete: false,
        evaluated_at_utc_secs: ast.evaluated_at_utc_secs,
        timezone_offset_secs: 0,
        levels: vec![ThreadLevelSpec {
            key: ThreadGroupKey::Extension,
            sort_by: ThreadSortBy::Count,
            direction: SortDirection::Desc,
        }],
        path: vec![],
        leaf_sort_keys: vec![],
        cursor: None,
        page_size: Some(50),
        within: vec![],
    };
    let counting = Instant::now();
    let root = cat.query_thread_nodes(&tree, &rules)?;
    let count = counting.elapsed();
    let branch = root
        .branches
        .first()
        .ok_or("missing thread branch in benchmark corpus")?;
    tree.path.push(ThreadPathSegment {
        key: branch.key,
        value: branch.value.clone(),
        set_id: branch.set_id,
    });
    if cat.browse_files(request, wait)?.items.is_empty()
        || cat.browse_thread_nodes(&tree, wait)?.files.is_empty()
    {
        return Err("cannot warm browse or thread expansion on an empty result".into());
    }
    let commits = AtomicU64::new(0);
    thread::scope(|scope| -> Result<ReadMetrics> {
        let (ready, started) = mpsc::channel();
        let (stop, stopped) = mpsc::channel::<()>();
        let completed = &commits;
        let writer = scope.spawn(move || -> Result<u64> {
            let mut next = options.scale.next_multiple_of(100);
            let size = options.batch_size.min(32) as u64;
            let mut peak = 0;
            while matches!(stopped.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                let rows: Vec<_> = (next..next + size).map(|i| candidate("mixed", i)).collect();
                cat.ingest_crawl_batch(
                    epoch,
                    article_number(next),
                    article_number(next + size - 1),
                    "processed",
                    &rows,
                )?;
                next += size;
                peak = peak.max(Footprint::measure(dir)?.total());
                if completed.fetch_add(1, Ordering::SeqCst) == 0 {
                    ready.send(())?;
                }
            }
            Ok(peak)
        });
        let probes = (|| -> Result<_> {
            started.recv()?;
            let mut browse = Vec::with_capacity(SAMPLES);
            let mut next_page = Vec::with_capacity(SAMPLES);
            let mut expand = Vec::with_capacity(SAMPLES);
            let first_commit = commits.load(Ordering::SeqCst);
            for _ in 0..SAMPLES {
                let start = Instant::now();
                let page = cat.browse_files(request, wait)?;
                browse.push(start.elapsed());
                let start = Instant::now();
                cat.browse_files(
                    FileBrowseRequest {
                        cursor: page.next_cursor.as_deref(),
                        ..request
                    },
                    wait,
                )?;
                next_page.push(start.elapsed());
                let start = Instant::now();
                cat.browse_thread_nodes(&tree, wait)?;
                expand.push(start.elapsed());
            }
            Ok((
                browse,
                next_page,
                expand,
                commits.load(Ordering::SeqCst) - first_commit,
            ))
        })();
        drop(stop);
        let peak = writer.join().expect("writer panicked")?;
        let (browse, next_page, expand, commits) = probes?;
        if commits == 0 {
            return Err("reader probe did not overlap additional writer commits".into());
        }
        Ok(ReadMetrics {
            browse,
            next_page,
            count,
            expand,
            commits,
            peak,
        })
    })
}

fn is_growth_step(articles: u64) -> bool {
    let mut step = 1_000_000;
    while step < articles {
        step *= 10;
    }
    [1, 2, 5].iter().any(|n| articles == step / 10 * n) || articles == step
}

fn directory_bytes(dir: &Path) -> io::Result<u64> {
    fs::read_dir(dir)?
        .map(|entry| Ok(entry?.metadata()?.len()))
        .sum()
}

/// Page times for the ways a person reads a newsgroup, with no crawl running.
fn growth_reads(cat: &SqliteCatalog, group: GroupId) -> Result<Value> {
    let base = |content_type, sort: Option<AttributeKey>| QueryAst {
        semantic_version: 1,
        content_type,
        projection: Projection::Files,
        scope: QueryScope::Group(group),
        set_gate: None,
        member_selector: None,
        hierarchy_keys: vec![],
        sort_keys: sort
            .map(|field| SortKey {
                field,
                direction: SortDirection::Desc,
                null_ordering: NullOrdering::UnknownLast,
            })
            .into_iter()
            .collect(),
        include_singletons_in_sets: false,
        hide_known_incomplete: false,
        evaluated_at_utc_secs: 1_700_000_000,
        timezone_offset_secs: 0,
        page_size: 50,
    };
    let newest = Some(AttributeKey::PostDateUtc);
    let mut one_sender = base(ContentType::Photos, newest);
    one_sender.member_selector = Some(MemberExpr::Leaf(FieldPredicate::Eq {
        field: AttributeKey::Sender,
        value: "poster-50@bench.invalid".into(),
    }));
    let cases = [
        ("photos_newest", base(ContentType::Photos, newest), None),
        (
            "photos_largest",
            base(ContentType::Photos, Some(AttributeKey::SizeBytes)),
            None,
        ),
        (
            "unidentified_newest",
            base(ContentType::Unidentified, newest),
            None,
        ),
        ("one_sender", one_sender, None),
        (
            "search_common_word",
            base(ContentType::Photos, newest),
            Some("survey"),
        ),
        (
            "search_one_file",
            base(ContentType::Photos, newest),
            Some("000100000"),
        ),
    ];
    let mut out = json!({});
    for (name, ast, search_phrase) in &cases {
        let mut pages = Vec::with_capacity(SAMPLES);
        let mut cursor = None;
        let mut empty = 0;
        let request = FileBrowseRequest {
            ast,
            search_phrase: *search_phrase,
            max_crosspost_groups: None,
            branch: None,
            cursor: None,
        };
        // From the first request to its exact count, which the page does not wait for.
        let counting = Instant::now();
        cat.browse_files(request, AggregateWait::default())?;
        out[format!("{name}_first_ms")] = json!(ms(counting.elapsed()));
        let long = Duration::from_secs(3600);
        let (_, summary) = cat.browse_summary(
            request,
            AggregateWait {
                small: long,
                large: long,
            },
        )?;
        // While a crawl runs, a costly count is refreshed only now and then, and the page
        // shows the last one. Only a count of this very revision is a measurement.
        if summary.total_is_exact {
            out[format!("{name}_count_ms")] = json!(ms(counting.elapsed()));
            out[format!("{name}_total")] = json!(summary.total);
        }
        for _ in 0..SAMPLES {
            let started = Instant::now();
            // A page can come back empty with a cursor. The interface then asks again.
            loop {
                let page = cat.browse_files(
                    FileBrowseRequest {
                        cursor: cursor.as_deref(),
                        ..request
                    },
                    AggregateWait::default(),
                )?;
                empty += usize::from(page.items.is_empty());
                cursor = page.next_cursor;
                if !page.items.is_empty() || cursor.is_none() {
                    break;
                }
            }
            pages.push(started.elapsed());
        }
        out[format!("{name}_p95_ms")] = json!(percentile(&pages, 95));
        out[format!("{name}_empty_replies")] = json!(empty);
    }
    Ok(out)
}

fn benchmark(options: &Options, dir: &Path) -> Result<Value> {
    let config = CatalogRuntimeConfig {
        page_size: options.page_size,
        reader_cache_kib: 4096 * options.ram_budget_gib,
        writer_cache_kib: 8192 * options.ram_budget_gib,
        ..CatalogRuntimeConfig::default()
    };
    let cat = SqliteCatalog::open_with_config(dir, config)?;
    let (_, group, primary) =
        cat.ensure_provider_group_epoch("bench", "bench.invalid", 563, "alt.bench")?;
    let (_, _, second) =
        cat.ensure_provider_group_epoch("bench", "bench.invalid", 563, "alt.bench.cross")?;
    for (axis, sender) in [("hide", 7), ("block", 11)] {
        let expr = MemberExpr::Leaf(FieldPredicate::Eq {
            field: AttributeKey::Sender,
            value: format!("poster-{sender}@bench.invalid"),
        });
        PolicyEngine(&cat).create_rule(
            axis,
            "predicate",
            None,
            Some(&serde_json::to_string(&expr)?),
        )?;
    }
    let mut stats = CorpusStats::default();
    let mut start = Instant::now();
    let mut generating = Duration::ZERO;
    let mut last_growth = (0, Duration::ZERO);
    let mut offset = 0;
    let last = loop {
        let end = (offset + options.batch_size as u64).min(options.scale);
        let generate = Instant::now();
        let batch = Batch::new(&options.profile, offset, end);
        generating += generate.elapsed();
        batch.ingest(&cat, primary, second, offset, &mut stats)?;
        stats.peak = stats.peak.max(Footprint::measure(dir)?.total());
        if end / 1_000_000 != offset / 1_000_000 {
            eprintln!("{end} articles after {:.0?}", start.elapsed());
        }
        if options.growth && end >= 1_000_000 && is_growth_step(end) {
            let probing = Instant::now();
            let stored = start.elapsed() - generating;
            let rate = (end - last_growth.0) as f64 / (stored - last_growth.1).as_secs_f64();
            last_growth = (end, stored);
            let mut row = growth_reads(&cat, group)?;
            row["articles"] = json!(end);
            row["store_rate_since_last"] = json!(rate.round());
            row["bytes_per_article"] = json!(Footprint::measure(dir)?.total() as f64 / end as f64);
            row["message_index_bytes_per_article"] =
                json!(directory_bytes(&dir.join("message-index"))? as f64 / end as f64);
            println!("BENCH_GROWTH_JSON:{row}");
            // The clock covers storing, not these reads.
            start += probing.elapsed();
        }
        if end == options.scale {
            break batch;
        }
        offset = end;
    };
    let ingest_elapsed = start.elapsed();
    let (article_count, file_count): (i64, i64) = cat.checkout_reader()?.query_row(
        "SELECT (SELECT count(*) FROM articles), (SELECT count(*) FROM files)",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if article_count != options.scale as i64 {
        return Err(format!(
            "expected {} distinct articles, got {article_count}",
            options.scale
        )
        .into());
    }
    let dbstat_bytes: u64 = cat.dbstat_bytes()?.iter().map(|(_, bytes)| bytes).sum();
    let sizes = Footprint::measure(dir)?;
    let start = Instant::now();
    let replay = cat.ingest_crawl_subranges(primary, &last.ranges, &last.rows)?;
    let duplicate_replay_ms = ms(start.elapsed());
    if replay.ignored != last.rows.len() {
        return Err("duplicate-only replay changed catalog data".into());
    }
    let after = Footprint::measure(dir)?;
    stats.peak = stats.peak.max(after.total());
    let reads = read_under_ingest(&cat, group, second, options, dir)?;
    let mut cancel = Vec::with_capacity(SAMPLES);
    for _ in 0..SAMPLES {
        cancel.push(cancel_ack(&cat)?);
    }

    if options.skip_removal {
        return Ok(
            json!({"scale": options.scale, "ingest_elapsed_ms": ms(ingest_elapsed),
            "generate_ms": ms(generating), "peak_bytes": stats.peak,
            "warm_browse_p95_ms": percentile(&reads.browse, 95),
            "next_page_p95_ms": percentile(&reads.next_page, 95),
            "thread_expand_p95_ms": percentile(&reads.expand, 95),
            "background_count_ms": ms(reads.count)}),
        );
    }
    // Remove the fixed primary corpus. Cross-posts must survive in the other group.
    let start = Instant::now();
    let removal = cat.execute_group_removal(group, false, false)?;
    let group_removal_ms = ms(start.elapsed());
    stats.peak = stats
        .peak
        .max(reads.peak)
        .max(Footprint::measure(dir)?.total());
    let start = Instant::now();
    let checkpoint = cat.checkpoint_passive()?;
    let checkpoint_passive_ms = ms(start.elapsed());
    stats.peak = stats.peak.max(Footprint::measure(dir)?.total());
    Ok(json!({
        "backend":options.backend, "scale":options.scale, "profile":options.profile, "ram_budget_gib":options.ram_budget_gib,
        "page_size":options.page_size, "batch_size":options.batch_size, "workers":options.workers,
        "net_new_articles":article_count, "duplicate_observations":stats.duplicates,
        "crosspost_observations":stats.crossposts, "nzb_first_arrivals":stats.nzb_first,
        "malformed_overview_rows":stats.malformed, "article_holes":article_number(options.scale-1)-options.scale-stats.malformed as u64,
        "ingest_elapsed_ms":ms(ingest_elapsed), "generate_ms":ms(generating), "sustained_articles_per_sec":article_count as f64 / ingest_elapsed.as_secs_f64(),
        "db_bytes":sizes.db, "wal_bytes":sizes.wal, "shm_bytes":sizes.shm, "total_bytes":sizes.total(),
        "bytes_per_article":sizes.total() as f64 / article_count as f64, "peak_bytes":stats.peak,
        "file_count":file_count, "article_count":article_count, "dbstat_allocated_bytes":dbstat_bytes,
        "duplicate_replay_ms":duplicate_replay_ms, "duplicate_replay_count":replay.ignored,
        "duplicate_wal_growth_bytes":after.wal.saturating_sub(sizes.wal),
        "warm_browse_p50_ms":percentile(&reads.browse,50), "warm_browse_p95_ms":percentile(&reads.browse,95),
        "next_page_p50_ms":percentile(&reads.next_page,50), "next_page_p95_ms":percentile(&reads.next_page,95),
        "background_count_ms":ms(reads.count),
        "thread_expand_p50_ms":percentile(&reads.expand,50), "thread_expand_p95_ms":percentile(&reads.expand,95),
        "background_commits":reads.commits, "cancel_ack_p95_ms":percentile(&cancel,95),
        "group_removal_ms":group_removal_ms, "group_removal_deleted_files":removal.deleted_files,
        "group_removal_shared_files_preserved":removal.shared_files_preserved,
        "checkpoint_passive_ms":checkpoint_passive_ms, "wal_frames":checkpoint.wal_frames, "checkpointed_frames":checkpoint.checkpointed_frames,
    }))
}

/// Hybrid backend: promoted multipart files in SQLite (`<dir>/hot`), every
/// article, location and segment in the cold store (`<dir>/cold`), and opaque
/// singletons left lazy in `cf_unpromoted`. All writes are batched through
/// `HybridCoordinator` lookups and commits. The coordinator owns its cold store
/// privately, so drain and block-cache counters come from the same store
/// reopened between the ingest and read phases.
mod hybrid {
    use super::{
        Batch, Footprint, Options, Result, SAMPLES, article_number, cancel_ack, candidate, ms,
        percentile, random,
    };
    use bindiggity_cold_store::{
        ColdStore, ColdStoreBudget, ColdStoreConfig,
        cf::Family,
        codec::{
            Article, ArticleLocationKey, ArticleSegmentKey, Codec, Crc32Valid, Location,
            LocationKey, Segment, SegmentKey, Unpromoted, UnpromotedKey,
        },
    };
    use bindiggity_contracts::{ContractError, EpochId, FileId};
    use bindiggity_engine::catalog::{
        CatalogRuntimeConfig, CrawlCandidate, SqliteCatalog,
        hybrid_coordinator::{
            ColdMutation, CrawlSubrange, HybridCoordinator, IdKind, PromotedFile,
            StagedBatchPayload,
        },
        hybrid_removal::{
            advance_group_retirement_batch, begin_group_retirement, finalize_group_retirement,
        },
        lazy_singleton::{
            BrowsePosition, ScanLimits, read_article_cold, read_file_segments_cold,
            scan_unidentified_predicate,
        },
        lookup_tickets::{Coordinate, LookupResults, LookupTicket},
    };
    use serde_json::{Map, Value, json};
    use std::{
        collections::{BTreeMap, HashMap},
        fs, io,
        path::{Path, PathBuf},
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicU64, Ordering},
            mpsc,
        },
        thread,
        time::{Duration, Instant},
    };

    const DRAIN_POLL: Duration = Duration::from_millis(100);
    /// Pending bytes unchanged for this many polls count as settled.
    const DRAIN_FLAT_POLLS: u32 = 50;
    const DRAIN_TIMEOUT: Duration = Duration::from_secs(1800);
    const MULTIGET_SAMPLES: u64 = 200_000;
    const MULTIGET_CHUNK: usize = 1000;

    struct Dirs {
        hot: PathBuf,
        cold: PathBuf,
    }

    impl Dirs {
        fn hot_bytes(&self) -> io::Result<u64> {
            Ok(Footprint::measure(&self.hot)?.total())
        }
        fn cold_bytes(&self) -> io::Result<u64> {
            tree_bytes(&self.cold)
        }
        fn total(&self) -> io::Result<u64> {
            Ok(self.hot_bytes()? + self.cold_bytes()?)
        }
    }

    fn tree_bytes(path: &Path) -> io::Result<u64> {
        let entries = match fs::read_dir(path) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(e) => return Err(e),
        };
        let mut total = 0;
        for entry in entries {
            let entry = entry?;
            // Compaction deletes obsolete table files while this walk runs.
            let meta = match entry.metadata() {
                Ok(meta) => meta,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            total += if meta.is_dir() {
                tree_bytes(&entry.path())?
            } else {
                meta.len()
            };
        }
        Ok(total)
    }

    fn put(family: Family, key: impl Codec, value: impl Codec) -> ColdMutation {
        ColdMutation {
            family,
            key: key.encode(),
            value: Some(value.encode()),
        }
    }

    fn location(
        key: LocationKey,
        article_id: u64,
        location_id: u64,
        observed: i64,
    ) -> [ColdMutation; 3] {
        [
            put(
                Family::Loc,
                key.clone(),
                Location {
                    location_id,
                    article_id,
                    observed_at_utc: observed,
                },
            ),
            put(Family::LocById, location_id, key.clone()),
            put(
                Family::ArtLoc,
                ArticleLocationKey {
                    article_id,
                    location_id,
                },
                key,
            ),
        ]
    }

    fn article(row: &CrawlCandidate) -> Article {
        Article {
            message_id: row.message_id.as_ref().map(|m| m.as_bytes().to_vec()),
            raw_subject: row.raw_subject.as_bytes().to_vec(),
            sender_id: None,
            raw_sender: row.sender.as_ref().map(|s| s.as_bytes().to_vec()),
            post_date_utc: row.post_date_utc,
            post_date_raw: None,
            declared_bytes: row.declared_bytes.map(|b| b as u64),
            flags: 0,
        }
    }

    // created_revision is filled in from the publication the batch commits on.
    fn promoted_file(row: &CrawlCandidate, file_id: u64) -> PromotedFile {
        PromotedFile {
            file_id: file_id as i64,
            content_type: if row.filename.is_some() {
                "photos"
            } else {
                "unidentified"
            }
            .into(),
            display_filename: row.filename.clone(),
            extension: row
                .filename
                .as_ref()
                .and_then(|name| name.rsplit_once('.'))
                .map(|(_, ext)| ext.to_lowercase()),
            normalized_sender: row.sender.as_ref().map(|s| s.to_lowercase()),
            normalized_subject: Some(row.base_subject.to_lowercase()),
            post_date_utc: row.post_date_utc,
            known_bytes: row.declared_bytes.map(|b| b * i64::from(row.total_parts)),
            completeness: "unknown".into(),
            availability: "unknown".into(),
            blake3_hex: None,
            created_revision: 0,
        }
    }

    #[derive(Default)]
    struct IngestStats {
        articles: u64,
        promoted_files: u64,
        singletons: u64,
        duplicates: u64,
        crossposts: u64,
        conflicts: u64,
        commits: u64,
        lookup_keys: u64,
        lookups: Vec<Duration>,
        sample_file: Option<u64>,
    }

    struct Placed {
        article_id: u64,
        file_id: u64,
        promoted: bool,
    }

    type Tickets = Vec<(LookupTicket, LookupResults)>;

    struct Ingestor<'a> {
        c: &'a HybridCoordinator,
        workers: usize,
        /// First generator index of a multipart file -> its permanent file ID,
        /// for files whose parts straddle a batch boundary.
        open_files: HashMap<u64, u64>,
        stats: IngestStats,
    }

    impl<'a> Ingestor<'a> {
        fn new(c: &'a HybridCoordinator, workers: usize) -> Self {
            Self {
                c,
                workers,
                open_files: HashMap::new(),
                stats: IngestStats::default(),
            }
        }

        fn release(&self, tickets: &Tickets) {
            for (ticket, _) in tickets {
                self.c.ticket_broker().release_ticket(ticket.ticket_id);
            }
        }

        /// One ticketed MultiGet per worker over a contiguous shard of the keys.
        /// Returns the tickets and the shard length used to locate a key's result.
        fn lookup(&mut self, mids: &[Vec<u8>], coords: &[Coordinate]) -> Result<(Tickets, usize)> {
            let c = self.c;
            let shard = mids.len().div_ceil(self.workers).max(1);
            let start = Instant::now();
            let shards: Vec<std::result::Result<(LookupTicket, LookupResults), ContractError>> =
                thread::scope(|scope| {
                    let handles: Vec<_> = mids
                        .chunks(shard)
                        .zip(coords.chunks(shard))
                        .map(|(mids, coords)| scope.spawn(move || c.lookup(mids, coords)))
                        .collect();
                    handles
                        .into_iter()
                        .map(|h| h.join().expect("lookup worker panicked"))
                        .collect()
                });
            self.stats.lookups.push(start.elapsed());
            self.stats.lookup_keys += (mids.len() + coords.len()) as u64;
            let mut tickets = Vec::with_capacity(shards.len());
            let mut failure = None;
            for shard in shards {
                match shard {
                    Ok(issued) => tickets.push(issued),
                    Err(e) => failure = Some(e),
                }
            }
            if let Some(e) = failure {
                self.release(&tickets);
                return Err(e.into());
            }
            Ok((tickets, shard))
        }

        /// Every shard ticket is validated. The first is validated and committed
        /// under one writer guard; this benchmark has a single writer per phase.
        fn commit(
            &mut self,
            tickets: Tickets,
            mut payload: StagedBatchPayload,
            mutations: Vec<ColdMutation>,
        ) -> Result<()> {
            let broker = self.c.ticket_broker();
            let mut tickets = tickets.into_iter();
            let Some((ticket, mut results)) = tickets.next() else {
                return Err("lookup issued no ticket".into());
            };
            let mut checked = Ok(());
            for (other, mut overlay) in tickets {
                if checked.is_ok() {
                    checked = broker.validate_and_overlay(&other, &mut overlay);
                }
                broker.release_ticket(other.ticket_id);
            }
            if checked.is_err() || (mutations.is_empty() && payload.crawl_ranges.is_empty()) {
                broker.release_ticket(ticket.ticket_id);
                return checked.map_err(Into::into);
            }
            self.c
                .commit_with_lookup(&ticket, &mut results, move |_, cut| {
                    payload.catalog_uuid = cut.catalog_uuid.clone();
                    payload.batch_id = cut.last_applied_batch_id + 1;
                    for file in &mut payload.promoted_files {
                        file.created_revision = cut.catalog_revision + 1;
                    }
                    Ok((payload, mutations))
                })?;
            self.stats.commits += 1;
            Ok(())
        }

        /// Insert new articles at `epoch`. Occupied coordinates are ignored and
        /// counted. With `second`, duplicate and cross-post observations of the
        /// inserted rows follow in their own looked-up batch.
        fn ingest_rows(
            &mut self,
            rows: &[CrawlCandidate],
            ranges: &[(u64, u64, &str)],
            epoch: EpochId,
            start: u64,
            second: Option<EpochId>,
        ) -> Result<usize> {
            let epoch_id = epoch.get() as u64;
            let mids = rows
                .iter()
                .map(|r| r.message_id.as_ref().map(|m| m.as_bytes().to_vec()))
                .collect::<Option<Vec<_>>>()
                .ok_or("benchmark row lacks a Message-ID")?;
            let coords: Vec<Coordinate> = rows
                .iter()
                .map(|r| (epoch_id, r.article_number as u64))
                .collect();
            let (tickets, shard) = self.lookup(&mids, &coords)?;
            let mut payload = StagedBatchPayload {
                crawl_ranges: ranges
                    .iter()
                    .map(|&(start, end, state)| CrawlSubrange {
                        epoch_id: epoch.get(),
                        start: start as i64,
                        end: end as i64,
                        state: state.into(),
                    })
                    .collect(),
                ..Default::default()
            };
            let mut mutations = Vec::new();
            let mut file_epochs = BTreeMap::<(i64, i64), i64>::new();
            let mut unpromoted = 0;
            let mut placed = Vec::with_capacity(rows.len());
            let mut ignored = 0;
            for (k, row) in rows.iter().enumerate() {
                let found = &tickets[k / shard].1;
                let (mid, coord) = (&mids[k], coords[k]);
                if found.coordinate_conflict(mid, coord) == Some(true) {
                    self.stats.conflicts += 1;
                }
                if found
                    .loc_to_article
                    .get(&coord)
                    .copied()
                    .flatten()
                    .is_some()
                {
                    ignored += 1;
                    placed.push(None);
                    continue;
                }
                if found.mid_to_article.get(mid).copied().flatten().is_some() {
                    self.release(&tickets);
                    return Err("generated Message-ID is already catalogued".into());
                }
                let i = start + k as u64;
                let part = row.part_number as u64;
                let promoted = row.total_parts > 1;
                let file_id = if promoted {
                    let first = i + 1 - part;
                    let file_id = match self.open_files.get(&first) {
                        Some(&id) => id,
                        None => {
                            let id = self.c.allocate_id(IdKind::File)?;
                            self.open_files.insert(first, id);
                            payload.promoted_files.push(promoted_file(row, id));
                            self.stats.promoted_files += 1;
                            self.stats.sample_file = self.stats.sample_file.or(Some(id));
                            id
                        }
                    };
                    if row.part_number >= i64::from(row.total_parts) {
                        self.open_files.remove(&first);
                    }
                    file_id
                } else {
                    self.c.allocate_id(IdKind::File)?
                };
                let article_id = self.c.allocate_id(IdKind::Article)?;
                let segment_id = self.c.allocate_id(IdKind::Segment)?;
                let location_id = self.c.allocate_id(IdKind::Location)?;
                let segment_key = SegmentKey {
                    file_id,
                    variant_id: 1,
                    part_number: part,
                };
                // Message-ID keys are raw bytes, exactly as looked up.
                mutations.push(ColdMutation {
                    family: Family::Mid,
                    key: mid.clone(),
                    value: Some(article_id.encode()),
                });
                mutations.extend([
                    put(Family::Art, article_id, article(row)),
                    put(
                        Family::Seg,
                        segment_key.clone(),
                        Segment {
                            segment_id,
                            article_id,
                            range_start: row.range_start,
                            range_end: row.range_end,
                            crc32_valid: Crc32Valid::Unknown,
                        },
                    ),
                    put(
                        Family::ArtSeg,
                        ArticleSegmentKey {
                            article_id,
                            segment_id,
                        },
                        segment_key,
                    ),
                ]);
                let key = LocationKey {
                    epoch_id,
                    article_number: coord.1,
                };
                mutations.extend(location(key, article_id, location_id, row.observed_at_utc));
                if promoted {
                    *file_epochs
                        .entry((file_id as i64, epoch.get()))
                        .or_default() += 1;
                } else {
                    mutations.push(put(
                        Family::Unpromoted,
                        UnpromotedKey {
                            epoch_id,
                            post_date_utc: row.post_date_utc,
                            file_id,
                        },
                        Unpromoted {
                            article_id,
                            location_id,
                            declared_bytes: row.declared_bytes.unwrap_or(-1),
                        },
                    ));
                    unpromoted += 1;
                    self.stats.singletons += 1;
                }
                self.stats.articles += 1;
                placed.push(Some(Placed {
                    article_id,
                    file_id,
                    promoted,
                }));
            }
            payload.file_epoch_deltas = file_epochs
                .into_iter()
                .map(|((file, epoch), n)| (file, epoch, n))
                .collect();
            if unpromoted > 0 {
                payload
                    .unpromoted_epoch_deltas
                    .push((epoch.get(), unpromoted));
            }
            payload.bump_catalog_revision = !mutations.is_empty();
            self.commit(tickets, payload, mutations)?;
            if let Some(second) = second {
                self.copies(rows, &mids, (epoch, second), start, &placed)?;
            }
            Ok(ignored)
        }

        /// The same 2% duplicate and 3% cross-post selection as the SQLite backend.
        fn copies(
            &mut self,
            rows: &[CrawlCandidate],
            mids: &[Vec<u8>],
            (primary, second): (EpochId, EpochId),
            start: u64,
            placed: &[Option<Placed>],
        ) -> Result<()> {
            let mut wanted = Vec::new();
            for (k, (row, placed)) in rows.iter().zip(placed).enumerate() {
                if placed.is_none() {
                    continue;
                }
                let i = start + k as u64;
                let number = row.article_number as u64;
                if random(i ^ 202) % 100 < 2 {
                    wanted.push((k, (primary.get() as u64, number)));
                }
                if random(i ^ 303) % 100 < 3 {
                    wanted.push((k, (second.get() as u64, number)));
                }
            }
            if wanted.is_empty() {
                return Ok(());
            }
            let copy_mids: Vec<_> = wanted.iter().map(|&(k, _)| mids[k].clone()).collect();
            let coords: Vec<_> = wanted.iter().map(|&(_, coord)| coord).collect();
            let (tickets, shard) = self.lookup(&copy_mids, &coords)?;
            let mut mutations = Vec::new();
            let mut file_epochs = BTreeMap::<(i64, i64), i64>::new();
            for (n, &(k, coord)) in wanted.iter().enumerate() {
                let found = &tickets[n / shard].1;
                let Some(placed) = &placed[k] else {
                    continue;
                };
                if found.coordinate_conflict(&copy_mids[n], coord) == Some(true) {
                    self.stats.conflicts += 1;
                    continue;
                }
                if found
                    .loc_to_article
                    .get(&coord)
                    .copied()
                    .flatten()
                    .is_some()
                {
                    self.stats.duplicates += 1;
                    continue;
                }
                if found.mid_to_article.get(&copy_mids[n]).copied().flatten()
                    != Some(placed.article_id)
                {
                    self.release(&tickets);
                    return Err("cross-post lookup missed its committed article".into());
                }
                let location_id = self.c.allocate_id(IdKind::Location)?;
                let key = LocationKey {
                    epoch_id: coord.0,
                    article_number: coord.1,
                };
                mutations.extend(location(
                    key,
                    placed.article_id,
                    location_id,
                    rows[k].observed_at_utc,
                ));
                // A cross-posted singleton keeps its single browse owner.
                if placed.promoted {
                    *file_epochs
                        .entry((placed.file_id as i64, coord.0 as i64))
                        .or_default() += 1;
                }
                self.stats.crossposts += 1;
            }
            let payload = StagedBatchPayload {
                bump_catalog_revision: !mutations.is_empty(),
                file_epoch_deltas: file_epochs
                    .into_iter()
                    .map(|((file, epoch), n)| (file, epoch, n))
                    .collect(),
                ..Default::default()
            };
            self.commit(tickets, payload, mutations)
        }
    }

    struct Drain {
        elapsed: Duration,
        settled: bool,
        start: (u64, u64),
        remaining: (u64, u64),
    }

    /// Poll until nothing is pending, or the pending bytes stay flat. The
    /// elapsed time ends at the last observed change and starts at `began`.
    fn drain(cold: &ColdStore, dirs: &Dirs, peak: &AtomicU64, began: Instant) -> Result<Drain> {
        let first = cold.pending_flush_and_compaction_bytes();
        let mut last = first;
        let mut changed = Instant::now();
        let mut flat = 0;
        loop {
            peak.fetch_max(dirs.total()?, Ordering::Relaxed);
            let now = cold.pending_flush_and_compaction_bytes();
            if now == (0, 0) {
                return Ok(Drain {
                    elapsed: began.elapsed(),
                    settled: true,
                    start: first,
                    remaining: now,
                });
            }
            if now == last {
                flat += 1;
            } else {
                (last, changed, flat) = (now, Instant::now(), 0);
            }
            if flat >= DRAIN_FLAT_POLLS || began.elapsed() >= DRAIN_TIMEOUT {
                return Ok(Drain {
                    elapsed: changed.saturating_duration_since(began),
                    settled: flat >= DRAIN_FLAT_POLLS,
                    start: first,
                    remaining: now,
                });
            }
            thread::sleep(DRAIN_POLL);
        }
    }

    /// The point-lookup pattern of `HybridCoordinator::lookup` (cf_mid and
    /// cf_loc MultiGets) over a deterministic sample of committed articles.
    fn multiget_pass(
        cold: &ColdStore,
        options: &Options,
        primary: EpochId,
    ) -> Result<Vec<Duration>> {
        let picks: Vec<u64> = (0..options.scale.min(MULTIGET_SAMPLES))
            .map(|k| random(k ^ 0x5eed_0000) % options.scale)
            .collect();
        let chunks: Vec<&[u64]> = picks.chunks(MULTIGET_CHUNK).collect();
        let workers = options.workers;
        let shards: Vec<Result<(Vec<Duration>, usize, usize)>> = thread::scope(|scope| {
            let handles: Vec<_> = (0..workers)
                .map(|w| {
                    let chunks = &chunks;
                    scope.spawn(move || -> Result<(Vec<Duration>, usize, usize)> {
                        let (mut times, mut keys, mut found) = (Vec::new(), 0, 0);
                        for chunk in chunks.iter().skip(w).step_by(workers) {
                            let mids: Vec<Vec<u8>> = chunk
                                .iter()
                                .map(|&i| {
                                    candidate(&options.profile, i)
                                        .message_id
                                        .unwrap_or_default()
                                        .into_bytes()
                                })
                                .collect();
                            let locs: Vec<Vec<u8>> = chunk
                                .iter()
                                .map(|&i| {
                                    LocationKey {
                                        epoch_id: primary.get() as u64,
                                        article_number: article_number(i),
                                    }
                                    .encode()
                                })
                                .collect();
                            let start = Instant::now();
                            let articles = cold.multi_get_cf(Family::Mid, &mids)?;
                            let locations = cold.multi_get_cf(Family::Loc, &locs)?;
                            times.push(start.elapsed());
                            keys += mids.len() + locs.len();
                            found += articles.iter().chain(&locations).flatten().count();
                        }
                        Ok((times, keys, found))
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().expect("multiget worker panicked"))
                .collect()
        });
        let mut times = Vec::new();
        for shard in shards {
            let (shard_times, keys, found) = shard?;
            if keys != found {
                return Err("MultiGet probe missed committed keys".into());
            }
            times.extend(shard_times);
        }
        Ok(times)
    }

    struct ReadMetrics {
        browse: Vec<Duration>,
        expand: Vec<Duration>,
        browse_total: u64,
        expand_parts: usize,
        commits: u64,
    }

    fn read_under_ingest(
        c: &HybridCoordinator,
        options: &Options,
        second: EpochId,
        sample_file: u64,
        dirs: &Dirs,
        peak: &AtomicU64,
    ) -> Result<ReadMetrics> {
        // Expanding a file reads its cold parts and every part's observations.
        let expand = || {
            c.with_paired_cut(|view| {
                let parts = read_file_segments_cold(view, FileId(sample_file as i64))?;
                for (_, segment) in &parts {
                    read_article_cold(view, segment.article_id)?;
                }
                Ok(parts.len())
            })
        };
        let expand_parts = expand()?;
        if expand_parts == 0 {
            return Err("cannot expand a promoted file without cold parts".into());
        }
        let commits = AtomicU64::new(0);
        thread::scope(|scope| -> Result<ReadMetrics> {
            let (ready, started) = mpsc::channel();
            let (stop, stopped) = mpsc::channel::<()>();
            let completed = &commits;
            let writer = scope.spawn(move || -> Result<()> {
                let mut ingest = Ingestor::new(c, options.workers);
                let mut next = options.scale.next_multiple_of(100);
                let size = options.batch_size.min(32) as u64;
                while matches!(stopped.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                    let rows: Vec<_> = (next..next + size).map(|i| candidate("mixed", i)).collect();
                    let ranges = [(
                        article_number(next),
                        article_number(next + size - 1),
                        "processed",
                    )];
                    ingest.ingest_rows(&rows, &ranges, second, next, None)?;
                    next += size;
                    let n = completed.fetch_add(1, Ordering::SeqCst);
                    if n.is_multiple_of(16) {
                        peak.fetch_max(dirs.total()?, Ordering::Relaxed);
                    }
                    if n == 0 {
                        ready.send(())?;
                    }
                }
                Ok(())
            });
            let probes = (|| -> Result<_> {
                started.recv()?;
                let mut browse = Vec::with_capacity(SAMPLES);
                let mut expanded = Vec::with_capacity(SAMPLES);
                let mut total = 0;
                let first_commit = commits.load(Ordering::SeqCst);
                for _ in 0..SAMPLES {
                    let start = Instant::now();
                    total = c
                        .browse_unidentified_merged(BrowsePosition::Offset(0), 50, None)?
                        .total_distinct;
                    browse.push(start.elapsed());
                    let start = Instant::now();
                    expand()?;
                    expanded.push(start.elapsed());
                }
                Ok((
                    browse,
                    expanded,
                    total,
                    commits.load(Ordering::SeqCst) - first_commit,
                ))
            })();
            drop(stop);
            writer.join().expect("writer panicked")?;
            let (browse, expand, browse_total, commits) = probes?;
            if commits == 0 {
                return Err("reader probe did not overlap additional writer commits".into());
            }
            Ok(ReadMetrics {
                browse,
                expand,
                browse_total,
                expand_parts,
                commits,
            })
        })
    }

    /// Time from raising the cancel flag to the predicate scan returning. A
    /// scan that finishes before it observes the flag is not a sample.
    fn scan_cancel_ack(c: &HybridCoordinator) -> Result<Option<Duration>> {
        let cancelled = AtomicBool::new(false);
        let (start, started) = mpsc::channel();
        thread::scope(|scope| -> Result<Option<Duration>> {
            let flag = &cancelled;
            let scan = scope.spawn(move || {
                let mut signal = Some(start);
                let limits = ScanLimits {
                    max_rows: u64::MAX,
                    max_bytes: u64::MAX,
                    deadline: Instant::now() + Duration::from_secs(60),
                };
                c.with_paired_cut(|view| {
                    let outcome = scan_unidentified_predicate(
                        view,
                        limits,
                        flag,
                        |_| true,
                        |_| {
                            if let Some(start) = signal.take() {
                                let _ = start.send(());
                            }
                        },
                    );
                    Ok((outcome, Instant::now()))
                })
            });
            let sent = started
                .recv_timeout(Duration::from_secs(10))
                .ok()
                .map(|()| {
                    let sent = Instant::now();
                    flag.store(true, Ordering::Release);
                    sent
                });
            let (outcome, ack) = scan.join().expect("scan panicked")?;
            Ok(match (sent, outcome) {
                (Some(sent), Err(ContractError::InvalidQuery(reason)))
                    if reason == "scan cancelled" =>
                {
                    Some(ack.saturating_duration_since(sent))
                }
                (_, Err(e)) => return Err(e.into()),
                _ => None,
            })
        })
    }

    fn merge(parts: impl IntoIterator<Item = Value>) -> Value {
        let mut report = Map::new();
        for part in parts {
            if let Value::Object(fields) = part {
                report.extend(fields);
            }
        }
        Value::Object(report)
    }

    pub(super) fn benchmark(options: &Options, dir: &Path) -> Result<Value> {
        let dirs = Dirs {
            hot: dir.join("hot"),
            cold: dir.join("cold"),
        };
        fs::create_dir(&dirs.hot)?;
        fs::create_dir(&dirs.cold)?;
        let config = CatalogRuntimeConfig {
            page_size: options.page_size,
            reader_cache_kib: 4096 * options.ram_budget_gib,
            writer_cache_kib: 8192 * options.ram_budget_gib,
            ..CatalogRuntimeConfig::default()
        };
        let cold_config = ColdStoreConfig {
            budget: if options.ram_budget_gib == 16 {
                ColdStoreBudget::Budget16GiB
            } else {
                ColdStoreBudget::Budget8GiB
            },
        };
        let catalog = Arc::new(SqliteCatalog::open_with_config(&dirs.hot, config)?);
        // Direct SQLite writes must precede the coordinator's first publication.
        // Predicate rules are omitted: one makes every browse a full
        // point-authorization pass over all singletons.
        let (_, group, primary) =
            catalog.ensure_provider_group_epoch("bench", "bench.invalid", 563, "alt.bench")?;
        let (_, _, second) = catalog.ensure_provider_group_epoch(
            "bench",
            "bench.invalid",
            563,
            "alt.bench.cross",
        )?;
        let c =
            HybridCoordinator::open(ColdStore::open(&dirs.cold, cold_config)?, catalog.clone())?;
        let peak = AtomicU64::new(dirs.total()?);
        let mut ingest = Ingestor::new(&c, options.workers);
        let mut malformed = 0;
        let start = Instant::now();
        let mut offset = 0;
        let last = loop {
            let end = (offset + options.batch_size as u64).min(options.scale);
            let batch = Batch::new(&options.profile, offset, end);
            if ingest.ingest_rows(&batch.rows, &batch.ranges, primary, offset, Some(second))? != 0 {
                return Err("fresh corpus batch hit an occupied coordinate".into());
            }
            malformed += batch.malformed;
            peak.fetch_max(dirs.total()?, Ordering::Relaxed);
            if end == options.scale {
                break batch;
            }
            offset = end;
        };
        let ingest_elapsed = start.elapsed();
        let (hot_bytes, cold_bytes) = (dirs.hot_bytes()?, dirs.cold_bytes()?);
        let start = Instant::now();
        let replay = ingest.ingest_rows(&last.rows, &last.ranges, primary, offset, None)?;
        let duplicate_replay_ms = ms(start.elapsed());
        if replay != last.rows.len() {
            return Err("duplicate-only replay changed catalog data".into());
        }
        let duplicate_cold_growth = dirs.cold_bytes()?.saturating_sub(cold_bytes);
        let stats = std::mem::take(&mut ingest.stats);
        drop(ingest);
        if stats.articles != options.scale {
            return Err(format!(
                "expected {} distinct articles, got {}",
                options.scale, stats.articles
            )
            .into());
        }
        let sample_file = stats
            .sample_file
            .ok_or("corpus has no promoted multipart file")?;
        let (file_count, unpromoted_count): (i64, i64) = catalog.checkout_reader()?.query_row(
            "SELECT (SELECT count(*) FROM files),
                (SELECT coalesce(sum(unpromoted_count),0) FROM unpromoted_epoch_counts)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;

        // Release every handle on the cold store, then measure it directly.
        drop(c);
        let began = Instant::now();
        let cold = ColdStore::open(&dirs.cold, cold_config)?;
        let cold_reopen = began.elapsed();
        let drained = drain(&cold, &dirs, &peak, began)?;
        let cold_bytes_after_drain = dirs.cold_bytes()?;
        let multiget = multiget_pass(&cold, options, primary)?;
        let cache = cold.block_cache_stats();
        let c = HybridCoordinator::open(cold, catalog.clone())?;

        let reads = read_under_ingest(&c, options, second, sample_file, &dirs, &peak)?;
        let mut cancel = Vec::with_capacity(SAMPLES);
        for _ in 0..SAMPLES * 3 {
            if cancel.len() == SAMPLES {
                break;
            }
            cancel.extend(scan_cancel_ack(&c)?);
        }
        let cancel_source = if cancel.is_empty() {
            // No unidentified population to scan: interrupt a hot-catalog read.
            for _ in 0..SAMPLES {
                cancel.push(cancel_ack(&catalog)?);
            }
            "sqlite_interrupt"
        } else {
            "cold_scan_cancel_flag"
        };

        // Retire the primary group. Cross-posts must survive in the other group.
        let start = Instant::now();
        begin_group_retirement(&c, group, primary)?;
        let logical_disappearance = start.elapsed();
        let (mut batches, mut observations) = (0u64, 0u64);
        loop {
            let advanced = advance_group_retirement_batch(&c, group, options.batch_size)?;
            batches += 1;
            observations += advanced.observations as u64;
            if batches % 16 == 0 {
                peak.fetch_max(dirs.total()?, Ordering::Relaxed);
            }
            if advanced.enumeration_complete {
                break;
            }
        }
        let finalized = finalize_group_retirement(&c, group)?;
        let reusable = start.elapsed();
        let (hot_after, cold_after) = (dirs.hot_bytes()?, dirs.cold_bytes()?);
        peak.fetch_max(hot_after + cold_after, Ordering::Relaxed);
        drop(c);

        let articles = stats.articles as f64;
        let total_bytes = hot_bytes + cold_bytes;
        Ok(merge([
            json!({
                "backend":options.backend, "scale":options.scale, "profile":options.profile,
                "ram_budget_gib":options.ram_budget_gib, "page_size":options.page_size,
                "batch_size":options.batch_size, "workers":options.workers, "predicate_rules":0,
                "net_new_articles":stats.articles, "article_count":stats.articles,
                "promoted_files":stats.promoted_files, "lazy_singletons":stats.singletons,
                "file_count":file_count, "unpromoted_count":unpromoted_count,
                "duplicate_observations":stats.duplicates, "crosspost_observations":stats.crossposts,
                "lookup_conflicts":stats.conflicts, "nzb_first_arrivals":0,
                "malformed_overview_rows":malformed,
                "article_holes":article_number(options.scale-1)-options.scale-malformed as u64,
            }),
            json!({
                "ingest_elapsed_ms":ms(ingest_elapsed), "cold_reopen_ms":ms(cold_reopen),
                "compaction_drain_ms":ms(drained.elapsed), "compaction_drain_settled":drained.settled,
                "sustained_articles_per_sec":articles / (ingest_elapsed + drained.elapsed).as_secs_f64(),
                "ingest_articles_per_sec":articles / ingest_elapsed.as_secs_f64(),
                "pending_flush_bytes":drained.remaining.0, "pending_compaction_bytes":drained.remaining.1,
                "pending_flush_bytes_at_reopen":drained.start.0,
                "pending_compaction_bytes_at_reopen":drained.start.1,
                "coordinator_commits":stats.commits, "lookup_rounds":stats.lookups.len(),
                "lookup_keys":stats.lookup_keys,
                "lookup_round_p50_ms":percentile(&stats.lookups,50),
                "lookup_round_p95_ms":percentile(&stats.lookups,95),
            }),
            json!({
                "hot_bytes":hot_bytes, "cold_bytes":cold_bytes, "total_bytes":total_bytes,
                "bytes_per_article":total_bytes as f64 / articles,
                "cold_bytes_after_drain":cold_bytes_after_drain,
                "peak_bytes":peak.load(Ordering::Relaxed),
                "duplicate_replay_ms":duplicate_replay_ms, "duplicate_replay_count":replay,
                "duplicate_cold_growth_bytes":duplicate_cold_growth,
                "cold_metrics_source":"reopened_cold_store",
                "multiget_chunk_keys":MULTIGET_CHUNK * 2, "multiget_chunks":multiget.len(),
                "multiget_chunk_p50_ms":percentile(&multiget,50),
                "multiget_chunk_p95_ms":percentile(&multiget,95),
                "block_cache_data_hits":cache.data.hits, "block_cache_data_misses":cache.data.misses,
                "block_cache_index_hits":cache.index.hits, "block_cache_index_misses":cache.index.misses,
                "block_cache_filter_hits":cache.filter.hits,
                "block_cache_filter_misses":cache.filter.misses,
            }),
            json!({
                "warm_browse_p50_ms":percentile(&reads.browse,50),
                "warm_browse_p95_ms":percentile(&reads.browse,95),
                "browse_total_distinct":reads.browse_total,
                "thread_expand_method":"cold_file_segments_and_articles",
                "thread_expand_parts":reads.expand_parts,
                "thread_expand_p50_ms":percentile(&reads.expand,50),
                "thread_expand_p95_ms":percentile(&reads.expand,95),
                "background_commits":reads.commits,
                "cancel_ack_p95_ms":percentile(&cancel,95), "cancel_ack_source":cancel_source,
                "cancel_samples":cancel.len(),
                "group_removal_logical_disappearance_ms":ms(logical_disappearance),
                "group_removal_reusable_ms":ms(reusable),
                "group_removal_delete_range_ms":finalized.delete_range_ms as u64,
                "group_removal_batches":batches, "group_removal_observations":observations,
                "hot_bytes_after_removal":hot_after, "cold_bytes_after_removal":cold_after,
            }),
        ]))
    }
}

/// Reads of a catalog opened by a new process, then newsgroup removal in steps. This changes
/// the catalog, so give it a copy.
fn probe(dir: &Path) -> Result<Value> {
    const STEPS: usize = 30;
    let cat = SqliteCatalog::open(dir)?;
    let mut out = json!({});
    let group = GroupId(cat.with_reader(|db| {
        db.query_row(
            "SELECT group_id FROM group_file_counts GROUP BY group_id ORDER BY sum(file_count) DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .map_err(|e| ContractError::Persistence(e.to_string()))
    })?);
    out["reads"] = growth_reads(&cat, group)?;
    let started = Instant::now();
    cat.begin_group_removal(group)?;
    out["removal_begin_ms"] = json!(ms(started.elapsed()));
    let mut cursor = Default::default();
    let (mut steps, mut files, mut articles) = (Vec::new(), 0, 0);
    while steps.len() < STEPS {
        let started = Instant::now();
        let Some(step) = cat.remove_group_step(group, cursor, 20_000)? else {
            break;
        };
        steps.push(started.elapsed());
        cursor = step.next;
        files += step.deleted_file_ids.len();
        articles += step.deleted_articles;
    }
    out["removal_steps"] = json!(steps.len());
    out["removal_step_p50_ms"] = json!(percentile(&steps, 50));
    out["removal_step_max_ms"] = json!(percentile(&steps, 100));
    out["removed_files"] = json!(files);
    out["removed_articles"] = json!(articles);
    out["removed_articles_per_sec"] =
        json!(articles as f64 / steps.iter().sum::<Duration>().as_secs_f64());
    Ok(out)
}

fn run() -> Result<Value> {
    let options = Options::parse()?;
    if let Some(dir) = &options.probe {
        return probe(dir);
    }
    // Create an exclusively owned child even when --dir names an existing directory.
    let parent = std::path::absolute(&options.dir)?;
    fs::create_dir_all(&parent)?;
    let dir = parent.join(format!("bench-unlimited-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&dir)?;
    let mut result = if options.backend == "hybrid" {
        hybrid::benchmark(&options, &dir)
    } else {
        benchmark(&options, &dir)
    };
    if options.keep_dir {
        eprintln!("Retained catalog at {}", dir.display());
        if let Ok(report) = &mut result {
            report["dir"] = json!(dir);
        }
    } else {
        fs::remove_dir_all(&dir)?;
    }
    result
}

fn main() -> ExitCode {
    let report = run().unwrap_or_else(|e| json!({"error": e.to_string()}));
    println!("BENCH_UNLIMITED_JSON:{report}");
    if report.get("error").is_some() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
