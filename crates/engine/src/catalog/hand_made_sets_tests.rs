use super::*;
use crate::catalog::CatalogReadRepository as _;
use crate::catalog::auto_grouping::tests::{Fixture, LLOYD, set};

fn ids(files: &[i64]) -> Vec<FileId> {
    files.iter().map(|&id| FileId(id)).collect()
}

#[test]
fn chosen_files_stay_together_and_return_when_the_set_ends() {
    let mut fx = Fixture::new("hand-made");
    let garden = fx.post("garden party", &["1.jpg", "2.jpg", "3.jpg", "10.jpg"]);
    let trains = fx.post("steam trains", &["a.jpg", "b.jpg"]);
    fx.group(1_000);
    let before = fx.sets();
    assert_eq!(before.len(), 2);

    let chosen = ids(&[garden[3], trains[0], garden[1], garden[1]]);
    let (made, _) = fx
        .db
        .create_set(&chosen, Some("  Best of  "), Some(" My sets "))
        .unwrap();
    let tag: String = (fx.db.checkout_reader().unwrap())
        .query_row(
            "SELECT set_tag FROM sets WHERE set_id=?",
            [made.get()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(tag, "My sets");
    // A set of one file ends. The chosen ones follow their names.
    assert_eq!(
        fx.titles(),
        [
            set(
                "Best of",
                &format!("{},{},{}", garden[1], garden[3], trains[0])
            ),
            set("garden party", &format!("{},{}", garden[0], garden[2])),
        ]
    );
    // Neither new files nor a full refresh change what the user chose.
    let late = fx.post("garden party", &["4.jpg"]);
    fx.group(1_000);
    fx.db.refresh_grouping(ContentType::Photos, 1_000).unwrap();
    let titles = fx.titles();
    assert_eq!(
        titles[0].1,
        format!("{},{},{}", garden[1], garden[3], trains[0])
    );
    assert_eq!(
        titles[1].1,
        format!("{},{},{}", garden[0], garden[2], late[0])
    );

    let place = fx.db.sets_of_file(FileId(garden[3])).unwrap();
    assert_eq!(place.len(), 1);
    assert!(place[0].hand_made && place[0].set_id == made);
    assert_eq!((place[0].position, place[0].files), (2, 3));
    let place = fx.db.sets_of_file(FileId(late[0])).unwrap();
    assert!(!place[0].hand_made);
    assert!(
        fx.db.dissolve_set(place[0].set_id).is_err(),
        "found automatically"
    );

    fx.db.dissolve_set(made).unwrap();
    let all = format!(
        "{},{},{},{},{}",
        garden[0], garden[1], garden[2], late[0], garden[3]
    );
    let after = fx.sets();
    assert_eq!(after.len(), 2);
    assert!(after.iter().any(|(.., files)| *files == all));
    assert!(
        after
            .iter()
            .any(|(.., files)| *files == before[1].2 || *files == before[0].2)
    );
    assert!(fx.db.dissolve_set(made).is_err());
    fx.close();
}

#[test]
fn files_can_be_added_to_any_set_and_removed_ones_can_come_back() {
    let mut fx = Fixture::new("hand-added");
    let garden = fx.post("garden party", &["1.jpg", "2.jpg", "5.jpg"]);
    let other = fx.add("photos", LLOYD, "other - 3.jpg", "3.jpg");
    fx.group(1_000);
    let auto = fx.set_of(garden[0]);
    fx.db.reject_set_member(auto, FileId(garden[1])).unwrap();
    let (added, _) = fx
        .db
        .add_set_members(auto, &ids(&[garden[1], other, garden[0]]))
        .unwrap();
    assert_eq!(added, 2);
    let members = |fx: &Fixture| fx.titles()[0].1.clone();
    let mut now = members(&fx)
        .split(',')
        .map(str::to_owned)
        .collect::<Vec<_>>();
    now.sort();
    let mut all: Vec<_> = garden.iter().chain([&other]).map(i64::to_string).collect();
    all.sort();
    assert_eq!(now, all);
    fx.db.refresh_grouping(ContentType::Photos, 1_000).unwrap();
    assert_eq!(members(&fx).split(',').count(), 4, "a refresh keeps them");

    // In a set that the user arranged, more files come last.
    let arranged = ids(&[garden[2], other, garden[0], garden[1]]);
    fx.db.reorder_set_members(auto, &arranged).unwrap();
    let more = fx.add("photos", "someone", "0.jpg", "0.jpg");
    fx.db.add_set_members(auto, &ids(&[more])).unwrap();
    let order = [garden[2], other, garden[0], garden[1], more].map(|id| id.to_string());
    assert_eq!(members(&fx), order.join(","));
    fx.close();
}

#[test]
fn a_set_takes_its_title_from_the_files_and_refuses_mixed_kinds() {
    let mut fx = Fixture::new("hand-refused");
    let garden = fx.post("garden party", &["1.jpg", "2.jpg"]);
    let clip = fx.add("videos", LLOYD, "garden party - 1.mp4", "1.mp4");
    let (made, _) = fx.db.create_set(&ids(&garden), None, None).unwrap();
    assert_eq!(fx.titles()[0].0, "garden party");
    let revision = fx.db.current_publication_meta().unwrap();
    for result in [
        fx.db.create_set(&ids(&[garden[0], clip]), None, None).err(),
        fx.db.create_set(&[], None, None).err(),
        fx.db.create_set(&ids(&[999]), None, None).err(),
        fx.db.add_set_members(made, &ids(&[clip])).err(),
        fx.db.add_set_members(SetId(999), &ids(&garden)).err(),
    ] {
        assert!(matches!(result, Some(ContractError::InvalidQuery(_))));
    }
    assert_eq!(fx.db.current_publication_meta().unwrap(), revision);

    // A file can be in several sets that the user made.
    let (second, _) = fx
        .db
        .create_set(&ids(&garden[..1]), Some("Second"), None)
        .unwrap();
    let sets = fx.db.sets_of_file(FileId(garden[0])).unwrap();
    assert_eq!(
        sets.iter().map(|s| s.set_id).collect::<Vec<_>>(),
        [made, second]
    );
    // A hidden file is not counted and has no place.
    fx.db.record_personal_hide(FileId(garden[0])).unwrap();
    assert!(fx.db.sets_of_file(FileId(garden[0])).unwrap().is_empty());
    let left = fx.db.sets_of_file(FileId(garden[1])).unwrap();
    assert_eq!((left[0].position, left[0].files), (1, 1));
    fx.close();
}
