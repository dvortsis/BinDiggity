//! Joins files that earlier versions split into one file per article.
//!
//! They did not recognise a part number that stands before the word yEnc, as in
//! `"film.mp4" (3/3475) yEnc`, and stored every part as a complete file of its own.
//! The catalog is walked once, in short steps, so crawls and downloads can go on.

use super::crawl_ingest::{Batch, is_misread};
use super::group_removal::remove_eligible_files;
use super::maintenance::PRUNE_ELIGIBLE_SQL;
use super::repository::{WithoutTriggers, persistence, publication};
use super::{CrawlCandidate, SqliteCatalog, file_id_floor, preserve_file_id_floor};
use crate::jobs::crawl::classify_subject;
use bindiggity_contracts::{ContractError, FileId};
use rusqlite::{Connection, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::time::Instant;

/// Belongs to this catalog's file IDs, so settings backups leave it out.
pub(crate) const REJOIN_KEY: &str = "catalog_rejoin_early_parts";

/// How much one step takes, which bounds how long a crawl waits for it.
#[derive(Clone, Copy, Debug)]
pub struct RejoinLimit {
    /// File IDs to look at.
    pub files: i64,
    /// Articles to move.
    pub parts: i64,
}

impl Default for RejoinLimit {
    fn default() -> Self {
        Self {
            files: 50_000,
            parts: 5_000,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct Progress {
    /// Files up to this ID are done.
    after: i64,
    /// Files from this ID on were stored by a version that reads these subjects.
    until: i64,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct RejoinStep {
    /// One-part files that were replaced.
    pub removed: Vec<FileId>,
    /// Parts that were put into a joined file.
    pub joined_parts: usize,
    pub finished: bool,
}

struct Part {
    single: i64,
    article: i64,
    epoch: i64,
    candidate: CrawlCandidate,
}

/// The wrongly split parts among the next files, and the last file that was looked at.
fn split_parts(
    db: &Connection,
    progress: Progress,
    limit: RejoinLimit,
) -> Result<(Vec<Part>, i64), ContractError> {
    let last = progress
        .after
        .saturating_add(limit.files.max(1))
        .min(progress.until - 1);
    // An article that only an NZB named has no location, and the NZB says how it belongs.
    let mut query = db
        .prepare(
            "SELECT f.file_id,f.normalized_subject,a.article_id,a.message_id,a.raw_subject,a.raw_sender,
                    a.post_date_utc,a.declared_bytes,s.range_start,s.range_end,l.epoch_id,
                    l.article_number,l.observed_at_utc
             FROM files f
             CROSS JOIN file_segments s ON s.file_id=f.file_id AND s.variant_id=1 AND s.part_number=1
             CROSS JOIN articles a ON a.article_id=s.article_id
             CROSS JOIN article_locations l ON l.location_id=(
                SELECT min(location_id) FROM article_locations WHERE article_id=a.article_id)
             WHERE f.file_id>?1 AND f.file_id<=?2 AND f.normalized_subject LIKE '%\"%(%/%)%'
               AND NOT EXISTS (SELECT 1 FROM file_segments o
                               WHERE o.file_id=f.file_id AND o.segment_id<>s.segment_id)
             ORDER BY f.file_id",
        )
        .map_err(persistence)?;
    let mut rows = query.query([progress.after, last]).map_err(persistence)?;
    let mut parts = Vec::new();
    while let Some(row) = rows.next().map_err(persistence)? {
        let read = || -> rusqlite::Result<Option<Part>> {
            let raw_subject: String = row.get(4)?;
            let declared_bytes: Option<i64> = row.get(7)?;
            let bytes = declared_bytes.and_then(|n| u64::try_from(n).ok());
            let parsed = classify_subject(&raw_subject, bytes);
            if !is_misread(&parsed, row.get_ref(1)?.as_str()?) {
                return Ok(None);
            }
            Ok(Some(Part {
                single: row.get(0)?,
                article: row.get(2)?,
                epoch: row.get(10)?,
                candidate: CrawlCandidate {
                    message_id: row.get(3)?,
                    raw_subject,
                    base_subject: parsed.base_subject,
                    sender: row.get(5)?,
                    post_date_utc: row.get(6)?,
                    declared_bytes,
                    article_number: row.get(11)?,
                    observed_at_utc: row.get(12)?,
                    filename: parsed.filename,
                    content_type: parsed.content_type,
                    part_number: i64::from(parsed.part_number),
                    total_parts: parsed.total_parts,
                    range_start: row.get(8)?,
                    range_end: row.get(9)?,
                },
            }))
        };
        if let Some(part) = read().map_err(persistence)? {
            let single = part.single;
            parts.push(part);
            if parts.len() as i64 >= limit.parts {
                return Ok((parts, single));
            }
        }
    }
    Ok((parts, last))
}

/// Put the parts into joined files, as a crawl would have done.
fn join(tx: &Connection, parts: &[Part], revision: i64) -> Result<usize, ContractError> {
    let _off = WithoutTriggers::new(tx).map_err(persistence)?;
    let mut epochs: Vec<i64> = parts.iter().map(|p| p.epoch).collect();
    epochs.sort_unstable();
    epochs.dedup();
    let mut joined = 0;
    for epoch in epochs {
        let mut next_file = file_id_floor(tx)?;
        let first_new_file = i64::try_from(next_file).map_err(persistence)?;
        let mut batch = Batch::new(tx, epoch, first_new_file, revision).map_err(persistence)?;
        // A crawl of another newsgroup or an NZB may have placed the article already.
        let mut placed = tx
            .prepare(
                "SELECT 1 FROM file_segments s CROSS JOIN files f ON f.file_id=s.file_id
                 WHERE s.article_id=?1 AND s.variant_id=1 AND s.part_number=?2
                   AND f.display_filename IS ?3 AND f.normalized_subject IS ?4",
            )
            .map_err(persistence)?;
        for part in parts.iter().filter(|p| p.epoch == epoch) {
            let c = &part.candidate;
            let subject = c.base_subject.to_lowercase();
            if !placed
                .exists(params![part.article, c.part_number, c.filename, subject])
                .map_err(persistence)?
            {
                batch.attach(part.article, true, c, &mut next_file)?;
                joined += 1;
            }
        }
        batch.finish(tx).map_err(persistence)?;
        preserve_file_id_floor(tx)?;
    }
    Ok(joined)
}

/// Remove the one-part files, except those that the user kept, downloaded or made a rule for.
fn remove_singles(tx: &Connection, parts: &[Part]) -> Result<Vec<FileId>, ContractError> {
    tx.execute_batch(
        "DROP TABLE IF EXISTS temp.prune_candidates;
         DROP TABLE IF EXISTS temp.prune_eligible;
         CREATE TEMP TABLE prune_candidates(file_id INTEGER PRIMARY KEY);
         CREATE TEMP TABLE prune_eligible(file_id INTEGER PRIMARY KEY);",
    )
    .map_err(persistence)?;
    {
        let mut stage = tx
            .prepare("INSERT INTO temp.prune_candidates(file_id) VALUES(?)")
            .map_err(persistence)?;
        for part in parts {
            stage.execute([part.single]).map_err(persistence)?;
        }
    }
    tx.execute(PRUNE_ELIGIBLE_SQL, []).map_err(persistence)?;
    tx.execute_batch(
        "DELETE FROM temp.prune_eligible WHERE file_id IN (
            SELECT target_id FROM policy_rules WHERE target_kind='logical_file' AND target_id IS NOT NULL
            UNION ALL
            SELECT target_id FROM policy_rule_exceptions WHERE target_kind='logical_file');",
    )
    .map_err(persistence)?;
    let (removed, _) = remove_eligible_files(tx)?;
    tx.execute_batch("DROP TABLE temp.prune_candidates; DROP TABLE temp.prune_eligible;")
        .map_err(persistence)?;
    Ok(removed)
}

impl SqliteCatalog {
    /// Look at the next files in one short transaction. Stopping between steps loses nothing.
    pub fn rejoin_step(&self, limit: RejoinLimit) -> Result<RejoinStep, ContractError> {
        let mut handle = self.lock_after_others()?;
        let began = Instant::now();
        let files = limit.files.min(self.rejoin_pace.next() as i64);
        let limit = RejoinLimit { files, ..limit };
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let mut progress = match crate::settings::read(&tx, REJOIN_KEY)? {
            Some(progress) => progress,
            None => Progress {
                after: 0,
                until: i64::try_from(file_id_floor(&tx)?).map_err(persistence)?,
            },
        };
        if progress.after >= progress.until {
            return Ok(RejoinStep {
                finished: true,
                ..Default::default()
            });
        }
        let (parts, last) = split_parts(&tx, progress, limit)?;
        let mut step = RejoinStep::default();
        if !parts.is_empty() {
            let revision = publication(&tx)
                .map_err(persistence)?
                .catalog_revision
                .checked_add(1)
                .ok_or_else(|| persistence("catalog revision overflow"))?;
            step.joined_parts = join(&tx, &parts, revision)?;
            tx.execute(
                "UPDATE catalog_meta SET catalog_revision=? WHERE id=1",
                [revision],
            )
            .map_err(persistence)?;
            step.removed = remove_singles(&tx, &parts)?;
        }
        step.finished = last >= progress.until - 1;
        let looked_at = usize::try_from(last - progress.after).unwrap_or_default();
        progress.after = if step.finished { progress.until } else { last };
        let json = serde_json::to_string(&progress).map_err(persistence)?;
        crate::settings::write(&tx, REJOIN_KEY, &json)?;
        tx.commit().map_err(persistence)?;
        self.rejoin_pace.took(looked_at, began.elapsed());
        Ok(step)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::test_support::{count, seed_epoch, unique_temp_dir};
    use bindiggity_contracts::EpochId;

    const PARTS: i64 = 5;

    fn subject(name: &str, part: i64) -> String {
        format!(r#"post [01/01]  "{name}" ({part}/{PARTS}) yEnc 2084 Bytes"#)
    }

    /// The header as this version reads it, or as earlier versions did.
    fn header(number: i64, name: &str, part: i64, misread: bool) -> CrawlCandidate {
        let raw_subject = subject(name, part);
        let parsed = classify_subject(&raw_subject, Some(700_000));
        assert_eq!(i64::from(parsed.part_number), part);
        CrawlCandidate {
            message_id: Some(format!("<{number}@x>")),
            base_subject: if misread {
                raw_subject.replace("  ", " ").replace(" yEnc", "")
            } else {
                parsed.base_subject
            },
            raw_subject,
            sender: Some("Poster".into()),
            post_date_utc: Some(1_700_000_000 + number),
            declared_bytes: Some(700_000),
            article_number: number,
            observed_at_utc: 1_700_000_000,
            filename: parsed.filename,
            content_type: parsed.content_type,
            part_number: if misread { 1 } else { part },
            total_parts: if misread { 1 } else { parsed.total_parts },
            range_start: 0,
            range_end: 700_000,
        }
    }

    fn store(db: &SqliteCatalog, rows: &[CrawlCandidate]) {
        let (lo, hi) = (rows[0].article_number, rows[rows.len() - 1].article_number);
        db.ingest_crawl_batch(EpochId(1), lo as u64, hi as u64, "processed", rows)
            .unwrap();
    }

    /// Name, parts and article numbers of every file.
    fn files(db: &SqliteCatalog) -> Vec<(String, String, String)> {
        let db = db.lock().unwrap();
        db.conn
            .prepare(
                "SELECT f.display_filename,group_concat(s.part_number ORDER BY s.part_number),
                        group_concat(l.article_number ORDER BY s.part_number)
                 FROM files f JOIN file_segments s USING(file_id) JOIN article_locations l USING(article_id)
                 GROUP BY f.file_id ORDER BY min(l.article_number),f.file_id",
            )
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    fn file(name: &str, parts: &str, articles: &str) -> (String, String, String) {
        (name.into(), parts.into(), articles.into())
    }

    fn run(db: &SqliteCatalog, limit: RejoinLimit) -> (usize, usize) {
        let mut total = (0, 0);
        loop {
            let step = db.rejoin_step(limit).unwrap();
            check_derived(db);
            total.0 += step.joined_parts;
            total.1 += step.removed.len();
            if step.finished {
                return total;
            }
        }
    }

    /// The newsgroup listing, its counts and the search index match the files.
    fn check_derived(db: &SqliteCatalog) {
        let listed = count(db, "SELECT count(*) FROM file_groups");
        assert_eq!(listed, count(db, "SELECT count(*) FROM files"));
        assert_eq!(
            listed,
            count(db, "SELECT sum(file_count) FROM group_file_counts")
        );
        db.lock()
            .unwrap()
            .conn
            .execute(
                "INSERT INTO files_fts(files_fts,rank) VALUES('integrity-check',1)",
                [],
            )
            .unwrap();
    }

    /// Two files whose parts were each stored as a file, and one that was read correctly.
    fn split_catalog(label: &str) -> (std::path::PathBuf, SqliteCatalog) {
        let dir = unique_temp_dir(label);
        let db = SqliteCatalog::open(&dir).unwrap();
        seed_epoch(&db);
        let mut rows: Vec<_> = (1..=4).map(|n| header(n, "a.mp4", n, true)).collect();
        rows.extend((1..=PARTS).map(|n| header(10 + n, "b.mp4", 6 - n, true)));
        let mut plain = header(20, "c.jpg", 1, true);
        plain.raw_subject = r#""c.jpg" yEnc (1/1)"#.into();
        plain.base_subject = r#""c.jpg""#.into();
        rows.push(plain);
        store(&db, &rows);
        assert_eq!(count(&db, "SELECT count(*) FROM files"), 10);
        (dir, db)
    }

    #[test]
    fn split_files_are_joined_once_whatever_the_step_size() {
        for limit in [
            RejoinLimit::default(),
            RejoinLimit {
                files: 2,
                parts: 5_000,
            },
            RejoinLimit {
                files: 50_000,
                parts: 1,
            },
        ] {
            // Catalogs from before `single_part` have it off for every file.
            for old in [false, true] {
                let (dir, db) = split_catalog("rejoin");
                if old {
                    let sql = "UPDATE files SET single_part=0";
                    db.lock().unwrap().conn.execute(sql, []).unwrap();
                }
                let articles = count(&db, "SELECT count(*) FROM articles");
                assert_eq!(run(&db, limit), (9, 9));
                let expected = [
                    file("a.mp4", "1,2,3,4", "1,2,3,4"),
                    file("b.mp4", "1,2,3,4,5", "15,14,13,12,11"),
                    file("c.jpg", "1", "20"),
                ];
                assert_eq!(files(&db), expected);
                assert_eq!(count(&db, "SELECT count(*) FROM articles"), articles);
                let processed = "SELECT count(*) FROM crawl_ranges WHERE state<>'processed'";
                assert_eq!(count(&db, processed), 0);
                assert!(db.rejoin_step(limit).unwrap().finished);
                // A part that arrives later joins the same file.
                store(&db, &[header(30, "a.mp4", 5, false)]);
                assert_eq!(files(&db)[0], file("a.mp4", "1,2,3,4,5", "1,2,3,4,30"));
                drop(db);
                std::fs::remove_dir_all(dir).unwrap();
            }
        }
    }

    /// Earlier versions stored neither the part nor these names.
    #[test]
    fn split_files_of_other_types_or_without_an_extension_are_joined() {
        let dir = unique_temp_dir("rejoin-names");
        let db = SqliteCatalog::open(&dir).unwrap();
        seed_epoch(&db);
        let names = ["NABNABNAB.7z.023", "DVD_09.ISO.055", "a1a2a3a4a5a6"];
        let mut rows = Vec::new();
        for (at, name) in (0..).zip(names) {
            for part in 1..=PARTS {
                let mut row = header(at * 10 + part, name, part, true);
                row.filename = None;
                rows.push(row);
            }
        }
        store(&db, &rows);
        assert_eq!(run(&db, RejoinLimit::default()), (15, 15));
        let db_files = db.lock().unwrap();
        let found: Vec<(Option<String>, i64)> = db_files
            .conn
            .prepare(
                "SELECT f.display_filename,count(*) FROM files f JOIN file_segments s USING(file_id)
                 GROUP BY f.file_id ORDER BY f.file_id",
            )
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let named = |name: &str| (Some(name.to_owned()), PARTS);
        assert_eq!(found, [named(names[0]), named(names[1]), (None, PARTS)]);
        drop(db_files);
        drop(db);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_crawl_before_the_rejoin_does_not_use_split_files() {
        let (dir, db) = split_catalog("rejoin-crawl");
        let sql = "UPDATE files SET single_part=0";
        db.lock().unwrap().conn.execute(sql, []).unwrap();
        store(&db, &[header(30, "a.mp4", 5, false)]);
        assert_eq!(count(&db, "SELECT count(*) FROM files"), 11);
        assert_eq!(run(&db, RejoinLimit::default()), (9, 9));
        assert_eq!(files(&db)[0], file("a.mp4", "1,2,3,4,5", "1,2,3,4,30"));
        drop(db);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn files_that_the_user_kept_stay_beside_the_joined_one() {
        let (dir, db) = split_catalog("rejoin-kept");
        db.lock()
            .unwrap()
            .conn
            .execute_batch(
                "INSERT INTO bookmarks(target_kind,target_id,label,created_at_utc)
                    SELECT 'file',file_id,'',1 FROM files ORDER BY file_id LIMIT 1;
                 INSERT INTO policy_rules(axis,target_kind,target_id)
                    SELECT 'hide','logical_file',file_id FROM files ORDER BY file_id LIMIT 1 OFFSET 1;",
            )
            .unwrap();
        assert_eq!(run(&db, RejoinLimit::default()), (9, 7));
        let found = files(&db);
        assert!(
            found.contains(&file("a.mp4", "1,2,3,4", "1,2,3,4")),
            "{found:?}"
        );
        assert!(found.contains(&file("a.mp4", "1", "1")));
        assert!(found.contains(&file("a.mp4", "1", "2")));
        assert_eq!(found.len(), 5);
        assert_eq!(count(&db, "SELECT count(*) FROM bookmarks"), 1);
        assert_eq!(count(&db, "SELECT count(*) FROM policy_rules"), 1);
        drop(db);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
