//! File browsing for catalogs of any size.
//!
//! A page is read by walking an index in display order from the last row of
//! the previous page, so its cost depends on the page and not on the newsgroup.
//! The cursor names that row by its sort values and file ID. Rows that a crawl
//! adds or removes meanwhile neither shift nor repeat the rest.
use super::{
    HierarchyBucket, SqliteCatalog,
    aggregate::{Held, Key, Rank},
    file_index::{FileIndex, IndexedList},
    grouped::{Bucket, Grouping, Newsgroups, Population},
    interface::CatalogFileRow,
    posted_size::Sizer,
    read::file_row,
    repository::{persistence, publication},
    senders::SenderDictionary,
};
use crate::query::{Drive, PopulationMode, QueryInputs, group_scalar};
use bindiggity_contracts::*;
use rusqlite::{Connection, params_from_iter, types::Value};
use serde::{Deserialize, Serialize};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

/// Most files that one [`SqliteCatalog::matching_files`] call tests.
const MAX_MATCH_IDS: usize = 1_000;
/// Counting a population up to this size is quick enough to wait for.
pub(super) const SMALL: u64 = 20_000;
/// Up to this size, sorting the whole population is as fast as walking an index.
const SORT_AT_ONCE: u64 = 1_000;
/// So many files are read one by one rather than from the index of files.
const QUICK_TO_READ: usize = 200;
#[cfg(test)]
thread_local! {
    /// Take the walk even for small populations.
    pub(super) static FORCE_WALK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
const FIRST_CHUNK: usize = 128;
const MAX_CHUNK: usize = 4096;
/// The same for a search, which passes over the files that it did not find without reading them.
const MAX_SEARCH_CHUNK: usize = 1 << 16;
/// Most files of a search that are remembered while a page is read. They take 8 bytes each.
const MOST_FOUND: usize = 4_000_000;
/// A pattern that fits more senders than this is not looked up sender by sender.
const MOST_SENDERS: usize = 1_000;
/// Files of the wanted senders that a walk looks up first, so that it only reads these.
const MANY: u64 = 200_000;
/// A selective filter can reject most rows. After this long the page is returned
/// as it is, with a cursor that continues at the last row examined.
const WALK_BUDGET: Duration = Duration::from_millis(1500);
/// The same when the index of files can find the rest.
const SHORT_WALK: Duration = Duration::from_millis(if cfg!(test) { 0 } else { 250 });
/// Limit for sorts that no index supports.
const SORT_BUDGET: Duration = Duration::from_secs(30);
/// A first look at a long list has so many files, or as many as are found in this time.
const LOOK_FILES: usize = if cfg!(test) { 100 } else { 10_000 };
const LOOK_STEP: usize = if cfg!(test) { 50 } else { 500 };
const LOOK_BUDGET: Duration = Duration::from_millis(400);
/// Whoever reads to the end of a look gets a longer one, up to this many files, and not more
/// often than this, because the whole list is being made on the same drive.
const LOOK_MOST: usize = 4 * LOOK_FILES;
const LOOK_AGAIN: Duration = Duration::from_millis(if cfg!(test) { 0 } else { 1_500 });
const HIERARCHY_BUCKETS: usize = 64;

#[derive(Clone, Copy, Debug)]
pub struct AggregateWait {
    /// For populations small enough that the counts are normally ready.
    pub small: Duration,
    /// For everything else.
    pub large: Duration,
}

impl AggregateWait {
    /// Takes what is there.
    pub const NONE: Self = Self {
        small: Duration::ZERO,
        large: Duration::ZERO,
    };
}

impl Default for AggregateWait {
    fn default() -> Self {
        Self {
            small: Duration::from_secs(10),
            // The page does not wait for them, it asks for them afterwards.
            large: Duration::from_millis(20),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct FileBrowseRequest<'a> {
    pub ast: &'a QueryAst,
    pub search_phrase: Option<&'a str>,
    pub max_crosspost_groups: Option<u32>,
    pub branch: Option<&'a MemberExpr>,
    pub cursor: Option<&'a str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileBrowsePage {
    pub meta: QueryPublicationMeta,
    pub items: Vec<CatalogFileRow>,
    pub next_cursor: Option<String>,
    pub summary: PopulationSummary,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PopulationSummary {
    pub total: u64,
    /// False while `total` is an estimate or was counted at an earlier revision.
    pub total_is_exact: bool,
    /// The counts are still being computed. Ask again for them.
    pub pending: bool,
    pub hierarchy: Vec<(AttributeKey, Vec<HierarchyBucket>)>,
}

/// Position of a row in the display order: its sort values, then its file ID.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Position {
    pub keys: Vec<Value>,
    pub id: i64,
}

#[derive(Serialize, Deserialize)]
struct WirePosition {
    k: Vec<serde_json::Value>,
    i: i64,
}

impl Position {
    pub fn encode(&self) -> String {
        let k = self
            .keys
            .iter()
            .map(|v| match v {
                Value::Integer(n) => (*n).into(),
                Value::Text(s) => s.as_str().into(),
                _ => serde_json::Value::Null,
            })
            .collect();
        // Hex, because the cursor's own separator can occur in a subject.
        serde_json::to_vec(&WirePosition { k, i: self.id })
            .unwrap_or_default()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    pub fn decode(text: &str) -> Option<Self> {
        let bytes: Vec<u8> = text
            .as_bytes()
            .chunks(2)
            .map(|pair| match pair {
                [_, _] => u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok(),
                _ => None,
            })
            .collect::<Option<_>>()?;
        let wire: WirePosition = serde_json::from_slice(&bytes).ok()?;
        let keys = wire
            .k
            .into_iter()
            .map(|v| match v {
                serde_json::Value::Null => Some(Value::Null),
                serde_json::Value::Number(n) => n.as_i64().map(Value::Integer),
                serde_json::Value::String(s) => Some(Value::Text(s)),
                _ => None,
            })
            .collect::<Option<_>>()?;
        Some(Self { keys, id: wire.i })
    }
}

/// `revision:policy:position:rows` or, from before keyset paging, `revision:policy:rows`.
#[derive(Clone)]
pub(super) struct Cursor {
    pub revision: i64,
    pub policy: i64,
    pub after: Option<Position>,
    /// Rows already shown.
    pub rows: u64,
}

impl Cursor {
    pub fn format(meta: &QueryPublicationMeta, position: &Position, rows: u64) -> String {
        format!(
            "{}:{}:{}:{rows}",
            meta.catalog_revision,
            meta.policy_generation,
            position.encode()
        )
    }

    /// A position stays valid across catalog revisions. A bare row count does
    /// not, and neither survives a change of what the user may see.
    pub fn check(&self, meta: &QueryPublicationMeta) -> Result<(), ContractError> {
        let current = self.revision == meta.catalog_revision;
        if self.policy != meta.policy_generation
            || self.revision > meta.catalog_revision
            || (self.after.is_none() && !current)
        {
            return Err(ContractError::StaleRevision);
        }
        Ok(())
    }

    pub fn parse(text: &str, sort_keys: usize) -> Result<Self, ContractError> {
        let invalid = || ContractError::InvalidQuery("invalid pagination cursor".into());
        let parts: Vec<_> = text.split(':').collect();
        let (revision, policy, position, rows) = match parts[..] {
            [r, p, n] => (r, p, None, n),
            [r, p, k, n] => (r, p, Some(k), n),
            _ => return Err(invalid()),
        };
        let after = position
            .map(|p| {
                Position::decode(p)
                    .filter(|p| p.keys.len() == sort_keys)
                    .ok_or_else(invalid)
            })
            .transpose()?;
        Ok(Self {
            revision: revision.parse().map_err(|_| invalid())?,
            policy: policy.parse().map_err(|_| invalid())?,
            after,
            rows: rows.parse().map_err(|_| invalid())?,
        })
    }
}

/// One page of file IDs in display order.
pub(super) struct IdPage {
    /// Exact population size when a first page visited every match.
    pub total: Option<u64>,
    pub ids: Vec<i64>,
    /// Where the next page starts, or `None` at the end.
    pub next: Option<Position>,
}

#[derive(Clone, Copy)]
pub(super) enum WalkIndex {
    /// `file_groups` holds the key, so each newsgroup has its own ordered range.
    GroupDate,
    GroupId,
    /// An index on `files` in catalog-wide order. Scope is tested per row.
    Files {
        column: &'static str,
        index: &'static str,
    },
}

pub(super) struct Walk {
    pub index: WalkIndex,
    pub descending: bool,
    pub nulls_first: bool,
}

impl Walk {
    fn new(sort: &[SortKey], content_type: Option<ContentType>) -> Option<Self> {
        let [key] = sort else {
            return sort.is_empty().then_some(Self {
                index: WalkIndex::GroupId,
                descending: false,
                nulls_first: false,
            });
        };
        let files = |column, index| WalkIndex::Files { column, index };
        let index = match key.field {
            AttributeKey::PostDateUtc => WalkIndex::GroupDate,
            // The other indexes leave out unidentified files.
            _ if !matches!(content_type, Some(t) if t != ContentType::Unidentified) => return None,
            AttributeKey::SizeBytes => files("known_bytes", "idx_files_browse_size"),
            AttributeKey::Filename => files("display_filename", "idx_files_browse_name"),
            AttributeKey::Subject => files("normalized_subject", "idx_files_browse_subject"),
            AttributeKey::Sender => files("normalized_sender", "idx_files_browse_sender"),
            AttributeKey::Extension => files("extension", "idx_files_browse_ext"),
            _ => return None,
        };
        Some(Self {
            index,
            descending: key.direction == SortDirection::Desc,
            nulls_first: key.null_ordering == NullOrdering::UnknownFirst,
        })
    }

    /// Up to `limit` positions after `after` from one ordered index range.
    fn range(
        &self,
        db: &Connection,
        partition: (i64, i64),
        content_type: Option<ContentType>,
        after: Option<&Position>,
        limit: usize,
    ) -> rusqlite::Result<Vec<Position>> {
        let (table, column, filter, mut base) = match self.index {
            WalkIndex::GroupId | WalkIndex::GroupDate => (
                "file_groups".to_owned(),
                "post_date_utc",
                "group_id=?1 AND kind=?2",
                vec![Value::Integer(partition.0), Value::Integer(partition.1)],
            ),
            // The literal comparison is what lets SQLite use the partial index.
            WalkIndex::Files { column, index } => (
                format!("files INDEXED BY {index}"),
                column,
                "content_type=?1 AND content_type<>'unidentified' AND ?2 IS NULL",
                vec![
                    Value::Text(
                        super::content_type_name(content_type.unwrap_or(ContentType::Photos))
                            .into(),
                    ),
                    Value::Null,
                ],
            ),
        };
        let mut out: Vec<Position> = Vec::with_capacity(limit);
        let fixed = base.len();
        let mut step = |cond: &str,
                        order: &str,
                        extra: Vec<Value>,
                        has_key: bool|
         -> rusqlite::Result<()> {
            if out.len() >= limit {
                return Ok(());
            }
            base.truncate(fixed);
            base.extend(extra);
            let key = if has_key { column } else { "NULL" };
            let sql = format!(
                "SELECT {key},file_id FROM {table} WHERE {filter} {cond} ORDER BY {order} LIMIT {}",
                limit - out.len()
            );
            let mut stmt = db.prepare_cached(&sql)?;
            let mut rows = stmt.query(params_from_iter(&base))?;
            while let Some(row) = rows.next()? {
                out.push(Position {
                    keys: vec![row.get(0)?],
                    id: row.get(1)?,
                });
            }
            Ok(())
        };
        if matches!(self.index, WalkIndex::GroupId) {
            step(
                "AND file_id>?3",
                "file_id",
                vec![Value::Integer(after.map_or(i64::MIN, |p| p.id))],
                false,
            )?;
            for p in &mut out {
                p.keys.clear();
            }
            return Ok(out);
        }
        let last = after.map(|p| (&p.keys[0], p.id));
        let nulls = format!("AND {column} IS NULL AND file_id>?3");
        let known_order = format!(
            "{column} {},file_id",
            if self.descending { "DESC" } else { "ASC" }
        );
        let mut unknown = |id: i64| step(&nulls, "file_id", vec![Value::Integer(id)], true);
        match last {
            // Within the unknown rows.
            Some((Value::Null, id)) => {
                unknown(id)?;
                if self.nulls_first {
                    step(
                        &format!("AND {column} IS NOT NULL"),
                        &known_order,
                        vec![],
                        true,
                    )?;
                }
            }
            // Finish the rows that share the last value, then move past it. As one
            // condition this would scan every earlier row with the same value.
            Some((value, id)) => {
                step(
                    &format!("AND {column}=?3 AND file_id>?4"),
                    "file_id",
                    vec![value.clone(), Value::Integer(id)],
                    true,
                )?;
                let op = if self.descending { "<" } else { ">" };
                step(
                    &format!("AND {column}{op}?3"),
                    &known_order,
                    vec![value.clone()],
                    true,
                )?;
                if !self.nulls_first {
                    step(&nulls, "file_id", vec![Value::Integer(i64::MIN)], true)?;
                }
            }
            None => {
                if self.nulls_first {
                    unknown(i64::MIN)?;
                }
                step(
                    &format!("AND {column} IS NOT NULL"),
                    &known_order,
                    vec![],
                    true,
                )?;
                if !self.nulls_first {
                    step(&nulls, "file_id", vec![Value::Integer(i64::MIN)], true)?;
                }
            }
        }
        Ok(out)
    }

    fn compare(&self, a: &Position, b: &Position) -> std::cmp::Ordering {
        use std::cmp::Ordering::*;
        let keys = match (a.keys.first(), b.keys.first()) {
            (None, _) | (_, None) | (Some(Value::Null), Some(Value::Null)) => Equal,
            (Some(Value::Null), _) => {
                if self.nulls_first {
                    Less
                } else {
                    Greater
                }
            }
            (_, Some(Value::Null)) => {
                if self.nulls_first {
                    Greater
                } else {
                    Less
                }
            }
            (Some(a), Some(b)) => {
                let order = match (a, b) {
                    (Value::Integer(a), Value::Integer(b)) => a.cmp(b),
                    (Value::Text(a), Value::Text(b)) => a.as_bytes().cmp(b.as_bytes()),
                    _ => Equal,
                };
                if self.descending {
                    order.reverse()
                } else {
                    order
                }
            }
        };
        keys.then(a.id.cmp(&b.id))
    }

    /// The next positions over every partition, merged and without duplicates.
    fn next(
        &self,
        db: &Connection,
        partitions: &[(i64, i64)],
        content_type: Option<ContentType>,
        after: Option<&Position>,
        limit: usize,
    ) -> rusqlite::Result<Vec<Position>> {
        if matches!(self.index, WalkIndex::Files { .. }) {
            return self.range(db, (0, 0), content_type, after, limit);
        }
        let mut merged = Vec::new();
        for &partition in partitions {
            merged.extend(self.range(db, partition, content_type, after, limit)?);
        }
        if partitions.len() > 1 {
            merged.sort_by(|a, b| self.compare(a, b));
            // A cross-posted file has the same position in each of its newsgroups.
            merged.dedup_by_key(|p| p.id);
            merged.truncate(limit);
        }
        Ok(merged)
    }
}

/// SQL for "sorts after `after`" under the given keys, and its bindings.
fn after_condition(pop: &mut Population, sort: &[SortKey], after: &Position) -> String {
    let mut alternatives = Vec::new();
    let mut equal = Vec::new();
    for (key, value) in sort.iter().zip(&after.keys) {
        let column = group_scalar(key.field);
        let nulls_first = key.null_ordering == NullOrdering::UnknownFirst;
        let later = if *value == Value::Null {
            nulls_first.then(|| format!("({column}) IS NOT NULL"))
        } else {
            let bound = pop.bind(value.clone());
            let op = if key.direction == SortDirection::Desc {
                "<"
            } else {
                ">"
            };
            let past = format!("({column}) {op} {bound}");
            Some(if nulls_first {
                past
            } else {
                format!("({past} OR ({column}) IS NULL)")
            })
        };
        if let Some(later) = later {
            let mut terms: Vec<String> = equal.clone();
            terms.push(later);
            alternatives.push(format!("({})", terms.join(" AND ")));
        }
        let bound = pop.bind(value.clone());
        equal.push(format!("({column}) IS {bound}"));
    }
    equal.push(format!("f.file_id>{}", pop.bind(after.id)));
    alternatives.push(format!("({})", equal.join(" AND ")));
    format!("({})", alternatives.join(" OR "))
}

/// What a page needs to know about its scope before choosing a plan.
#[derive(Clone)]
pub(super) struct ScopeSize {
    partitions: Vec<(i64, i64)>,
    /// Exact for a single newsgroup. Cross-posts count more than once otherwise.
    pub files: u64,
    pub largest: u64,
    /// Rows of the same content types in all newsgroups together.
    catalog: u64,
}

impl ScopeSize {
    pub fn read(
        db: &Connection,
        scope: &QueryScope,
        content_type: Option<ContentType>,
    ) -> Result<Option<Self>, ContractError> {
        let groups = match scope {
            QueryScope::Set(_) => return Ok(None),
            QueryScope::FollowedGroups => {
                "group_id IN (SELECT group_id FROM newsgroups WHERE followed=1)".to_owned()
            }
            QueryScope::Group(id) => format!("group_id={}", id.get()),
            QueryScope::VirtualGroups(ids) => {
                let ids: Vec<_> = ids.iter().map(|id| id.get().to_string()).collect();
                format!("group_id IN ({})", ids.join(","))
            }
        };
        let kinds = match content_type {
            Some(t) => format!("kind={}", t as u8),
            None => "1".into(),
        };
        let mut size = Self {
            partitions: Vec::new(),
            files: 0,
            largest: 0,
            catalog: 0,
        };
        let mut stmt = db
            .prepare(&format!(
                "SELECT group_id,kind,file_count,{groups} FROM group_file_counts WHERE {kinds} AND file_count>0"
            ))
            .map_err(persistence)?;
        let mut rows = stmt.query([]).map_err(persistence)?;
        while let Some(row) = rows.next().map_err(persistence)? {
            let count = row.get::<_, i64>(2).map_err(persistence)? as u64;
            size.catalog += count;
            if row.get(3).map_err(persistence)? {
                size.partitions.push((
                    row.get(0).map_err(persistence)?,
                    row.get(1).map_err(persistence)?,
                ));
                size.files += count;
                size.largest = size.largest.max(count);
            }
        }
        Ok(Some(size))
    }

    /// The size of what has to be read for the files of a population. That can be more than its
    /// scope, because a threaded path may name another newsgroup of a cross-posted file.
    pub fn of(db: &Connection, spec: &PopulationSpec) -> Result<Option<Self>, ContractError> {
        if let Some(name) = spec.lead_group() {
            let aliases = super::aliases::AliasMap::load(db)?;
            if !aliases.has_aliases_for("group_name") {
                let id = db
                    .prepare_cached("SELECT group_id FROM newsgroups WHERE group_name=?1")
                    .and_then(|mut q| q.query_map([name], |r| r.get(0))?.next().transpose())
                    .map_err(persistence)?;
                if let Some(id) = id {
                    return Self::read(db, &QueryScope::Group(GroupId(id)), spec.content_type);
                }
            }
        }
        Self::read(db, &spec.scope, spec.content_type)
    }

    pub fn one_newsgroup(&self) -> bool {
        self.partitions.windows(2).all(|p| p[0].0 == p[1].0)
    }

    /// Each newsgroup with its number of files and its newest post.
    pub fn newsgroups(
        &self,
        db: &Connection,
    ) -> Result<Vec<(String, u64, Option<i64>)>, ContractError> {
        let mut groups: std::collections::BTreeMap<i64, (String, u64, Option<i64>)> =
            Default::default();
        let mut read = || -> rusqlite::Result<()> {
            let mut partition = db.prepare(
                "SELECT ng.group_name,c.file_count,(SELECT max(fg.post_date_utc) FROM file_groups fg
                   WHERE fg.group_id=c.group_id AND fg.kind=c.kind)
                 FROM group_file_counts c JOIN newsgroups ng ON ng.group_id=c.group_id
                 WHERE c.group_id=?1 AND c.kind=?2",
            )?;
            for &(id, kind) in &self.partitions {
                let (name, files, latest): (String, i64, Option<i64>) =
                    partition.query_row([id, kind], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
                let group = groups.entry(id).or_insert((name, 0, None));
                group.1 += files as u64;
                group.2 = group.2.max(latest);
            }
            Ok(())
        };
        read().map_err(persistence)?;
        Ok(groups.into_values().collect())
    }

    /// The files of each content type, by its number in `kind`.
    pub fn kinds(&self, db: &Connection) -> Result<[u64; 5], ContractError> {
        let mut kinds = [0; 5];
        let mut count = db
            .prepare("SELECT file_count FROM group_file_counts WHERE group_id=?1 AND kind=?2")
            .map_err(persistence)?;
        for &(id, kind) in &self.partitions {
            let files: i64 = count
                .query_row([id, kind], |r| r.get(0))
                .map_err(persistence)?;
            if let Some(sum) = kinds.get_mut(kind as usize) {
                *sum += files as u64;
            }
        }
        Ok(kinds)
    }

    /// The cheapest table to lead a scan of the whole population.
    pub fn drive(&self, db: &Connection, search: Option<&str>) -> Result<Drive, ContractError> {
        // Reading a small part of the files by their number is less than reading all of them.
        let few = SMALL.max(self.files / 16);
        if self.files > SMALL && matches(db, search, few)?.is_some() {
            return Ok(Drive::Search);
        }
        Ok(if self.files < self.catalog / 4 || self.files <= SMALL {
            Drive::Scope
        } else {
            Drive::Files
        })
    }
}

/// The search phrase as FTS5 wants it.
fn literal(phrase: &str) -> String {
    format!("\"{}\"", phrase.replace('"', "\"\""))
}

/// Every file that the search finds in the whole catalog, in order. `None` if there are too many.
pub(super) fn found_files(
    db: &Connection,
    phrase: &str,
) -> Result<Option<Vec<i64>>, ContractError> {
    let mut found: Vec<i64> = db
        .prepare_cached("SELECT rowid FROM files_fts WHERE files_fts MATCH ?1 LIMIT ?2")
        .and_then(|mut q| {
            q.query_map(
                rusqlite::params![literal(phrase), MOST_FOUND as i64 + 1],
                |r| r.get(0),
            )?
            .collect()
        })
        .map_err(persistence)?;
    found.sort_unstable();
    Ok((found.len() <= MOST_FOUND).then_some(found))
}

/// Number of full-text matches if there are few enough to collect.
pub(super) fn matches(
    db: &Connection,
    search: Option<&str>,
    few: u64,
) -> Result<Option<u64>, ContractError> {
    let Some(phrase) = search else {
        return Ok(None);
    };
    let found: i64 = db
        .query_row(
            "SELECT count(*) FROM (SELECT 1 FROM files_fts WHERE files_fts MATCH ?1 LIMIT ?2)",
            rusqlite::params![literal(phrase), few as i64 + 1],
            |r| r.get(0),
        )
        .map_err(persistence)?;
    Ok((found as u64 <= few).then_some(found as u64))
}

/// The files that a query finds, unless there are more than `most`. The query takes the limit as
/// its second parameter.
fn some_ids(
    db: &Connection,
    sql: &str,
    mut args: Vec<Value>,
    most: u64,
) -> Result<Option<Vec<i64>>, ContractError> {
    args.insert(1, Value::Integer(most as i64 + 1));
    let found: Vec<i64> = db
        .prepare_cached(sql)
        .and_then(|mut q| {
            q.query_map(params_from_iter(&args), |r| {
                super::list_jobs::read(1);
                r.get(0)
            })?
            .collect()
        })
        .map_err(persistence)?;
    Ok((found.len() as u64 <= most).then_some(found))
}

/// The files, in order, that a walk looks at. It passes over all others without reading them.
pub(super) struct Candidates {
    files: Vec<i64>,
    /// Whether they are what the search found, so that it need not be asked about each file.
    searched: bool,
}

/// What two lists of files in order have in common.
pub(super) fn common(mut one: Vec<i64>, other: &[i64]) -> Vec<i64> {
    one.retain(|file| other.binary_search(file).is_ok());
    one
}

/// Everything that defines a population, detached from the request.
#[derive(Clone)]
pub(super) struct PopulationSpec {
    pub scope: QueryScope,
    pub content_type: Option<ContentType>,
    pub selector: Option<MemberExpr>,
    pub hide_known_incomplete: bool,
    pub search_phrase: Option<String>,
    pub max_crosspost_groups: Option<u32>,
    pub rules: Vec<(i64, String)>,
    pub now: i64,
    pub offset: i32,
    pub mode: PopulationMode,
    /// Threaded path below the population.
    pub path: Vec<(Grouping, Option<String>, Option<SetId>)>,
}

impl PopulationSpec {
    /// The newsgroup that the path limits the files to.
    fn lead_group(&self) -> Option<&str> {
        self.path.iter().find_map(|(key, value, _)| match key {
            Grouping::Attribute(AttributeKey::GroupName) => value.as_deref(),
            _ => None,
        })
    }

    /// Files that include all of the population, when its path or its filter says that there
    /// are few. An index finds those of a sender or a set, where a scan would read the whole
    /// newsgroup.
    pub fn few(&self, db: &Connection) -> Result<Option<Vec<i64>>, ContractError> {
        self.few_with_dict(db, None)
    }

    pub fn few_with_dict(
        &self,
        db: &Connection,
        dict: Option<&SenderDictionary>,
    ) -> Result<Option<Vec<i64>>, ContractError> {
        self.up_to_with_dict(db, SMALL, dict)
    }

    fn variants(
        &self,
        db: &Connection,
        raws: &[&str],
        dict: Option<&SenderDictionary>,
    ) -> Result<Vec<String>, ContractError> {
        match dict {
            Some(dict) => dict.variants_for(db, raws, self.content_type),
            None => super::senders::variants_for(db, raws, self.content_type),
        }
    }

    fn up_to_with_dict(
        &self,
        db: &Connection,
        most: u64,
        dict: Option<&SenderDictionary>,
    ) -> Result<Option<Vec<i64>>, ContractError> {
        // Files in a set need not have a crawl or NZB sender dictionary entry.
        if matches!(self.scope, QueryScope::Set(_)) {
            return Ok(None);
        }
        let aliases = super::aliases::AliasMap::load(db)?;
        for (key, value, set) in &self.path {
            let found = match (key, value, set) {
                (Grouping::Attribute(AttributeKey::Sender), Some(sender), _) => {
                    // L11: expand full reverse alias class BEFORE candidate lookup so combined
                    // sender members are never excluded prior to canonical tallying.
                    let class = aliases.equivalence_class("sender", sender);
                    let all_variants = match dict {
                        Some(dict) => dict.variants_for_canonical(db, &class)?,
                        None => {
                            super::senders::variants_for_canonical(db, &class, self.content_type)?
                        }
                    };
                    self.few_of_senders(db, &all_variants, most)?
                }
                (Grouping::Attribute(AttributeKey::Extension), Some(ext), _) => {
                    let class = aliases.equivalence_class("extension", ext);
                    match self.content_type {
                        Some(ty) if ty != ContentType::Unidentified && class.len() == 1 => some_ids(
                            db,
                            "SELECT file_id FROM files INDEXED BY idx_files_browse_ext
                             WHERE content_type=?1 AND content_type<>'unidentified' AND extension=?3 LIMIT ?2",
                            vec![super::content_type_name(ty).to_owned().into(), class[0].clone().into()],
                            most,
                        )?,
                        Some(ty) if ty != ContentType::Unidentified => {
                            let exts_json = serde_json::to_string(&class).map_err(persistence)?;
                            some_ids(
                                db,
                                "SELECT file_id FROM files INDEXED BY idx_files_browse_ext
                                 WHERE content_type=?1 AND content_type<>'unidentified'
                                   AND extension IN (SELECT value FROM json_each(?3)) LIMIT ?2",
                                vec![super::content_type_name(ty).to_owned().into(), exts_json.into()],
                                most,
                            )?
                        }
                        _ => None,
                    }
                }
                (Grouping::ReleaseSet, _, Some(set)) => some_ids(
                    db,
                    "SELECT file_id FROM set_members WHERE set_id=?1 LIMIT ?2",
                    vec![set.get().into()],
                    most,
                )?,
                _ => None,
            };
            if found.is_some() {
                return Ok(found);
            }
        }
        // Each part of an `And` holds for all files.
        let parts = match &self.selector {
            Some(MemberExpr::And(parts)) => &parts[..],
            Some(one) => std::slice::from_ref(one),
            None => &[],
        };
        for part in parts {
            if let Some(senders) = self.senders_of(db, part, dict)?
                && let Some(files) = self.few_of_senders(db, &senders, most)?
            {
                return Ok(Some(files));
            }
        }
        Ok(None)
    }

    /// The senders whose files include all that match, if the filter limits them to a few.
    fn senders_of(
        &self,
        db: &Connection,
        filter: &MemberExpr,
        dict: Option<&SenderDictionary>,
    ) -> Result<Option<Vec<String>>, ContractError> {
        use FieldPredicate::{Eq, Matches};
        const SENDER: AttributeKey = AttributeKey::Sender;
        match filter {
            MemberExpr::Leaf(Eq { field, value }) if *field == SENDER => {
                Ok(Some(self.variants(db, &[value.as_str()], dict)?))
            }
            MemberExpr::Leaf(Matches { field, value }) if *field == SENDER => {
                self.senders_like(db, value, dict)
            }
            MemberExpr::Or(any) => {
                let mut all = Vec::new();
                for one in any {
                    match self.senders_of(db, one, dict)? {
                        Some(some) => all.extend(some),
                        None => return Ok(None),
                    }
                }
                all.sort();
                all.dedup();
                Ok((all.len() <= MOST_SENDERS).then_some(all))
            }
            _ => Ok(None),
        }
    }

    /// The senders that a pattern fits, unless there are many. Crawls list each sender once.
    fn senders_like(
        &self,
        db: &Connection,
        pattern: &str,
        dict: Option<&SenderDictionary>,
    ) -> Result<Option<Vec<String>>, ContractError> {
        // Outside of newsgroups there can be files that nothing lists the sender of.
        if matches!(self.scope, QueryScope::Set(_)) {
            return Ok(None);
        }
        if let Some(dict) = dict {
            return dict.matching(db, pattern, MOST_SENDERS);
        }
        let like = crate::query::like_operand(pattern)?;
        let sql = match super::senders::indexed_sender_cte(self.content_type) {
            Some(seed) => format!(
                "WITH RECURSIVE names(kind, name) AS (
                    {seed}
                    UNION ALL
                    SELECT kind, (
                        SELECT normalized_sender FROM files INDEXED BY idx_files_browse_sender
                        WHERE content_type <> 'unidentified' AND content_type = names.kind
                          AND normalized_sender > names.name
                        ORDER BY normalized_sender LIMIT 1
                    )
                    FROM names WHERE name IS NOT NULL
                )
                SELECT DISTINCT name FROM names
                  WHERE name IS NOT NULL AND name <> '' AND name LIKE ?1 ESCAPE '\\'
                UNION
                SELECT normalized_sender FROM senders WHERE normalized_sender LIKE ?1 ESCAPE '\\'
                UNION
                SELECT f.normalized_sender FROM nzb_file_groups n CROSS JOIN files f USING(file_id)
                  WHERE f.normalized_sender LIKE ?1 ESCAPE '\\'
                LIMIT ?2"
            ),
            None => {
                "SELECT normalized_sender FROM senders WHERE normalized_sender LIKE ?1 ESCAPE '\\'
                UNION
                SELECT f.normalized_sender FROM nzb_file_groups n CROSS JOIN files f USING(file_id)
                  WHERE f.normalized_sender LIKE ?1 ESCAPE '\\'
                LIMIT ?2"
                    .to_owned()
            }
        };
        let found: Vec<String> = db
            .prepare_cached(&sql)
            .and_then(|mut q| {
                q.query_map(rusqlite::params![like, MOST_SENDERS as i64 + 1], |r| {
                    r.get(0)
                })?
                .collect()
            })
            .map_err(persistence)?;
        Ok((found.len() <= MOST_SENDERS).then_some(found))
    }

    fn few_of_senders(
        &self,
        db: &Connection,
        senders: &[String],
        most: u64,
    ) -> Result<Option<Vec<i64>>, ContractError> {
        use ContentType::*;
        let types = match self.content_type {
            Some(one) => vec![one],
            None => vec![Photos, Videos, Archives, Nzb, Unidentified],
        };
        let senders = serde_json::to_string(senders).map_err(persistence)?;
        let mut files = Vec::new();
        for ty in types {
            let name = super::content_type_name(ty).to_owned();
            // The index leaves out unidentified files, so all of those stand for the sender's.
            let found = if ty == Unidentified {
                some_ids(
                    db,
                    "SELECT file_id FROM files INDEXED BY idx_files_type_id
                     WHERE content_type=?1 LIMIT ?2",
                    vec![name.into()],
                    most.min(SMALL),
                )?
            } else {
                some_ids(
                    db,
                    "SELECT file_id FROM files INDEXED BY idx_files_browse_sender
                     WHERE content_type=?1 AND content_type<>'unidentified'
                       AND normalized_sender IN (SELECT value FROM json_each(?3)) LIMIT ?2",
                    vec![name.into(), senders.clone().into()],
                    most,
                )?
            };
            let Some(found) = found else {
                return Ok(None);
            };
            files.extend(found);
        }
        Ok((files.len() as u64 <= most).then_some(files))
    }

    /// The population, read in the way that costs least.
    pub fn cheapest(&self, db: &Connection) -> Result<(Population, String), ContractError> {
        let aliases = super::aliases::AliasMap::load(db)?;
        if let Some(files) = self.few(db)? {
            let (mut pop, source) = self.build_with_aliases(Drive::Ids, Some(&aliases))?;
            pop.args[0] = Value::Text(serde_json::to_string(&files).map_err(persistence)?);
            return Ok((pop, source));
        }
        let drive = match ScopeSize::of(db, self)? {
            Some(size) => size.drive(db, self.search_phrase.as_deref())?,
            None => Drive::Files,
        };
        self.build_with_aliases(drive, Some(&aliases))
    }

    /// Those of these files that belong to the population, respecting persistent group aliases.
    pub fn among_with_aliases(
        &self,
        db: &Connection,
        files: &[i64],
    ) -> Result<(Population, String), ContractError> {
        let aliases = super::aliases::AliasMap::load(db)?;
        let (mut pop, source) = self.build_with_aliases(Drive::Ids, Some(&aliases))?;
        pop.args[0] = Value::Text(serde_json::to_string(files).map_err(persistence)?);
        Ok((pop, source))
    }

    /// The newest files of the population, as many as can be found in a moment, and whether
    /// these are all. They make a first look at a list that takes long.
    pub fn newest(&self, db: &Connection) -> Result<(Vec<i64>, bool), ContractError> {
        let found = self.sample(db, None)?;
        Ok((found.files, found.complete))
    }

    /// The newest files of the population, with those of an earlier sample and then as many
    /// again as can be found in a moment.
    pub fn sample(
        &self,
        db: &Connection,
        before: Option<&Sample>,
    ) -> Result<Sample, ContractError> {
        let complete = |files| Sample {
            files,
            next: None,
            complete: true,
            made: Instant::now(),
        };
        if let Some(files) = self.few(db)?
            && files.len() <= LOOK_FILES
        {
            return Ok(complete(files));
        }
        if let Some(before) = before
            && before.next.is_none()
        {
            return Ok(before.clone());
        }
        let mut files = before.map_or_else(Vec::new, |b| b.files.clone());
        let mut after = before.and_then(|b| b.next.clone());
        let Some(size) = ScopeSize::of(db, self)? else {
            return Ok(Sample {
                complete: false,
                ..complete(files)
            });
        };
        let walk = Walk {
            index: WalkIndex::GroupDate,
            descending: true,
            nulls_first: false,
        };
        let started = Instant::now();
        let candidates = self.candidates(db, true, None)?;
        let most = files.len() + LOOK_FILES;
        while files.len() < most {
            let left = LOOK_BUDGET.saturating_sub(started.elapsed());
            if left.is_zero() {
                break;
            }
            let page = self.walk(
                db,
                &size,
                &walk,
                candidates.as_ref(),
                after.as_ref(),
                LOOK_STEP,
                left,
            )?;
            files.extend(page.ids);
            after = page.next;
            if after.is_none() {
                return Ok(complete(files));
            }
        }
        Ok(Sample {
            next: after,
            complete: false,
            ..complete(files)
        })
    }

    /// Those files of a sample that belong to this population, which must be a part of the one
    /// that the sample is from.
    pub fn sample_within(&self, db: &Connection, all: &Sample) -> Result<Sample, ContractError> {
        let (pop, source) = self.among_with_aliases(db, &all.files)?;
        let sql = format!("{} SELECT f.file_id FROM {source} f", pop.sql);
        let inside: std::collections::HashSet<i64> = db
            .prepare(&sql)
            .and_then(|mut q| {
                q.query_map(params_from_iter(&pop.args), |r| r.get(0))?
                    .collect()
            })
            .map_err(persistence)?;
        let mut part = all.clone();
        part.files.retain(|file| inside.contains(file));
        Ok(part)
    }

    /// The population and the name of its final relation.
    pub fn build(
        &self,
        db: &Connection,
        drive: Drive,
    ) -> Result<(Population, String), ContractError> {
        let aliases = (!self.path.is_empty())
            .then(|| super::aliases::AliasMap::load(db))
            .transpose()?;
        self.build_with_aliases(drive, aliases.as_ref())
    }

    pub fn build_with_aliases(
        &self,
        drive: Drive,
        aliases: Option<&super::aliases::AliasMap>,
    ) -> Result<(Population, String), ContractError> {
        let inputs = QueryInputs {
            // A single group cannot supply the other members of a combined branch.
            lead_group: self
                .lead_group()
                .filter(|_| !aliases.is_some_and(|a| a.has_aliases_for("group_name"))),
            search_phrase: self.search_phrase.as_deref(),
            max_crosspost_groups: self.max_crosspost_groups,
            inline_predicate_rules: Some(self.rules.clone()),
            drive,
            ..Default::default()
        };
        let mut pop = Population::with_mode(
            &self.scope,
            self.content_type,
            self.selector.as_ref(),
            self.hide_known_incomplete,
            &inputs,
            (self.now, self.offset),
            self.mode,
        )?;
        pop.newsgroups = Newsgroups::of(&self.scope, self.selector.as_ref(), &self.path);
        let mut source = String::from("matching");
        for (index, (key, value, set)) in self.path.iter().enumerate() {
            source = match aliases {
                Some(aliases) => {
                    pop.narrow_with_aliases(&source, index, *key, value.clone(), *set, aliases)
                }
                None => pop.narrow(&source, index, *key, value.clone(), *set),
            };
        }
        Ok((pop, source))
    }

    /// Whether every file of the scope belongs to the population, apart from hidden ones.
    pub fn whole_scope(&self) -> bool {
        self.selector.is_none()
            && !self.hide_known_incomplete
            && self.search_phrase.is_none()
            && self.max_crosspost_groups.is_none()
            && self.path.is_empty()
    }

    /// Identifies the population for the aggregate cache.
    pub fn key(&self, kind: &str, detail: &str, policy_generation: i64) -> Key {
        let path: Vec<_> = self
            .path
            .iter()
            .map(|(key, value, set)| format!("{key:?}/{value:?}/{set:?}"))
            .collect();
        let mut text = format!(
            "{kind}|{detail}|{policy_generation}|{:?}|{:?}|{:?}|{}|{:?}|{:?}|{}|{}|{:?}|{path:?}",
            self.scope,
            self.content_type,
            self.selector,
            self.hide_known_incomplete,
            self.search_phrase,
            self.rules,
            self.now,
            self.offset,
            self.mode,
        );
        if let Some(limit) = self.max_crosspost_groups {
            use std::fmt::Write;
            write!(text, "|max_crosspost_groups={limit}").unwrap();
        }
        *blake3::hash(text.as_bytes()).as_bytes()
    }

    /// Whether every file of the scope belongs to the population.
    pub fn unfiltered(&self, db: &Connection) -> Result<bool, ContractError> {
        if !self.whole_scope() {
            return Ok(false);
        }
        db.query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM policy_rules WHERE enabled AND axis IN ('hide','block'))",
            [],
            |r| r.get(0),
        )
        .map_err(persistence)
    }

    /// Whether the tables give this population sooner than the index of files, which has to go
    /// through all of them.
    pub fn is_tiny(&self, db: &Connection) -> Result<bool, ContractError> {
        if ScopeSize::of(db, self)?.is_none_or(|size| size.files <= SORT_AT_ONCE) {
            return Ok(true);
        }
        Ok((self.few(db)?).is_some_and(|files| files.len() <= QUICK_TO_READ))
    }

    /// The population in the index of files, unless there is a quicker way to all of it.
    pub fn listed<'a>(
        &self,
        db: &'a Connection,
        index: &'a FileIndex,
    ) -> Result<Option<IndexedList<'a>>, ContractError> {
        // Tests have small catalogs, and are to use the index all the same.
        if !cfg!(test)
            && !index.narrow_in_snapshot(db, self)?
            && (ScopeSize::of(db, self)?.is_none_or(|size| size.files <= SORT_AT_ONCE)
                || self
                    .few_with_dict(db, Some(&index.sender_dict))?
                    .is_some_and(|files| files.len() <= QUICK_TO_READ))
        {
            return Ok(None);
        }
        self.indexed(db, index, true)
    }

    /// Counts the files and puts them into groups by each key.
    pub fn tally(
        &self,
        db: &Connection,
        index: &FileIndex,
        keys: &[Grouping],
        mut sizer: Option<&mut Sizer<'_>>,
    ) -> Result<(u64, Vec<Vec<Bucket>>), ContractError> {
        if let Some(list) = self.listed(db, index)?
            && let Some(found) = list.tally(keys, sizer.as_deref_mut())?
        {
            return Ok(found);
        }
        let (mut pop, source) = self.cheapest(db)?;
        pop.tally(db, &source, keys, sizer)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn page(
        &self,
        db: &Connection,
        index: &FileIndex,
        size: &ScopeSize,
        sort: &[SortKey],
        after: Option<Position>,
        skip: u64,
        limit: usize,
    ) -> Result<IdPage, ContractError> {
        #[cfg(test)]
        let small = if FORCE_WALK.get() { 0 } else { SORT_AT_ONCE };
        #[cfg(not(test))]
        let small = SORT_AT_ONCE;
        let after = after.as_ref();
        let indexed = || -> Result<Option<IdPage>, ContractError> {
            if small == 0 {
                return Ok(None);
            }
            let Some(list) = self.indexed(db, index, false)? else {
                return Ok(None);
            };
            if IndexedList::sorts_by(sort) {
                return list.page(sort, after, skip, limit);
            }
            // The index tells which files these are, and a few are soon put in any order.
            match list.up_to(SMALL as usize)? {
                Some(files) => {
                    let source = self.among_with_aliases(db, &files)?;
                    self.sorted(db, source, sort, after, skip, limit).map(Some)
                }
                None => Ok(None),
            }
        };
        if small > 0
            && index.is_ready()
            && !self.path.is_empty()
            && IndexedList::sorts_by(sort)
            && index.narrow_in_snapshot(db, self)?
            && let Some(page) = indexed()?
        {
            return Ok(page);
        }
        if small > 0
            && size.files > small
            && let Some(files) = self.few_with_dict(db, Some(&index.sender_dict))?
        {
            // Even these are some reads for each file, and the index is mostly in memory.
            if files.len() > QUICK_TO_READ
                && index.is_ready()
                && IndexedList::sorts_by(sort)
                && let Some(page) = indexed()?
            {
                return Ok(page);
            }
            let source = self.among_with_aliases(db, &files)?;
            return self.sorted(db, source, sort, after, skip, limit);
        }
        let drive = if size.files <= small {
            Drive::Scope
        } else if small > 0 && matches(db, self.search_phrase.as_deref(), SMALL)?.is_some() {
            Drive::Search
        } else if skip == 0
            && let Some(walk) = Walk::new(sort, self.content_type)
        {
            // The index is quicker than looking up all files of a busy sender.
            let candidates = self.candidates(
                db,
                !index.is_ready() || !IndexedList::sorts_by(sort),
                Some(&index.sender_dict),
            )?;
            let candidates = candidates.as_ref();
            // A filter that few files pass makes the walk long, and then the index is faster.
            if small > 0 && index.is_ready() {
                let short_budget = if self.selector.is_some() && size.files > SMALL {
                    SHORT_WALK.min(Duration::from_millis(80))
                } else {
                    SHORT_WALK
                };
                let page = self.walk(db, size, &walk, candidates, after, limit, short_budget)?;
                if page.ids.len() >= limit || page.next.is_none() {
                    return Ok(page);
                }
                if let Some(page) = indexed()? {
                    return Ok(page);
                }
            }
            // Whoever reads on finds the index ready sooner.
            let _hurry = (!index.is_ready()).then(|| index.hurry());
            return self.walk(db, size, &walk, candidates, after, limit, WALK_BUDGET);
        } else if let Some(page) = indexed()? {
            return Ok(page);
        } else {
            size.drive(db, None)?
        };
        self.sorted(db, self.build(db, drive)?, sort, after, skip, limit)
    }

    /// What the search found and, if asked for, what the wanted senders posted, for
    /// [`Self::walk`]. They are looked up in memory, because asking about each file would make a
    /// word slow that many files have, but not the newest.
    pub(super) fn candidates(
        &self,
        db: &Connection,
        senders: bool,
        dict: Option<&SenderDictionary>,
    ) -> Result<Option<Candidates>, ContractError> {
        let found = match &self.search_phrase {
            Some(phrase) => found_files(db, phrase)?,
            None => None,
        };
        let sent = if senders {
            self.up_to_with_dict(db, MANY, dict)?
        } else {
            None
        };
        let sent = sent.map(|mut files| {
            files.sort_unstable();
            files
        });
        let searched = found.is_some();
        let files = match (found, sent) {
            (Some(found), Some(sent)) => Some(common(sent, &found)),
            (found, sent) => found.or(sent),
        };
        Ok(files.map(|files| Candidates { files, searched }))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn walk(
        &self,
        db: &Connection,
        size: &ScopeSize,
        walk: &Walk,
        candidates: Option<&Candidates>,
        after: Option<&Position>,
        limit: usize,
        budget: Duration,
    ) -> Result<IdPage, ContractError> {
        let started = Instant::now();
        let mut after = after.cloned();
        let aliases = super::aliases::AliasMap::load(db)?;
        let (pop, source) = if candidates.is_some_and(|c| c.searched) {
            let rest = Self {
                search_phrase: None,
                ..self.clone()
            };
            rest.build_with_aliases(Drive::Ids, Some(&aliases))?
        } else {
            self.build_with_aliases(Drive::Ids, Some(&aliases))?
        };
        let sql = format!("{} SELECT f.file_id FROM {source} f", pop.sql);
        let mut filter = db.prepare(&sql).map_err(persistence)?;
        let mut args = pop.args;
        let first = FIRST_CHUNK.max(limit + 1);
        let (mut chunk, most) = match candidates {
            Some(_) => (MAX_CHUNK.max(first), MAX_SEARCH_CHUNK),
            None => (first, MAX_CHUNK),
        };
        let mut part = first;
        let mut found: Vec<Position> = Vec::new();
        loop {
            let mut next = walk
                .next(
                    db,
                    &size.partitions,
                    self.content_type,
                    after.as_ref(),
                    chunk,
                )
                .map_err(persistence)?;
            super::list_jobs::read(next.len() as u64);
            let exhausted = next.len() < chunk;
            let last = next.last().cloned();
            if let Some(Candidates { files, .. }) = candidates {
                next.retain(|p| files.binary_search(&p.id).is_ok());
            }
            let mut rest = &next[..];
            while !rest.is_empty() {
                let now;
                (now, rest) = rest.split_at(part.min(rest.len()));
                let ids: Vec<i64> = now.iter().map(|p| p.id).collect();
                args[0] = Value::Text(serde_json::to_string(&ids).map_err(persistence)?);
                let kept: std::collections::HashSet<i64> = filter
                    .query_map(params_from_iter(&args), |r| r.get(0))
                    .and_then(Iterator::collect)
                    .map_err(persistence)?;
                found.extend(now.iter().filter(|p| kept.contains(&p.id)).cloned());
                if found.len() > limit {
                    found.truncate(limit);
                    let next = found.last().cloned();
                    return Ok(IdPage {
                        total: None,
                        ids: found.iter().map(|p| p.id).collect(),
                        next,
                    });
                }
                if !rest.is_empty() && started.elapsed() > budget {
                    return Ok(IdPage {
                        total: None,
                        ids: found.iter().map(|p| p.id).collect(),
                        next: now.last().cloned(),
                    });
                }
                part = (part * 4).min(MAX_CHUNK);
            }
            after = last.or(after);
            if exhausted || started.elapsed() > budget {
                return Ok(IdPage {
                    total: None,
                    ids: found.iter().map(|p| p.id).collect(),
                    next: if exhausted { None } else { after },
                });
            }
            chunk = (chunk * 4).min(most);
        }
    }

    fn sorted(
        &self,
        db: &Connection,
        (mut pop, source): (Population, String),
        sort: &[SortKey],
        after: Option<&Position>,
        skip: u64,
        limit: usize,
    ) -> Result<IdPage, ContractError> {
        let condition = after
            .map(|p| after_condition(&mut pop, sort, p))
            .unwrap_or_else(|| "1".into());
        let columns: String = sort
            .iter()
            .map(|key| format!(",{}", group_scalar(key.field)))
            .collect();
        let order = crate::query::file_order(sort, "f.file_id");
        let rows = pop.bind(limit as i64 + 1);
        let skip = pop.bind(i64::try_from(skip).unwrap_or(i64::MAX));
        let sql = format!(
            "{} SELECT f.file_id{columns} FROM {source} f WHERE {condition} ORDER BY {order} LIMIT {rows} OFFSET {skip}",
            pop.sql
        );
        let result = within(db, SORT_BUDGET, || {
            let mut stmt = db.prepare(&sql)?;
            stmt.query_map(params_from_iter(&pop.args), |r| {
                super::list_jobs::read(1);
                Ok(Position {
                    id: r.get(0)?,
                    keys: (1..=sort.len())
                        .map(|i| r.get(i))
                        .collect::<rusqlite::Result<_>>()?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()
        });
        let mut found = result.map_err(|err| {
            if err.sqlite_error_code() == Some(rusqlite::ErrorCode::OperationInterrupted) {
                ContractError::InvalidQuery(
                    "too many files for this sort order; add a filter or sort by date".into(),
                )
            } else {
                persistence(err)
            }
        })?;
        let more = found.len() > limit;
        found.truncate(limit);
        Ok(IdPage {
            total: None,
            ids: found.iter().map(|p| p.id).collect(),
            next: if more { found.pop() } else { None },
        })
    }
}

/// Run `query` on `db` and interrupt it if it is still going after `budget`.
fn within<T>(
    db: &Connection,
    budget: Duration,
    query: impl FnOnce() -> rusqlite::Result<T>,
) -> rusqlite::Result<T> {
    let interrupt = db.get_interrupt_handle();
    std::thread::scope(|scope| {
        let (finished, wait) = std::sync::mpsc::channel::<()>();
        scope.spawn(move || {
            if wait.recv_timeout(budget) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                interrupt.interrupt();
            }
        });
        let result = query();
        drop(finished);
        result
    })
}

/// The rows of these files, which the caller has checked, in the same order.
pub(super) fn file_rows(
    db: &Connection,
    ids: &[i64],
) -> Result<Vec<CatalogFileRow>, ContractError> {
    let mut row = db
        .prepare_cached(
            "SELECT *,0 AS is_personally_hidden,0 AS is_personally_blocked FROM files WHERE file_id=?",
        )
        .map_err(persistence)?;
    ids.iter()
        .map(|id| row.query_row([id], file_row).map_err(persistence))
        .collect()
}

struct CachedFilePage {
    ids: Vec<i64>,
    next: Option<Position>,
    total: Option<u64>,
}

impl Held for CachedFilePage {
    fn held_bytes(&self) -> usize {
        self.ids.len() * 8 + 128
    }
}

struct Summary {
    total: u64,
    hierarchy: Vec<Vec<HierarchyBucket>>,
}

impl Held for Summary {
    fn held_bytes(&self) -> usize {
        self.hierarchy.iter().flatten().count() * 100
    }
}

/// A list from the files that were found in a moment.
pub(super) struct Look<T> {
    pub list: T,
    /// These were all files of the population.
    pub complete: bool,
}

/// The newest files of a population.
#[derive(Clone)]
pub(super) struct Sample {
    pub files: Vec<i64>,
    /// Where the walk to older files goes on.
    next: Option<Position>,
    /// These are all files of the population.
    pub complete: bool,
    made: Instant,
}

impl Sample {
    /// The first page of the files, newest first. More can come after them.
    pub fn page(&self, db: &Connection, limit: usize) -> Result<IdPage, ContractError> {
        if self.files.len() <= limit {
            return Ok(IdPage {
                total: None,
                ids: self.files.clone(),
                next: self.next.clone(),
            });
        }
        let ids = self.files[..limit].to_vec();
        let next = ids
            .last()
            .map(|&id| {
                db.query_row(
                    "SELECT post_date_utc FROM files WHERE file_id=?1",
                    [id],
                    |r| r.get(0),
                )
                .map(|date| Position {
                    keys: vec![date],
                    id,
                })
            })
            .transpose()
            .map_err(persistence)?;
        Ok(IdPage {
            total: None,
            ids,
            next,
        })
    }

    /// Whether it is time to look at more files for somebody who has seen all of these.
    pub fn may_grow(&self) -> bool {
        self.next.is_some() && self.files.len() < LOOK_MOST && self.made.elapsed() >= LOOK_AGAIN
    }
}

impl SqliteCatalog {
    /// What `make` finds in the newest files, to show while the whole list with this key is
    /// being made. It is made once.
    pub(super) fn first_look<T: Send + Sync + 'static>(
        &self,
        key: &Key,
        make: impl FnOnce(&Connection) -> Result<Look<T>, ContractError>,
    ) -> Result<Arc<Look<T>>, ContractError> {
        if let Some(look) = self.aggregates.look(key) {
            return Ok(look);
        }
        let reader = self.checkout_reader()?;
        let tx = reader.unchecked_transaction().map_err(persistence)?;
        let look = Arc::new(make(&tx)?);
        self.aggregates.keep_look(*key, look.clone());
        Ok(look)
    }

    /// Whether [`Self::browse_files`] serves this query. Set scopes and set gates
    /// are bounded by their release and stay on the general path.
    pub fn browses_by_position(ast: &QueryAst) -> bool {
        ast.projection == Projection::Files
            && ast.set_gate.is_none()
            && !matches!(ast.scope, QueryScope::Set(_))
    }

    /// One page of files in display order with its counts, or without them (see
    /// [`PopulationSummary::pending`]) when they take longer than `wait`.
    pub fn browse_files(
        &self,
        req: FileBrowseRequest<'_>,
        wait: AggregateWait,
    ) -> Result<FileBrowsePage, ContractError> {
        let cursor = req
            .cursor
            .filter(|c| !c.is_empty())
            .map(|c| Cursor::parse(c, req.ast.sort_keys.len()))
            .transpose()?;
        let limit = req.ast.page_size as usize;
        let reader = self.checkout_reader()?;
        let tx = reader.unchecked_transaction().map_err(persistence)?;
        let (spec, size, meta) = self.browse_spec(&tx, &req)?;
        if let Some(cursor) = &cursor {
            cursor.check(&meta)?;
        }
        let cursor_is_none = cursor.is_none();
        let shown = cursor.as_ref().map_or(0, |c| c.rows);
        let (after, skip) = match cursor {
            Some(Cursor { after: Some(p), .. }) => (Some(p), 0),
            _ => (None, shown),
        };
        let alias_gen = super::aliases::read_alias_generation(&tx)?;
        let promote_narrow = cursor_is_none
            && !spec.whole_scope()
            && size.files > SMALL
            && super::Asker::current()
                .is_some_and(|a| a.listing().is_some_and(|l| l.about["view"] == "files"));
        if promote_narrow {
            // Release pooled reader before waiting/scheduling background list work.
            tx.commit().map_err(persistence)?;
            drop(reader);
            let key = spec.key(
                "files-page",
                &format!("{:?}/{limit}|a={alias_gen}", req.ast.sort_keys),
                meta.policy_generation,
            );
            let owned = spec.clone();
            let owned_size = size.clone();
            let sort = req.ast.sort_keys.clone();
            let index = Arc::clone(&self.file_index);
            let found = self.aggregates.get_checked(
                key,
                Rank::List,
                meta.clone(),
                alias_gen,
                Duration::from_millis(250),
                move |db, _current| {
                    let mut after = None;
                    let page = loop {
                        let page = owned.page(db, &index, &owned_size, &sort, after, 0, limit)?;
                        if !page.ids.is_empty() || page.next.is_none() {
                            break page;
                        }
                        super::Asker::check(None)?;
                        after = page.next;
                    };
                    Ok(CachedFilePage {
                        ids: page.ids,
                        next: page.next,
                        total: page.total,
                    })
                },
            )?;
            let Some(found) = found else {
                return Ok(FileBrowsePage {
                    meta,
                    items: Vec::new(),
                    next_cursor: None,
                    summary: PopulationSummary {
                        total: size.files,
                        total_is_exact: false,
                        pending: true,
                        hierarchy: Vec::new(),
                    },
                });
            };
            let reader = self.checkout_reader()?;
            let tx = reader.unchecked_transaction().map_err(persistence)?;
            let items = file_rows(&tx, &found.value.ids)?;
            let next_cursor = found
                .value
                .next
                .as_ref()
                .map(|p| Cursor::format(&meta, p, items.len() as u64));
            let summary = if let Some(exact_total) = found.value.total
                && req.ast.hierarchy_keys.is_empty()
            {
                PopulationSummary {
                    total: exact_total,
                    total_is_exact: found.meta.catalog_revision == meta.catalog_revision,
                    pending: false,
                    hierarchy: Vec::new(),
                }
            } else {
                self.summary(&tx, spec, &size, &meta, &req.ast.hierarchy_keys, wait)?
            };
            return Ok(FileBrowsePage {
                meta,
                items,
                next_cursor,
                summary,
            });
        }
        let scan_key = super::Asker::current()
            .filter(|a| a.listing().is_some_and(|l| l.about["view"] == "files"))
            .map(|_| {
                spec.key(
                    "files",
                    &format!("{:?}", req.ast.hierarchy_keys),
                    meta.policy_generation,
                )
            });
        let read = || {
            let page = spec.page(
                &tx,
                &self.file_index,
                &size,
                &req.ast.sort_keys,
                after,
                skip,
                limit,
            )?;
            let items = file_rows(&tx, &page.ids)?;
            let rows = shown + items.len() as u64;
            let next_cursor = page.next.map(|p| Cursor::format(&meta, &p, rows));
            let summary = self.summary(&tx, spec, &size, &meta, &req.ast.hierarchy_keys, wait)?;
            Ok(FileBrowsePage {
                meta,
                items,
                next_cursor,
                summary,
            })
        };
        match scan_key {
            Some(key) => self.aggregates.track_scan(key, read),
            None => read(),
        }
    }

    /// Which of these files the query matches, whatever the size of its scope.
    pub fn matching_files(
        &self,
        req: FileBrowseRequest<'_>,
        ids: &[FileId],
    ) -> Result<(QueryPublicationMeta, Vec<FileId>), ContractError> {
        if ids.len() > MAX_MATCH_IDS {
            return Err(ContractError::InvalidQuery(format!(
                "more than {MAX_MATCH_IDS} files"
            )));
        }
        let reader = self.checkout_reader()?;
        let tx = reader.unchecked_transaction().map_err(persistence)?;
        let (spec, _, meta) = self.browse_spec(&tx, &req)?;
        let (pop, source) = spec.build(&tx, Drive::Ids)?;
        let mut args = pop.args;
        let ids: Vec<i64> = ids.iter().map(|id| id.get()).collect();
        args[0] = Value::Text(serde_json::to_string(&ids).map_err(persistence)?);
        let found = tx
            .prepare(&format!(
                "{} SELECT f.file_id FROM {source} f ORDER BY f.file_id",
                pop.sql
            ))
            .and_then(|mut q| {
                q.query_map(params_from_iter(&args), |r| r.get(0).map(FileId))?
                    .collect()
            })
            .map_err(persistence)?;
        Ok((meta, found))
    }

    /// The counts alone, for a page that was returned before they were ready.
    pub fn browse_summary(
        &self,
        req: FileBrowseRequest<'_>,
        wait: AggregateWait,
    ) -> Result<(QueryPublicationMeta, PopulationSummary), ContractError> {
        let reader = self.checkout_reader()?;
        let tx = reader.unchecked_transaction().map_err(persistence)?;
        let (spec, size, meta) = self.browse_spec(&tx, &req)?;
        // The wait can be long. Do not hold a pooled reader or an old snapshot.
        tx.commit().map_err(persistence)?;
        let quick = self.quick_total(&reader, &spec, &size)?;
        drop(reader);
        let summary =
            self.summary_with(quick, spec, &size, &meta, &req.ast.hierarchy_keys, wait)?;
        Ok((meta, summary))
    }

    pub(super) fn browse_spec(
        &self,
        db: &Connection,
        req: &FileBrowseRequest<'_>,
    ) -> Result<(PopulationSpec, ScopeSize, QueryPublicationMeta), ContractError> {
        crate::query::validate_crosspost_limit(req.max_crosspost_groups)?;
        let ast = req.ast;
        if ast.semantic_version != CURRENT_SEMANTIC_VERSION || ast.page_size == 0 {
            return Err(ContractError::InvalidQuery(
                "invalid version, projection or page size".into(),
            ));
        }
        let meta = publication(db).map_err(persistence)?;
        let size = if Self::browses_by_position(ast) {
            ScopeSize::read(db, &ast.scope, Some(ast.content_type))?
        } else {
            None
        }
        .ok_or_else(|| ContractError::InvalidQuery("query is not browsable by position".into()))?;
        let selector = match (&ast.member_selector, req.branch) {
            (Some(a), Some(b)) => Some(MemberExpr::And(vec![a.clone(), b.clone()])),
            (a, b) => a.as_ref().or(b).cloned(),
        };
        Ok((
            PopulationSpec {
                scope: ast.scope.clone(),
                content_type: Some(ast.content_type),
                selector,
                hide_known_incomplete: ast.hide_known_incomplete,
                search_phrase: req.search_phrase.map(str::to_owned),
                max_crosspost_groups: req.max_crosspost_groups,
                rules: crate::policies::inline_rules(db)?,
                // File queries have no relative dates, so the clock is left out
                // of the cache key.
                now: 0,
                offset: 0,
                mode: PopulationMode::QueryV1,
                path: Vec::new(),
            },
            size,
            meta,
        ))
    }

    /// The total when it needs no scan, and otherwise an upper bound.
    fn quick_total(
        &self,
        db: &Connection,
        spec: &PopulationSpec,
        size: &ScopeSize,
    ) -> Result<(u64, bool), ContractError> {
        Ok((
            size.files,
            size.partitions.len() <= 1 && spec.unfiltered(db)?,
        ))
    }

    pub(super) fn summary(
        &self,
        db: &Connection,
        spec: PopulationSpec,
        size: &ScopeSize,
        meta: &QueryPublicationMeta,
        keys: &[AttributeKey],
        wait: AggregateWait,
    ) -> Result<PopulationSummary, ContractError> {
        let quick = self.quick_total(db, &spec, size)?;
        self.summary_with(quick, spec, size, meta, keys, wait)
    }

    fn summary_with(
        &self,
        (bound, bound_is_exact): (u64, bool),
        spec: PopulationSpec,
        size: &ScopeSize,
        meta: &QueryPublicationMeta,
        keys: &[AttributeKey],
        wait: AggregateWait,
    ) -> Result<PopulationSummary, ContractError> {
        for key in keys {
            super::read::hierarchy_column(*key)?;
        }
        let empty = || keys.iter().map(|&k| (k, Vec::new())).collect();
        if bound == 0 || (bound_is_exact && keys.is_empty()) {
            return Ok(PopulationSummary {
                total: bound,
                total_is_exact: true,
                pending: false,
                hierarchy: empty(),
            });
        }
        let (rank, wait) = if size.files <= SMALL {
            (Rank::Small, wait.small)
        } else {
            (Rank::Beside, wait.large)
        };
        let cache_key = spec.key("files", &format!("{keys:?}"), meta.policy_generation);
        let (wanted, index) = (keys.to_vec(), Arc::clone(&self.file_index));
        let found = self
            .aggregates
            .get(cache_key, rank, meta.clone(), wait, move |db| {
                spec.summarize(db, &index, &wanted)
            })?;
        Ok(match found {
            Some(found) => PopulationSummary {
                total: found.value.total,
                total_is_exact: found.meta.catalog_revision == meta.catalog_revision,
                pending: false,
                hierarchy: keys
                    .iter()
                    .copied()
                    .zip(found.value.hierarchy.iter().cloned())
                    .collect(),
            },
            None => PopulationSummary {
                total: bound,
                total_is_exact: bound_is_exact,
                pending: true,
                hierarchy: empty(),
            },
        })
    }
}

impl PopulationSpec {
    fn summarize(
        &self,
        db: &Connection,
        index: &FileIndex,
        keys: &[AttributeKey],
    ) -> Result<Summary, ContractError> {
        let groupings: Vec<_> = keys.iter().map(|&k| Grouping::Attribute(k)).collect();
        let (total, buckets) = self.tally(db, index, &groupings, None)?;
        let hierarchy = buckets
            .into_iter()
            .map(|mut buckets| {
                buckets.sort_by(|a, b| {
                    // Most files first, then by value with unknown last.
                    (b.files.cmp(&a.files))
                        .then(a.value.is_none().cmp(&b.value.is_none()))
                        .then_with(|| a.value.cmp(&b.value))
                });
                buckets.truncate(HIERARCHY_BUCKETS);
                buckets
                    .into_iter()
                    .map(|b| HierarchyBucket {
                        value: b.value,
                        count: b.files,
                    })
                    .collect()
            })
            .collect();
        Ok(Summary { total, hierarchy })
    }
}
