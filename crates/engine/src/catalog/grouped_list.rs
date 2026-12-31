//! Files grouped by one or two attributes, for catalogs of any size.
//!
//! One scan puts every file of the query into its group and sorts groups and files. The
//! ordered IDs are kept by the aggregate cache, so each page is a slice of them. Headings
//! therefore count the whole query, and not only the files that a page shows.
//!
//! Every file is listed once. Files posted to the same newsgroups, or in sets with the
//! same tags, form one group.
use super::{
    SqliteCatalog,
    aggregate::{Held, Rank},
    browse::{AggregateWait, FileBrowseRequest, Look, PopulationSpec, SMALL, file_rows},
    file_index::{FileIndex, IndexedFiles},
    grouped::{BucketOrder, Grouping, NamedNewsgroups, Population},
    interface::CatalogFileRow,
    list_jobs,
    posted_size::{SizeProgress, Sizer},
    repository::{persistence, publication},
    threaded::{ThreadGroupKey, ThreadLevelSpec, ThreadPathSegment, ThreadSortBy},
};
use crate::query::{PopulationMode, group_scalar};
use bindiggity_contracts::*;
use rusqlite::{Connection, params_from_iter};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

/// Threaded view offers more levels.
pub const MAX_LEVELS: usize = 2;
/// Bound in-memory grouped-list sorting to avoid unbounded OOM on extreme catalogs.
const MAX_FILES: usize = 25_000_000;
/// A list that takes longer shows its newest files first, and the caller asks again.
const LIST_WAIT: AggregateWait = AggregateWait {
    small: Duration::from_secs(2),
    large: Duration::from_millis(150),
};
#[cfg(test)]
thread_local! {
    /// Tests share the machine with others, so by default they wait until a list is there.
    static TEST_WAIT: std::cell::Cell<Duration> =
        const { std::cell::Cell::new(Duration::from_secs(30)) };
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct GroupedOptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_crosspost_groups: Option<u32>,
    /// Empty for a plain list of the files under `within`.
    #[serde(default)]
    pub levels: Vec<ThreadLevelSpec>,
    /// Only files in these groups, one inside the other.
    #[serde(default)]
    pub within: Vec<ThreadPathSegment>,
    pub evaluated_at_utc_secs: i64,
    pub timezone_offset_secs: i32,
    /// Whether groups are closed unless `toggled` names them.
    #[serde(default)]
    pub closed: bool,
    /// Paths of the groups whose state differs from `closed`.
    #[serde(default)]
    pub toggled: HashSet<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GroupHeading {
    /// Names the group in every page and revision.
    pub path: Vec<String>,
    pub key: ThreadGroupKey,
    pub value: Option<String>,
    pub set_id: Option<SetId>,
    pub label: String,
    /// The files that share their value with no other file.
    pub single: bool,
    pub file_count: u64,
    pub total_known_bytes: u64,
    /// Of the files whose own size is not known, by the size of their posts.
    pub estimated_bytes: u64,
    /// Files that count in neither.
    pub unknown_size_count: u64,
    pub latest_post_date_utc: Option<i64>,
    pub predicate: Option<MemberExpr>,
    /// The heading stands before this item of the page.
    pub at: usize,
    pub closed: bool,
    /// The group began on an earlier page.
    pub continued: bool,
}

pub struct GroupedPage {
    pub meta: QueryPublicationMeta,
    pub items: Vec<CatalogFileRow>,
    pub headings: Vec<GroupHeading>,
    pub next_cursor: Option<String>,
    pub total: u64,
    /// Groups of the first level.
    pub groups: u64,
    pub total_is_exact: bool,
    /// The list is still being made, and this shows only its newest files, if any. Ask again
    /// for it.
    pub pending: bool,
    /// Sizes of some files are still being added up. Ask again for them.
    pub sizes_pending: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Group {
    /// The group of the first level that this one is in.
    parent: u32,
    /// Canonical key (absent for unknown values and for `single`); holds set title for `ReleaseSet`.
    value: Option<Box<str>>,
    /// Display label override (explicit alias label or preferred sender display name).
    label: Option<Box<str>>,
    set: Option<i64>,
    single: bool,
    files: u64,
    size: Size,
    latest: Option<i64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Size {
    known: u64,
    /// By the posts of the files whose own size is not known.
    estimated: u64,
    /// Files with neither.
    unknown: u64,
}

impl Size {
    fn of(known: Option<i64>, posted: Option<i64>) -> Self {
        Self {
            known: known.unwrap_or(0) as u64,
            estimated: posted.unwrap_or(0) as u64,
            unknown: u64::from(known.or(posted).is_none()),
        }
    }

    fn add(&mut self, other: Self) {
        self.known = self.known.saturating_add(other.known);
        self.estimated = self.estimated.saturating_add(other.estimated);
        self.unknown += other.unknown;
    }

    fn total(self) -> u64 {
        self.known.saturating_add(self.estimated)
    }
}

impl Group {
    fn id(&self) -> String {
        match (&self.value, self.set) {
            _ if self.single => "single".into(),
            (_, Some(set)) => format!("set {set}"),
            (Some(value), _) => format!("={value}"),
            _ => "unknown".into(),
        }
    }

    fn add(&mut self, other: &Self) {
        self.files += other.files;
        self.size.add(other.size);
        self.latest = self.latest.max(other.latest);
    }
}

/// Files that follow each other and have the same groups on every level.
#[derive(Clone, Debug, PartialEq)]
struct Section {
    outer: u32,
    /// Absent when there is no second level or all of its groups hold one file.
    inner: Option<u32>,
    start: usize,
    end: usize,
}

struct GroupedList {
    /// Every file in display order.
    ids: Vec<i64>,
    outer: Vec<Group>,
    inner: Vec<Group>,
    sections: Vec<Section>,
    sizes: SizeProgress,
}

impl Held for GroupedList {
    fn held_bytes(&self) -> usize {
        let groups = self.outer.iter().chain(&self.inner);
        self.ids.held_bytes()
            + self.sizes.held_bytes()
            + self.sections.capacity() * size_of::<Section>()
            + groups
                .map(|g| {
                    size_of::<Group>()
                        + g.value.as_ref().map_or(0, |v| v.len())
                        + g.label.as_ref().map_or(0, |l| l.len())
                })
                .sum::<usize>()
    }
}

/// Whether groups of one file go together under one heading. Their values say little, and
/// a large newsgroup has hundreds of thousands of them.
fn joins_singles(key: ThreadGroupKey) -> bool {
    matches!(
        key,
        ThreadGroupKey::Sender
            | ThreadGroupKey::SubjectPattern
            | ThreadGroupKey::SubjectStart
            | ThreadGroupKey::FilePattern
            | ThreadGroupKey::SetNumber
    )
}

/// The groups of one level while the files are read.
struct Level {
    senders: HashMap<String, (String, Option<String>)>,
    key: ThreadGroupKey,
    aliases: Arc<super::aliases::AliasMap>,
    /// Exact interned maps by parent, avoiding cryptographic hashing and hash collisions.
    /// Split by kind so value lookups borrow `&str` with zero allocation on hit.
    found_value: HashMap<u32, HashMap<Box<str>, u32>>,
    found_set: HashMap<(u32, i64), u32>,
    found_none: HashMap<u32, u32>,
    groups: Vec<Group>,
}

impl Level {
    fn new(key: ThreadGroupKey, aliases: Arc<super::aliases::AliasMap>) -> Self {
        Self {
            key,
            aliases,
            senders: Default::default(),
            found_value: HashMap::new(),
            found_set: HashMap::new(),
            found_none: HashMap::new(),
            groups: Vec::new(),
        }
    }

    /// The number of a group, which is new if no file had it before.
    fn place(&mut self, parent: u32, value: Option<&str>, set: Option<i64>) -> u32 {
        let sender = if self.key == ThreadGroupKey::Sender
            && let Some(raw) = value
        {
            if !self.senders.contains_key(raw) {
                self.senders
                    .insert(raw.to_owned(), super::senders::identity(raw));
            }
            self.senders.get(raw)
        } else {
            None
        };
        let alias_key = Grouping::from(self.key)
            .alias_key()
            .filter(|ak| self.aliases.has_aliases_for(ak));
        let raw_value = sender.map(|(key, _)| key.as_str()).or(value);
        let value = match (alias_key, raw_value) {
            (Some(ak), Some(v)) => Some(self.aliases.canonical(ak, v)),
            _ => raw_value,
        };
        let groups = &mut self.groups;
        let index = match (set, value) {
            (Some(set_id), _) => *self.found_set.entry((parent, set_id)).or_insert_with(|| {
                groups.push(Group {
                    parent,
                    set: Some(set_id),
                    ..Group::default()
                });
                groups.len() as u32 - 1
            }),
            (None, Some(v)) => {
                let by_val = self.found_value.entry(parent).or_default();
                if let Some(&idx) = by_val.get(v) {
                    idx
                } else {
                    let idx = groups.len() as u32;
                    groups.push(Group {
                        parent,
                        value: Some(Box::from(v)),
                        set: None,
                        ..Group::default()
                    });
                    by_val.insert(Box::from(v), idx);
                    idx
                }
            }
            (None, None) => *self.found_none.entry(parent).or_insert_with(|| {
                groups.push(Group {
                    parent,
                    set: None,
                    ..Group::default()
                });
                groups.len() as u32 - 1
            }),
        };
        // Keep `group.value` as the canonical key; store display overrides in `group.label`.
        if let (Some(ak), Some(canon)) = (alias_key, value)
            && let Some(explicit) = self.aliases.label(ak, canon)
        {
            groups[index as usize].label = Some(explicit.into());
        } else if let Some((key, label)) = sender {
            // Choose only among names seen under this parent.
            let canon = match alias_key {
                Some(ak) => self.aliases.canonical(ak, key),
                None => key.as_str(),
            };
            let display = &mut groups[index as usize].label;
            match (display.as_deref(), label.as_deref()) {
                (None, Some(name)) => *display = Some(name.into()),
                (Some(old), Some(name)) if old == key || old == canon || name < old => {
                    *display = Some(name.into())
                }
                _ => {}
            }
        }
        index
    }

    /// Adds a file to a group that has this value.
    fn add(&mut self, index: u32, value: Option<&str>, (size, posted): (Size, Option<i64>)) {
        let group = &mut self.groups[index as usize];
        group.files += 1;
        group.size.add(size);
        group.latest = group.latest.max(posted);
        if group.value.is_none() && (group.files > 1 || !joins_singles(self.key)) {
            group.value = value.map(Into::into);
        }
    }

    fn put(
        &mut self,
        parent: u32,
        value: Option<&str>,
        set: Option<i64>,
        file: (Size, Option<i64>),
    ) -> u32 {
        let index = self.place(parent, value, set);
        self.add(index, value, file);
        index
    }

    /// Joins the groups of one file that have the same parent. Returns the new number of each group.
    fn join_singles(&mut self) -> Vec<u32> {
        let old = std::mem::take(&mut self.groups);
        self.found_value = HashMap::new();
        self.found_set = HashMap::new();
        self.found_none = HashMap::new();
        let mut singles: HashMap<u32, u32> = HashMap::new();
        old.into_iter()
            .map(|group| {
                if group.files > 1 || !joins_singles(self.key) {
                    self.groups.push(group);
                    return self.groups.len() as u32 - 1;
                }
                let groups = &mut self.groups;
                let at = *singles.entry(group.parent).or_insert_with(|| {
                    groups.push(Group {
                        parent: group.parent,
                        single: true,
                        ..Group::default()
                    });
                    groups.len() as u32 - 1
                });
                groups[at as usize].add(&group);
                at
            })
            .collect()
    }

    /// The place of each group in the display order, for groups of one parent.
    fn compare(&self, level: &ThreadLevelSpec, a: &Group, b: &Group) -> Ordering {
        let order = match level.sort_by {
            ThreadSortBy::Count => BucketOrder::Files,
            ThreadSortBy::Label => BucketOrder::Label,
            ThreadSortBy::LatestDate => BucketOrder::Latest,
            ThreadSortBy::TotalBytes => BucketOrder::Bytes,
        };
        let turned = |known: Ordering| match level.direction {
            SortDirection::Desc => known.reverse(),
            SortDirection::Asc => known,
        };
        // "100MB-1GB" comes after "1-10MB".
        let ranges = Grouping::from(self.key).ranges(0);
        let rank = |g: &Group| {
            let value = g.value.as_deref()?;
            ranges.iter().position(|(label, _)| *label == value)
        };
        let ranged = matches!(
            self.key,
            ThreadGroupKey::AgeBucket
                | ThreadGroupKey::SizeBucket
                | ThreadGroupKey::ResolutionBucket
                | ThreadGroupKey::DurationBucket
        );
        a.single
            .cmp(&b.single)
            .then_with(|| match order {
                BucketOrder::Files => turned(a.files.cmp(&b.files)),
                BucketOrder::Bytes => turned(a.size.total().cmp(&b.size.total())),
                BucketOrder::Latest => (a.latest.is_none().cmp(&b.latest.is_none()))
                    .then_with(|| turned(a.latest.cmp(&b.latest))),
                BucketOrder::Label => {
                    fn text(g: &Group) -> Option<&str> {
                        g.label.as_deref().or(g.value.as_deref())
                    }
                    let (at, bt) = (text(a), text(b));
                    (at.is_none().cmp(&bt.is_none())).then_with(|| {
                        turned(if ranged {
                            rank(a).cmp(&rank(b))
                        } else {
                            at.cmp(&bt)
                        })
                    })
                }
            })
            .then_with(|| a.value.is_none().cmp(&b.value.is_none()))
            .then_with(|| a.value.cmp(&b.value))
            .then_with(|| a.set.cmp(&b.set))
    }
}

/// `["b","a"]` as `a, b`.
fn joined(
    list: &str,
    newsgroups: Option<&NamedNewsgroups>,
    aliases: Option<(&super::aliases::AliasMap, &str)>,
) -> Result<Option<String>, ContractError> {
    let mut values: Vec<String> = serde_json::from_str(list).map_err(persistence)?;
    if let Some(newsgroups) = newsgroups {
        values = newsgroups.keep(values);
    }
    if let Some((aliases, ak)) = aliases {
        for v in &mut values {
            let c = aliases.canonical(ak, v);
            if c != v.as_str() {
                *v = c.to_owned();
            }
        }
    }
    values.sort();
    values.dedup();
    Ok((!values.is_empty()).then(|| values.join(", ")))
}

fn is_list(key: ThreadGroupKey) -> bool {
    matches!(key, ThreadGroupKey::GroupName | ThreadGroupKey::SetTag)
}

struct Row {
    outer: u32,
    inner: u32,
    order: i64,
    id: i64,
}

/// Sorting by a number is much cheaper here than in the database.
fn number_order(sort: &[SortKey]) -> Option<(&'static str, bool, bool)> {
    match sort {
        [] => Some(("NULL", false, false)),
        [key] => {
            let column = match key.field {
                AttributeKey::PostDateUtc => "f.post_date_utc",
                AttributeKey::SizeBytes => "f.known_bytes",
                _ => return None,
            };
            Some((
                column,
                key.direction == SortDirection::Desc,
                key.null_ordering == NullOrdering::UnknownFirst,
            ))
        }
        _ => None,
    }
}

fn check_count(files: usize) -> Result<(), ContractError> {
    if files > MAX_FILES {
        return Err(ContractError::InvalidQuery(
            "too many files to group; choose one newsgroup or add a filter".into(),
        ));
    }
    Ok(())
}

/// The place of a file in the order of a number, see [`number_order`].
fn place_by(number: Option<i64>, descending: bool, nulls_first: bool) -> i64 {
    match number {
        Some(n) if descending => !n,
        Some(n) => n,
        None if nulls_first => i64::MIN,
        None => i64::MAX,
    }
}

/// The list of all files of the population.
fn build_all(
    db: &Connection,
    index: &FileIndex,
    spec: &PopulationSpec,
    levels: &[ThreadLevelSpec],
    sort: &[SortKey],
    mut sizer: Sizer<'_>,
) -> Result<GroupedList, ContractError> {
    if let Some((_, descending, nulls_first)) = number_order(sort)
        && let Some(list) = spec.listed(db, index)?
    {
        let aliases = Arc::new(super::aliases::AliasMap::load(db)?);
        let by = sort.first().map(|key| key.field);
        let mut found: Vec<Level> = levels
            .iter()
            .map(|l| Level::new(l.key, Arc::clone(&aliases)))
            .collect();
        let mut files: Vec<Row> = Vec::new();
        let keys: Vec<Grouping> = levels.iter().map(|l| l.key.into()).collect();
        let in_sets = levels
            .last()
            .is_some_and(|l| l.key == ThreadGroupKey::ReleaseSet);
        let mut add = |part: IndexedFiles| {
            check_count(files.len() + part.files.len())?;
            // The numbers of the groups by their parent and the place of their value here.
            let mut places: [HashMap<(u32, u32), u32>; MAX_LEVELS] = Default::default();
            for file in part.files {
                let mut path = [0u32; MAX_LEVELS];
                for (at, level) in found.iter_mut().enumerate() {
                    let parent = if at == 0 { 0 } else { path[at - 1] };
                    let own = file.groups[at];
                    let (value, set) = &part.levels[at][own as usize];
                    let value = value.as_deref();
                    path[at] = *(places[at].entry((parent, own)))
                        .or_insert_with(|| level.place(parent, value, *set));
                    level.add(
                        path[at],
                        value,
                        (Size::of(file.bytes, file.posted), file.date),
                    );
                }
                let number = match by {
                    Some(AttributeKey::PostDateUtc) => file.date,
                    Some(AttributeKey::SizeBytes) => file.bytes,
                    _ => None,
                };
                files.push(Row {
                    outer: path[0],
                    inner: path[1],
                    order: match file.ordinal {
                        Some(ordinal) if in_sets => ordinal,
                        _ => place_by(number, descending, nulls_first),
                    },
                    id: file.id,
                });
            }
            Ok(())
        };
        if list.files(&keys, &mut sizer, &mut add)? {
            return arrange(files, found, levels, sizer.progress);
        }
    }
    build(db, spec.cheapest(db)?, levels, sort, sizer)
}

fn build(
    db: &Connection,
    (mut pop, source): (Population, String),
    levels: &[ThreadLevelSpec],
    sort: &[SortKey],
    mut sizer: Sizer<'_>,
) -> Result<GroupedList, ContractError> {
    let mut keys = String::new();
    for level in levels {
        keys.push(',');
        keys.push_str(&match level.key {
            // A file in several sets is listed in the oldest one.
            ThreadGroupKey::ReleaseSet => {
                "(SELECT json_array(m.set_id,coalesce(m.title,'Set '||m.set_id),m.ordinal)
                  FROM visible_members m WHERE m.file_id=f.file_id ORDER BY m.set_id LIMIT 1)"
                    .to_owned()
            }
            key => pop.key_expression(key.into()),
        });
    }
    let number = number_order(sort);
    let (order_column, order_by) = match number {
        Some((column, ..)) => (column, String::new()),
        None => (
            "NULL",
            format!("ORDER BY {}", crate::query::file_order(sort, "f.file_id")),
        ),
    };
    let sql = format!(
        "{} SELECT counted_as_read(f.file_id),f.known_bytes,f.post_date_utc,{order_column}{keys} FROM {source} f {order_by}",
        pop.sql
    );
    let aliases = Arc::new(super::aliases::AliasMap::load(db)?);
    let newsgroups = (levels.iter().any(|l| l.key == ThreadGroupKey::GroupName))
        .then(|| pop.newsgroups.read(db, &aliases))
        .transpose()?;
    let mut found: Vec<Level> = levels
        .iter()
        .map(|l| Level::new(l.key, Arc::clone(&aliases)))
        .collect();
    let mut files: Vec<Row> = Vec::new();
    let mut stmt = db.prepare(&sql).map_err(persistence)?;
    let mut rows = stmt
        .query(params_from_iter(&pop.args))
        .map_err(persistence)?;
    while let Some(row) = rows.next().map_err(persistence)? {
        check_count(files.len() + 1)?;
        let id = row.get(0).map_err(persistence)?;
        let size = match row.get(1).map_err(persistence)? {
            Some(known) => Size::of(Some(known), None),
            None => Size::of(None, sizer.size(id)?),
        };
        let posted = row.get(2).map_err(persistence)?;
        let sorted: Option<i64> = row.get(3).map_err(persistence)?;
        let mut order = match number {
            None => files.len() as i64,
            Some((_, descending, nulls_first)) => place_by(sorted, descending, nulls_first),
        };
        let mut path = [0u32; MAX_LEVELS];
        for (index, level) in found.iter_mut().enumerate() {
            let value = row
                .get_ref(index + 4)
                .and_then(|v| Ok(v.as_str_or_null()?))
                .map_err(persistence)?;
            let parent = if index == 0 { 0 } else { path[index - 1] };
            path[index] = match level.key {
                ThreadGroupKey::ReleaseSet => {
                    let set: Option<(i64, String, i64)> = value
                        .map(serde_json::from_str)
                        .transpose()
                        .map_err(persistence)?;
                    if let Some((_, _, ordinal)) = &set
                        && index + 1 == levels.len()
                    {
                        // The files of a set stay in its own sequence.
                        order = *ordinal;
                    }
                    let set = set.as_ref();
                    level.put(
                        parent,
                        set.map(|s| s.1.as_str()),
                        set.map(|s| s.0),
                        (size, posted),
                    )
                }
                key if is_list(key) => {
                    let only = (newsgroups.as_ref()).filter(|_| key == ThreadGroupKey::GroupName);
                    let alias = Grouping::from(key)
                        .alias_key()
                        .filter(|ak| aliases.has_aliases_for(ak))
                        .map(|ak| (aliases.as_ref(), ak));
                    let value = value
                        .map(|list| joined(list, only, alias))
                        .transpose()?
                        .flatten();
                    level.put(parent, value.as_deref(), None, (size, posted))
                }
                _ => level.put(parent, value, None, (size, posted)),
            };
        }
        files.push(Row {
            outer: path[0],
            inner: path[1],
            order,
            id,
        });
    }
    drop(rows);
    list_jobs::arrange();
    arrange(files, found, levels, sizer.progress)
}

/// Sorts the groups and then the files, and notes where each group begins.
fn arrange(
    mut files: Vec<Row>,
    mut found: Vec<Level>,
    levels: &[ThreadLevelSpec],
    sizes: SizeProgress,
) -> Result<GroupedList, ContractError> {
    let mut second = (found.len() > 1).then(|| found.remove(1));
    let mut first = found.pop();
    // The place of each group in the display order, by its number while reading.
    let mut places: [Vec<u32>; MAX_LEVELS] = [Vec::new(), Vec::new()];
    let sorted = |level: &mut Level, spec: &ThreadLevelSpec| -> Vec<u32> {
        let mut order: Vec<u32> = (0..level.groups.len() as u32).collect();
        order.sort_by(|&a, &b| {
            let (a, b) = (&level.groups[a as usize], &level.groups[b as usize]);
            (a.parent.cmp(&b.parent)).then_with(|| level.compare(spec, a, b))
        });
        let mut place = vec![0; order.len()];
        let mut groups = Vec::with_capacity(order.len());
        for (to, &from) in order.iter().enumerate() {
            place[from as usize] = to as u32;
            groups.push(std::mem::take(&mut level.groups[from as usize]));
        }
        level.groups = groups;
        place
    };
    if let Some(level) = &mut first {
        let merged = level.join_singles();
        let place = sorted(level, &levels[0]);
        places[0] = merged.iter().map(|&m| place[m as usize]).collect();
    }
    if let (Some(level), Some(first)) = (&mut second, &first) {
        for group in &mut level.groups {
            group.parent = places[0][group.parent as usize];
        }
        let merged = level.join_singles();
        let place = sorted(level, &levels[1]);
        places[1] = merged.iter().map(|&m| place[m as usize]).collect();
        debug_assert!(
            level
                .groups
                .iter()
                .all(|g| (g.parent as usize) < first.groups.len())
        );
    }
    for file in &mut files {
        file.outer = places[0].get(file.outer as usize).copied().unwrap_or(0);
        // Files that are alone on the first level have no second one.
        file.inner = match first.as_ref().map(|l| &l.groups[file.outer as usize]) {
            Some(group) if group.single => 0,
            _ => places[1].get(file.inner as usize).copied().unwrap_or(0),
        };
    }
    files.sort_unstable_by_key(|f| (f.outer, f.inner, f.order, f.id));
    let outer = first.map(|l| l.groups).unwrap_or_default();
    let inner = second.map(|l| l.groups).unwrap_or_default();
    let mut sections: Vec<Section> = Vec::new();
    for (index, file) in files.iter().enumerate() {
        let nested = inner
            .get(file.inner as usize)
            // A heading that repeats the one above it says nothing.
            .filter(|g| !(g.single && g.files == outer[file.outer as usize].files))
            .filter(|_| !outer[file.outer as usize].single)
            .map(|_| file.inner);
        match sections.last_mut() {
            Some(last) if last.outer == file.outer && last.inner == nested => last.end = index + 1,
            _ => sections.push(Section {
                outer: file.outer,
                inner: nested,
                start: index,
                end: index + 1,
            }),
        }
    }
    let ids = files.into_iter().map(|f| f.id).collect();
    Ok(GroupedList {
        ids,
        outer,
        inner,
        sections,
        sizes,
    })
}

/// What a page shows of the list, before the files are read.
struct Slice {
    /// Every entry: a file, or the first file of a closed group with that group.
    entries: Vec<(i64, Option<Closed>)>,
    /// The section of each entry.
    sections: Vec<usize>,
    /// Whether the page begins inside a group of each level.
    continued: [bool; MAX_LEVELS],
    more: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Closed {
    Outer,
    Inner,
}

impl GroupedList {
    fn path(&self, section: &Section, level: usize) -> Vec<String> {
        let mut path = vec![self.outer[section.outer as usize].id()];
        if level > 0
            && let Some(inner) = section.inner
        {
            path.push(self.inner[inner as usize].id());
        }
        path
    }

    fn closed(&self, section: &Section, options: &GroupedOptions) -> Option<Closed> {
        if self.outer.is_empty() {
            return None;
        }
        let is = |level| options.closed != options.toggled.contains(&self.path(section, level));
        if is(0) {
            Some(Closed::Outer)
        } else if section.inner.is_some() && is(1) {
            Some(Closed::Inner)
        } else {
            None
        }
    }

    /// The section after the closed group that this section is in.
    fn past(&self, index: usize, closed: Closed) -> usize {
        match closed {
            Closed::Inner => index + 1,
            Closed::Outer => {
                let outer = self.sections[index].outer;
                index + self.sections[index..].partition_point(|s| s.outer == outer)
            }
        }
    }

    /// The section and the file after the entry that begins with `id`.
    fn after(&self, id: i64, options: &GroupedOptions) -> Option<(usize, usize)> {
        let at = self.ids.iter().position(|&other| other == id)?;
        let index = self.sections.partition_point(|s| s.end <= at);
        Some(match self.closed(&self.sections[index], options) {
            Some(closed) => {
                let next = self.past(index, closed);
                (
                    next,
                    self.sections.get(next).map_or(self.ids.len(), |s| s.start),
                )
            }
            None if at + 1 == self.sections[index].end => (index + 1, at + 1),
            None => (index, at + 1),
        })
    }

    /// The section and the file after this many entries.
    fn skip(&self, mut entries: usize, options: &GroupedOptions) -> (usize, usize) {
        let mut index = 0;
        while let Some(section) = self.sections.get(index) {
            let (size, next) = match self.closed(section, options) {
                Some(closed) => (1, self.past(index, closed)),
                None => (section.end - section.start, index + 1),
            };
            if entries < size {
                return (index, section.start + entries);
            }
            entries -= size;
            index = next;
        }
        (index, self.ids.len())
    }

    fn slice(
        &self,
        (mut index, mut file): (usize, usize),
        limit: usize,
        options: &GroupedOptions,
    ) -> Slice {
        let begins = self.sections.get(index).map(|s| {
            let inside = file > s.start;
            let first = index == 0 || self.sections[index - 1].outer != s.outer;
            [inside || !first, inside]
        });
        let mut slice = Slice {
            entries: Vec::with_capacity(limit),
            sections: Vec::with_capacity(limit),
            continued: begins.unwrap_or_default(),
            more: false,
        };
        while let Some(section) = self.sections.get(index) {
            let left = limit - slice.entries.len();
            if left == 0 {
                slice.more = true;
                break;
            }
            if let Some(closed) = self.closed(section, options) {
                slice.entries.push((self.ids[section.start], Some(closed)));
                slice.sections.push(index);
                index = self.past(index, closed);
            } else {
                let from = file.max(section.start);
                let until = section.end.min(from + left);
                for &id in &self.ids[from..until] {
                    slice.entries.push((id, None));
                    slice.sections.push(index);
                }
                if until < section.end {
                    slice.more = true;
                    break;
                }
                index += 1;
            }
            file = 0;
        }
        slice
    }
}

/// `revision:policy:id:entries`, where `id` begins the last entry shown.
struct ListCursor {
    revision: i64,
    policy: i64,
    id: i64,
    entries: usize,
}

impl ListCursor {
    fn parse(text: &str) -> Result<Self, ContractError> {
        let invalid = || ContractError::InvalidQuery("invalid pagination cursor".into());
        let parts: Vec<_> = text
            .strip_prefix('g')
            .ok_or_else(invalid)?
            .split(':')
            .collect();
        let [revision, policy, id, entries] = parts[..] else {
            return Err(invalid());
        };
        Ok(Self {
            revision: revision.parse().map_err(|_| invalid())?,
            policy: policy.parse().map_err(|_| invalid())?,
            id: id.parse().map_err(|_| invalid())?,
            entries: entries.parse().map_err(|_| invalid())?,
        })
    }

    fn format(meta: &QueryPublicationMeta, id: i64, entries: usize) -> String {
        format!(
            "g{}:{}:{id}:{entries}",
            meta.catalog_revision, meta.policy_generation
        )
    }
}

fn check(options: &GroupedOptions) -> Result<(), ContractError> {
    crate::query::validate_crosspost_limit(options.max_crosspost_groups)?;
    let repeated = matches!(&options.levels[..], [a, b] if a.key == b.key);
    if options.levels.len() > MAX_LEVELS || repeated {
        return Err(ContractError::InvalidQuery(format!(
            "group by at most {MAX_LEVELS} different attributes"
        )));
    }
    super::threaded::check_path(&options.within)
}

struct Found {
    list: Arc<GroupedList>,
    /// Holds only the newest files.
    partial: bool,
    /// About how many files the query finds, while the list is partial.
    files: u64,
    /// Whether it was made from the current revision.
    exact: bool,
    sizes_pending: bool,
}

impl SqliteCatalog {
    #[allow(clippy::type_complexity)]
    fn grouped_list(
        &self,
        req: &FileBrowseRequest<'_>,
        options: &GroupedOptions,
        look: bool,
    ) -> Result<(PopulationSpec, QueryPublicationMeta, Option<Found>), ContractError> {
        check(options)?;
        let (mut spec, size, meta, alias_gen) = {
            let reader = self.checkout_reader()?;
            let (spec, size, meta) = self.browse_spec(&reader, req)?;
            let alias_gen = super::aliases::read_alias_generation(&reader)?;
            (spec, size, meta, alias_gen)
        };
        limit(&mut spec, options);
        let detail = format!("{:?}|{:?}|a={alias_gen}", options.levels, req.ast.sort_keys);
        let key = spec.key("grouped-list", &detail, meta.policy_generation);
        let (owned, levels, sort) = (
            spec.clone(),
            options.levels.clone(),
            req.ast.sort_keys.clone(),
        );
        let generation = meta.policy_generation;
        for key in &sort {
            // Rejects what cannot be sorted by before the work begins.
            let _ = group_scalar(key.field);
        }
        let sizes = Arc::clone(&self.posted_sizes);
        let index = Arc::clone(&self.file_index);
        let (rank, wait) = if size.files <= SMALL {
            (Rank::Small, LIST_WAIT.small)
        } else {
            (Rank::List, LIST_WAIT.large)
        };
        #[cfg(test)]
        let wait = wait.max(TEST_WAIT.get());
        let wait = self.aggregates.patience(&key, index.patience(wait));
        let found = self
            .aggregates
            .get(key, rank, meta.clone(), wait, move |db| {
                let current = publication(db).map_err(persistence)?;
                if current.policy_generation != generation
                    || super::aliases::read_alias_generation(db)? != alias_gen
                {
                    return Err(ContractError::StaleRevision);
                }
                let mut fresh_spec = owned.clone();
                fresh_spec.rules = crate::policies::inline_rules(db)?;
                let sizer = Sizer::hurried(db, &sizes)?;
                build_all(db, &index, &fresh_spec, &levels, &sort, sizer)
            })?;
        let found = match found {
            Some(found) => Some(Found {
                sizes_pending: if options.levels.is_empty() {
                    false
                } else {
                    self.sizes_pending(&spec, &meta, &key, &found.value.sizes)?
                },
                exact: found.meta.catalog_revision == meta.catalog_revision,
                partial: false,
                files: 0,
                list: found.value,
            }),
            None if look => {
                let look = self.first_look(&key, |db| {
                    let (files, complete) = if self.file_index.is_ready()
                        && let Some(list) = spec.indexed(db, &self.file_index, false)?
                    {
                        let ids = list.sample_files(
                            if cfg!(test) { 100 } else { 10_000 },
                            Duration::from_millis(400),
                        )?;
                        let done = ids.len() < if cfg!(test) { 100 } else { 10_000 };
                        (ids, done)
                    } else {
                        spec.newest(db)?
                    };
                    let files = spec.among_with_aliases(db, &files)?;
                    let sizer = Sizer::brief(db, &self.posted_sizes);
                    let list = build(db, files, &options.levels, &req.ast.sort_keys, sizer)?;
                    Ok(Look {
                        list: Arc::new(list),
                        complete,
                    })
                })?;
                // The whole list may be there by now. Then nobody has to see it replace a part.
                match self
                    .aggregates
                    .snapshot::<GroupedList>(&key, meta.catalog_revision)
                {
                    Some(found) => Some(Found {
                        sizes_pending: if options.levels.is_empty() {
                            false
                        } else {
                            self.sizes_pending(&spec, &meta, &key, &found.value.sizes)?
                        },
                        exact: true,
                        partial: false,
                        files: 0,
                        list: found.value,
                    }),
                    None => Some(Found {
                        list: look.list.clone(),
                        exact: false,
                        partial: !look.complete,
                        files: size.files,
                        sizes_pending: !options.levels.is_empty()
                            && look.complete
                            && !look.list.sizes.is_complete(),
                    }),
                }
            }
            None => None,
        };
        Ok((spec, meta, found))
    }

    /// One page of a grouped list. A page holds as many files and closed groups as the
    /// query's page size.
    pub fn browse_grouped(
        &self,
        req: FileBrowseRequest<'_>,
        options: &GroupedOptions,
    ) -> Result<GroupedPage, ContractError> {
        let cursor = req
            .cursor
            .filter(|c| !c.is_empty())
            .map(ListCursor::parse)
            .transpose()?;
        let (spec, _, found) = self.grouped_list(&req, options, true)?;
        let reader = self.checkout_reader()?;
        let tx = reader.unchecked_transaction().map_err(persistence)?;
        let meta = publication(&tx).map_err(persistence)?;
        if let Some(cursor) = &cursor
            && (cursor.policy != meta.policy_generation || cursor.revision > meta.catalog_revision)
        {
            return Err(ContractError::StaleRevision);
        }
        let Some(Found {
            list,
            exact,
            partial,
            files,
            sizes_pending,
        }) = found
        else {
            return Ok(GroupedPage {
                next_cursor: Some(
                    req.cursor
                        .filter(|c| !c.is_empty())
                        .map_or_else(|| ListCursor::format(&meta, 0, 0), str::to_owned),
                ),
                meta,
                items: Vec::new(),
                headings: Vec::new(),
                total: 0,
                groups: 0,
                total_is_exact: false,
                pending: true,
                sizes_pending: false,
            });
        };
        let (start, shown) = match &cursor {
            None => ((0, 0), 0),
            Some(c) => (
                list.after(c.id, options)
                    .unwrap_or_else(|| list.skip(c.entries, options)),
                c.entries,
            ),
        };
        let slice = list.slice(start, req.ast.page_size as usize, options);
        let next_cursor = slice
            .entries
            .last()
            .filter(|_| slice.more)
            .map(|(id, _)| ListCursor::format(&meta, *id, shown + slice.entries.len()));
        // The list can be older than the catalog. Leave out what no longer belongs to it.
        let wanted: Vec<i64> = (slice.entries.iter())
            .filter(|(_, closed)| closed.is_none())
            .map(|(id, _)| *id)
            .collect();
        let aliases = super::aliases::AliasMap::load(&tx)?;
        let kept = spec.keep(&tx, &wanted)?;
        let mut ids = Vec::with_capacity(wanted.len());
        let mut headings: Vec<GroupHeading> = Vec::new();
        let mut last: [Option<u32>; MAX_LEVELS] = [None; MAX_LEVELS];
        for ((id, closed), &index) in slice.entries.iter().zip(&slice.sections) {
            if closed.is_none() && !kept.contains(id) {
                continue;
            }
            let section = &list.sections[index];
            let on_page = |level| index == slice.sections[0] && slice.continued[level];
            let mut head = |level: usize, group: &Group, closed: bool, continued: bool| {
                headings.push(heading(
                    options,
                    &spec,
                    &aliases,
                    list.path(section, level),
                    level,
                    group,
                    (ids.len(), closed, continued),
                ));
            };
            if !list.outer.is_empty() && last[0] != Some(section.outer) {
                last = [Some(section.outer), None];
                let group = &list.outer[section.outer as usize];
                head(0, group, *closed == Some(Closed::Outer), on_page(0));
            }
            if let Some(inner) = section.inner
                && *closed != Some(Closed::Outer)
                && last[1] != Some(inner)
            {
                last[1] = Some(inner);
                let group = &list.inner[inner as usize];
                head(1, group, *closed == Some(Closed::Inner), on_page(1));
            }
            if closed.is_none() {
                ids.push(*id);
            }
        }
        Ok(GroupedPage {
            items: file_rows(&tx, &ids)?,
            meta,
            headings,
            next_cursor,
            total: if partial {
                files.max(list.ids.len() as u64)
            } else {
                list.ids.len() as u64
            },
            groups: list.outer.len() as u64,
            total_is_exact: exact,
            pending: partial,
            sizes_pending,
        })
    }

    /// The files of the groups in `within`, read at once and without counting anything.
    fn files_within(
        &self,
        req: &FileBrowseRequest<'_>,
        options: &GroupedOptions,
    ) -> Result<Vec<FileId>, ContractError> {
        check(options)?;
        let reader = self.checkout_reader()?;
        let tx = reader.unchecked_transaction().map_err(persistence)?;
        let (mut spec, ..) = self.browse_spec(&tx, req)?;
        limit(&mut spec, options);
        let (pop, source) = spec.cheapest(&tx)?;
        let sql = format!(
            "{} SELECT f.file_id FROM {source} f ORDER BY {} LIMIT {}",
            pop.sql,
            crate::query::file_order(&req.ast.sort_keys, "f.file_id"),
            super::MAX_SET_FILES + 1
        );
        let ids: Vec<i64> = tx
            .prepare(&sql)
            .and_then(|mut found| {
                found
                    .query_map(params_from_iter(&pop.args), |r| r.get(0))?
                    .collect()
            })
            .map_err(persistence)?;
        check_size(&ids)?;
        Ok(ids.into_iter().map(FileId).collect())
    }

    /// Fast, bounded preview of up to `limit` newest files in a query or group without
    /// queueing behind slow full-grouping jobs.
    pub fn quick_preview_files(
        &self,
        req: FileBrowseRequest<'_>,
        options: Option<&GroupedOptions>,
        group: &[String],
        limit: usize,
    ) -> Result<(QueryPublicationMeta, Vec<CatalogFileRow>, bool), ContractError> {
        if let Some(opts) = options {
            check(opts)?;
        }
        let limit = limit.clamp(1, 12);
        let want = limit + 1;
        let reader = self.checkout_reader()?;
        let tx = reader.unchecked_transaction().map_err(persistence)?;
        let (mut spec, size, meta) = self.browse_spec(&tx, &req)?;
        let alias_gen = super::aliases::read_alias_generation(&tx)?;
        if let Some(opts) = options {
            self::limit(&mut spec, opts);
        }

        // Path A: reuse an already-cached grouped list for a specific heading path.
        if let Some(opts) = options
            && !group.is_empty()
            && !opts.levels.is_empty()
        {
            let detail = format!("{:?}|{:?}|a={alias_gen}", opts.levels, req.ast.sort_keys);
            let key = spec.key("grouped-list", &detail, meta.policy_generation);
            if let Some(found) = self
                .aggregates
                .snapshot::<GroupedList>(&key, meta.catalog_revision)
            {
                let mut candidates = Vec::with_capacity(want * 2);
                for section in &found.value.sections {
                    if found.value.path(section, group.len() - 1) == group {
                        for &id in &found.value.ids[section.start..section.end] {
                            candidates.push(id);
                            if candidates.len() >= want * 2 {
                                break;
                            }
                        }
                    }
                    if candidates.len() >= want * 2 {
                        break;
                    }
                }
                let kept = spec.keep(&tx, &candidates)?;
                let mut ids: Vec<i64> = candidates
                    .into_iter()
                    .filter(|id| kept.contains(id))
                    .collect();
                let has_more = ids.len() > limit;
                ids.truncate(limit);
                let items = file_rows(&tx, &ids)?;
                return Ok((meta, items, has_more));
            }
        }

        // Path B: FileIndex reverse early-exit scan (skips POSTED blobs, stops at `want`).
        let budget = Duration::from_millis(1500);
        if self.file_index.is_ready()
            && let Some(list) = spec.indexed(&tx, &self.file_index, false)?
        {
            let mut ids = list.sample_files(want, budget)?;
            let has_more = ids.len() > limit;
            ids.truncate(limit);
            let items = file_rows(&tx, &ids)?;
            return Ok((meta, items, has_more));
        }

        // Path C: SQL fast fallback (few-senders index or newest-first walk).
        let mut ids = if let Some(files) =
            spec.few_with_dict(&tx, Some(&self.file_index.sender_dict))?
        {
            let (pop, source) = spec.among_with_aliases(&tx, &files)?;
            let sql = format!(
                "{} SELECT f.file_id FROM {source} f ORDER BY f.post_date_utc DESC, f.file_id DESC LIMIT {}",
                pop.sql, want
            );
            tx.prepare(&sql)
                .and_then(|mut q| {
                    q.query_map(params_from_iter(&pop.args), |r| r.get(0))?
                        .collect::<rusqlite::Result<Vec<i64>>>()
                })
                .map_err(persistence)?
        } else {
            let candidates = spec.candidates(&tx, true, Some(&self.file_index.sender_dict))?;
            let walk = super::browse::Walk {
                index: super::browse::WalkIndex::GroupDate,
                descending: true,
                nulls_first: false,
            };
            spec.walk(&tx, &size, &walk, candidates.as_ref(), None, want, budget)?
                .ids
        };
        let has_more = ids.len() > limit;
        ids.truncate(limit);
        let items = file_rows(&tx, &ids)?;
        Ok((meta, items, has_more))
    }

    /// The files of one group in display order, for actions on the whole group. `None` while
    /// the list is still being made.
    pub fn grouped_files(
        &self,
        req: FileBrowseRequest<'_>,
        options: &GroupedOptions,
        group: &[String],
    ) -> Result<Option<Vec<FileId>>, ContractError> {
        if options.levels.is_empty() {
            return self.files_within(&req, options).map(Some);
        }
        let (spec, _, found) = self.grouped_list(&req, options, false)?;
        let Some(Found { list, .. }) = found else {
            return Ok(None);
        };
        let mut ids = Vec::new();
        for section in &list.sections {
            if group.is_empty() || list.path(section, group.len() - 1) == group {
                ids.extend_from_slice(&list.ids[section.start..section.end]);
            }
            check_size(&ids)?;
        }
        let reader = self.checkout_reader()?;
        let kept = spec.keep(&reader, &ids)?;
        ids.retain(|id| kept.contains(id));
        Ok(Some(ids.into_iter().map(FileId).collect()))
    }

    /// Streams all file IDs matching `req` (and optional `options` / `group` path) into a
    /// durable staging manifest in chunks of 2,000, with no 100k hard cap.
    ///
    /// Rejects stale `(catalog_revision, policy_generation, alias_generation)` expectations
    /// with [`ContractError::StaleRevision`] before starting and again before finalizing.
    #[allow(clippy::too_many_arguments)]
    pub fn build_selection_manifest_from_query(
        &self,
        action_kind: &str,
        req: FileBrowseRequest<'_>,
        options: Option<&GroupedOptions>,
        group: &[String],
        expected_catalog_revision: Option<i64>,
        expected_policy_generation: Option<i64>,
        expected_alias_generation: Option<i64>,
        should_stop: impl Fn() -> bool,
        on_progress: impl Fn(u64, Option<u64>),
    ) -> Result<SelectionFromQueryResult, ContractError> {
        if let Some(opts) = options {
            check(opts)?;
        }
        let (spec, start_meta, start_alias_gen) = {
            let reader = self.checkout_reader()?;
            let tx = reader.unchecked_transaction().map_err(persistence)?;
            let (mut spec, _, meta) = self.browse_spec(&tx, &req)?;
            let alias_gen = super::aliases::read_alias_generation(&tx)?;
            if let Some(exp) = expected_catalog_revision
                && exp != meta.catalog_revision
            {
                return Err(ContractError::StaleRevision);
            }
            if let Some(exp) = expected_policy_generation
                && exp != meta.policy_generation
            {
                return Err(ContractError::StaleRevision);
            }
            if let Some(exp) = expected_alias_generation
                && exp != alias_gen
            {
                return Err(ContractError::StaleRevision);
            }
            if let Some(opts) = options {
                limit(&mut spec, opts);
            }
            (spec, meta, alias_gen)
        };

        let manifest_id = self.begin_staging_manifest(
            action_kind,
            start_meta.catalog_revision,
            start_meta.policy_generation,
        )?;

        let result = (|| -> Result<SelectionFromQueryResult, ContractError> {
            const CHUNK: usize = 2_000;
            let mut hasher = blake3::Hasher::new();
            let mut total_files = 0u64;
            let mut known_bytes = 0u64;
            let mut unknown_size_count = 0u64;

            // If targeting a specific grouped-list heading path, wait cleanly while the grouped list
            // is still building and then stream matching sections without the MAX_SET_FILES cap.
            if let Some(opts) = options
                && !group.is_empty()
                && !opts.levels.is_empty()
            {
                let list = loop {
                    if should_stop() {
                        return Err(ContractError::Persistence("selection cancelled".into()));
                    }
                    let (spec_g, _, found) = self.grouped_list(&req, opts, false)?;
                    if let Some(Found { list, .. }) = found {
                        break (spec_g, list);
                    }
                    on_progress(0, None);
                    std::thread::sleep(Duration::from_millis(250));
                };
                let (spec_g, list) = list;
                // grouped_files returns a capped Vec. Walk the cached sections directly
                // and keep only one staging chunk, even when a heading spans sections.
                let reader = self.checkout_reader()?;
                let mut stage = |batch: &mut Vec<i64>| -> Result<(), ContractError> {
                    if should_stop() {
                        return Err(ContractError::Persistence("selection cancelled".into()));
                    }
                    let kept = spec_g.keep(&reader, batch)?;
                    batch.retain(|id| kept.contains(id));
                    batch.sort_unstable();
                    batch.dedup();
                    if !batch.is_empty() {
                        let inserted = self.append_manifest_batch(manifest_id, batch)?;
                        for &id in batch.iter() {
                            hasher.update(&id.to_le_bytes());
                        }
                        let mut stmt = reader
                            .prepare_cached("SELECT known_bytes FROM files WHERE file_id=?1")
                            .map_err(persistence)?;
                        for &id in batch.iter() {
                            let bytes: Option<i64> =
                                stmt.query_row([id], |r| r.get(0)).ok().flatten();
                            match bytes {
                                Some(b) if b >= 0 => {
                                    known_bytes = known_bytes.saturating_add(b as u64)
                                }
                                _ => unknown_size_count += 1,
                            }
                        }
                        total_files += inserted as u64;
                        on_progress(total_files, None);
                    }
                    batch.clear();
                    Ok(())
                };
                let mut batch = Vec::with_capacity(CHUNK);
                for section in &list.sections {
                    if should_stop() {
                        return Err(ContractError::Persistence("selection cancelled".into()));
                    }
                    if list.path(section, group.len() - 1) == group {
                        for &id in &list.ids[section.start..section.end] {
                            batch.push(id);
                            if batch.len() == CHUNK {
                                stage(&mut batch)?;
                            }
                        }
                    }
                }
                if !batch.is_empty() {
                    stage(&mut batch)?;
                }
            } else {
                let reader = self.checkout_reader()?;
                let tx = reader.unchecked_transaction().map_err(persistence)?;
                let mut streamed_from_index = false;
                let mut batch: Vec<i64> = Vec::with_capacity(CHUNK);
                if self.file_index.is_ready()
                    && let Some(list) = spec.indexed(&tx, &self.file_index, false)?
                {
                    streamed_from_index = true;
                    let mut size_stmt = tx
                        .prepare_cached("SELECT known_bytes FROM files WHERE file_id=?1")
                        .map_err(persistence)?;
                    let mut flush = |batch: &mut Vec<i64>| -> Result<(), ContractError> {
                        if batch.is_empty() {
                            return Ok(());
                        }
                        if should_stop() {
                            return Err(ContractError::Persistence("selection cancelled".into()));
                        }
                        let inserted = self.append_manifest_batch(manifest_id, batch)?;
                        for &id in batch.iter() {
                            hasher.update(&id.to_le_bytes());
                            let bytes: Option<i64> =
                                size_stmt.query_row([id], |r| r.get(0)).ok().flatten();
                            match bytes {
                                Some(b) if b >= 0 => {
                                    known_bytes = known_bytes.saturating_add(b as u64)
                                }
                                _ => unknown_size_count += 1,
                            }
                        }
                        total_files += inserted as u64;
                        batch.clear();
                        on_progress(total_files, None);
                        Ok(())
                    };
                    list.all_ids(|id| {
                        if should_stop() {
                            return Err(ContractError::Persistence("selection cancelled".into()));
                        }
                        batch.push(id);
                        if batch.len() >= CHUNK {
                            flush(&mut batch)?;
                        }
                        Ok(())
                    })?;
                    flush(&mut batch)?;
                }
                if !streamed_from_index {
                    let (pop, source) = spec.cheapest(&tx)?;
                    let sql = format!(
                        "{} SELECT f.file_id, f.known_bytes FROM {source} f ORDER BY f.file_id",
                        pop.sql
                    );
                    let mut stmt = tx.prepare(&sql).map_err(persistence)?;
                    let mut rows = stmt
                        .query(params_from_iter(&pop.args))
                        .map_err(persistence)?;
                    while let Some(row) = rows.next().map_err(persistence)? {
                        if should_stop() {
                            return Err(ContractError::Persistence("selection cancelled".into()));
                        }
                        let id: i64 = row.get(0).map_err(persistence)?;
                        let bytes: Option<i64> = row.get(1).map_err(persistence)?;
                        hasher.update(&id.to_le_bytes());
                        match bytes {
                            Some(b) if b >= 0 => known_bytes = known_bytes.saturating_add(b as u64),
                            _ => unknown_size_count += 1,
                        }
                        batch.push(id);
                        if batch.len() >= CHUNK {
                            let inserted = self.append_manifest_batch(manifest_id, &batch)?;
                            total_files += inserted as u64;
                            batch.clear();
                            on_progress(total_files, None);
                        }
                    }
                    if !batch.is_empty() {
                        let inserted = self.append_manifest_batch(manifest_id, &batch)?;
                        total_files += inserted as u64;
                        on_progress(total_files, None);
                    }
                }
            }

            let digest_hex = hasher.finalize().to_hex().to_string();
            let final_meta = self.finalize_staging_manifest(
                manifest_id,
                &digest_hex,
                total_files as i64,
                Some(start_meta.policy_generation),
                Some(start_alias_gen),
            )?;
            Ok(SelectionFromQueryResult {
                manifest_id,
                digest_hex,
                total_files,
                known_bytes,
                unknown_size_count,
                meta: final_meta,
                alias_generation: start_alias_gen,
            })
        })();

        if let Err(err) = &result {
            let state = if should_stop() { "cancelled" } else { "failed" };
            let _ = self.abort_staging_manifest(manifest_id, state);
            if matches!(err, ContractError::StaleRevision) {
                return Err(ContractError::StaleRevision);
            }
        }
        result
    }
}

/// Summary returned after building a durable selection manifest from a query.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SelectionFromQueryResult {
    pub manifest_id: i64,
    pub digest_hex: String,
    pub total_files: u64,
    pub known_bytes: u64,
    pub unknown_size_count: u64,
    pub meta: QueryPublicationMeta,
    pub alias_generation: i64,
}

/// Limits a list to the groups that the user chose.
fn limit(spec: &mut PopulationSpec, options: &GroupedOptions) {
    spec.max_crosspost_groups = options.max_crosspost_groups.or(spec.max_crosspost_groups);
    spec.mode = PopulationMode::GroupedBrowse;
    spec.offset = options.timezone_offset_secs;
    let keys = options.levels.iter().map(|l| l.key);
    if keys
        .chain(options.within.iter().map(|s| s.key))
        .any(|key| key == ThreadGroupKey::AgeBucket)
    {
        // Only ages depend on the time, and the list is kept for each time asked for.
        spec.now = options.evaluated_at_utc_secs;
    }
    spec.path = super::threaded::narrowing(&options.within);
}

/// Actions on a whole group send the numbers of its files, so there is a limit.
fn check_size(ids: &[i64]) -> Result<(), ContractError> {
    if ids.len() > super::MAX_SET_FILES {
        return Err(ContractError::InvalidQuery(format!(
            "a group of more than {} files is too large for this",
            super::MAX_SET_FILES
        )));
    }
    Ok(())
}

fn heading(
    options: &GroupedOptions,
    spec: &PopulationSpec,
    aliases: &super::aliases::AliasMap,
    path: Vec<String>,
    level: usize,
    group: &Group,
    (at, closed, continued): (usize, bool, bool),
) -> GroupHeading {
    let key = options.levels[level].key;
    let grouping = Grouping::from(key);
    let value = group.value.as_deref();
    let display = group.label.as_deref().or(value);
    // Several newsgroups or tags in one value are no single category.
    let several = is_list(key) && value.is_some_and(|v| v.contains(", "));
    GroupHeading {
        path,
        key,
        value: value.map(str::to_owned),
        set_id: group.set.map(SetId),
        label: if group.single {
            "Only one file each".into()
        } else {
            display
                .unwrap_or_else(|| grouping.unknown_label())
                .to_owned()
        },
        single: group.single,
        file_count: group.files,
        total_known_bytes: group.size.known,
        estimated_bytes: group.size.estimated,
        unknown_size_count: group.size.unknown,
        latest_post_date_utc: group.latest,
        predicate: (!group.single && !several)
            .then(|| {
                super::grouped::alias_predicate(
                    grouping,
                    value,
                    group.latest,
                    spec.now,
                    spec.offset,
                    aliases,
                )
            })
            .flatten(),
        at,
        closed,
        continued,
    }
}

impl PopulationSpec {
    /// Which of these files still belong to the population.
    fn keep(&self, db: &Connection, ids: &[i64]) -> Result<HashSet<i64>, ContractError> {
        if ids.is_empty() {
            return Ok(HashSet::new());
        }
        let (pop, source) = self.among_with_aliases(db, ids)?;
        db.prepare(&format!("{} SELECT f.file_id FROM {source} f", pop.sql))
            .and_then(|mut q| {
                q.query_map(params_from_iter(&pop.args), |r| r.get(0))?
                    .collect()
            })
            .map_err(persistence)
    }
}

#[cfg(test)]
#[path = "grouped_list_tests.rs"]
mod tests;
