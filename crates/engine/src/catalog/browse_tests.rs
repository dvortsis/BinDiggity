//! The ordered walk must return exactly what sorting the whole population would.
use super::{
    AggregateWait, BrowseSetItem, CrawlCandidate, FileBrowseRequest, IngestRecord, SqliteCatalog,
    aggregate::Rank,
    generate_synthetic_corpus,
    grouped_list::GroupedOptions,
    repository::publication,
    test_support::count,
    tests::Fixture,
    threaded::{
        ThreadGroupKey, ThreadLevelSpec, ThreadNodesRequest, ThreadNodesResponse,
        ThreadPathSegment, ThreadSortBy,
    },
};
use crate::policies::PolicyEngine;
use bindiggity_contracts::*;
use rusqlite::Connection;
use std::collections::BTreeSet;
use std::time::Duration;

pub(super) const NOW: AggregateWait = AggregateWait {
    small: Duration::from_secs(30),
    large: Duration::from_secs(30),
};

pub(super) fn sql(cat: &SqliteCatalog, sql: &str) {
    cat.lock().unwrap().conn.execute_batch(sql).unwrap();
}

/// Three newsgroups with cross-posts, equal and unknown sort values.
pub(super) fn catalog(files: usize) -> (Fixture, Vec<GroupId>, Vec<EpochId>) {
    let fx = Fixture::new("browse_position");
    let cat = &fx.catalog;
    let mut groups = Vec::new();
    let mut epochs = Vec::new();
    for name in ["alt.test.one", "alt.test.two", "alt.test.three"] {
        let (_, group, epoch) = cat
            .ensure_provider_group_epoch("p", "news.example", 563, name)
            .unwrap();
        groups.push(group);
        epochs.push(epoch);
    }
    ingest(cat, &epochs, 0, files);
    sql(
        cat,
        "UPDATE files SET post_date_utc=NULL WHERE file_id%11=0;
         UPDATE files SET post_date_utc=1700000000+file_id%7 WHERE file_id%3=0;
         UPDATE files SET known_bytes=file_id%5 WHERE file_id%2=0;
         UPDATE files SET known_bytes=NULL WHERE file_id%13=0;
         UPDATE files SET extension=NULL WHERE file_id%9=0;
         UPDATE files SET extension='png' WHERE file_id%4=0;
         UPDATE files SET display_filename=NULL WHERE file_id%17=0;
         UPDATE files SET completeness='known_incomplete' WHERE file_id%6=0;
         INSERT INTO files_fts(files_fts) VALUES('rebuild');
         UPDATE catalog_meta SET catalog_revision=catalog_revision+1;",
    );
    (fx, groups, epochs)
}

fn ingest(cat: &SqliteCatalog, epochs: &[EpochId], from: usize, to: usize) {
    let mut rows: Vec<IngestRecord> = Vec::new();
    for mut row in generate_synthetic_corpus(99, to).split_off(from) {
        let n = row.article_number as usize;
        row.epoch_id = epochs[n % 2];
        if n.is_multiple_of(5) {
            // Cross-post: the same article in a second newsgroup.
            rows.push(IngestRecord {
                epoch_id: epochs[2],
                ..row.clone()
            });
        }
        rows.push(row);
    }
    cat.ingest_batch(&rows).unwrap();
}

pub(super) fn ast(scope: QueryScope, sort_keys: Vec<SortKey>, page_size: u32) -> QueryAst {
    QueryAst {
        semantic_version: 1,
        content_type: ContentType::Photos,
        projection: Projection::Files,
        scope,
        set_gate: None,
        member_selector: None,
        hierarchy_keys: vec![],
        sort_keys,
        include_singletons_in_sets: false,
        hide_known_incomplete: false,
        evaluated_at_utc_secs: 0,
        timezone_offset_secs: 0,
        page_size,
    }
}

fn request<'a>(ast: &'a QueryAst, cursor: Option<&'a str>) -> FileBrowseRequest<'a> {
    FileBrowseRequest {
        ast,
        search_phrase: None,
        max_crosspost_groups: None,
        branch: None,
        cursor,
    }
}

fn all_pages(cat: &SqliteCatalog, ast: &QueryAst, search: Option<&str>) -> Vec<i64> {
    let mut cursor: Option<String> = None;
    let mut ids = Vec::new();
    loop {
        let page = cat
            .browse_files(
                FileBrowseRequest {
                    search_phrase: search,
                    ..request(ast, cursor.as_deref())
                },
                NOW,
            )
            .unwrap();
        ids.extend(page.items.iter().map(|f| f.file_id.get()));
        assert!(ids.len() < 10_000, "paging does not terminate");
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => return ids,
        }
    }
}

/// The general query compiler, which sorts the whole population.
fn expected(cat: &SqliteCatalog, ast: &QueryAst, search: Option<&str>) -> Vec<i64> {
    let (_, rules) = PolicyEngine(cat).query_predicate_rules().unwrap();
    let inputs = crate::query::QueryInputs {
        inline_predicate_rules: Some(rules),
        search_phrase: search,
        unbounded: true,
        ..Default::default()
    };
    let whole = QueryAst {
        page_size: 100_000,
        ..ast.clone()
    };
    let compiled = crate::query::compile_browse(&whole, &inputs).unwrap();
    cat.execute_file_query_page(&compiled, 0)
        .unwrap()
        .items
        .iter()
        .map(|f| f.file_id.get())
        .collect()
}

fn sorts() -> Vec<Vec<SortKey>> {
    use AttributeKey::*;
    let mut sorts = vec![vec![]];
    for field in [
        PostDateUtc,
        SizeBytes,
        Filename,
        Subject,
        Sender,
        Extension,
        Completeness,
    ] {
        for direction in [SortDirection::Asc, SortDirection::Desc] {
            for null_ordering in [NullOrdering::UnknownFirst, NullOrdering::UnknownLast] {
                sorts.push(vec![SortKey {
                    field,
                    direction,
                    null_ordering,
                }]);
            }
        }
    }
    let mut two = sorts[5].clone();
    two.push(sorts[2][0].clone());
    sorts.push(two);
    sorts
}

#[test]
fn every_sort_and_scope_pages_like_a_full_sort() {
    let (fx, groups, _) = catalog(400);
    let cat = &fx.catalog;
    for forced in [false, true] {
        super::browse::FORCE_WALK.set(forced);
        for scope in [
            QueryScope::Group(groups[0]),
            QueryScope::Group(groups[2]),
            QueryScope::FollowedGroups,
            QueryScope::VirtualGroups(vec![groups[1], groups[2]]),
        ] {
            for sort in sorts() {
                let ast = ast(scope.clone(), sort.clone(), 37);
                let got = all_pages(cat, &ast, None);
                assert_eq!(
                    got,
                    expected(cat, &ast, None),
                    "{scope:?} {sort:?} walk={forced}"
                );
                assert_eq!(got.len(), got.iter().collect::<BTreeSet<_>>().len());
            }
        }
    }
    super::browse::FORCE_WALK.set(false);
    fx.cleanup();
}

/// An index finds a sender's files, which must be all that reading the newsgroup finds.
#[test]
fn a_filter_by_sender_finds_what_reading_everything_finds() {
    use AttributeKey::{Extension, Sender};
    let (fx, groups, _) = catalog(4_000);
    let cat = &fx.catalog;
    // This one is known only from an NZB, so no crawl has listed its sender.
    let nzb = r#"<?xml version="1.0"?><nzb xmlns="http://www.newzbin.com/DTD/2003/nzb">
        <file poster="Only In Nzb &lt;nzb@test.invalid&gt;" date="1700000000" subject="&quot;nzb only.jpg&quot; yEnc (1/1)">
        <groups><group>alt.test.one</group></groups>
        <segments><segment bytes="10" number="1">nzb-only@test.invalid</segment></segments></file></nzb>"#;
    crate::nzb::import_nzb_into_catalog(cat, nzb.as_bytes(), None).unwrap();
    let known: Vec<String> = cat
        .with_reader(|db| {
            db.prepare("SELECT normalized_sender FROM senders ORDER BY sender_id LIMIT 3")
                .and_then(|mut q| q.query_map([], |r| r.get(0))?.collect())
                .map_err(super::repository::persistence)
        })
        .unwrap();
    let eq = |field, value: &str| {
        let value = value.to_owned();
        MemberExpr::Leaf(FieldPredicate::Eq { field, value })
    };
    let like = |value: &str| {
        let (field, value) = (Sender, value.to_owned());
        MemberExpr::Leaf(FieldPredicate::Matches { field, value })
    };
    let part = known[1].split('@').next().unwrap().to_uppercase();
    let png = || eq(Extension, "png");
    let filters = [
        (eq(Sender, &known[0]), true),
        (eq(Sender, "nobody"), false),
        (like(&part), true),
        (like("only in nzb"), true),
        (like("no%such_one"), false),
        (like("*@*"), true),
        (
            MemberExpr::Or(vec![eq(Sender, &known[0]), like(&part)]),
            true,
        ),
        (MemberExpr::Or(vec![eq(Sender, &known[0]), png()]), true),
        (MemberExpr::And(vec![png(), eq(Sender, &known[0])]), true),
        (MemberExpr::Not(Box::new(eq(Sender, &known[0]))), true),
    ];
    for scope in [
        QueryScope::Group(groups[0]),
        QueryScope::VirtualGroups(groups.clone()),
    ] {
        for (filter, any) in &filters {
            let mut ast = ast(scope.clone(), sorts()[2].clone(), 700);
            ast.member_selector = Some(filter.clone());
            let all = expected(cat, &ast, None);
            assert_eq!(!all.is_empty(), *any, "{filter:?}");
            assert_eq!(all_pages(cat, &ast, None), all, "{filter:?}");
            let (_, summary) = cat.browse_summary(request(&ast, None), NOW).unwrap();
            assert_eq!(summary.total, all.len() as u64, "{filter:?}");
        }
    }
    fx.cleanup();
}

#[test]
fn filters_search_and_hide_rules_apply_to_the_walk() {
    let (fx, groups, _) = catalog(400);
    let cat = &fx.catalog;
    let policy = PolicyEngine(cat);
    let hidden = MemberExpr::Leaf(FieldPredicate::Eq {
        field: AttributeKey::Extension,
        value: "png".into(),
    });
    policy
        .create_rule(
            "hide",
            "predicate",
            None,
            Some(&serde_json::to_string(&hidden).unwrap()),
        )
        .unwrap();
    policy
        .create_rule("block", "logical_file", Some(1), None)
        .unwrap();
    // Hiding the only source of a file in one newsgroup removes it from that scope.
    let location = count(
        cat,
        "SELECT location_id FROM article_locations WHERE article_number=3",
    );
    policy
        .create_rule("hide", "source_observation", Some(location), None)
        .unwrap();
    for forced in [false, true] {
        super::browse::FORCE_WALK.set(forced);
        for sort in [sorts()[3].clone(), sorts()[0].clone(), sorts()[7].clone()] {
            let mut ast = ast(QueryScope::FollowedGroups, sort, 10);
            for search in [None, Some("photo"), Some("no such words")] {
                assert_eq!(
                    all_pages(cat, &ast, search),
                    expected(cat, &ast, search),
                    "walk={forced} {search:?}"
                );
            }
            ast.hide_known_incomplete = true;
            ast.member_selector = Some(MemberExpr::Leaf(FieldPredicate::LteI64 {
                field: AttributeKey::SizeBytes,
                value: 3,
            }));
            let found = all_pages(cat, &ast, None);
            assert!(!found.is_empty());
            assert_eq!(found, expected(cat, &ast, None));
            ast.scope = QueryScope::Group(groups[1]);
            assert_eq!(all_pages(cat, &ast, None), expected(cat, &ast, None));
        }
    }
    super::browse::FORCE_WALK.set(false);
    // Naming files finds the same ones as paging through the scope.
    let mut query = ast(QueryScope::FollowedGroups, sorts()[0].clone(), 10);
    query.hide_known_incomplete = true;
    let ids: Vec<_> = (1..=450).filter_map(FileId::new).collect();
    let request = super::FileBrowseRequest {
        ast: &query,
        search_phrase: Some("photo"),
        max_crosspost_groups: None,
        branch: None,
        cursor: None,
    };
    let mut wanted = all_pages(cat, &query, Some("photo"));
    wanted.sort_unstable();
    let named = cat.matching_files(request, &ids).unwrap().1;
    let named: Vec<_> = named.into_iter().map(|id| id.get()).collect();
    assert!(!named.is_empty());
    assert_eq!(named, wanted);
    fx.cleanup();
}

#[test]
fn paging_continues_while_a_crawl_commits() {
    let (fx, _, epochs) = catalog(300);
    let cat = &fx.catalog;
    let newest = vec![SortKey {
        field: AttributeKey::PostDateUtc,
        direction: SortDirection::Desc,
        null_ordering: NullOrdering::UnknownLast,
    }];
    let ast = ast(QueryScope::FollowedGroups, newest, 25);
    let before = expected(cat, &ast, None);
    let mut seen = Vec::new();
    let mut cursor: Option<String> = None;
    let mut crawled = 300;
    loop {
        let page = cat
            .browse_files(request(&ast, cursor.as_deref()), NOW)
            .unwrap();
        seen.extend(page.items.iter().map(|f| f.file_id.get()));
        // New posts arrive between every two pages, some of them in the range ahead.
        ingest(cat, &epochs, crawled, crawled + 20);
        sql(
            cat,
            &format!(
                "UPDATE files SET post_date_utc=1700000000+file_id%250 WHERE file_id>{crawled}"
            ),
        );
        crawled += 20;
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    assert!(crawled > 300 + 10 * 20, "fewer than ten pages");
    let unique: BTreeSet<_> = seen.iter().copied().collect();
    assert_eq!(unique.len(), seen.len(), "a file was shown twice");
    let unchanged: Vec<_> = seen.into_iter().filter(|id| *id <= 300).collect();
    assert_eq!(unchanged, before, "an existing file was skipped or moved");
    fx.cleanup();
}

#[test]
fn a_policy_change_or_foreign_cursor_is_refused() {
    let (fx, _, _) = catalog(60);
    let cat = &fx.catalog;
    let ast = ast(QueryScope::FollowedGroups, sorts()[3].clone(), 5);
    let page = cat.browse_files(request(&ast, None), NOW).unwrap();
    let cursor = page.next_cursor.unwrap();
    assert!(cursor.ends_with(":5"));
    cat.browse_files(request(&ast, Some(&cursor)), NOW).unwrap();
    let mut other = ast.clone();
    other.sort_keys.clear();
    for bad in [cursor.as_str(), "x", "1:1:zz:5", "1:1:7b7d:5"] {
        assert!(matches!(
            cat.browse_files(request(&other, Some(bad)), NOW),
            Err(ContractError::InvalidQuery(_))
        ));
    }
    PolicyEngine(cat)
        .create_rule("hide", "logical_file", Some(2), None)
        .unwrap();
    assert!(matches!(
        cat.browse_files(request(&ast, Some(&cursor)), NOW),
        Err(ContractError::StaleRevision)
    ));
    fx.cleanup();
}

/// `file_groups` and its counters must equal the join they replace.
fn assert_projection(cat: &SqliteCatalog, step: &str) {
    let source = "SELECT * FROM (SELECT DISTINCT ep.group_id,
            CASE f.content_type WHEN 'photos' THEN 0 WHEN 'videos' THEN 1 WHEN 'archives' THEN 2 WHEN 'nzb' THEN 4 ELSE 3 END AS kind,
            f.file_id,f.post_date_utc
        FROM file_segments s JOIN files f USING(file_id) JOIN article_locations l USING(article_id)
        JOIN numbering_epochs ep USING(epoch_id)
        UNION SELECT ng.group_id,
            CASE f.content_type WHEN 'photos' THEN 0 WHEN 'videos' THEN 1 WHEN 'archives' THEN 2 WHEN 'nzb' THEN 4 ELSE 3 END,
            f.file_id,f.post_date_utc
        FROM nzb_file_groups n JOIN files f USING(file_id) JOIN newsgroups ng USING(group_name)
        WHERE NOT EXISTS(SELECT 1 FROM file_segments s JOIN article_locations l USING(article_id) WHERE s.file_id=f.file_id))";
    let derived = "SELECT group_id,kind,file_id,post_date_utc FROM file_groups";
    for (a, b) in [(source, derived), (derived, source)] {
        assert_eq!(
            count(cat, &format!("SELECT count(*) FROM ({a} EXCEPT {b})")),
            0,
            "{step}"
        );
    }
    assert_eq!(
        count(
            cat,
            "SELECT count(*) FROM (
                SELECT group_id,kind,count(*) FROM file_groups GROUP BY 1,2
                EXCEPT SELECT group_id,kind,file_count FROM group_file_counts)
             "
        ),
        0,
        "{step}"
    );
    assert_eq!(
        count(
            cat,
            "SELECT coalesce(sum(file_count),0) FROM group_file_counts"
        ),
        count(cat, "SELECT count(*) FROM file_groups"),
        "{step}"
    );
}

#[test]
fn the_newsgroup_projection_follows_every_change() {
    let (fx, groups, epochs) = catalog(120);
    let cat = &fx.catalog;
    assert_projection(cat, "ingest and update");
    ingest(cat, &epochs, 100, 140);
    assert_projection(cat, "replay and append");
    for (step, change) in [
        (
            "retype",
            "UPDATE files SET content_type='videos' WHERE file_id%3=0",
        ),
        (
            "redate",
            "UPDATE files SET post_date_utc=5 WHERE file_id%5=0",
        ),
        (
            "name NZB newsgroups",
            "INSERT INTO nzb_file_groups SELECT file_id,'alt.test.two' FROM files WHERE file_id%4=0
             UNION ALL SELECT file_id,'alt.test.nzb' FROM files WHERE file_id%4<2;",
        ),
        (
            "leave only the NZB newsgroups",
            "DELETE FROM article_locations WHERE article_id IN
                (SELECT article_id FROM file_segments WHERE file_id%8=0)",
        ),
        (
            "create an NZB newsgroup",
            "INSERT INTO newsgroups(group_id,group_name,followed) VALUES(50,'alt.test.nzb',1)",
        ),
        (
            "retype NZB files",
            "UPDATE files SET content_type='archives' WHERE file_id%16=0",
        ),
        (
            "drop some NZB newsgroups",
            "DELETE FROM nzb_file_groups WHERE file_id%24=0",
        ),
        (
            "locate an NZB file again",
            "INSERT INTO article_locations(article_id,epoch_id,article_number,observed_at_utc)
                SELECT article_id,1,500000+article_id,0 FROM file_segments WHERE file_id%40=0",
        ),
        (
            "unlink segments",
            "DELETE FROM file_segments WHERE file_id%7=0",
        ),
        (
            "drop locations",
            "DELETE FROM article_locations WHERE location_id%6=0",
        ),
        (
            "move locations",
            "UPDATE article_locations SET epoch_id=(SELECT max(epoch_id) FROM numbering_epochs),
                article_number=article_number+100000 WHERE location_id%10=1",
        ),
        (
            "move segments",
            "UPDATE file_segments SET file_id=2,part_number=segment_id+10 WHERE segment_id%9=4",
        ),
    ] {
        sql(cat, change);
        assert_projection(cat, step);
    }
    cat.execute_group_removal(groups[1], true, false).unwrap();
    assert_projection(cat, "remove newsgroup");
    sql(
        cat,
        "INSERT OR IGNORE INTO nzb_file_groups SELECT file_id,'alt.test.nzb' FROM files;
         INSERT INTO bookmarks(target_kind,target_id,label,created_at_utc)
            SELECT 'file',file_id,'keep',0 FROM files WHERE file_id%2=0;",
    );
    cat.execute_group_removal(groups[0], false, false).unwrap();
    assert_projection(cat, "remove the newsgroup of files an NZB names");
    sql(
        cat,
        "INSERT INTO files_fts(files_fts,rank) VALUES('integrity-check',1)",
    );
    fx.cleanup();
}

#[test]
fn threads_page_and_count_like_the_exact_query() {
    let (fx, _, epochs) = catalog(400);
    let cat = &fx.catalog;
    let mut req = ThreadNodesRequest {
        scope: QueryScope::FollowedGroups,
        content_type: Some(ContentType::Photos),
        member_selector: None,
        search_phrase: None,
        max_crosspost_groups: None,
        hide_known_incomplete: false,
        evaluated_at_utc_secs: 0,
        timezone_offset_secs: 0,
        levels: vec![ThreadLevelSpec {
            key: ThreadGroupKey::Sender,
            sort_by: ThreadSortBy::Count,
            direction: SortDirection::Desc,
        }],
        path: vec![],
        leaf_sort_keys: sorts()[3].clone(),
        cursor: None,
        page_size: Some(7),
        within: vec![],
    };
    // Branches: later pages read the first page's list even after a crawl batch,
    // as long as that list is still held.
    let exact = cat.query_thread_nodes(&req, &[]).unwrap();
    let first = cat.browse_thread_nodes(&req, NOW).unwrap();
    let show =
        |r: &super::threaded::ThreadNodesResponse| serde_json::to_value(&r.branches).unwrap();
    assert_eq!(show(&first), show(&exact));
    assert_eq!(first.total_distinct, exact.total_distinct);
    ingest(cat, &epochs, 400, 420);
    let mut later = req.clone();
    later.cursor = first.next_cursor.clone();
    let mut from_exact = req.clone();
    from_exact.cursor = exact.next_cursor;
    assert_eq!(
        cat.browse_thread_nodes(&later, NOW).unwrap().branches.len(),
        7
    );
    assert!(matches!(
        cat.query_thread_nodes(&from_exact, &[]),
        Err(ContractError::StaleRevision)
    ));
    // Files in date order keep paging across the crawl.
    req.path.push(ThreadPathSegment {
        key: ThreadGroupKey::Sender,
        value: first.branches[0].value.clone(),
        set_id: None,
    });
    let whole = cat
        .query_thread_nodes(
            &ThreadNodesRequest {
                page_size: Some(200),
                ..req.clone()
            },
            &[],
        )
        .unwrap();
    req.page_size = Some(2);
    let mut files = Vec::new();
    loop {
        let page = cat.browse_thread_nodes(&req, NOW).unwrap();
        assert_eq!(page.total_distinct, whole.total_distinct);
        files.extend(page.files);
        req.cursor = page.next_cursor;
        if req.cursor.is_none() {
            break;
        }
    }
    assert_eq!(
        serde_json::to_value(files).unwrap(),
        serde_json::to_value(whole.files).unwrap()
    );
    fx.cleanup();
}

#[test]
fn slow_counts_never_hold_the_page() {
    let (fx, _, _) = catalog(200);
    let cat = &fx.catalog;
    let mut ast = ast(QueryScope::FollowedGroups, vec![], 10);
    ast.hierarchy_keys = vec![AttributeKey::Sender];
    let none = AggregateWait {
        small: Duration::ZERO,
        large: Duration::ZERO,
    };
    let page = cat.browse_files(request(&ast, None), none).unwrap();
    assert_eq!(page.items.len(), 10);
    assert!(page.summary.pending && !page.summary.total_is_exact);
    // The same work finishes in the background and answers the next request.
    let (_, summary) = cat.browse_summary(request(&ast, None), NOW).unwrap();
    assert!(!summary.pending && summary.total_is_exact);
    assert_eq!(summary.total, expected(cat, &ast, None).len() as u64);
    assert!(!summary.hierarchy[0].1.is_empty());
    let page = cat.browse_files(request(&ast, None), none).unwrap();
    assert_eq!(page.summary, summary);
    fx.cleanup();
}

#[test]
fn a_browse_request_evaluates_its_population_once() {
    let (fx, _, _) = catalog(200);
    let cat = &fx.catalog;
    let mut ast = ast(QueryScope::FollowedGroups, sorts()[3].clone(), 10);
    ast.hierarchy_keys = vec![
        AttributeKey::Sender,
        AttributeKey::Extension,
        AttributeKey::Completeness,
    ];
    let before = cat.aggregates.runs();
    let page = cat.browse_files(request(&ast, None), NOW).unwrap();
    assert_eq!(page.summary.hierarchy.len(), 3);
    assert_eq!(
        cat.aggregates.runs(),
        before + 1,
        "total and every hierarchy"
    );
    let next = page.next_cursor.unwrap();
    cat.browse_files(request(&ast, Some(&next)), NOW).unwrap();
    assert_eq!(cat.aggregates.runs(), before + 1, "later pages reuse it");
    fx.cleanup();
}

#[test]
fn a_costly_result_is_made_anew_at_once_after_the_user_changes_a_set() {
    let (fx, _, _) = catalog(20);
    let cat = &fx.catalog;
    let read = |answer: i64| {
        let meta = cat.with_reader(|db| Ok(publication(db).unwrap())).unwrap();
        let slow = move |_: &Connection| {
            std::thread::sleep(Duration::from_millis(300));
            Ok(vec![answer])
        };
        let found = (cat.aggregates).get([7; 32], Rank::List, meta, Duration::from_secs(10), slow);
        found.unwrap().unwrap().value[0]
    };
    let crawl = || {
        sql(
            cat,
            "UPDATE catalog_meta SET catalog_revision=catalog_revision+1",
        )
    };
    assert_eq!(read(1), 1);
    crawl();
    let runs = cat.aggregates.runs();
    assert_eq!(read(2), 1);
    assert_eq!(cat.aggregates.runs(), runs, "a crawl alone has to wait");
    cat.create_set(&[FileId(1), FileId(2)], Some("mine"), None)
        .unwrap();
    assert_eq!(read(3), 1, "the old one shows meanwhile");
    assert_eq!(cat.aggregates.runs(), runs + 1);
    while cat.aggregates.runs() == runs + 1 && read(4) != 3 {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(cat.aggregates.runs(), runs + 1, "made once for one change");
    fx.cleanup();
}

#[test]
fn reads_finish_while_a_crawl_commit_holds_the_writer() {
    let (fx, groups, _) = catalog(200);
    let cat = &fx.catalog;
    let writer = cat.lock().unwrap();
    writer
        .conn
        .execute_batch(
            "BEGIN IMMEDIATE; UPDATE catalog_meta SET catalog_revision=catalog_revision+1",
        )
        .unwrap();
    let (done, finished) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            let ast = ast(QueryScope::Group(groups[0]), vec![], 10);
            let page = cat.browse_files(request(&ast, None), NOW).unwrap();
            let id = page.items[0].file_id;
            let engine = PolicyEngine(cat);
            engine.evaluate_file_permissions(id).unwrap();
            engine.query_predicate_rules().unwrap();
            engine.sync_blocked_file_ids(None).unwrap();
            cat.get_file_segments(id).unwrap();
            cat.list_newsgroups().unwrap();
            cat.list_newsgroups_enriched().unwrap();
            cat.list_provider_endpoints().unwrap();
            cat.list_hidden_files().unwrap();
            cat.list_local_copies().unwrap();
            crate::jobs::JobStore(cat).list().unwrap();
            done.send(()).unwrap();
        });
        // Release the writer in every case, so that a failure does not hang.
        let result = finished.recv_timeout(Duration::from_secs(20));
        writer.conn.execute_batch("ROLLBACK").unwrap();
        drop(writer);
        result.expect("a read waited for the writer");
    });
    fx.cleanup();
}

#[test]
fn removing_an_empty_group_does_not_read_the_others() {
    use std::sync::atomic::{AtomicU64, Ordering};
    let (fx, _, _) = catalog(5_000);
    let cat = &fx.catalog;
    let (_, empty, _) = cat
        .ensure_provider_group_epoch("p", "news.example.net", 563, "alt.test.empty")
        .unwrap();
    // With these numbers, starting from the files looks cheaper than starting from the group.
    cat.lock().unwrap().conn.execute_batch("ANALYZE").unwrap();
    assert!(!cat.group_removal_needs_steps(empty).unwrap());
    let steps = std::sync::Arc::new(AtomicU64::new(0));
    let counted = steps.clone();
    let count = move || {
        counted.fetch_add(100, Ordering::Relaxed);
        false
    };
    let mut writer = cat.lock().unwrap();
    writer.conn.progress_handler(100, Some(count)).unwrap();
    drop(writer);
    cat.execute_group_removal(empty, false, false).unwrap();
    let steps = steps.load(Ordering::Relaxed);
    assert!(steps < 5_000, "{steps} steps for a group without posts");
    fx.cleanup();
}

#[test]
fn what_someone_clicks_goes_before_the_queued_batches_of_crawls() {
    let (fx, _, epochs) = catalog(1);
    let cat = &fx.catalog;
    let order = std::sync::Mutex::new(Vec::new());
    let writer = cat.lock().unwrap();
    std::thread::scope(|scope| {
        for n in 0..3 {
            let (order, epoch) = (&order, epochs[0]);
            scope.spawn(move || {
                let range = 1_000 + n * 10;
                cat.ingest_crawl_batch(epoch, range, range + 9, "processed", &[])
                    .unwrap();
                order.lock().unwrap().push("batch");
            });
        }
        std::thread::sleep(Duration::from_millis(100));
        scope.spawn(|| {
            let writer = cat.lock().unwrap();
            order.lock().unwrap().push("click");
            drop(writer);
        });
        std::thread::sleep(Duration::from_millis(100));
        drop(writer);
    });
    assert_eq!(*order.lock().unwrap(), ["click", "batch", "batch", "batch"]);
    fx.cleanup();
}

#[test]
fn crawl_batches_group_parts_and_cross_posts_and_keep_derived_rows() {
    let (fx, _, epochs) = catalog(0);
    let cat = &fx.catalog;
    let part = |number: i64, name: &str, part: i64, id: &str| CrawlCandidate {
        message_id: Some(id.into()),
        raw_subject: format!("{name} ({part}/3)"),
        base_subject: name.into(),
        sender: Some("Poster@Example".into()),
        post_date_utc: Some(1_700_000_000 + number),
        declared_bytes: Some(10),
        article_number: number,
        observed_at_utc: 1,
        filename: name.ends_with(".jpg").then(|| name.into()),
        content_type: ContentType::Photos,
        part_number: part,
        total_parts: 3,
        range_start: (part - 1) * 10,
        range_end: part * 10 - 1,
    };
    let store = |epoch, rows: &[CrawlCandidate]| {
        let lo = rows.iter().map(|r| r.article_number).min().unwrap() as u64;
        let hi = rows.iter().map(|r| r.article_number).max().unwrap() as u64;
        let counts = cat
            .ingest_crawl_batch(epoch, lo, hi, "processed", rows)
            .unwrap();
        assert_projection(cat, "crawl batch");
        // Fails if the search index differs from the files table.
        sql(
            cat,
            "INSERT INTO files_fts(files_fts,rank) VALUES('integrity-check',1)",
        );
        (counts.inserted, counts.ignored)
    };
    let shape = || {
        cat.with_reader(|db| {
            Ok(db
                .prepare(
                    "SELECT file_id,group_concat(part_number,',') FROM
                     (SELECT * FROM file_segments ORDER BY part_number) GROUP BY file_id ORDER BY file_id",
                )
                .unwrap()
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap()
                .collect::<rusqlite::Result<Vec<(i64, String)>>>()
                .unwrap())
        })
        .unwrap()
    };
    // The same name posted twice, out of order, over two batches.
    let first = [
        part(1, "a.jpg", 2, "<a2>"),
        part(2, "a.jpg", 1, "<a1>"),
        part(3, "a.jpg", 2, "<b2>"),
        part(4, "words", 1, "<w1>"),
    ];
    assert_eq!(store(epochs[0], &first), (4, 0));
    let before = shape();
    let ids: Vec<i64> = before.iter().map(|f| f.0).collect();
    let second = [
        part(5, "a.jpg", 1, "<b1>"),
        part(6, "a.jpg", 3, "<b3>"),
        part(7, "a.jpg", 3, "<a3>"),
        part(8, "words", 2, "<w2>"),
    ];
    store(epochs[0], &second);
    let expected = vec![
        (ids[0], "1,2,3".to_owned()),
        (ids[1], "1,2,3".to_owned()),
        (ids[2], "1,2".to_owned()),
    ];
    assert_eq!(shape(), expected);
    // A repeated crawl of the same range changes nothing.
    let revision = fx.revision();
    assert_eq!(store(epochs[0], &second), (0, 4));
    assert_eq!((shape(), fx.revision()), (expected.clone(), revision));
    // A cross-post joins the other newsgroup with the file it already has.
    let cross = [part(1, "a.jpg", 1, "<a1>"), part(2, "a.jpg", 2, "<a2>")];
    assert_eq!(store(epochs[1], &cross), (2, 0));
    assert_eq!(shape(), expected);
    assert_eq!(count(cat, "SELECT count(*) FROM file_groups"), 4);
    // Also when an earlier version stored that file without its name.
    let mut named = part(3, "words", 1, "<w1>");
    named.filename = Some("words.nfo".into());
    assert_eq!(store(epochs[1], &[named]), (1, 0));
    assert_eq!(shape(), expected);
    // A part with a date of its own joins a file under the date of the file, also when the
    // article was stored before from the other newsgroup.
    assert_eq!(store(epochs[0], &[part(9, "c.jpg", 1, "<c1>")]).0, 1);
    assert_eq!(store(epochs[1], &[part(500, "d.jpg", 2, "<c2>")]).0, 1);
    sql(
        cat,
        "DELETE FROM file_segments WHERE file_id=(SELECT max(file_id) FROM files)",
    );
    assert_eq!(store(epochs[0], &[part(900, "c.jpg", 2, "<c2>")]).0, 1);
    let parts = "SELECT count(*) FROM file_segments s JOIN files f USING(file_id)
        JOIN file_groups g USING(file_id) WHERE f.display_filename='c.jpg'";
    assert_eq!(count(cat, parts), 4, "two parts in two newsgroups");
    fx.cleanup();
}

#[test]
fn message_ids_are_found_after_a_crash_a_restore_and_a_foreign_insert() {
    let (fx, _, epochs) = catalog(0);
    let cat = &fx.catalog;
    let dir = cat.catalog_dir().to_owned();
    let find = |cat: &SqliteCatalog, id: &str| {
        let writer = cat.lock().unwrap();
        cat.messages.begin(&writer.conn).unwrap();
        cat.messages.find(&writer.conn, &[id]).unwrap().remove(id)
    };
    let insert = |id: i64, message: &str| {
        sql(
            cat,
            &format!(
                "INSERT INTO articles(article_id,message_id,raw_subject) VALUES({id},'{message}','s')"
            ),
        );
    };
    ingest(cat, &epochs, 0, 30);
    // Written without the index, as a restore does.
    insert(1000, "<raw@x>");
    assert_eq!(find(cat, "<raw@x>"), Some(1000));
    assert_eq!(find(cat, "<absent@x>"), None);
    // A deleted article is gone at once, and its ID never returns.
    sql(cat, "DELETE FROM articles WHERE article_id=1000");
    assert_eq!(find(cat, "<raw@x>"), None);
    sql(
        cat,
        "INSERT INTO articles(message_id,raw_subject) VALUES('<next@x>','s')",
    );
    assert_eq!(find(cat, "<next@x>"), Some(1001));
    // An entry from a transaction that was rolled back names nothing.
    {
        let writer = cat.lock().unwrap();
        writer.conn.execute_batch("BEGIN IMMEDIATE").unwrap();
        cat.messages.begin(&writer.conn).unwrap();
        writer
            .conn
            .execute_batch("INSERT INTO articles(message_id,raw_subject) VALUES('<undone@x>','s')")
            .unwrap();
        cat.messages.inserted("<undone@x>", 1002).unwrap();
        writer.conn.execute_batch("ROLLBACK").unwrap();
    }
    assert_eq!(find(cat, "<undone@x>"), None);
    insert(1002, "<other@x>");
    assert_eq!(find(cat, "<undone@x>"), None);
    assert_eq!(find(cat, "<other@x>"), Some(1002));
    // An older catalog under a newer index, and an index that cannot be read.
    sql(
        cat,
        "DELETE FROM articles WHERE article_id>1001; UPDATE sqlite_sequence SET seq=1001 WHERE name='articles'",
    );
    insert(1002, "<restored@x>");
    let Fixture { base, catalog } = fx;
    drop(catalog);
    let cat = SqliteCatalog::open(&dir).unwrap();
    sql(&cat, "UPDATE message_index_owner SET token='another'");
    assert_eq!(find(&cat, "<restored@x>"), Some(1002));
    drop(cat);
    std::fs::write(dir.join("message-index/CURRENT"), "damaged").unwrap();
    let cat = SqliteCatalog::open(&dir).unwrap();
    assert_eq!(find(&cat, "<next@x>"), Some(1001));
    drop(cat);
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn a_message_index_damaged_on_disk_is_made_anew() {
    let fx = Fixture::new("message_index_damage");
    let dir = fx.base.join("catalog");
    {
        let mut writer = fx.catalog.lock().unwrap();
        let tx = writer.conn.transaction().unwrap();
        for id in 1..=20_000 {
            tx.execute(
                "INSERT INTO articles(article_id,message_id,raw_subject) VALUES(?1,'<'||?1||'@x>','s')",
                [id],
            )
            .unwrap();
        }
        fx.catalog.messages.begin(&tx).unwrap();
        tx.commit().unwrap();
    }
    let Fixture { base, catalog } = fx;
    drop(catalog);
    let mut damaged = 0;
    for entry in std::fs::read_dir(dir.join("message-index")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "sst") {
            let mut bytes = std::fs::read(&path).unwrap();
            // The blocks with the entries are at the start, the index and the filters at the end.
            let entries = bytes.len() / 2;
            bytes[..entries].iter_mut().for_each(|b| *b ^= 0x5a);
            std::fs::write(&path, bytes).unwrap();
            damaged += 1;
        }
    }
    assert!(damaged > 0);
    let cat = SqliteCatalog::open(&dir).unwrap();
    {
        let writer = cat.lock().unwrap();
        writer.conn.execute_batch("BEGIN IMMEDIATE").unwrap();
        cat.messages.begin(&writer.conn).unwrap();
        for id in [1, 9_999, 20_000] {
            let name = format!("<{id}@x>");
            let found = cat.messages.find(&writer.conn, &[&name]).unwrap();
            assert_eq!(found.get(name.as_str()), Some(&id));
        }
        writer.conn.execute_batch("ROLLBACK").unwrap();
    }
    drop(cat);
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn removing_a_group_in_steps_ends_like_removing_it_at_once() {
    use crate::catalog::{interface::CatalogReadRepository, test_support::unique_temp_dir};
    let dump = |cat: &SqliteCatalog| -> Vec<String> {
        let h = cat.lock().unwrap();
        [
            "SELECT group_concat(file_id) FROM (SELECT file_id FROM files ORDER BY file_id)",
            "SELECT group_concat(article_id) FROM (SELECT article_id FROM articles ORDER BY article_id)",
            "SELECT group_concat(article_id||':'||epoch_id) FROM (SELECT * FROM article_locations ORDER BY article_id,epoch_id)",
            "SELECT group_concat(file_id||':'||article_id) FROM (SELECT * FROM file_segments ORDER BY file_id,article_id)",
            "SELECT group_concat(file_id||':'||group_id||':'||kind) FROM (SELECT * FROM file_groups ORDER BY file_id,group_id)",
            "SELECT group_concat(group_id||':'||kind||':'||file_count) FROM (SELECT * FROM group_file_counts WHERE file_count>0 ORDER BY group_id,kind)",
            "SELECT group_concat(set_id) FROM (SELECT set_id FROM sets ORDER BY set_id)",
            "SELECT group_concat(set_id||':'||file_id) FROM (SELECT * FROM set_members ORDER BY set_id,file_id)",
            "SELECT group_concat(target_kind||':'||target_id) FROM (SELECT * FROM policy_rules ORDER BY rule_id)",
            "SELECT group_concat(rowid) FROM (SELECT rowid FROM files_fts WHERE files_fts MATCH 'photo* OR synthetic* OR file*' ORDER BY rowid)",
            "SELECT group_concat(job_id||':'||state) FROM (SELECT * FROM durable_jobs ORDER BY job_id)",
            "SELECT count(*) FROM pragma_foreign_key_check",
            "SELECT group_concat(group_id) FROM (SELECT group_id FROM newsgroups ORDER BY group_id)",
        ]
        .iter()
        .map(|sql| {
            h.conn
                .query_row(sql, [], |r| {
                    Ok(format!("{:?}", r.get::<_, rusqlite::types::Value>(0)?))
                })
                .unwrap()
        })
        .collect()
    };
    for force in [false, true] {
        let mut ends = Vec::new();
        for steps in [None, Some(1), Some(7), Some(1000)] {
            let cat = SqliteCatalog::open(&unique_temp_dir("stepwise_removal")).unwrap();
            crate::catalog::test_support::seed_epoch(&cat);
            cat.ingest_batch(&generate_synthetic_corpus(1, 60)).unwrap();
            cat.lock().unwrap().conn.execute_batch(
                r#"INSERT INTO newsgroups VALUES(2,'alt.other',1);
                INSERT INTO numbering_epochs VALUES(2,1,2,1,'active',0);
                -- Cross-posted, unlocated, and an article two files share.
                INSERT INTO article_locations(article_id,epoch_id,article_number,observed_at_utc)
                    SELECT article_id,2,article_id,0 FROM articles WHERE article_id IN (2,20,21);
                DELETE FROM article_locations WHERE article_id=5;
                INSERT INTO file_segments(file_id,article_id,part_number,range_start,range_end)
                    VALUES(30,31,2,0,3),(12,50,2,0,3),(9,8,2,0,3),(3,40,2,0,3);
                INSERT INTO bookmarks(target_kind,target_id,label,created_at_utc) VALUES('file',3,'keep',0),('set',4,'keep',0);
                INSERT INTO sets(set_id,content_type,created_revision) VALUES(1,'photos',0),(2,'photos',0),(3,'photos',0),(4,'photos',0);
                INSERT INTO set_members(set_id,file_id,ordinal,origin) VALUES
                    (1,1,0,'inferred'),(1,45,1,'inferred'),(2,10,0,'inferred'),(2,2,1,'inferred'),
                    (3,11,0,'user_confirmed'),(4,12,0,'inferred');
                INSERT INTO policy_rules(axis,target_kind,target_id) VALUES
                    ('hide','source_observation',7),('hide','membership',1),('block','real_set',1),
                    ('hide','logical_file',15),('protect','logical_file',16),('hide','logical_file',20);
                INSERT INTO durable_jobs(kind,state,payload_json,created_at_utc,updated_at_utc) VALUES
                    ('file_download','queued','{"file_id":"1"}',0,0),('file_download','running','{"file_id":3}',0,0),
                    ('file_retrieve','paused','{"file_id":2}',0,0),('header_crawl','queued','{"group_id":"1"}',0,0),
                    ('header_crawl','queued','{"epoch_id":"2"}',0,0);"#,
            )
            .unwrap();
            let id = GroupId(1);
            if let Some(limit) = steps {
                cat.begin_group_removal(id).unwrap();
                let mut cursor = Default::default();
                let mut revision = 0;
                while let Some(step) = cat.remove_group_step(id, cursor, limit).unwrap() {
                    let meta = cat.current_publication_meta().unwrap();
                    assert!(meta.catalog_revision > revision);
                    revision = meta.catalog_revision;
                    cursor = step.next;
                }
                // Only what the final step has to decide on is left.
                let left = cat.plan_group_removal(id).unwrap();
                assert_eq!(left.exclusive_files, left.protected_files);
            }
            cat.execute_group_removal(id, force, force).unwrap();
            ends.push(dump(&cat));
        }
        assert!(
            ends[0][0].len() > 8,
            "some files must remain: {:?}",
            ends[0][0]
        );
        for end in &ends[1..] {
            assert_eq!(end, &ends[0], "force {force}");
        }
    }
}

#[test]
fn a_crawl_that_finds_an_nzb_file_moves_it_to_the_crawled_newsgroup() {
    let nzb = r#"<nzb><file subject="&quot;found.jpg&quot; yEnc (1/1)" poster="p@x" date="1700000000">
        <groups><group>alt.test.one</group><group>alt.test.two</group></groups>
        <segments><segment number="1" bytes="10">found@nzb</segment></segments></file></nzb>"#;
    let (fx, groups, epochs) = catalog(5);
    let cat = &fx.catalog;
    let file = crate::nzb::import_nzb_into_catalog(cat, nzb.as_bytes(), None)
        .unwrap()
        .file_ids[0];
    assert_projection(cat, "import");
    for group in &groups[..2] {
        assert!(cat.file_is_in_group(file, *group).unwrap());
    }
    let row = CrawlCandidate {
        message_id: Some("<found@nzb>".into()),
        raw_subject: "\"found.jpg\" yEnc (1/1)".into(),
        base_subject: "found.jpg".into(),
        sender: Some("p@x".into()),
        post_date_utc: Some(1_700_000_000),
        declared_bytes: Some(10),
        article_number: 900_000,
        observed_at_utc: 0,
        filename: Some("found.jpg".into()),
        content_type: ContentType::Photos,
        part_number: 1,
        total_parts: 1,
        range_start: 0,
        range_end: 9,
    };
    cat.ingest_crawl_subranges(epochs[0], &[(900_000, 900_000, "processed")], &[row])
        .unwrap();
    assert_projection(cat, "crawl");
    assert!(cat.file_is_in_group(file, groups[0]).unwrap());
    assert!(!cat.file_is_in_group(file, groups[1]).unwrap());
    fx.cleanup();
}

/// A row as the list shows it. Sets keep every number, because each is counted per page.
fn shown(item: &BrowseSetItem) -> String {
    match item {
        BrowseSetItem::Singleton(file) => format!("file {}", file.file_id),
        BrowseSetItem::Set { row, .. } => format!("{row:?}"),
    }
}

/// Sets and the files outside them, a page at a time.
fn all_set_pages(cat: &SqliteCatalog, request: FileBrowseRequest<'_>) -> (Vec<String>, u64) {
    let mut cursor: Option<String> = None;
    let mut rows = Vec::new();
    loop {
        let page = cat
            .browse_sets(
                FileBrowseRequest {
                    cursor: cursor.as_deref(),
                    ..request
                },
                NOW,
            )
            .unwrap();
        assert!(page.items.len() <= request.ast.page_size as usize);
        assert!(page.summary.total_is_exact && !page.summary.pending);
        rows.extend(page.items.iter().map(shown));
        assert!(rows.len() < 10_000, "paging does not terminate");
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => return (rows, page.summary.total),
        }
    }
}

#[test]
fn sets_page_like_the_exact_query() {
    let (fx, groups, _) = catalog(300);
    let cat = &fx.catalog;
    // Sets of 1 to 7 files, some files in two sets, some in none, and one set of another type.
    sql(
        cat,
        "INSERT INTO sets(set_id,title,content_type,set_tag,created_revision)
           SELECT DISTINCT file_id/7+1,'Set '||(file_id/7+1),'photos',
             CASE WHEN file_id/7%3=0 THEN NULL ELSE 'tag '||(file_id/7%4) END,1
           FROM files WHERE file_id%7 IN (0,1,2);
         INSERT INTO set_members(set_id,file_id,ordinal,origin)
           SELECT file_id/7+1,file_id,file_id%7,'inferred' FROM files
           WHERE file_id%7<3 OR (file_id/7%2=0 AND file_id%7<6);
         INSERT OR IGNORE INTO set_members(set_id,file_id,ordinal,origin)
           SELECT 1,file_id,file_id,'inferred' FROM files WHERE file_id%29=0;
         UPDATE sets SET content_type='videos' WHERE set_id=5;",
    );
    let filter = MemberExpr::Leaf(FieldPredicate::Eq {
        field: AttributeKey::Extension,
        value: "png".into(),
    });
    let gate = SetGateExpr::AnyMember(filter.clone());
    let compare = |step: &str| {
        for sort in sorts().into_iter().step_by(4) {
            for scope in [
                QueryScope::FollowedGroups,
                QueryScope::Group(groups[2]),
                QueryScope::VirtualGroups(vec![groups[0], groups[2]]),
            ] {
                for (singles, selector, branch, gate, search) in [
                    (true, None, None, None, None),
                    (false, None, None, Some(&gate), None),
                    (true, Some(&filter), None, None, None),
                    (true, None, Some(&filter), None, None),
                    (true, None, None, None, Some("jpg")),
                ] {
                    let ast = QueryAst {
                        projection: Projection::Sets,
                        include_singletons_in_sets: singles,
                        member_selector: selector.cloned(),
                        set_gate: gate.cloned(),
                        ..ast(scope.clone(), sort.clone(), 23)
                    };
                    assert!(SqliteCatalog::browses_sets_by_position(&ast));
                    let (_, rules) = PolicyEngine(cat).query_predicate_rules().unwrap();
                    let whole = QueryAst {
                        page_size: 100_000,
                        ..ast.clone()
                    };
                    let compiled = crate::query::compile_browse(
                        &whole,
                        &crate::query::QueryInputs {
                            inline_predicate_rules: Some(rules),
                            search_phrase: search,
                            branch,
                            unbounded: true,
                            ..Default::default()
                        },
                    )
                    .unwrap();
                    let expected = cat.execute_browse_sets(&compiled, 0, None).unwrap();
                    let request = FileBrowseRequest {
                        ast: &ast,
                        search_phrase: search,
                        max_crosspost_groups: None,
                        branch,
                        cursor: None,
                    };
                    let found = all_set_pages(cat, request);
                    let what = format!("{step}: {ast:?} {branch:?} {search:?}");
                    assert_eq!(
                        found.0,
                        expected.items.iter().map(shown).collect::<Vec<_>>(),
                        "{what}"
                    );
                    assert_eq!(found.1, expected.total_distinct, "{what}");
                }
            }
        }
    };
    compare("no rules");
    sql(
        cat,
        "INSERT INTO policy_rules(axis,target_kind,target_id) VALUES('hide','real_set',2);
         INSERT INTO policy_rules(axis,target_kind,target_id) VALUES('block','logical_file',15);
         INSERT INTO policy_rules(axis,target_kind,target_id)
           SELECT 'hide','membership',max(membership_id) FROM set_members;
         UPDATE catalog_meta SET policy_generation=policy_generation+1;",
    );
    compare("hidden set, file and membership");
    fx.cleanup();
}

#[test]
fn a_list_of_sets_goes_on_while_a_crawl_commits() {
    let (fx, _, epochs) = catalog(200);
    let cat = &fx.catalog;
    sql(
        cat,
        "INSERT INTO sets(set_id,title,content_type,created_revision)
           SELECT DISTINCT file_id/4+1,'Set','photos',1 FROM files WHERE file_id<120;
         INSERT INTO set_members(set_id,file_id,ordinal,origin)
           SELECT file_id/4+1,file_id,file_id%4,'inferred' FROM files WHERE file_id<120;",
    );
    let query = QueryAst {
        projection: Projection::Sets,
        include_singletons_in_sets: true,
        ..ast(QueryScope::FollowedGroups, sorts()[0].clone(), 9)
    };
    let before = all_set_pages(cat, request(&query, None)).0;
    let mut cursor: Option<String> = None;
    let mut seen = Vec::new();
    for step in 0.. {
        let page = cat
            .browse_sets(request(&query, cursor.as_deref()), NOW)
            .unwrap();
        seen.extend(page.items.iter().map(shown));
        if step < 3 {
            ingest(cat, &epochs, 200 + step * 10, 210 + step * 10);
        }
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    assert_eq!(
        seen.iter().collect::<BTreeSet<_>>().len(),
        seen.len(),
        "no row repeats"
    );
    assert!(
        before.iter().all(|row| seen.contains(row)),
        "no row is lost"
    );
    sql(
        cat,
        "UPDATE catalog_meta SET policy_generation=policy_generation+1;",
    );
    let first = cat.browse_sets(request(&query, None), NOW).unwrap();
    sql(
        cat,
        "UPDATE catalog_meta SET policy_generation=policy_generation+1;",
    );
    assert!(matches!(
        cat.browse_sets(request(&query, first.next_cursor.as_deref()), NOW),
        Err(ContractError::StaleRevision)
    ));
    fx.cleanup();
}

#[test]
fn the_files_of_a_sender_are_the_same_through_the_index_and_through_a_scan() {
    let (fx, groups, _) = catalog(3_000);
    let cat = &fx.catalog;
    let read = |request: &ThreadNodesRequest| cat.browse_thread_nodes(request, NOW).unwrap();
    for (content_type, scope) in [
        (Some(ContentType::Photos), QueryScope::FollowedGroups),
        (None, QueryScope::FollowedGroups),
        (None, QueryScope::Group(groups[0])),
    ] {
        let mut request = ThreadNodesRequest {
            scope,
            content_type,
            member_selector: None,
            search_phrase: None,
            max_crosspost_groups: None,
            hide_known_incomplete: false,
            evaluated_at_utc_secs: 0,
            timezone_offset_secs: 0,
            levels: vec![ThreadLevelSpec {
                key: ThreadGroupKey::Sender,
                sort_by: ThreadSortBy::Count,
                direction: SortDirection::Desc,
            }],
            path: vec![],
            within: vec![],
            leaf_sort_keys: vec![],
            cursor: None,
            page_size: Some(5_000),
        };
        let senders = read(&request).branches;
        assert!(senders.len() > 1);
        for sender in senders.iter().take(3) {
            request.path = vec![ThreadPathSegment {
                key: sender.key,
                value: sender.value.clone(),
                set_id: None,
            }];
            let found = read(&request);
            assert_eq!(found.files.len() as u64, sender.file_count);
            assert!((found.files.iter()).all(|f| f.normalized_sender == sender.value));
            // Walking the newsgroup finds the same files in the same order.
            super::browse::FORCE_WALK.set(true);
            let mut walked = Vec::new();
            let mut cursor = None;
            loop {
                let page = read(&ThreadNodesRequest {
                    cursor,
                    ..request.clone()
                });
                walked.extend(page.files.iter().map(|f| f.file_id));
                cursor = page.next_cursor;
                if cursor.is_none() {
                    break;
                }
            }
            super::browse::FORCE_WALK.set(false);
            let files: Vec<_> = found.files.iter().map(|f| f.file_id).collect();
            assert_eq!(files, walked);
        }
    }
    fx.cleanup();
}

fn tree(scope: QueryScope, keys: &[ThreadGroupKey]) -> ThreadNodesRequest {
    ThreadNodesRequest {
        scope,
        content_type: Some(ContentType::Photos),
        member_selector: None,
        search_phrase: None,
        max_crosspost_groups: None,
        hide_known_incomplete: false,
        evaluated_at_utc_secs: 0,
        timezone_offset_secs: 0,
        levels: (keys.iter())
            .map(|&key| ThreadLevelSpec {
                key,
                sort_by: ThreadSortBy::LatestDate,
                direction: SortDirection::Desc,
            })
            .collect(),
        path: vec![],
        within: vec![],
        leaf_sort_keys: vec![],
        cursor: None,
        page_size: Some(10),
    }
}

#[test]
fn branches_page_on_while_a_crawl_replaces_the_list() {
    let (fx, _, epochs) = catalog(600);
    let cat = &fx.catalog;
    let first = tree(QueryScope::FollowedGroups, &[ThreadGroupKey::Sender]);
    let whole = ThreadNodesRequest {
        page_size: Some(5_000),
        ..first.clone()
    };
    let names = |page: &ThreadNodesResponse| -> Vec<Option<String>> {
        page.branches.iter().map(|b| b.value.clone()).collect()
    };
    let before = names(&cat.browse_thread_nodes(&whole, NOW).unwrap());
    assert!(before.len() > 30);
    let mut seen = Vec::new();
    let mut cursor = None;
    let mut crawled = 600;
    loop {
        let request = ThreadNodesRequest {
            cursor,
            ..first.clone()
        };
        let page = cat.browse_thread_nodes(&request, NOW).unwrap();
        assert!(!page.branches.is_empty());
        seen.extend(names(&page));
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
        ingest(cat, &epochs, crawled, crawled + 5);
        crawled += 5;
        // The page reads its open branches again, and the list of the last page is gone.
        cat.aggregates.edited();
        cat.browse_thread_nodes(&first, NOW).unwrap();
    }
    assert!(crawled > 600 + 2 * 5, "fewer than three pages");
    // What got new files meanwhile has moved to the front, where the page reads it again.
    let front = ThreadNodesRequest {
        page_size: Some(seen.len() as u32),
        ..first.clone()
    };
    seen.extend(names(&cat.browse_thread_nodes(&front, NOW).unwrap()));
    let seen: BTreeSet<_> = seen.into_iter().collect();
    let missing: Vec<_> = before.iter().filter(|name| !seen.contains(*name)).collect();
    assert!(missing.is_empty(), "{missing:?} are missing");

    let page = cat.browse_thread_nodes(&first, NOW).unwrap();
    sql(
        cat,
        "UPDATE catalog_meta SET policy_generation=policy_generation+1;",
    );
    let next = ThreadNodesRequest {
        cursor: page.next_cursor,
        ..first
    };
    assert!(matches!(
        cat.browse_thread_nodes(&next, NOW),
        Err(ContractError::StaleRevision)
    ));
    fx.cleanup();
}

#[test]
fn a_list_of_one_newsgroup_names_no_other() {
    // Every fifth file was also posted to the third newsgroup.
    let (fx, groups, _) = catalog(60);
    let cat = &fx.catalog;
    let names = |request: &ThreadNodesRequest| -> Vec<Option<String>> {
        let page = cat.browse_thread_nodes(request, NOW).unwrap();
        page.branches.into_iter().map(|b| b.value).collect()
    };
    let only = vec![Some("alt.test.one".to_owned())];
    let one = tree(QueryScope::Group(groups[0]), &[ThreadGroupKey::GroupName]);
    let all = tree(QueryScope::FollowedGroups, &[ThreadGroupKey::GroupName]);
    let chosen = MemberExpr::Leaf(FieldPredicate::Eq {
        field: AttributeKey::GroupName,
        value: "alt.test.one".into(),
    });
    let filtered = ThreadNodesRequest {
        member_selector: Some(chosen.clone()),
        ..all.clone()
    };
    let within = ThreadNodesRequest {
        within: vec![ThreadPathSegment {
            key: ThreadGroupKey::GroupName,
            value: only[0].clone(),
            set_id: None,
        }],
        ..all.clone()
    };
    let virtual_group = tree(
        QueryScope::VirtualGroups(vec![groups[0]]),
        &[ThreadGroupKey::GroupName],
    );
    for request in [&one, &filtered, &within, &virtual_group] {
        assert_eq!(names(request), only);
    }
    let both = names(&all);
    assert!(both.contains(&only[0]) && both.contains(&Some("alt.test.three".into())));
    let grouped = GroupedOptions {
        levels: one.levels.clone(),
        ..Default::default()
    };
    let ast = ast(QueryScope::Group(groups[0]), vec![], 100);
    let list = cat.browse_grouped(request(&ast, None), &grouped).unwrap();
    let labels: Vec<_> = list.headings.iter().map(|h| h.label.as_str()).collect();
    assert_eq!(labels, ["alt.test.one"]);
    // A newsgroup that is not followed is not named among the followed ones.
    sql(
        cat,
        "UPDATE newsgroups SET followed=0 WHERE group_name='alt.test.three';
         UPDATE catalog_meta SET catalog_revision=catalog_revision+1;",
    );
    cat.aggregates.edited();
    assert!(!names(&all).contains(&Some("alt.test.three".into())));
    fx.cleanup();
}

#[test]
fn lists_open_with_more_than_a_thousand_block_rules() {
    let (fx, _, _) = catalog(60);
    let cat = &fx.catalog;
    sql(
        cat,
        r#"WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<1500)
           INSERT INTO policy_rules(axis,target_kind,predicate_json,enabled)
           SELECT 'block','predicate','{"node":"leaf","value":{"op":"eq","field":"extension","value":"none'||i||'"}}',1 FROM n;"#,
    );
    let (_, rules) = PolicyEngine(cat).query_predicate_rules().unwrap();
    assert_eq!(rules.len(), 1_500);
    let inputs = crate::query::QueryInputs {
        inline_predicate_rules: Some(rules),
        ..Default::default()
    };
    let compiled =
        crate::query::compile_browse(&ast(QueryScope::FollowedGroups, vec![], 10), &inputs)
            .unwrap();
    assert!(
        !cat.execute_file_query_page(&compiled, 0)
            .unwrap()
            .items
            .is_empty()
    );
}

#[test]
fn senders_are_found_by_a_part_of_their_name() {
    let (fx, _, _) = catalog(40);
    let cat = &fx.catalog;
    sql(
        cat,
        "INSERT INTO senders(normalized_sender) VALUES
           ('alice <alice@posts.invalid>'),('malice <m@posts.invalid>'),('élodie <e@posts.invalid>'),
           ('100% alibi <x@posts.invalid>'),('gone alice <g@posts.invalid>');
         UPDATE files SET normalized_sender='malice <m@posts.invalid>' WHERE file_id=1;
         UPDATE files SET normalized_sender='alice <alice@posts.invalid>' WHERE file_id=2;
         UPDATE files SET normalized_sender='élodie <e@posts.invalid>',content_type='videos' WHERE file_id=3;",
    );
    let find = |text: &str, ty, limit| cat.senders_containing(text, ty, limit).unwrap();
    let photos = Some(ContentType::Photos);
    // Capital letters don't matter, and names that begin with the text come first.
    assert_eq!(
        find(" ALIce ", photos, 9),
        ["alice <alice@posts.invalid>", "malice <m@posts.invalid>"]
    );
    assert_eq!(find("alice", photos, 1), ["alice <alice@posts.invalid>"]);
    assert_eq!(find("alice", None, 9).len(), 3);
    assert_eq!(find("Élo", photos, 9), Vec::<String>::new());
    assert_eq!(find("Élo", Some(ContentType::Videos), 9).len(), 1);
    // Nothing in the text is a wildcard.
    assert_eq!(find("0% a", None, 9), ["100% alibi <x@posts.invalid>"]);
    assert_eq!(find("%", None, 9).len(), 1);
    assert!(find("  ", None, 9).is_empty());
}
