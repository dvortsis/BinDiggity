use super::*;

fn file(name: &str, subject: &str) -> Evidence {
    Evidence {
        filename: Some(name.into()),
        subject: Some(subject.into()),
        sender: Some("alice".into()),
        ..Default::default()
    }
}

fn catalog(files: Vec<Evidence>) -> BTreeMap<FileId, Evidence> {
    files
        .into_iter()
        .enumerate()
        .map(|(i, f)| (FileId(i as i64 + 1), f))
        .collect()
}

#[test]
fn evidence_bridge_does_not_merge_incompatible_endpoints() {
    let files = catalog(vec![
        file("alpine_01.jpg", ""),
        file("alpine_02.jpg", "Aurora [1/2]"),
        file("image_03.jpg", "Aurora [2/2]"),
    ]);
    let grouped = group(&files, &BTreeMap::new(), 10);
    assert_eq!(
        grouped.groups.into_values().collect::<Vec<_>>(),
        [vec![FileId(1), FileId(2)]]
    );
    let mut conflicts = files;
    conflicts.get_mut(&FileId(1)).unwrap().collection_id = Some("A".into());
    conflicts.get_mut(&FileId(2)).unwrap().collection_id = Some("B".into());
    assert!(group(&conflicts, &BTreeMap::new(), 10).groups.is_empty());
}

#[test]
fn numeric_order_breaks_padding_ties_and_handles_long_numbers() {
    let names = [
        "twilight_001",
        "twilight_10",
        "twilight_01",
        "twilight_1",
        "twilight_2",
        "twilight_30000000000000000000000000000",
    ];
    let grouped = group(
        &catalog(names.iter().map(|n| file(n, "")).collect()),
        &BTreeMap::new(),
        6,
    );
    assert_eq!(
        grouped.groups.values().next().unwrap(),
        &[
            FileId(4),
            FileId(3),
            FileId(1),
            FileId(5),
            FileId(2),
            FileId(6)
        ]
    );
}

#[test]
fn abstains_on_weak_keys_and_defers_oversized_blocks() {
    let files = catalog(vec![
        file("image_001.jpg", "photo [1/2]"),
        file("image_002.jpg", "photo [2/2]"),
        file("", ""),
        file("", ""),
    ]);
    assert!(group(&files, &BTreeMap::new(), 10).groups.is_empty());
    let files = catalog(
        (0..100)
            .map(|_| file("", "Midnight Aurora (1/100)"))
            .collect(),
    );
    let grouped = group(&files, &BTreeMap::new(), 3);
    assert!(grouped.groups.is_empty());
    assert_eq!(
        grouped.deferred.values().copied().collect::<Vec<_>>(),
        [100]
    );
}

#[test]
fn locks_and_rejections_survive_new_evidence_and_deferral() {
    let files = catalog(
        (1..=4)
            .map(|i| file(&format!("alpine_{i}.jpg"), ""))
            .collect(),
    );
    let key = GroupKey::SenderStem("alice".into(), "alpine".into());
    let mut previous = BTreeMap::from([(
        key.clone(),
        PreviousGroup {
            members: vec![FileId(3), FileId(1)],
            rejected: BTreeSet::from([FileId(2)]),
            sequence_locked: true,
            kept: false,
            membership_locked: false,
        },
    )]);
    assert_eq!(
        group(&files, &previous, 4).groups[&key],
        [FileId(3), FileId(1), FileId(4)]
    );
    assert_eq!(
        group(&files, &previous, 2).groups[&key],
        [FileId(3), FileId(1)]
    );
    previous.get_mut(&key).unwrap().membership_locked = true;
    assert_eq!(
        group(&BTreeMap::new(), &previous, 4).groups[&key],
        [FileId(3), FileId(1)]
    );
}

#[test]
fn subject_sender_filename_and_explicit_profiles() {
    let mut files = catalog(vec![
        file("image_001.jpg", "Northern lights [02/02]"),
        file("image_005.jpg", "Northern lights [1/2]"),
        file("orion.jpg", ""),
        file("orion.jpg", ""),
    ]);
    let groups = group(&files, &BTreeMap::new(), 4).groups;
    assert_eq!(
        groups[&GroupKey::Subject("northern lights/2".into())],
        [FileId(2), FileId(1)]
    );
    assert_eq!(
        groups[&GroupKey::SenderFilename("alice".into(), "orion.jpg".into())],
        [FileId(3), FileId(4)]
    );
    for f in files.values_mut() {
        f.collection_id = Some("Opaque-ID".into());
    }
    let groups = group(&files, &BTreeMap::new(), 4).groups;
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[&GroupKey::Collection("Opaque-ID".into())].len(), 4);
}

#[test]
fn group_key_encode_decode_round_trips_all_variants() {
    let keys = [
        GroupKey::Collection("Coll:123/abc".into()),
        GroupKey::SenderTitle("alice".into(), "f 104/64".into()),
        GroupKey::StemAndSubject("alpine".into(), "alpine/3".into()),
        GroupKey::SenderStem("alice: \"a\"".into(), "alpine sunset".into()),
        GroupKey::NumberedStem("alpine sunset".into()),
        GroupKey::Subject("aurora borealis/12".into()),
        GroupKey::SenderFilename("alice:col@example.test".into(), "a\"b:c.jpg".into()),
    ];
    for key in keys {
        let encoded = key.encode();
        assert_eq!(GroupKey::decode(&encoded), Some(key));
    }
    assert_eq!(GroupKey::decode("manual:42"), None);
    assert_eq!(GroupKey::decode("unknown:foo"), None);
}

/// Sizes of the groups, for files given as sender, filename and subject.
fn sizes(files: &[(&str, String, String)]) -> Vec<usize> {
    let files = catalog(
        files
            .iter()
            .map(|(sender, name, subject)| Evidence {
                sender: Some((*sender).into()),
                ..file(name, subject)
            })
            .collect(),
    );
    let groups = group(&files, &BTreeMap::new(), 1_000).groups;
    groups.values().map(Vec::len).collect()
}

#[test]
fn short_names_are_titles_when_something_supports_them() {
    let post = |title: &str| -> Vec<_> {
        ["tf-104g_2.jpg", "x7b.jpg", "0001.jpg"]
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let subject = title.replace('#', &(i + 1).to_string()) + " - " + name;
                ("ann", (*name).to_owned(), subject)
            })
            .collect()
    };
    for title in ["f-104 - file 0# of 64", "a-10 [#/64]", "f-16", "xy (#/9)"] {
        assert_eq!(sizes(&post(title)), [3], "{title}");
    }
    for title in [
        "re: photo # of 9",
        "[#/9]",
        "xy",
        "1024x768",
        "image 12",
        "57 kb",
    ] {
        assert!(sizes(&post(title)).is_empty(), "{title}");
    }
}

#[test]
fn the_title_in_a_quoted_filename_names_the_post() {
    let post = |title: &str, total: u32| -> Vec<_> {
        ["4pwqa9p", "zx81", "00017", "k2"]
            .iter()
            .enumerate()
            .map(|(i, id)| {
                let name = format!("found online - {title} - {id}.jpg");
                let subject = format!("[{:02}/{total}] \"{name}\"", i + 1);
                ("ann", name, subject)
            })
            .collect()
    };
    let mut files = post("norman rockwell", 18);
    files.extend(post("edgar degas", 18));
    assert_eq!(sizes(&files), [4, 4]);
}

#[test]
fn filenames_alone_do_not_join_different_senders() {
    let named = |sender: &'static str, name: &str| (sender, name.to_owned(), format!("\"{name}\""));
    let files = [
        named("ann", "tower1.jpg"),
        named("ann", "tower2.jpg"),
        named("bob", "tower31.jpg"),
        named("bob", "tower32.jpg"),
        named("cid", "tower7.jpg"),
        named("ann", "maxresdefault.jpg"),
        named("ann", "maxresdefault.jpg"),
        named("ann", "maxresdefault1.jpg"),
    ];
    assert_eq!(sizes(&files), [2, 2]);
    // The volumes of one archive can have a sender each.
    let volumes = [
        named("ann", "tower.part1.rar"),
        named("bob", "tower.part2.rar"),
        named("cid", "tower.part3.rar"),
        named("ann", "test2.nzb"),
        named("bob", "test4.nzb"),
        named("ann", "tower1.rar"),
        named("bob", "tower2.rar"),
    ];
    assert_eq!(sizes(&volumes), [3]);
    // The same title and count in the subject are enough.
    let counted =
        |sender: &'static str, n: u32| (sender, format!("tower{n}.jpg"), format!("Tower [{n}/3]"));
    let files = [counted("ann", 1), counted("bob", 2), counted("cid", 3)];
    assert_eq!(sizes(&files), [3]);
}
