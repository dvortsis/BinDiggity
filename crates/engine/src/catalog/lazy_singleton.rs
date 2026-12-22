//! Opaque single-part headers retain a permanent file identity without a hot file row.
use super::{
    CatalogFileRow, QueryResultPage,
    hybrid_coordinator::{
        ColdMutation, HybridCoordinator, IdKind, PromotedFile, StagedBatchPayload,
    },
    hybrid_policy::{authorize_file_now, ids, retired_epoch_predicate},
    published_cut::{PairedReadView, PrefixRows, PublishedCutMeta},
    read::file_row,
    repository::persistence,
};
use bindiggity_cold_store::{
    cf::Family,
    codec::{
        Article, ArticleLocationKey, ArticleSegmentKey, Codec, Crc32Valid, Location, LocationKey,
        LocationOverride, Segment, SegmentKey, Unpromoted, UnpromotedKey,
    },
};
use bindiggity_contracts::{ContentType, ContractError, FileId};
use rusqlite::{Connection, types::ValueRef};
use std::{
    cmp::Reverse,
    collections::{BTreeSet, BinaryHeap, HashMap, HashSet},
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};

type Result<T> = std::result::Result<T, ContractError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromotionReason {
    SecondPartArrived,
    NzbReferenced,
    UserAction,
}

fn put(family: Family, key: impl Codec, value: impl Codec) -> ColdMutation {
    ColdMutation {
        family,
        key: key.encode(),
        value: Some(value.encode()),
    }
}

fn decode<T: Codec>(bytes: &[u8]) -> Result<T> {
    T::decode(bytes).map_err(persistence)
}

fn required<T: Codec>(value: Option<Vec<u8>>) -> Result<T> {
    decode(&value.ok_or_else(|| persistence("missing cold index target"))?)
}

fn sql_id(n: u64) -> Result<i64> {
    i64::try_from(n).map_err(persistence)
}

fn singleton_segment(file_id: u64) -> SegmentKey {
    SegmentKey {
        file_id,
        variant_id: 1,
        part_number: 1,
    }
}

fn cold_row(file_id: u64, article: &Article) -> Result<CatalogFileRow> {
    let normalize = |bytes: &[u8]| String::from_utf8_lossy(bytes).to_lowercase();
    Ok(CatalogFileRow {
        file_id: FileId(sql_id(file_id)?),
        content_type: ContentType::Unidentified,
        display_filename: None,
        extension: None,
        normalized_subject: Some(normalize(&article.raw_subject)),
        normalized_sender: article.raw_sender.as_deref().map(normalize),
        post_date_utc: article.post_date_utc,
        known_bytes: article.declared_bytes,
        completeness: "unknown".into(),
        availability: "unknown".into(),
        is_personally_hidden: false,
        is_personally_blocked: false,
    })
}

/// The hot row a singleton materializes as, shared by explicit promotion and
/// by retirement keeping a retained singleton reachable.
pub(super) fn singleton_promotion(
    file_id: u64,
    article: &Article,
    created_revision: i64,
) -> Result<PromotedFile> {
    let row = cold_row(file_id, article)?;
    Ok(PromotedFile {
        file_id: row.file_id.get(),
        content_type: "unidentified".into(),
        display_filename: None,
        extension: None,
        normalized_sender: row.normalized_sender,
        normalized_subject: row.normalized_subject,
        post_date_utc: row.post_date_utc,
        known_bytes: row.known_bytes.map(sql_id).transpose()?,
        completeness: row.completeness,
        availability: row.availability,
        blake3_hex: None,
        created_revision,
    })
}

/// (location_id, epoch_id) of every observation of an article.
type ArticleLocations = Vec<(u64, u64)>;

fn article_locations(
    rows: impl Iterator<Item = Result<(Box<[u8]>, Box<[u8]>)>>,
) -> Result<ArticleLocations> {
    rows.map(|row| {
        let (key, coord) = row?;
        Ok((
            decode::<ArticleLocationKey>(&key)?.location_id,
            decode::<LocationKey>(&coord)?.epoch_id,
        ))
    })
    .collect()
}

/// Find the sole browse key wherever ownership currently is. Retirement hands
/// a pruned owner's key to the first live cross-post, so the lowest location
/// is not necessarily the owner. Mirrors `UnpromotedAuthorization::row`.
fn browse_owner(
    mut get: impl FnMut(&[u8]) -> Result<Option<Vec<u8>>>,
    locations: &[(u64, u64)],
    article_id: u64,
    post_date_utc: Option<i64>,
    file_id: u64,
) -> Result<Option<(UnpromotedKey, Unpromoted)>> {
    let epochs: BTreeSet<u64> = locations.iter().map(|&(_, epoch)| epoch).collect();
    for epoch_id in epochs {
        let key = UnpromotedKey {
            epoch_id,
            post_date_utc,
            file_id,
        };
        if let Some(bytes) = get(&key.encode())? {
            let owner: Unpromoted = decode(&bytes)?;
            if owner.article_id != article_id || !locations.contains(&(owner.location_id, epoch_id))
            {
                return Err(persistence("singleton owner mismatch"));
            }
            return Ok(Some((key, owner)));
        }
    }
    Ok(None)
}

impl HybridCoordinator {
    fn singleton_payload(&self) -> Result<StagedBatchPayload> {
        let cut = self.published()?;
        Ok(StagedBatchPayload {
            catalog_uuid: cut.catalog_uuid,
            batch_id: cut.last_applied_batch_id + 1,
            bump_catalog_revision: true,
            ..Default::default()
        })
    }

    fn cold_get<T: Codec>(&self, family: Family, key: &[u8]) -> Result<Option<T>> {
        self.cold
            .get_cf(family, key)
            .map_err(persistence)?
            .as_deref()
            .map(decode)
            .transpose()
    }

    fn article_file(&self, article_id: u64) -> Result<FileId> {
        let (_, value) = self
            .cold
            .prefix_iterator_cf(Family::ArtSeg, &article_id.encode())
            .next()
            .transpose()
            .map_err(persistence)?
            .ok_or_else(|| persistence("article has no segment"))?;
        Ok(FileId(sql_id(decode::<SegmentKey>(&value)?.file_id)?))
    }

    /// Publish a header classified as opaque. Reobserving a coordinate is a
    /// no-op. A new location for a known Message-ID retains both identities.
    pub fn ingest_opaque_singleton(
        &self,
        key: LocationKey,
        header: Article,
        observed_at_utc: i64,
    ) -> Result<FileId> {
        let subject = String::from_utf8_lossy(&header.raw_subject);
        let parsed = crate::jobs::parse_binary_subject(&subject);
        // The parser defaults to 1/1 for an unmarked subject. Parse individual
        // marker candidates alongside a sentinel to distinguish explicit 1/1.
        if parsed.filename.is_some()
            || parsed.total_parts != 1
            || subject.split_whitespace().any(|word| {
                let token = word.trim_matches(['"', '\'', ',']);
                (token.starts_with('[') || token.starts_with('('))
                    && token.contains('/')
                    && crate::jobs::parse_binary_subject(&format!("opaque {token}")).base_subject
                        == "opaque"
            })
        {
            return Err(ContractError::InvalidQuery(
                "expected an opaque singleton subject".into(),
            ));
        }
        sql_id(key.epoch_id)?;
        sql_id(key.article_number)?;
        let declared_bytes = header.declared_bytes.map(sql_id).transpose()?.unwrap_or(-1);
        let mut writer = self.writer()?;
        self.require_healthy()?;
        if let Some(existing) = self.cold_get::<Location>(Family::Loc, &key.encode())? {
            let canonical: Article = required(
                self.cold
                    .get_cf(Family::Art, existing.article_id.encode())
                    .map_err(persistence)?,
            )?;
            if canonical.message_id != header.message_id {
                return Err(persistence("coordinate belongs to another message"));
            }
            return self.article_file(existing.article_id);
        }
        let known = header
            .message_id
            .as_deref()
            .map(|mid| self.cold_get::<u64>(Family::Mid, mid))
            .transpose()?
            .flatten();
        let mut payload = self.singleton_payload()?;
        let mut mutations = Vec::new();
        let article_id;
        let file_id;
        let location_id = self.allocate_locked(&mut writer, IdKind::Location)?;
        if let Some(id) = known {
            article_id = id;
            file_id = self.article_file(id)?.get() as u64;
            let canonical: Article = required(
                self.cold
                    .get_cf(Family::Art, id.encode())
                    .map_err(persistence)?,
            )?;
            if canonical != header {
                let observed = LocationOverride {
                    raw_subject: Some(header.raw_subject),
                    raw_sender: header.raw_sender,
                    post_date_utc: header.post_date_utc,
                    post_date_raw: header.post_date_raw,
                    declared_bytes: header.declared_bytes,
                    flags: header.flags,
                };
                mutations.push(put(Family::LocOverride, key.clone(), observed));
            }
            if self.is_promoted(file_id)? {
                payload
                    .file_epoch_deltas
                    .push((sql_id(file_id)?, sql_id(key.epoch_id)?, 1));
            }
        } else {
            article_id = self.allocate_locked(&mut writer, IdKind::Article)?;
            file_id = self.allocate_locked(&mut writer, IdKind::File)?;
            let segment_id = self.allocate_locked(&mut writer, IdKind::Segment)?;
            if let Some(mid) = &header.message_id {
                mutations.push(ColdMutation {
                    family: Family::Mid,
                    key: mid.clone(),
                    value: Some(article_id.encode()),
                });
            }
            let segment_key = singleton_segment(file_id);
            mutations.extend([
                put(
                    Family::Seg,
                    segment_key.clone(),
                    Segment {
                        segment_id,
                        article_id,
                        range_start: 0,
                        range_end: (declared_bytes - 1).max(0),
                        crc32_valid: Crc32Valid::Unknown,
                    },
                ),
                put(
                    Family::ArtSeg,
                    ArticleSegmentKey {
                        article_id,
                        segment_id,
                    },
                    segment_key,
                ),
                put(
                    Family::Unpromoted,
                    UnpromotedKey {
                        epoch_id: key.epoch_id,
                        post_date_utc: header.post_date_utc,
                        file_id,
                    },
                    Unpromoted {
                        article_id,
                        location_id,
                        declared_bytes,
                    },
                ),
                put(Family::Art, article_id, header),
            ]);
            payload
                .unpromoted_epoch_deltas
                .push((sql_id(key.epoch_id)?, 1));
        }
        mutations.extend([
            put(
                Family::Loc,
                key.clone(),
                Location {
                    article_id,
                    location_id,
                    observed_at_utc,
                },
            ),
            put(Family::LocById, location_id, key.clone()),
            put(
                Family::ArtLoc,
                ArticleLocationKey {
                    article_id,
                    location_id,
                },
                key,
            ),
        ]);
        self.commit_locked(&mut writer, payload, mutations, || Ok(()))?;
        Ok(FileId(sql_id(file_id)?))
    }

    fn is_promoted(&self, file_id: u64) -> Result<bool> {
        self.catalog
            .lock()?
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM files WHERE file_id=?)",
                [sql_id(file_id)?],
                |r| r.get(0),
            )
            .map_err(persistence)
    }

    /// Returns true only for the transaction that first materialized the file.
    pub fn promote_singleton(&self, id: FileId, _reason: PromotionReason) -> Result<bool> {
        let mut writer = self.writer()?;
        self.require_healthy()?;
        let file_id = u64::try_from(id.get()).map_err(persistence)?;
        if self.is_promoted(file_id)? {
            return Ok(false);
        }
        let segment: Segment = required(
            self.cold
                .get_cf(Family::Seg, singleton_segment(file_id).encode())
                .map_err(persistence)?,
        )?;
        let article: Article = required(
            self.cold
                .get_cf(Family::Art, segment.article_id.encode())
                .map_err(persistence)?,
        )?;
        let locations = article_locations(
            self.cold
                .prefix_iterator_cf(Family::ArtLoc, &segment.article_id.encode())
                .map(|row| row.map_err(persistence)),
        )?;
        if locations.is_empty() {
            return Err(persistence("singleton has no location"));
        }
        // Every observation is counted, including one in a retiring group:
        // the retirement batch that prunes it decrements the same count. The
        // browse key itself must belong to a live epoch (commit fence).
        let mut epochs = HashMap::<u64, i64>::new();
        for &(_, epoch) in &locations {
            *epochs.entry(epoch).or_default() += 1;
        }
        let (key, _) = browse_owner(
            |key| {
                self.cold
                    .get_cf(Family::Unpromoted, key)
                    .map_err(persistence)
            },
            &locations,
            segment.article_id,
            article.post_date_utc,
            file_id,
        )?
        .ok_or_else(|| persistence("missing singleton browse key"))?;
        let mut payload = self.singleton_payload()?;
        let created_revision = self
            .published()?
            .catalog_revision
            .checked_add(1)
            .ok_or_else(|| persistence("revision exhausted"))?;
        payload
            .promoted_files
            .push(singleton_promotion(file_id, &article, created_revision)?);
        for (epoch, count) in epochs {
            payload
                .file_epoch_deltas
                .push((id.get(), sql_id(epoch)?, count));
        }
        payload
            .unpromoted_epoch_deltas
            .push((sql_id(key.epoch_id)?, -1));
        self.commit_locked(
            &mut writer,
            payload,
            vec![ColdMutation {
                family: Family::Unpromoted,
                key: key.encode(),
                value: None,
            }],
            || Ok(()),
        )?;
        Ok(true)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct ColdLocation {
    pub key: LocationKey,
    pub location: Location,
    pub header_override: Option<LocationOverride>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ColdArticle {
    pub header: Article,
    pub locations: Vec<ColdLocation>,
}

fn view_get<T: Codec>(view: &PairedReadView<'_>, family: Family, key: &[u8]) -> Result<T> {
    required(view.cold_snapshot.get_cf(family, key)?)
}

pub fn read_file_segments_cold(
    view: &PairedReadView<'_>,
    file_id: FileId,
) -> Result<Vec<(SegmentKey, Segment)>> {
    view.cold_snapshot
        .prefix(Family::Seg, &file_id.get().to_be_bytes())
        .map(|record| {
            let (key, value) = record?;
            Ok((decode(&key)?, decode(&value)?))
        })
        .collect()
}

pub fn read_location_cold(view: &PairedReadView<'_>, location_id: u64) -> Result<ColdLocation> {
    let key: LocationKey = view_get(view, Family::LocById, &location_id.encode())?;
    let bytes = key.encode();
    let location: Location = view_get(view, Family::Loc, &bytes)?;
    if location.location_id != location_id {
        return Err(persistence("inconsistent location index"));
    }
    let header_override = view
        .cold_snapshot
        .get_cf(Family::LocOverride, &bytes)?
        .as_deref()
        .map(decode)
        .transpose()?;
    Ok(ColdLocation {
        key,
        location,
        header_override,
    })
}

/// Resolve a particular observation without fetching every cross-post.
pub fn read_location_header_cold(view: &PairedReadView<'_>, location_id: u64) -> Result<Article> {
    let observation = read_location_cold(view, location_id)?;
    let mut header: Article =
        view_get(view, Family::Art, &observation.location.article_id.encode())?;
    if let Some(observed) = observation.header_override {
        // An override stores the observed header, including absent optional
        // fields. Message-ID belongs to the canonical article.
        if let Some(subject) = observed.raw_subject {
            header.raw_subject = subject;
        }
        if header.raw_sender != observed.raw_sender {
            header.sender_id = None;
        }
        header.raw_sender = observed.raw_sender;
        header.post_date_utc = observed.post_date_utc;
        header.post_date_raw = observed.post_date_raw;
        header.declared_bytes = observed.declared_bytes;
        header.flags = observed.flags;
    }
    Ok(header)
}

pub fn read_article_cold(view: &PairedReadView<'_>, article_id: u64) -> Result<ColdArticle> {
    let header = view_get(view, Family::Art, &article_id.encode())?;
    let locations = view
        .cold_snapshot
        .prefix(Family::ArtLoc, &article_id.encode())
        .map(|record| {
            let (key, coord) = record?;
            let id = decode::<ArticleLocationKey>(&key)?.location_id;
            let location = read_location_cold(view, id)?;
            if location.location.article_id != article_id || location.key != decode(&coord)? {
                return Err(persistence("inconsistent article location index"));
            }
            Ok(location)
        })
        .collect::<Result<_>>()?;
    Ok(ColdArticle { header, locations })
}

// A permanent ID has exactly one browse owner. Promotion removes its only
// unpromoted key in the same logical batch that creates its hot file row.
// Every epoch of a retiring group is hidden, not only the requested one.
fn active_epochs_sql() -> String {
    format!(
        "SELECT epoch_id,unpromoted_count FROM unpromoted_epoch_counts u
        WHERE unpromoted_count>0 AND NOT {}",
        retired_epoch_predicate("u.epoch_id")
    )
}

fn hot_scope_sql() -> String {
    format!(
        "f.content_type='unidentified' AND (
        NOT EXISTS(SELECT 1 FROM file_epochs e WHERE e.file_id=f.file_id)
        OR EXISTS(SELECT 1 FROM file_epochs e WHERE e.file_id=f.file_id AND NOT {}))",
        retired_epoch_predicate("e.epoch_id")
    )
}

// Step B publishes resolved rule/file pairs with the policy generation.
// Include direct rules even when the target predates hybrid storage.
// This is only a candidate superset: an affected pair may stem from a source
// that has since begun retiring, and predicate rules are not expanded here.
const DENIALS: &str = "WITH candidates(file_id,rule_id) AS (
    SELECT target_id,rule_id FROM policy_rules WHERE target_kind='logical_file'
    UNION ALL SELECT file_id,rule_id FROM policy_affected_file_rules
    UNION ALL SELECT s.file_id,r.rule_id FROM policy_rules r
      JOIN article_locations l ON l.location_id=r.target_id
      JOIN file_segments s ON s.article_id=l.article_id WHERE r.target_kind='source_observation'
    UNION ALL SELECT m.file_id,r.rule_id FROM set_members m JOIN policy_rules r
      ON (r.target_kind='membership' AND r.target_id=m.membership_id)
      OR (r.target_kind='real_set' AND r.target_id=m.set_id)
      WHERE NOT EXISTS(SELECT 1 FROM policy_rule_exceptions x WHERE x.rule_id=r.rule_id AND
        ((x.target_kind='membership' AND x.target_id=m.membership_id)
         OR (x.target_kind='real_set' AND x.target_id=m.set_id)))
    ), denied AS (SELECT c.file_id FROM candidates c JOIN policy_rules r USING(rule_id)
      WHERE r.enabled=1 AND r.axis IN ('hide','block')
      AND NOT EXISTS(SELECT 1 FROM policy_rule_exceptions x WHERE x.rule_id=c.rule_id AND
        ((x.target_kind='logical_file' AND x.target_id=c.file_id)
         OR (x.target_kind='source_observation' AND r.target_kind=x.target_kind AND r.target_id=x.target_id))))";

/// Browse and scan deny exactly what point authorization denies, so a listed
/// row is always servable. With only structural rules the SQL candidates
/// bound the probes; any enabled predicate rule can match any row.
struct Denials {
    enabled: bool,
    every_row: bool,
    candidates: HashSet<i64>,
}

impl Denials {
    fn load(db: &Connection) -> Result<Self> {
        let (enabled, every_row): (bool, bool) = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM policy_rules WHERE enabled=1 AND axis IN ('hide','block')),
                EXISTS(SELECT 1 FROM policy_rules WHERE enabled=1 AND axis IN ('hide','block')
                  AND target_kind='predicate')",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(persistence)?;
        let candidates = if enabled && !every_row {
            ids(
                db,
                &format!("{DENIALS} SELECT DISTINCT file_id FROM denied WHERE file_id IS NOT NULL"),
                [],
            )?
            .into_iter()
            .collect()
        } else {
            HashSet::new()
        };
        Ok(Self {
            enabled,
            every_row,
            candidates,
        })
    }

    fn denied(&self, view: &PairedReadView<'_>, id: i64) -> Result<bool> {
        if !self.enabled || !(self.every_row || self.candidates.contains(&id)) {
            return Ok(false);
        }
        Ok(!authorize_file_now(view, FileId(id))?.allowed)
    }
}

fn cold_owner_epoch(view: &PairedReadView<'_>, file_id: u64) -> Result<Option<u64>> {
    let Some(segment) = view
        .cold_snapshot
        .get_cf(Family::Seg, &singleton_segment(file_id).encode())?
    else {
        return Ok(None);
    };
    let segment: Segment = decode(&segment)?;
    let article: Article = view_get(view, Family::Art, &segment.article_id.encode())?;
    let locations = article_locations(
        view.cold_snapshot
            .prefix(Family::ArtLoc, &segment.article_id.encode()),
    )?;
    Ok(browse_owner(
        |key| view.cold_snapshot.get_cf(Family::Unpromoted, key),
        &locations,
        segment.article_id,
        article.post_date_utc,
        file_id,
    )?
    .map(|(key, _)| key.epoch_id))
}

type BrowseOrder = (Reverse<Option<i64>>, u64);
type EpochHead = Reverse<(BrowseOrder, usize, u64)>;

fn next_head(rows: &mut PrefixRows<'_>, index: usize) -> Result<Option<EpochHead>> {
    rows.next()
        .transpose()?
        .map(|(key, value)| {
            let key: UnpromotedKey = decode(&key)?;
            let value: Unpromoted = decode(&value)?;
            Ok(Reverse((
                (Reverse(key.post_date_utc), key.file_id),
                index,
                value.article_id,
            )))
        })
        .transpose()
}

pub enum BrowsePosition<'a> {
    Offset(u64),
    Cursor(&'a str),
}

impl HybridCoordinator {
    pub fn browse_unidentified_merged(
        &self,
        position: BrowsePosition<'_>,
        page_size: u32,
        expected: Option<&PublishedCutMeta>,
    ) -> Result<QueryResultPage<CatalogFileRow>> {
        let offset = match position {
            BrowsePosition::Offset(n) => n,
            BrowsePosition::Cursor(cursor) => cursor.parse::<u64>().map_err(|_| {
                ContractError::InvalidQuery("invalid unidentified browse cursor".into())
            })?,
        };
        self.with_paired_cut(|view| {
            if expected.is_some_and(|cut| cut != &view.cut) {
                return Err(ContractError::StaleRevision);
            }
            browse_unidentified_merged(view, offset, page_size)
        })
    }
}

/// The offset is the decimal value returned in QueryResultPage.next_cursor.
/// Keep the view for multi-page reads requiring an identical publication.
pub fn browse_unidentified_merged(
    view: &PairedReadView<'_>,
    offset: u64,
    page_size: u32,
) -> Result<QueryResultPage<CatalogFileRow>> {
    if page_size == 0 {
        return Err(ContractError::InvalidQuery(
            "page size must be positive".into(),
        ));
    }
    let tx = view.sqlite_tx;
    let mut epoch_stmt = tx.prepare(&active_epochs_sql()).map_err(persistence)?;
    let mut active = BTreeSet::new();
    let mut cold_count = 0u64;
    let epochs = epoch_stmt
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))
        .map_err(persistence)?;
    for epoch in epochs {
        let (id, count) = epoch.map_err(persistence)?;
        active.insert(u64::try_from(id).map_err(persistence)?);
        cold_count = cold_count
            .checked_add(u64::try_from(count).map_err(persistence)?)
            .ok_or_else(|| persistence("singleton count overflow"))?;
    }
    let hot_scope = hot_scope_sql();
    let hot_count: i64 = tx
        .query_row(
            &format!("SELECT count(*) FROM files f WHERE {hot_scope}"),
            [],
            |r| r.get(0),
        )
        .map_err(persistence)?;
    let mut hot_count = u64::try_from(hot_count).map_err(persistence)?;
    let denials = Denials::load(tx)?;
    let underflow = || persistence("visible count underflow");
    if denials.every_row {
        // A predicate rule can deny any row: the exact count is a full pass.
        let mut hot = tx
            .prepare(&format!("SELECT f.file_id FROM files f WHERE {hot_scope}"))
            .map_err(persistence)?;
        for id in hot
            .query_map([], |r| r.get::<_, i64>(0))
            .map_err(persistence)?
        {
            if denials.denied(view, id.map_err(persistence)?)? {
                hot_count = hot_count.checked_sub(1).ok_or_else(underflow)?;
            }
        }
        for &epoch in &active {
            for row in view
                .cold_snapshot
                .prefix(Family::Unpromoted, &epoch.encode())
            {
                let (key, _) = row?;
                let key: UnpromotedKey = decode(&key)?;
                if denials.denied(view, sql_id(key.file_id)?)? {
                    cold_count = cold_count.checked_sub(1).ok_or_else(underflow)?;
                }
            }
        }
    } else if denials.enabled {
        // Only candidates require point probes, and only those visible in
        // this population: hot rows in scope or cold IDs of an active epoch.
        let mut scope = tx
            .prepare(&format!(
                "SELECT EXISTS(SELECT 1 FROM files WHERE file_id=?1),
                EXISTS(SELECT 1 FROM files f WHERE f.file_id=?1 AND {hot_scope})"
            ))
            .map_err(persistence)?;
        for &id in &denials.candidates {
            let (hot, in_scope): (bool, bool) = scope
                .query_row([id], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(persistence)?;
            let visible = if hot {
                in_scope
            } else {
                match u64::try_from(id) {
                    Ok(id) => cold_owner_epoch(view, id)?.is_some_and(|e| active.contains(&e)),
                    Err(_) => false,
                }
            };
            if !visible || !denials.denied(view, id)? {
                continue;
            }
            if hot {
                hot_count = hot_count.checked_sub(1).ok_or_else(underflow)?;
            } else {
                cold_count = cold_count.checked_sub(1).ok_or_else(underflow)?;
            }
        }
    }
    let total_distinct = cold_count
        .checked_add(hot_count)
        .ok_or_else(|| persistence("file count overflow"))?;
    let mut page = QueryResultPage {
        meta: super::repository::publication(tx).map_err(persistence)?,
        items: Vec::new(),
        total_distinct,
        next_cursor: None,
    };
    if offset >= total_distinct {
        return Ok(page);
    }
    let mut streams = Vec::new();
    let mut heads = BinaryHeap::new();
    for epoch in active {
        let mut rows = view
            .cold_snapshot
            .prefix(Family::Unpromoted, &epoch.encode());
        if let Some(head) = next_head(&mut rows, streams.len())? {
            heads.push(head);
        }
        streams.push(rows);
    }
    let end = offset.saturating_add(page_size.into()).min(total_distinct);
    // Streamed, so no LIMIT: denied rows are skipped without being counted.
    let mut sql = tx.prepare(&format!("SELECT f.*,0 AS is_personally_hidden,0 AS is_personally_blocked FROM files f WHERE {hot_scope}
        ORDER BY post_date_utc DESC NULLS LAST,file_id ASC")).map_err(persistence)?;
    let mut rows = sql.query_map([], file_row).map_err(persistence)?;
    let mut next_hot = || -> Result<Option<CatalogFileRow>> {
        while let Some(row) = rows.next().transpose().map_err(persistence)? {
            if !denials.denied(view, row.file_id.get())? {
                return Ok(Some(row));
            }
        }
        Ok(None)
    };
    let mut hot = next_hot()?;
    let mut seen = 0u64;
    while seen < end {
        let hot_order = hot
            .as_ref()
            .map(|row| (Reverse(row.post_date_utc), row.file_id.get() as u64));
        if hot_order.is_some_and(|order| {
            heads
                .peek()
                .is_none_or(|Reverse((cold, _, _))| order <= *cold)
        }) {
            let row = hot.take().expect("hot merge head");
            if seen >= offset {
                page.items.push(row);
            }
            hot = next_hot()?;
        } else {
            let Reverse(((_, id), index, article_id)) = heads
                .pop()
                .ok_or_else(|| persistence("browse index and counts disagree"))?;
            if let Some(head) = next_head(&mut streams[index], index)? {
                heads.push(head);
            }
            if denials.denied(view, sql_id(id)?)? {
                continue;
            }
            if seen >= offset {
                let article = view_get(view, Family::Art, &article_id.encode())?;
                page.items.push(cold_row(id, &article)?);
            }
        }
        seen += 1;
    }
    page.next_cursor = (end < total_distinct).then(|| end.to_string());
    Ok(page)
}

#[derive(Clone, Copy, Debug)]
pub struct ScanLimits {
    pub max_rows: u64,
    pub max_bytes: u64,
    pub deadline: Instant,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScanProgress {
    pub scanned_rows: u64,
    pub scanned_bytes: u64,
    pub total_distinct: u64,
}

impl ScanLimits {
    fn check(&self, cancelled: &AtomicBool) -> Result<()> {
        if cancelled.load(Ordering::Acquire) {
            return Err(ContractError::InvalidQuery("scan cancelled".into()));
        }
        if Instant::now() >= self.deadline {
            return Err(ContractError::InvalidQuery("scan deadline reached".into()));
        }
        Ok(())
    }
    fn charge(&self, progress: &mut ScanProgress, bytes: u64) -> Result<()> {
        if progress.scanned_rows >= self.max_rows {
            return Err(ContractError::InvalidQuery("scan row limit reached".into()));
        }
        if bytes > self.max_bytes - progress.scanned_bytes {
            return Err(ContractError::InvalidQuery(
                "scan byte limit reached".into(),
            ));
        }
        progress.scanned_bytes += bytes;
        progress.scanned_rows += 1;
        Ok(())
    }
}

/// Stream a caller's row predicate across the same visible population as
/// browse. Progress contains a partial match count until success is returned.
/// Byte accounting covers encoded cold keys/values and SQLite column payloads.
pub fn scan_unidentified_predicate(
    view: &PairedReadView<'_>,
    limits: ScanLimits,
    cancelled: &AtomicBool,
    mut predicate: impl FnMut(&CatalogFileRow) -> bool,
    mut report: impl FnMut(ScanProgress),
) -> Result<ScanProgress> {
    limits.check(cancelled)?;
    let mut progress = ScanProgress::default();
    let denials = Denials::load(view.sqlite_tx)?;
    let hot_scope = hot_scope_sql();
    let mut hot = view.sqlite_tx.prepare(&format!("SELECT f.*,0 AS is_personally_hidden,0 AS is_personally_blocked, ({hot_scope}) AS active FROM files f WHERE f.content_type='unidentified'")).map_err(persistence)?;
    let mut rows = hot.query([]).map_err(persistence)?;
    while let Some(row) = rows.next().map_err(persistence)? {
        limits.check(cancelled)?;
        let mut bytes = 0;
        for i in 0..row.as_ref().column_count() {
            bytes += match row.get_ref(i).map_err(persistence)? {
                ValueRef::Blob(v) | ValueRef::Text(v) => v.len() as u64,
                ValueRef::Integer(_) | ValueRef::Real(_) => 8,
                ValueRef::Null => 0,
            };
        }
        limits.charge(&mut progress, bytes)?;
        let id: i64 = row.get("file_id").map_err(persistence)?;
        if row.get::<_, bool>("active").map_err(persistence)?
            && !denials.denied(view, id)?
            && predicate(&file_row(row).map_err(persistence)?)
        {
            progress.total_distinct += 1;
        }
        report(progress);
        limits.check(cancelled)?;
    }
    let mut epochs = view
        .sqlite_tx
        .prepare(&active_epochs_sql())
        .map_err(persistence)?;
    for epoch in epochs
        .query_map([], |r| r.get::<_, i64>(0))
        .map_err(persistence)?
    {
        limits.check(cancelled)?;
        for item in view.cold_snapshot.prefix(
            Family::Unpromoted,
            &epoch.map_err(persistence)?.to_be_bytes(),
        ) {
            limits.check(cancelled)?;
            let (key, value) = item?;
            limits.charge(&mut progress, (key.len() + value.len()) as u64)?;
            let key: UnpromotedKey = decode(&key)?;
            if !denials.denied(view, sql_id(key.file_id)?)? {
                let id = decode::<Unpromoted>(&value)?.article_id;
                let remaining = limits.max_bytes - progress.scanned_bytes;
                let bytes = view
                    .cold_snapshot
                    .get_bounded(Family::Art, &id.encode(), remaining)?
                    .ok_or_else(|| persistence("missing singleton article"))?;
                progress.scanned_bytes += bytes.len() as u64;
                let row = cold_row(key.file_id, &decode(&bytes)?)?;
                if predicate(&row) {
                    progress.total_distinct += 1;
                }
            }
            report(progress);
            limits.check(cancelled)?;
        }
    }
    limits.check(cancelled)?;
    Ok(progress)
}

#[cfg(test)]
mod tests {
    use super::super::{
        hybrid_coordinator::{RetirementProgress, tests::Fixture},
        test_support::{count, seed_epoch},
    };
    use super::*;
    use std::time::Duration;

    fn header(mid: &str, subject: &str, date: Option<i64>) -> Article {
        Article {
            message_id: Some(mid.as_bytes().to_vec()),
            raw_subject: subject.as_bytes().to_vec(),
            sender_id: None,
            raw_sender: Some(b"Sender".to_vec()),
            post_date_utc: date,
            post_date_raw: None,
            declared_bytes: Some(100),
            flags: 0,
        }
    }

    fn ingest(
        c: &HybridCoordinator,
        n: u64,
        epoch: u64,
        date: Option<i64>,
        subject: &str,
    ) -> FileId {
        c.ingest_opaque_singleton(
            LocationKey {
                epoch_id: epoch,
                article_number: n,
            },
            header(&format!("<{n}>"), subject, date),
            100,
        )
        .unwrap()
    }

    #[test]
    fn lifecycle_permanent_id_no_browse_promotion_and_exact_search_index() {
        let fixture = Fixture::new();
        let c = fixture.open().unwrap();
        seed_epoch(&c.catalog);
        let id = ingest(&c, 10, 1, Some(30), "Opaque");
        let published = c.published().unwrap();
        assert_eq!(ingest(&c, 10, 1, Some(30), "Opaque"), id);
        for family in [
            Family::Mid,
            Family::Art,
            Family::Loc,
            Family::LocById,
            Family::ArtLoc,
            Family::Seg,
            Family::ArtSeg,
            Family::Unpromoted,
        ] {
            assert_eq!(
                c.cold
                    .iterator_cf(family, bindiggity_cold_store::IteratorMode::Start)
                    .count(),
                1
            );
        }
        assert_eq!(
            count(
                &c.catalog,
                "SELECT unpromoted_count FROM unpromoted_epoch_counts WHERE epoch_id=1"
            ),
            1
        );
        let before = c
            .with_paired_cut(|v| browse_unidentified_merged(v, 0, 2))
            .unwrap();
        assert_eq!(before.total_distinct, 1);
        assert_eq!(before.items[0].file_id, id);
        assert_eq!(
            before.items[0].normalized_subject.as_deref(),
            Some("opaque")
        );
        assert_eq!(c.published().unwrap(), published);
        assert_eq!(count(&c.catalog, "SELECT count(*) FROM files"), 0);
        let fts = "SELECT count(*) FROM files_fts WHERE files_fts MATCH 'opaque'";
        assert_eq!(count(&c.catalog, fts), 0);
        assert!(
            c.promote_singleton(id, PromotionReason::UserAction)
                .unwrap()
        );
        assert_eq!(count(&c.catalog, "SELECT file_id FROM files"), id.get());
        assert_eq!(
            count(
                &c.catalog,
                "SELECT file_id FROM file_epochs WHERE epoch_id=1 AND distinct_loc_count=1"
            ),
            id.get()
        );
        assert_eq!(count(&c.catalog, fts), 1);
        assert_eq!(
            count(
                &c.catalog,
                "SELECT unpromoted_count FROM unpromoted_epoch_counts"
            ),
            0
        );
        let cut = c.published().unwrap();
        assert!(
            !c.promote_singleton(id, PromotionReason::NzbReferenced)
                .unwrap()
        );
        assert_eq!(c.published().unwrap(), cut);
        c.with_paired_cut(|v| {
            assert!(
                v.cold_snapshot
                    .prefix(Family::Unpromoted, &1u64.encode())
                    .next()
                    .is_none()
            );
            let after = browse_unidentified_merged(v, 0, 2)?;
            assert_eq!(after.items, before.items);
            assert_eq!(after.total_distinct, 1);
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn racing_ingest_and_promotion_publish_once_and_invalidate_old_cursors() {
        let fixture = Fixture::new();
        let c = fixture.open().unwrap();
        let id = std::thread::scope(|scope| {
            let first = scope.spawn(|| ingest(&c, 1, 1, None, "unknown"));
            let second = scope.spawn(|| ingest(&c, 1, 1, None, "unknown"));
            let id = first.join().unwrap();
            assert_eq!(second.join().unwrap(), id);
            id
        });
        let before = c.published().unwrap();
        assert_eq!(before.last_applied_batch_id, 1);
        let page = c
            .browse_unidentified_merged(BrowsePosition::Cursor("0"), 1, Some(&before))
            .unwrap();
        assert_eq!(page.items[0].file_id, id);
        assert_eq!(
            std::thread::scope(|scope| {
                let first = scope.spawn(|| {
                    c.promote_singleton(id, PromotionReason::UserAction)
                        .unwrap()
                });
                let second = scope.spawn(|| {
                    c.promote_singleton(id, PromotionReason::UserAction)
                        .unwrap()
                });
                usize::from(first.join().unwrap()) + usize::from(second.join().unwrap())
            }),
            1
        );
        let promoted = c.published().unwrap();
        let mut range_only = c.singleton_payload().unwrap();
        range_only.bump_catalog_revision = false;
        c.commit_batch(range_only, vec![]).unwrap();
        assert_eq!(
            c.published().unwrap().catalog_revision,
            promoted.catalog_revision
        );
        assert!(matches!(
            c.browse_unidentified_merged(BrowsePosition::Offset(0), 1, Some(&promoted)),
            Err(ContractError::StaleRevision)
        ));
    }

    #[test]
    fn merged_paging_retirement_and_denials_use_the_same_population() {
        let fixture = Fixture::new();
        let c = fixture.open().unwrap();
        let a = ingest(&c, 1, 1, Some(50), "first");
        let b = ingest(&c, 2, 2, Some(50), "second");
        let null = ingest(&c, 3, 2, None, "undated");
        let denied = ingest(&c, 4, 2, Some(-20), "denied");
        c.promote_singleton(b, PromotionReason::SecondPartArrived)
            .unwrap();
        c.catalog.lock().unwrap().conn.execute("INSERT INTO policy_rules(axis,target_kind,target_id) VALUES('hide','logical_file',?)",[denied.get()]).unwrap();
        c.with_paired_cut(|v| {
            let front = browse_unidentified_merged(v, 0, 1)?;
            assert_eq!(front.total_distinct, 3);
            assert_eq!(front.items[0].file_id, a);
            let offset = front.next_cursor.unwrap().parse().unwrap();
            let rest = browse_unidentified_merged(v, offset, 3)?;
            assert_eq!(
                rest.items.iter().map(|r| r.file_id).collect::<Vec<_>>(),
                vec![b, null]
            );
            assert_eq!(rest.next_cursor, None);
            let past = browse_unidentified_merged(v, u64::MAX, 1)?;
            assert!(past.items.is_empty());
            assert_eq!(past.total_distinct, 3);
            Ok(())
        })
        .unwrap();
        let mut p = c.singleton_payload().unwrap();
        p.retirement_progress.push(RetirementProgress {
            group_id: 1,
            epoch_id: 1,
            state: "retiring".into(),
            cursor_article_number: 0,
            enumeration_complete: false,
        });
        c.commit_batch(p, vec![]).unwrap();
        c.with_paired_cut(|v| {
            let page = browse_unidentified_merged(v, 0, 10)?;
            assert_eq!(
                page.items.iter().map(|r| r.file_id).collect::<Vec<_>>(),
                vec![b, null]
            );
            assert_eq!(page.total_distinct, 2);
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn predicate_denials_on_cold_singletons_match_point_authorization() {
        use bindiggity_contracts::{AttributeKey, FieldPredicate, MemberExpr};
        let fixture = Fixture::new();
        let c = fixture.open().unwrap();
        let open = ingest(&c, 1, 1, Some(30), "ordinary");
        let secret = ingest(&c, 2, 1, Some(20), "secret plans");
        let hot = ingest(&c, 3, 2, Some(10), "secret hot");
        c.promote_singleton(hot, PromotionReason::UserAction)
            .unwrap();
        let rule = MemberExpr::Leaf(FieldPredicate::Contains {
            field: AttributeKey::Subject,
            value: "secret".into(),
        });
        c.catalog.lock().unwrap().conn.execute("INSERT INTO policy_rules(axis,target_kind,predicate_json) VALUES('hide','predicate',?)",
            [serde_json::to_string(&rule).unwrap()]).unwrap();
        for (file, allowed) in [(open, true), (secret, false), (hot, false)] {
            assert_eq!(c.authorize_file_now(file).unwrap().allowed, allowed);
        }
        let cancelled = AtomicBool::new(false);
        let limits = ScanLimits {
            max_rows: 10,
            max_bytes: 1 << 20,
            deadline: Instant::now() + Duration::from_secs(30),
        };
        c.with_paired_cut(|v| {
            let page = browse_unidentified_merged(v, 0, 10)?;
            assert_eq!(
                page.items.iter().map(|r| r.file_id).collect::<Vec<_>>(),
                vec![open]
            );
            assert_eq!(page.total_distinct, 1);
            let scan = scan_unidentified_predicate(v, limits, &cancelled, |_| true, |_| {})?;
            assert_eq!(scan.total_distinct, 1);
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn predicate_scan_counts_both_stores_and_stops_on_cancel_or_budget() {
        let fixture = Fixture::new();
        let c = fixture.open().unwrap();
        let a = ingest(&c, 1, 1, None, "Another RED post");
        ingest(&c, 2, 1, None, "blue text");
        ingest(&c, 3, 1, None, "neither");
        c.promote_singleton(a, PromotionReason::NzbReferenced)
            .unwrap();
        let cancelled = AtomicBool::new(false);
        let limits = ScanLimits {
            max_rows: 3,
            max_bytes: 10000,
            deadline: Instant::now() + Duration::from_secs(30),
        };
        c.with_paired_cut(|v| {
            let matches = |r: &CatalogFileRow| {
                r.normalized_subject
                    .as_ref()
                    .is_some_and(|s| s.contains("red") || s.contains("blue"))
            };
            let result = scan_unidentified_predicate(v, limits, &cancelled, matches, |_| {})?;
            assert_eq!(result.scanned_rows, 3);
            assert_eq!(result.total_distinct, 2);
            for (limit, reason) in [
                (
                    ScanLimits {
                        max_rows: 2,
                        ..limits
                    },
                    "row",
                ),
                (
                    ScanLimits {
                        max_bytes: result.scanned_bytes - 1,
                        ..limits
                    },
                    "byte",
                ),
                (
                    ScanLimits {
                        deadline: Instant::now(),
                        ..limits
                    },
                    "deadline",
                ),
            ] {
                assert!(
                    scan_unidentified_predicate(v, limit, &cancelled, matches, |_| {})
                        .unwrap_err()
                        .to_string()
                        .contains(reason)
                );
            }
            let mut visited = 0;
            let error = scan_unidentified_predicate(v, limits, &cancelled, matches, |p| {
                visited = p.scanned_rows;
                cancelled.store(true, Ordering::Release);
            })
            .unwrap_err();
            assert_eq!(visited, 1);
            assert!(error.to_string().contains("cancelled"));
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn cold_detail_preserves_location_header_disagreements() {
        let fixture = Fixture::new();
        let c = fixture.open().unwrap();
        let file = ingest(&c, 1, 1, Some(10), "canonical");
        let other = LocationKey {
            epoch_id: 2,
            article_number: 22,
        };
        let mut header = header("<1>", "Different SUBJECT", Some(15));
        header.raw_sender = None;
        assert_eq!(
            c.ingest_opaque_singleton(other.clone(), header, 19)
                .unwrap(),
            file
        );
        c.with_paired_cut(|v| {
            let parts = read_file_segments_cold(v, file)?;
            assert_eq!(parts.len(), 1);
            let article = read_article_cold(v, parts[0].1.article_id)?;
            assert_eq!(article.header.raw_subject, b"canonical");
            assert_eq!(article.locations.len(), 2);
            assert!(article.locations[0].header_override.is_none());
            let loc = &article.locations[1];
            assert_eq!(loc.key, other);
            let resolved = read_location_header_cold(v, loc.location.location_id)?;
            assert_eq!(resolved.raw_subject, b"Different SUBJECT");
            assert_eq!(resolved.raw_sender, None);
            assert_eq!(resolved.post_date_utc, Some(15));
            let difference = loc.header_override.as_ref().unwrap();
            assert_eq!(
                difference.raw_subject.as_deref(),
                Some(b"Different SUBJECT".as_slice())
            );
            assert_eq!(difference.post_date_utc, Some(15));
            Ok(())
        })
        .unwrap();
        assert!(
            c.promote_singleton(file, PromotionReason::UserAction)
                .unwrap()
        );
        assert_eq!(
            count(
                &c.catalog,
                "SELECT sum(distinct_loc_count) FROM file_epochs"
            ),
            2
        );
    }
}
