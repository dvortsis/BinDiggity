use super::*;
use crate::catalog::{
    browse_tests::{catalog, sql},
    test_support::count,
};

/// The counts as SQL makes them from all posts.
fn expected(cat: &SqliteCatalog) -> BTreeMap<i64, i64> {
    let db = cat.checkout_reader().unwrap();
    let mut query = db
        .prepare("SELECT epoch_id,count(*) FROM article_locations GROUP BY epoch_id")
        .unwrap();
    query
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

fn asked(cat: &SqliteCatalog) -> Result<BTreeMap<i64, i64>, PostCountProgress> {
    cat.with_reader(|db| cat.post_counts(db))
        .unwrap()
        .map(|counts| counts.epochs)
}

fn stored(cat: &SqliteCatalog) -> PostCounts {
    cat.with_reader(PostCounts::read).unwrap()
}

fn count_all(cat: &SqliteCatalog) {
    for _ in 0..10_000 {
        if cat.count_posts_step().unwrap() {
            return;
        }
    }
    panic!("the count never ends");
}

fn remove(cat: &SqliteCatalog, which: &str) {
    let mut handle = cat.lock().unwrap();
    let tx = handle.conn.transaction().unwrap();
    tx.execute_batch(&format!(
        "PRAGMA defer_foreign_keys=ON; DROP TABLE IF EXISTS temp.removal_locations;
         CREATE TEMP TABLE removal_locations(location_id INTEGER PRIMARY KEY, article_id INTEGER);
         INSERT INTO removal_locations SELECT location_id,article_id FROM article_locations WHERE {which};"
    ))
    .unwrap();
    delete_staged(&tx).unwrap();
    tx.commit().unwrap();
}

fn add(cat: &SqliteCatalog, posts: i64) {
    sql(
        cat,
        &format!(
            "INSERT INTO article_locations(article_id,epoch_id,article_number,observed_at_utc)
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<{posts})
             SELECT (SELECT min(article_id) FROM articles),
                    (SELECT min(epoch_id)+i%2 FROM numbering_epochs),
                    (SELECT max(article_number) FROM article_locations)+i,0 FROM n"
        ),
    );
}

#[test]
fn the_first_count_reports_its_progress_and_the_next_ones_go_on() {
    let (fx, ..) = catalog(60);
    let cat = &fx.catalog;
    let all = expected(cat);
    assert!(all.len() > 1);
    let total = count(cat, "SELECT max(location_id) FROM article_locations");
    assert!(!cat.is_post_count_awaited());
    assert_eq!(asked(cat), Err(PostCountProgress { done: 0, total }));
    assert!(cat.is_post_count_awaited());
    // One step that has no time gets on all the same.
    assert!(!cat.count_posts_for(Duration::ZERO, || ()).unwrap());
    let Err(progress) = asked(cat) else {
        panic!("one short step counts all");
    };
    assert!(progress.done > 0 && progress.done < total);
    count_all(cat);
    assert_eq!(asked(cat), Ok(all));
    // A few new posts are counted by whoever asks, without a write.
    let before = stored(cat);
    add(cat, 2);
    assert!(cat.count_posts_step().unwrap());
    assert_eq!(asked(cat), Ok(expected(cat)));
    assert_eq!(stored(cat), before);
    add(cat, 20);
    count_all(cat);
    assert_ne!(stored(cat), before);
    assert_eq!(asked(cat), Ok(expected(cat)));
}

#[test]
fn removed_posts_leave_the_count() {
    let (fx, ..) = catalog(60);
    let cat = &fx.catalog;
    count_all(cat);
    add(cat, 2);
    // Counted ones, and one that the stored count does not have yet.
    remove(
        cat,
        "location_id%7=0 OR location_id=(SELECT max(location_id) FROM article_locations)",
    );
    assert_eq!(asked(cat), Ok(expected(cat)));
    // The next posts get the numbers of the last ones, which are gone.
    let last = count(cat, "SELECT max(location_id) FROM article_locations");
    remove(cat, &format!("location_id>{}", last - 5));
    add(cat, 4);
    assert_eq!(asked(cat), Ok(expected(cat)));
    count_all(cat);
    assert_eq!(asked(cat), Ok(expected(cat)));
    remove(cat, "1");
    assert_eq!(asked(cat), Ok(BTreeMap::new()));
}

#[test]
fn a_removal_during_a_step_is_not_lost() {
    let (fx, ..) = catalog(60);
    let cat = &fx.catalog;
    // Also during the very first step, when nothing is stored yet.
    for which in ["location_id<9", "location_id BETWEEN 20 AND 30"] {
        let took = Duration::from_secs(5);
        assert!(!cat.count_posts_for(took, || remove(cat, which)).unwrap());
        count_all(cat);
        assert_eq!(asked(cat), Ok(expected(cat)));
        add(cat, 30);
    }
}
