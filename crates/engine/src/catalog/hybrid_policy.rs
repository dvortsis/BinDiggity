//! Point authorization and replayable policy inputs for the hybrid catalog.
use super::{
    CatalogFileRow, content_type_name,
    hybrid_coordinator::{ColdMutation, HybridCoordinator, RuleUpdate, StagedBatchPayload},
    published_cut::PairedReadView,
    read::file_row,
    repository::persistence,
};
use crate::query::pattern::Pattern;
use bindiggity_cold_store::{
    cf::Family,
    codec::{
        Article, ArticleLocationKey, Codec, Location, LocationKey, Segment, SegmentKey, Unpromoted,
        UnpromotedKey,
    },
};
use bindiggity_contracts::{
    AttributeKey, ContentType, ContractError, FieldPredicate, FileId, MemberExpr,
};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::{BTreeMap, BTreeSet, HashMap};

type Result<T> = std::result::Result<T, ContractError>;

pub(super) fn decode<T: Codec>(bytes: &[u8]) -> Result<T> {
    T::decode(bytes).map_err(persistence)
}

pub(super) fn ids(db: &Connection, sql: &str, args: impl rusqlite::Params) -> Result<Vec<i64>> {
    db.prepare_cached(sql)
        .and_then(|mut q| q.query_map(args, |r| r.get(0))?.collect())
        .map_err(persistence)
}

/// The single retirement predicate: an epoch is fenced when it, or any other
/// epoch of its group, is retiring or pruned. `epoch` is an SQL expression.
pub(super) fn retired_epoch_predicate(epoch: &str) -> String {
    format!(
        "EXISTS(SELECT 1 FROM group_retirement_state gr WHERE gr.epoch_id={epoch}
        OR gr.group_id=(SELECT ne.group_id FROM numbering_epochs ne WHERE ne.epoch_id={epoch}))"
    )
}

pub(super) fn retired(db: &Connection, epoch: i64) -> Result<bool> {
    db.prepare_cached(&format!("SELECT {}", retired_epoch_predicate("?1")))
        .and_then(|mut q| q.query_row([epoch], |r| r.get(0)))
        .map_err(persistence)
}

/// Overlay the pending Step A on the published graph when deriving Step B.
/// Keep only changes from this batch and edges of the file being examined.
struct Graph<'a> {
    view: &'a PairedReadView<'a>,
    changes: HashMap<Family, BTreeMap<&'a [u8], Option<&'a [u8]>>>,
}

impl<'a> Graph<'a> {
    fn new(view: &'a PairedReadView<'a>, mutations: &'a [ColdMutation]) -> Self {
        let mut graph = Self {
            view,
            changes: HashMap::new(),
        };
        for m in mutations {
            graph
                .changes
                .entry(m.family)
                .or_default()
                .insert(&m.key, m.value.as_deref());
        }
        graph
    }

    fn visit(
        &self,
        family: Family,
        prefix: &[u8],
        mut f: impl FnMut(&[u8], &[u8]) -> Result<()>,
    ) -> Result<()> {
        let updates = self.changes.get(&family);
        for record in self.view.cold_snapshot.prefix(family, prefix) {
            let (key, value) = record?;
            if !updates.is_some_and(|m| m.contains_key(key.as_ref())) {
                f(&key, &value)?;
            }
        }
        if let Some(updates) = updates {
            use std::ops::Bound::{Included, Unbounded};
            for (&key, value) in updates
                .range::<[u8], _>((Included(prefix), Unbounded))
                .take_while(|(key, _)| key.starts_with(prefix))
            {
                if let Some(value) = value {
                    f(key, value)?;
                }
            }
        }
        Ok(())
    }

    fn locations(&self, file: i64) -> Result<BTreeMap<i64, i64>> {
        let mut articles = BTreeSet::new();
        self.visit(Family::Seg, &file.encode(), |_, bytes| {
            articles.insert(decode::<Segment>(bytes)?.article_id);
            Ok(())
        })?;
        let mut locations = BTreeMap::new();
        for article in articles {
            self.visit(Family::ArtLoc, &article.encode(), |k, v| {
                let location = decode::<ArticleLocationKey>(k)?.location_id;
                let epoch = decode::<LocationKey>(v)?.epoch_id;
                locations.insert(
                    i64::try_from(location).map_err(persistence)?,
                    i64::try_from(epoch).map_err(persistence)?,
                );
                Ok(())
            })?;
        }
        Ok(locations)
    }

    fn owners(&self, article: u64, out: &mut BTreeSet<i64>) -> Result<()> {
        self.visit(Family::ArtSeg, &article.encode(), |_, bytes| {
            out.insert(i64::try_from(decode::<SegmentKey>(bytes)?.file_id).map_err(persistence)?);
            Ok(())
        })
    }
}

fn ruled(db: &Connection, location: i64) -> Result<Vec<i64>> {
    ids(
        db,
        "SELECT rule_id FROM policy_ruled_locations WHERE location_id=?",
        [location],
    )
}

/// Stage both sides of a source rule edit. Pass None when disabling,
/// deleting, or changing the target kind away from a source observation.
pub fn stage_source_rule_retarget(
    db: &Connection,
    payload: &mut StagedBatchPayload,
    rule_id: i64,
    new_location: Option<i64>,
) -> Result<()> {
    for old in ids(
        db,
        "SELECT location_id FROM policy_ruled_locations WHERE rule_id=?",
        [rule_id],
    )? {
        if Some(old) != new_location {
            payload.policy_ruled_locations.push(RuleUpdate {
                target_id: old,
                rule_id,
                present: false,
            });
        }
    }
    if let Some(target_id) = new_location {
        payload.policy_ruled_locations.push(RuleUpdate {
            target_id,
            rule_id,
            present: true,
        });
    }
    Ok(())
}

/// Re-evaluate the entire surviving path for each pair, including staged edge
/// insertions/deletions and source retargets from the same batch.
pub fn recompute_affected_file_rules(
    view: &PairedReadView<'_>,
    mutations: &[ColdMutation],
    ruled_changes: &[RuleUpdate],
    touched_pairs: &[(i64, i64)],
) -> Result<Vec<RuleUpdate>> {
    let graph = Graph::new(view, mutations);
    let mut pairs = BTreeMap::<i64, BTreeSet<i64>>::new();
    for &(file, rule) in touched_pairs {
        pairs.entry(file).or_default().insert(rule);
    }
    let mut updates = Vec::new();
    let mut changes = HashMap::<i64, Vec<&RuleUpdate>>::new();
    for update in ruled_changes {
        changes.entry(update.target_id).or_default().push(update);
    }
    for (file, rules) in pairs {
        let mut live = BTreeSet::new();
        for (location, epoch) in graph.locations(file)? {
            if retired(view.sqlite_tx, epoch)? {
                continue;
            }
            let mut matched: BTreeSet<_> = ruled(view.sqlite_tx, location)?.into_iter().collect();
            for update in changes.get(&location).into_iter().flatten() {
                if update.present {
                    matched.insert(update.rule_id);
                } else {
                    matched.remove(&update.rule_id);
                }
            }
            live.extend(matched);
        }
        updates.extend(rules.into_iter().map(|rule_id| RuleUpdate {
            target_id: file,
            rule_id,
            present: live.contains(&rule_id),
        }));
    }
    Ok(updates)
}

/// Derive absolute post-batch counts and turn them into replayable deltas.
/// For rule edits, supply the union of removed and added location/rule bindings
/// in the payload. Old and new owners are discovered before either edge changes.
pub fn stage_policy_bridges(
    view: &PairedReadView<'_>,
    mutations: &[ColdMutation],
    p: &mut StagedBatchPayload,
) -> Result<()> {
    let before = Graph::new(view, &[]);
    let after = Graph::new(view, mutations);
    let mut files = BTreeSet::new();
    let mut articles = BTreeSet::new();
    let mut bindings = BTreeMap::new();
    for m in mutations {
        match m.family {
            Family::Seg => {
                files.insert(
                    i64::try_from(decode::<SegmentKey>(&m.key)?.file_id).map_err(persistence)?,
                );
            }
            Family::ArtLoc => {
                let edge = decode::<ArticleLocationKey>(&m.key)?;
                articles.insert(edge.article_id);
                let loc = i64::try_from(edge.location_id).map_err(persistence)?;
                for rule in ids(
                    view.sqlite_tx,
                    "SELECT rule_id FROM policy_rules WHERE target_kind='source_observation' AND target_id=?",
                    [loc],
                )? {
                    bindings.insert((loc, rule), m.value.is_some());
                }
                if m.value.is_none() {
                    for rule in ruled(view.sqlite_tx, loc)? {
                        bindings.insert((loc, rule), false);
                    }
                }
            }
            _ => {}
        }
    }
    for update in &p.policy_ruled_locations {
        bindings.insert((update.target_id, update.rule_id), update.present);
        if let Some(bytes) = view
            .cold_snapshot
            .get_cf(Family::LocById, &update.target_id.encode())?
        {
            let loc = view
                .cold_snapshot
                .get_cf(Family::Loc, &bytes)?
                .ok_or_else(|| persistence("missing source location"))?;
            articles.insert(decode::<Location>(&loc)?.article_id);
        }
    }
    for article in articles {
        before.owners(article, &mut files)?;
        after.owners(article, &mut files)?;
    }
    p.policy_ruled_locations = bindings
        .into_iter()
        .map(|((target_id, rule_id), present)| RuleUpdate {
            target_id,
            rule_id,
            present,
        })
        .collect();
    let promotions: BTreeSet<_> = p.promoted_files.iter().map(|f| f.file_id).collect();
    files.extend(&promotions);
    let mut touched: Vec<_> = p
        .policy_affected_file_rules
        .drain(..)
        .map(|update| (update.target_id, update.rule_id))
        .collect();
    p.file_epoch_deltas
        .retain(|(file, _, _)| !files.contains(file));
    for file in files {
        let hot = promotions.contains(&file)
            || view
                .sqlite_tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM files WHERE file_id=?)",
                    [file],
                    |r| r.get::<_, bool>(0),
                )
                .map_err(persistence)?;
        let mut counts = BTreeMap::<i64, i64>::new();
        let mut rules: BTreeSet<_> = ids(
            view.sqlite_tx,
            "SELECT rule_id FROM policy_affected_file_rules WHERE file_id=?",
            [file],
        )?
        .into_iter()
        .collect();
        for (loc, epoch) in after.locations(file)? {
            if hot {
                *counts.entry(epoch).or_default() += 1;
            }
            rules.extend(ruled(view.sqlite_tx, loc)?);
            rules.extend(
                p.policy_ruled_locations
                    .iter()
                    .filter(|u| u.target_id == loc)
                    .map(|u| u.rule_id),
            );
        }
        let mut stmt = view
            .sqlite_tx
            .prepare_cached("SELECT epoch_id,distinct_loc_count FROM file_epochs WHERE file_id=?")
            .map_err(persistence)?;
        for row in stmt
            .query_map([file], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))
            .map_err(persistence)?
        {
            let (epoch, n) = row.map_err(persistence)?;
            *counts.entry(epoch).or_default() -= n;
        }
        p.file_epoch_deltas.extend(
            counts
                .into_iter()
                .filter(|(_, n)| *n != 0)
                .map(|(epoch, n)| (file, epoch, n)),
        );
        touched.extend(rules.into_iter().map(|rule| (file, rule)));
    }
    p.policy_affected_file_rules
        .extend(recompute_affected_file_rules(
            view,
            mutations,
            &p.policy_ruled_locations,
            &touched,
        )?);
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthorizationDecision {
    pub allowed: bool,
    pub reason: Option<String>,
    pub protected: bool,
    pub catalog_revision: i64,
    pub policy_generation: i64,
}

/// Read at most one singleton's header and owner key. No promotion or denial cache.
pub struct UnpromotedAuthorization;

impl UnpromotedAuthorization {
    /// Stream callers can discard this decision after each item. Only the
    /// current singleton and its reachable sources participate.
    pub fn authorize(view: &PairedReadView<'_>, id: FileId) -> Result<AuthorizationDecision> {
        Self::evaluate(view, id, false)
    }

    fn evaluate(
        view: &PairedReadView<'_>,
        id: FileId,
        retaining_evidence: bool,
    ) -> Result<AuthorizationDecision> {
        let locations = file_locations(view, id)?;
        let row = Self::row(view, id, &locations)?;
        authorize_canonical(view, id, row, &locations, retaining_evidence)
    }

    fn row(
        view: &PairedReadView<'_>,
        id: FileId,
        locations: &BTreeMap<i64, i64>,
    ) -> Result<Option<CatalogFileRow>> {
        if locations.is_empty() {
            return Ok(None);
        }
        let key = SegmentKey {
            file_id: id.get() as u64,
            variant_id: 1,
            part_number: 1,
        };
        let Some(seg) = view.cold_snapshot.get_cf(Family::Seg, &key.encode())? else {
            return Ok(None);
        };
        let article_id = decode::<Segment>(&seg)?.article_id;
        let article: Article = decode(
            &view
                .cold_snapshot
                .get_cf(Family::Art, &article_id.encode())?
                .ok_or_else(|| persistence("missing singleton header"))?,
        )?;
        // A retirement batch may have moved ownership to a live cross-post
        // while a lower-numbered location is still awaiting enumeration.
        let mut owner_found = false;
        for epoch in locations.values().collect::<BTreeSet<_>>() {
            let owner = UnpromotedKey {
                epoch_id: *epoch as u64,
                post_date_utc: article.post_date_utc,
                file_id: key.file_id,
            };
            if let Some(bytes) = view
                .cold_snapshot
                .get_cf(Family::Unpromoted, &owner.encode())?
            {
                let singleton: Unpromoted = decode(&bytes)?;
                if singleton.article_id != article_id
                    || locations.get(&(singleton.location_id as i64)) != Some(epoch)
                {
                    return Err(persistence("singleton owner mismatch"));
                }
                owner_found = true;
                break;
            }
        }
        if !owner_found {
            return Ok(None);
        }
        let normalize = |b: &[u8]| String::from_utf8_lossy(b).to_lowercase();
        Ok(Some(CatalogFileRow {
            file_id: id,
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
        }))
    }
}

#[derive(Clone)]
struct Facts {
    row: CatalogFileRow,
    groups: BTreeSet<String>,
    tags: BTreeSet<String>,
}

impl Facts {
    fn number(&self, field: AttributeKey) -> Option<i64> {
        match field {
            AttributeKey::PostDateUtc => self.row.post_date_utc,
            AttributeKey::SizeBytes => self.row.known_bytes.and_then(|n| n.try_into().ok()),
            _ => None,
        }
    }

    fn strings(&self, field: AttributeKey) -> Vec<&str> {
        let r = &self.row;
        let value = match field {
            AttributeKey::Sender => r.normalized_sender.as_deref(),
            AttributeKey::Subject => r.normalized_subject.as_deref(),
            AttributeKey::Filename => r.display_filename.as_deref(),
            AttributeKey::Extension => r.extension.as_deref(),
            AttributeKey::Completeness => {
                (r.completeness != "unknown").then_some(r.completeness.as_str())
            }
            AttributeKey::Availability => {
                (r.availability != "unknown").then_some(r.availability.as_str())
            }
            AttributeKey::ContentType => Some(content_type_name(r.content_type)),
            AttributeKey::SetTag => return self.tags.iter().map(String::as_str).collect(),
            AttributeKey::GroupName => return self.groups.iter().map(String::as_str).collect(),
            // Media facts come from downloaded bytes, so a header-only row never has them.
            _ => None,
        };
        value.into_iter().collect()
    }

    // Preserve SQL NULL through NOT, AND and OR, including empty collections.
    fn matches(&self, expr: &MemberExpr) -> Option<bool> {
        use FieldPredicate::*;
        match expr {
            MemberExpr::Not(e) => self.matches(e).map(|v| !v),
            MemberExpr::And(items) | MemberExpr::Or(items) => {
                let and = matches!(expr, MemberExpr::And(_));
                let mut result = Some(and);
                for e in items {
                    match self.matches(e) {
                        Some(v) if v != and => return Some(v),
                        None => result = None,
                        _ => {}
                    }
                }
                result
            }
            MemberExpr::Leaf(p) => match p {
                IsUnknown { field } => Some(
                    !field.never_applies_to(self.row.content_type)
                        && self.number(*field).is_none()
                        && self.strings(*field).is_empty(),
                ),
                IsNotApplicable { field } => Some(field.never_applies_to(self.row.content_type)),
                HasConflict { .. } => Some(false),
                GteI64 { field, value } => self.number(*field).map(|n| n >= *value),
                LteI64 { field, value } => self.number(*field).map(|n| n <= *value),
                Matches { field, value } if field.is_free_text() => {
                    let pattern = Pattern::parse(value).ok()?;
                    let strings = self.strings(*field);
                    strings.first().map(|text| pattern.matches(text))
                }
                Matches { .. } => None,
                Eq { field, value }
                | Contains { field, value }
                | NoneInCollection { field, value } => {
                    let contains = matches!(p, Contains { .. });
                    let hit = if let Some(n) = self.number(*field) {
                        contains && n.to_string().contains(value)
                    } else {
                        let strings = self.strings(*field);
                        if strings.is_empty() {
                            return None;
                        }
                        strings.iter().any(|s| {
                            if contains {
                                s.contains(value)
                            } else if *field == AttributeKey::Sender {
                                crate::catalog::senders::key(s)
                                    == crate::catalog::senders::key(value)
                            } else {
                                *s == value
                            }
                        })
                    };
                    Some(if matches!(p, NoneInCollection { .. }) {
                        !hit
                    } else {
                        hit
                    })
                }
            },
        }
    }
}

#[derive(Debug, Clone, Eq, PartialEq, Ord, PartialOrd)]
pub struct GroupSource {
    pub group_id: i64,
    pub name: String,
    pub followed: bool,
}

fn file_locations(view: &PairedReadView<'_>, file: FileId) -> Result<BTreeMap<i64, i64>> {
    let mut locations = Graph::new(view, &[]).locations(file.get())?;
    let mut stmt = view
        .sqlite_tx
        .prepare_cached(
            "SELECT DISTINCT l.location_id,l.epoch_id FROM file_segments s
         JOIN article_locations l USING(article_id) WHERE s.file_id=?",
        )
        .map_err(persistence)?;
    for row in stmt
        .query_map([file.get()], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(persistence)?
    {
        let (loc, epoch) = row.map_err(persistence)?;
        locations.insert(loc, epoch);
    }
    Ok(locations)
}

#[derive(Default)]
struct SourcePolicy {
    live: bool,
    groups: BTreeSet<GroupSource>,
    live_rules: BTreeSet<i64>,
    retiring_groups: BTreeSet<String>,
    evidence_rules: BTreeSet<i64>,
}

fn inspect_sources(db: &Connection, locations: &BTreeMap<i64, i64>) -> Result<SourcePolicy> {
    let mut result = SourcePolicy::default();
    let mut rules = db.prepare_cached(
        "SELECT r.rule_id,r.axis FROM policy_rules r
         WHERE r.enabled AND r.target_kind='source_observation'
         AND (r.target_id=?1 OR r.rule_id IN (SELECT rule_id FROM policy_ruled_locations WHERE location_id=?1))
         AND NOT EXISTS(SELECT 1 FROM policy_rule_exceptions x WHERE x.rule_id=r.rule_id
           AND x.target_kind='source_observation' AND x.target_id=?1)"
    ).map_err(persistence)?;
    let mut group = db
        .prepare_cached(
            "SELECT ng.group_id,ng.group_name,ng.followed FROM numbering_epochs e
         JOIN newsgroups ng USING(group_id) WHERE e.epoch_id=?",
        )
        .map_err(persistence)?;
    for (&loc, &epoch) in locations {
        let live = !retired(db, epoch)?;
        result.live |= live;
        let mut visible = true;
        let matches = rules
            .query_map([loc], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
            .map_err(persistence)?;
        for row in matches {
            let (id, axis) = row.map_err(persistence)?;
            result.evidence_rules.insert(id);
            if live {
                result.live_rules.insert(id);
            }
            visible &= !matches!(axis.as_str(), "block" | "hide");
        }
        if visible
            && let Some(source) = group
                .query_row([epoch], |r| {
                    Ok(GroupSource {
                        group_id: r.get(0)?,
                        name: r.get(1)?,
                        followed: r.get(2)?,
                    })
                })
                .optional()
                .map_err(persistence)?
        {
            if live {
                result.groups.insert(source);
            } else {
                result.retiring_groups.insert(source.name);
            }
        }
    }
    Ok(result)
}

/// Exact GROUP_SOURCES projection, shared with predicate authorization.
/// A ruled location disappears individually; another source in the same group
/// still contributes that group, including its follow flag.
pub fn group_sources(view: &PairedReadView<'_>, file: FileId) -> Result<BTreeSet<GroupSource>> {
    Ok(inspect_sources(view.sqlite_tx, &file_locations(view, file)?)?.groups)
}

/// Evaluate a raw ID using both sides of one publication. Source rules also
/// check their direct target so an absent bridge candidate cannot grant access.
pub fn authorize_file_now(view: &PairedReadView<'_>, id: FileId) -> Result<AuthorizationDecision> {
    authorize(view, id, false)
}

pub(super) fn protected_during_retirement(view: &PairedReadView<'_>, id: FileId) -> Result<bool> {
    Ok(authorize(view, id, true)?.protected)
}

fn authorize(
    view: &PairedReadView<'_>,
    id: FileId,
    retaining_evidence: bool,
) -> Result<AuthorizationDecision> {
    let hot = view.sqlite_tx.query_row(
        "SELECT f.*,0 AS is_personally_blocked,0 AS is_personally_hidden FROM files f WHERE file_id=?",
        [id.get()],file_row
    ).optional().map_err(persistence)?;
    if hot.is_none() {
        return UnpromotedAuthorization::evaluate(view, id, retaining_evidence);
    }
    let locations = file_locations(view, id)?;
    authorize_canonical(view, id, hot, &locations, retaining_evidence)
}

fn authorize_canonical(
    view: &PairedReadView<'_>,
    id: FileId,
    row: Option<CatalogFileRow>,
    locations: &BTreeMap<i64, i64>,
    retaining_evidence: bool,
) -> Result<AuthorizationDecision> {
    let db = view.sqlite_tx;
    let mut decision = AuthorizationDecision {
        allowed: false,
        reason: None,
        protected: false,
        catalog_revision: view.cut.catalog_revision,
        policy_generation: view.cut.policy_generation,
    };
    let Some(row) = row else {
        decision.reason = Some("unknown file".into());
        return Ok(decision);
    };
    let sources = inspect_sources(db, locations)?;
    if !locations.is_empty() && !sources.live {
        decision.reason = Some("all source epochs retiring".into());
    }
    let mut facts = Facts {
        row,
        groups: sources.groups.iter().map(|g| g.name.clone()).collect(),
        tags: BTreeSet::new(),
    };
    let mut tags=db.prepare_cached("SELECT DISTINCT s.set_tag FROM set_members m JOIN sets s USING(set_id)
        WHERE m.file_id=? AND s.set_tag IS NOT NULL AND NOT EXISTS(SELECT 1 FROM policy_rules r
        WHERE enabled AND axis IN ('block','hide') AND ((target_kind='membership' AND target_id=m.membership_id) OR (target_kind='real_set' AND target_id=s.set_id))
        AND NOT EXISTS(SELECT 1 FROM policy_rule_exceptions x WHERE x.rule_id=r.rule_id AND x.target_kind=r.target_kind AND x.target_id=r.target_id))").map_err(persistence)?;
    facts.tags = tags
        .query_map([id.get()], |r| r.get(0))
        .and_then(|rows| rows.collect())
        .map_err(persistence)?;
    let prior = (retaining_evidence && !sources.retiring_groups.is_empty()).then(|| {
        let mut original = facts.clone();
        original.groups.extend(sources.retiring_groups);
        original
    });
    let mut stmt=db.prepare_cached("SELECT rule_id,axis,target_kind,target_id,predicate_json FROM policy_rules r
        WHERE enabled AND axis IN ('hide','block','protect') AND NOT EXISTS(SELECT 1 FROM policy_rule_exceptions x
        WHERE x.rule_id=r.rule_id AND x.target_kind='logical_file' AND x.target_id=?) ORDER BY rule_id").map_err(persistence)?;
    let mut rows = stmt.query([id.get()]).map_err(persistence)?;
    while let Some(r) = rows.next().map_err(persistence)? {
        let rule: i64 = r.get(0).map_err(persistence)?;
        let axis: String = r.get(1).map_err(persistence)?;
        let kind: String = r.get(2).map_err(persistence)?;
        let target: Option<i64> = r.get(3).map_err(persistence)?;
        let json: Option<String> = r.get(4).map_err(persistence)?;
        let matches = match kind.as_str() {
            "logical_file" => target == Some(id.get()),
            "source_observation" if retaining_evidence && axis == "protect" => {
                sources.evidence_rules.contains(&rule)
            }
            "source_observation" => sources.live_rules.contains(&rule),
            "membership" | "real_set" => db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM set_members m WHERE file_id=?1
                 AND ((?2='membership' AND membership_id=?3) OR (?2='real_set' AND set_id=?3))
                 AND NOT EXISTS(SELECT 1 FROM policy_rule_exceptions x WHERE x.rule_id=?4 AND
                 ((x.target_kind='membership' AND x.target_id=m.membership_id)
                   OR (?2='real_set' AND x.target_kind='real_set' AND x.target_id=m.set_id))))",
                    params![id.get(), kind, target, rule],
                    |r| r.get(0),
                )
                .map_err(persistence)?,
            "predicate" => {
                // A malformed stored denial or protection rule fails closed.
                let expr = json
                    .as_deref()
                    .and_then(|s| crate::policies::parse_predicate_rule(s).ok());
                expr.is_none_or(|e| {
                    facts.matches(&e) == Some(true)
                        || (axis == "protect"
                            && prior
                                .as_ref()
                                .is_some_and(|original| original.matches(&e) == Some(true)))
                })
            }
            _ => return Err(persistence("unknown policy target")),
        };
        if matches {
            if axis == "protect" {
                decision.protected = true;
            } else if decision.reason.is_none() {
                decision.reason = Some(format!("{axis} rule {rule}"));
            }
        }
    }
    decision.allowed = decision.reason.is_none();
    Ok(decision)
}

impl HybridCoordinator {
    /// Commit an ingest, reconciliation, promotion or policy-bridge batch.
    /// Check epoch admission and derive the hot inputs under the coordinator's
    /// writer guard so retirement cannot publish between validation and Step A.
    pub fn commit_policy_batch(
        &self,
        mut payload: StagedBatchPayload,
        mutations: Vec<ColdMutation>,
    ) -> Result<super::published_cut::PublishedCutMeta> {
        let mut writer = self.writer()?;
        self.require_healthy()?;
        self.with_paired_cut(|v| {
            super::hybrid_removal::assert_batch_writable(v, &payload, &mutations)?;
            stage_policy_bridges(v, &mutations, &mut payload)
        })?;
        self.commit_locked(&mut writer, payload, mutations, || Ok(()))
    }

    pub fn authorize_file_now(&self, id: FileId) -> Result<AuthorizationDecision> {
        self.with_paired_cut(|v| authorize_file_now(v, id))
    }
    /// Call on stream start and immediately before releasing each bounded chunk.
    pub fn stream_authorizer(self: std::sync::Arc<Self>) -> impl Fn(FileId) -> bool + Send + Sync {
        move |id| self.authorize_file_now(id).is_ok_and(|d| d.allowed)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::catalog::{
        hybrid_coordinator::{PromotedFile, tests::Fixture},
        lazy_singleton::PromotionReason,
        test_support::{count, seed_epoch},
    };
    use bindiggity_cold_store::codec::{ArticleSegmentKey, Crc32Valid};

    pub(in crate::catalog) fn ingest(
        c: &HybridCoordinator,
        epoch: u64,
        n: u64,
        mid: &str,
        subject: &str,
    ) -> FileId {
        c.ingest_opaque_singleton(
            LocationKey {
                epoch_id: epoch,
                article_number: n,
            },
            Article {
                message_id: Some(mid.as_bytes().to_owned()),
                raw_subject: subject.as_bytes().to_owned(),
                raw_sender: Some(b"sender".to_vec()),
                sender_id: None,
                post_date_utc: None,
                post_date_raw: None,
                declared_bytes: Some(10),
                flags: 0,
            },
            n as i64,
        )
        .unwrap()
    }

    fn publish(c: &HybridCoordinator, changes: Vec<ColdMutation>, mut p: StagedBatchPayload) {
        let cut = c.published().unwrap();
        p.catalog_uuid = cut.catalog_uuid;
        p.batch_id = cut.last_applied_batch_id + 1;
        p.bump_catalog_revision = true;
        c.with_paired_cut(|v| stage_policy_bridges(v, &changes, &mut p))
            .unwrap();
        c.commit_batch(p, changes).unwrap();
    }

    fn sender_rule(c: &HybridCoordinator) {
        let rule = MemberExpr::Leaf(FieldPredicate::Eq {
            field: AttributeKey::Sender,
            value: "restricted".into(),
        });
        c.catalog.lock().unwrap().conn.execute("INSERT INTO policy_rules(axis,target_kind,predicate_json) VALUES('block','predicate',?)",
            [serde_json::to_string(&rule).unwrap()]).unwrap();
    }

    #[test]
    fn current_enrichment_revokes_without_a_generation_change() {
        let fixture = Fixture::new();
        let c = std::sync::Arc::new(fixture.open().unwrap());
        seed_epoch(&c.catalog);
        sender_rule(&c);
        let file = ingest(&c, 1, 11, "<a>", "ordinary");
        c.promote_singleton(file, PromotionReason::UserAction)
            .unwrap();
        let allowed = c.authorize_file_now(file).unwrap();
        let check = c.clone().stream_authorizer();
        assert!(allowed.allowed && check(file));
        let update = PromotedFile {
            file_id: file.get(),
            content_type: "unidentified".into(),
            display_filename: Some("enriched".into()),
            extension: None,
            normalized_sender: Some("restricted".into()),
            normalized_subject: Some("ordinary".into()),
            post_date_utc: None,
            known_bytes: Some(10),
            completeness: "unknown".into(),
            availability: "unknown".into(),
            blake3_hex: None,
            created_revision: 1,
        };
        publish(
            &c,
            vec![],
            StagedBatchPayload {
                promoted_files: vec![update],
                ..Default::default()
            },
        );
        let denied = c.authorize_file_now(file).unwrap();
        assert_eq!(denied.policy_generation, allowed.policy_generation);
        assert!(!denied.allowed && !check(file));
    }

    #[test]
    fn singleton_predicate_uses_the_paired_header_and_rule_exception() {
        let fixture = Fixture::new();
        let c = fixture.open().unwrap();
        seed_epoch(&c.catalog);
        let file = ingest(&c, 1, 12, "<b>", "opaque");
        let expr = MemberExpr::And(vec![
            MemberExpr::Leaf(FieldPredicate::Eq {
                field: AttributeKey::GroupName,
                value: "alt.binaries.test".into(),
            }),
            MemberExpr::Leaf(FieldPredicate::Contains {
                field: AttributeKey::Subject,
                value: "paq".into(),
            }),
        ]);
        c.catalog.lock().unwrap().conn.execute("INSERT INTO policy_rules(axis,target_kind,predicate_json) VALUES('hide','predicate',?)",
            [serde_json::to_string(&expr).unwrap()]).unwrap();
        assert!(!c.authorize_file_now(file).unwrap().allowed);
        assert_eq!(count(&c.catalog, "SELECT count(*) FROM files"), 0);
        assert_eq!(
            count(
                &c.catalog,
                "SELECT count(*) FROM policy_affected_file_rules"
            ),
            0
        );
        c.catalog.lock().unwrap().conn.execute("INSERT INTO policy_rule_exceptions(rule_id,target_kind,target_id,created_at_utc) VALUES(1,'logical_file',?,0)",[file.get()]).unwrap();
        assert!(c.authorize_file_now(file).unwrap().allowed);
        assert!(!c.authorize_file_now(FileId(999)).unwrap().allowed);
    }

    #[test]
    fn a_pattern_rule_applies_to_a_header_that_is_not_in_sqlite() {
        let fixture = Fixture::new();
        let c = fixture.open().unwrap();
        seed_epoch(&c.catalog);
        let hit = ingest(&c, 1, 12, "<a>", "beach day");
        let other = ingest(&c, 1, 13, "<b>", "beach party");
        let rule = MemberExpr::Leaf(FieldPredicate::Matches {
            field: AttributeKey::Subject,
            value: "BEACH*d?y".into(),
        });
        c.catalog.lock().unwrap().conn.execute("INSERT INTO policy_rules(axis,target_kind,predicate_json) VALUES('hide','predicate',?)",
            [serde_json::to_string(&rule).unwrap()]).unwrap();
        assert!(!c.authorize_file_now(hit).unwrap().allowed);
        assert!(c.authorize_file_now(other).unwrap().allowed);
    }

    #[test]
    fn retarget_reconciles_old_and_new_owners_and_group_sources() {
        let fixture = Fixture::new();
        let c = fixture.open().unwrap();
        seed_epoch(&c.catalog);
        let a = ingest(&c, 1, 4, "<a>", "a");
        assert_eq!(ingest(&c, 1, 5, "<a>", "a"), a);
        let b = ingest(&c, 1, 6, "<b>", "b");
        let location = |number| {
            let key = LocationKey {
                epoch_id: 1,
                article_number: number,
            };
            let value = c.cold.get_cf(Family::Loc, key.encode()).unwrap().unwrap();
            decode::<Location>(&value).unwrap().location_id as i64
        };
        let (first, next) = (location(4), location(6));
        c.catalog.lock().unwrap().conn.execute(
            "INSERT INTO policy_rules(rule_id,axis,target_kind,target_id) VALUES(7,'block','source_observation',?)",[first]).unwrap();
        let edit = |target| {
            let cut = c.published().unwrap();
            let mut p = StagedBatchPayload {
                catalog_uuid: cut.catalog_uuid,
                batch_id: cut.last_applied_batch_id + 1,
                bump_policy_generation: true,
                ..Default::default()
            };
            c.with_paired_cut(|view| {
                stage_source_rule_retarget(view.sqlite_tx, &mut p, 7, Some(target))
            })
            .unwrap();
            c.commit_policy_batch(p, vec![]).unwrap();
        };
        edit(first);
        let groups = |f| c.with_paired_cut(|v| group_sources(v, f)).unwrap();
        assert_eq!(groups(a).len(), 1); // second observation in the same group
        assert!(!c.authorize_file_now(a).unwrap().allowed);
        assert!(c.authorize_file_now(b).unwrap().allowed);
        c.catalog
            .lock()
            .unwrap()
            .conn
            .execute(
                "UPDATE policy_rules SET target_id=? WHERE rule_id=7",
                [next],
            )
            .unwrap();
        edit(next);
        assert_eq!(
            count(
                &c.catalog,
                "SELECT file_id FROM policy_affected_file_rules WHERE rule_id=7"
            ),
            b.get()
        );
        assert_eq!(
            count(
                &c.catalog,
                "SELECT location_id FROM policy_ruled_locations WHERE rule_id=7"
            ),
            next
        );
        assert!(c.authorize_file_now(a).unwrap().allowed);
        assert!(!c.authorize_file_now(b).unwrap().allowed);
        assert!(groups(b).is_empty());
        c.catalog
            .lock()
            .unwrap()
            .conn
            .execute(
                "INSERT INTO policy_rule_exceptions(rule_id,target_kind,target_id,created_at_utc)
            VALUES(7,'source_observation',?,0)",
                [next],
            )
            .unwrap();
        assert!(c.authorize_file_now(b).unwrap().allowed);
        assert!(groups(b).first().unwrap().followed);
    }

    #[test]
    fn affected_pair_survives_one_of_two_removed_edges() {
        let fixture = Fixture::new();
        let c = fixture.open().unwrap();
        seed_epoch(&c.catalog);
        let file = ingest(&c, 1, 11, "<a>", "one");
        let other = ingest(&c, 1, 12, "<b>", "two");
        c.promote_singleton(file, PromotionReason::UserAction)
            .unwrap();
        let segment = |id| {
            c.with_paired_cut(|v| super::super::lazy_singleton::read_file_segments_cold(v, id))
                .unwrap()
                .remove(0)
        };
        let (first, one) = segment(file);
        let (_, two) = segment(other);
        let key = SegmentKey {
            part_number: 2,
            ..first.clone()
        };
        let extra = Segment {
            segment_id: 100,
            article_id: two.article_id,
            range_start: 0,
            range_end: 9,
            crc32_valid: Crc32Valid::Unknown,
        };
        let loc = |n| {
            decode::<Location>(
                &c.cold
                    .get_cf(
                        Family::Loc,
                        LocationKey {
                            epoch_id: 1,
                            article_number: n,
                        }
                        .encode(),
                    )
                    .unwrap()
                    .unwrap(),
            )
            .unwrap()
            .location_id as i64
        };
        let l1 = loc(11);
        let l2 = loc(12);
        c.catalog.lock().unwrap().conn.execute("INSERT INTO policy_rules(rule_id,axis,target_kind,target_id) VALUES(7,'block','source_observation',?)",[l1]).unwrap();
        let edge = |family, key, value| ColdMutation { family, key, value };
        let reverse = |s: &Segment| {
            ArticleSegmentKey {
                article_id: s.article_id,
                segment_id: s.segment_id,
            }
            .encode()
        };
        let bindings = [l1, l2]
            .into_iter()
            .map(|target_id| RuleUpdate {
                target_id,
                rule_id: 7,
                present: true,
            })
            .collect();
        publish(
            &c,
            vec![
                edge(Family::Seg, key.encode(), Some(extra.encode())),
                edge(Family::ArtSeg, reverse(&extra), Some(key.encode())),
            ],
            StagedBatchPayload {
                policy_ruled_locations: bindings,
                ..Default::default()
            },
        );
        let affected = || {
            count(
                &c.catalog,
                &format!(
                    "SELECT count(*) FROM policy_affected_file_rules WHERE rule_id=7 AND file_id={}",
                    file.get()
                ),
            )
        };
        let locations = || {
            count(
                &c.catalog,
                &format!(
                    "SELECT coalesce(sum(distinct_loc_count),0) FROM file_epochs WHERE file_id={}",
                    file.get()
                ),
            )
        };
        assert_eq!((affected(), locations()), (1, 2));
        let duplicate = SegmentKey {
            part_number: 3,
            ..key.clone()
        };
        let copy = Segment {
            segment_id: 101,
            ..extra.clone()
        };
        publish(
            &c,
            vec![
                edge(Family::Seg, duplicate.encode(), Some(copy.encode())),
                edge(Family::ArtSeg, reverse(&copy), Some(duplicate.encode())),
            ],
            Default::default(),
        );
        assert_eq!(locations(), 2);
        let remove = |key: SegmentKey, s: Segment| {
            publish(
                &c,
                vec![
                    edge(Family::Seg, key.encode(), None),
                    edge(Family::ArtSeg, reverse(&s), None),
                ],
                Default::default(),
            )
        };
        remove(duplicate, copy);
        remove(first, one);
        assert_eq!((affected(), locations()), (1, 1));
        remove(key, extra);
        assert_eq!((affected(), locations()), (0, 0));
    }

    #[test]
    fn sender_equality_merges_formatted_variants() {
        let make = |sender: &str| Facts {
            row: CatalogFileRow {
                file_id: FileId(1),
                content_type: ContentType::Photos,
                display_filename: Some("a.jpg".into()),
                extension: Some("jpg".into()),
                normalized_sender: Some(sender.into()),
                normalized_subject: None,
                post_date_utc: None,
                known_bytes: None,
                completeness: "unknown".into(),
                availability: "unknown".into(),
                is_personally_hidden: false,
                is_personally_blocked: false,
            },
            tags: BTreeSet::new(),
            groups: BTreeSet::new(),
        };
        let eq = MemberExpr::Leaf(FieldPredicate::Eq {
            field: AttributeKey::Sender,
            value: "hello@email.com (hello)".into(),
        });
        for sender in [
            "hello@email.com (hello)",
            "hello@email.com <hello>",
            "hello@email.com  (hello)",
            "hello <hello@email.com>",
        ] {
            assert_eq!(make(sender).matches(&eq), Some(true), "{sender:?}");
        }
        assert_eq!(make("other@email.com (hello)").matches(&eq), Some(false));
    }
}
