//! What each provider's part of a newsgroup says about completeness: which article numbers were
//! read, which gave no answer, and what a crawl found.
use super::repository::{persistence, validate_bounds};
use super::{Found, SqliteCatalog};
use crate::settings;
use bindiggity_contracts::{ContractError, EpochId, GroupId, JobId, ProviderEndpointId};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Lowest and highest article number that a provider listed at the last crawl. Not in a backup.
pub(crate) const BOUNDS_KEY: &str = "crawl_group_bounds";

/// `CROSS JOIN` keeps the order of the tables. SQLite's statistics are far from the truth in a
/// catalog that grows all the time, and with some it would read every post instead of five.
const OLDEST_POSTS: &str = "
    SELECT a.post_date_utc FROM article_locations l CROSS JOIN articles a USING (article_id)
    WHERE l.epoch_id=?1 ORDER BY l.article_number LIMIT 5";

type Range = (u64, u64);

/// How a crawl stands, kept in its job: where a recrawl goes on after a pause, and its finds.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CrawlOutcome {
    /// Headers that the provider sent.
    pub headers: u64,
    #[serde(flatten)]
    pub found: Found,
    /// The first article number that a recrawl has not read again yet.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_article: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LastRecrawl {
    pub job_id: JobId,
    pub state: String,
    pub updated_at_utc: i64,
    pub outcome: CrawlOutcome,
}

/// One provider's part of a newsgroup, in article numbers. Every number that the provider lists
/// is in exactly one of `read`, `unread`, `unanswered`, `unreadable` and `removed`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProviderCoverage {
    pub endpoint_id: ProviderEndpointId,
    pub epoch_id: EpochId,
    /// Absent until a crawl has asked for them.
    pub first_article: Option<u64>,
    pub last_article: Option<u64>,
    pub listed: u64,
    pub read: u64,
    pub unread: u64,
    /// In ranges from which the provider left numbers out. A crawl asks for them once more.
    pub unanswered: u64,
    /// The provider's answer could not be understood or contradicts the catalog.
    pub unreadable: u64,
    /// Removed from the catalog, such as posts past the limit for keeping them.
    pub removed: u64,
    pub last_recrawl: Option<LastRecrawl>,
}

impl SqliteCatalog {
    /// The date of the oldest posts on record under each numbering. It is the middle one of the
    /// few with the lowest article numbers, because posters set the dates and some are wrong.
    pub fn oldest_posts(
        &self,
        epochs: impl IntoIterator<Item = EpochId>,
    ) -> Result<BTreeMap<EpochId, i64>, ContractError> {
        self.with_reader(|db| {
            let mut stmt = db.prepare(OLDEST_POSTS).map_err(persistence)?;
            let mut oldest = BTreeMap::new();
            for epoch in epochs {
                let mut dates = stmt
                    .query_map([epoch.get()], |r| r.get::<_, Option<i64>>(0))
                    .and_then(|rows| {
                        rows.filter_map(Result::transpose)
                            .collect::<Result<Vec<_>, _>>()
                    })
                    .map_err(persistence)?;
                dates.sort_unstable();
                oldest.extend(dates.get(dates.len() / 2).map(|&date| (epoch, date)));
            }
            Ok(oldest)
        })
    }

    pub(crate) fn record_group_bounds(
        &self,
        epoch: EpochId,
        bounds: Range,
    ) -> Result<(), ContractError> {
        let handle = self.lock()?;
        let mut all: BTreeMap<EpochId, Range> =
            settings::read(&handle.conn, BOUNDS_KEY)?.unwrap_or_default();
        if all.insert(epoch, bounds) == Some(bounds) {
            return Ok(());
        }
        let json = serde_json::to_string(&all).map_err(persistence)?;
        settings::write(&handle.conn, BOUNDS_KEY, &json)
    }

    /// The parts of `low..=high` whose posts were removed from the catalog.
    pub(crate) fn removed_ranges(
        &self,
        epoch: EpochId,
        low: u64,
        high: u64,
    ) -> Result<Vec<Range>, ContractError> {
        self.with_reader(|db| {
            db.prepare_cached(
                "SELECT max(range_start,?2),min(range_end,?3) FROM crawl_ranges
                 WHERE epoch_id=?1 AND state='pruned' AND range_end>=?2 AND range_start<=?3
                 ORDER BY range_start",
            )
            .and_then(|mut q| {
                q.query_map(params![epoch.get(), low as i64, high as i64], |r| {
                    Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? as u64))
                })?
                .collect()
            })
            .map_err(persistence)
        })
    }

    /// The next chunks of a recrawl: everything but removed posts and what a crawl reads now.
    pub(crate) fn plan_recrawl_ranges(
        &self,
        epoch: EpochId,
        low: u64,
        high: u64,
        chunk_size: u64,
        max_chunks: usize,
    ) -> Result<Vec<Range>, ContractError> {
        validate_bounds(low, high)?;
        let mut taken = self.removed_ranges(epoch, low, high)?;
        taken.extend(self.with_reader(|db| {
            db.prepare_cached(
                "SELECT max(range_start,?2),min(range_end,?3) FROM crawl_range_leases
                 WHERE epoch_id=?1 AND expires_at_utc>unixepoch()
                   AND range_end>=?2 AND range_start<=?3",
            )
            .and_then(|mut q| {
                q.query_map(params![epoch.get(), low as i64, high as i64], |r| {
                    Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? as u64))
                })?
                .collect::<rusqlite::Result<Vec<Range>>>()
            })
            .map_err(persistence)
        })?);
        taken.sort_unstable();
        let mut chunks = Vec::new();
        let mut cursor = low;
        for (start, end) in taken.into_iter().chain([(high + 1, high)]) {
            while cursor < start {
                if chunks.len() == max_chunks {
                    return Ok(chunks);
                }
                let last = cursor.saturating_add(chunk_size - 1).min(start - 1);
                chunks.push((cursor, last));
                cursor = last + 1;
            }
            cursor = cursor.max(end + 1);
        }
        Ok(chunks)
    }

    /// Keep a crawl's finds with its job, so that they survive a pause and can be shown.
    pub fn record_crawl_outcome(
        &self,
        job: JobId,
        outcome: &CrawlOutcome,
    ) -> Result<(), ContractError> {
        self.lock()?
            .conn
            .execute(
                "UPDATE durable_jobs SET payload_json=json_set(payload_json,'$.outcome',json(?2))
                 WHERE job_id=?1",
                params![
                    job.get(),
                    serde_json::to_string(outcome).map_err(persistence)?
                ],
            )
            .map_err(persistence)?;
        Ok(())
    }

    /// How completely a newsgroup was read from each provider that was crawled for it.
    pub fn group_coverage(&self, group: GroupId) -> Result<Vec<ProviderCoverage>, ContractError> {
        self.with_reader(|db| {
            let bounds: BTreeMap<EpochId, Range> =
                settings::read(db, BOUNDS_KEY)?.unwrap_or_default();
            let epochs: Vec<(i64, i64)> = db
                .prepare(
                    "SELECT endpoint_id,max(epoch_id) FROM numbering_epochs
                     WHERE group_id=? AND status='active' GROUP BY endpoint_id",
                )
                .and_then(|mut q| {
                    q.query_map([group.get()], |r| Ok((r.get(0)?, r.get(1)?)))?
                        .collect()
                })
                .map_err(persistence)?;
            let mut states = db
                .prepare(
                    "SELECT state,sum(min(range_end,?3)-max(range_start,?2)+1) FROM crawl_ranges
                     WHERE epoch_id=?1 AND range_end>=?2 AND range_start<=?3 GROUP BY state",
                )
                .map_err(persistence)?;
            let mut recrawl = db
                .prepare(
                    "SELECT j.job_id,j.state,j.updated_at_utc,json_extract(j.payload_json,'$.outcome')
                     FROM durable_jobs j JOIN numbering_epochs e
                       ON e.epoch_id=CAST(json_extract(j.payload_json,'$.epoch_id') AS INTEGER)
                     WHERE j.kind='header_crawl' AND json_extract(j.payload_json,'$.recrawl')
                       AND e.endpoint_id=? AND e.group_id=? ORDER BY j.job_id DESC LIMIT 1",
                )
                .map_err(persistence)?;
            let mut all = Vec::new();
            for (endpoint, epoch) in epochs {
                let known = bounds.get(&EpochId(epoch)).copied();
                let (low, high) = known.unwrap_or((1, 0));
                let mut one = ProviderCoverage {
                    endpoint_id: ProviderEndpointId(endpoint),
                    epoch_id: EpochId(epoch),
                    first_article: known.map(|b| b.0),
                    last_article: known.map(|b| b.1),
                    listed: (high + 1).saturating_sub(low),
                    read: 0,
                    unread: 0,
                    unanswered: 0,
                    unreadable: 0,
                    removed: 0,
                    last_recrawl: None,
                };
                let mut rows = states
                    .query(params![epoch, low as i64, high as i64])
                    .map_err(persistence)?;
                while let Some(row) = rows.next().map_err(persistence)? {
                    let count = row.get::<_, i64>(1).map_err(persistence)? as u64;
                    match row.get_ref(0).map_err(persistence)?.as_str() {
                        Ok("processed") => one.read = count,
                        Ok("partial") => one.unanswered = count,
                        Ok("unresolved") => one.unreadable = count,
                        Ok("pruned") => one.removed = count,
                        _ => {}
                    }
                }
                one.unread = one
                    .listed
                    .saturating_sub(one.read + one.unanswered + one.unreadable + one.removed);
                one.last_recrawl = recrawl
                    .query_row([endpoint, group.get()], |r| {
                        Ok(LastRecrawl {
                            job_id: JobId(r.get(0)?),
                            state: r.get(1)?,
                            updated_at_utc: r.get(2)?,
                            outcome: r
                                .get::<_, Option<String>>(3)?
                                .and_then(|json| serde_json::from_str(&json).ok())
                                .unwrap_or_default(),
                        })
                    })
                    .optional()
                    .map_err(persistence)?;
                all.push(one);
            }
            Ok(all)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::browse_tests::{catalog, sql};

    #[test]
    fn the_oldest_post_is_found_without_reading_every_post() {
        let (fx, _, epochs) = catalog(400);
        let cat = &fx.catalog;
        let expected = cat.oldest_posts(epochs.clone()).unwrap();
        assert_eq!(expected.len(), epochs.len());
        // Statistics as they were in a catalog of 170 million posts, taken when it had a tenth.
        sql(
            cat,
            "ANALYZE;
             DELETE FROM sqlite_stat4 WHERE tbl IN ('articles','article_locations');
             DELETE FROM sqlite_stat1 WHERE tbl IN ('articles','article_locations');
             INSERT INTO sqlite_stat1 VALUES
                ('articles',NULL,'12547786'),
                ('article_locations','sqlite_autoindex_article_locations_1','110807518 22161504 1'),
                ('article_locations','idx_article_locations_article','110807518 1');",
        );
        let db = cat.open_dedicated_read_connection().unwrap();
        let plan: Vec<String> = db
            .prepare(&format!("EXPLAIN QUERY PLAN {OLDEST_POSTS}"))
            .unwrap()
            .query_map([epochs[0].get()], |r| r.get(3))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(plan[0].starts_with("SEARCH l "), "{plan:?}");
        assert!(plan.iter().all(|step| !step.contains("SCAN")), "{plan:?}");
        assert_eq!(cat.oldest_posts(epochs).unwrap(), expected);
        drop(db);
        fx.cleanup();
    }
}
