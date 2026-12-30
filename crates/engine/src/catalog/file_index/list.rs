//! Lists from the index: which files belong to a population, and their groups.
//!
//! This gives the same answers as the SQL that `query::scoped_ctes` and `grouped.rs` make for the
//! same request, which the tests compare. What it can't answer it leaves to them.

use super::{
    BLOCK, Blocks, Bounds, Columns, FileIndex, KINDS, MOST_UNSTORED,
    build::AT_WORK,
    part::{NO, NameTest, Names, Part, UNKNOWN, YES},
    read_names, stores_names,
};
use crate::catalog::{
    browse::{IdPage, PopulationSpec, Position, SMALL, ScopeSize, common},
    exact_tally::{DEFAULT_TALLY_MEMORY_BYTES, ExactEntry, ExactTally, TallyKey},
    grouped::{Bucket, Grouping, NamedNewsgroups, Newsgroups, Tally, calendar_key},
    list_jobs,
    posted_size::Sizer,
    repository::persistence,
};
use crate::query::{PopulationMode, pattern::Pattern};
use bindiggity_contracts::*;
use rusqlite::{Connection, params_from_iter, types::Value};
use std::{
    borrow::Cow,
    cell::OnceCell,
    collections::{BinaryHeap, HashMap, HashSet},
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

/// The same limit as [`crate::query::pattern`] has for one search.
const MOST_PATTERNS: usize = 256;
/// More titles than this are read from the whole table instead of one by one.
const MANY_TITLES: usize = 2_000;
/// How often a list looks whether the blocks that it needs are stored.
const LOOK_AGAIN: Duration = Duration::from_millis(200);
const NOBODY: u32 = u32::MAX;
/// After so many blocks a list looks whether someone still wants it.
const CHECK_EVERY: i64 = 256;

/// A hide or block rule with a condition.
struct Rule {
    test: MemberExpr,
    /// Files that the user excepted.
    except: HashSet<i64>,
}

/// Everything about a request that is the same for all files.
struct Plan {
    kinds: Vec<usize>,
    /// The newsgroups of the scope.
    scope: HashSet<i64>,
    names: HashMap<i64, String>,
    newsgroups: NamedNewsgroups,
    complete_only: bool,
    max_crosspost_groups: Option<usize>,
    /// The only files that can belong to the list, in order: what the search found, and those of
    /// a sender or a set.
    found: Option<Vec<i64>>,
    /// Files that were hidden or blocked one by one, in order.
    hidden: Vec<i64>,
    hidden_sets: HashSet<i64>,
    /// Hidden places in a set, by file and set.
    hidden_members: HashSet<(i64, i64)>,
    rules: Vec<Rule>,
    selector: Option<MemberExpr>,
    date: Bounds,
    size: Bounds,
    path: Vec<(Grouping, Option<String>, Option<SetId>)>,
    /// Persistent manual group aliases captured in the same snapshot transaction as `rules`.
    aliases: Arc<crate::catalog::aliases::AliasMap>,
    /// Whether the request sees tags at all.
    tagged: bool,
    now: i64,
    offset: i32,
}

/// Files of one part of the index.
struct View<'a> {
    part: &'a Part,
    block: i64,
    kind: usize,
    /// The places of those that belong to the list.
    at: Vec<u32>,
}

impl View<'_> {
    fn file(&self, at: u32) -> i64 {
        self.block * BLOCK + self.part.id(at as usize)
    }
}

/// The group of each file of a view. A file can be in several, or in none.
struct Coded<'a> {
    /// For each file the place of its value or list, or [`NOBODY`] when it has none.
    codes: Vec<u32>,
    values: Values<'a>,
}

enum Values<'a> {
    Texts(&'a super::columns::Texts),
    Own(Vec<Cow<'a, str>>),
    /// Several values for one file, or none.
    Lists(Vec<Vec<String>>),
    /// The same for sets, by their IDs.
    Sets(Vec<Vec<i64>>),
}

impl Coded<'_> {
    fn count(&self) -> usize {
        match &self.values {
            Values::Texts(texts) => texts.count(),
            Values::Own(values) => values.len(),
            Values::Lists(lists) => lists.len(),
            Values::Sets(sets) => sets.len(),
        }
    }
}

/// A population in the index, as one snapshot of the catalog has it.
pub(in crate::catalog) struct IndexedList<'a> {
    index: &'a FileIndex,
    db: &'a Connection,
    blocks: Blocks,
    plan: Plan,
    /// The tags of all sets, read when something asks for them.
    tags: OnceCell<HashMap<i64, String>>,
}

/// One file with what a grouped list needs to know.
pub(in crate::catalog) struct IndexedFile {
    pub id: i64,
    pub bytes: Option<i64>,
    pub posted: Option<i64>,
    pub date: Option<i64>,
    /// For each level the place of its value in [`IndexedFiles::levels`].
    pub groups: [u32; 2],
    /// Its place in the set of the last level.
    pub ordinal: Option<i64>,
}

/// How many files there are, and the groups by each key.
pub(in crate::catalog) type Counted = (u64, Vec<Vec<Bucket>>);

/// The value of a group, and the set if it is one.
pub(in crate::catalog) type GroupValue = (Option<String>, Option<i64>);

/// Some files of a list, with the values that they are grouped by.
pub(in crate::catalog) struct IndexedFiles {
    pub files: Vec<IndexedFile>,
    pub levels: Vec<Vec<GroupValue>>,
}

/// Only required conjuncts constrain every matching row. In particular, never
/// descend into a disjunction, a negation or a hide/block rule.
pub(super) fn selector_bounds(selector: Option<&MemberExpr>) -> (Bounds, Bounds) {
    fn collect(expr: &MemberExpr, date: &mut Bounds, size: &mut Bounds) {
        use FieldPredicate::*;
        let (field, min, max) = match expr {
            MemberExpr::And(all) => {
                for child in all {
                    collect(child, date, size);
                }
                return;
            }
            MemberExpr::Leaf(GteI64 { field, value }) => (*field, Some(*value), None),
            MemberExpr::Leaf(LteI64 { field, value }) => (*field, None, Some(*value)),
            MemberExpr::Leaf(Eq { field, value }) => {
                let Ok(n) = value.parse::<i64>() else { return };
                (*field, Some(n), Some(n))
            }
            _ => return,
        };
        let bounds = match field {
            AttributeKey::PostDateUtc => date,
            AttributeKey::SizeBytes => size,
            _ => return,
        };
        if let Some(lo) = min {
            bounds.min = Some(bounds.min.map_or(lo, |old| old.max(lo)));
        }
        if let Some(hi) = max {
            bounds.max = Some(bounds.max.map_or(hi, |old| old.min(hi)));
        }
    }
    let (mut date, mut size) = (Bounds::default(), Bounds::default());
    if let Some(expr) = selector {
        collect(expr, &mut date, &mut size);
    }
    (date, size)
}

/// Whether the index has what a condition asks for.
fn can_test(expr: &MemberExpr, patterns: &mut usize) -> bool {
    use FieldPredicate::*;
    match expr {
        MemberExpr::Leaf(Eq {
            field: AttributeKey::PostDateUtc | AttributeKey::SizeBytes,
            value,
        }) => value.parse::<i64>().is_ok(),
        MemberExpr::Leaf(
            Eq { field, .. } | Contains { field, .. } | NoneInCollection { field, .. },
        ) => !field.is_media() && !field.is_numeric(),
        MemberExpr::Leaf(Matches { field, value }) => {
            *patterns += 1;
            field.is_free_text() && *patterns <= MOST_PATTERNS && Pattern::parse(value).is_ok()
        }
        MemberExpr::Leaf(
            GteI64 { field, .. }
            | LteI64 { field, .. }
            | IsUnknown { field }
            | IsNotApplicable { field }
            | HasConflict { field },
        ) => !field.is_media(),
        MemberExpr::And(all) | MemberExpr::Or(all) => all.iter().all(|e| can_test(e, patterns)),
        MemberExpr::Not(inner) => can_test(inner, patterns),
    }
}

fn uses(expr: &MemberExpr, wanted: &impl Fn(AttributeKey) -> bool) -> bool {
    use FieldPredicate::*;
    match expr {
        MemberExpr::Leaf(
            Eq { field, .. }
            | Contains { field, .. }
            | NoneInCollection { field, .. }
            | Matches { field, .. }
            | GteI64 { field, .. }
            | LteI64 { field, .. }
            | IsUnknown { field }
            | IsNotApplicable { field }
            | HasConflict { field },
        ) => wanted(*field),
        MemberExpr::And(all) | MemberExpr::Or(all) => all.iter().any(|e| uses(e, wanted)),
        MemberExpr::Not(inner) => uses(inner, wanted),
    }
}

fn is_name(field: AttributeKey) -> bool {
    matches!(field, AttributeKey::Subject | AttributeKey::Filename)
}

/// Whether files can be grouped by this in the index.
fn can_group(key: Grouping) -> bool {
    match key {
        Grouping::Attribute(field) => !field.is_media() && !field.is_numeric() && !is_name(field),
        Grouping::Resolution | Grouping::Duration => false,
        _ => true,
    }
}

fn needs(key: Grouping) -> Columns {
    match key {
        Grouping::SubjectPattern | Grouping::SubjectStart | Grouping::FilePattern => {
            Columns::PATTERNS
        }
        Grouping::SetNumber => Columns::SET_NUMBER,
        _ => Columns::FIRST,
    }
}

fn all<T: rusqlite::types::FromSql, C: FromIterator<T>>(
    db: &Connection,
    sql: &str,
    args: impl IntoIterator<Item = i64>,
) -> Result<C, ContractError> {
    db.prepare_cached(sql)
        .and_then(|mut q| q.query_map(params_from_iter(args), |r| r.get(0))?.collect())
        .map_err(persistence)
}

fn pairs<A, B, C>(db: &Connection, sql: &str) -> Result<C, ContractError>
where
    A: rusqlite::types::FromSql,
    B: rusqlite::types::FromSql,
    C: FromIterator<(A, B)>,
{
    db.prepare_cached(sql)
        .and_then(|mut q| q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
        .map_err(persistence)
}

/// The targets of enabled hide and block rules, less those that the user excepted.
fn denied(kind: &str) -> String {
    format!(
        "SELECT d.target_id FROM policy_rules d
         WHERE d.enabled=1 AND d.axis IN ('hide','block') AND d.target_kind='{kind}'
           AND d.target_id IS NOT NULL AND NOT EXISTS (SELECT 1 FROM policy_rule_exceptions ex
             WHERE ex.rule_id=d.rule_id AND ex.target_kind='{kind}' AND ex.target_id=d.target_id)"
    )
}

impl Plan {
    /// `None` if the index does not have everything that the population depends on.
    fn new(db: &Connection, spec: &PopulationSpec) -> Result<Option<Self>, ContractError> {
        let mut patterns = 0;
        if spec.mode == PopulationMode::CategoryDelete
            || matches!(spec.scope, QueryScope::Set(_))
            || !spec.path.iter().all(|(key, ..)| can_group(*key))
            || !(spec.selector.iter()).all(|expr| can_test(expr, &mut patterns))
        {
            return Ok(None);
        }
        // Hidden observations change what newsgroups a file is in.
        let observations: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM policy_rules WHERE enabled=1
                 AND axis IN ('hide','block') AND target_kind='source_observation')",
                [],
                |r| r.get(0),
            )
            .map_err(persistence)?;
        if observations {
            return Ok(None);
        }
        let mut rules = Vec::new();
        for (id, body) in &spec.rules {
            let test = crate::policies::parse_predicate_rule(body)?;
            if !can_test(&test, &mut 0) {
                return Ok(None);
            }
            let except = all(
                db,
                "SELECT target_id FROM policy_rule_exceptions
                 WHERE rule_id=?1 AND target_kind='logical_file'",
                [*id],
            )?;
            rules.push(Rule { test, except });
        }
        let found = match &spec.search_phrase {
            Some(phrase) => match crate::catalog::browse::found_files(db, phrase)? {
                Some(found) => Some(found),
                None => return Ok(None),
            },
            None => None,
        };
        // Blocks without any file of the wanted senders need not be read.
        let found = match (found, spec.few(db)?) {
            (found, None) => found,
            (found, Some(mut few)) => {
                few.sort_unstable();
                Some(match found {
                    Some(found) => common(few, &found),
                    None => few,
                })
            }
        };
        let scope = match &spec.scope {
            QueryScope::FollowedGroups => {
                all(db, "SELECT group_id FROM newsgroups WHERE followed=1", [])?
            }
            QueryScope::Group(id) => all(
                db,
                "SELECT group_id FROM newsgroups WHERE group_id=?1",
                [id.get()],
            )?,
            QueryScope::VirtualGroups(ids) => {
                let mut scope = HashSet::new();
                for id in ids {
                    let one = "SELECT group_id FROM newsgroups WHERE group_id=?1";
                    scope.extend(all::<i64, Vec<_>>(db, one, [id.get()])?);
                }
                scope
            }
            QueryScope::Set(_) => return Ok(None),
        };
        let hidden: Vec<i64> = {
            let sql = format!("{} ORDER BY 1", denied("logical_file"));
            all(db, &sql, [])?
        };
        let aliases = Arc::new(crate::catalog::aliases::AliasMap::load(db)?);
        let hidden_members = pairs(
            db,
            &format!(
                "SELECT file_id,set_id FROM set_members WHERE membership_id IN ({})",
                denied("membership")
            ),
        )?;
        let (date, size) = selector_bounds(spec.selector.as_ref());
        Ok(Some(Self {
            kinds: match spec.content_type {
                Some(ty) => KINDS
                    .iter()
                    .position(|kind| *kind == ty)
                    .into_iter()
                    .collect(),
                None => (0..KINDS.len()).collect(),
            },
            scope,
            names: pairs(db, "SELECT group_id,group_name FROM newsgroups")?,
            newsgroups: Newsgroups::of(&spec.scope, spec.selector.as_ref(), &spec.path).read(db)?,
            complete_only: spec.hide_known_incomplete,
            max_crosspost_groups: spec.max_crosspost_groups.map(|n| n as usize),
            found,
            hidden,
            hidden_sets: all(db, &denied("real_set"), [])?,
            hidden_members,
            rules,
            selector: spec.selector.clone(),
            date,
            size,
            path: spec.path.clone(),
            aliases,
            tagged: spec.mode != PopulationMode::QueryV1,
            now: spec.now,
            offset: spec.offset,
        }))
    }
}

/// The titles of these sets, or of all, as groups show them.
fn titles(db: &Connection, sets: Option<&[i64]>) -> Result<HashMap<i64, String>, ContractError> {
    const TITLE: &str = "SELECT set_id,coalesce(title,'Set '||set_id) FROM sets";
    let Some(sets) = sets.filter(|sets| sets.len() <= MANY_TITLES) else {
        return pairs(db, TITLE);
    };
    let read = || -> rusqlite::Result<HashMap<i64, String>> {
        let mut query = db.prepare_cached(&format!("{TITLE} WHERE set_id=?1"))?;
        let mut found = HashMap::new();
        for set in sets {
            let mut rows = query.query([set])?;
            if let Some(row) = rows.next()? {
                found.insert(row.get(0)?, row.get(1)?);
            }
        }
        Ok(found)
    };
    read().map_err(persistence)
}

impl PopulationSpec {
    /// The population in the index, if it can be found there. `patient` is for work that nobody
    /// waits for with an open page. It waits until the background work has stored enough.
    pub(in crate::catalog) fn indexed<'a>(
        &self,
        db: &'a Connection,
        index: &'a FileIndex,
        patient: bool,
    ) -> Result<Option<IndexedList<'a>>, ContractError> {
        let mut waiting = None;
        loop {
            let Some(plan) = Plan::new(db, self)? else {
                return Ok(None);
            };
            let blocks = Blocks::read(db)?;
            let ready = blocks.unstored() <= MOST_UNSTORED;
            index.ready.store(ready, Ordering::Relaxed);
            if ready {
                return Ok(Some(IndexedList {
                    index,
                    db,
                    blocks,
                    plan,
                    tags: OnceCell::new(),
                }));
            }
            // The tables answer for a few files sooner than the whole index is made.
            let small = || Ok(ScopeSize::of(db, self)?.is_none_or(|size| size.files <= SMALL));
            if !patient || db.is_autocommit() || small()? {
                return Ok(None);
            }
            let (_, preparing, since) = waiting
                .get_or_insert_with(|| (Waiting::new(index), list_jobs::prepare(), Instant::now()));
            preparing.reached(blocks.percent_ready());
            // It begins as soon as someone waits, unless something is wrong.
            if !index.is_at_work() && since.elapsed() > AT_WORK {
                return Ok(None);
            }
            check_wanted(db)?;
            // A read that stays open keeps the log of the catalog from being cleared.
            db.execute_batch("COMMIT").map_err(persistence)?;
            std::thread::sleep(LOOK_AGAIN);
            db.execute_batch("BEGIN").map_err(persistence)?;
        }
    }
}

/// Fails when nobody wants the list any more. The connection looks for that only while it runs
/// a query that takes some steps, and lists from memory need none.
fn check_wanted(db: &Connection) -> Result<(), ContractError> {
    db.prepare_cached(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<1000)
         SELECT count(*) FROM n",
    )
    .and_then(|mut q| q.query_row([], |_| Ok(())))
    .map_err(persistence)
}

/// While this exists, the background work on the index does not pause.
pub(in crate::catalog) struct Waiting<'a>(&'a FileIndex);

impl<'a> Waiting<'a> {
    fn new(index: &'a FileIndex) -> Self {
        index.waiting.fetch_add(1, Ordering::Relaxed);
        Self(index)
    }
}

impl FileIndex {
    /// Has the background work go on without pauses, for as long as this is kept.
    pub(in crate::catalog) fn hurry(&self) -> Waiting<'_> {
        Waiting::new(self)
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.waiting.fetch_sub(1, Ordering::Relaxed);
    }
}

impl IndexedList<'_> {
    /// Calls `each` with the files of the population, block by block in the order of their IDs.
    fn views(
        &self,
        columns: Columns,
        mut each: impl FnMut(&View<'_>) -> Result<(), ContractError>,
    ) -> Result<(), ContractError> {
        let columns =
            (self.plan.path.iter()).fold(columns, |columns, (key, ..)| columns.with(needs(*key)));
        for block in 0..self.blocks.all.len() as i64 {
            if block % CHECK_EVERY == 0 {
                check_wanted(self.db)?;
            }
            let block_slice = self
                .plan
                .found
                .as_deref()
                .map(|found| slice_of(found, block));
            if block_slice.is_some_and(<[i64]>::is_empty) {
                continue;
            }
            // L3: Clean-block zone-map pruning skips impossible blocks before decoding FIRST.
            if let Some(Some(meta)) = self.blocks.metas.get(block as usize)
                && meta.can_skip(
                    &self.blocks.all[block as usize],
                    &self.plan.kinds,
                    &self.plan.scope,
                    self.plan.date,
                    self.plan.size,
                )
            {
                self.index
                    .telemetry
                    .blocks_skipped_zone_map
                    .fetch_add(1, Ordering::Relaxed);
                continue;
            }
            self.index
                .telemetry
                .blocks_loaded
                .fetch_add(1, Ordering::Relaxed);
            for &kind in &self.plan.kinds {
                let columns = match stores_names(kind) {
                    true => columns,
                    false => columns
                        .without(Columns::PATTERNS)
                        .without(Columns::SET_NUMBER),
                };
                // L3: Dictionary-first impossibility rejection on FIRST-resident path filters
                // avoids loading optional PATTERNS / SET_NUMBER / POSTED blobs when zero codes match.
                let needs_optional = columns != Columns::FIRST;
                let has_first_filter = self.plan.path.iter().any(|(key, val, _)| {
                    val.is_some()
                        && matches!(
                            key,
                            Grouping::Attribute(AttributeKey::Sender)
                                | Grouping::Attribute(AttributeKey::Extension)
                                | Grouping::Attribute(AttributeKey::GroupName)
                        )
                });
                if needs_optional && has_first_filter {
                    let Some(base) =
                        self.index
                            .part(self.db, &self.blocks, block, kind, Columns::FIRST)?
                    else {
                        continue;
                    };
                    if self.dict_rejects_path(&base) {
                        self.index
                            .telemetry
                            .blocks_skipped_dict
                            .fetch_add(1, Ordering::Relaxed);
                        continue;
                    }
                }
                let part = self
                    .index
                    .part(self.db, &self.blocks, block, kind, columns)?;
                let Some(part) = part else { continue };
                // B1: Build candidate-driven initial View directly using density-adaptive
                // binary/galloping search or monotonic merge on strictly ascending packed IDs.
                let initial_at = match block_slice {
                    Some(cands) => super::mask::intersect_sorted_candidates(
                        block * BLOCK,
                        part.len(),
                        |i| part.id(i),
                        cands,
                    ),
                    None => (0..part.len() as u32).collect(),
                };
                if initial_at.is_empty() {
                    continue;
                }
                let view = self.select(View {
                    at: initial_at,
                    part: &part,
                    block,
                    kind,
                })?;
                if !view.at.is_empty() {
                    list_jobs::read(view.at.len() as u64);
                    each(&view)?;
                }
            }
        }
        list_jobs::arrange();
        Ok(())
    }

    /// Returns true when the block's `FIRST` dictionary proves NO row can satisfy
    /// a non-null `Sender`, `Extension`, or `GroupName` path filter (respecting aliases).
    fn dict_rejects_path(&self, part: &Part) -> bool {
        let plan = &self.plan;
        for (key, value, _) in &plan.path {
            let Some(val) = value.as_deref() else {
                continue;
            };
            match key {
                Grouping::Attribute(AttributeKey::Sender) => {
                    let alias_key = key
                        .alias_key()
                        .filter(|ak| plan.aliases.has_aliases_for(ak));
                    let base = crate::catalog::senders::key(val);
                    let wanted = match alias_key {
                        Some(ak) => plan.aliases.canonical(ak, &base),
                        None => base.as_str(),
                    };
                    let any = part.sender_keys().iter().any(|k| match alias_key {
                        Some(ak) => plan.aliases.canonical(ak, k) == wanted,
                        None => k == wanted,
                    });
                    if !any {
                        return true;
                    }
                }
                Grouping::Attribute(AttributeKey::Extension) => {
                    let alias_key = key
                        .alias_key()
                        .filter(|ak| plan.aliases.has_aliases_for(ak));
                    let wanted = match alias_key {
                        Some(ak) => plan.aliases.canonical(ak, val),
                        None => val,
                    };
                    let any = (0..part.extension.count()).any(|i| {
                        let raw = part.extension.text(i);
                        match alias_key {
                            Some(ak) => plan.aliases.canonical(ak, raw) == wanted,
                            None => raw == wanted,
                        }
                    });
                    if !any {
                        return true;
                    }
                }
                Grouping::Attribute(AttributeKey::GroupName) => {
                    let alias_key = key
                        .alias_key()
                        .filter(|ak| plan.aliases.has_aliases_for(ak));
                    let wanted = match alias_key {
                        Some(ak) => plan.aliases.canonical(ak, val),
                        None => val,
                    };
                    let any = part.groups.all.iter().any(|list| {
                        list.iter().any(|gid| {
                            plan.names.get(gid).is_some_and(|name| match alias_key {
                                Some(ak) => plan.aliases.canonical(ak, name) == wanted,
                                None => name == wanted,
                            })
                        })
                    });
                    if !any {
                        return true;
                    }
                }
                _ => {}
            }
        }
        false
    }

    /// Leaves the files that belong to the population.
    fn select<'v>(&self, mut view: View<'v>) -> Result<View<'v>, ContractError> {
        let (plan, part) = (&self.plan, view.part);
        let inside: Vec<bool> = (part.groups.all.iter())
            .map(|groups| {
                plan.max_crosspost_groups
                    .is_none_or(|limit| groups.len() <= limit)
                    && groups.iter().any(|group| plan.scope.contains(group))
            })
            .collect();
        view.at.retain(|&at| inside[part.groups.place(at as usize)]);
        if plan.complete_only {
            let known = |at: &u32| part.completeness.get(*at as usize) != Some("known_incomplete");
            view.at.retain(known);
        }
        let first = view.block * BLOCK;
        // `plan.found` was already intersected directly in `views()` via adaptive candidate search.
        let hidden = slice_of(&plan.hidden, view.block);
        if !hidden.is_empty() {
            let listed = |at: &u32| hidden.binary_search(&(first + part.id(*at as usize)));
            view.at.retain(|at| listed(at).is_err());
        }
        for (key, value, set) in &plan.path {
            if view.at.is_empty() {
                return Ok(view);
            }
            let alias_key = key
                .alias_key()
                .filter(|ak| plan.aliases.has_aliases_for(ak));
            let coded = self.coded(&view, *key)?;
            let fits: Vec<bool> = match &coded.values {
                Values::Texts(texts) if *key == Grouping::Attribute(AttributeKey::Sender) => {
                    let wanted_canon = value.as_deref().map(|v| {
                        let base = crate::catalog::senders::key(v);
                        match alias_key {
                            Some(ak) => plan.aliases.canonical(ak, &base).to_owned(),
                            None => base,
                        }
                    });
                    // Reuse lazily cached canonical sender keys on the immutable Part.
                    let cached_keys = view.part.sender_keys();
                    (0..texts.count())
                        .map(|i| {
                            let base = cached_keys[i].as_str();
                            let canon = match alias_key {
                                Some(ak) => plan.aliases.canonical(ak, base),
                                None => base,
                            };
                            Some(canon) == wanted_canon.as_deref()
                        })
                        .collect()
                }
                Values::Texts(texts) => {
                    let wanted_canon = value.as_deref().map(|v| match alias_key {
                        Some(ak) => plan.aliases.canonical(ak, v),
                        None => v,
                    });
                    (0..texts.count())
                        .map(|place| {
                            let raw = texts.text(place);
                            let canon = match alias_key {
                                Some(ak) => plan.aliases.canonical(ak, raw),
                                None => raw,
                            };
                            Some(canon) == wanted_canon
                        })
                        .collect()
                }
                Values::Own(values) => {
                    let wanted_canon = value.as_deref().map(|v| match alias_key {
                        Some(ak) => plan.aliases.canonical(ak, v),
                        None => v,
                    });
                    (values.iter())
                        .map(|own| {
                            let canon = match alias_key {
                                Some(ak) => plan.aliases.canonical(ak, own),
                                None => &**own,
                            };
                            Some(canon) == wanted_canon
                        })
                        .collect()
                }
                Values::Lists(lists) => {
                    let wanted_canon = value.as_deref().map(|v| match alias_key {
                        Some(ak) => plan.aliases.canonical(ak, v),
                        None => v,
                    });
                    (lists.iter())
                        .map(|list| {
                            wanted_canon.is_some_and(|wanted| {
                                list.iter().any(|item| match alias_key {
                                    Some(ak) => plan.aliases.canonical(ak, item) == wanted,
                                    None => item == wanted,
                                })
                            })
                        })
                        .collect()
                }
                Values::Sets(sets) => (sets.iter())
                    .map(|sets| set.is_some_and(|set| sets.contains(&set.get())))
                    .collect(),
            };
            let nobody = match coded.values {
                Values::Sets(_) => set.is_none(),
                _ => value.is_none(),
            };
            let mut codes = coded.codes.iter();
            view.at.retain(|_| match codes.next() {
                Some(&NOBODY) | None => nobody,
                Some(&code) => fits[code as usize],
            });
        }
        if let Some(selector) = &plan.selector {
            let mut results = self.test(&view, selector, plan.tagged)?.into_iter();
            view.at.retain(|_| results.next() == Some(YES));
        }
        for rule in &plan.rules {
            if view.at.is_empty() {
                return Ok(view);
            }
            let mut results = self.test(&view, &rule.test, true)?.into_iter();
            let mut gone = Vec::new();
            for &at in &view.at {
                gone.push(results.next() == Some(YES) && !rule.except.contains(&view.file(at)));
            }
            let mut gone = gone.into_iter();
            view.at.retain(|_| gone.next() == Some(false));
        }
        Ok(view)
    }

    /// What a condition gives for each file of the view.
    fn test(
        &self,
        view: &View<'_>,
        expr: &MemberExpr,
        tagged: bool,
    ) -> Result<Vec<u8>, ContractError> {
        let (all, start, and) = match expr {
            MemberExpr::Leaf(leaf) => return self.test_leaf(view, leaf, tagged),
            MemberExpr::Not(inner) => {
                let mut results = self.test(view, inner, tagged)?;
                results
                    .iter_mut()
                    .for_each(|result| *result = YES - *result);
                return Ok(results);
            }
            MemberExpr::And(all) => (all, YES, true),
            MemberExpr::Or(any) => (any, NO, false),
        };
        let mut results = vec![start; view.at.len()];
        // Names take longest, and the other conditions often settle it.
        for names in [false, true] {
            for expr in all.iter().filter(|expr| uses(expr, &is_name) == names) {
                if results.iter().all(|&result| result == YES - start) {
                    return Ok(results);
                }
                for (result, one) in results.iter_mut().zip(self.test(view, expr, tagged)?) {
                    *result = if and {
                        one.min(*result)
                    } else {
                        one.max(*result)
                    };
                }
            }
        }
        Ok(results)
    }

    fn test_leaf(
        &self,
        view: &View<'_>,
        leaf: &FieldPredicate,
        tagged: bool,
    ) -> Result<Vec<u8>, ContractError> {
        use FieldPredicate::*;
        let yes = |yes: bool| if yes { YES } else { NO };
        let same = |result: u8| Ok(vec![result; view.at.len()]);
        let numbers = |field: AttributeKey, test: &dyn Fn(i64) -> bool| {
            let column = match field {
                AttributeKey::PostDateUtc => &view.part.date,
                AttributeKey::SizeBytes => &view.part.bytes,
                // It has no order.
                _ => return vec![UNKNOWN; view.at.len()],
            };
            (view.at.iter())
                .map(|&at| column.get(at as usize).map_or(UNKNOWN, |n| yes(test(n))))
                .collect()
        };
        match leaf {
            GteI64 { field, value } => Ok(numbers(*field, &|n| n >= *value)),
            LteI64 { field, value } => Ok(numbers(*field, &|n| n <= *value)),
            // query::expr binds Eq as TEXT against an affinity-free CASE expression.
            // A known integer never equals TEXT in SQLite, and NULL stays UNKNOWN.
            Eq { field, .. } if field.is_numeric() => Ok(numbers(*field, &|_| false)),
            // Only what is read from media can be either of these.
            IsNotApplicable { .. } | HasConflict { .. } => same(NO),
            IsUnknown { field } if field.is_numeric() => {
                let known = numbers(*field, &|_| true);
                Ok(known
                    .into_iter()
                    .map(|known| yes(known == UNKNOWN))
                    .collect())
            }
            IsUnknown { field } => {
                let any = NameTest::Equals(String::new());
                let known = self.test_text(view, *field, &any, tagged)?;
                Ok(known
                    .into_iter()
                    .map(|known| yes(known == UNKNOWN))
                    .collect())
            }
            Eq { field, value } => {
                self.test_text(view, *field, &NameTest::Equals(value.clone()), tagged)
            }
            Contains { field, value } => {
                self.test_text(view, *field, &NameTest::Contains(value.clone()), tagged)
            }
            Matches { field, value } => {
                self.test_text(view, *field, &NameTest::Matches(value.clone()), tagged)
            }
            NoneInCollection { field, value } => {
                let test = NameTest::Equals(value.clone());
                let mut results = self.test_text(view, *field, &test, tagged)?;
                results
                    .iter_mut()
                    .for_each(|result| *result = YES - *result);
                Ok(results)
            }
        }
    }

    fn test_text(
        &self,
        view: &View<'_>,
        field: AttributeKey,
        test: &NameTest,
        tagged: bool,
    ) -> Result<Vec<u8>, ContractError> {
        if is_name(field) {
            let subject = field == AttributeKey::Subject;
            let found = match view.part.tested(subject, test) {
                Some(found) => found,
                // Reading the names of a few files is less than reading those of all.
                None if !stores_names(view.kind) && view.at.len() < view.part.len() / 8 => {
                    let names = read_names(self.db, &self.ids(view))?;
                    let found = names.tested(subject, test)?;
                    return Ok((0..view.at.len()).map(|row| found.get(row)).collect());
                }
                None => {
                    let names = self.names(view)?;
                    view.part.test(&names, subject, test)?
                }
            };
            return Ok(view.at.iter().map(|&at| found.get(at as usize)).collect());
        }
        if field == AttributeKey::SetTag && !tagged {
            return Ok(vec![UNKNOWN; view.at.len()]);
        }
        let pattern = match test {
            NameTest::Matches(text) => Some(Pattern::parse(text)?),
            _ => None,
        };
        let sender = match test {
            NameTest::Equals(value) if field == AttributeKey::Sender => {
                Some(crate::catalog::senders::key(value))
            }
            _ => None,
        };
        let fits = |text: &str| match (test, &pattern) {
            (NameTest::Equals(value), _) => match &sender {
                Some(key) => crate::catalog::senders::key(text) == *key,
                None => text == value,
            },
            (NameTest::Contains(value), _) => text.contains(value.as_str()),
            (_, Some(pattern)) => pattern.matches(text),
            _ => false,
        };
        let coded = self.coded_as(view, Grouping::Attribute(field), true)?;
        // Each value is looked at when the first file has it, because most of them can belong to
        // files that are not in the list.
        const OPEN: u8 = 9;
        let mut known = vec![OPEN; coded.count()];
        Ok((coded.codes.iter())
            .map(|&code| {
                if code == NOBODY {
                    return UNKNOWN;
                }
                let place = code as usize;
                if known[place] == OPEN {
                    known[place] = if match &coded.values {
                        Values::Texts(texts) => fits(texts.text(place)),
                        Values::Own(values) => fits(&values[place]),
                        Values::Lists(lists) => lists[place].iter().any(|text| fits(text)),
                        Values::Sets(_) => false,
                    } {
                        YES
                    } else {
                        NO
                    };
                }
                known[place]
            })
            .collect())
    }

    fn tags(&self) -> Result<&HashMap<i64, String>, ContractError> {
        if let Some(tags) = self.tags.get() {
            return Ok(tags);
        }
        let sql = "SELECT set_id,set_tag FROM sets WHERE set_tag IS NOT NULL";
        let read = pairs(self.db, sql)?;
        Ok(self.tags.get_or_init(|| read))
    }

    fn ids(&self, view: &View<'_>) -> Vec<i64> {
        view.at.iter().map(|&at| view.file(at)).collect()
    }

    /// Derive only the selected rows. Reuse stored names for dense views.
    fn patterns_of<'v>(
        &self,
        view: &View<'v>,
        pattern: super::part::NamePattern,
    ) -> Result<Coded<'v>, ContractError> {
        let found = if stores_names(view.kind) && view.at.len() >= view.part.len() / 8 {
            self.names(view)?
                .pattern(pattern, view.at.iter().map(|&at| at as usize))
        } else {
            read_names(self.db, &self.ids(view))?.pattern(pattern, 0..view.at.len())
        };
        Ok(Coded {
            codes: (0..view.at.len())
                .map(|row| found.place(row).map_or(NOBODY, |place| place as u32))
                .collect(),
            values: Values::Own(
                (0..found.count())
                    .map(|place| Cow::Owned(found.text(place).to_owned()))
                    .collect(),
            ),
        })
    }

    fn names(&self, view: &View<'_>) -> Result<Names, ContractError> {
        (self.index).names(self.db, &self.blocks, view.block, view.kind, view.part)
    }

    fn coded<'v>(&self, view: &View<'v>, key: Grouping) -> Result<Coded<'v>, ContractError> {
        self.coded_as(view, key, self.plan.tagged)
    }

    /// The group of each file of the view.
    fn coded_as<'v>(
        &self,
        view: &View<'v>,
        key: Grouping,
        tagged: bool,
    ) -> Result<Coded<'v>, ContractError> {
        let part = view.part;
        let places = |texts: &'v super::columns::Texts| Coded {
            codes: (view.at.iter())
                .map(|&at| {
                    texts
                        .place(at as usize)
                        .map_or(NOBODY, |place| place as u32)
                })
                .collect(),
            values: Values::Texts(texts),
        };
        // The tables say "unknown" where lists have no value.
        let known = |texts: &'v super::columns::Texts| {
            let mut coded = places(texts);
            if let Some(unknown) = (0..texts.count()).find(|&p| texts.text(p) == "unknown") {
                let gone = |code: &mut u32| {
                    *code = if *code == unknown as u32 {
                        NOBODY
                    } else {
                        *code
                    }
                };
                coded.codes.iter_mut().for_each(gone);
            }
            coded
        };
        let patterns = |which: usize| {
            (part.patterns_col())
                .map(|patterns| Ok(places(&patterns[which])))
                .unwrap_or_else(|| self.patterns_of(view, super::part::FUNCTIONS[which]))
        };
        Ok(match key {
            Grouping::Attribute(AttributeKey::ContentType) => Coded {
                codes: vec![0; view.at.len()],
                values: Values::Own(vec![
                    crate::catalog::content_type_name(KINDS[view.kind]).into(),
                ]),
            },
            Grouping::Attribute(AttributeKey::Sender) => places(&part.sender),
            Grouping::Attribute(AttributeKey::Extension) => places(&part.extension),
            Grouping::Attribute(AttributeKey::Completeness) => known(&part.completeness),
            Grouping::Attribute(AttributeKey::Availability) => known(&part.availability),
            Grouping::SubjectPattern => patterns(0)?,
            Grouping::SubjectStart => patterns(1)?,
            Grouping::FilePattern => patterns(2)?,
            // L2: Use persisted SET_NUMBER=16 column when present; fall back safely on tail/corrupt blocks.
            Grouping::SetNumber => (part.set_number_col())
                .map(|sn| Ok(places(sn)))
                .unwrap_or_else(|| self.patterns_of(view, crate::grouping::set_number))?,
            Grouping::Attribute(AttributeKey::GroupName) => {
                let lists: Vec<Vec<String>> = (part.groups.all.iter())
                    .map(|groups| {
                        let names = &self.plan.names;
                        groups
                            .iter()
                            .filter_map(|group| names.get(group).cloned())
                            .collect()
                    })
                    .collect();
                let codes = (view.at.iter())
                    .map(|&at| part.groups.place(at as usize))
                    .map(|place| {
                        if lists[place].is_empty() {
                            NOBODY
                        } else {
                            place as u32
                        }
                    })
                    .collect();
                Coded {
                    codes,
                    values: Values::Lists(lists),
                }
            }
            Grouping::ReleaseSet => self.sets(view),
            Grouping::SetStatus => {
                let mut coded = self.sets(view);
                let status = |code: &mut u32| *code = u32::from(*code == NOBODY);
                coded.codes.iter_mut().for_each(status);
                coded.values = Values::Own(vec!["in_set".into(), "ungrouped".into()]);
                coded
            }
            Grouping::Attribute(AttributeKey::SetTag) => {
                let sets = self.sets(view);
                let Values::Sets(each) = &sets.values else {
                    return Ok(sets);
                };
                let all = self.tags()?;
                let lists: Vec<Vec<String>> = (each.iter())
                    .map(|sets| {
                        let mut tags: Vec<String> = sets
                            .iter()
                            .filter_map(|set| all.get(set).cloned())
                            .collect();
                        tags.sort();
                        tags.dedup();
                        tags
                    })
                    .collect();
                let codes = (sets.codes.iter())
                    .map(|&code| match lists.get(code as usize) {
                        Some(tags) if tagged && !tags.is_empty() => code,
                        _ => NOBODY,
                    })
                    .collect();
                Coded {
                    codes,
                    values: Values::Lists(lists),
                }
            }
            Grouping::Day | Grouping::Month => {
                let (offset, month) = (self.plan.offset, key == Grouping::Month);
                let mut days: HashMap<i128, u32> = HashMap::new();
                let mut values: Vec<Cow<'v, str>> = Vec::new();
                let codes = (view.at.iter())
                    .map(|&at| {
                        let Some(date) = part.date.get(at as usize) else {
                            return NOBODY;
                        };
                        let day = (i128::from(date) + i128::from(offset)).div_euclid(86_400);
                        *days.entry(day).or_insert_with(|| {
                            let value = calendar_key(date, offset, month);
                            let place = values.iter().position(|other| *other == value);
                            place.unwrap_or_else(|| {
                                values.push(value.into());
                                values.len() - 1
                            }) as u32
                        })
                    })
                    .collect();
                Coded {
                    codes,
                    values: Values::Own(values),
                }
            }
            Grouping::Age | Grouping::Size => {
                let column = if key == Grouping::Age {
                    &part.date
                } else {
                    &part.bytes
                };
                let ranges = key.ranges(self.plan.now);
                let fits = |n: i64, (from, until): (Option<i64>, Option<i64>)| {
                    from.is_none_or(|from| n >= from) && until.is_none_or(|until| n <= until)
                };
                let codes = (view.at.iter())
                    .map(|&at| {
                        (column.get(at as usize))
                            .and_then(|n| ranges.iter().position(|range| fits(n, range.1)))
                            .map_or(NOBODY, |place| place as u32)
                    })
                    .collect();
                Coded {
                    codes,
                    values: Values::Own(ranges.iter().map(|range| range.0.into()).collect()),
                }
            }
            Grouping::Attribute(_) | Grouping::Resolution | Grouping::Duration => {
                return Err(persistence("the index can't group by this"));
            }
        })
    }

    /// The sets of each file that the user may see.
    fn sets<'v>(&self, view: &View<'v>) -> Coded<'v> {
        let (part, plan) = (view.part, &self.plan);
        let mut lists: Vec<Vec<i64>> = (part.sets.all.iter())
            .map(|sets| {
                let shown = |set: &&i64| !plan.hidden_sets.contains(set);
                sets.iter().filter(shown).copied().collect()
            })
            .collect();
        let codes = (view.at.iter())
            .map(|&at| {
                let place = part.sets.place(at as usize);
                let hidden = |set: &i64| plan.hidden_members.contains(&(view.file(at), *set));
                let place = if !plan.hidden_members.is_empty() && lists[place].iter().any(hidden) {
                    // This file has a list of its own.
                    let left = lists[place]
                        .iter()
                        .filter(|set| !hidden(set))
                        .copied()
                        .collect();
                    lists.push(left);
                    lists.len() - 1
                } else {
                    place
                };
                if lists[place].is_empty() {
                    NOBODY
                } else {
                    place as u32
                }
            })
            .collect();
        Coded {
            codes,
            values: Values::Sets(lists),
        }
    }

    /// The size of a file itself, or else by its posts.
    fn size(
        &self,
        view: &View<'_>,
        at: u32,
        sizer: &mut Sizer<'_>,
    ) -> Result<(Option<i64>, Option<i64>), ContractError> {
        let bytes = view.part.bytes.get(at as usize);
        if bytes.is_some() {
            return Ok((bytes, None));
        }
        let posted = view
            .part
            .posted_col()
            .and_then(|posted| posted.get(at as usize));
        if let Some(posted) = posted {
            return Ok((None, (posted >= 0).then_some(posted)));
        }
        let sign = &self.blocks.all[view.block as usize];
        let coming =
            sign.is_near() && !Columns(sign.stored).has(Columns::POSTED) && self.index.is_at_work();
        if coming && !sizer.has_time() {
            // The background work is on it, and is much faster than one file after the other.
            sizer.wait_for(self.index.sized.load(Ordering::Relaxed));
            return Ok((None, None));
        }
        Ok((None, sizer.size(view.file(at))?))
    }

    /// Counts the files, and puts them into groups by each key. The same as
    /// `Population::tally`.
    pub fn tally(
        &self,
        keys: &[Grouping],
        mut sizer: Option<&mut Sizer<'_>>,
    ) -> Result<Option<Counted>, ContractError> {
        if !keys.iter().all(|&key| can_group(key)) {
            return Ok(None);
        }
        let mut columns = (keys.iter()).fold(Columns::FIRST, |all, &key| all.with(needs(key)));
        if sizer.is_some() {
            columns = columns.with(Columns::POSTED);
        }
        let mut total = 0;
        let mut names = crate::catalog::senders::Names::default();
        let mut found: Vec<Groups> = keys.iter().map(|_| Groups::default()).collect();
        self.views(columns, |view| {
            total += view.at.len() as u64;
            let mut sizes = Vec::with_capacity(view.at.len());
            for &at in &view.at {
                sizes.push(match &mut sizer {
                    Some(sizer) => self.size(view, at, sizer)?,
                    None => (view.part.bytes.get(at as usize), None),
                });
            }
            let date = |row: usize| view.part.date.get(view.at[row] as usize);
            for (&key, found) in keys.iter().zip(&mut found) {
                let alias_key = key
                    .alias_key()
                    .filter(|ak| self.plan.aliases.has_aliases_for(ak));
                let coded = self.coded(view, key)?;
                let newsgroups = key == Grouping::Attribute(AttributeKey::GroupName);
                // The groups of each value in this block, found when the first file has it.
                let mut places: Vec<Option<Vec<u32>>> = vec![None; coded.count()];
                for (row, &code) in coded.codes.iter().enumerate() {
                    let nobody;
                    let groups: &[u32] = if code == NOBODY {
                        nobody = [found.place(None)];
                        &nobody
                    } else {
                        places[code as usize].get_or_insert_with(|| match &coded.values {
                            Values::Texts(texts) => {
                                let raw = texts.text(code as usize);
                                let text = if key == Grouping::Attribute(AttributeKey::Sender) {
                                    let base = names.observe(raw);
                                    match alias_key {
                                        Some(ak) => self.plan.aliases.canonical(ak, base),
                                        None => base,
                                    }
                                } else {
                                    match alias_key {
                                        Some(ak) => self.plan.aliases.canonical(ak, raw),
                                        None => raw,
                                    }
                                };
                                vec![found.place(Some(text))]
                            }
                            Values::Own(values) => {
                                let raw = &values[code as usize];
                                let text = match alias_key {
                                    Some(ak) => self.plan.aliases.canonical(ak, raw),
                                    None => raw,
                                };
                                vec![found.place(Some(text))]
                            }
                            Values::Lists(lists) => {
                                let mut texts = lists[code as usize].clone();
                                if newsgroups {
                                    texts = self.plan.newsgroups.keep(texts);
                                }
                                if let Some(ak) = alias_key {
                                    for t in &mut texts {
                                        let c = self.plan.aliases.canonical(ak, t);
                                        if c != t.as_str() {
                                            *t = c.to_owned();
                                        }
                                    }
                                    texts.sort();
                                    texts.dedup();
                                }
                                if texts.is_empty() {
                                    vec![found.place(None)]
                                } else {
                                    texts.iter().map(|text| found.place(Some(text))).collect()
                                }
                            }
                            Values::Sets(sets) => (sets[code as usize].iter())
                                .map(|&set| found.place_of_set(set))
                                .collect(),
                        })
                    };
                    let (bytes, posted) = sizes[row];
                    for &group in groups {
                        found.add_at(group, bytes, posted, date(row));
                    }
                }
                found.maybe_spill(self.index.scratch.get().cloned())?;
            }
            Ok(())
        })?;
        let mut buckets = Vec::new();
        for (&key, found) in keys.iter().zip(found) {
            let alias_key = key
                .alias_key()
                .filter(|ak| self.plan.aliases.has_aliases_for(ak));
            let mut level = found.buckets(self.db, key, (self.plan.now, self.plan.offset))?;
            if key == Grouping::Attribute(AttributeKey::Sender) {
                for bucket in &mut level {
                    bucket.label = alias_key
                        .and_then(|ak| self.plan.aliases.label(ak, &bucket.label))
                        .map(str::to_owned)
                        .unwrap_or_else(|| names.label(&bucket.label).to_owned());
                }
            } else if let Some(ak) = alias_key {
                for bucket in &mut level {
                    if let Some(label) = self.plan.aliases.label(ak, &bucket.label) {
                        bucket.label = label.to_owned();
                    }
                }
            }
            buckets.push(level);
        }
        Ok(Some((total, buckets)))
    }

    /// All files, in no particular order, unless there are more than `most`.
    pub fn up_to(&self, most: usize) -> Result<Option<Vec<i64>>, ContractError> {
        let mut ids = Vec::new();
        self.views(Columns::FIRST, |view| {
            if ids.len() <= most {
                ids.extend(view.at.iter().map(|&at| view.file(at)));
            }
            Ok(())
        })?;
        Ok((ids.len() <= most).then_some(ids))
    }

    /// Whether [`Self::page`] can sort like this.
    pub fn sorts_by(sort: &[SortKey]) -> bool {
        match sort {
            [] => true,
            [key] => matches!(
                key.field,
                AttributeKey::PostDateUtc | AttributeKey::SizeBytes
            ),
            _ => false,
        }
    }

    /// One page in the order of a number that the index has. `None` for others.
    pub fn page(
        &self,
        sort: &[SortKey],
        after: Option<&Position>,
        skip: u64,
        limit: usize,
    ) -> Result<Option<IdPage>, ContractError> {
        if !Self::sorts_by(sort) {
            return Ok(None);
        }
        let key = sort.first();
        let number = |view: &View<'_>, at: u32| match key.map(|key| key.field) {
            Some(AttributeKey::PostDateUtc) => view.part.date.get(at as usize),
            Some(AttributeKey::SizeBytes) => view.part.bytes.get(at as usize),
            _ => None,
        };
        let (descending, first) = key.map_or((false, false), |key| {
            let descending = key.direction == SortDirection::Desc;
            (descending, key.null_ordering == NullOrdering::UnknownFirst)
        });
        // Smaller means earlier in the list.
        let place = |number: Option<i64>, id: i64| match number {
            Some(n) if descending => (1u8, !n, id),
            Some(n) => (1, n, id),
            None => (if first { 0 } else { 2 }, 0, id),
        };
        let after = match after {
            None => None,
            Some(after) => match after.keys.first() {
                None | Some(Value::Null) => Some(place(None, after.id)),
                Some(Value::Integer(n)) => Some(place(Some(*n), after.id)),
                Some(_) => return Ok(None),
            },
        };
        let Some(most) = usize::try_from(skip)
            .ok()
            .and_then(|skip| skip.checked_add(limit + 1))
        else {
            return Ok(None);
        };
        let mut next: BinaryHeap<(u8, i64, i64)> = BinaryHeap::new();
        self.views(Columns::FIRST, |view| {
            for &at in &view.at {
                let place = place(number(view, at), view.file(at));
                if after.is_some_and(|after| place <= after) {
                    continue;
                }
                if next.len() < most {
                    next.push(place);
                } else if let Some(mut last) = next.peek_mut()
                    && place < *last
                {
                    *last = place;
                }
            }
            Ok(())
        })?;
        let mut page = next.into_sorted_vec();
        page.drain(..page.len().min(skip as usize));
        let more = page.len() > limit;
        page.truncate(limit);
        let last = page
            .last()
            .filter(|_| more)
            .map(|&(known, n, id)| Position {
                keys: key
                    .map(|_| match known {
                        1 => Value::Integer(if descending { !n } else { n }),
                        _ => Value::Null,
                    })
                    .into_iter()
                    .collect(),
                id,
            });
        Ok(Some(IdPage {
            ids: page.into_iter().map(|(_, _, id)| id).collect(),
            next: last,
        }))
    }

    /// Calls `each` with the files and what groups them on up to two levels. Files with several
    /// values on a level have them joined there, and of several sets the oldest one. `false` if
    /// the index can't group by one of the levels.
    pub fn files(
        &self,
        levels: &[Grouping],
        sizer: &mut Sizer<'_>,
        mut each: impl FnMut(IndexedFiles) -> Result<(), ContractError>,
    ) -> Result<bool, ContractError> {
        if levels.len() > 2 || !levels.iter().all(|&key| can_group(key)) {
            return Ok(false);
        }
        let columns = (levels.iter()).fold(Columns::POSTED, |all, &key| all.with(needs(key)));
        let titles = if levels.contains(&Grouping::ReleaseSet) {
            titles(self.db, None)?
        } else {
            HashMap::new()
        };
        self.views(columns, |view| {
            let mut files = Vec::with_capacity(view.at.len());
            for &at in &view.at {
                let (bytes, posted) = self.size(view, at, sizer)?;
                files.push(IndexedFile {
                    id: view.file(at),
                    bytes,
                    posted,
                    date: view.part.date.get(at as usize),
                    groups: [0; 2],
                    ordinal: None,
                });
            }
            let mut values: Vec<Vec<GroupValue>> = Vec::new();
            for (level, &key) in levels.iter().enumerate() {
                let coded = self.coded(view, key)?;
                let mut own: Vec<GroupValue> = match &coded.values {
                    Values::Texts(texts) => (0..texts.count())
                        .map(|place| (Some(texts.text(place).to_owned()), None))
                        .collect(),
                    Values::Own(values) => (values.iter())
                        .map(|value| (Some(value.to_string()), None))
                        .collect(),
                    Values::Lists(lists) => (lists.iter())
                        .map(|list_of| {
                            let mut texts = list_of.clone();
                            if key == Grouping::Attribute(AttributeKey::GroupName) {
                                texts = self.plan.newsgroups.keep(texts);
                            }
                            texts.sort();
                            texts.dedup();
                            ((!texts.is_empty()).then(|| texts.join(", ")), None)
                        })
                        .collect(),
                    Values::Sets(sets) => (sets.iter())
                        .map(|sets| {
                            let set = sets.first().copied();
                            (set.and_then(|set| titles.get(&set).cloned()), set)
                        })
                        .collect(),
                };
                own.push((None, None));
                let nobody = own.len() as u32 - 1;
                for (row, &code) in coded.codes.iter().enumerate() {
                    files[row].groups[level] = if code == NOBODY { nobody } else { code };
                    if let (Values::Sets(sets), true) = (&coded.values, code != NOBODY) {
                        let at = view.at[row] as usize;
                        let set = sets[code as usize].first();
                        files[row].ordinal = if view.part.sets.get(at).first() == set {
                            view.part.ordinal.get(at)
                        } else {
                            // The oldest set is hidden, which is rare.
                            set.map(|&set| self.ordinal(files[row].id, set))
                                .transpose()?
                        };
                    }
                }
                values.push(own);
            }
            each(IndexedFiles {
                files,
                levels: values,
            })
        })?;
        Ok(true)
    }

    fn ordinal(&self, file: i64, set: i64) -> Result<i64, ContractError> {
        self.db
            .prepare_cached("SELECT ordinal FROM set_members WHERE file_id=?1 AND set_id=?2")
            .and_then(|mut q| q.query_row([file, set], |r| r.get(0)))
            .map_err(persistence)
    }
}

/// The part of a sorted list that is in a block.
fn slice_of(files: &[i64], block: i64) -> &[i64] {
    let from = files.partition_point(|&file| file < block * BLOCK);
    let rest = &files[from..];
    &rest[..rest.partition_point(|&file| file < (block + 1) * BLOCK)]
}

/// The groups of a level while the files are counted.
/// Uses fast in-memory maps below the byte budget and spills exact sorted runs
/// to contained scratch storage via [`ExactTally`] above it (never drops singletons).
#[derive(Default)]
struct Groups {
    texts: HashMap<Arc<str>, u32>,
    sets: HashMap<i64, u32>,
    /// The group of the files without a value.
    nobody: Option<u32>,
    names: Vec<(Option<Arc<str>>, Option<i64>)>,
    tallies: Vec<Tally>,
    approx_bytes: usize,
    spilled: Option<ExactTally>,
}

impl Groups {
    fn new_group(&mut self, name: Option<Arc<str>>, set: Option<i64>) -> u32 {
        self.approx_bytes += size_of::<Tally>() + name.as_ref().map_or(0, |n| n.len()) + 64;
        self.names.push((name, set));
        self.tallies.push(Tally::default());
        self.tallies.len() as u32 - 1
    }

    fn add_at(&mut self, group: u32, bytes: Option<i64>, posted: Option<i64>, date: Option<i64>) {
        self.tallies[group as usize].add(bytes, posted, date);
    }

    fn place(&mut self, text: Option<&str>) -> u32 {
        let Some(text) = text else {
            if self.nobody.is_none() {
                self.nobody = Some(self.new_group(None, None));
            }
            return self.nobody.unwrap_or_default();
        };
        if let Some(&place) = self.texts.get(text) {
            return place;
        }
        let name: Arc<str> = text.into();
        let place = self.new_group(Some(name.clone()), None);
        self.texts.insert(name, place);
        place
    }

    fn place_of_set(&mut self, set: i64) -> u32 {
        if let Some(&place) = self.sets.get(&set) {
            return place;
        }
        let place = self.new_group(None, Some(set));
        self.sets.insert(set, place);
        place
    }

    /// Flushes in-memory tallies to [`ExactTally`] sorted runs when the memory budget
    /// is exceeded. Preserves every singleton key exactly across spill boundaries.
    fn maybe_spill(
        &mut self,
        scratch: Option<Arc<crate::catalog::resources::ScratchSpace>>,
    ) -> Result<(), ContractError> {
        let limit = DEFAULT_TALLY_MEMORY_BYTES;
        if self.approx_bytes < limit && self.spilled.is_none() {
            return Ok(());
        }
        if scratch.is_none() && self.spilled.is_none() {
            return Ok(());
        }
        let exact = self
            .spilled
            .get_or_insert_with(|| ExactTally::new(limit, scratch));
        let old_names = std::mem::take(&mut self.names);
        let old_tallies = std::mem::take(&mut self.tallies);
        self.texts.clear();
        self.sets.clear();
        self.nobody = None;
        self.approx_bytes = 0;
        for ((name, set), tally) in old_names.into_iter().zip(old_tallies) {
            let key = match (set, name) {
                (Some(id), _) => TallyKey::Set(id),
                (None, Some(text)) => TallyKey::Text(text.to_string()),
                (None, None) => TallyKey::Null,
            };
            exact.merge_entry(
                key,
                ExactEntry {
                    files: tally.files,
                    bytes: tally.bytes_known(),
                    estimated: tally.bytes_estimated(),
                    unknown_sizes: tally.unknown_count(),
                    latest: tally.latest_date(),
                    label: None,
                },
            )?;
        }
        Ok(())
    }

    fn buckets(
        mut self,
        db: &Connection,
        key: Grouping,
        clock: (i64, i32),
    ) -> Result<Vec<Bucket>, ContractError> {
        drop(self.texts);
        if let Some(exact) = self.spilled.take() {
            let mut entries: Vec<(Option<String>, Option<i64>, Tally)> = Vec::new();
            let mut sets: Vec<i64> = Vec::new();
            exact.finish_each(|tk, entry| {
                let tally = Tally::from_parts(
                    entry.files,
                    entry.bytes,
                    entry.estimated,
                    entry.unknown_sizes,
                    entry.latest,
                );
                match tk {
                    TallyKey::Null => entries.push((None, None, tally)),
                    TallyKey::Set(id) => {
                        sets.push(id);
                        entries.push((None, Some(id), tally));
                    }
                    TallyKey::Text(s) => entries.push((Some(s), None, tally)),
                }
                Ok(())
            })?;
            let set_titles = if sets.is_empty() {
                HashMap::new()
            } else {
                titles(db, Some(&sets))?
            };
            return Ok(entries
                .into_iter()
                .map(|(name, set, tally)| {
                    let value = match set {
                        Some(id) => set_titles.get(&id).cloned(),
                        None => name,
                    };
                    Bucket::new(key, value, set, tally, clock)
                })
                .collect());
        }
        let sets: Vec<i64> = self.sets.into_keys().collect();
        let titles = if sets.is_empty() {
            HashMap::new()
        } else {
            titles(db, Some(&sets))?
        };
        Ok((self.names.into_iter().zip(self.tallies))
            .map(|((name, set), tally)| {
                let value = match set {
                    Some(set) => titles.get(&set).cloned(),
                    None => name.map(|name| name.to_string()),
                };
                Bucket::new(key, value, set, tally, clock)
            })
            .collect())
    }
}
