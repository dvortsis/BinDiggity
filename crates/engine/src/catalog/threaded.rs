use super::{
    AggregateWait, SqliteCatalog,
    aggregate::{Held, Key, Rank},
    asker::Asker,
    browse::{Cursor, PopulationSpec, Sample, ScopeSize},
    file_index::FileIndex,
    grouped::{Bucket, BucketOrder, Grouping, Population, sort_buckets},
    posted_size::{SizeProgress, Sizer},
    read::content_type,
    repository::{persistence, publication},
};
use crate::query::PopulationMode;
use bindiggity_contracts::*;
use rusqlite::{Connection, functions::FunctionFlags, params_from_iter};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Each selected file has one origin, even when several branches overlap.
#[derive(Deserialize)]
pub struct ThreadDownload {
    pub scope: QueryScope,
    pub evaluated_at_utc_secs: i64,
    pub timezone_offset_secs: i32,
    pub levels: Vec<ThreadGroupKey>,
    pub starts: Vec<DownloadStart>,
}

#[derive(Deserialize)]
pub struct DownloadStart {
    pub files: Vec<FileId>,
    pub at: usize,
    pub label: Option<String>,
}

impl ThreadDownload {
    /// Use the same expressions as the tree, restricted to manifest IDs. A multi-valued
    /// descendant gets one deterministic folder so a file is never queued twice.
    pub fn folders(
        &self,
        catalog: &SqliteCatalog,
        files: &[FileId],
    ) -> Result<Vec<Vec<String>>, ContractError> {
        use std::collections::HashMap;
        let invalid = || ContractError::InvalidQuery("invalid thread download".into());
        if !(1..=6).contains(&self.levels.len()) || self.timezone_offset_secs.unsigned_abs() > 86400
        {
            return Err(invalid());
        }
        let mut starts = HashMap::new();
        let wildcard =
            (self.starts.len() == 1 && self.starts[0].files.is_empty()).then_some(&self.starts[0]);
        if let Some(start) = wildcard {
            if start.at >= self.levels.len() {
                return Err(invalid());
            }
        } else {
            for start in &self.starts {
                if start.at >= self.levels.len() {
                    return Err(invalid());
                }
                for &id in &start.files {
                    if starts.insert(id, start).is_some() {
                        return Err(invalid());
                    }
                }
            }
            // Manifest creation can exclude hidden or blocked IDs. Only its members are queried.
            if files.iter().any(|id| !starts.contains_key(id)) {
                return Err(invalid());
            }
        }
        let start_of = |id: &FileId| wildcard.unwrap_or_else(|| starts[id]);
        let first = files
            .iter()
            .map(|id| start_of(id).at + 1)
            .min()
            .ok_or_else(invalid)?;
        let keys = &self.levels[first..];
        let mut paths = HashMap::new();
        for &id in files {
            paths.insert(id, start_of(&id).label.iter().cloned().collect::<Vec<_>>());
        }
        if !keys.is_empty() {
            catalog.with_reader(|db| {
                let spec = PopulationSpec {
                    scope: self.scope.clone(),
                    content_type: None,
                    selector: None,
                    hide_known_incomplete: false,
                    search_phrase: None,
                    max_crosspost_groups: None,
                    path: vec![],
                    rules: crate::policies::inline_rules(db)?,
                    now: self.evaluated_at_utc_secs,
                    offset: self.timezone_offset_secs,
                    mode: PopulationMode::GroupedBrowse,
                };
                let ids: Vec<_> = files.iter().map(|id| id.get()).collect();
                let aliases = super::aliases::AliasMap::load(db)?;
                let (mut pop, source) = spec.among_with_aliases(db, &ids)?;
                let groups = keys
                    .contains(&ThreadGroupKey::GroupName)
                    .then(|| pop.newsgroups.read(db, &aliases))
                    .transpose()?;
                let columns: String = keys
                    .iter()
                    .map(|&key| format!(",{}", pop.key_expression(key.into())))
                    .collect();
                let sql = format!("{} SELECT f.file_id{columns} FROM {source} f", pop.sql);
                let mut stmt = db.prepare(&sql).map_err(persistence)?;
                let mut rows = stmt
                    .query(params_from_iter(&pop.args))
                    .map_err(persistence)?;
                let mut sender_names: Vec<Option<super::senders::Names>> = keys
                    .iter()
                    .map(|k| (*k == ThreadGroupKey::Sender).then(super::senders::Names::default))
                    .collect();
                let mut collected = Vec::new();
                while let Some(row) = rows.next().map_err(persistence)? {
                    let id = FileId(row.get(0).map_err(persistence)?);
                    let first_used = start_of(&id).at + 1 - first;
                    let mut values = Vec::with_capacity(keys.len());
                    for (i, key) in keys.iter().enumerate() {
                        let val = row.get::<_, Option<String>>(i + 1).map_err(persistence)?;
                        if i >= first_used
                            && *key == ThreadGroupKey::Sender
                            && let (Some(names), Some(v)) = (&mut sender_names[i], val.as_deref())
                        {
                            names.observe(v);
                        }
                        values.push(val);
                    }
                    collected.push((id, values));
                }
                for (id, values) in collected {
                    let path = paths.get_mut(&id).ok_or_else(invalid)?;
                    let first_used = start_of(&id).at + 1 - first;
                    for (i, (key, value)) in keys.iter().zip(values).enumerate().skip(first_used) {
                        let Some(value) = value else {
                            continue;
                        };
                        let label = match key {
                            ThreadGroupKey::Sender => sender_names[i].as_mut().map(|n| {
                                let k = n.observe(&value).to_owned();
                                let canon = aliases.canonical("sender", &k);
                                aliases
                                    .label("sender", canon)
                                    .unwrap_or_else(|| n.label(canon))
                                    .to_owned()
                            }),
                            ThreadGroupKey::ReleaseSet => {
                                let sets: Vec<(i64, String)> =
                                    serde_json::from_str(&value).map_err(persistence)?;
                                sets.into_iter().min().map(|(_, title)| title)
                            }
                            ThreadGroupKey::GroupName | ThreadGroupKey::SetTag => {
                                let mut names: Vec<String> =
                                    serde_json::from_str(&value).map_err(persistence)?;
                                if *key == ThreadGroupKey::GroupName
                                    && let Some(groups) = &groups
                                {
                                    names = groups.keep(names);
                                }
                                names.into_iter().min()
                            }
                            _ => Some(value),
                        };
                        path.extend(label);
                    }
                }
                Ok(())
            })?;
        }
        files
            .iter()
            .map(|id| paths.remove(id).ok_or_else(invalid))
            .collect()
    }
}

/// The largest page a tree level returns, the same as the largest one the interface offers.
const MAX_PAGE: u32 = 5_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadGroupKey {
    GroupName,
    ContentType,
    Extension,
    Sender,
    ReleaseSet,
    SubjectPattern,
    SubjectStart,
    FilePattern,
    SetNumber,
    DateDay,
    DateMonth,
    AgeBucket,
    SizeBucket,
    Completeness,
    Availability,
    SetTag,
    ResolutionBucket,
    DurationBucket,
    AspectRatio,
    VideoCodec,
    AudioCodec,
    FrameRate,
    AudioSampleRate,
    AudioChannels,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadSortBy {
    Count,
    Label,
    LatestDate,
    TotalBytes,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ThreadLevelSpec {
    pub key: ThreadGroupKey,
    pub sort_by: ThreadSortBy,
    pub direction: SortDirection,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadPathSegment {
    pub key: ThreadGroupKey,
    pub value: Option<String>,
    pub set_id: Option<SetId>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ThreadNodesRequest {
    pub scope: QueryScope,
    pub content_type: Option<ContentType>,
    pub member_selector: Option<MemberExpr>,
    pub search_phrase: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_crosspost_groups: Option<u32>,
    pub hide_known_incomplete: bool,
    pub evaluated_at_utc_secs: i64,
    pub timezone_offset_secs: i32,
    pub levels: Vec<ThreadLevelSpec>,
    pub path: Vec<ThreadPathSegment>,
    /// Only files in these groups, whatever the levels are.
    #[serde(default)]
    pub within: Vec<ThreadPathSegment>,
    pub leaf_sort_keys: Vec<SortKey>,
    pub cursor: Option<String>,
    pub page_size: Option<u32>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ThreadBranchNode {
    pub key: ThreadGroupKey,
    pub value: Option<String>,
    pub set_id: Option<SetId>,
    pub label: String,
    pub file_count: u64,
    pub total_known_bytes: u64,
    /// Of the files whose own size is not known, by the size of their posts.
    pub estimated_bytes: u64,
    /// Files that count in neither.
    pub unknown_size_count: u64,
    pub latest_post_date_utc: Option<i64>,
    pub predicate: Option<MemberExpr>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ThreadFileItem {
    pub file_id: FileId,
    pub content_type: ContentType,
    pub display_filename: Option<String>,
    pub extension: Option<String>,
    pub normalized_sender: Option<String>,
    pub normalized_subject: Option<String>,
    pub post_date_utc: Option<i64>,
    pub known_bytes: Option<u64>,
    pub completeness: String,
    pub availability: String,
    pub set_id: Option<SetId>,
    pub set_title: Option<String>,
    pub group_names: Vec<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ThreadNodesResponse {
    pub meta: QueryPublicationMeta,
    pub total_distinct: u64,
    pub next_cursor: Option<String>,
    pub kind: String,
    pub branches: Vec<ThreadBranchNode>,
    pub files: Vec<ThreadFileItem>,
    /// The files are still being counted. Branches, if there are any, are those of the newest
    /// files only. Ask again for them.
    #[serde(default)]
    pub pending: bool,
    /// Sizes of some files are still being added up. Ask again for them.
    #[serde(default)]
    pub sizes_pending: bool,
    /// False while `total_distinct` is an upper bound or from an earlier revision.
    #[serde(default = "exact")]
    pub total_is_exact: bool,
}

fn exact() -> bool {
    true
}

/// Only a set has an ID, and a known set always has one. A list can be limited to the groups
/// that the user chose and, for the files of a branch, to its up to six levels besides.
pub(super) fn check_path(path: &[ThreadPathSegment]) -> Result<(), ContractError> {
    if path.len() > 12
        || path.iter().any(|p| {
            (p.key != ThreadGroupKey::ReleaseSet && p.set_id.is_some())
                || (p.key == ThreadGroupKey::ReleaseSet && p.value.is_some() && p.set_id.is_none())
        })
    {
        return Err(ContractError::InvalidQuery(
            "invalid thread levels or path".into(),
        ));
    }
    Ok(())
}

pub(super) fn narrowing(
    path: &[ThreadPathSegment],
) -> Vec<(Grouping, Option<String>, Option<SetId>)> {
    path.iter()
        .map(|p| (p.key.into(), p.value.clone(), p.set_id))
        .collect()
}

impl ThreadNodesRequest {
    fn validate(&self) -> Result<(), ContractError> {
        crate::query::validate_crosspost_limit(self.max_crosspost_groups)?;
        if !(1..=6).contains(&self.levels.len())
            || self.path.len() > self.levels.len()
            || (self.path.iter().zip(&self.levels)).any(|(p, l)| p.key != l.key)
        {
            return Err(ContractError::InvalidQuery(
                "invalid thread levels or path".into(),
            ));
        }
        check_path(&self.within)?;
        check_path(&self.path)
    }

    fn limit(&self) -> i64 {
        i64::from(self.page_size.unwrap_or(50).clamp(1, MAX_PAGE))
    }

    fn spec(&self, rules: &[(i64, String)]) -> PopulationSpec {
        PopulationSpec {
            scope: self.scope.clone(),
            content_type: self.content_type,
            selector: self.member_selector.clone(),
            hide_known_incomplete: self.hide_known_incomplete,
            search_phrase: self.search_phrase.clone(),
            max_crosspost_groups: self.max_crosspost_groups,
            rules: rules.to_vec(),
            now: self.evaluated_at_utc_secs,
            offset: self.timezone_offset_secs,
            mode: PopulationMode::GroupedBrowse,
            path: [narrowing(&self.within), narrowing(&self.path)].concat(),
        }
    }
}

/// Every branch of one level, in display order.
struct Branches {
    buckets: Vec<Bucket>,
    sizes: SizeProgress,
}

impl Held for Branches {
    fn held_bytes(&self) -> usize {
        self.buckets.held_bytes() + self.sizes.held_bytes()
    }
}

fn branches(
    db: &Connection,
    (mut pop, source): (Population, String),
    level: &ThreadLevelSpec,
    mut sizer: Sizer<'_>,
) -> Result<Branches, ContractError> {
    let (_, mut results) = pop.tally(db, &source, &[level.key.into()], Some(&mut sizer))?;
    Ok(Branches::new(
        results.pop().unwrap_or_default(),
        level,
        sizer.progress,
    ))
}

/// The branches of all files of the population.
fn all_branches(
    db: &Connection,
    index: &FileIndex,
    spec: &PopulationSpec,
    level: &ThreadLevelSpec,
    mut sizer: Sizer<'_>,
) -> Result<Branches, ContractError> {
    let (_, mut results) = spec.tally(db, index, &[level.key.into()], Some(&mut sizer))?;
    Ok(Branches::new(
        results.pop().unwrap_or_default(),
        level,
        sizer.progress,
    ))
}

/// The branches of the newest files, and which files these are.
type BranchLook = (Branches, Option<Sample>);

impl SqliteCatalog {
    /// A first look at the branches. It grows for a reader who wants more than it has.
    fn look_at_branches(
        &self,
        key: &Key,
        spec: &PopulationSpec,
        level: &ThreadLevelSpec,
        wanted: usize,
        around: Option<Arc<BranchLook>>,
    ) -> Result<Arc<BranchLook>, ContractError> {
        let before = self.aggregates.look::<BranchLook>(key);
        if let Some(look) = &before
            && !(wanted > look.0.buckets.len() && look.1.as_ref().is_some_and(Sample::may_grow))
        {
            return Ok(look.clone());
        }
        let look = self.with_reader(|db| {
            let db = &db.unchecked_transaction().map_err(persistence)?;
            let around = around.as_ref().and_then(|look| look.1.as_ref());
            let seen = match (&before, around) {
                (None, Some(all)) => Some(spec.sample_within(db, all)?),
                _ => None,
            };
            let before = before.as_ref().and_then(|b| b.1.as_ref());
            let sample = spec.sample(db, before.or(seen.as_ref()))?;
            let sizer = Sizer::brief(db, &self.posted_sizes);
            let list = branches(
                db,
                spec.among_with_aliases(db, &sample.files)?,
                level,
                sizer,
            )?;
            Ok(Arc::new((list, Some(sample))))
        })?;
        self.aggregates.keep_look(*key, look.clone());
        Ok(look)
    }
}

/// Identifies the branches of a level.
fn branches_key(
    spec: &PopulationSpec,
    level: &ThreadLevelSpec,
    policy_generation: i64,
    alias_generation: i64,
) -> Key {
    let detail = format!(
        "{:?}{:?}{:?}|a={alias_generation}",
        level.key, level.sort_by, level.direction
    );
    spec.key("branches", &detail, policy_generation)
}

/// Whether files in this order are in that of a [`Sample`].
fn is_newest_first(sort: &[SortKey]) -> bool {
    matches!(sort, [key] if key.field == AttributeKey::PostDateUtc
        && key.direction == SortDirection::Desc
        && key.null_ordering == NullOrdering::UnknownLast)
}

impl Branches {
    fn new(mut buckets: Vec<Bucket>, level: &ThreadLevelSpec, sizes: SizeProgress) -> Self {
        let order = match level.sort_by {
            ThreadSortBy::Count => BucketOrder::Files,
            ThreadSortBy::Label => BucketOrder::Label,
            ThreadSortBy::LatestDate => BucketOrder::Latest,
            ThreadSortBy::TotalBytes => BucketOrder::Bytes,
        };
        sort_buckets(&mut buckets, order, level.direction == SortDirection::Desc);
        Self { buckets, sizes }
    }
}

/// The newsgroups of the scope with their number of files, which the catalog always knows.
/// The rest of what is shown about them takes longer.
fn newsgroups(db: &Connection, spec: &PopulationSpec) -> Result<Vec<Bucket>, ContractError> {
    let size = ScopeSize::read(db, &spec.scope, spec.content_type)?;
    let grouping = Grouping::from(ThreadGroupKey::GroupName);
    let mut found: Vec<Bucket> = Vec::new();
    for (name, files, latest) in size
        .map(|s| s.newsgroups(db))
        .transpose()?
        .unwrap_or_default()
    {
        found.push(Bucket {
            label: name.clone(),
            predicate: grouping.predicate(Some(&name), latest, spec.now, spec.offset),
            value: Some(name),
            set_id: None,
            files,
            bytes: 0,
            estimated: 0,
            unknown_sizes: files,
            latest,
        });
    }
    Ok(found)
}

fn branch_nodes(
    key: ThreadGroupKey,
    buckets: &[Bucket],
    limit: i64,
    offset: i64,
) -> Vec<ThreadBranchNode> {
    buckets
        .iter()
        .skip(usize::try_from(offset).unwrap_or(usize::MAX))
        .take(limit as usize)
        .map(|b| ThreadBranchNode {
            key,
            value: b.value.clone(),
            set_id: b.set_id,
            label: b.label.clone(),
            file_count: b.files,
            total_known_bytes: b.bytes,
            estimated_bytes: b.estimated,
            unknown_size_count: b.unknown_sizes,
            latest_post_date_utc: b.latest,
            predicate: b.predicate.clone(),
        })
        .collect()
}

impl From<ThreadGroupKey> for Grouping {
    fn from(k: ThreadGroupKey) -> Self {
        use ThreadGroupKey::*;
        match k {
            GroupName => Self::Attribute(AttributeKey::GroupName),
            ContentType => Self::Attribute(AttributeKey::ContentType),
            Extension => Self::Attribute(AttributeKey::Extension),
            Sender => Self::Attribute(AttributeKey::Sender),
            ReleaseSet => Self::ReleaseSet,
            SubjectPattern => Self::SubjectPattern,
            SubjectStart => Self::SubjectStart,
            FilePattern => Self::FilePattern,
            SetNumber => Self::SetNumber,
            DateDay => Self::Day,
            DateMonth => Self::Month,
            AgeBucket => Self::Age,
            SizeBucket => Self::Size,
            Completeness => Self::Attribute(AttributeKey::Completeness),
            Availability => Self::Attribute(AttributeKey::Availability),
            SetTag => Self::Attribute(AttributeKey::SetTag),
            ResolutionBucket => Self::Resolution,
            DurationBucket => Self::Duration,
            AspectRatio => Self::Attribute(AttributeKey::AspectRatioMilli),
            VideoCodec => Self::Attribute(AttributeKey::VideoCodec),
            AudioCodec => Self::Attribute(AttributeKey::AudioCodec),
            FrameRate => Self::Attribute(AttributeKey::FrameRateMilli),
            AudioSampleRate => Self::Attribute(AttributeKey::AudioSampleRate),
            AudioChannels => Self::Attribute(AttributeKey::AudioChannels),
        }
    }
}

type NamePattern = fn(Option<&str>, Option<&str>) -> Option<String>;

/// They take the subject and the filename.
pub(super) fn register_name_patterns(db: &Connection) -> rusqlite::Result<()> {
    let functions: [(&str, NamePattern); 4] = [
        ("subject_pattern", crate::grouping::subject_pattern),
        ("subject_start", crate::grouping::subject_start),
        ("file_pattern", crate::grouping::file_pattern),
        ("set_number", crate::grouping::set_number),
    ];
    for (name, pattern) in functions {
        db.create_scalar_function(
            name,
            2,
            FunctionFlags::SQLITE_UTF8
                | FunctionFlags::SQLITE_DETERMINISTIC
                | FunctionFlags::SQLITE_DIRECTONLY,
            move |ctx| {
                Ok(pattern(
                    ctx.get_raw(0).as_str_or_null()?,
                    ctx.get_raw(1).as_str_or_null()?,
                ))
            },
        )?;
    }
    Ok(())
}

// Both ingest writers publish after appending an article location or a file
// segment (including additional parts of an existing file). Track their rowid
// high-water marks once per publication, so an intervening follow, regroup, or
// other non-ingest revision still invalidates earlier cursors. TEMP state is
// transactional and belongs to this catalog connection. After a reopen or an
// unobserved writer, revisions whose history is unknown fail closed.
pub(super) fn initialize_thread_revisions(tx: &rusqlite::Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(
        "CREATE TEMP TABLE thread_revisions AS
           SELECT catalog_revision AS revision, catalog_revision AS floor,
                  coalesce((SELECT max(location_id) FROM main.article_locations),0) AS location,
                  coalesce((SELECT max(segment_id) FROM main.file_segments),0) AS segment
           FROM main.catalog_meta WHERE id=1;
         CREATE TEMP TRIGGER track_thread_revision AFTER UPDATE OF catalog_revision ON main.catalog_meta
         WHEN NEW.catalog_revision <> OLD.catalog_revision BEGIN
           UPDATE thread_revisions SET (revision, floor, location, segment) = (
             SELECT NEW.catalog_revision,
                    CASE WHEN revision=OLD.catalog_revision AND NEW.catalog_revision=revision+1
                               AND loc>=location AND seg>=segment AND (loc>location OR seg>segment)
                         THEN floor ELSE NEW.catalog_revision END, loc, seg
             FROM (SELECT coalesce((SELECT max(location_id) FROM main.article_locations),0) AS loc,
                          coalesce((SELECT max(segment_id) FROM main.file_segments),0) AS seg));
         END;",
    )
}

fn offset(
    catalog: &SqliteCatalog,
    req: &ThreadNodesRequest,
    meta: &QueryPublicationMeta,
) -> Result<i64, ContractError> {
    let Some(cursor) = req.cursor.as_deref() else {
        return Ok(0);
    };
    let invalid = || ContractError::InvalidQuery("invalid threaded snapshot cursor".into());
    let mut parts = cursor.split(':');
    let mut number = || {
        parts
            .next()
            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|s| s.parse::<i64>().ok())
            .ok_or_else(invalid)
    };
    let (rev, policy, offset) = (number()?, number()?, number()?);
    if parts.next().is_some() {
        return Err(invalid());
    }
    if policy != meta.policy_generation || rev > meta.catalog_revision {
        return Err(ContractError::StaleRevision);
    }
    // Appending can reorder branches, release ordinals, and attribute-sorted leaves.
    if rev < meta.catalog_revision
        && (req.path.len() != req.levels.len()
            || leaf_order(req) != "f.file_id"
            || !catalog.thread_revisions_allow(rev, meta.catalog_revision))
    {
        return Err(ContractError::StaleRevision);
    }
    Ok(offset)
}

fn leaf_order(req: &ThreadNodesRequest) -> String {
    let ordinal = req.leaf_sort_keys.is_empty()
        && req
            .path
            .last()
            .is_some_and(|p| p.key == ThreadGroupKey::ReleaseSet && p.set_id.is_some());
    crate::query::file_order(
        &req.leaf_sort_keys,
        if ordinal {
            "m.ordinal,f.file_id"
        } else {
            "f.file_id"
        },
    )
}

fn leaves(
    db: &Connection,
    pop: &mut Population,
    source: &str,
    req: &ThreadNodesRequest,
    window: Option<(i64, i64)>,
) -> Result<Vec<ThreadFileItem>, ContractError> {
    let release = req
        .path
        .iter()
        .rev()
        .find(|p| p.key == ThreadGroupKey::ReleaseSet)
        .and_then(|p| p.set_id);
    let membership = match release {
        Some(id) => pop.bind(id.get()),
        None => "(SELECT min(v.set_id) FROM visible_members v WHERE v.file_id=f.file_id)".into(),
    };
    let order = leaf_order(req);
    let window = match window {
        Some((limit, offset)) => format!("LIMIT {} OFFSET {}", pop.bind(limit), pop.bind(offset)),
        None => String::new(),
    };
    let sql=format!("{} SELECT f.*,m.set_id,m.title FROM {source} f LEFT JOIN visible_members m ON m.file_id=f.file_id AND m.set_id={membership}
        ORDER BY {order} {window}",pop.sql);
    db.prepare(&sql)
        .and_then(|mut stmt| {
            stmt.query_map(params_from_iter(&pop.args), |r| {
                let groups = r
                    .get::<_, Option<String>>("groups_json")?
                    .unwrap_or_else(|| "[]".into());
                let mut group_names: Vec<String> = serde_json::from_str(&groups).map_err(|e| {
                    rusqlite::Error::FromSqlConversionFailure(
                        0,
                        rusqlite::types::Type::Text,
                        Box::new(e),
                    )
                })?;
                group_names.sort();
                Ok(ThreadFileItem {
                    file_id: FileId(r.get("file_id")?),
                    content_type: content_type(r)?,
                    display_filename: r.get("display_filename")?,
                    extension: r.get("extension")?,
                    normalized_sender: r.get("normalized_sender")?,
                    normalized_subject: r.get("normalized_subject")?,
                    post_date_utc: r.get("post_date_utc")?,
                    known_bytes: r.get::<_, Option<i64>>("known_bytes")?.map(|n| n as u64),
                    completeness: r.get("completeness")?,
                    availability: r.get("availability")?,
                    set_id: r.get::<_, Option<i64>>("set_id")?.map(SetId),
                    set_title: r.get("title")?,
                    group_names,
                })
            })?
            .collect()
        })
        .map_err(persistence)
}

struct LeafCount(u64);

impl Held for LeafCount {
    fn held_bytes(&self) -> usize {
        size_of::<Self>()
    }
}

impl Held for ThreadNodesResponse {
    fn held_bytes(&self) -> usize {
        self.files
            .iter()
            .map(|f| {
                size_of::<ThreadFileItem>()
                    + [
                        &f.display_filename,
                        &f.extension,
                        &f.normalized_sender,
                        &f.normalized_subject,
                        &f.set_title,
                    ]
                    .iter()
                    .filter_map(|v| v.as_ref())
                    .map(String::len)
                    .sum::<usize>()
                    + f.group_names.iter().map(String::len).sum::<usize>()
            })
            .sum()
    }
}

#[allow(clippy::too_many_arguments)]
fn leaf_page(
    db: &Connection,
    index: &FileIndex,
    size: &ScopeSize,
    spec: &PopulationSpec,
    req: &ThreadNodesRequest,
    cursor: Option<Cursor>,
    meta: &QueryPublicationMeta,
    around: Option<&BranchLook>,
) -> Result<ThreadNodesResponse, ContractError> {
    let limit = req.limit();
    let first = cursor.is_none();
    let (after, shown) = cursor.map_or((None, 0), |c| (c.after, c.rows));
    let skip = if after.is_some() { 0 } else { shown };
    let seen = match around.as_ref().and_then(|look| look.1.as_ref()) {
        Some(all) if is_newest_first(&req.leaf_sort_keys) && !spec.is_tiny(db)? => {
            Some(spec.sample_within(db, all)?).filter(|seen| !seen.files.is_empty())
        }
        _ => None,
    };
    let mut page = match seen {
        Some(seen) => seen.page(db, limit as usize)?,
        None => spec.page(
            db,
            index,
            size,
            &req.leaf_sort_keys,
            after,
            skip,
            limit as usize,
        )?,
    };
    // A budget-limited walk may have inspected only nonmatching rows. Keep
    // its position in this job instead of sending an empty page to the tree.
    while page.ids.is_empty() && page.next.is_some() {
        let previous = page.next.take();
        page = spec.page(
            db,
            index,
            size,
            &req.leaf_sort_keys,
            previous.clone(),
            0,
            limit as usize,
        )?;
        if page.next == previous {
            return Err(persistence("threaded file cursor did not advance"));
        }
    }
    let (mut pop, source) = spec.among_with_aliases(db, &page.ids)?;
    let mut files = leaves(db, &mut pop, &source, req, None)?;
    let rank: std::collections::HashMap<_, _> = page
        .ids
        .iter()
        .enumerate()
        .map(|(i, &id)| (id, i))
        .collect();
    files.sort_by_key(|f| rank.get(&f.file_id.get()).copied());
    let rows = shown.saturating_add(files.len() as u64);
    let total = page.total.filter(|_| first);
    let exact = total.is_some() || page.next.is_none();
    Ok(ThreadNodesResponse {
        next_cursor: page.next.map(|p| Cursor::format(meta, &p, rows)),
        meta: meta.clone(),
        total_distinct: total.unwrap_or(rows),
        kind: "files".into(),
        branches: vec![],
        files,
        pending: false,
        sizes_pending: false,
        total_is_exact: exact,
    })
}

impl SqliteCatalog {
    /// Evaluate one level at the current revision, however long that takes.
    pub fn query_thread_nodes(
        &self,
        req: &ThreadNodesRequest,
        inline_predicate_rules: &[(i64, String)],
    ) -> Result<ThreadNodesResponse, ContractError> {
        req.validate()?;
        let reader = self.checkout_reader()?;
        let tx = reader.unchecked_transaction().map_err(persistence)?;
        let meta = publication(&tx).map_err(persistence)?;
        let offset = offset(self, req, &meta)?;
        let limit = req.limit();
        let spec = req.spec(inline_predicate_rules);
        let (kind, total_distinct, nodes, files) =
            if let Some(level) = req.levels.get(req.path.len()) {
                let sizer = Sizer::patient(&tx, &self.posted_sizes)?;
                let buckets = all_branches(&tx, &self.file_index, &spec, level, sizer)?.buckets;
                let nodes = branch_nodes(level.key, &buckets, limit, offset);
                ("branches", buckets.len() as u64, nodes, vec![])
            } else {
                let (mut pop, source) = spec.cheapest(&tx)?;
                let total = pop.count(&tx, &source)?;
                let files = leaves(&tx, &mut pop, &source, req, Some((limit, offset)))?;
                ("files", total, vec![], files)
            };
        let end = offset.saturating_add(limit);
        let next_cursor = ((end as u64) < total_distinct)
            .then(|| format!("{}:{}:{end}", meta.catalog_revision, meta.policy_generation));
        tx.commit().map_err(persistence)?;
        Ok(ThreadNodesResponse {
            meta,
            total_distinct,
            next_cursor,
            kind: kind.into(),
            branches: nodes,
            files,
            pending: false,
            sizes_pending: false,
            total_is_exact: true,
        })
    }

    /// One level for interactive use. Files come from an ordered walk, so they
    /// page on while a crawl publishes. Branches come from the aggregate cache:
    /// later pages read the same list as the first one, and `pending` is set
    /// when the list is not ready within `wait`.
    pub fn browse_thread_nodes(
        &self,
        req: &ThreadNodesRequest,
        wait: AggregateWait,
    ) -> Result<ThreadNodesResponse, ContractError> {
        req.validate()?;
        let leaf = req.path.len() == req.levels.len();
        let listed = leaf && Asker::current().is_some_and(|a| a.listing().is_some());
        let bounded = matches!(req.scope, QueryScope::Set(_))
            || (leaf && leaf_order(req).starts_with("m.ordinal"));
        if bounded && !listed {
            // Bounded by one release set.
            let rules = self.with_reader(crate::policies::inline_rules)?;
            return self.query_thread_nodes(req, &rules);
        }
        let reader = self.checkout_reader()?;
        let tx = reader.unchecked_transaction().map_err(persistence)?;
        let meta = publication(&tx).map_err(persistence)?;
        let alias_gen = super::aliases::read_alias_generation(&tx)?;
        let spec = req.spec(&crate::policies::inline_rules(&tx)?);
        let size = ScopeSize::of(&tx, &spec)?;
        let required_size = || {
            size.as_ref()
                .ok_or_else(|| persistence("newsgroup scope has no size"))
        };
        let limit = req.limit();
        // The branch was found in a first look at the branches beside it, while the list of them
        // is still being made. That look knows some of the files, too.
        let around = match (req.path.split_last(), &req.cursor) {
            (Some((_, path)), None) => {
                let level = &req.levels[path.len()];
                let mut around = spec.clone();
                around.path.pop();
                let key = branches_key(&around, level, meta.policy_generation, alias_gen);
                self.aggregates.look::<BranchLook>(&key)
            }
            _ => None,
        };
        let Some(level) = req.levels.get(req.path.len()) else {
            let cursor = req
                .cursor
                .as_deref()
                .map(|c| Cursor::parse(c, req.leaf_sort_keys.len()))
                .transpose()?;
            if let Some(c) = &cursor {
                c.check(&meta)?;
            }
            let window = bounded.then(|| offset(self, req, &meta)).transpose()?;
            let mut answer = if listed {
                tx.commit().map_err(persistence)?;
                drop(reader);
                let key = spec.key(
                    "thread-files",
                    &format!(
                        "{:?}/{:?}/{limit}|alias={alias_gen}",
                        req.leaf_sort_keys, req.cursor
                    ),
                    meta.policy_generation,
                );
                let index = Arc::clone(&self.file_index);
                let (owned, request) = (spec.clone(), req.clone());
                let small_branch = size
                    .as_ref()
                    .is_none_or(|s| s.files <= super::browse::SMALL)
                    || (index.is_ready()
                        && index.has_narrow_branch(
                            &spec,
                            meta.policy_generation,
                            meta.catalog_revision,
                            alias_gen,
                        ));
                let is_pinned = Asker::current()
                    .and_then(|a| a.listing().map(|l| l.pinned))
                    .unwrap_or(false);
                let patience = if small_branch {
                    wait.small.min(std::time::Duration::from_millis(100))
                } else {
                    wait.large
                };
                let found = self.aggregates.get_checked(
                    key,
                    if is_pinned && small_branch {
                        Rank::Small
                    } else {
                        Rank::List
                    },
                    meta.clone(),
                    alias_gen,
                    patience,
                    move |db, current| {
                        if let Some(c) = &cursor {
                            c.check(&current)?;
                        }
                        if let Some(offset) = window {
                            let (mut pop, source) = owned.cheapest(db)?;
                            let total = pop.count(db, &source)?;
                            let files =
                                leaves(db, &mut pop, &source, &request, Some((limit, offset)))?;
                            super::list_jobs::read(files.len() as u64);
                            let end = offset.saturating_add(limit);
                            return Ok(ThreadNodesResponse {
                                next_cursor: ((end as u64) < total).then(|| {
                                    format!(
                                        "{}:{}:{end}",
                                        current.catalog_revision, current.policy_generation
                                    )
                                }),
                                meta: current,
                                total_distinct: total,
                                kind: "files".into(),
                                branches: vec![],
                                files,
                                pending: false,
                                sizes_pending: false,
                                total_is_exact: true,
                            });
                        }
                        let size = ScopeSize::of(db, &owned)?
                            .ok_or_else(|| persistence("missing scope"))?;
                        leaf_page(
                            db,
                            &index,
                            &size,
                            &owned,
                            &request,
                            cursor.clone(),
                            &current,
                            around.as_deref(),
                        )
                    },
                )?;
                let Some(found) = found else {
                    return Ok(ThreadNodesResponse {
                        meta,
                        total_distinct: size.as_ref().map_or(0, |s| s.files),
                        next_cursor: None,
                        kind: "files".into(),
                        branches: vec![],
                        files: vec![],
                        pending: true,
                        sizes_pending: false,
                        total_is_exact: false,
                    });
                };
                (*found.value).clone()
            } else {
                let answer = leaf_page(
                    &tx,
                    &self.file_index,
                    required_size()?,
                    &spec,
                    req,
                    cursor,
                    &meta,
                    around.as_deref(),
                )?;
                tx.commit().map_err(persistence)?;
                drop(reader);
                answer
            };
            // An exhausted first page already gives the exact count, even for one file.
            if !bounded
                && answer.next_cursor.is_some()
                && !(req.cursor.is_none() && answer.total_is_exact)
            {
                let wait = if req.cursor.is_some() {
                    AggregateWait::NONE
                } else if listed {
                    AggregateWait {
                        small: wait.small,
                        large: std::time::Duration::ZERO,
                    }
                } else {
                    wait
                };
                // The generic file summary key omits aliases. All pages of this
                // branch share a count only while its membership rules match.
                let size = required_size()?;
                let (rank, wait) = if size.files <= super::browse::SMALL {
                    (Rank::Small, wait.small)
                } else {
                    (Rank::Beside, wait.large)
                };
                let key = spec.key(
                    "thread-count",
                    &format!("alias={alias_gen}"),
                    meta.policy_generation,
                );
                let index = Arc::clone(&self.file_index);
                let count = self.aggregates.get_checked(
                    key,
                    rank,
                    meta.clone(),
                    alias_gen,
                    wait,
                    move |db, _| {
                        let (total, _) = spec.tally(db, &index, &[], None)?;
                        Ok(LeafCount(total))
                    },
                )?;
                answer.total_distinct = count.as_ref().map_or(size.files, |c| c.value.0);
                answer.total_is_exact = count
                    .as_ref()
                    .is_some_and(|c| c.meta.catalog_revision == meta.catalog_revision);
                // A count beside a delivered page is not a pending file job.
                answer.pending = !listed && count.is_none();
            }
            return Ok(answer);
        };
        tx.commit().map_err(persistence)?;
        drop(reader);
        let size = required_size()?;
        let key = branches_key(&spec, level, meta.policy_generation, alias_gen);
        let cursor = req
            .cursor
            .as_deref()
            .map(|c| Cursor::parse(c, 0))
            .transpose()?;
        // Files that were added since do not matter, but every other change does.
        let only_grown = |c: &Cursor| {
            c.revision == meta.catalog_revision
                || self.thread_revisions_allow(c.revision, meta.catalog_revision)
        };
        // The newsgroups are known at once. Of everything else the newest files come first.
        // L11: Never use the per-newsgroup sum shortcut when group_name aliases exist,
        // because crossposted files combined into one alias would be double-counted.
        let group_aliases_active = self.alias_map()?.has_aliases_for("group_name");
        let counted =
            level.key == ThreadGroupKey::GroupName && spec.whole_scope() && !group_aliases_active;
        let found = match &cursor {
            Some(c) if c.policy != meta.policy_generation || c.revision > meta.catalog_revision => {
                return Err(ContractError::StaleRevision);
            }
            Some(c) if only_grown(c) => self.aggregates.snapshot::<Branches>(&key, c.revision),
            _ => None,
        };
        let found = match found {
            Some(list) => Some(list),
            // The list that the last page came from is gone, because the catalog has grown. The
            // next page then comes from the new one. A branch that moved up can come twice.
            None => {
                let (rank, wait) = if size.files <= super::browse::SMALL
                    || (self.file_index.is_ready()
                        && self.file_index.has_narrow_branch(
                            &spec,
                            meta.policy_generation,
                            meta.catalog_revision,
                            alias_gen,
                        )) {
                    (Rank::Small, wait.small)
                } else {
                    (Rank::List, wait.large)
                };
                let level = level.clone();
                let (owned, sizes) = (spec.clone(), Arc::clone(&self.posted_sizes));
                let index = Arc::clone(&self.file_index);
                let wait = self.aggregates.patience(&key, index.patience(wait));
                let mut asker = Asker::current();
                if counted {
                    // Only their sizes are still added up.
                    asker = asker.map(Asker::having_the_list);
                }
                Asker::during(asker, || {
                    self.aggregates.get_checked(
                        key,
                        rank,
                        meta.clone(),
                        alias_gen,
                        wait,
                        move |db, _| {
                            let mut fresh_spec = owned.clone();
                            fresh_spec.rules = crate::policies::inline_rules(db)?;
                            let sizer = Sizer::hurried(db, &sizes)?;
                            all_branches(db, &index, &fresh_spec, &level, sizer)
                        },
                    )
                })?
            }
        };
        // Whoever begins to read gets a list from before the change for a while. As long as that
        // is so, its next pages belong to it.
        if let Some(c) = &cursor
            && !only_grown(c)
            && found.as_ref().map(|f| f.meta.catalog_revision) != Some(c.revision)
        {
            return Err(ContractError::StaleRevision);
        }
        let offset = cursor
            .as_ref()
            .map_or(0, |c| c.rows.min(i64::MAX as u64) as i64);
        let end = offset.saturating_add(limit);
        let look = match &found {
            None if !counted => {
                Some(self.look_at_branches(&key, &spec, level, end as usize, around)?)
            }
            _ => None,
        };
        let found = match found {
            // The whole list may be there by now. Then nobody has to see it replace a part.
            None if cursor.is_none() => self.aggregates.snapshot(&key, meta.catalog_revision),
            found => found,
        };
        let Some(found) = found else {
            let (look, complete) = match look {
                None => {
                    let found = self.with_reader(|db| newsgroups(db, &spec))?;
                    let complete = !found.is_empty();
                    let list = Branches::new(found, level, SizeProgress::default());
                    (Arc::new((list, None)), complete)
                }
                Some(look) => {
                    let complete = (look.1.as_ref()).is_some_and(|sample| sample.complete);
                    (look, complete)
                }
            };
            let all = &look.0.buckets;
            let sized = !counted && look.0.sizes.is_complete();
            return Ok(ThreadNodesResponse {
                total_distinct: all.len() as u64,
                next_cursor: ((end as usize) < all.len())
                    .then(|| format!("{}:{}:{end}", meta.catalog_revision, meta.policy_generation)),
                meta,
                kind: "branches".into(),
                branches: branch_nodes(level.key, all, limit, offset),
                files: vec![],
                pending: !complete,
                sizes_pending: complete && !sized,
                total_is_exact: false,
            });
        };
        let total = found.value.buckets.len() as u64;
        let sizes_pending = self.sizes_pending(&spec, &meta, &key, &found.value.sizes)?;
        let end = offset.saturating_add(limit);
        Ok(ThreadNodesResponse {
            total_distinct: total,
            next_cursor: ((end as u64) < total).then(|| {
                let (r, p) = (found.meta.catalog_revision, found.meta.policy_generation);
                format!("{r}:{p}:{end}")
            }),
            kind: "branches".into(),
            branches: branch_nodes(level.key, &found.value.buckets, limit, offset),
            files: vec![],
            pending: false,
            sizes_pending,
            total_is_exact: found.meta.catalog_revision == meta.catalog_revision,
            meta: found.meta,
        })
    }
}
