//! Measures compacting on a catalog that `bench_unlimited --keep-dir --skip-removal` made.
//!
//! `bench_compact <catalog dir> [--keep-half]` removes the older half of the articles, compacts
//! the catalog while another thread keeps loading pages, and prints one JSON line. With
//! `--keep-half` the removal is skipped, for a catalog that already has free space, and with
//! `--remove-only` nothing is compacted.
use bindiggity_contracts::{ContentType, GroupId, Projection, QueryAst, QueryScope};
use bindiggity_engine::catalog::{
    AggregateWait, FileBrowseRequest, SqliteCatalog, compact::CompactRun,
};
use serde_json::json;
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

fn load_page(catalog: &SqliteCatalog, group: i64) -> Result<usize> {
    let ast = QueryAst {
        semantic_version: 1,
        content_type: ContentType::Photos,
        projection: Projection::Files,
        scope: QueryScope::Group(GroupId(group)),
        set_gate: None,
        member_selector: None,
        hierarchy_keys: vec![],
        sort_keys: vec![],
        include_singletons_in_sets: false,
        hide_known_incomplete: false,
        evaluated_at_utc_secs: 0,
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
    let wait = AggregateWait {
        small: Duration::ZERO,
        large: Duration::ZERO,
    };
    Ok(catalog.browse_files(request, wait)?.items.len())
}

fn directory_bytes(dir: &Path) -> u64 {
    std::fs::read_dir(dir).map_or(0, |entries| {
        entries
            .flatten()
            .filter_map(|entry| entry.metadata().ok())
            .filter(|meta| meta.is_file())
            .map(|meta| meta.len())
            .sum()
    })
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let dir = args.next().ok_or("name the catalog folder")?;
    let dir = Path::new(&dir).to_owned();
    let option = args.next();
    let remove = option.as_deref() != Some("--keep-half");
    let catalog = Arc::new(SqliteCatalog::open(&dir)?);
    let mut removal_seconds = 0.0;
    if remove {
        let middle: i64 = catalog.with_reader(|db| {
            db.query_row(
                "SELECT post_date_utc FROM files
                 WHERE file_id>=(SELECT (min(file_id)+max(file_id))/2 FROM files)
                   AND post_date_utc IS NOT NULL ORDER BY file_id LIMIT 1",
                [],
                |r| r.get(0),
            )
            .map_err(|err| bindiggity_contracts::ContractError::Persistence(err.to_string()))
        })?;
        let started = Instant::now();
        let removed = catalog.execute_prune(Some(middle), None, |_| true)?;
        removal_seconds = started.elapsed().as_secs_f64();
        eprintln!(
            "removed {} articles in {removal_seconds:.0} s",
            removed.deleted_articles
        );
    }
    if option.as_deref() == Some("--remove-only") {
        return Ok(());
    }
    let group: i64 = catalog.with_reader(|db| {
        db.query_row("SELECT min(group_id) FROM file_groups", [], |r| r.get(0))
            .map_err(|err| bindiggity_contracts::ContractError::Persistence(err.to_string()))
    })?;
    let plan = catalog.compact_plan()?;
    eprintln!("{plan:?}");
    let done = Arc::new(AtomicBool::new(false));
    let peak = Arc::new(AtomicU64::new(0));
    let pages = std::thread::spawn({
        let (catalog, done, peak, dir) = (catalog.clone(), done.clone(), peak.clone(), dir.clone());
        move || -> Result<Vec<f64>> {
            let mut times = Vec::new();
            while !done.load(Ordering::Acquire) {
                let started = Instant::now();
                load_page(&catalog, group)?;
                times.push(started.elapsed().as_secs_f64() * 1000.0);
                peak.fetch_max(directory_bytes(&dir), Ordering::AcqRel);
                std::thread::sleep(Duration::from_millis(50));
            }
            times.sort_by(f64::total_cmp);
            Ok(times)
        }
    });
    let run = Arc::new(CompactRun::default());
    let progress = std::thread::spawn({
        let (run, done) = (run.clone(), done.clone());
        move || {
            let started = Instant::now();
            let mut last = None;
            while !done.load(Ordering::Acquire) {
                let now = run.progress();
                if last.is_none_or(|(phase, percent)| phase != now.0 || now.1 >= percent + 10) {
                    eprintln!(
                        "{:6.1} s {:?} {}%",
                        started.elapsed().as_secs_f64(),
                        now.0,
                        now.1
                    );
                    last = Some(now);
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    });
    let started = Instant::now();
    let outcome = catalog.compact(&run);
    let seconds = started.elapsed().as_secs_f64();
    done.store(true, Ordering::Release);
    let times = pages.join().map_err(|_| "page thread failed")??;
    progress.join().map_err(|_| "progress thread failed")?;
    let outcome = outcome?;
    println!(
        "{}",
        json!({
            "removal_seconds": removal_seconds,
            "before_bytes": outcome.before_bytes,
            "after_bytes": outcome.after_bytes,
            "expected_after_bytes": plan.after_bytes,
            "estimated_seconds": plan.estimated_seconds,
            "seconds": seconds,
            "bytes_per_second": (outcome.after_bytes as f64 / seconds) as u64,
            "peak_folder_bytes": peak.load(Ordering::Acquire),
            "pages_loaded": times.len(),
            "page_p50_ms": times.get(times.len() / 2),
            "page_p95_ms": times.get(times.len() * 95 / 100),
            "page_slowest_ms": times.last(),
        })
    );
    Ok(())
}
