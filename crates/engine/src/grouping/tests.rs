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
    let key = GroupKey::NumberedStem("alpine".into());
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
