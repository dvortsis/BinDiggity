use super::facets::{FacetDimension, FacetQueryRequest};
use super::test_support::{add_file, seed_epoch, unique_temp_dir};
use super::threaded::{ThreadGroupKey, ThreadLevelSpec, ThreadNodesRequest, ThreadSortBy};
use super::*;
use crate::media::facts::record_media_facts;
use crate::media::probe::MediaFacts;
use crate::query::compile_query;
use bindiggity_contracts::*;

const FULL_HD: i64 = 1;
const PORTRAIT: i64 = 2;
const NOT_READ: i64 = 3;
const DISAGREEING: i64 = 4;

fn catalog() -> SqliteCatalog {
    let catalog = SqliteCatalog::open(&unique_temp_dir("media_fields").join("catalog")).unwrap();
    seed_epoch(&catalog);
    for id in [FULL_HD, PORTRAIT, NOT_READ, DISAGREEING] {
        add_file(&catalog, id, "videos", &format!("clip-1080p-{id}.mp4"));
    }
    add_file(&catalog, 5, "archives", "bundle.rar");
    add_file(&catalog, 6, "photos", "still.jpg");
    let video = |width, height, duration, codec: &str, conflict| MediaFacts {
        container: "mp4".into(),
        width: Some(width),
        height: Some(height),
        duration_ms: Some(duration),
        video_codec: Some(codec.into()),
        frame_rate_milli: Some(23_976),
        duration_conflict: conflict,
        ..Default::default()
    };
    for (id, facts) in [
        (FULL_HD, video(1920, 1080, 90_000, "h264", false)),
        (PORTRAIT, video(720, 1280, 30_000, "hevc", false)),
        (DISAGREEING, video(3840, 2160, 60_000, "h264", true)),
    ] {
        record_media_facts(&catalog, FileId(id), &facts).unwrap();
    }
    catalog
}

fn ast(content_type: ContentType, selector: Option<FieldPredicate>) -> QueryAst {
    QueryAst {
        semantic_version: 1,
        content_type,
        projection: Projection::Files,
        scope: QueryScope::FollowedGroups,
        set_gate: None,
        member_selector: selector.map(MemberExpr::Leaf),
        hierarchy_keys: vec![],
        sort_keys: vec![],
        include_singletons_in_sets: true,
        hide_known_incomplete: false,
        evaluated_at_utc_secs: 1_700_001_000,
        timezone_offset_secs: 0,
        page_size: 50,
    }
}

fn ids(catalog: &SqliteCatalog, ast: &QueryAst) -> Vec<i64> {
    let request = compile_query(ast).unwrap();
    let page = catalog.execute_file_query_page(&request, 0).unwrap();
    page.items.iter().map(|row| row.file_id.get()).collect()
}

fn videos(catalog: &SqliteCatalog, predicate: FieldPredicate) -> Vec<i64> {
    let mut found = ids(catalog, &ast(ContentType::Videos, Some(predicate)));
    found.sort();
    found
}

#[test]
fn media_filters_use_read_values_and_never_the_filename() {
    use AttributeKey::*;
    use FieldPredicate::*;
    let c = catalog();
    let field = Height;
    // Every filename says 1080p, including the file that was never read.
    let value = "1080".into();
    assert_eq!(videos(&c, Eq { field, value }), [FULL_HD]);
    let value = 1100;
    assert_eq!(videos(&c, GteI64 { field, value }), [PORTRAIT, DISAGREEING]);
    let field = PixelCount;
    let value = 1_000_000;
    assert_eq!(videos(&c, LteI64 { field, value }), [PORTRAIT]);
    let field = AspectRatioMilli;
    let value = "1778".into();
    assert_eq!(videos(&c, Eq { field, value }), [FULL_HD, DISAGREEING]);
    assert_eq!(videos(&c, IsUnknown { field: VideoCodec }), [NOT_READ]);
}

#[test]
fn media_fields_keep_unknown_conflict_and_not_applicable_apart() {
    use FieldPredicate::*;
    let c = catalog();
    let field = AttributeKey::DurationMs;
    let value = 0;
    assert_eq!(videos(&c, GteI64 { field, value }), [FULL_HD, PORTRAIT]);
    assert_eq!(videos(&c, HasConflict { field }), [DISAGREEING]);
    assert_eq!(videos(&c, IsUnknown { field }), [NOT_READ]);
    assert!(videos(&c, IsNotApplicable { field }).is_empty());

    let photos = |p| ids(&c, &ast(ContentType::Photos, Some(p)));
    assert_eq!(photos(IsNotApplicable { field }), [6]);
    assert!(photos(IsUnknown { field }).is_empty());
    let field = AttributeKey::Width;
    assert_eq!(photos(IsUnknown { field }), [6]);
    let archives = ids(
        &c,
        &ast(ContentType::Archives, Some(IsNotApplicable { field })),
    );
    assert_eq!(archives, [5]);
}

#[test]
fn media_sort_puts_unread_files_last() {
    let c = catalog();
    let mut query = ast(ContentType::Videos, None);
    query.sort_keys = vec![SortKey {
        field: AttributeKey::DurationMs,
        direction: SortDirection::Desc,
        null_ordering: NullOrdering::UnknownLast,
    }];
    let order = ids(&c, &query);
    assert_eq!(order[..2], [FULL_HD, PORTRAIT]);
}

#[test]
fn media_facet_thread_and_hierarchy_buckets_match_their_predicates() {
    let c = catalog();
    let response = c
        .compute_facets(
            &FacetQueryRequest {
                without_sizes: false,
                scope: QueryScope::FollowedGroups,
                content_type: Some(ContentType::Videos),
                member_selector: None,
                search_phrase: None,
                max_crosspost_groups: None,
                hide_known_incomplete: false,
                evaluated_at_utc_secs: 1_700_001_000,
                timezone_offset_secs: 0,
                dimensions: vec![
                    FacetDimension::ResolutionBucket,
                    FacetDimension::DurationBucket,
                    FacetDimension::AspectRatio,
                    FacetDimension::VideoCodec,
                    FacetDimension::FrameRate,
                    FacetDimension::AudioChannels,
                ],
                limit: None,
                offset: 0,
                sort_by: None,
                ascending: false,
                containing: None,
                within: vec![],
            },
            &[],
        )
        .unwrap();
    for group in &response.facets {
        let total: u64 = group.buckets.iter().map(|b| b.file_count).sum();
        assert_eq!(total, 4, "{:?}", group.dimension);
        for bucket in &group.buckets {
            let mut query = ast(ContentType::Videos, None);
            query.member_selector = bucket.predicate.clone();
            assert_eq!(
                ids(&c, &query).len() as u64,
                bucket.file_count,
                "{:?} {}",
                group.dimension,
                bucket.label
            );
        }
    }

    let nodes = c
        .query_thread_nodes(
            &ThreadNodesRequest {
                scope: QueryScope::FollowedGroups,
                content_type: Some(ContentType::Videos),
                member_selector: None,
                search_phrase: None,
                max_crosspost_groups: None,
                hide_known_incomplete: false,
                evaluated_at_utc_secs: 1_700_001_000,
                timezone_offset_secs: 0,
                levels: vec![ThreadLevelSpec {
                    key: ThreadGroupKey::VideoCodec,
                    sort_by: ThreadSortBy::Count,
                    direction: SortDirection::Desc,
                }],
                path: vec![],
                leaf_sort_keys: vec![],
                cursor: None,
                page_size: None,
                within: vec![],
            },
            &[],
        )
        .unwrap();
    assert_eq!(nodes.branches[0].label, "h264");
    assert_eq!(nodes.branches[0].file_count, 2);

    let request = compile_query(&ast(ContentType::Videos, None)).unwrap();
    let buckets = c
        .compute_hierarchy_buckets(&request, AttributeKey::VideoCodec, 10)
        .unwrap();
    assert_eq!(buckets[0].value.as_deref(), Some("h264"));
    assert_eq!(buckets[0].count, 2);
}
