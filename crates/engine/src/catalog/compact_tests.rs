use super::compact::{CompactPhase, CompactRefusal, CompactRun, Step};
use super::test_support::{count, seed_epoch, unique_temp_dir};
use super::{
    AggregateWait, CATALOG_BUSY, CatalogRuntimeConfig, FileBrowseRequest, SqliteCatalog,
    generate_synthetic_corpus,
};
use bindiggity_contracts::{ContentType, ContractError, GroupId, Projection, QueryAst, QueryScope};
use rusqlite::types::ValueRef;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

const FILES: usize = 6_000;
const WAIT: AggregateWait = AggregateWait {
    small: Duration::from_secs(10),
    large: Duration::from_secs(10),
};
const LEFTOVERS: [&str; 2] = ["catalog.db.compact", "catalog.db.before-compact"];

fn config() -> CatalogRuntimeConfig {
    CatalogRuntimeConfig {
        compact_min_bytes: 0,
        ..Default::default()
    }
}

fn open(base: &Path) -> SqliteCatalog {
    SqliteCatalog::open_with_config(&base.join("catalog"), config()).unwrap()
}

/// A catalog that lost its older half.
fn half_empty(label: &str) -> (PathBuf, Arc<SqliteCatalog>) {
    let base = unique_temp_dir(label);
    let catalog = open(&base);
    seed_epoch(&catalog);
    for batch in generate_synthetic_corpus(7, FILES).chunks(2_000) {
        catalog.ingest_batch(batch).unwrap();
    }
    let removed = catalog
        .execute_prune(Some(1_700_000_000 + FILES as i64 / 2), None, |_| true)
        .unwrap();
    assert!(removed.deleted_files > 2_000);
    (base, Arc::new(catalog))
}

fn stopping_at(at_step: impl Fn(Step) + Send + Sync + 'static) -> Arc<CompactRun> {
    let mut run = CompactRun::default();
    run.at_step = Some(Box::new(at_step));
    Arc::new(run)
}

/// Every row of every table, with its row ID where the table has one.
fn contents(catalog: &SqliteCatalog) -> Vec<(String, u64, String)> {
    let db = catalog.checkout_reader().unwrap();
    let tables: Vec<(String, bool)> = db
        .prepare(
            "SELECT s.name, l.wr FROM sqlite_schema s JOIN pragma_table_list l ON l.name=s.name
             WHERE s.type='table' AND s.rootpage>0 AND l.schema='main' ORDER BY s.name",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(tables.len() > 30);
    tables
        .into_iter()
        .map(|(table, without_rowid)| {
            let mut hash = blake3::Hasher::new();
            let mut rows = 0;
            let mut stmt = db
                .prepare(&match (table.as_str(), without_rowid) {
                    ("settings", _) => {
                        "SELECT * FROM settings WHERE key<>'catalog_compact_speed' ORDER BY key"
                            .to_owned()
                    }
                    (table, true) => format!("SELECT * FROM \"{table}\""),
                    (table, false) => format!("SELECT * FROM \"{table}\" ORDER BY rowid"),
                })
                .unwrap();
            let columns = stmt.column_count();
            let mut found = stmt.query([]).unwrap();
            while let Some(row) = found.next().unwrap() {
                rows += 1;
                for column in 0..columns {
                    let value = row.get_ref(column).unwrap();
                    hash.update(match value {
                        ValueRef::Null => b"n",
                        ValueRef::Integer(_) => b"i",
                        ValueRef::Real(_) => b"r",
                        ValueRef::Text(_) => b"t",
                        ValueRef::Blob(_) => b"b",
                    });
                    match value {
                        ValueRef::Null => {}
                        ValueRef::Integer(n) => drop(hash.update(&n.to_le_bytes())),
                        ValueRef::Real(n) => drop(hash.update(&n.to_le_bytes())),
                        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
                            hash.update(&bytes.len().to_le_bytes());
                            hash.update(bytes);
                        }
                    }
                }
            }
            (table, rows, hash.finalize().to_hex().to_string())
        })
        .collect()
}

fn everything() -> QueryAst {
    QueryAst {
        semantic_version: 1,
        content_type: ContentType::Photos,
        projection: Projection::Files,
        scope: QueryScope::Group(GroupId(1)),
        set_gate: None,
        member_selector: None,
        hierarchy_keys: vec![],
        sort_keys: vec![],
        include_singletons_in_sets: false,
        hide_known_incomplete: false,
        evaluated_at_utc_secs: 0,
        timezone_offset_secs: 0,
        page_size: 50,
    }
}

fn first_page(catalog: &SqliteCatalog) -> Result<usize, ContractError> {
    let request = FileBrowseRequest {
        ast: &everything(),
        search_phrase: None,
        max_crosspost_groups: None,
        branch: None,
        cursor: None,
    };
    let page = catalog.browse_files(request, WAIT)?;
    Ok(page.items.len())
}

fn is_busy<T>(result: Result<T, ContractError>) -> bool {
    matches!(result, Err(ContractError::Persistence(text)) if text.starts_with(CATALOG_BUSY))
}

fn file_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn assert_no_leftovers(base: &Path) {
    for name in file_names(&base.join("catalog")) {
        assert!(
            !LEFTOVERS.iter().any(|left| name.starts_with(left)),
            "{name}"
        );
    }
}

#[test]
fn compacting_returns_space_and_keeps_every_row_and_lookup() {
    let (base, catalog) = half_empty("compact");
    let before = contents(&catalog);
    let plan = catalog.compact_plan().unwrap();
    assert_eq!(plan.refusal, None);
    assert!(plan.reclaimable_bytes * 4 > plan.catalog_bytes, "{plan:?}");

    let outcome = catalog.compact(&Arc::default()).unwrap();
    let size = std::fs::metadata(base.join("catalog/catalog.db"))
        .unwrap()
        .len();
    assert_eq!(
        (outcome.before_bytes, outcome.after_bytes),
        (plan.catalog_bytes, size)
    );
    assert!(size <= plan.after_bytes, "{size} {plan:?}");
    assert_eq!(contents(&catalog), before);
    assert_no_leftovers(&base);
    assert_eq!(file_names(&base), ["catalog"], "nothing outside the folder");

    // The catalog keeps working: known Message-IDs are recognised, new ones are added.
    let known = generate_synthetic_corpus(7, FILES);
    let again = catalog.ingest_batch(&known[FILES - 100..]).unwrap();
    assert_eq!((again.inserted, again.ignored), (0, 100));
    assert!(first_page(&catalog).unwrap() > 0);
    let mode = |name: &str| {
        let db = catalog.lock().unwrap();
        db.conn
            .pragma_query_value(None, name, |r| r.get::<_, String>(0))
            .unwrap()
    };
    assert_eq!(mode("journal_mode"), "wal");
    catalog.quick_check().unwrap();

    // Only the second time there is nothing to gain, and the measured speed is used.
    let plan = catalog.compact_plan().unwrap();
    assert_eq!(plan.refusal, Some(CompactRefusal::LittleToGain));
    assert!(catalog.compact(&Arc::default()).is_err());
    assert_eq!(
        count(
            &catalog,
            "SELECT count(*) FROM settings WHERE key='catalog_compact_speed'"
        ),
        1
    );
    drop(catalog);
    let reopened = open(&base);
    assert_eq!(reopened.compact_plan().unwrap().reclaimable_bytes, 0);
    drop(reopened);
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn a_small_gain_is_refused() {
    let (base, catalog) = half_empty("compact_small");
    drop(catalog);
    let catalog = SqliteCatalog::open(&base.join("catalog")).unwrap();
    assert_eq!(
        catalog.compact_plan().unwrap().refusal,
        Some(CompactRefusal::LittleToGain),
        "less than 1 GiB would come back"
    );
    drop(catalog);
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn reads_go_on_and_writes_are_refused_at_once() {
    let (base, catalog) = half_empty("compact_reads");
    let (seen, during) = mpsc::channel();
    let seen = Mutex::new(seen);
    let inside = Arc::downgrade(&catalog);
    let new = generate_synthetic_corpus(9, FILES + 1).split_off(FILES);
    let later = new.clone();
    let run = stopping_at(move |step| {
        if step != Step::Checked {
            return;
        }
        let catalog = inside.upgrade().unwrap();
        let started = Instant::now();
        let refused = is_busy(catalog.lock());
        let ingest = catalog.ingest_batch(&later);
        let took = started.elapsed();
        let page = first_page(&catalog).unwrap();
        let second_copy = catalog.compact(&Arc::default()).is_err();
        let seen = seen.lock().unwrap();
        seen.send((
            refused && is_busy(ingest) && catalog.is_compacting(),
            took,
            page,
            second_copy,
        ))
        .unwrap();
    });
    catalog.compact(&run).unwrap();
    let (refused, took, page, second_copy) = during.try_recv().unwrap();
    assert!(refused && second_copy);
    assert!(took < Duration::from_millis(500), "{took:?}");
    assert!(page > 0);
    assert!(!catalog.is_compacting());
    assert_eq!(catalog.ingest_batch(&new).unwrap().inserted, 1);
    drop(catalog);
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn the_switch_waits_for_readers_in_use_and_new_ones_wait_for_the_switch() {
    let (base, catalog) = half_empty("compact_switch");
    let before = contents(&catalog);
    let (held, holding) = mpsc::channel();
    let (tx, waited) = mpsc::channel();
    let (held, holding, tx) = (Mutex::new(held), Mutex::new(holding), Mutex::new(tx));
    let inside = Arc::downgrade(&catalog);
    let run = stopping_at(move |step| match step {
        Step::Checked => {
            // One reader of the pool and one of its own stay open for a while.
            let catalog = inside.upgrade().unwrap();
            let held = held.lock().unwrap().clone();
            let (ready, opened) = mpsc::channel();
            std::thread::spawn(move || {
                let reader = catalog.checkout_reader().unwrap();
                let own = catalog.open_dedicated_read_connection().unwrap();
                ready.send(()).unwrap();
                std::thread::sleep(Duration::from_millis(400));
                let rows = |db: &rusqlite::Connection| {
                    db.query_row("SELECT count(*) FROM files", [], |r| r.get::<_, i64>(0))
                        .unwrap()
                };
                held.send((rows(&reader), rows(&own))).unwrap();
            });
            opened.recv().unwrap();
        }
        Step::OldMoved => {
            assert!(
                holding.lock().unwrap().try_recv().is_ok(),
                "switched under an open reader"
            );
            let catalog = inside.upgrade().unwrap();
            let tx = tx.lock().unwrap().clone();
            std::thread::spawn(move || tx.send(first_page(&catalog)).unwrap());
            std::thread::sleep(Duration::from_millis(100));
        }
        _ => {}
    });
    catalog.compact(&run).unwrap();
    let page = waited.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(page.unwrap() > 0);
    assert_eq!(contents(&catalog), before);
    drop(run);
    drop(Arc::into_inner(catalog));
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn a_run_can_be_cancelled_until_the_files_change_places() {
    let (base, catalog) = half_empty("compact_cancel");
    let before = contents(&catalog);
    let size = catalog.compact_plan().unwrap().catalog_bytes;

    // While copying.
    let run = Arc::new(CompactRun::default());
    assert!(run.cancel());
    assert!(catalog.compact(&run).is_err());
    // After the check.
    let slot: Arc<Mutex<Option<std::sync::Weak<CompactRun>>>> = Arc::default();
    let cancel_at = |at: Step| {
        let slot = slot.clone();
        stopping_at(move |step| {
            if step == at {
                let run = slot.lock().unwrap().clone().unwrap().upgrade().unwrap();
                let accepted = run.cancel();
                assert_eq!(accepted, at == Step::Checked, "{at:?}");
            }
        })
    };
    let run = cancel_at(Step::Checked);
    *slot.lock().unwrap() = Some(Arc::downgrade(&run));
    assert!(catalog.compact(&run).is_err());
    assert!(run.is_cancelled());
    assert_no_leftovers(&base);
    assert_eq!(catalog.compact_plan().unwrap().catalog_bytes, size);
    assert_eq!(contents(&catalog), before);
    drop(catalog.lock().unwrap());

    // Too late: the run finishes.
    let run = cancel_at(Step::OldMoved);
    *slot.lock().unwrap() = Some(Arc::downgrade(&run));
    catalog.compact(&run).unwrap();
    assert!(!run.is_cancelled());
    assert_eq!(run.progress(), (CompactPhase::Switching, 99));
    assert_eq!(contents(&catalog), before);
    drop(catalog);
    std::fs::remove_dir_all(base).unwrap();
}

/// What a crash at each step would leave on the disk is copied away, and must open again.
#[test]
fn a_crash_at_any_step_keeps_the_catalog() {
    let (base, catalog) = half_empty("compact_crash");
    let before = contents(&catalog);
    let from = base.join("catalog");
    let to = base.join("crashes");
    let (source, target) = (from.clone(), to.clone());
    let run = stopping_at(move |step| {
        let dir = target.join(format!("{step:?}")).join("catalog");
        std::fs::create_dir_all(&dir).unwrap();
        for name in file_names(&source) {
            if source.join(&name).is_file() {
                std::fs::copy(source.join(&name), dir.join(&name)).unwrap();
            }
        }
    });
    catalog.compact(&run).unwrap();
    let steps = file_names(&to);
    assert_eq!(
        steps,
        ["Checked", "Closed", "CopyMoved", "OldMoved", "Reopened"]
    );
    // Without the finished copy the switch is undone instead.
    let undone = to.join("OldMovedNoCopy/catalog");
    std::fs::create_dir_all(&undone).unwrap();
    std::fs::copy(
        to.join("OldMoved/catalog/catalog.db.before-compact"),
        undone.join("catalog.db.before-compact"),
    )
    .unwrap();
    let live = "catalog.db".to_owned();
    assert!(!file_names(&to.join("OldMoved/catalog")).contains(&live));
    for step in file_names(&to) {
        let base = to.join(&step);
        let opened = open(&base);
        assert_eq!(contents(&opened), before, "{step}");
        opened.quick_check().unwrap();
        assert_no_leftovers(&base);
        let compacted = opened.compact_plan().unwrap().reclaimable_bytes == 0;
        let switched = ["CopyMoved", "OldMoved", "Reopened"].contains(&step.as_str());
        assert_eq!(compacted, switched, "{step}");
    }
    drop(catalog);
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn a_partial_copy_is_deleted_and_an_unrelated_catalog_is_never_replaced() {
    let (base, catalog) = half_empty("compact_other");
    let before = contents(&catalog);
    drop(catalog);
    let dir = base.join("catalog");
    std::fs::write(dir.join(LEFTOVERS[0]), b"half a copy").unwrap();
    std::fs::write(dir.join("catalog.db.compact-journal"), b"x").unwrap();
    drop(open(&base));
    assert_no_leftovers(&base);

    // Something made a new, empty catalog between the two renames.
    std::fs::rename(dir.join("catalog.db"), dir.join(LEFTOVERS[1])).unwrap();
    let other = unique_temp_dir("compact_other_new");
    drop(open(&other));
    std::fs::copy(other.join("catalog/catalog.db"), dir.join("catalog.db")).unwrap();
    let err = SqliteCatalog::open(&dir).err().expect("both files kept");
    assert!(err.to_string().contains("Both files were kept"), "{err}");
    std::fs::remove_file(dir.join("catalog.db")).unwrap();
    let recovered = open(&base);
    assert_eq!(contents(&recovered), before);
    drop(recovered);
    std::fs::remove_dir_all(other).unwrap();
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn a_switch_that_fails_is_undone() {
    let (base, catalog) = half_empty("compact_undo");
    let before = contents(&catalog);
    let dir = base.join("catalog");
    // A folder in the way makes the first rename fail. The copy vanishes before the second, or
    // is damaged after it, so that the catalog does not open.
    let blocked = dir.join(LEFTOVERS[1]).join("x");
    let (copy, live) = (dir.join(LEFTOVERS[0]), dir.join("catalog.db"));
    type Fault = Box<dyn Fn() + Send + Sync>;
    let faults: [(Step, Fault); 3] = [
        (
            Step::Closed,
            Box::new(move || std::fs::create_dir_all(&blocked).unwrap()),
        ),
        (
            Step::OldMoved,
            Box::new(move || std::fs::remove_file(&copy).unwrap()),
        ),
        (
            Step::CopyMoved,
            Box::new(move || std::fs::write(&live, [7; 8192]).unwrap()),
        ),
    ];
    for (step, fault) in faults {
        let run = stopping_at(move |at| {
            if at == step {
                fault();
            }
        });
        assert!(catalog.compact(&run).is_err());
        assert_eq!(contents(&catalog), before, "{step:?}");
        drop(catalog.lock().unwrap());
        if step == Step::Closed {
            std::fs::remove_dir_all(dir.join(LEFTOVERS[1])).unwrap();
        }
        assert_no_leftovers(&base);
    }
    catalog.compact(&Arc::default()).unwrap();
    assert_eq!(contents(&catalog), before);
    drop(catalog);
    std::fs::remove_dir_all(base).unwrap();
}

/// Compacting may give rows of a table without an explicit row ID a new one. No table on this
/// list has its row ID stored anywhere. Check that before adding one.
#[test]
fn tables_with_implicit_row_ids_are_known() {
    let base = unique_temp_dir("compact_rowids");
    let catalog = open(&base);
    let implicit: Vec<String> = catalog
        .checkout_reader()
        .unwrap()
        .prepare(
            "SELECT l.name FROM pragma_table_list l WHERE l.schema='main' AND l.type='table'
             AND l.wr=0 AND l.name NOT LIKE 'sqlite_%'
             AND NOT EXISTS(SELECT 1 FROM pragma_table_info(l.name) c
                            WHERE c.pk=1 AND c.type='INTEGER'
                              AND (SELECT count(*) FROM pragma_table_info(l.name) WHERE pk>0)=1)
             ORDER BY l.name",
        )
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let known = "automation_switches crawl_range_leases download_partials file_epochs \
                 filesystem_operations group_aliases grouping_rejections id_reservations monotonic_id_floors \
                 newsgroup_directory pending_local_deletions policy_affected_file_rules \
                 policy_ruled_locations selection_manifest_items settings";
    assert_eq!(implicit.join(" "), known);
    drop(catalog);
    std::fs::remove_dir_all(base).unwrap();
}
