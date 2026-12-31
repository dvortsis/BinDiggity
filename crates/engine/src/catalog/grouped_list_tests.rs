use super::*;
use crate::catalog::threaded::{ThreadNodesRequest, ThreadNodesResponse};
use crate::catalog::{
    aggregate::MAX_WITH_SMALL,
    browse_tests::{NOW, ast, catalog, sql},
    facets::{FacetDimension, FacetQueryRequest},
};
use crate::policies::PolicyEngine;
use std::collections::BTreeMap;

fn level(key: ThreadGroupKey, sort_by: ThreadSortBy, direction: SortDirection) -> ThreadLevelSpec {
    ThreadLevelSpec {
        key,
        sort_by,
        direction,
    }
}

fn by(keys: &[ThreadGroupKey]) -> GroupedOptions {
    GroupedOptions {
        levels: keys
            .iter()
            .map(|&key| level(key, ThreadSortBy::Count, SortDirection::Desc))
            .collect(),
        ..Default::default()
    }
}

fn sorted(field: AttributeKey, direction: SortDirection) -> Vec<SortKey> {
    vec![SortKey {
        field,
        direction,
        null_ordering: NullOrdering::UnknownLast,
    }]
}

fn request(ast: &QueryAst) -> FileBrowseRequest<'_> {
    FileBrowseRequest {
        ast,
        search_phrase: None,
        max_crosspost_groups: None,
        branch: None,
        cursor: None,
    }
}

/// Every page of a list: all headings that begin a group, with the files under each.
fn walk(
    cat: &SqliteCatalog,
    ast: &QueryAst,
    options: &GroupedOptions,
) -> Vec<(GroupHeading, Vec<CatalogFileRow>)> {
    let mut found: Vec<(GroupHeading, Vec<CatalogFileRow>)> = Vec::new();
    let mut cursor = None;
    loop {
        let page = cat
            .browse_grouped(
                FileBrowseRequest {
                    cursor: cursor.as_deref(),
                    ..request(ast)
                },
                options,
            )
            .unwrap();
        assert!(!page.pending && page.total_is_exact);
        let closed = page.headings.iter().filter(|h| h.closed).count();
        assert!(page.items.len() + closed <= ast.page_size as usize);
        let mut headings = page.headings.into_iter().peekable();
        for (at, item) in page.items.into_iter().enumerate() {
            while let Some(heading) = headings.next_if(|h| h.at == at) {
                push(&mut found, heading);
            }
            found.last_mut().unwrap().1.push(item);
        }
        for heading in headings {
            push(&mut found, heading);
        }
        cursor = page.next_cursor;
        if cursor.is_none() {
            return found;
        }
    }
}

/// A group that goes on from the page before has its heading again.
fn push(found: &mut Vec<(GroupHeading, Vec<CatalogFileRow>)>, heading: GroupHeading) {
    if heading.continued {
        assert!(found.iter().any(|(h, _)| h.path == heading.path));
    } else {
        found.push((heading, Vec::new()));
    }
}

fn flat(cat: &SqliteCatalog, ast: &QueryAst) -> Vec<CatalogFileRow> {
    let ast = QueryAst {
        page_size: 5_000,
        ..ast.clone()
    };
    cat.browse_files(request(&ast), NOW).unwrap().items
}

fn sender(row: &CatalogFileRow) -> Option<String> {
    row.normalized_sender.clone()
}

#[test]
fn two_levels_hold_the_same_files_as_the_plain_list_on_every_page_size() {
    let (fx, _, _) = catalog(400);
    let cat = &fx.catalog;
    sql(
        cat,
        "UPDATE files SET normalized_sender='poster '||(file_id%5) WHERE file_id%2=0;
         UPDATE files SET normalized_sender=NULL WHERE file_id%14=0;
         UPDATE catalog_meta SET catalog_revision=catalog_revision+1;",
    );
    for sort in [
        sorted(AttributeKey::PostDateUtc, SortDirection::Desc),
        sorted(AttributeKey::SizeBytes, SortDirection::Asc),
        sorted(AttributeKey::Filename, SortDirection::Desc),
        vec![],
    ] {
        let mut previous = None;
        for page_size in [1, 7, 1_000] {
            let ast = ast(QueryScope::FollowedGroups, sort.clone(), page_size);
            let options = by(&[ThreadGroupKey::Sender, ThreadGroupKey::Extension]);
            let found = walk(cat, &ast, &options);
            let all = flat(cat, &ast);
            let mut expected: BTreeMap<_, Vec<FileId>> = BTreeMap::new();
            let mut of_sender: BTreeMap<_, u64> = BTreeMap::new();
            for row in &all {
                *of_sender.entry(sender(row)).or_default() += 1;
            }
            for row in &all {
                let single = of_sender[&sender(row)] == 1;
                let key = if single {
                    (None, None, true)
                } else {
                    (sender(row), row.extension.clone(), false)
                };
                expected.entry(key).or_default().push(row.file_id);
            }
            let mut outer = None;
            let mut seen = 0;
            let mut last_count = u64::MAX;
            for (heading, files) in &found {
                if heading.path.len() == 1 {
                    assert!(heading.single || heading.file_count <= last_count);
                    last_count = heading.file_count;
                    outer = Some(heading);
                }
                if files.is_empty() {
                    continue;
                }
                let outer = outer.unwrap();
                let extension = heading.value.clone().filter(|_| heading.path.len() == 2);
                let key = (outer.value.clone(), extension, outer.single);
                let ids: Vec<_> = files.iter().map(|f| f.file_id).collect();
                assert_eq!(ids, expected[&key], "order and content of {key:?}");
                assert_eq!(heading.file_count, ids.len() as u64);
                let bytes: u64 = files.iter().filter_map(|f| f.known_bytes).sum();
                assert_eq!(heading.total_known_bytes, bytes);
                if let Some(count) = of_sender.get(&outer.value).filter(|_| !outer.single) {
                    assert_eq!(outer.file_count, *count);
                }
                seen += ids.len();
            }
            assert_eq!(seen, all.len());
            let ids: Vec<_> = (found.iter().flat_map(|(_, f)| f))
                .map(|f| f.file_id)
                .collect();
            assert_eq!(*previous.get_or_insert_with(|| ids.clone()), ids);
        }
    }
}

#[test]
fn closed_groups_take_one_row_and_open_again_where_they_were() {
    let (fx, _, _) = catalog(300);
    let cat = &fx.catalog;
    sql(
        cat,
        "UPDATE files SET normalized_sender='poster '||(file_id%5);
         UPDATE catalog_meta SET catalog_revision=catalog_revision+1;",
    );
    let sort = sorted(AttributeKey::PostDateUtc, SortDirection::Desc);
    for page_size in [1, 3, 500] {
        let ast = ast(QueryScope::FollowedGroups, sort.clone(), page_size);
        let mut options = by(&[ThreadGroupKey::Sender, ThreadGroupKey::Extension]);
        let open = walk(cat, &ast, &options);
        let senders: Vec<_> = (open.iter())
            .filter(|(h, _)| h.path.len() == 1)
            .map(|(h, _)| h.path.clone())
            .collect();
        assert_eq!(senders.len(), 5);

        options.closed = true;
        let closed = walk(cat, &ast, &options);
        let paths: Vec<_> = closed.iter().map(|(h, _)| h.path.clone()).collect();
        assert_eq!(paths, senders);
        assert!(closed.iter().all(|(h, files)| h.closed && files.is_empty()));

        // One sender open, and in it one extension.
        let inner = open.iter().map(|(h, _)| &h.path);
        let mut inner = inner.filter(|p| p.len() == 2 && p[0] == senders[2][0]);
        let inner = inner.next_back().unwrap().clone();
        options.toggled = HashSet::from([senders[2].clone(), inner.clone()]);
        let one = walk(cat, &ast, &options);
        for (heading, files) in &one {
            let before = &open.iter().find(|(h, _)| h.path == heading.path).unwrap().1;
            assert_eq!(
                heading.closed,
                heading.path != inner && heading.path != senders[2]
            );
            let shown = if heading.path == inner {
                &before[..]
            } else {
                &[]
            };
            assert!(files == shown);
        }

        options.closed = false;
        options.toggled = HashSet::from([senders[0].clone()]);
        let rest = walk(cat, &ast, &options);
        assert!(rest[0].0.closed && rest[0].1.is_empty());
        let skipped = open.iter().position(|(h, _)| h.path == senders[1]).unwrap();
        let shown = |list: &[(GroupHeading, Vec<CatalogFileRow>)]| -> Vec<_> {
            list.iter()
                .map(|(h, files)| (h.path.clone(), files.clone()))
                .collect()
        };
        assert!(shown(&rest[1..]) == shown(&open[skipped..]));
    }
}

#[test]
fn a_crawl_between_pages_neither_repeats_nor_skips_files() {
    let (fx, _, _) = catalog(200);
    let cat = &fx.catalog;
    let sort = sorted(AttributeKey::PostDateUtc, SortDirection::Desc);
    let ast = ast(QueryScope::FollowedGroups, sort, 20);
    let options = by(&[ThreadGroupKey::DateDay]);
    let first = cat.browse_grouped(request(&ast), &options).unwrap();
    let last = first.items.last().unwrap().file_id;
    // A new file that belongs before the last one shown.
    sql(
        cat,
        &format!(
            "UPDATE files SET post_date_utc=(SELECT max(post_date_utc) FROM files) WHERE file_id=
                (SELECT max(file_id) FROM files WHERE content_type='photos' AND file_id<>{});
             UPDATE catalog_meta SET catalog_revision=catalog_revision+1;",
            last.get()
        ),
    );
    let req = FileBrowseRequest {
        cursor: first.next_cursor.as_deref(),
        ..request(&ast)
    };
    let second = cat.browse_grouped(req, &options).unwrap();
    let all = cat
        .browse_grouped(
            request(&QueryAst {
                page_size: 5_000,
                ..ast.clone()
            }),
            &options,
        )
        .unwrap();
    let at = all.items.iter().position(|f| f.file_id == last).unwrap();
    assert_eq!(second.items[..], all.items[at + 1..][..second.items.len()]);
    assert!(!second.items.is_empty());

    // What the user hides disappears at once, and pages from before no longer apply.
    PolicyEngine(cat)
        .create_rule("hide", "logical_file", Some(last.get()), None)
        .unwrap();
    let hidden = cat.browse_grouped(request(&ast), &options).unwrap();
    assert!(hidden.items.iter().all(|f| f.file_id != last));
    assert_eq!(hidden.total, all.total - 1);
    let req = FileBrowseRequest {
        cursor: first.next_cursor.as_deref(),
        ..request(&ast)
    };
    let stale = cat.browse_grouped(req, &options);
    assert!(matches!(stale, Err(ContractError::StaleRevision)));
}

#[test]
fn subjects_are_counted_paged_searched_and_opened_as_a_filter() {
    let (fx, _, _) = catalog(300);
    let cat = &fx.catalog;
    sql(
        cat,
        "UPDATE files SET normalized_subject=CASE file_id%4
            WHEN 0 THEN 'garden party - '||file_id||'.jpg' WHEN 1 THEN 'steam trains - '||file_id||'.jpg'
            ELSE 'unique title '||char(97+file_id%26)||char(97+file_id/26)||' - 1.jpg' END,
            display_filename=file_id||'.jpg';
         UPDATE catalog_meta SET catalog_revision=catalog_revision+1;",
    );
    let sort = sorted(AttributeKey::PostDateUtc, SortDirection::Desc);
    let ast = ast(QueryScope::FollowedGroups, sort, 25);
    let mut facets = FacetQueryRequest {
        without_sizes: false,
        scope: ast.scope.clone(),
        content_type: Some(ast.content_type),
        member_selector: None,
        search_phrase: None,
        max_crosspost_groups: None,
        hide_known_incomplete: false,
        evaluated_at_utc_secs: 0,
        timezone_offset_secs: 0,
        dimensions: vec![FacetDimension::SubjectPattern],
        limit: Some(3),
        offset: 0,
        sort_by: None,
        ascending: false,
        containing: None,
        within: vec![],
    };
    let read = |req: &FacetQueryRequest| {
        let mut found = cat.browse_facets(req, TEST_WAIT.get()).unwrap();
        assert!(!found.pending);
        found.facets.remove(0)
    };
    let top = read(&facets);
    assert!(top.total_values > 20 && top.buckets.len() == 3);
    facets.offset = 3;
    let next = read(&facets);
    assert_eq!(next.total_values, top.total_values);
    assert!(top.buckets[2].file_count >= next.buckets[0].file_count);
    assert!(top.buckets.iter().all(|b| b.value != next.buckets[0].value));
    facets.offset = 0;
    facets.containing = Some(" Garden ".into());
    let garden = read(&facets);
    assert_eq!((garden.total_values, garden.buckets.len()), (1, 1));
    let garden = &garden.buckets[0];

    // The plain list below one subject has exactly the files that were counted.
    let options = GroupedOptions {
        within: vec![ThreadPathSegment {
            key: ThreadGroupKey::SubjectPattern,
            value: garden.value.clone(),
            set_id: None,
        }],
        ..Default::default()
    };
    let page = cat.browse_grouped(request(&ast), &options).unwrap();
    assert_eq!(page.total, garden.file_count);
    assert!(page.headings.is_empty() && page.next_cursor.is_some());
    assert!((page.items.iter()).all(|f| f.file_id.get() % 4 == 0));
    // Its own filter does not limit the subjects, but limits other counts.
    facets.containing = None;
    facets.within = options.within.clone();
    assert_eq!(read(&facets).total_values, top.total_values);
    facets.dimensions = vec![FacetDimension::ContentType];
    facets.limit = None;
    let photos = read(&facets).buckets.remove(0);
    assert_eq!(photos.file_count, garden.file_count);

    // Subjects with one file share a last heading, and the action on a group gets its files.
    let options = by(&[ThreadGroupKey::SubjectPattern, ThreadGroupKey::Sender]);
    let found = walk(cat, &ast, &options);
    let last = found.last().unwrap();
    assert!(last.0.single && last.0.label == "Only one file each");
    assert_eq!(last.0.file_count, last.1.len() as u64);
    let (heading, _) = (found.iter())
        .find(|(h, _)| h.value == garden.value && h.path.len() == 1)
        .unwrap();
    let ids = cat
        .grouped_files(request(&ast), &options, &heading.path)
        .unwrap()
        .unwrap();
    assert_eq!(ids.len() as u64, garden.file_count);
    assert!(ids.iter().all(|id| id.get() % 4 == 0));
}

#[test]
fn files_are_grouped_by_their_names_and_camera_names_by_their_subject() {
    let (fx, _, _) = catalog(300);
    let cat = &fx.catalog;
    sql(
        cat,
        "UPDATE files SET normalized_subject='Harbour Walk 2019 - '||file_id,
            display_filename=CASE file_id%3 WHEN 0 THEN 'Beach_'||file_id||'.jpg'
            WHEN 1 THEN 'IMG_'||(1000+file_id)||'.JPG' ELSE 'DSC'||(1000+file_id)||'.jpg' END;
         UPDATE catalog_meta SET catalog_revision=catalog_revision+1;",
    );
    let ast = ast(QueryScope::FollowedGroups, vec![], 50);
    let named = |value: &str| ThreadPathSegment {
        key: ThreadGroupKey::FilePattern,
        value: Some(value.into()),
        set_id: None,
    };
    let found = walk(cat, &ast, &by(&[ThreadGroupKey::FilePattern]));
    let mut groups: Vec<_> = (found.iter())
        .map(|(h, files)| (h.label.as_str(), h.file_count, files.len() as u64))
        .collect();
    groups.sort();
    assert_eq!(groups.len(), 2);
    assert_eq!([groups[0].0, groups[1].0], ["Harbour Walk", "beach"]);
    assert!(groups.iter().all(|g| g.1 == g.2));
    // The list below one group has exactly its files, and a subject takes in all of them.
    let count = |key, value: &str| {
        let options = GroupedOptions {
            within: vec![ThreadPathSegment {
                key,
                ..named(value)
            }],
            ..Default::default()
        };
        cat.browse_grouped(request(&ast), &options).unwrap().total
    };
    assert_eq!(count(ThreadGroupKey::FilePattern, "beach"), groups[1].1);
    assert_eq!(
        count(ThreadGroupKey::SubjectPattern, "Harbour Walk"),
        groups[0].1 + groups[1].1
    );
}

#[test]
fn the_first_two_words_join_subjects_and_hold_all_their_files() {
    let (fx, _, _) = catalog(300);
    let cat = &fx.catalog;
    sql(
        cat,
        "UPDATE files SET display_filename=file_id||'.jpg',normalized_subject=CASE file_id%4
            WHEN 0 THEN 'harbour.walk.dusk ' WHEN 1 THEN 'harbour walk - extras '
            WHEN 2 THEN 'harbour walk ' ELSE 'harbour view ' END||file_id;
         UPDATE catalog_meta SET catalog_revision=catalog_revision+1;",
    );
    let ast = ast(QueryScope::FollowedGroups, vec![], 50);
    let options = by(&[ThreadGroupKey::SubjectStart, ThreadGroupKey::SubjectPattern]);
    let found = walk(cat, &ast, &options);
    let headings = |depth: usize| {
        let mut named: Vec<_> = (found.iter())
            .filter(|(h, _)| h.path.len() == depth)
            .map(|(h, _)| (h.label.as_str(), h.file_count))
            .collect();
        named.sort();
        named
    };
    let outer = headings(1);
    assert_eq!([outer[0].0, outer[1].0], ["harbour view", "harbour walk"]);
    assert_eq!(outer.len(), 2);
    let inner = headings(2);
    assert_eq!(inner.len(), 4);
    assert_eq!(
        inner.iter().map(|g| g.1).sum::<u64>(),
        outer[0].1 + outer[1].1
    );
    // The same group as a filter, and for an action on all of its files.
    let only = GroupedOptions {
        within: vec![ThreadPathSegment {
            key: ThreadGroupKey::SubjectStart,
            value: Some("harbour walk".into()),
            set_id: None,
        }],
        ..Default::default()
    };
    let page = cat.browse_grouped(request(&ast), &only).unwrap();
    assert_eq!(page.total, outer[1].1);
    let files = cat.grouped_files(request(&ast), &only, &[]).unwrap();
    assert_eq!(files.unwrap().len() as u64, outer[1].1);
}

#[test]
fn the_files_of_a_branch_of_the_threaded_view_can_be_read_at_once() {
    let (fx, _, _) = catalog(400);
    let cat = &fx.catalog;
    sql(
        cat,
        "UPDATE files SET normalized_sender='poster '||(file_id%5),
            known_bytes=CASE file_id%2 WHEN 0 THEN 10 ELSE 5000000 END;
         UPDATE catalog_meta SET catalog_revision=catalog_revision+1;",
    );
    let ast = ast(QueryScope::FollowedGroups, vec![], 50);
    let segment = |key, value: &str| ThreadPathSegment {
        key,
        value: Some(value.into()),
        set_id: None,
    };
    let sender = segment(ThreadGroupKey::Sender, "poster 3");
    let mut nodes = ThreadNodesRequest {
        scope: ast.scope.clone(),
        content_type: Some(ast.content_type),
        member_selector: None,
        search_phrase: None,
        max_crosspost_groups: None,
        hide_known_incomplete: false,
        evaluated_at_utc_secs: 0,
        timezone_offset_secs: 0,
        levels: by(&[ThreadGroupKey::Sender, ThreadGroupKey::SizeBucket]).levels,
        path: vec![sender.clone()],
        within: vec![],
        leaf_sort_keys: vec![],
        cursor: None,
        page_size: Some(5_000),
    };
    let sizes = cat.browse_thread_nodes(&nodes, NOW).unwrap();
    assert_eq!(sizes.branches.len(), 2);
    let read = |within: Vec<ThreadPathSegment>| {
        let options = GroupedOptions {
            within,
            ..Default::default()
        };
        let mut ids = cat
            .grouped_files(request(&ast), &options, &[])
            .unwrap()
            .unwrap();
        ids.sort_by_key(|id| id.get());
        ids
    };
    let mut parts = Vec::new();
    for size in &sizes.branches {
        let size = segment(ThreadGroupKey::SizeBucket, size.value.as_deref().unwrap());
        nodes.path = vec![sender.clone(), size.clone()];
        let page = cat.browse_thread_nodes(&nodes, NOW).unwrap();
        let mut shown: Vec<FileId> = page.files.iter().map(|f| f.file_id).collect();
        shown.sort_by_key(|id| id.get());
        assert!(!shown.is_empty() && page.next_cursor.is_none());
        assert_eq!(read(vec![sender.clone(), size.clone()]), shown);
        // The groups that the list is limited to come on top of the levels of the tree.
        let deep = [vec![sender.clone(); 7], vec![size]].concat();
        assert_eq!(read(deep), shown);
        parts.extend(shown);
    }
    parts.sort_by_key(|id| id.get());
    assert_eq!(read(vec![sender]), parts);
}

#[test]
fn sizes_sort_by_size_and_months_can_be_opened_as_a_filter() {
    let (fx, _, _) = catalog(300);
    let cat = &fx.catalog;
    sql(
        cat,
        "UPDATE files SET known_bytes=CASE file_id%4 WHEN 0 THEN 10 WHEN 1 THEN 5000000
            WHEN 2 THEN 50000000 ELSE 5000000000 END,
            post_date_utc=1700000000+(file_id%9)*864000;
         UPDATE catalog_meta SET catalog_revision=catalog_revision+1;",
    );
    let ast = ast(QueryScope::FollowedGroups, vec![], 1_000);
    let options = GroupedOptions {
        levels: vec![
            level(
                ThreadGroupKey::DateMonth,
                ThreadSortBy::Label,
                SortDirection::Desc,
            ),
            level(
                ThreadGroupKey::SizeBucket,
                ThreadSortBy::Label,
                SortDirection::Asc,
            ),
        ],
        timezone_offset_secs: -7 * 3600,
        ..Default::default()
    };
    let found = walk(cat, &ast, &options);
    let months: Vec<_> = found.iter().filter(|(h, _)| h.path.len() == 1).collect();
    let names: Vec<_> = months.iter().map(|(h, _)| h.label.as_str()).collect();
    assert_eq!(names, ["2024-02", "2024-01", "2023-12", "2023-11"]);
    for (month, _) in months {
        let sizes: Vec<_> = (found.iter())
            .filter(|(h, _)| h.path.len() == 2 && h.path[0] == month.path[0])
            .map(|(h, _)| h.label.as_str())
            .collect();
        let all = ["<1MB", "1-10MB", "10-100MB", ">=1GB"];
        let present: Vec<_> = all.into_iter().filter(|s| sizes.contains(s)).collect();
        assert_eq!(sizes, present);
        let branch = month.predicate.as_ref();
        let req = FileBrowseRequest {
            branch,
            ..request(&ast)
        };
        let total = cat.browse_files(req, NOW).unwrap().summary.total;
        assert_eq!(total, month.file_count);
    }
}

#[test]
fn a_list_from_the_index_is_the_same_as_from_the_tables() {
    use ThreadGroupKey::*;
    let (fx, groups, _) = catalog(400);
    let cat = &fx.catalog;
    sql(
        cat,
        "UPDATE files SET known_bytes=NULL WHERE file_id%4=1;
         INSERT INTO sets(set_id,title,content_type,set_tag,created_revision) VALUES
            (1,'One','photos','blue',1),(2,NULL,'photos','red',1),(3,'One','photos',NULL,1);
         INSERT OR IGNORE INTO set_members(set_id,file_id,ordinal,origin)
            SELECT 1+file_id%3,file_id,900-file_id,'inferred' FROM files WHERE file_id%2=0;
         INSERT OR IGNORE INTO set_members(set_id,file_id,ordinal,origin)
            SELECT 1+file_id%2,file_id,file_id,'inferred' FROM files WHERE file_id%5=0;
         INSERT INTO policy_rules(axis,target_kind,target_id)
            SELECT 'hide','membership',membership_id FROM set_members WHERE file_id=30 AND set_id=1;",
    );
    let levels: &[&[ThreadGroupKey]] = &[
        &[],
        &[Sender],
        &[ReleaseSet],
        &[SubjectPattern, GroupName],
        &[GroupName, Sender],
        &[SetTag, ReleaseSet],
        &[ReleaseSet, Extension],
        &[DateDay, SizeBucket],
        &[FilePattern, SubjectStart],
        &[Completeness, AgeBucket],
    ];
    for stored in [false, true] {
        while stored && !cat.file_index_step().unwrap().finished {}
        for (at, keys) in levels.iter().enumerate() {
            let sorts = [
                vec![],
                sorted(AttributeKey::PostDateUtc, SortDirection::Desc),
                sorted(AttributeKey::SizeBytes, SortDirection::Asc),
            ];
            for (sort, scope) in sorts.iter().zip([
                QueryScope::Group(groups[0]),
                QueryScope::FollowedGroups,
                QueryScope::VirtualGroups(vec![groups[1], groups[2]]),
            ]) {
                let ast = ast(scope, sort.clone(), 50);
                let mut options = by(keys);
                options.evaluated_at_utc_secs = 1_700_090_000;
                let reader = cat.checkout_reader().unwrap();
                let db = &reader.unchecked_transaction().unwrap();
                let (mut spec, ..) = cat.browse_spec(db, &request(&ast)).unwrap();
                limit(&mut spec, &options);
                let sizer = || Sizer::patient(db, &cat.posted_sizes).unwrap();
                let tables = spec.cheapest(db).unwrap();
                let expected = build(db, tables, &options.levels, sort, sizer()).unwrap();
                let index = &cat.file_index;
                let found = build_all(db, index, &spec, &options.levels, sort, sizer()).unwrap();
                let case = format!("levels {at}, sorted {sort:?}, stored {stored}");
                assert!(!found.ids.is_empty(), "{case}");
                assert_eq!(found.ids, expected.ids, "{case}");
                assert_eq!(found.outer, expected.outer, "{case}");
                assert_eq!(found.inner, expected.inner, "{case}");
                assert_eq!(found.sections, expected.sections, "{case}");
            }
        }
    }
}

#[test]
fn sizes_of_files_that_only_the_posts_tell_are_added_and_marked() {
    let (fx, _, _) = catalog(300);
    let cat = &fx.catalog;
    // File 1 has four parts of which two were seen, file 2 a size that is no number, file 3 an empty post.
    sql(
        cat,
        "UPDATE files SET known_bytes=1000,normalized_sender='x' WHERE file_id>0;
         UPDATE files SET known_bytes=NULL,normalized_sender='a' WHERE file_id IN (1,3);
         UPDATE files SET known_bytes=NULL,normalized_sender='b' WHERE file_id=2;
         UPDATE files SET normalized_sender='a' WHERE file_id=4;
         UPDATE files SET normalized_sender='b' WHERE file_id=5;
         UPDATE file_segments SET range_start=0,range_end=700 WHERE file_id=1;
         INSERT INTO file_segments(file_id,article_id,part_number,range_start,range_end)
         SELECT file_id,article_id,4,0,50 FROM file_segments WHERE file_id=1;
         UPDATE file_segments SET range_start=0,range_end=9223372036854775807,part_number=9 WHERE file_id=2;
         UPDATE file_segments SET range_start=0,range_end=0 WHERE file_id=3;
         UPDATE catalog_meta SET catalog_revision=catalog_revision+1;",
    );
    let ast = ast(QueryScope::FollowedGroups, vec![], 1_000);
    let mut options = by(&[ThreadGroupKey::Sender]);
    options.levels[0].sort_by = ThreadSortBy::TotalBytes;
    let mut sizes: Vec<_> = (walk(cat, &ast, &options).into_iter())
        .map(|(h, _)| {
            (
                h.label,
                h.total_known_bytes,
                h.estimated_bytes,
                h.unknown_size_count,
            )
        })
        .collect();
    let posted = 3 * 700 + 50;
    let huge = i64::MAX as u64;
    assert_eq!(sizes[0], ("b".into(), 1000, huge, 0));
    assert!(sizes.contains(&("a".into(), 1000, posted, 1)));
    let request = FacetQueryRequest {
        without_sizes: false,
        scope: ast.scope.clone(),
        content_type: Some(ast.content_type),
        member_selector: None,
        search_phrase: None,
        max_crosspost_groups: None,
        hide_known_incomplete: false,
        evaluated_at_utc_secs: 0,
        timezone_offset_secs: 0,
        dimensions: vec![FacetDimension::Sender],
        limit: None,
        offset: 0,
        sort_by: None,
        ascending: false,
        containing: None,
        within: vec![],
    };
    let counted = (cat.browse_facets(&request, TEST_WAIT.get()).unwrap()).facets;
    let counted = counted[0].buckets.iter().map(|b| {
        (
            b.label.clone(),
            b.total_known_bytes,
            b.estimated_bytes,
            b.unknown_size_count,
        )
    });
    let mut counted: Vec<_> = counted.collect();
    counted.sort();
    sizes.sort();
    assert_eq!(counted, sizes);
    let files = [1, 2, 3, 4].map(FileId);
    let posted_sizes = cat.posted_sizes(files).unwrap();
    assert_eq!(posted_sizes, [(1, posted as i64), (2, i64::MAX)].into());
}

#[test]
fn a_list_does_not_wait_for_sizes_that_take_long_to_find() {
    let (fx, _, _) = catalog(300);
    let cat = &fx.catalog;
    sql(
        cat,
        "UPDATE files SET known_bytes=NULL;
         UPDATE file_segments SET range_start=0,range_end=500;",
    );
    cat.posted_sizes.slow();
    let ast = ast(QueryScope::FollowedGroups, vec![], 1_000);
    let options = by(&[ThreadGroupKey::Sender]);
    let read = || cat.browse_grouped(request(&ast), &options).unwrap();
    let first = read();
    assert!(!first.pending && first.total_is_exact && first.sizes_pending);
    let files = first.total;
    assert!(
        first
            .headings
            .iter()
            .all(|h| h.unknown_size_count == h.file_count)
    );

    let until = std::time::Instant::now() + TEST_WAIT.get();
    let last = loop {
        let page = read();
        assert!(!page.pending && page.total == files, "the list stays there");
        if !page.sizes_pending {
            break page;
        }
        assert!(std::time::Instant::now() < until);
        std::thread::sleep(Duration::from_millis(5));
    };
    assert!((last.headings.iter()).all(|h| h.estimated_bytes >= h.file_count * 500));
    assert!(last.headings.iter().all(|h| h.unknown_size_count == 0));

    // Other lists of these files have them at once.
    let day = cat
        .browse_grouped(request(&ast), &by(&[ThreadGroupKey::DateDay]))
        .unwrap();
    assert!(!day.sizes_pending && day.headings.iter().all(|h| h.unknown_size_count == 0));
}

#[test]
fn cross_posts_are_listed_once_and_bad_requests_are_refused() {
    let (fx, groups, _) = catalog(200);
    let cat = &fx.catalog;
    let list = ast(QueryScope::FollowedGroups, vec![], 50);
    let found = walk(cat, &list, &by(&[ThreadGroupKey::GroupName]));
    let ids: Vec<_> = found
        .iter()
        .flat_map(|(_, f)| f)
        .map(|f| f.file_id)
        .collect();
    let unique: HashSet<_> = ids.iter().collect();
    assert_eq!(unique.len(), ids.len());
    assert_eq!(ids.len(), flat(cat, &list).len());
    let both = found
        .iter()
        .find(|(h, _)| h.label.contains(", "))
        .expect("cross-posts");
    assert!(both.0.predicate.is_none());

    // Files of a set follow its own sequence.
    let photos: Vec<_> = flat(cat, &list).iter().map(|f| f.file_id).take(3).collect();
    let (set, _) = cat.create_set(&photos, Some("Chosen"), None).unwrap();
    let sequence = [photos[2], photos[0], photos[1]];
    cat.reorder_set_members(set, &sequence).unwrap();
    let sort = sorted(AttributeKey::PostDateUtc, SortDirection::Desc);
    let dated = ast(QueryScope::FollowedGroups, sort, 50);
    let found = walk(cat, &dated, &by(&[ThreadGroupKey::ReleaseSet]));
    let (heading, files) = found.iter().find(|(h, _)| h.set_id == Some(set)).unwrap();
    assert_eq!(heading.label, "Chosen");
    assert_eq!(
        files.iter().map(|f| f.file_id).collect::<Vec<_>>(),
        sequence
    );

    for options in [
        by(&[ThreadGroupKey::Sender, ThreadGroupKey::Sender]),
        by(&[
            ThreadGroupKey::Sender,
            ThreadGroupKey::Extension,
            ThreadGroupKey::DateDay,
        ]),
    ] {
        assert!(cat.browse_grouped(request(&list), &options).is_err());
    }
    // Scopes other than sets only: a set has its own order.
    let one = ast(QueryScope::Group(groups[0]), vec![], 50);
    let options = by(&[ThreadGroupKey::Sender]);
    assert!(cat.browse_grouped(request(&one), &options).is_ok());
}

/// Keeps other lists from being made until the senders are dropped.
fn busy(cat: &SqliteCatalog) -> Vec<std::sync::mpsc::Sender<()>> {
    let job = |n| {
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let meta = cat.with_reader(|db| Ok(publication(db).unwrap())).unwrap();
        let none = (cat.aggregates).get([n; 32], Rank::Small, meta, Duration::ZERO, move |_| {
            let _ = wait.recv();
            Ok(Vec::<i64>::new())
        });
        assert!(none.unwrap().is_none());
        go
    };
    // As many as may run, with the place that is kept for small lists.
    (0..MAX_WITH_SMALL as u8).map(job).collect()
}

/// A branch that a first look found shows the files that it was found by at once, and reading on
/// brings the others.
#[test]
fn the_files_of_a_branch_are_there_before_the_list_of_branches_is() {
    let (fx, _, _) = catalog(3_000);
    let cat = &fx.catalog;
    sql(
        cat,
        "UPDATE files SET normalized_sender='busy@x' WHERE file_id%3>0;
         UPDATE catalog_meta SET catalog_revision=catalog_revision+1;",
    );
    let short = AggregateWait {
        small: Duration::from_millis(20),
        large: Duration::from_millis(20),
    };
    let mut request = ThreadNodesRequest {
        scope: QueryScope::FollowedGroups,
        content_type: Some(ContentType::Photos),
        member_selector: None,
        search_phrase: None,
        max_crosspost_groups: None,
        hide_known_incomplete: false,
        evaluated_at_utc_secs: 0,
        timezone_offset_secs: 0,
        levels: by(&[ThreadGroupKey::Sender, ThreadGroupKey::Extension]).levels,
        path: vec![],
        within: vec![],
        leaf_sort_keys: sorted(AttributeKey::PostDateUtc, SortDirection::Desc),
        cursor: None,
        page_size: Some(1_000),
    };
    let others = busy(cat);
    let mut files = 0;
    for value in ["busy@x", "png"] {
        let level = cat.browse_thread_nodes(&request, short).unwrap();
        assert!(level.pending, "{value} is in a complete list");
        let mut branches = level.branches.iter();
        let branch = branches.find(|b| b.value.as_deref() == Some(value));
        let branch = branch.unwrap();
        files = branch.file_count;
        request.path.push(ThreadPathSegment {
            key: branch.key,
            value: branch.value.clone(),
            set_id: None,
        });
    }
    let first = cat.browse_thread_nodes(&request, short).unwrap();
    assert!(files > 0);
    assert_eq!(first.files.len() as u64, files);
    assert!(first.next_cursor.is_some());
    let read_on = |mut page: ThreadNodesResponse, size| {
        let mut found: Vec<_> = page.files.iter().map(|f| f.file_id).collect();
        while page.next_cursor.is_some() {
            let next = ThreadNodesRequest {
                cursor: page.next_cursor,
                page_size: Some(size),
                ..request.clone()
            };
            page = cat.browse_thread_nodes(&next, short).unwrap();
            found.extend(page.files.iter().map(|f| f.file_id));
        }
        found
    };
    let whole = read_on(first, 1_000);
    // A page that ends among the known files goes on there.
    let small = ThreadNodesRequest {
        page_size: Some(7),
        ..request.clone()
    };
    let small = cat.browse_thread_nodes(&small, short).unwrap();
    assert_eq!(small.files.len(), 7);
    assert_eq!(read_on(small, 90), whole);
    // Another order can't begin with the newest files.
    let mut oldest = request.clone();
    oldest.leaf_sort_keys = sorted(AttributeKey::PostDateUtc, SortDirection::Asc);
    let oldest = cat.browse_thread_nodes(&oldest, short).unwrap();
    assert_ne!(oldest.files.len() as u64, files);

    drop(others);
    cat.aggregates.edited();
    let all = cat.browse_thread_nodes(&request, NOW).unwrap();
    let all = read_on(all, 1_000);
    assert!(all.len() as u64 > files);
    assert_eq!(whole, all);
    fx.cleanup();
}

#[test]
fn a_list_that_takes_long_shows_its_newest_files_first() {
    let (fx, groups, _) = catalog(300);
    let cat = &fx.catalog;
    let list = ast(QueryScope::FollowedGroups, vec![], 1_000);
    let options = by(&[ThreadGroupKey::Sender]);
    let whole = walk(cat, &list, &options);
    cat.aggregates.edited();
    sql(
        cat,
        "UPDATE catalog_meta SET catalog_revision=catalog_revision+1;",
    );
    // Lists with other keys, so that nothing is in memory yet.
    let sort = sorted(AttributeKey::PostDateUtc, SortDirection::Asc);
    let list = ast(QueryScope::FollowedGroups, sort, 1_000);
    let nodes = |keys: &[ThreadGroupKey]| ThreadNodesRequest {
        scope: QueryScope::FollowedGroups,
        content_type: Some(ContentType::Photos),
        member_selector: None,
        search_phrase: None,
        max_crosspost_groups: None,
        hide_known_incomplete: false,
        evaluated_at_utc_secs: 0,
        timezone_offset_secs: 0,
        levels: by(keys).levels,
        path: vec![],
        within: vec![],
        leaf_sort_keys: vec![],
        cursor: None,
        page_size: Some(1),
    };
    let short = AggregateWait {
        small: Duration::from_millis(20),
        large: Duration::from_millis(20),
    };
    let counts = |headings: &[GroupHeading]| -> BTreeMap<String, u64> {
        let named = headings.iter().filter(|h| !h.single);
        named.map(|h| (h.label.clone(), h.file_count)).collect()
    };
    let expected: BTreeMap<_, _> = (whole.iter())
        .filter(|(h, _)| !h.single)
        .map(|(h, _)| (h.label.clone(), h.file_count))
        .collect();

    TEST_WAIT.set(Duration::from_millis(20));
    let others = busy(cat);
    let first = cat.browse_grouped(request(&list), &options).unwrap();
    assert!(first.pending && !first.total_is_exact && !first.items.is_empty());
    let found = counts(&first.headings);
    assert!((found.iter()).all(|(sender, files)| *files <= expected[sender]));
    assert!(first.items.len() >= 100 && first.total > first.items.len() as u64);
    // One sender has so few files that they are all found at once.
    let rare = expected.iter().rfind(|(_, files)| **files <= 100);
    let one = GroupedOptions {
        within: vec![ThreadPathSegment {
            key: ThreadGroupKey::Sender,
            value: rare.map(|(sender, _)| sender.clone()),
            set_id: None,
        }],
        ..by(&[ThreadGroupKey::Extension])
    };
    let one = cat.browse_grouped(request(&list), &one).unwrap();
    assert!(!one.pending && !one.total_is_exact);
    assert_eq!(Some(&one.total), rare.map(|(_, files)| files));
    // Nobody may act on a group as if these were all of its files.
    let group = &first.headings[0].path;
    let files = cat.grouped_files(request(&list), &options, group).unwrap();
    assert!(files.is_none());

    // The branches of the newest files can be read on, one page after the other.
    let read = |cursor: Option<String>, page: u32| {
        let request = ThreadNodesRequest {
            page_size: Some(page),
            cursor,
            ..nodes(&[ThreadGroupKey::Sender])
        };
        cat.browse_thread_nodes(&request, short).unwrap()
    };
    let one = read(None, 1);
    let two = read(one.next_cursor.clone(), 1);
    assert!(one.pending && two.pending);
    assert!(one.branches.len() == 1 && two.branches.len() == 1);
    assert_ne!(one.branches[0].value, two.branches[0].value);
    // Whoever has seen all of them gets those of more files.
    let files =
        |page: &ThreadNodesResponse| -> u64 { page.branches.iter().map(|b| b.file_count).sum() };
    let senders = read(None, 5_000);
    assert!(senders.pending && senders.branches.len() > 1 && senders.next_cursor.is_none());
    let more = read(None, 5_000);
    assert!(files(&more) > files(&senders), "the look did not grow");
    // The catalog knows how many files each newsgroup has.
    let names = cat
        .browse_thread_nodes(&nodes(&[ThreadGroupKey::GroupName]), short)
        .unwrap();
    assert!(!names.pending && names.sizes_pending && !names.total_is_exact);
    let facets = |dimensions: &[FacetDimension]| FacetQueryRequest {
        scope: QueryScope::FollowedGroups,
        content_type: Some(ContentType::Photos),
        member_selector: None,
        search_phrase: None,
        max_crosspost_groups: None,
        hide_known_incomplete: false,
        evaluated_at_utc_secs: 0,
        timezone_offset_secs: 0,
        dimensions: dimensions.to_vec(),
        limit: None,
        offset: 0,
        sort_by: None,
        ascending: false,
        containing: None,
        within: vec![],
        without_sizes: true,
    };
    let few = Duration::from_millis(20);
    let extensions = facets(&[FacetDimension::Extension]);
    let extensions = cat.browse_facets(&extensions, few).unwrap();
    assert!(extensions.pending && !extensions.facets[0].buckets.is_empty());
    let types = facets(&[FacetDimension::ContentType]);
    let about = cat.browse_facets(&types, few).unwrap();
    assert!(about.pending && about.facets[0].buckets.len() == 5);
    // One newsgroup without rules needs no count at all.
    let one = FacetQueryRequest {
        scope: QueryScope::Group(groups[0]),
        ..types
    };
    let exact = cat.browse_facets(&one, few).unwrap();
    assert!(!exact.pending);

    drop(others);
    TEST_WAIT.set(Duration::from_secs(30));
    // A list with a first look waits only briefly, so ask again as the page does.
    let until = std::time::Instant::now() + Duration::from_secs(30);
    let mut last = cat.browse_grouped(request(&list), &options).unwrap();
    while last.pending && std::time::Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
        last = cat.browse_grouped(request(&list), &options).unwrap();
    }
    assert!(!last.pending && last.total_is_exact);
    assert_eq!(counts(&last.headings), expected);
    let names = cat
        .browse_thread_nodes(&nodes(&[ThreadGroupKey::GroupName]), NOW)
        .unwrap();
    assert!(names.total_is_exact);
    // An older count is not at hand, so this is what a scan finds.
    let scanned = cat.compute_facets(&one, &[]).unwrap();
    let sorted = |f: &crate::catalog::facets::FacetQueryResponse| -> BTreeMap<_, _> {
        (f.facets[0].buckets.iter())
            .map(|b| (b.label.clone(), b.file_count))
            .collect()
    };
    assert_eq!(sorted(&exact), sorted(&scanned));
    assert_eq!(exact.total_matching, scanned.total_matching);
    fx.cleanup();
}

#[test]
fn sender_names_and_alias_totals_stay_with_their_parent() {
    let mut level = Level::new(ThreadGroupKey::Sender, Arc::default());
    for (parent, raw) in [
        (0, "alice@example.com (Zed)"),
        (1, "Alice <ALICE@EXAMPLE.COM>"),
        (0, "\"Zed\" <ALICE@EXAMPLE.COM>"),
        (1, "alice@example.com [Alice]"),
    ] {
        level.put(parent, Some(raw), None, (Size::of(Some(10), None), Some(9)));
    }
    level.join_singles();
    assert_eq!(level.groups.len(), 2);
    for (group, label) in level
        .groups
        .iter()
        .zip(["zed <alice@example.com>", "alice <alice@example.com>"])
    {
        assert_eq!(group.value.as_deref(), Some(label));
        assert_eq!(group.label.as_deref(), Some(label));
        assert_eq!(
            (group.files, group.size.total(), group.latest),
            (2, 20, Some(9))
        );
    }
}

#[test]
fn cached_sender_leaf_and_facets_follow_combine_and_uncombine() {
    use crate::catalog::{Asker, list_jobs::Listing};

    let (fx, _, _) = catalog(4);
    let cat = &fx.catalog;
    sql(
        cat,
        "UPDATE files SET normalized_sender=CASE file_id%2 WHEN 1 THEN 'alice@example.com'
         ELSE 'bob@example.com' END;
         INSERT OR IGNORE INTO senders(normalized_sender) SELECT normalized_sender FROM files;
         UPDATE catalog_meta SET catalog_revision=catalog_revision+1;",
    );
    let revision = fx.revision();
    let alice = "alice@example.com";
    let bob = "bob@example.com";
    let leaf = ThreadNodesRequest {
        scope: QueryScope::FollowedGroups,
        content_type: Some(ContentType::Photos),
        member_selector: None,
        search_phrase: None,
        max_crosspost_groups: None,
        hide_known_incomplete: false,
        evaluated_at_utc_secs: 0,
        timezone_offset_secs: 0,
        levels: by(&[ThreadGroupKey::Sender]).levels,
        path: vec![ThreadPathSegment {
            key: ThreadGroupKey::Sender,
            value: Some(alice.into()),
            set_id: None,
        }],
        within: vec![],
        leaf_sort_keys: vec![],
        cursor: None,
        page_size: Some(50),
    };
    let facets = FacetQueryRequest {
        scope: leaf.scope.clone(),
        content_type: leaf.content_type,
        member_selector: None,
        search_phrase: None,
        max_crosspost_groups: None,
        hide_known_incomplete: false,
        evaluated_at_utc_secs: 0,
        timezone_offset_secs: 0,
        dimensions: vec![FacetDimension::Sender],
        limit: None,
        offset: 0,
        sort_by: None,
        ascending: false,
        containing: None,
        within: vec![],
        without_sizes: true,
    };
    // Only requests with a listing use the thread-files aggregate.
    let asker = Asker::default().asking_for(Listing {
        about: serde_json::Value::Null,
        request: serde_json::Value::Null,
        identity: alice.into(),
        tree: "senders".into(),
        above: vec![],
        lane: "senders".into(),
        page: "senders".into(),
        opens: true,
        counts: false,
        pinned: false,
        whole: None,
    });
    let check = |combined: bool| {
        let deadline = std::time::Instant::now() + TEST_WAIT.get();
        let page = loop {
            let page =
                Asker::during(Some(asker.clone()), || cat.browse_thread_nodes(&leaf, NOW)).unwrap();
            if !page.pending {
                break page;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "sender leaf stayed pending"
            );
        };
        let mut ids: Vec<_> = page.files.iter().map(|f| f.file_id.get()).collect();
        ids.sort_unstable();
        assert_eq!(
            ids,
            if combined {
                vec![1, 2, 3, 4]
            } else {
                vec![1, 3]
            }
        );
        let paged = ThreadNodesRequest {
            page_size: Some(1),
            ..leaf.clone()
        };
        let first = cat.browse_thread_nodes(&paged, NOW).unwrap();
        assert!(first.next_cursor.is_some() && first.total_is_exact);
        assert_eq!(first.total_distinct, ids.len() as u64);
        let counts = cat.browse_facets(&facets, TEST_WAIT.get()).unwrap();
        assert!(!counts.pending);
        let buckets = &counts.facets[0].buckets;
        if combined {
            assert_eq!(buckets.len(), 1);
            assert_eq!(buckets[0].label, "Team");
            assert_eq!(buckets[0].file_count, 4);
        } else {
            assert_eq!(buckets.len(), 2);
            assert!(buckets.iter().all(|b| b.file_count == 2));
        }
        assert_eq!(fx.revision(), revision);
    };
    check(false);
    let runs = cat.aggregates.runs();
    check(false);
    assert_eq!(cat.aggregates.runs(), runs);
    cat.combine_groups(
        "sender",
        &[alice.into(), bob.into()],
        Some(alice),
        Some("Team"),
    )
    .unwrap();
    check(true);
    cat.uncombine_group("sender", None, Some(alice)).unwrap();
    check(false);
    fx.cleanup();
}

#[test]
fn committed_edits_during_aggregate_scan_fail_without_caching_and_allow_retry() {
    use crate::catalog::interface::CatalogReadRepository;

    let (fx, _, _) = catalog(2);
    let cat = Arc::new(fx.catalog);
    for alias_edit in [true, false] {
        let key = [u8::from(alias_edit); 32];
        let meta = cat.current_publication_meta().unwrap();
        let alias_gen = cat.alias_generation().unwrap();
        let writer = Arc::clone(&cat);
        let result = cat.aggregates.get_checked(
            key,
            Rank::List,
            meta.clone(),
            alias_gen,
            TEST_WAIT.get(),
            move |db, before| {
                // Commit through the writer while the worker still holds its original snapshot.
                if alias_edit {
                    writer.combine_groups(
                        "extension",
                        &["png".into(), "jpg".into()],
                        None,
                        None,
                    )?;
                } else {
                    crate::policies::bump_policy_generation(&writer.lock()?.conn)?;
                }
                assert_eq!(
                    publication(db).unwrap().policy_generation,
                    before.policy_generation
                );
                assert_eq!(
                    crate::catalog::aliases::read_alias_generation(db)?,
                    alias_gen
                );
                Ok(vec![1_i64])
            },
        );
        assert!(matches!(result, Err(ContractError::StaleRevision)));
        assert!(
            cat.aggregates
                .snapshot::<Vec<i64>>(&key, meta.catalog_revision)
                .is_none()
        );
        let retry = cat
            .aggregates
            .get_checked(
                key,
                Rank::List,
                cat.current_publication_meta().unwrap(),
                cat.alias_generation().unwrap(),
                TEST_WAIT.get(),
                |_, _| Ok(vec![2_i64]),
            )
            .unwrap()
            .unwrap();
        assert_eq!(*retry.value, vec![2]);
    }
    drop(cat);
    let _ = std::fs::remove_dir_all(fx.base);
}

#[test]
fn staging_manifest_isolation_abort_and_from_query_generation_checks() {
    use crate::catalog::{browse::FileBrowseRequest, interface::CatalogReadRepository};
    let (fx, _, _) = catalog(6);
    let cat = &fx.catalog;
    let meta = cat.current_publication_meta().unwrap();
    let list = QueryAst {
        semantic_version: 1,
        scope: QueryScope::FollowedGroups,
        content_type: ContentType::Photos,
        projection: Projection::Files,
        member_selector: None,
        set_gate: None,
        hide_known_incomplete: false,
        include_singletons_in_sets: true,
        sort_keys: vec![],
        hierarchy_keys: vec![],
        evaluated_at_utc_secs: 0,
        timezone_offset_secs: 0,
        page_size: 50,
    };

    // 1. A 'building' manifest is invisible to keyset consumers and abort cleans up its rows.
    let staged_id = cat
        .begin_staging_manifest(
            "download_matching",
            meta.catalog_revision,
            meta.policy_generation,
        )
        .unwrap();
    assert_eq!(cat.append_manifest_batch(staged_id, &[1, 2, 3]).unwrap(), 3);
    assert!(cat.list_selection_manifest_items(-1).unwrap().is_empty());
    assert!(matches!(
        cat.list_selection_manifest_items(staged_id),
        Err(ContractError::StaleRevision)
    ));
    let read_err = cat.list_selection_manifest_items_after(staged_id, 0, 100);
    assert!(
        matches!(read_err, Err(ContractError::StaleRevision)),
        "building manifest must not be readable: {read_err:?}"
    );
    cat.abort_staging_manifest(staged_id, "cancelled").unwrap();
    let status = cat.manifest_status(staged_id).unwrap().unwrap();
    assert_eq!(status.state, "cancelled");
    assert!(matches!(
        cat.list_selection_manifest_items(staged_id),
        Err(ContractError::StaleRevision)
    ));
    let rows_left: i64 = cat
        .checkout_reader()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM selection_manifest_items WHERE manifest_id=?1",
            [staged_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(rows_left, 0);

    // 2. build_selection_manifest_from_query rejects stale alias/policy generations.
    let req = FileBrowseRequest {
        ast: &list,
        max_crosspost_groups: None,
        search_phrase: None,
        branch: None,
        cursor: None,
    };
    let stale_alias = cat.build_selection_manifest_from_query(
        "download_matching",
        req,
        None,
        &[],
        None,
        None,
        Some(999),
        || false,
        |_, _| {},
    );
    assert!(matches!(stale_alias, Err(ContractError::StaleRevision)));
    let stale_policy = cat.build_selection_manifest_from_query(
        "download_matching",
        req,
        None,
        &[],
        None,
        Some(meta.policy_generation + 1),
        None,
        || false,
        |_, _| {},
    );
    assert!(matches!(stale_policy, Err(ContractError::StaleRevision)));

    // 3. Succeeds on matching generations and exposes all items via keyset reader.
    let alias_gen = cat.alias_generation().unwrap();
    let built = cat
        .build_selection_manifest_from_query(
            "download_matching",
            req,
            None,
            &[],
            Some(meta.catalog_revision),
            Some(meta.policy_generation),
            Some(alias_gen),
            || false,
            |_, _| {},
        )
        .unwrap();
    assert_eq!(built.total_files, 6);
    let items = cat
        .list_selection_manifest_items_after(built.manifest_id, 0, 100)
        .unwrap();
    assert_eq!(items.len(), 6);
    assert_eq!(
        cat.list_selection_manifest_items(built.manifest_id)
            .unwrap(),
        items
    );
    fx.cleanup();
}

#[test]
fn finalization_fails_and_discards_staged_items_on_either_generation_change() {
    use crate::catalog::interface::CatalogReadRepository;

    let (fx, _, _) = catalog(2);
    let cat = &fx.catalog;
    for alias_edit in [true, false] {
        let meta = cat.current_publication_meta().unwrap();
        let alias_gen = cat.alias_generation().unwrap();
        let id = cat
            .begin_staging_manifest(
                "download_matching",
                meta.catalog_revision,
                meta.policy_generation,
            )
            .unwrap();
        assert_eq!(cat.append_manifest_batch(id, &[1, 2]).unwrap(), 2);
        if alias_edit {
            cat.combine_groups("extension", &["png".into(), "jpg".into()], None, None)
                .unwrap();
        } else {
            crate::policies::bump_policy_generation(&cat.lock().unwrap().conn).unwrap();
        }
        assert!(matches!(
            cat.finalize_staging_manifest(
                id,
                "digest",
                2,
                Some(meta.policy_generation),
                Some(alias_gen)
            ),
            Err(ContractError::StaleRevision)
        ));
        assert_eq!(cat.manifest_status(id).unwrap().unwrap().state, "failed");
        assert!(matches!(
            cat.list_selection_manifest_items(id),
            Err(ContractError::StaleRevision)
        ));
        let left: i64 = cat
            .checkout_reader()
            .unwrap()
            .query_row(
                "SELECT count(*) FROM selection_manifest_items WHERE manifest_id=?1",
                [id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(left, 0);
    }
    fx.cleanup();
}

#[test]
fn reopening_catalog_reclaims_orphaned_scratch_runs() {
    let dir = crate::catalog::test_support::unique_temp_dir("scratch_reopen");
    let cat = SqliteCatalog::open(&dir).unwrap();
    let orphan = cat.scratch.dir().join("run-orphan.tmp");
    let other = cat.scratch.dir().join("keep.txt");
    drop(cat);
    std::fs::write(&orphan, b"orphan").unwrap();
    std::fs::write(&other, b"keep").unwrap();
    let reopened = SqliteCatalog::open(&dir).unwrap();
    assert!(!orphan.exists());
    assert_eq!(std::fs::read(&other).unwrap(), b"keep");
    drop(reopened);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn migration_0026_backup_and_restore_preserves_aliases_and_schema_version() {
    use crate::storage::{PrivateRootManager, lifecycle::restore_tier_b_backup};
    let src = crate::catalog::test_support::unique_temp_dir("mig26_backup_src");
    let dst = crate::catalog::test_support::unique_temp_dir("mig26_backup_dst");
    let cat = SqliteCatalog::open(&src).unwrap();
    cat.combine_groups(
        "sender",
        &[
            "Alice <alice@example.com>".into(),
            "Bob <bob@example.com>".into(),
        ],
        Some("alice <alice@example.com>"),
        Some("Team AB"),
    )
    .unwrap();
    let snapshot = src.join("snapshot.sqlite");
    drop(cat);
    let db = crate::catalog::open_contained_catalog(&src).unwrap().conn;
    db.execute("VACUUM INTO ?1", [snapshot.to_str().unwrap()])
        .unwrap();
    drop(db);

    let root = PrivateRootManager::open(&dst.join("root")).unwrap();
    let catalog_dir = root.path().join("catalog");
    drop(SqliteCatalog::open(&catalog_dir).unwrap());
    restore_tier_b_backup(&root, &snapshot, None).unwrap();

    let restored = SqliteCatalog::open(&catalog_dir).unwrap();
    let version: i64 = restored
        .checkout_reader()
        .unwrap()
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(version, 26);
    let (generation, groups) = restored.list_group_aliases(Some("sender")).unwrap();
    assert_eq!(generation, 1);
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].display_label.as_deref(), Some("Team AB"));
    drop(restored);
    let _ = std::fs::remove_dir_all(src);
    let _ = std::fs::remove_dir_all(dst);
}

#[test]
fn tier_b_round_trip_preserves_alias_rows_and_partial_set_number_index() {
    use crate::catalog::{
        aliases::GroupAliasEntry,
        generate_synthetic_corpus,
        test_support::{count, seed_epoch, unique_temp_dir},
    };
    use crate::storage::{
        PrivateRootManager,
        lifecycle::{create_tier_b_backup, restore_tier_b_backup},
    };
    let base = unique_temp_dir("tier_b_partial_set_number");
    let root = PrivateRootManager::open(&base.join("root")).unwrap();
    let dir = root.path().join("catalog");
    let cat = SqliteCatalog::open(&dir).unwrap();
    seed_epoch(&cat);
    let other = cat
        .ensure_provider_group_epoch("p", "news.example", 563, "alt.test.two")
        .unwrap()
        .2;
    let mut rows = generate_synthetic_corpus(99, 40);
    for (i, row) in rows.iter_mut().enumerate() {
        if i % 2 == 0 {
            row.epoch_id = other;
        }
        row.sender = Some(
            if i % 2 == 0 {
                "alice@example.com"
            } else {
                "bob@example.com"
            }
            .into(),
        );
        row.subject = format!("trip set_0{} (1/1)", 3 + i % 2);
    }
    cat.ingest_batch(&rows).unwrap();
    for (key, canonical, member, label) in [
        ("sender", "alice@example.com", "bob@example.com", "Team AB"),
        (
            "group_name",
            "alt.binaries.test",
            "alt.test.two",
            "Both groups",
        ),
    ] {
        cat.combine_groups(
            key,
            &[canonical.into(), member.into()],
            Some(canonical),
            Some(label),
        )
        .unwrap();
    }
    let aliases = |cat: &SqliteCatalog| {
        let db = cat.checkout_reader().unwrap();
        let mut stmt = db
            .prepare(
                "SELECT group_key, member_key, canonical_key, display_label, created_at_utc
             FROM group_aliases ORDER BY group_key, member_key",
            )
            .unwrap();
        stmt.query_map([], |r| {
            Ok(GroupAliasEntry {
                group_key: r.get(0)?,
                member_key: r.get(1)?,
                canonical_key: r.get(2)?,
                display_label: r.get(3)?,
                created_at_utc: r.get(4)?,
            })
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap()
    };
    let generation = cat.alias_generation().unwrap();
    assert!(generation > 1);
    let expected_rows = aliases(&cat);
    assert_eq!(expected_rows.len(), 2);
    assert_eq!(expected_rows[0].group_key, "group_name");
    assert_eq!(expected_rows[1].group_key, "sender");

    // Stop after both base blocks are stored. Simulate a legacy photos block
    // without SET_NUMBER (column ordinal 4, kind 0, block 0).
    while count(
        &cat,
        "SELECT count(*) FROM file_index_blocks WHERE block>=0 AND stored&1",
    ) < 2
    {
        assert!(!cat.file_index_step().unwrap().finished);
    }
    sql(
        &cat,
        "UPDATE file_index_blocks SET stored=stored & ~16 WHERE block=0;
               DELETE FROM file_index WHERE part=(4 << 56);",
    );
    let check_partial = |cat: &SqliteCatalog| {
        assert_eq!(
            count(cat, "SELECT stored FROM file_index_blocks WHERE block=0"),
            7
        );
        assert_eq!(
            count(cat, "SELECT stored FROM file_index_blocks WHERE block=1"),
            23
        );
        assert_eq!(
            count(cat, "SELECT count(*) FROM file_index WHERE part=(4 << 56)"),
            0
        );
        assert_eq!(
            count(
                cat,
                "SELECT count(*) FROM file_index WHERE part=(4 << 56)+1"
            ),
            1
        );
    };
    check_partial(&cat);
    let (receipt, leaf) = create_tier_b_backup(&root, &cat).unwrap();
    let snapshot = root.path().join("backups").join(leaf);
    sql(&cat, "DELETE FROM group_aliases");
    drop(cat);
    restore_tier_b_backup(&root, &snapshot, Some(&receipt.blake3_hex)).unwrap();
    let restored = SqliteCatalog::open(&dir).unwrap();
    assert_eq!(restored.alias_generation().unwrap(), generation);
    assert_eq!(aliases(&restored), expected_rows);
    check_partial(&restored);
    {
        let reader = restored.checkout_reader().unwrap();
        let db = &reader.unchecked_transaction().unwrap();
        let query = ast(QueryScope::FollowedGroups, vec![], 50);
        let (mut spec, ..) = restored.browse_spec(db, &request(&query)).unwrap();
        let options = by(&[ThreadGroupKey::SetNumber]);
        limit(&mut spec, &options);
        let sizer = || Sizer::patient(db, &restored.posted_sizes).unwrap();
        let expected = build(
            db,
            spec.cheapest(db).unwrap(),
            &options.levels,
            &[],
            sizer(),
        )
        .unwrap();
        let found = build_all(
            db,
            &restored.file_index,
            &spec,
            &options.levels,
            &[],
            sizer(),
        )
        .unwrap();
        assert_eq!(found.ids.len(), 40);
        assert_eq!(found.outer.len(), 2);
        assert_eq!(found.ids, expected.ids);
        assert_eq!(found.outer, expected.outer);
        assert_eq!(found.sections, expected.sections);
        assert!(restored.file_index.telemetry.snapshot().0 >= 2);
    }
    check_partial(&restored);
    drop(restored);
    drop(root);
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn quick_preview_files_bounds_orders_newest_and_respects_policy() {
    let (fx, _, _) = catalog(6);
    let cat = &fx.catalog;
    let query = ast(QueryScope::FollowedGroups, vec![], 50);
    let (meta, rows, has_more) = cat
        .quick_preview_files(request(&query), None, &[], 3)
        .unwrap();
    assert!(meta.catalog_revision >= 1);
    assert_eq!(rows.len(), 3);
    assert!(has_more);
    // Newest-first ordering across returned preview rows.
    for pair in rows.windows(2) {
        assert!(pair[0].post_date_utc >= pair[1].post_date_utc);
    }
    // Hiding the top file removes it from quick preview cleanly.
    let hidden_id = rows[0].file_id;
    PolicyEngine(cat)
        .create_rule("hide", "logical_file", Some(hidden_id.get()), None)
        .unwrap();
    let (_, after, _) = cat
        .quick_preview_files(request(&query), None, &[], 3)
        .unwrap();
    assert!(!after.iter().any(|r| r.file_id == hidden_id));
    // Clamp limit to at most 12 even if a caller passes 999.
    let (_, clamped, has_more_clamped) = cat
        .quick_preview_files(request(&query), None, &[], 999)
        .unwrap();
    assert_eq!(clamped.len(), 5);
    assert!(!has_more_clamped);
    fx.cleanup();
}

#[test]
fn dict_rejects_selector_prunes_and_matches_sql_for_boolean_exprs() {
    let (fx, _, _) = catalog(60);
    let cat = &fx.catalog;
    // Build index blocks so dictionary rejection runs over real packed blocks.
    cat.file_index
        .opt_flags
        .parallel_reduction
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let mut query = ast(QueryScope::FollowedGroups, vec![], 100);
    // Guaranteed non-matching sender inside And -> rejected cleanly with zero rows.
    query.member_selector = Some(MemberExpr::And(vec![MemberExpr::Leaf(
        FieldPredicate::Eq {
            field: AttributeKey::Sender,
            value: "nobody@nowhere.invalid".into(),
        },
    )]));
    let page_miss = cat
        .browse_files(
            request(&query),
            super::super::browse::AggregateWait::default(),
        )
        .unwrap();
    assert!(page_miss.items.is_empty());

    // Or with one impossible branch and one matching branch must NOT false-reject.
    query.member_selector = Some(MemberExpr::Or(vec![
        MemberExpr::Leaf(FieldPredicate::Eq {
            field: AttributeKey::Sender,
            value: "nobody@nowhere.invalid".into(),
        }),
        MemberExpr::Leaf(FieldPredicate::Eq {
            field: AttributeKey::Extension,
            value: "jpg".into(),
        }),
    ]));
    let page_or = cat
        .browse_files(
            request(&query),
            super::super::browse::AggregateWait::default(),
        )
        .unwrap();
    assert!(!page_or.items.is_empty());

    // Not(impossible) must NOT false-reject.
    query.member_selector = Some(MemberExpr::Not(Box::new(MemberExpr::Leaf(
        FieldPredicate::Eq {
            field: AttributeKey::Sender,
            value: "nobody@nowhere.invalid".into(),
        },
    ))));
    let page_not = cat
        .browse_files(
            request(&query),
            super::super::browse::AggregateWait::default(),
        )
        .unwrap();
    assert_eq!(page_not.items.len(), 60);
    fx.cleanup();
}

#[test]
fn thread_download_wildcard_start_assigns_origin_to_all_files() {
    use super::super::threaded::{DownloadStart, ThreadDownload};

    let (fx, _, _) = catalog(4);
    let cat = &fx.catalog;
    let thread = ThreadDownload {
        scope: QueryScope::FollowedGroups,
        evaluated_at_utc_secs: 0,
        timezone_offset_secs: 0,
        levels: vec![ThreadGroupKey::Sender, ThreadGroupKey::Extension],
        starts: vec![DownloadStart {
            files: vec![],
            at: 0,
            label: Some("alice".into()),
        }],
    };
    let ids = vec![FileId(1), FileId(2), FileId(3), FileId(4)];
    let folders = thread.folders(cat, &ids).unwrap();
    assert_eq!(folders.len(), 4);
    for folder in folders {
        assert_eq!(folder.first().map(String::as_str), Some("alice"));
    }
    fx.cleanup();
}
