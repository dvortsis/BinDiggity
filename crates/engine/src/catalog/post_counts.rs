//! How many posts of each provider the catalog has.
//!
//! Counting them reads a row for every post, which took over 20 minutes with half a billion of
//! them. So the count is kept, together with the last post that it includes: `location_id` only
//! grows, and whoever wants the count reads the posts after that one. The only code that removes
//! posts is `group_removal::apply_removal`, and [`delete_staged`] takes them off the count there.
use super::{SqliteCatalog, repository::persistence};
use crate::settings;
use bindiggity_contracts::ContractError;
use rusqlite::{Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    sync::Mutex,
    time::{Duration, Instant},
};

/// Not in a backup of the settings, because it belongs to the posts.
const POST_COUNTS_KEY: &str = "catalog_post_counts";
/// Fewer new posts than this are not worth a write. Whoever asks counts them.
const WORTH_KEEPING: i64 = if cfg!(test) { 3 } else { 250_000 };
/// A request counts up to so many posts itself.
const QUICK_TO_COUNT: i64 = if cfg!(test) { 6 } else { 1_000_000 };
/// One step of the background work reads for so long.
const STEP: Duration = Duration::from_secs(1);
/// So many posts are read between two looks at the clock.
const LOOK_EVERY: usize = if cfg!(test) { 2 } else { 4_096 };
/// A page that shows the progress asks again sooner than this.
const ASKED_LATELY: Duration = Duration::from_secs(10);

/// When someone last asked for a count that is not ready.
#[derive(Default)]
pub(super) struct Asked(Mutex<Option<Instant>>);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct PostCounts {
    /// All posts up to this `location_id` are in the counts.
    up_to: i64,
    /// By the numbering epoch, which belongs to one provider and newsgroup.
    epochs: BTreeMap<i64, i64>,
    /// Grows with each removal, so that a step that read before it is not kept.
    removals: u64,
}

/// How far the first count is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct PostCountProgress {
    pub done: i64,
    pub total: i64,
}

fn last_location(db: &Connection) -> Result<i64, ContractError> {
    db.query_row("SELECT max(location_id) FROM article_locations", [], |r| {
        r.get::<_, Option<i64>>(0)
    })
    .map(Option::unwrap_or_default)
    .map_err(persistence)
}

impl PostCounts {
    fn read(db: &Connection) -> Result<Self, ContractError> {
        Ok(settings::read(db, POST_COUNTS_KEY)?.unwrap_or_default())
    }

    fn write(&self, db: &Connection) -> Result<(), ContractError> {
        let json = serde_json::to_string(self).map_err(persistence)?;
        settings::write(db, POST_COUNTS_KEY, &json)
    }

    /// Adds the posts that came since, or as many as `time` allows.
    fn go_on(&mut self, db: &Connection, time: Option<Duration>) -> Result<(), ContractError> {
        let began = Instant::now();
        let mut query = db
            .prepare_cached(
                "SELECT location_id,epoch_id FROM article_locations
                 WHERE location_id>?1 ORDER BY location_id",
            )
            .map_err(persistence)?;
        let mut rows = query.query([self.up_to]).map_err(persistence)?;
        // Posts of one crawl follow each other.
        let (mut epoch, mut found) = (0, 0);
        let mut read = 0_usize;
        while let Some(row) = rows.next().map_err(persistence)? {
            let next: i64 = row.get(1).map_err(persistence)?;
            if next != epoch {
                self.add(epoch, found);
                (epoch, found) = (next, 0);
            }
            found += 1;
            self.up_to = row.get(0).map_err(persistence)?;
            read += 1;
            if read.is_multiple_of(LOOK_EVERY) && time.is_some_and(|time| began.elapsed() >= time) {
                break;
            }
        }
        self.add(epoch, found);
        Ok(())
    }

    fn add(&mut self, epoch: i64, posts: i64) {
        if posts != 0 {
            *self.epochs.entry(epoch).or_default() += posts;
        }
    }

    pub fn of(&self, epoch: i64) -> i64 {
        self.epochs.get(&epoch).copied().unwrap_or(0)
    }
}

/// Deletes the posts in `temp.removal_locations`, and takes them off the counts.
pub(super) fn delete_staged(tx: &Connection) -> Result<(), ContractError> {
    let mut counts = PostCounts::read(tx)?;
    let counted: Vec<(i64, i64)> = tx
        .prepare(
            "SELECT l.epoch_id,count(*) FROM removal_locations r
             CROSS JOIN article_locations l ON l.location_id=r.location_id
             WHERE r.location_id<=?1 GROUP BY l.epoch_id",
        )
        .and_then(|mut q| {
            q.query_map([counts.up_to], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect()
        })
        .map_err(persistence)?;
    let deleted = tx
        .execute(
            "DELETE FROM article_locations WHERE location_id IN (SELECT location_id FROM removal_locations)",
            [],
        )
        .map_err(persistence)?;
    if deleted == 0 {
        return Ok(());
    }
    for (epoch, posts) in counted {
        counts.add(epoch, -posts);
    }
    counts.epochs.retain(|_, posts| *posts > 0);
    // The next post gets the number after the last one that is left.
    counts.up_to = counts.up_to.min(last_location(tx)?);
    counts.removals += 1;
    counts.write(tx)
}

impl SqliteCatalog {
    /// The number of posts by epoch, or how far the count is when it takes longer.
    pub(super) fn post_counts(
        &self,
        db: &Connection,
    ) -> Result<Result<PostCounts, PostCountProgress>, ContractError> {
        let mut counts = PostCounts::read(db)?;
        let total = last_location(db)?;
        if total - counts.up_to > QUICK_TO_COUNT {
            let mut asked = self.post_counts_asked.0.lock().map_err(persistence)?;
            *asked = Some(Instant::now());
            let done = counts.up_to;
            return Ok(Err(PostCountProgress { done, total }));
        }
        counts.go_on(db, None)?;
        Ok(Ok(counts))
    }

    /// Whether a page shows how far the count is.
    pub fn is_post_count_awaited(&self) -> bool {
        (self.post_counts_asked.0.lock())
            .is_ok_and(|asked| asked.is_some_and(|at| at.elapsed() < ASKED_LATELY))
    }

    /// Counts some of the posts that came since the last step. True when there is nothing left
    /// that is worth it.
    pub fn count_posts_step(&self) -> Result<bool, ContractError> {
        self.count_posts_for(STEP, || ())
    }

    fn count_posts_for(
        &self,
        time: Duration,
        before_write: impl FnOnce(),
    ) -> Result<bool, ContractError> {
        let step = self.with_reader(|db| {
            let tx = db.unchecked_transaction().map_err(persistence)?;
            let before = PostCounts::read(&tx)?;
            if last_location(&tx)? - before.up_to < WORTH_KEEPING {
                return Ok(None);
            }
            let mut after = before.clone();
            after.go_on(&tx, Some(time))?;
            Ok(Some((before, after)))
        })?;
        let Some((before, after)) = step else {
            return Ok(true);
        };
        before_write();
        let mut handle = self.lock_after_others()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        // Posts were removed meanwhile, so this step is done again.
        if PostCounts::read(&tx)? == before {
            after.write(&tx)?;
            tx.commit().map_err(persistence)?;
        }
        Ok(false)
    }
}

#[cfg(test)]
#[path = "post_counts_tests.rs"]
mod tests;
