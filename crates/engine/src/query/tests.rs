use super::*;
use bindiggity_oracle::{
    AttrValue, OracleCatalog, OracleFile, OracleSet, OracleSetMatch, evaluate_sets_oracle,
};
use proptest::prelude::*;
use rusqlite::params;

fn ast() -> QueryAst {
    QueryAst {
        semantic_version: 1,
        content_type: ContentType::Photos,
        projection: Projection::Sets,
        scope: QueryScope::FollowedGroups,
        set_gate: None,
        member_selector: None,
        hierarchy_keys: vec![],
        sort_keys: vec![],
        include_singletons_in_sets: true,
        hide_known_incomplete: false,
        evaluated_at_utc_secs: 1_700_000_000,
        timezone_offset_secs: 0,
        page_size: 50,
    }
}

fn eq(field: AttributeKey, value: &str) -> MemberExpr {
    MemberExpr::Leaf(FieldPredicate::Eq {
        field,
        value: value.into(),
    })
}

fn known(value: &str) -> AttrValue {
    AttrValue::Known(value.into())
}

fn fixture() -> OracleCatalog {
    let file = |id, sender, extension, size_bytes, tags, hidden| OracleFile {
        file_id: FileId(id),
        content_type: ContentType::Photos,
        sender: known(sender),
        extension: known(extension),
        size_bytes,
        tags,
        hidden,
        blocked: false,
    };
    let set = |id, tags, ids: &[i64]| OracleSet {
        set_id: SetId(id),
        content_type: ContentType::Photos,
        tags,
        member_file_ids: ids.iter().copied().map(FileId).collect(),
    };
    OracleCatalog {
        files: vec![
            file(1, "A", "JPG", Some(10), Some(vec![]), false),
            file(2, "B", "PNG", Some(20), Some(vec!["tag1".into()]), false),
            file(3, "A", "PNG", None, None, true),
            file(4, "A", "PNG", Some(30), Some(vec![]), false),
        ],
        sets: vec![
            set(1, vec![], &[1, 2, 3]),
            set(2, vec!["favorite".into()], &[2, 4]),
            set(3, vec![], &[3]),
        ],
    }
}

fn observation<'a>(
    val: &'a AttrValue,
    field: AttributeKey,
    facts: &mut FileFacts,
) -> Option<&'a str> {
    match val {
        AttrValue::Known(v) => return Some(v),
        AttrValue::Unknown => (),
        AttrValue::Conflict => facts.conflicts.push(field),
        AttrValue::NotApplicable => facts.not_applicable.push(field),
    }
    None
}

fn load(cat: &OracleCatalog) -> (Connection, QueryInputs<'static>) {
    let db = Connection::open_in_memory().unwrap();
    crate::catalog::senders::register(&db).unwrap();
    db.execute_batch("PRAGMA foreign_keys=ON").unwrap();
    db.execute_batch(include_str!("../../../../migrations/0001_init.sql"))
        .unwrap();
    db.execute_batch(
        "INSERT INTO provider_endpoints VALUES(1,'test','local',119,'starttls','primary',1,1);
        INSERT INTO newsgroups VALUES(1,'fixture',1);
        INSERT INTO numbering_epochs VALUES(1,1,1,1,'active',0);",
    )
    .unwrap();
    let mut inputs = QueryInputs::default();
    for f in &cat.files {
        let id = f.file_id.get();
        let facts = inputs.facts.entry(f.file_id).or_default();
        facts.tags.clone_from(&f.tags);
        let sender = observation(&f.sender, AttributeKey::Sender, facts);
        let ext = observation(&f.extension, AttributeKey::Extension, facts);
        db.execute(
            "INSERT INTO files(file_id,content_type,normalized_sender,extension,known_bytes,
            completeness,availability,created_revision) VALUES(?,?,?,?,?,'unknown','unknown',1)",
            params![id, content_name(f.content_type), sender, ext, f.size_bytes],
        )
        .unwrap();
        db.execute(
            "INSERT INTO articles(article_id,raw_subject) VALUES(?,'fixture')",
            [id],
        )
        .unwrap();
        db.execute("INSERT INTO file_segments(file_id,article_id,part_number,range_start,range_end) VALUES(?1,?1,1,0,0)",[id]).unwrap();
        db.execute("INSERT INTO article_locations(article_id,epoch_id,article_number,observed_at_utc) VALUES(?1,1,?1,0)",[id]).unwrap();
        for (enabled, axis) in [(f.hidden, "hide"), (f.blocked, "block")] {
            if enabled {
                db.execute("INSERT INTO policy_rules(axis,target_kind,target_id) VALUES(?,'logical_file',?)",
                params![axis,id]).unwrap();
            }
        }
    }
    for s in &cat.sets {
        db.execute(
            "INSERT INTO sets(set_id,content_type,set_tag,created_revision) VALUES(?,?,?,1)",
            params![s.set_id.get(), content_name(s.content_type), s.tags.first()],
        )
        .unwrap();
        for (ordinal, id) in s.member_file_ids.iter().enumerate() {
            db.execute(
                "INSERT INTO set_members(set_id,file_id,ordinal,origin) VALUES(?,?,?,'inferred')",
                params![s.set_id.get(), id.get(), ordinal as i64],
            )
            .unwrap();
        }
    }
    (db, inputs)
}

fn matches(db: &Connection, ast: &QueryAst, inputs: &QueryInputs<'_>) -> Vec<OracleSetMatch> {
    let request = compile_with_inputs(ast, inputs).unwrap();
    execute(db, &request, |row| {
        let ids = |col: &str| -> rusqlite::Result<Vec<FileId>> {
            let csv: Option<String> = row.get(col)?;
            Ok(csv
                .iter()
                .flat_map(|s| s.split(','))
                .map(|s| FileId(s.parse().unwrap()))
                .collect())
        };
        Ok(OracleSetMatch {
            set_id: SetId(row.get("set_id")?),
            total_authorized: row.get::<_, u32>("total_authorized_count")? as usize,
            eligible_ids: ids("eligible_ids")?,
            matching_ids: ids("matching_ids")?,
        })
    })
    .unwrap()
}

#[test]
fn reference_fixture_and_unknown_policy_variants() {
    use AttributeKey::*;
    use SetGateExpr::*;
    let a = eq(Sender, "A");
    let png = eq(Extension, "PNG");
    let both = MemberExpr::And(vec![a.clone(), png.clone()]);
    let none = MemberExpr::Leaf(FieldPredicate::NoneInCollection {
        field: SetTag,
        value: "tag1".into(),
    });
    let mut cat = fixture();
    for variant in 0..3 {
        if variant == 1 {
            cat.files[2].hidden = false;
            cat.files[2].sender = AttrValue::Unknown;
        } else if variant == 2 {
            cat.files[2].blocked = true;
        }
        let (db, inputs) = load(&cat);
        for (gate, selector) in [
            (AnyMember(both.clone()), Some(both.clone())),
            (
                And(vec![AnyMember(a.clone()), AnyMember(png.clone())]),
                None,
            ),
            (AllMembersNonEmpty(eq(Extension, "JPG")), None),
            (Not(Box::new(AnyMember(a.clone()))), None),
            (NoneMembers(a.clone()), Some(none.clone())),
            (
                Or(vec![SetTagEq("favorite".into()), AnyMember(a.clone())]),
                Some(png.clone()),
            ),
            (AnyMember(none.clone()), Some(none.clone())),
            (Not(Box::new(AnyMember(none.clone()))), None),
            (
                AllMembersNonEmpty(MemberExpr::And(vec![])),
                Some(MemberExpr::Not(Box::new(none.clone()))),
            ),
        ] {
            let query = QueryAst {
                set_gate: Some(gate),
                member_selector: selector,
                ..ast()
            };
            assert_eq!(
                matches(&db, &query, &inputs),
                evaluate_sets_oracle(&cat, &query),
                "{query:?}"
            );
        }
    }
}

fn attr(n: u8, first: &str, second: &str) -> AttrValue {
    match n % 5 {
        0 => AttrValue::Unknown,
        1 => AttrValue::Conflict,
        2 => AttrValue::NotApplicable,
        3 => known(first),
        _ => known(second),
    }
}

fn catalog_strategy() -> impl Strategy<Value = OracleCatalog> {
    let file = (
        0u8..5,
        0u8..5,
        0u8..3,
        proptest::option::of(0i64..100),
        0u8..4,
        0u8..4,
        0u8..3,
    );
    (
        prop::collection::vec(file, 1..10),
        prop::collection::vec((any::<u16>(), any::<bool>(), 0u8..3, any::<bool>()), 1..7),
    )
        .prop_map(|(files, sets)| {
            let ty = |n| {
                if n == 0 {
                    ContentType::Videos
                } else {
                    ContentType::Photos
                }
            };
            let files: Vec<_> = files
                .into_iter()
                .enumerate()
                .map(|(i, (s, e, t, size, h, b, k))| OracleFile {
                    file_id: FileId(i as i64 + 1),
                    content_type: ty(k),
                    sender: attr(s, "A", "B"),
                    extension: attr(e, "JPG", "PNG"),
                    size_bytes: size,
                    tags: match t {
                        0 => None,
                        1 => Some(vec![]),
                        _ => Some(vec!["tag1".into()]),
                    },
                    hidden: h == 0,
                    blocked: b == 0,
                })
                .collect();
            let sets = sets
                .into_iter()
                .enumerate()
                .map(|(i, (mask, tag, k, reverse))| {
                    let mut members: Vec<_> = files
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| mask & (1 << i) != 0)
                        .map(|(_, f)| f.file_id)
                        .collect();
                    if reverse {
                        members.reverse();
                    }
                    OracleSet {
                        set_id: SetId(i as i64 + 1),
                        content_type: ty(k),
                        tags: if tag { vec!["favorite".into()] } else { vec![] },
                        member_file_ids: members,
                    }
                })
                .collect();
            OracleCatalog { files, sets }
        })
}

fn member_strategy() -> impl Strategy<Value = MemberExpr> {
    use AttributeKey::*;
    let leaf = prop_oneof![
        Just(eq(Sender, "A")),
        Just(eq(Extension, "PNG")),
        Just(eq(SetTag, "tag1")),
        Just(MemberExpr::Leaf(FieldPredicate::IsUnknown {
            field: Sender
        })),
        Just(MemberExpr::Leaf(FieldPredicate::IsUnknown {
            field: SizeBytes
        })),
        Just(MemberExpr::Leaf(FieldPredicate::NoneInCollection {
            field: SetTag,
            value: "tag1".into()
        })),
        Just(MemberExpr::Leaf(FieldPredicate::NoneInCollection {
            field: Extension,
            value: "JPG".into()
        }))
    ];
    leaf.prop_recursive(3, 24, 3, |m| {
        prop_oneof![
            m.clone().prop_map(|e| MemberExpr::Not(Box::new(e))),
            prop::collection::vec(m.clone(), 0..4).prop_map(MemberExpr::And),
            prop::collection::vec(m, 0..4).prop_map(MemberExpr::Or)
        ]
    })
}

fn query_strategy() -> impl Strategy<Value = QueryAst> {
    use SetGateExpr::*;
    let gate = prop_oneof![
        Just(SetTagEq("favorite".into())),
        member_strategy().prop_map(AnyMember),
        member_strategy().prop_map(AllMembersNonEmpty),
        member_strategy().prop_map(NoneMembers)
    ]
    .prop_recursive(2, 16, 3, |g| {
        prop_oneof![
            g.clone().prop_map(|v| Not(Box::new(v))),
            prop::collection::vec(g.clone(), 0..3).prop_map(And),
            prop::collection::vec(g, 0..3).prop_map(Or)
        ]
    });
    (
        proptest::option::of(gate),
        proptest::option::of(member_strategy()),
        any::<bool>(),
    )
        .prop_map(|(set_gate, member_selector, photo)| QueryAst {
            set_gate,
            member_selector,
            content_type: if photo {
                ContentType::Photos
            } else {
                ContentType::Videos
            },
            ..ast()
        })
}

proptest! {
    #[test]
    fn sqlite_agrees_with_oracle(cat in catalog_strategy(), query in query_strategy()) {
        let (db,inputs) = load(&cat);
        prop_assert_eq!(matches(&db,&query,&inputs),evaluate_sets_oracle(&cat,&query));
    }
}

fn file_ids(db: &Connection, query: &QueryAst, inputs: &QueryInputs<'_>) -> Vec<i64> {
    execute(db, &compile_with_inputs(query, inputs).unwrap(), |row| {
        row.get("file_id")
    })
    .unwrap()
}

#[test]
fn branch_refinement_never_requalifies_all_or_changes_eligibility() {
    let cat = fixture();
    let (db, mut inputs) = load(&cat);
    let branch = eq(AttributeKey::Sender, "A");
    inputs.branch = Some(&branch);
    let mut query = QueryAst {
        set_gate: Some(SetGateExpr::AllMembersNonEmpty(eq(
            AttributeKey::Extension,
            "PNG",
        ))),
        ..ast()
    };
    let rows = matches(&db, &query, &inputs);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].eligible_ids, [FileId(2), FileId(4)]);
    assert_eq!(rows[0].matching_ids, [FileId(4)]);
    query.set_gate = Some(SetGateExpr::AllMembersNonEmpty(branch.clone()));
    assert!(matches(&db, &query, &inputs).is_empty());
    query.projection = Projection::Files;
    assert!(file_ids(&db, &query, &inputs).is_empty());
}

#[test]
fn deterministic_multikey_null_order_and_stable_id() {
    let mut cat = fixture();
    cat.files[2].hidden = false;
    cat.files[1].size_bytes = Some(10);
    cat.files[1].extension = known("JPG");
    cat.files[3].size_bytes = Some(10);
    let (db, inputs) = load(&cat);
    let mut query = QueryAst {
        projection: Projection::Files,
        sort_keys: vec![
            SortKey {
                field: AttributeKey::SizeBytes,
                direction: SortDirection::Desc,
                null_ordering: NullOrdering::UnknownLast,
            },
            SortKey {
                field: AttributeKey::Extension,
                direction: SortDirection::Desc,
                null_ordering: NullOrdering::UnknownFirst,
            },
        ],
        ..ast()
    };
    assert_eq!(file_ids(&db, &query, &inputs), [4, 1, 2, 3]);
    query.sort_keys[0].null_ordering = NullOrdering::UnknownFirst;
    assert_eq!(file_ids(&db, &query, &inputs), [3, 4, 1, 2]);
    query.projection = Projection::Sets;
    query.sort_keys[0].field = AttributeKey::SetTag;
    assert_eq!(
        matches(&db, &query, &inputs)
            .iter()
            .map(|m| m.set_id)
            .collect::<Vec<_>>(),
        [SetId(3), SetId(1), SetId(2)]
    );
}

#[test]
fn rejects_unknown_versions_and_binds_fts_and_predicate_literals() {
    let mut query = QueryAst {
        semantic_version: 2,
        ..ast()
    };
    assert!(matches!(
        compile_query(&query),
        Err(ContractError::InvalidQuery(_))
    ));
    query.semantic_version = 1;
    let (db, mut inputs) = load(&fixture());
    db.execute_batch("INSERT INTO files_fts(files_fts) VALUES('rebuild')")
        .unwrap();
    query.projection = Projection::Files;
    inputs.search_phrase = Some("A");
    assert_eq!(file_ids(&db, &query, &inputs), [1, 4]);
    inputs.search_phrase = Some("a\" OR sender:*");
    assert!(file_ids(&db, &query, &inputs).is_empty());
    inputs.search_phrase = None;
    let literal = "A' OR 1=1 --";
    query.member_selector = Some(eq(AttributeKey::Sender, literal));
    assert!(!compile_query(&query).unwrap().sql.contains(literal));
    assert!(file_ids(&db, &query, &inputs).is_empty());
}

/// Four files: a sender that is not known, and names in mixed case.
fn text_fixture() -> Connection {
    let (db, _) = load(&fixture());
    db.execute_batch(
        "UPDATE policy_rules SET enabled=0;
         UPDATE files SET normalized_sender=NULL WHERE file_id=4;
         UPDATE files SET display_filename='IMG_0042.JPG',normalized_subject='beach day (1/3)' WHERE file_id=1;
         UPDATE files SET display_filename='img_0043.jpg',normalized_subject='beach party 100% new' WHERE file_id=2;
         UPDATE files SET display_filename='Draft*.png',normalized_subject='holiday notes' WHERE file_id=3;
         UPDATE files SET display_filename='map.png' WHERE file_id=4;",
    )
    .unwrap();
    db
}

fn files_matching(db: &Connection, selector: MemberExpr) -> Result<Vec<i64>, ContractError> {
    let query = QueryAst {
        projection: Projection::Files,
        member_selector: Some(selector),
        ..ast()
    };
    let request = compile_query(&query)?;
    let mut ids = execute(db, &request, |r| r.get::<_, i64>("file_id")).unwrap();
    ids.sort_unstable();
    Ok(ids)
}

#[test]
fn matches_finds_patterns_and_combines_with_and_or_not() {
    use AttributeKey::*;
    let db = text_fixture();
    let find = |expr| files_matching(&db, expr).unwrap();
    let text = |field, value: &str| {
        MemberExpr::Leaf(FieldPredicate::Matches {
            field,
            value: value.into(),
        })
    };
    let not = |expr| MemberExpr::Not(Box::new(expr));
    assert_eq!(find(text(Filename, "img*jpg")), [1, 2]);
    assert_eq!(find(text(Filename, "img_004?.jpg")), [1, 2]);
    assert_eq!(find(text(Filename, "draft\\*")), [3]);
    assert_eq!(find(text(Subject, "100%")), [2]);
    assert_eq!(find(text(Subject, "day (1/3)")), [1]);
    assert_eq!(
        find(MemberExpr::Or(vec![
            text(Subject, "holiday"),
            MemberExpr::And(vec![text(Subject, "beach"), not(text(Subject, "party"))]),
        ])),
        [1, 3]
    );
    // A file without a sender neither matches nor fails to match, as with every other condition.
    let sender = text(Sender, "a");
    assert_eq!(find(sender.clone()), [1, 3]);
    assert_eq!(find(not(sender.clone())), [2]);
    // The filter of the screens names unknown values, so that leaving out a sender keeps the file.
    let known = MemberExpr::And(vec![
        not(MemberExpr::Leaf(FieldPredicate::IsUnknown {
            field: Sender,
        })),
        sender,
    ]);
    assert_eq!(find(known.clone()), [1, 3]);
    assert_eq!(find(not(known)), [2, 4]);
}

/// Saved searches and rules hold `contains`, and must keep their meaning beside `matches`.
#[test]
fn contains_stays_literal_and_case_sensitive() {
    let db = text_fixture();
    let find = |value: &str| {
        let json = format!(
            r#"{{"node":"leaf","value":{{"op":"contains","field":"filename","value":"{value}"}}}}"#
        );
        let expr = serde_json::from_str::<MemberExpr>(&json).unwrap();
        assert_eq!(serde_json::to_string(&expr).unwrap(), json);
        files_matching(&db, expr).unwrap()
    };
    assert_eq!(find("img"), [2]);
    assert_eq!(find("IMG"), [1]);
    assert_eq!(find("*"), [3]);
    assert_eq!(find("i*g"), [0; 0]);
    assert_eq!(find("?"), [0; 0]);
}

#[test]
fn matches_refuses_other_fields_and_costly_patterns() {
    let db = text_fixture();
    let leaf = |field, value: String| MemberExpr::Leaf(FieldPredicate::Matches { field, value });
    let subject = |value: &str| leaf(AttributeKey::Subject, value.into());
    for selector in [
        leaf(AttributeKey::SizeBytes, "1".into()),
        leaf(AttributeKey::GroupName, "test".into()),
        subject("*"),
        subject(&"a*".repeat(40)),
        subject(&"x".repeat(5000)),
        MemberExpr::Or(vec![subject("x"); pattern::MAX_PATTERNS + 1]),
        MemberExpr::Not(Box::new(subject("**"))),
    ] {
        assert!(matches!(
            files_matching(&db, selector.clone()),
            Err(ContractError::InvalidQuery(_))
        ));
        // A rule is refused when it is made, not later when it is applied.
        let json = serde_json::to_string(&selector).unwrap();
        assert!(crate::policies::parse_predicate_rule(&json).is_err());
        let gate = QueryAst {
            set_gate: Some(SetGateExpr::AnyMember(selector)),
            ..ast()
        };
        assert!(compile_query(&gate).is_err());
    }
}

#[test]
fn listing_by_index_finds_the_files_that_a_check_of_each_file_finds() {
    use AttributeKey::*;
    let folder = std::env::temp_dir().join(format!("bindiggity_index_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&folder).unwrap();
    let catalog = crate::catalog::SqliteCatalog::open(&folder).unwrap();
    let db = &catalog.lock().unwrap().conn;
    let mut id = 0;
    for kind in ["photos", "videos", "archives", "unidentified"] {
        for sender in [Some("A"), Some("a"), Some("B"), None] {
            for (name, extension) in [(Some("one.jpg"), Some("jpg")), (Some("two"), None)] {
                id += 1;
                db.execute(
                    "INSERT INTO files(file_id,content_type,normalized_sender,normalized_subject,
                       display_filename,extension,completeness,availability,created_revision)
                     VALUES(?,?,?,?,?,?,'unknown','unknown',1)",
                    params![id, kind, sender, name, name, extension],
                )
                .unwrap();
            }
        }
    }
    let and = |all: &[&MemberExpr]| MemberExpr::And(all.iter().copied().cloned().collect());
    let or = |any: &[&MemberExpr]| MemberExpr::Or(any.iter().copied().cloned().collect());
    let not = |one: &MemberExpr| MemberExpr::Not(Box::new(one.clone()));
    let (a, jpg) = (eq(Sender, "A"), eq(Extension, "jpg"));
    let (name, subject) = (eq(Filename, "two"), eq(Subject, "one.jpg"));
    let contains = MemberExpr::Leaf(FieldPredicate::Contains {
        field: Sender,
        value: "b".into(),
    });
    // SQLite limits how many statements can be combined, and how deep.
    let many = |n: usize, last: &MemberExpr, one: &dyn Fn(String) -> MemberExpr| {
        let others = (1..n).map(|i| one(format!("sender {i}")));
        MemberExpr::Or(others.chain([last.clone()]).collect())
    };
    let sender = |value: String| eq(Sender, &value);
    let pair = |value: String| and(&[&eq(Sender, &value), &jpg]);
    let deep = |inner: &MemberExpr| {
        (0..20).fold(inner.clone(), |e, _| {
            or(&[&and(&[&e, &or(&[&jpg, &a])]), &name])
        })
    };
    let mut found = 0;
    for expr in [
        many(900, &a, &sender),
        many(600, &and(&[&a, &jpg]), &pair),
        many(600, &contains, &sender),
        and(&[&many(600, &a, &pair), &jpg]),
        many(600, &and(&[&contains, &jpg]), &sender),
        or(&[
            &many(450, &a, &sender),
            &many(450, &name, &|v| eq(Subject, &v)),
        ]),
        MemberExpr::And(vec![a.clone(); 600]),
        deep(&a),
        deep(&contains),
        a.clone(),
        jpg.clone(),
        name.clone(),
        subject.clone(),
        contains.clone(),
        eq(Sender, "nobody"),
        not(&a),
        and(&[&a, &jpg]),
        and(&[&contains, &jpg]),
        and(&[&not(&a), &jpg]),
        or(&[&a, &name]),
        or(&[&and(&[&a, &jpg]), &name, &a]),
        and(&[&or(&[&a, &name]), &or(&[&jpg, &subject])]),
        and(&[&and(&[&a, &contains]), &jpg]),
        // One of the two has no index, after a value was bound for the other.
        or(&[&a, &contains]),
        and(&[&or(&[&a, &contains]), &subject]),
        or(&[&and(&[&a, &jpg]), &and(&[&contains, &name])]),
        and(&[]),
        or(&[]),
    ] {
        let list = |only| predicate_matching_file_ids(db, &expr, only).unwrap();
        let each: Vec<_> = (1..=id).flat_map(|id| list(Some(FileId(id)))).collect();
        assert_eq!(list(None), each, "{expr:?}");
        found += each.len();
    }
    assert!(found > 50, "{found}");

    let mixed = or(&[&and(&[&contains, &jpg]), &a, &name]);
    for (expr, all) in [
        (many(900, &a, &sender), false),
        (mixed, false),
        (and(&[&contains, &a]), false),
        (contains.clone(), true),
    ] {
        let mut c = Compiler::default();
        let sql = format!(
            "EXPLAIN QUERY PLAN {}",
            predicate_selection(&mut c, &expr, None)
        );
        let mut statement = db.prepare(&sql).unwrap();
        let steps = statement
            .query_map(params_from_iter(sql_values(&c.params)), |r| r.get(3))
            .unwrap()
            .collect::<Result<Vec<String>, _>>()
            .unwrap();
        let whole = |step: &&String| step.starts_with("SCAN raw") || *step == "SCAN files";
        assert_eq!(steps.iter().any(|s| whole(&s)), all, "{steps:#?}");
    }
    let _ = std::fs::remove_dir_all(folder);
}
