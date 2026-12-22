use super::{
    SqliteCatalog,
    grouped::{Grouping, Population},
    read::content_type,
    repository::{persistence, publication},
};
use bindiggity_contracts::*;
use rusqlite::{Connection, functions::FunctionFlags, params_from_iter};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadGroupKey {
    GroupName,
    ContentType,
    Extension,
    Sender,
    ReleaseSet,
    SubjectPattern,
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
#[derive(Clone, Debug, Serialize, Deserialize)]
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
    pub hide_known_incomplete: bool,
    pub evaluated_at_utc_secs: i64,
    pub timezone_offset_secs: i32,
    pub levels: Vec<ThreadLevelSpec>,
    pub path: Vec<ThreadPathSegment>,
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

fn subject_stem(mut subject: &str) -> Option<String> {
    let mut stem = String::new();
    while let Some(pos) = subject.find(['[', '(']) {
        stem.push_str(&subject[..pos]);
        let close = if subject.as_bytes()[pos] == b'[' {
            ']'
        } else {
            ')'
        };
        subject = &subject[pos + 1..];
        if let Some((marker, rest)) = subject.split_once(close)
            && marker.split_once('/').is_some_and(|(a, b)| {
                [a, b]
                    .iter()
                    .all(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()))
            })
        {
            stem.push(' ');
            subject = rest;
        } else {
            stem.push(if close == ']' { '[' } else { '(' });
        }
    }
    stem.push_str(subject);
    let normalized = stem
        .split_whitespace()
        .filter(|word| !word.eq_ignore_ascii_case("yenc"))
        .collect::<Vec<_>>()
        .join(" ");
    (!normalized.is_empty()).then_some(normalized)
}

pub(super) fn register_subject_stem(db: &Connection) -> rusqlite::Result<()> {
    db.create_scalar_function(
        "subject_stem",
        1,
        FunctionFlags::SQLITE_UTF8
            | FunctionFlags::SQLITE_DETERMINISTIC
            | FunctionFlags::SQLITE_DIRECTONLY,
        |ctx| {
            Ok(ctx
                .get::<Option<String>>(0)?
                .as_deref()
                .and_then(subject_stem))
        },
    )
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
    limit: i64,
    offset: i64,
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
    let limit = pop.bind(limit);
    let offset = pop.bind(offset);
    let sql=format!("{} SELECT f.*,m.set_id,m.title FROM {source} f LEFT JOIN visible_members m ON m.file_id=f.file_id AND m.set_id={membership}
        ORDER BY {order} LIMIT {limit} OFFSET {offset}",pop.sql);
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

impl SqliteCatalog {
    pub fn query_thread_nodes(
        &self,
        req: &ThreadNodesRequest,
        inline_predicate_rules: &[(i64, String)],
    ) -> Result<ThreadNodesResponse, ContractError> {
        if !(1..=6).contains(&req.levels.len())
            || req.path.len() > req.levels.len()
            || req.path.iter().zip(&req.levels).any(|(p, l)| {
                p.key != l.key
                    || (p.key != ThreadGroupKey::ReleaseSet && p.set_id.is_some())
                    || (p.key == ThreadGroupKey::ReleaseSet
                        && p.value.is_some()
                        && p.set_id.is_none())
            })
        {
            return Err(ContractError::InvalidQuery(
                "invalid thread levels or path".into(),
            ));
        }
        let reader = self.checkout_reader()?;
        let tx = reader.unchecked_transaction().map_err(persistence)?;
        let meta = publication(&tx).map_err(persistence)?;
        let offset = offset(self, req, &meta)?;
        let limit = i64::from(req.page_size.unwrap_or(50).clamp(1, 200));
        let inputs = crate::query::QueryInputs {
            search_phrase: req.search_phrase.as_deref(),
            inline_predicate_rules: Some(inline_predicate_rules.to_vec()),
            ..Default::default()
        };
        let mut pop = Population::new(
            &req.scope,
            req.content_type,
            req.member_selector.as_ref(),
            req.hide_known_incomplete,
            &inputs,
            req.evaluated_at_utc_secs,
            req.timezone_offset_secs,
        )?;
        let mut source = String::from("matching");
        for (i, p) in req.path.iter().enumerate() {
            source = pop.narrow(&source, i, p.key.into(), p.value.clone(), p.set_id);
        }
        let (kind, total_distinct, branches, files) =
            if let Some(level) = req.levels.get(req.path.len()) {
                let sort = match level.sort_by {
                    ThreadSortBy::Count => "files",
                    ThreadSortBy::Label => "value",
                    ThreadSortBy::LatestDate => "latest",
                    ThreadSortBy::TotalBytes => "bytes",
                };
                let dir = match level.direction {
                    SortDirection::Asc => "ASC",
                    SortDirection::Desc => "DESC",
                };
                let (count, rows) = pop.buckets(
                    &tx,
                    &source,
                    level.key.into(),
                    &format!("{sort} {dir} NULLS LAST"),
                    limit,
                    offset,
                )?;
                let branches = rows
                    .into_iter()
                    .map(|b| ThreadBranchNode {
                        key: level.key,
                        value: b.value,
                        set_id: b.set_id,
                        label: b.label,
                        file_count: b.files,
                        total_known_bytes: b.bytes,
                        unknown_size_count: b.unknown_sizes,
                        latest_post_date_utc: b.latest,
                        predicate: b.predicate,
                    })
                    .collect();
                ("branches", count, branches, vec![])
            } else {
                (
                    "files",
                    pop.count(&tx, &source)?,
                    vec![],
                    leaves(&tx, &mut pop, &source, req, limit, offset)?,
                )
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
            branches,
            files,
        })
    }
}
