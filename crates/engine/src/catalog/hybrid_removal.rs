//! Replayable, cursor-based group retirement. The writer gate covers planning,
//! physical pruning, and publication. Each advance seeks directly to the durable
//! cursor, independently of the number of earlier observations.
use super::{
    hybrid_coordinator::{
        ColdMutation, HybridCoordinator, PrunedLocation, RetirementProgress, RuleUpdate,
        StagedBatchPayload,
    },
    hybrid_policy::{
        decode, ids, protected_during_retirement, recompute_affected_file_rules, retired,
    },
    lazy_singleton::singleton_promotion,
    published_cut::{ColdSnapshot, PairedReadView},
    repository::persistence,
};
use bindiggity_cold_store::{
    WriteBatch,
    cf::Family,
    codec::{
        Article, ArticleLocationKey, ArticleSegmentKey, Codec, Location, LocationKey, SegmentKey,
        Unpromoted, UnpromotedKey,
    },
};
use bindiggity_contracts::{ContractError, EpochId, FileId, GroupId};
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Instant,
};

type Result<T> = std::result::Result<T, ContractError>;

#[derive(Default, Debug, PartialEq, Eq)]
pub struct RetirementBatchMetrics {
    pub logical_disappearance_ms: u128,
    pub batch_elapsed_ms: u128,
    pub delete_range_ms: u128,
    pub observations: usize,
    pub enumeration_complete: bool,
}

/// Writers must check under the same hybrid writer guard used for Step A.
pub fn assert_epoch_writable(db: &Connection, epoch: EpochId) -> Result<()> {
    if retired(db, epoch.get())? {
        return Err(ContractError::InvalidQuery(
            "source epoch is retiring or pruned".into(),
        ));
    }
    Ok(())
}

/// Caller-supplied inputs, including file/epoch counts, before any bridge
/// derivation. `commit_locked` separately fences the final source writes.
pub fn assert_batch_writable(
    view: &PairedReadView<'_>,
    payload: &StagedBatchPayload,
    mutations: &[ColdMutation],
) -> Result<()> {
    assert_sources_writable(view.sqlite_tx, view.cold_snapshot, payload, mutations)?;
    for &(_, epoch, _) in &payload.file_epoch_deltas {
        assert_epoch_writable(view.sqlite_tx, EpochId(epoch))?;
    }
    Ok(())
}

/// The commit fence for every non-retirement batch: no coordinate, browse key,
/// crawl range or unpromoted count may enter an epoch of a retiring group.
/// Derived file/epoch counts are exempt. A promotion still counts a retiring
/// source until the retirement batch that prunes it decrements the count.
pub(super) fn assert_sources_writable(
    db: &Connection,
    cold: &dyn ColdSnapshot,
    payload: &StagedBatchPayload,
    mutations: &[ColdMutation],
) -> Result<()> {
    let mut epochs: BTreeSet<i64> = payload.crawl_ranges.iter().map(|r| r.epoch_id).collect();
    epochs.extend(
        payload
            .unpromoted_epoch_deltas
            .iter()
            .map(|&(epoch, _)| epoch),
    );
    for m in mutations {
        let epoch = match m.family {
            Family::Loc | Family::LocOverride => decode::<LocationKey>(&m.key)?.epoch_id,
            Family::Unpromoted => decode::<UnpromotedKey>(&m.key)?.epoch_id,
            Family::LocById | Family::ArtLoc => {
                let old = cold.get_cf(m.family, &m.key)?;
                if let Some(bytes) = old {
                    epochs.insert(
                        i64::try_from(decode::<LocationKey>(&bytes)?.epoch_id)
                            .map_err(persistence)?,
                    );
                }
                let Some(bytes) = &m.value else {
                    continue;
                };
                decode::<LocationKey>(bytes)?.epoch_id
            }
            _ => continue,
        };
        epochs.insert(i64::try_from(epoch).map_err(persistence)?);
    }
    for epoch in epochs {
        assert_epoch_writable(db, EpochId(epoch))?;
    }
    Ok(())
}

fn state(db: &Connection, group: GroupId) -> Result<Option<RetirementProgress>> {
    db.query_row("SELECT group_id,epoch_id,state,cursor_article_number,enumeration_complete FROM group_retirement_state WHERE group_id=?",
        [group.get()],|r|Ok(RetirementProgress{group_id:r.get(0)?,epoch_id:r.get(1)?,state:r.get(2)?,cursor_article_number:r.get(3)?,enumeration_complete:r.get(4)?})).optional().map_err(persistence)
}

fn payload(c: &HybridCoordinator) -> Result<StagedBatchPayload> {
    let cut = c.published()?;
    Ok(StagedBatchPayload {
        catalog_uuid: cut.catalog_uuid,
        batch_id: cut.last_applied_batch_id + 1,
        bump_catalog_revision: true,
        ..Default::default()
    })
}

pub fn begin_group_retirement(
    c: &HybridCoordinator,
    group: GroupId,
    epoch: EpochId,
) -> Result<RetirementBatchMetrics> {
    let start = Instant::now();
    let mut writer = c.writer()?;
    c.require_healthy()?;
    let mut p = payload(c)?;
    {
        let h = c.catalog.lock()?;
        let member = h
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM numbering_epochs WHERE epoch_id=? AND group_id=?)",
                params![epoch.get(), group.get()],
                |r| r.get::<_, bool>(0),
            )
            .map_err(persistence)?;
        if !member {
            return Err(persistence("epoch does not belong to retiring group"));
        }
        if let Some(r) = state(&h.conn, group)? {
            return Ok(RetirementBatchMetrics {
                enumeration_complete: r.enumeration_complete,
                ..Default::default()
            });
        }
        p.retirement_progress.push(RetirementProgress {
            group_id: group.get(),
            epoch_id: epoch.get(),
            state: "retiring".into(),
            cursor_article_number: 0,
            enumeration_complete: false,
        });
    }
    c.commit_retirement_locked(&mut writer, p, Vec::new(), || Ok(()))?;
    Ok(RetirementBatchMetrics {
        logical_disappearance_ms: start.elapsed().as_millis(),
        ..Default::default()
    })
}

fn delete(family: Family, key: impl Codec) -> ColdMutation {
    ColdMutation {
        family,
        key: key.encode(),
        value: None,
    }
}

type OwnerEdges = Vec<(ArticleSegmentKey, SegmentKey)>;

fn owner_edges(view: &PairedReadView<'_>, article: u64) -> Result<OwnerEdges> {
    let mut edges = Vec::new();
    for row in view.cold_snapshot.prefix(Family::ArtSeg, &article.encode()) {
        let (reverse, forward) = row?;
        edges.push((decode(&reverse)?, decode(&forward)?));
    }
    Ok(edges)
}

struct Disposition {
    retained: BTreeSet<i64>,
    /// Unreferenced promoted files whose every source is retiring. Step B
    /// removes their hot rows atomically with this batch's cold prune.
    deleted_hot: BTreeSet<i64>,
}

// One indexed reference query for this page's distinct owners. No predicate
// rule is expanded against the rest of the catalog.
fn retained_owners(view: &PairedReadView<'_>, owners: &BTreeSet<i64>) -> Result<Disposition> {
    let sql = "WITH candidates(id) AS (SELECT value FROM json_each(?1))
        SELECT id FROM candidates WHERE
        EXISTS(SELECT 1 FROM bookmarks WHERE (target_kind='file' AND target_id=id) OR
          (target_kind='set' AND target_id IN (SELECT set_id FROM set_members WHERE file_id=id)))
        OR EXISTS(SELECT 1 FROM local_copies WHERE file_id=id)
        OR EXISTS(SELECT 1 FROM selection_manifest_items WHERE file_id=id)
        OR EXISTS(SELECT 1 FROM filesystem_operations WHERE file_id=id AND (state='publishing' OR (state='staging' AND op_id NOT IN (SELECT op_id FROM download_partials))))
        OR EXISTS(SELECT 1 FROM set_members m JOIN sets s USING(set_id) WHERE file_id=id AND
            (m.origin='user_confirmed' OR s.user_confirmed OR s.membership_locked OR s.sequence_locked))
        OR EXISTS(SELECT 1 FROM file_segments s WHERE s.file_id=id AND NOT EXISTS
            (SELECT 1 FROM article_locations l WHERE l.article_id=s.article_id))
        OR EXISTS(SELECT 1 FROM file_segments s JOIN article_locations l USING(article_id)
            JOIN numbering_epochs e USING(epoch_id) WHERE s.file_id=id AND NOT EXISTS
            (SELECT 1 FROM group_retirement_state r WHERE r.group_id=e.group_id OR r.epoch_id=l.epoch_id))";
    let json = serde_json::to_string(owners).map_err(persistence)?;
    let mut keep: BTreeSet<_> = ids(view.sqlite_tx, sql, [json])?.into_iter().collect();
    let protect = view
        .sqlite_tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM policy_rules WHERE enabled AND axis='protect')",
            [],
            |r| r.get::<_, bool>(0),
        )
        .map_err(persistence)?;
    for &id in owners {
        if keep.contains(&id) {
            continue;
        }
        if (protect && protected_during_retirement(view, FileId(id))?) || file_survives(view, id)? {
            keep.insert(id);
        }
    }
    // Never turn an unreferenced promoted file into an apparently source-free
    // NZB file: stage its hot-row deletion. A row that any non-cascading
    // child still references is retained instead, so Step B cannot fail.
    let mut hot = view
        .sqlite_tx
        .prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM file_segments WHERE file_id=?1)
            OR EXISTS(SELECT 1 FROM set_members WHERE file_id=?1)
            OR EXISTS(SELECT 1 FROM local_copies WHERE file_id=?1)
            OR EXISTS(SELECT 1 FROM selection_manifest_items WHERE file_id=?1)
            OR EXISTS(SELECT 1 FROM filesystem_operations WHERE file_id=?1)
            FROM files WHERE file_id=?1",
        )
        .map_err(persistence)?;
    let mut deleted_hot = BTreeSet::new();
    let unreferenced: Vec<i64> = owners.difference(&keep).copied().collect();
    for id in unreferenced {
        match hot
            .query_row([id], |r| r.get::<_, bool>(0))
            .optional()
            .map_err(persistence)?
        {
            Some(true) => {
                keep.insert(id);
            }
            Some(false) => {
                deleted_hot.insert(id);
            }
            None => {}
        }
    }
    Ok(Disposition {
        retained: keep,
        deleted_hot,
    })
}

// A different part can keep the logical file alive. Its source-less NZB
// segment is also a reference to the Message-ID.
fn file_survives(view: &PairedReadView<'_>, file: i64) -> Result<bool> {
    for row in view.cold_snapshot.prefix(Family::Seg, &file.encode()) {
        let (_, segment) = row?;
        let article = decode::<bindiggity_cold_store::codec::Segment>(&segment)?.article_id;
        let mut observed = false;
        for location in view.cold_snapshot.prefix(Family::ArtLoc, &article.encode()) {
            let (_, coord) = location?;
            observed = true;
            if !retired(
                view.sqlite_tx,
                decode::<LocationKey>(&coord)?.epoch_id as i64,
            )? {
                return Ok(true);
            }
        }
        if !observed {
            return Ok(true);
        }
    }
    Ok(false)
}

type Observation = (LocationKey, Location);

// Start at cursor+1, rather than filtering all the preceding keys on restart.
// The caller holds the coordinator writer gate and has checked its health.
fn page(
    c: &HybridCoordinator,
    epoch: i64,
    cursor: i64,
    limit: usize,
) -> Result<(Vec<Observation>, bool)> {
    let snapshot = c.cold.snapshot();
    let mut it = snapshot.raw_iterator_cf(&c.cold.cf_handle(Family::Loc));
    let prefix = epoch.encode();
    let start = LocationKey {
        epoch_id: epoch as u64,
        article_number: (cursor as u64) + 1,
    };
    it.seek(start.encode());
    let mut rows = Vec::new();
    while rows.len() < limit {
        let Some((k, v)) = it.item() else {
            break;
        };
        if !k.starts_with(&prefix) {
            break;
        }
        rows.push((decode(k)?, decode(v)?));
        it.next();
    }
    it.status().map_err(persistence)?;
    let end = it.key().is_none_or(|k| !k.starts_with(&prefix));
    Ok((rows, end))
}

fn prune_article(
    view: &PairedReadView<'_>,
    article: u64,
    records: &[&Observation],
    segments: OwnerEdges,
    retained: &BTreeSet<i64>,
    p: &mut StagedBatchPayload,
    changes: &mut Vec<ColdMutation>,
) -> Result<()> {
    let created_revision = view
        .cut
        .catalog_revision
        .checked_add(1)
        .ok_or_else(|| persistence("revision exhausted"))?;
    let owners: BTreeSet<_> = segments
        .iter()
        .map(|(_, key)| i64::try_from(key.file_id).map_err(persistence))
        .collect::<Result<_>>()?;
    let preserve_evidence = !owners.is_disjoint(retained);
    let removing: BTreeSet<_> = records.iter().map(|(_, v)| v.location_id).collect();
    let mut external = None;
    let mut remaining = None;
    for row in view.cold_snapshot.prefix(Family::ArtLoc, &article.encode()) {
        let (k, v) = row?;
        let loc = decode::<ArticleLocationKey>(&k)?.location_id;
        let epoch = decode::<LocationKey>(&v)?.epoch_id;
        if !removing.contains(&loc) {
            remaining.get_or_insert((loc, epoch));
            if !retired(view.sqlite_tx, epoch as i64)? {
                external = Some((loc, epoch));
                break;
            }
        }
    }
    let header: Article = decode(
        &view
            .cold_snapshot
            .get_cf(Family::Art, &article.encode())?
            .ok_or_else(|| persistence("missing article during retirement"))?,
    )?;
    for (key, loc) in records.iter().copied() {
        changes.push(delete(Family::LocById, loc.location_id));
        changes.push(delete(
            Family::ArtLoc,
            ArticleLocationKey {
                article_id: article,
                location_id: loc.location_id,
            },
        ));
        // Point-deleting the enumerated key too lets finalization detect any
        // unfenced/legacy write behind the cursor before issuing DeleteRange.
        changes.push(delete(Family::Loc, key.clone()));
        if !preserve_evidence {
            changes.push(delete(Family::LocOverride, key.clone()));
        }
        p.pre_delete_prune_identities.push(PrunedLocation {
            epoch_id: key.epoch_id as i64,
            article_number: i64::try_from(key.article_number).map_err(persistence)?,
            location_id: i64::try_from(loc.location_id).map_err(persistence)?,
            article_id: i64::try_from(article).map_err(persistence)?,
            file_ids: owners.iter().copied().collect(),
            segment_ids: segments
                .iter()
                .map(|(s, _)| i64::try_from(s.segment_id).map_err(persistence))
                .collect::<Result<_>>()?,
        });
    }
    for file in owners {
        // A cross-post has a single browse owner. Transfer its owner and count
        // once, even when several observations in this batch belong to it.
        let old = UnpromotedKey {
            epoch_id: records[0].0.epoch_id,
            post_date_utc: header.post_date_utc,
            file_id: file as u64,
        };
        if let Some(bytes) = view
            .cold_snapshot
            .get_cf(Family::Unpromoted, &old.encode())?
        {
            let mut singleton: Unpromoted = decode(&bytes)?;
            if removing.contains(&singleton.location_id) {
                let next = external.or(remaining);
                if next.is_none_or(|(_, epoch)| epoch != old.epoch_id) {
                    changes.push(delete(Family::Unpromoted, old.clone()));
                    p.unpromoted_epoch_deltas.push((old.epoch_id as i64, -1));
                }
                if let Some((location_id, epoch_id)) = next {
                    singleton.location_id = location_id;
                    changes.push(ColdMutation {
                        family: Family::Unpromoted,
                        key: UnpromotedKey {
                            epoch_id,
                            ..old.clone()
                        }
                        .encode(),
                        value: Some(singleton.encode()),
                    });
                    if epoch_id != old.epoch_id {
                        p.unpromoted_epoch_deltas.push((epoch_id as i64, 1));
                    }
                } else if retained.contains(&file) {
                    // The last browse key of a retained singleton goes away.
                    // Materialize its hot row in the same batch so it stays
                    // reachable (and is not left unpromotable) after the prune.
                    p.promoted_files.push(singleton_promotion(
                        file as u64,
                        &header,
                        created_revision,
                    )?);
                }
            }
        }
    }
    if remaining.is_none() {
        for (reverse, forward) in segments {
            if !retained.contains(&(forward.file_id as i64)) {
                changes.push(delete(Family::ArtSeg, reverse));
                changes.push(delete(Family::Seg, forward));
            }
        }
        if !preserve_evidence {
            if let Some(mid) = header.message_id {
                changes.push(ColdMutation {
                    family: Family::Mid,
                    key: mid,
                    value: None,
                });
            }
            changes.push(delete(Family::Art, article));
        }
    }
    Ok(())
}

// Each cursor row is one distinct location. Multiple parts or variants
// pointing at its article have already been reduced to distinct owners.
fn stage_removal_bridges(
    view: &PairedReadView<'_>,
    changes: &[ColdMutation],
    batch: &mut StagedBatchPayload,
) -> Result<()> {
    let mut epoch_counts = BTreeMap::<(i64, i64), i64>::new();
    let mut rule_pairs = BTreeSet::new();
    let mut promoted = view
        .sqlite_tx
        .prepare_cached("SELECT 1 FROM files WHERE file_id=?")
        .map_err(persistence)?;
    for loc in &batch.pre_delete_prune_identities {
        let rules = ids(view.sqlite_tx,
            "SELECT rule_id FROM policy_ruled_locations WHERE location_id=?1 UNION
            SELECT rule_id FROM policy_rules WHERE target_kind='source_observation' AND target_id=?1",
            [loc.location_id])?;
        batch
            .policy_ruled_locations
            .extend(rules.iter().map(|&rule_id| RuleUpdate {
                target_id: loc.location_id,
                rule_id,
                present: false,
            }));
        for &file in &loc.file_ids {
            if promoted.exists([file]).map_err(persistence)? {
                *epoch_counts.entry((file, loc.epoch_id)).or_default() -= 1;
            }
            rule_pairs.extend(rules.iter().map(|&rule| (file, rule)));
        }
    }
    batch.file_epoch_deltas.extend(
        epoch_counts
            .into_iter()
            .map(|((file, epoch), delta)| (file, epoch, delta)),
    );
    batch.policy_affected_file_rules = recompute_affected_file_rules(
        view,
        changes,
        &batch.policy_ruled_locations,
        &rule_pairs.into_iter().collect::<Vec<_>>(),
    )?;
    Ok(())
}

pub fn advance_group_retirement_batch(
    c: &HybridCoordinator,
    group: GroupId,
    batch_limit: usize,
) -> Result<RetirementBatchMetrics> {
    advance_with_hook(c, group, batch_limit, || Ok(()))
}

fn advance_with_hook(
    c: &HybridCoordinator,
    group: GroupId,
    limit: usize,
    hook: impl FnOnce() -> std::io::Result<()>,
) -> Result<RetirementBatchMetrics> {
    if limit == 0 {
        return Err(persistence("retirement batch limit must be positive"));
    }
    let start = Instant::now();
    let mut writer = c.writer()?;
    c.require_healthy()?;
    let mut p = payload(c)?;
    let mut changes = Vec::new();
    let (n, complete) = c.with_paired_cut(|view| {
        let mut progress =
            state(view.sqlite_tx, group)?.ok_or_else(|| persistence("unknown retirement"))?;
        if progress.enumeration_complete {
            return Ok((0, true));
        }
        let epochs: BTreeSet<_> = ids(
            view.sqlite_tx,
            "SELECT epoch_id FROM numbering_epochs WHERE group_id=?",
            [group.get()],
        )?
        .into_iter()
        .collect();
        if !epochs.contains(&progress.epoch_id) {
            return Err(persistence("retirement epoch changed group"));
        }
        if progress.cursor_article_number == 0 {
            // Phase one records the requested epoch. Start enumeration at the
            // group's lowest outstanding coordinate, even if that epoch was
            // not the active epoch when retirement began.
            for &epoch in epochs.range(..progress.epoch_id) {
                if !page(c, epoch, 0, 1)?.0.is_empty() {
                    progress.epoch_id = epoch;
                    break;
                }
            }
        }
        let (records, end) = page(c, progress.epoch_id, progress.cursor_article_number, limit)?;
        let mut articles = BTreeMap::<u64, Vec<&Observation>>::new();
        for r in &records {
            articles.entry(r.1.article_id).or_default().push(r);
        }
        let mut owners = BTreeSet::new();
        let mut edges = BTreeMap::new();
        for &article in articles.keys() {
            let segments = owner_edges(view, article)?;
            for (_, key) in &segments {
                owners.insert(i64::try_from(key.file_id).map_err(persistence)?);
            }
            edges.insert(article, segments);
        }
        let disposition = retained_owners(view, &owners)?;
        for (article, observations) in articles {
            let segments = edges.remove(&article).expect("collected article owners");
            prune_article(
                view,
                article,
                &observations,
                segments,
                &disposition.retained,
                &mut p,
                &mut changes,
            )?;
        }
        p.deleted_file_ids.extend(disposition.deleted_hot);
        if let Some((key, _)) = records.last() {
            progress.cursor_article_number =
                i64::try_from(key.article_number).map_err(persistence)?;
        }
        if end {
            progress.enumeration_complete = true;
            for &epoch in &epochs {
                if epoch > progress.epoch_id && !page(c, epoch, 0, 1)?.0.is_empty() {
                    progress.epoch_id = epoch;
                    progress.cursor_article_number = 0;
                    progress.enumeration_complete = false;
                    break;
                }
            }
        }
        let complete = progress.enumeration_complete;
        p.retirement_progress.push(progress);
        stage_removal_bridges(view, &changes, &mut p)?;
        Ok((records.len(), complete))
    })?;
    if !p.retirement_progress.is_empty() {
        c.commit_retirement_locked(&mut writer, p, changes, hook)?;
    }
    Ok(RetirementBatchMetrics {
        batch_elapsed_ms: start.elapsed().as_millis(),
        observations: n,
        enumeration_complete: complete,
        ..Default::default()
    })
}

/// Range tombstones are idempotent. A crash after their WAL sync and before
/// the final progress publication resumes from the completed enumeration.
pub fn finalize_group_retirement(
    c: &HybridCoordinator,
    group: GroupId,
) -> Result<RetirementBatchMetrics> {
    let mut writer = c.writer()?;
    c.require_healthy()?;
    let mut p = payload(c)?;
    let epochs = {
        let h = c.catalog.lock()?;
        let mut progress =
            state(&h.conn, group)?.ok_or_else(|| persistence("unknown retirement"))?;
        if !progress.enumeration_complete {
            return Err(persistence("retirement enumeration incomplete"));
        }
        if progress.state == "pruned" {
            return Ok(RetirementBatchMetrics {
                enumeration_complete: true,
                ..Default::default()
            });
        }
        let epochs = ids(
            &h.conn,
            "SELECT epoch_id FROM numbering_epochs WHERE group_id=?",
            [group.get()],
        )?;
        if !epochs.contains(&progress.epoch_id) {
            return Err(persistence("retirement epoch changed group"));
        }
        progress.state = "pruned".into();
        p.retirement_progress.push(progress);
        epochs
    };
    let start = Instant::now();
    let mut ranges = WriteBatch::default();
    for epoch in epochs {
        let begin = epoch.encode();
        let end = (u64::try_from(epoch).map_err(persistence)? + 1).encode();
        for family in [Family::Loc, Family::Unpromoted] {
            if c.cold
                .prefix_iterator_cf(family, &begin)
                .next()
                .transpose()
                .map_err(persistence)?
                .is_some()
            {
                return Err(persistence("source appeared behind retirement cursor"));
            }
            ranges.delete_range_cf(&c.cold.cf_handle(family), &begin, &end);
        }
    }
    c.cold.write_batch_sync(ranges).map_err(persistence)?;
    let delete_range_ms = start.elapsed().as_millis();
    c.commit_retirement_locked(&mut writer, p, Vec::new(), || Ok(()))?;
    Ok(RetirementBatchMetrics {
        delete_range_ms,
        enumeration_complete: true,
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{
        hybrid_coordinator::{CrawlSubrange, tests::Fixture},
        hybrid_policy::tests::ingest,
        lazy_singleton::{
            PromotionReason, ScanLimits, browse_unidentified_merged, scan_unidentified_predicate,
        },
        test_support::{count, seed_epoch},
    };
    use std::{
        sync::atomic::AtomicBool,
        time::{Duration, Instant},
    };

    fn visible(c: &HybridCoordinator) -> (Vec<FileId>, u64, u64) {
        c.with_paired_cut(|v| {
            let page = browse_unidentified_merged(v, 0, 50)?;
            let limits = ScanLimits {
                max_rows: 1000,
                max_bytes: 1 << 20,
                deadline: Instant::now() + Duration::from_secs(30),
            };
            let scan =
                scan_unidentified_predicate(v, limits, &AtomicBool::new(false), |_| true, |_| {})?;
            Ok((
                page.items.iter().map(|r| r.file_id).collect(),
                page.total_distinct,
                scan.total_distinct,
            ))
        })
        .unwrap()
    }

    fn retire(c: &HybridCoordinator, group: GroupId) {
        while !advance_group_retirement_batch(c, group, 1)
            .unwrap()
            .enumeration_complete
        {}
        finalize_group_retirement(c, group).unwrap();
    }

    fn hot_rows(c: &HybridCoordinator, file: FileId, table: &str) -> i64 {
        count(
            &c.catalog,
            &format!("SELECT count(*) FROM {table} WHERE file_id={}", file.get()),
        )
    }

    #[test]
    fn durable_cursor_replays_and_preserves_crosspost_and_protected_override() {
        let fixture = Fixture::new();
        let c = fixture.open().unwrap();
        seed_epoch(&c.catalog);
        c.catalog
            .lock()
            .unwrap()
            .conn
            .execute_batch(
                "INSERT INTO newsgroups(group_id,group_name) VALUES(2,'outside');
            INSERT INTO numbering_epochs VALUES(2,1,2,1,'active',0),(3,1,1,2,'obsolete',0);",
            )
            .unwrap();
        let shared = ingest(&c, 2, 1, "<shared>", "canonical");
        let exclusive = ingest(&c, 1, 1, "<exclusive>", "exclusive");
        assert_eq!(ingest(&c, 1, 2, "<shared>", "observation"), shared);
        c.promote_singleton(shared, PromotionReason::UserAction)
            .unwrap();
        c.catalog.lock().unwrap().conn.execute("INSERT INTO bookmarks(target_kind,target_id,label,created_at_utc) VALUES('file',?,'saved',0)",[shared.get()]).unwrap();
        let cross = ingest(&c, 1, 3, "<cross>", "crosspost");
        assert_eq!(ingest(&c, 2, 3, "<cross>", "crosspost"), cross);
        let obsolete = ingest(&c, 3, 1, "<obsolete>", "earlier epoch");
        let (items, total, scanned) = visible(&c);
        assert!(items.contains(&obsolete));
        assert_eq!((total, scanned), (4, 4));
        let before = c.published().unwrap();
        begin_group_retirement(&c, GroupId(1), EpochId(1)).unwrap();
        assert!(c.published().unwrap().catalog_revision > before.catalog_revision);
        assert!(!c.authorize_file_now(exclusive).unwrap().allowed);
        assert!(!c.authorize_file_now(obsolete).unwrap().allowed);
        assert!(c.authorize_file_now(shared).unwrap().allowed);
        for epoch in [EpochId(1), EpochId(3)] {
            assert!(assert_epoch_writable(&c.catalog.lock().unwrap().conn, epoch).is_err());
        }
        let fenced_cut = c.published().unwrap();
        for epoch in [1, 3] {
            let key = LocationKey {
                epoch_id: epoch,
                article_number: 99,
            }
            .encode();
            let write = ColdMutation {
                family: Family::Loc,
                key: key.clone(),
                value: Some(
                    Location {
                        location_id: 500,
                        article_id: 500,
                        observed_at_utc: 0,
                    }
                    .encode(),
                ),
            };
            assert!(
                c.commit_policy_batch(payload(&c).unwrap(), vec![write])
                    .is_err()
            );
            assert!(c.cold.get_cf(Family::Loc, &key).unwrap().is_none());
        }
        assert_eq!(c.published().unwrap(), fenced_cut);
        // Every epoch of the retiring group disappears from browse, counts and
        // scan, including the secondary (obsolete) epoch 3, not only epoch 1.
        let (items, total, scanned) = visible(&c);
        assert!(!items.contains(&exclusive) && !items.contains(&obsolete));
        assert_eq!(items, vec![shared]);
        assert_eq!((total, scanned), (1, 1));
        let first = advance_group_retirement_batch(&c, GroupId(1), 1).unwrap();
        assert_eq!(first.observations, 1);
        assert!(!first.enumeration_complete);
        assert!(finalize_group_retirement(&c, GroupId(1)).is_err());
        let error = advance_with_hook(&c, GroupId(1), 1, || {
            Err(std::io::Error::from_raw_os_error(28))
        })
        .unwrap_err();
        assert!(matches!(error, ContractError::Persistence(_)));
        assert_eq!(
            count(
                &c.catalog,
                "SELECT cursor_article_number FROM group_retirement_state"
            ),
            1
        );
        assert!(c.frozen_for_enospc());
        drop(c);
        let c = fixture.open().unwrap();
        assert_eq!(
            count(
                &c.catalog,
                "SELECT cursor_article_number FROM group_retirement_state"
            ),
            2
        );
        assert!(finalize_group_retirement(&c, GroupId(1)).is_err());
        assert!(
            !advance_group_retirement_batch(&c, GroupId(1), 1)
                .unwrap()
                .enumeration_complete
        );
        assert!(
            advance_group_retirement_batch(&c, GroupId(1), 1)
                .unwrap()
                .enumeration_complete
        );
        let key = LocationKey {
            epoch_id: 1,
            article_number: 2,
        }
        .encode();
        assert!(c.cold.get_cf(Family::LocOverride, &key).unwrap().is_some());
        finalize_group_retirement(&c, GroupId(1)).unwrap();
        assert_eq!(
            count(
                &c.catalog,
                "SELECT count(*) FROM group_retirement_state WHERE state='pruned'"
            ),
            1
        );
        assert!(c.authorize_file_now(shared).unwrap().allowed);
        assert!(c.authorize_file_now(cross).unwrap().allowed);
        assert!(c.cold.get_cf(Family::Mid, b"<shared>").unwrap().is_some());
        assert!(
            c.cold
                .get_cf(Family::Mid, b"<exclusive>")
                .unwrap()
                .is_none()
        );
        assert!(c.cold.get_cf(Family::Mid, b"<obsolete>").unwrap().is_none());
        assert_eq!(
            count(
                &c.catalog,
                "SELECT distinct_loc_count FROM file_epochs WHERE epoch_id=2"
            ),
            1
        );
        assert_eq!(
            count(
                &c.catalog,
                "SELECT unpromoted_count FROM unpromoted_epoch_counts WHERE epoch_id=2"
            ),
            1
        );
        assert!(c.cold.get_cf(Family::LocOverride, &key).unwrap().is_some());
        for epoch in [1u64, 3] {
            for family in [Family::Loc, Family::Unpromoted] {
                assert!(
                    c.cold
                        .prefix_iterator_cf(family, &epoch.encode())
                        .next()
                        .is_none()
                );
            }
        }
        finalize_group_retirement(&c, GroupId(1)).unwrap();
    }

    fn add_outside_group(c: &HybridCoordinator) {
        c.catalog
            .lock()
            .unwrap()
            .conn
            .execute_batch(
                "INSERT INTO newsgroups(group_id,group_name) VALUES(2,'outside');
            INSERT INTO numbering_epochs VALUES(2,1,2,1,'active',0),(3,1,1,2,'obsolete',0);",
            )
            .unwrap();
    }

    #[test]
    fn every_commit_path_fails_closed_on_a_retiring_group() {
        let fixture = Fixture::new();
        let c = fixture.open().unwrap();
        seed_epoch(&c.catalog);
        add_outside_group(&c);
        let pending = ingest(&c, 1, 1, "<pending>", "pending");
        begin_group_retirement(&c, GroupId(1), EpochId(1)).unwrap();
        let fenced = c.published().unwrap();
        for epoch in [1u64, 3] {
            let key = LocationKey {
                epoch_id: epoch,
                article_number: 50,
            };
            let header = Article {
                message_id: Some(format!("<late{epoch}>").into_bytes()),
                raw_subject: b"late".to_vec(),
                sender_id: None,
                raw_sender: None,
                post_date_utc: None,
                post_date_raw: None,
                declared_bytes: Some(10),
                flags: 0,
            };
            // Neither the requested nor the secondary epoch admits a write
            // behind the retirement cursor, whatever the entry point.
            assert!(c.ingest_opaque_singleton(key.clone(), header, 0).is_err());
            assert!(c.cold.get_cf(Family::Loc, key.encode()).unwrap().is_none());
            let mut p = payload(&c).unwrap();
            p.crawl_ranges.push(CrawlSubrange {
                epoch_id: i64::try_from(epoch).unwrap(),
                start: 1,
                end: 60,
                state: "processed".into(),
            });
            assert!(c.commit_batch(p, Vec::new()).is_err());
        }
        // Its browse key lives in the retiring group, so promotion is fenced too.
        assert!(
            c.promote_singleton(pending, PromotionReason::UserAction)
                .is_err()
        );
        assert_eq!(c.published().unwrap(), fenced);
        assert!(!c.frozen_for_enospc());
        assert_eq!(c.pending_batch_id().unwrap(), None);
        assert_eq!(count(&c.catalog, "SELECT count(*) FROM files"), 0);
        assert_eq!(count(&c.catalog, "SELECT count(*) FROM crawl_ranges"), 0);
        let live = ingest(&c, 2, 1, "<live>", "live");
        assert!(c.cold.get_cf(Family::Mid, b"<late1>").unwrap().is_none());
        retire(&c, GroupId(1));
        assert_eq!(visible(&c), (vec![live], 1, 1));
    }

    #[test]
    fn pruned_owner_hands_browse_and_promotion_to_the_live_crosspost() {
        let fixture = Fixture::new();
        let c = fixture.open().unwrap();
        seed_epoch(&c.catalog);
        add_outside_group(&c);
        let file = ingest(&c, 1, 1, "<x>", "crossposted"); // L1: retiring owner
        assert_eq!(ingest(&c, 1, 2, "<x>", "crossposted"), file); // L2: retiring
        assert_eq!(ingest(&c, 2, 7, "<x>", "crossposted"), file); // L3: live
        begin_group_retirement(&c, GroupId(1), EpochId(1)).unwrap();
        let first = advance_group_retirement_batch(&c, GroupId(1), 1).unwrap();
        assert_eq!(first.observations, 1);
        assert!(!first.enumeration_complete);
        let unpromoted = |epoch: u64| {
            count(
                &c.catalog,
                &format!(
                    "SELECT coalesce(sum(unpromoted_count),0) FROM unpromoted_epoch_counts
                    WHERE epoch_id={epoch}"
                ),
            )
        };
        let located = |epoch: u64| {
            count(
                &c.catalog,
                &format!(
                    "SELECT coalesce(sum(distinct_loc_count),0) FROM file_epochs
                    WHERE file_id={} AND epoch_id={epoch}",
                    file.get()
                ),
            )
        };
        // L2 still precedes L3, yet ownership moved past it to the live L3.
        assert_eq!((unpromoted(1), unpromoted(2)), (0, 1));
        assert_eq!(visible(&c), (vec![file], 1, 1));
        assert!(c.authorize_file_now(file).unwrap().allowed);
        assert!(
            c.promote_singleton(file, PromotionReason::UserAction)
                .unwrap()
        );
        assert_eq!((unpromoted(1), unpromoted(2)), (0, 0));
        assert_eq!((located(1), located(2)), (1, 1));
        assert_eq!(visible(&c), (vec![file], 1, 1));
        // Pruning L2 decrements exactly the count promotion added for it.
        retire(&c, GroupId(1));
        assert_eq!((located(1), located(2)), (0, 1));
        assert_eq!(visible(&c), (vec![file], 1, 1));
        assert!(c.authorize_file_now(file).unwrap().allowed);
    }

    #[test]
    fn exclusive_unreferenced_promoted_file_is_deleted_with_its_sources() {
        let fixture = Fixture::new();
        let c = fixture.open().unwrap();
        seed_epoch(&c.catalog);
        let solo = ingest(&c, 1, 1, "<solo>", "solitary");
        assert_eq!(ingest(&c, 1, 2, "<solo>", "solitary"), solo);
        assert!(
            c.promote_singleton(solo, PromotionReason::UserAction)
                .unwrap()
        );
        c.catalog
            .lock()
            .unwrap()
            .conn
            .execute(
                "INSERT INTO policy_affected_file_rules VALUES(?,99)",
                [solo.get()],
            )
            .unwrap();
        let fts = "SELECT count(*) FROM files_fts WHERE files_fts MATCH 'solitary'";
        assert_eq!(count(&c.catalog, fts), 1);
        assert_eq!(hot_rows(&c, solo, "file_epochs"), 1);
        begin_group_retirement(&c, GroupId(1), EpochId(1)).unwrap();
        retire(&c, GroupId(1));
        for table in ["files", "file_epochs", "policy_affected_file_rules"] {
            assert_eq!(hot_rows(&c, solo, table), 0, "{table}");
        }
        assert_eq!(count(&c.catalog, fts), 0);
        assert!(c.cold.get_cf(Family::Mid, b"<solo>").unwrap().is_none());
        assert!(!c.authorize_file_now(solo).unwrap().allowed);
        assert_eq!(visible(&c), (vec![], 0, 0));
        assert!(!c.frozen_for_enospc());
    }

    #[test]
    fn retained_singleton_is_promoted_before_its_last_browse_key_goes() {
        let fixture = Fixture::new();
        let c = fixture.open().unwrap();
        seed_epoch(&c.catalog);
        let kept = ingest(&c, 1, 1, "<kept>", "keepsake");
        c.catalog.lock().unwrap().conn.execute("INSERT INTO bookmarks(target_kind,target_id,label,created_at_utc) VALUES('file',?,'saved',0)",[kept.get()]).unwrap();
        begin_group_retirement(&c, GroupId(1), EpochId(1)).unwrap();
        retire(&c, GroupId(1));
        assert_eq!(hot_rows(&c, kept, "files"), 1);
        assert_eq!(
            count(
                &c.catalog,
                "SELECT count(*) FROM files_fts WHERE files_fts MATCH 'keepsake'"
            ),
            1
        );
        assert_eq!(
            count(
                &c.catalog,
                "SELECT coalesce(sum(unpromoted_count),0) FROM unpromoted_epoch_counts"
            ),
            0
        );
        assert!(
            !c.promote_singleton(kept, PromotionReason::UserAction)
                .unwrap()
        );
        assert!(c.cold.get_cf(Family::Mid, b"<kept>").unwrap().is_some());
        assert!(c.authorize_file_now(kept).unwrap().allowed);
        assert_eq!(visible(&c), (vec![kept], 1, 1));
    }
}
