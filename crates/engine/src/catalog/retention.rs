//! Automatic removal of old posts, by newsgroup (`SRL-023` to `SRL-025`, `AID-020`).
//!
//! A newsgroup has no rule until the user confirms one. Every step reads the rule again and
//! checks each file again inside its own short transaction, so a changed rule or a new
//! bookmark takes effect at once, and stopping between steps leaves a valid catalog.

use super::group_removal::remove_expired_files;
use super::maintenance::PRUNE_ELIGIBLE_SQL;
use super::{SqliteCatalog, repository::persistence};
use bindiggity_contracts::{ContractError, FileId, GroupId};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Belongs to this catalog's newsgroup IDs, so settings backups leave it out.
pub(crate) const RETENTION_KEY: &str = "catalog_retention";
pub const RETENTION_INTERVAL_SECS: i64 = 86_400;
const DAY: i64 = 86_400;
const MAX_KEEP_DAYS: u32 = 36_500;
/// The highest `file_groups.kind`.
const LAST_KIND: i64 = 4;

/// How much one step takes, which bounds how long a crawl waits for it.
#[derive(Clone, Copy, Debug)]
pub struct StepLimit {
    pub files: usize,
    pub articles: i64,
}

impl Default for StepLimit {
    fn default() -> Self {
        Self {
            files: 10_000,
            articles: 20_000,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetentionRule {
    pub keep_days: u32,
    /// When the newsgroup was last checked to the end.
    pub last_run_utc: Option<i64>,
    pub last_removed_files: u64,
    /// Expired files that stayed, because something protects them or another newsgroup keeps them.
    pub last_kept_files: u64,
    pub last_error: Option<String>,
}

impl RetentionRule {
    fn cutoff(&self, now_utc: i64) -> i64 {
        now_utc - i64::from(self.keep_days) * DAY
    }

    pub fn is_due(&self, now_utc: i64) -> bool {
        self.last_run_utc
            .is_none_or(|last| now_utc - last >= RETENTION_INTERVAL_SECS || last > now_utc)
    }
}

type Rules = BTreeMap<GroupId, RetentionRule>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct GroupRetention {
    pub group_id: GroupId,
    pub group_name: String,
    #[serde(flatten)]
    pub rule: RetentionRule,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RetentionPlan {
    /// Files past the limit, before protections are checked.
    pub expired_files: u64,
    pub oldest_post_utc: Option<i64>,
    /// Files without a post date, which are never removed by age.
    pub undated_files: u64,
}

/// Where the next step starts. Files go oldest first within each content type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RetentionCursor {
    kind: i64,
    post_date_utc: i64,
    file_id: i64,
}

impl Default for RetentionCursor {
    fn default() -> Self {
        Self {
            kind: 0,
            post_date_utc: i64::MIN,
            file_id: i64::MAX,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum RetentionStep {
    /// The user turned the rule off, or removed the newsgroup.
    NoRule,
    /// A protect rule with search conditions is on, which stops all pruning.
    ProtectRule,
    Removed {
        file_ids: Vec<FileId>,
        articles: usize,
        kept_files: usize,
        /// `None` once every expired file has been looked at.
        next: Option<RetentionCursor>,
    },
}

fn read_rules(db: &Connection) -> Result<Rules, ContractError> {
    db.query_row(
        "SELECT effective_value_json FROM settings WHERE key=?1",
        [RETENTION_KEY],
        |r| r.get::<_, String>(0),
    )
    .optional()
    .map_err(persistence)?
    .map_or_else(
        || Ok(Rules::new()),
        |json| serde_json::from_str(&json).map_err(persistence),
    )
}

fn protect_rule_active(db: &Connection) -> Result<bool, ContractError> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM policy_rules
                       WHERE enabled=1 AND axis='protect' AND target_kind='predicate')",
        [],
        |r| r.get(0),
    )
    .map_err(persistence)
}

/// Stage the next expired files of the group in `temp.prune_candidates`.
fn stage_candidates(
    db: &Connection,
    group_id: GroupId,
    cutoff: i64,
    mut at: RetentionCursor,
    limit: StepLimit,
) -> rusqlite::Result<(usize, Option<RetentionCursor>)> {
    let mut expired = db.prepare_cached(
        "SELECT post_date_utc,file_id,
                (SELECT count(*) FROM file_segments s WHERE s.file_id=g.file_id)
         FROM file_groups g
         WHERE group_id=?1 AND kind=?2 AND post_date_utc>=?3 AND post_date_utc<?4
           AND (post_date_utc>?3 OR file_id<?5)
         ORDER BY post_date_utc, file_id DESC",
    )?;
    let mut stage = db.prepare("INSERT INTO temp.prune_candidates(file_id) VALUES(?)")?;
    let (mut files, mut articles) = (0, 0);
    for kind in at.kind..=LAST_KIND {
        if kind != at.kind {
            at = RetentionCursor {
                kind,
                ..Default::default()
            };
        }
        let mut rows = expired.query(params![
            group_id.get(),
            kind,
            at.post_date_utc,
            cutoff,
            at.file_id
        ])?;
        while let Some(row) = rows.next()? {
            at.post_date_utc = row.get(0)?;
            at.file_id = row.get(1)?;
            stage.execute([at.file_id])?;
            files += 1;
            articles += row.get::<_, i64>(2)?;
            if files >= limit.files || articles >= limit.articles {
                return Ok((files, Some(at)));
            }
        }
    }
    Ok((files, None))
}

impl SqliteCatalog {
    pub fn retention_rules(&self) -> Result<Vec<GroupRetention>, ContractError> {
        self.with_reader(|db| {
            let mut rules = read_rules(db)?;
            let mut names = db
                .prepare("SELECT group_id,group_name FROM newsgroups ORDER BY group_name")
                .map_err(persistence)?;
            let names = names
                .query_map([], |r| Ok((GroupId(r.get(0)?), r.get(1)?)))
                .and_then(|rows| rows.collect::<rusqlite::Result<Vec<_>>>())
                .map_err(persistence)?;
            Ok(names
                .into_iter()
                .filter_map(|(group_id, group_name)| {
                    rules.remove(&group_id).map(|rule| GroupRetention {
                        group_id,
                        group_name,
                        rule,
                    })
                })
                .collect())
        })
    }

    /// How many days posts are kept, for the newsgroups that have a limit.
    pub fn keep_days(&self) -> Result<BTreeMap<GroupId, u32>, ContractError> {
        let rules = self.with_reader(read_rules)?;
        Ok(rules.into_iter().map(|(id, r)| (id, r.keep_days)).collect())
    }

    /// Whether a protect rule with search conditions stops all pruning.
    pub fn pruning_stopped_by_rule(&self) -> Result<bool, ContractError> {
        self.with_reader(protect_rule_active)
    }

    /// What a rule would look at now. Nothing is changed.
    pub fn plan_retention(
        &self,
        group_id: GroupId,
        keep_days: u32,
        now_utc: i64,
    ) -> Result<RetentionPlan, ContractError> {
        let cutoff = checked_rule(keep_days)?.cutoff(now_utc);
        self.with_reader(|db| {
            require_group(db, group_id)?;
            db.query_row(
                "SELECT count(*) FILTER (WHERE post_date_utc IS NOT NULL),
                        min(post_date_utc),
                        count(*) FILTER (WHERE post_date_utc IS NULL)
                 FROM file_groups
                 WHERE group_id=?1 AND kind IN (0,1,2,3,4) AND (post_date_utc<?2 OR post_date_utc IS NULL)",
                params![group_id.get(), cutoff],
                |r| {
                    Ok(RetentionPlan {
                        expired_files: r.get::<_, i64>(0)?.unsigned_abs(),
                        oldest_post_utc: r.get(1)?,
                        undated_files: r.get::<_, i64>(2)?.unsigned_abs(),
                    })
                },
            )
            .map_err(persistence)
        })
    }

    /// `None` turns the rule off. A new or changed rule is due at once. When posts are kept for
    /// longer than before, crawls read the removed ones again.
    pub fn set_retention(
        &self,
        group_id: GroupId,
        keep_days: Option<u32>,
    ) -> Result<(), ContractError> {
        let rule = keep_days.map(checked_rule).transpose()?;
        self.change_rules(|db, rules| {
            require_group(db, group_id)?;
            let old = rules.get(&group_id).map(|rule| rule.keep_days);
            if old.is_some_and(|old| keep_days.is_none_or(|days| days > old)) {
                forget_pruned_ranges(db, group_id)?;
            }
            match rule {
                None => {
                    rules.remove(&group_id);
                }
                Some(rule)
                    if rules
                        .get(&group_id)
                        .is_none_or(|old| old.keep_days != rule.keep_days) =>
                {
                    rules.insert(group_id, rule);
                }
                Some(_) => {}
            }
            Ok(())
        })
    }

    /// Record how a run ended, unless the user has changed the rule since.
    pub fn record_retention_run(
        &self,
        group_id: GroupId,
        outcome: &RetentionRule,
    ) -> Result<(), ContractError> {
        self.change_rules(|_, rules| {
            if let Some(rule) = rules
                .get_mut(&group_id)
                .filter(|rule| rule.keep_days == outcome.keep_days)
            {
                *rule = outcome.clone();
            }
            Ok(())
        })
    }

    fn change_rules(
        &self,
        change: impl FnOnce(&Connection, &mut Rules) -> Result<(), ContractError>,
    ) -> Result<(), ContractError> {
        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let mut rules = read_rules(&tx)?;
        change(&tx, &mut rules)?;
        // Rules of removed newsgroups. Newsgroup IDs are never used again.
        let mut exists = tx
            .prepare("SELECT EXISTS(SELECT 1 FROM newsgroups WHERE group_id=?)")
            .map_err(persistence)?;
        let mut kept = Rules::new();
        for (id, rule) in rules {
            if exists
                .query_row([id.get()], |r| r.get::<_, bool>(0))
                .map_err(persistence)?
            {
                kept.insert(id, rule);
            }
        }
        drop(exists);
        let json = serde_json::to_string(&kept).map_err(persistence)?;
        crate::settings::write(&tx, RETENTION_KEY, &json)?;
        tx.commit().map_err(persistence)
    }

    /// Remove the next expired files of a group in one short transaction. It keeps what a
    /// prune by hand keeps, and files that are also in a newsgroup whose own rule still keeps
    /// them, or that has no rule.
    pub fn retention_step(
        &self,
        group_id: GroupId,
        cursor: RetentionCursor,
        now_utc: i64,
        limit: StepLimit,
    ) -> Result<RetentionStep, ContractError> {
        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let rules = read_rules(&tx)?;
        let Some(rule) = rules.get(&group_id) else {
            return Ok(RetentionStep::NoRule);
        };
        if protect_rule_active(&tx)? {
            return Ok(RetentionStep::ProtectRule);
        }
        tx.execute_batch(
            "DROP TABLE IF EXISTS temp.prune_candidates;
             DROP TABLE IF EXISTS temp.prune_eligible;
             DROP TABLE IF EXISTS temp.retention_cutoffs;
             CREATE TEMP TABLE prune_candidates(file_id INTEGER PRIMARY KEY);
             CREATE TEMP TABLE prune_eligible(file_id INTEGER PRIMARY KEY);
             CREATE TEMP TABLE retention_cutoffs(group_id INTEGER PRIMARY KEY, cutoff INTEGER NOT NULL);",
        )
        .map_err(persistence)?;
        for (id, rule) in &rules {
            tx.execute(
                "INSERT INTO temp.retention_cutoffs VALUES(?,?)",
                [id.get(), rule.cutoff(now_utc)],
            )
            .map_err(persistence)?;
        }
        let (looked_at, next) =
            stage_candidates(&tx, group_id, rule.cutoff(now_utc), cursor, limit)
                .map_err(persistence)?;
        tx.execute(
            "DELETE FROM temp.prune_candidates WHERE EXISTS (
                SELECT 1 FROM file_groups g LEFT JOIN temp.retention_cutoffs c ON c.group_id=g.group_id
                WHERE g.file_id=prune_candidates.file_id
                  AND (c.cutoff IS NULL OR g.post_date_utc>=c.cutoff))",
            [],
        )
        .map_err(persistence)?;
        tx.execute(PRUNE_ELIGIBLE_SQL, []).map_err(persistence)?;
        let (file_ids, articles) = remove_expired_files(&tx)?;
        tx.execute_batch(
            "DROP TABLE temp.prune_candidates; DROP TABLE temp.prune_eligible;
             DROP TABLE temp.retention_cutoffs;",
        )
        .map_err(persistence)?;
        tx.commit().map_err(persistence)?;
        Ok(RetentionStep::Removed {
            kept_files: looked_at - file_ids.len(),
            file_ids,
            articles,
            next,
        })
    }
}

/// Removed posts count as never read, like any other gap in the group.
fn forget_pruned_ranges(db: &Connection, group_id: GroupId) -> Result<(), ContractError> {
    db.execute(
        "DELETE FROM crawl_ranges WHERE state='pruned'
           AND epoch_id IN (SELECT epoch_id FROM numbering_epochs WHERE group_id=?)",
        [group_id.get()],
    )
    .map(drop)
    .map_err(persistence)
}

fn checked_rule(keep_days: u32) -> Result<RetentionRule, ContractError> {
    if !(1..=MAX_KEEP_DAYS).contains(&keep_days) {
        return Err(ContractError::InvalidQuery(format!(
            "days to keep must be from 1 to {MAX_KEEP_DAYS}"
        )));
    }
    Ok(RetentionRule {
        keep_days,
        ..Default::default()
    })
}

fn require_group(db: &Connection, group_id: GroupId) -> Result<(), ContractError> {
    let known = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM newsgroups WHERE group_id=?)",
            [group_id.get()],
            |r| r.get::<_, bool>(0),
        )
        .map_err(persistence)?;
    if known {
        Ok(())
    } else {
        Err(ContractError::InvalidQuery("unknown newsgroup".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::test_support::{add_file, count, seed_epoch, unique_temp_dir};

    const START: i64 = 1_700_000_000;
    /// Files are posted at `START + id`, so at this time those below 100 are over a day old.
    const NOW: i64 = START + DAY + 100;

    fn group(id: i64) -> GroupId {
        GroupId::new(id).unwrap()
    }

    fn catalog(label: &str) -> SqliteCatalog {
        let cat = SqliteCatalog::open(&unique_temp_dir(label)).unwrap();
        seed_epoch(&cat);
        cat
    }

    fn exec(cat: &SqliteCatalog, sql: &str) {
        cat.lock().unwrap().conn.execute_batch(sql).unwrap();
    }

    fn ids(cat: &SqliteCatalog) -> Vec<i64> {
        let handle = cat.lock().unwrap();
        let mut stmt = handle
            .conn
            .prepare("SELECT file_id FROM files ORDER BY file_id")
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// Runs to the end and returns the removed files, kept files and steps.
    fn run(cat: &SqliteCatalog, id: GroupId, limit: StepLimit) -> (usize, usize, usize) {
        let (mut removed, mut kept, mut steps) = (0, 0, 0);
        let mut cursor = Some(RetentionCursor::default());
        while let Some(at) = cursor {
            let RetentionStep::Removed {
                file_ids,
                kept_files,
                next,
                ..
            } = cat.retention_step(id, at, NOW, limit).unwrap()
            else {
                panic!("the rule is on");
            };
            removed += file_ids.len();
            kept += kept_files;
            steps += 1;
            cursor = next;
        }
        (removed, kept, steps)
    }

    #[test]
    fn old_posts_go_in_steps_and_protected_ones_stay() {
        let cat = catalog("retention_steps");
        for id in 1..=9 {
            let kind = if id % 2 == 0 {
                "photos"
            } else {
                "unidentified"
            };
            add_file(&cat, id, kind, &format!("file{id}"));
        }
        for id in [100, 101] {
            add_file(&cat, id, "photos", &format!("file{id}"));
        }
        exec(
            &cat,
            "UPDATE files SET post_date_utc=NULL WHERE file_id=9;
             INSERT INTO crawl_ranges(range_id,epoch_id,range_start,range_end,state,updated_at_utc)
                VALUES(1,1,1,5,'processed',1),(2,1,6,20,'partial',1),(3,1,21,200,'processed',1);
             INSERT INTO local_copies(file_id,managed_rel_path,blake3_hex,byte_size,state,verified_at_utc)
                VALUES(1,'downloads/f1','00',1,'finalized',1);
             INSERT INTO bookmarks(target_kind,target_id,label,created_at_utc) VALUES('file',2,'b',1);
             INSERT INTO policy_rules(axis,target_kind,target_id,enabled) VALUES('protect','logical_file',3,1);
             INSERT INTO durable_jobs(job_id,kind,state,payload_json,dedupe_key,created_at_utc,updated_at_utc)
                VALUES(1,'file_download','queued','{\"file_id\":\"4\"}',NULL,1,1);
             INSERT INTO sets(set_id,content_type,created_revision) VALUES(1,'photos',1);
             INSERT INTO set_members(set_id,file_id,ordinal,origin) VALUES(1,6,1,'inferred');",
        );
        assert_eq!(
            cat.retention_step(group(1), Default::default(), NOW, StepLimit::default())
                .unwrap(),
            RetentionStep::NoRule,
            "off until the user sets it"
        );
        assert_eq!(
            cat.plan_retention(group(1), 1, NOW).unwrap(),
            RetentionPlan {
                expired_files: 8,
                oldest_post_utc: Some(START + 1),
                undated_files: 1,
            }
        );
        cat.set_retention(group(1), Some(1)).unwrap();
        let two = StepLimit {
            files: 2,
            articles: 1_000,
        };
        assert_eq!(run(&cat, group(1), two), (4, 4, 5));
        assert_eq!(ids(&cat), [1, 2, 3, 4, 9, 100, 101]);
        for (sql, expected) in [
            ("SELECT count(*) FROM articles", 7),
            ("SELECT count(*) FROM article_locations", 7),
            ("SELECT count(*) FROM file_groups", 7),
            ("SELECT sum(file_count) FROM group_file_counts", 7),
            ("SELECT count(*) FROM sets", 0),
            ("SELECT count(*) FROM pragma_foreign_key_check", 0),
            (
                "SELECT count(*) FROM files_fts WHERE files_fts MATCH 'file5'",
                0,
            ),
            (
                "SELECT count(*) FROM files_fts WHERE files_fts MATCH 'file1'",
                1,
            ),
            // File 5 was in the first range. The second is still checked for missing posts.
            ("SELECT range_id FROM crawl_ranges WHERE state='pruned'", 1),
            ("SELECT count(*) FROM crawl_ranges WHERE state='pruned'", 1),
        ] {
            assert_eq!(count(&cat, sql), expected, "{sql}");
        }
        exec(
            &cat,
            "INSERT INTO files_fts(files_fts) VALUES('integrity-check');",
        );
        assert_eq!(run(&cat, group(1), StepLimit::default()), (0, 4, 1));
    }

    #[test]
    fn a_crossposted_file_stays_until_every_newsgroup_lets_it_go() {
        let cat = catalog("retention_crosspost");
        for id in [1, 2] {
            add_file(&cat, id, "photos", &format!("file{id}"));
        }
        exec(
            &cat,
            "INSERT INTO newsgroups(group_id,group_name) VALUES(2,'alt.binaries.other');
             INSERT INTO numbering_epochs(epoch_id,endpoint_id,group_id,epoch_seq,status,created_at_utc)
                VALUES(2,1,2,1,'active',1);
             INSERT INTO article_locations(article_id,epoch_id,article_number,observed_at_utc) VALUES(2,2,7,0);",
        );
        cat.set_retention(group(1), Some(1)).unwrap();
        assert_eq!(run(&cat, group(1), StepLimit::default()), (1, 1, 1));
        cat.set_retention(group(2), Some(30)).unwrap();
        assert_eq!(run(&cat, group(1), StepLimit::default()), (0, 1, 1));
        cat.set_retention(group(2), Some(1)).unwrap();
        assert_eq!(run(&cat, group(1), StepLimit::default()), (1, 0, 1));
        assert_eq!(count(&cat, "SELECT count(*) FROM article_locations"), 0);
    }

    #[test]
    fn a_protect_rule_with_conditions_stops_everything() {
        let cat = catalog("retention_protect");
        add_file(&cat, 1, "photos", "file1");
        cat.set_retention(group(1), Some(1)).unwrap();
        exec(
            &cat,
            "INSERT INTO policy_rules(axis,target_kind,predicate_json,enabled) VALUES('protect','predicate','{}',1);",
        );
        assert!(cat.pruning_stopped_by_rule().unwrap());
        assert_eq!(
            cat.retention_step(group(1), Default::default(), NOW, StepLimit::default())
                .unwrap(),
            RetentionStep::ProtectRule
        );
        assert_eq!(ids(&cat), [1]);
        exec(&cat, "UPDATE policy_rules SET enabled=0;");
        assert!(!cat.pruning_stopped_by_rule().unwrap());
        assert_eq!(run(&cat, group(1), StepLimit::default()), (1, 0, 1));
    }

    #[test]
    fn rules_are_checked_recorded_and_forgotten_with_the_newsgroup() {
        let cat = catalog("retention_rules");
        for days in [0, MAX_KEEP_DAYS + 1] {
            assert!(cat.set_retention(group(1), Some(days)).is_err());
            assert!(cat.plan_retention(group(1), days, NOW).is_err());
        }
        assert!(cat.set_retention(group(9), Some(1)).is_err());
        cat.set_retention(group(1), Some(21)).unwrap();
        let rule = |cat: &SqliteCatalog| cat.retention_rules().unwrap().remove(0).rule;
        assert!(rule(&cat).is_due(NOW));
        let done = RetentionRule {
            last_run_utc: Some(NOW),
            last_removed_files: 5,
            ..rule(&cat)
        };
        cat.record_retention_run(group(1), &done).unwrap();
        assert_eq!(rule(&cat), done);
        assert!(!done.is_due(NOW + DAY - 1) && done.is_due(NOW + DAY));
        assert!(done.is_due(NOW - 1), "the clock was set back");
        cat.set_retention(group(1), Some(21)).unwrap();
        assert_eq!(rule(&cat), done, "saving the same rule changes nothing");
        cat.set_retention(group(1), Some(14)).unwrap();
        cat.record_retention_run(group(1), &done).unwrap();
        assert_eq!(rule(&cat).last_run_utc, None, "a run of the old rule");
        cat.execute_group_removal(group(1), true, false).unwrap();
        assert!(cat.retention_rules().unwrap().is_empty());
    }
}
