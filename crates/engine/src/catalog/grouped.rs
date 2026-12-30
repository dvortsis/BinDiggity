use super::{aggregate::Held, list_jobs, posted_size::Sizer, repository::persistence};
use crate::query::{self, QueryInputs};
use bindiggity_contracts::*;
use rusqlite::{Connection, params_from_iter, types::Value};
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
};

/// Distinct values held per grouping. Beyond this, values seen once are dropped:
/// nobody pages through a million branches, and the frequent ones stay exact.
pub(super) const MAX_DISTINCT: usize = 1_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Grouping {
    Attribute(AttributeKey),
    Day,
    Month,
    Age,
    Size,
    Resolution,
    Duration,
    SetStatus,
    ReleaseSet,
    SubjectPattern,
    SubjectStart,
    FilePattern,
    SetNumber,
}

pub(super) struct Population {
    pub sql: String,
    pub args: Vec<Value>,
    pub now: i64,
    pub offset: i32,
    pub newsgroups: Newsgroups,
}

/// The newsgroups that a population is limited to. A file that was posted to several counts in
/// these only, or a list of one newsgroup would name others.
#[derive(Clone, Default)]
pub(super) struct Newsgroups {
    pub scope: Option<QueryScope>,
    pub names: Vec<String>,
}

impl Newsgroups {
    /// Those that the path and the filter ask for. All of them must hold.
    pub fn of(
        scope: &QueryScope,
        selector: Option<&MemberExpr>,
        path: &[(Grouping, Option<String>, Option<SetId>)],
    ) -> Self {
        let field = Grouping::Attribute(AttributeKey::GroupName);
        let mut names: Vec<String> = (path.iter())
            .filter(|(key, ..)| *key == field)
            .filter_map(|(_, value, _)| value.clone())
            .collect();
        let mut exprs: Vec<_> = selector.into_iter().collect();
        while let Some(expr) = exprs.pop() {
            match expr {
                MemberExpr::And(all) => exprs.extend(all),
                MemberExpr::Leaf(FieldPredicate::Eq {
                    field: AttributeKey::GroupName,
                    value,
                }) => names.push(value.clone()),
                _ => {}
            }
        }
        names.sort();
        names.dedup();
        Self {
            scope: Some(scope.clone()),
            names,
        }
    }

    /// What tells whether a newsgroup of a file may be named.
    pub fn read(
        &self,
        db: &Connection,
        aliases: &super::aliases::AliasMap,
    ) -> Result<NamedNewsgroups, ContractError> {
        let all = |sql: &str, ids: Vec<i64>| -> rusqlite::Result<HashSet<String>> {
            db.prepare(sql)?
                .query_map(params_from_iter(ids), |r| r.get(0))?
                .collect()
        };
        let one = "SELECT group_name FROM newsgroups WHERE group_id=?1";
        let in_scope = match &self.scope {
            Some(QueryScope::FollowedGroups) => Some(all(
                "SELECT group_name FROM newsgroups WHERE followed=1",
                vec![],
            )),
            Some(QueryScope::Group(id)) => Some(all(one, vec![id.0])),
            Some(QueryScope::VirtualGroups(ids)) => {
                Some((ids.iter().map(|id| all(one, vec![id.0]))).try_fold(
                    HashSet::new(),
                    |mut found, next| {
                        found.extend(next?);
                        Ok(found)
                    },
                ))
            }
            Some(QueryScope::Set(_)) | None => None,
        };
        let mut in_scope = in_scope.transpose().map_err(persistence)?;
        let mut names = self.names.clone();
        // Expand only the names a matching file may contribute. The population itself
        // must still intersect the original scope and satisfy the original predicates.
        if aliases.has_aliases_for("group_name") {
            let members = |name: &String| aliases.equivalence_class("group_name", name);
            if let Some(groups) = &mut in_scope {
                *groups = groups.iter().flat_map(members).collect();
            }
            names = names.iter().flat_map(members).collect();
            names.sort_unstable();
            names.dedup();
        }
        Ok(NamedNewsgroups { in_scope, names })
    }
}

pub(super) struct NamedNewsgroups {
    in_scope: Option<HashSet<String>>,
    names: Vec<String>,
}

impl NamedNewsgroups {
    /// Leaves out the newsgroups that the list was not asked for. If that leaves none, for
    /// example because a group is no longer followed, the file keeps all of them.
    pub fn keep(&self, mut found: Vec<String>) -> Vec<String> {
        let wanted = |name: &String| {
            (self.names.is_empty() || self.names.contains(name))
                && (self.in_scope.as_ref()).is_none_or(|groups| groups.contains(name))
        };
        if found.iter().any(wanted) {
            found.retain(wanted);
        }
        found
    }
}

#[derive(Clone, Debug)]
pub(super) struct Bucket {
    pub value: Option<String>,
    pub label: String,
    pub set_id: Option<SetId>,
    pub files: u64,
    /// Of the files whose size is known.
    pub bytes: u64,
    /// Of the others, by their posts.
    pub estimated: u64,
    /// Files with neither.
    pub unknown_sizes: u64,
    pub latest: Option<i64>,
    pub predicate: Option<MemberExpr>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BucketOrder {
    Files,
    Label,
    Latest,
    Bytes,
}

impl Held for Vec<Bucket> {
    fn held_bytes(&self) -> usize {
        self.iter()
            .map(|b| {
                // The value is held again as the label and in the predicate.
                size_of::<Bucket>() + 3 * b.label.len()
            })
            .sum()
    }
}

/// Unknown values and dates come last in either direction.
pub(super) fn sort_buckets(buckets: &mut [Bucket], order: BucketOrder, descending: bool) {
    fn nulls_last<T: Ord>(a: &Option<T>, b: &Option<T>, descending: bool) -> Ordering {
        match (a, b) {
            (Some(a), Some(b)) if descending => b.cmp(a),
            (Some(a), Some(b)) => a.cmp(b),
            _ => a.is_none().cmp(&b.is_none()),
        }
    }
    buckets.sort_by(|a, b| {
        match order {
            BucketOrder::Files => nulls_last(&Some(a.files), &Some(b.files), descending),
            BucketOrder::Bytes => {
                let total = |b: &Bucket| Some(b.bytes.saturating_add(b.estimated));
                nulls_last(&total(a), &total(b), descending)
            }
            BucketOrder::Label => nulls_last(&a.value, &b.value, descending),
            BucketOrder::Latest => nulls_last(&a.latest, &b.latest, descending),
        }
        .then_with(|| a.label.cmp(&b.label))
        .then_with(|| a.value.cmp(&b.value))
        .then_with(|| a.set_id.map(|s| s.get()).cmp(&b.set_id.map(|s| s.get())))
    });
}

#[derive(Default)]
pub(super) struct Tally {
    pub files: u64,
    bytes: u64,
    estimated: u64,
    unknown_sizes: u64,
    latest: Option<i64>,
}

impl Tally {
    /// Counts a file with its own size, or else with the size of its posts.
    pub fn add(&mut self, bytes: Option<i64>, posted: Option<i64>, date: Option<i64>) {
        self.files += 1;
        self.unknown_sizes += u64::from(bytes.or(posted).is_none());
        self.bytes = self.bytes.saturating_add(bytes.unwrap_or(0) as u64);
        self.estimated = self.estimated.saturating_add(posted.unwrap_or(0) as u64);
        self.latest = self.latest.max(date);
    }

    pub fn from_parts(
        files: u64,
        bytes: u64,
        estimated: u64,
        unknown_sizes: u64,
        latest: Option<i64>,
    ) -> Self {
        Self {
            files,
            bytes,
            estimated,
            unknown_sizes,
            latest,
        }
    }

    pub fn bytes_known(&self) -> u64 {
        self.bytes
    }

    pub fn bytes_estimated(&self) -> u64 {
        self.estimated
    }

    pub fn unknown_count(&self) -> u64 {
        self.unknown_sizes
    }

    pub fn latest_date(&self) -> Option<i64> {
        self.latest
    }
}

impl Bucket {
    /// The group of `key` with this value. `clock` is the time and the offset of the request.
    pub fn new(
        key: Grouping,
        value: Option<String>,
        set: Option<i64>,
        tally: Tally,
        (now, offset): (i64, i32),
    ) -> Self {
        Self {
            label: value
                .clone()
                .unwrap_or_else(|| key.unknown_label().to_owned()),
            predicate: key.predicate(value.as_deref(), tally.latest, now, offset),
            value,
            set_id: set.map(SetId),
            files: tally.files,
            bytes: tally.bytes,
            estimated: tally.estimated,
            unknown_sizes: tally.unknown_sizes,
            latest: tally.latest,
        }
    }
}

type Bounds = (Option<i64>, Option<i64>);

/// Builds a predicate that matches every member of a combined alias group,
/// keeping raw single-member predicates unchanged when no alias applies.
pub(super) fn alias_predicate(
    key: Grouping,
    value: Option<&str>,
    latest: Option<i64>,
    now: i64,
    offset: i32,
    aliases: &super::aliases::AliasMap,
) -> Option<MemberExpr> {
    alias_predicate_with(key, value, latest, now, offset, aliases, None)
}

pub(super) fn alias_predicate_with(
    key: Grouping,
    value: Option<&str>,
    latest: Option<i64>,
    now: i64,
    offset: i32,
    aliases: &super::aliases::AliasMap,
    names: Option<&super::senders::Names>,
) -> Option<MemberExpr> {
    let single = |val: Option<&str>| {
        if key == Grouping::Attribute(AttributeKey::Sender)
            && let Some(val) = val
        {
            return Some(MemberExpr::Leaf(FieldPredicate::Eq {
                field: AttributeKey::Sender,
                value: super::senders::predicate_spelling_with(
                    val,
                    names.and_then(|n| n.raw_spelling(val)),
                )?,
            }));
        }
        key.predicate(val, latest, now, offset)
    };
    if let (Some(ak), Some(val)) = (key.alias_key(), value)
        && aliases.has_aliases_for(ak)
    {
        let class = aliases.equivalence_class(ak, val);
        if class.len() > 1 {
            let parts: Vec<MemberExpr> = class.iter().filter_map(|m| single(Some(m))).collect();
            if parts.len() != class.len() {
                return None;
            }
            if parts.len() > 1 {
                return Some(MemberExpr::Or(parts));
            }
            if let Some(one) = parts.into_iter().next() {
                return Some(one);
            }
        }
    }
    single(value)
}

impl Grouping {
    pub fn alias_key(self) -> Option<&'static str> {
        match self {
            Self::Attribute(AttributeKey::GroupName) => Some("group_name"),
            Self::Attribute(AttributeKey::ContentType) => Some("content_type"),
            Self::Attribute(AttributeKey::Extension) => Some("extension"),
            Self::Attribute(AttributeKey::Sender) => Some("sender"),
            Self::Attribute(AttributeKey::SetTag) => Some("set_tag"),
            Self::Attribute(AttributeKey::AspectRatioMilli) => Some("aspect_ratio"),
            Self::Attribute(AttributeKey::VideoCodec) => Some("video_codec"),
            Self::Attribute(AttributeKey::AudioCodec) => Some("audio_codec"),
            Self::SubjectPattern => Some("subject_pattern"),
            Self::SubjectStart => Some("subject_start"),
            Self::FilePattern => Some("file_pattern"),
            Self::SetNumber => Some("set_number"),
            _ => None,
        }
    }

    pub fn field(self) -> Option<AttributeKey> {
        match self {
            Self::Attribute(field) => Some(field),
            Self::Day | Self::Month | Self::Age => Some(AttributeKey::PostDateUtc),
            Self::Size => Some(AttributeKey::SizeBytes),
            Self::Resolution => Some(AttributeKey::PixelCount),
            Self::Duration => Some(AttributeKey::DurationMs),
            _ => None,
        }
    }

    pub fn ranges(self, now: i64) -> Vec<(&'static str, Bounds)> {
        if self == Self::Size {
            return vec![
                ("<1MB", (Some(0), Some(999_999))),
                ("1-10MB", (Some(1_000_000), Some(9_999_999))),
                ("10-100MB", (Some(10_000_000), Some(99_999_999))),
                ("100MB-1GB", (Some(100_000_000), Some(999_999_999))),
                (">=1GB", (Some(1_000_000_000), None)),
            ];
        }
        if self == Self::Resolution {
            return vec![
                ("<0.5 MP", (Some(0), Some(499_999))),
                ("0.5-2 MP", (Some(500_000), Some(1_999_999))),
                ("2-8 MP", (Some(2_000_000), Some(7_999_999))),
                (">=8 MP", (Some(8_000_000), None)),
            ];
        }
        if self == Self::Duration {
            return vec![
                ("<1 min", (Some(0), Some(59_999))),
                ("1-10 min", (Some(60_000), Some(599_999))),
                ("10-60 min", (Some(600_000), Some(3_599_999))),
                (">=60 min", (Some(3_600_000), None)),
            ];
        }
        // Future posts belong to the youngest bucket. Skip intervals preceding i64::MIN.
        let mut upper = None;
        let mut result = Vec::new();
        for (label, days) in [("24h", 1), ("7d", 7), ("30d", 30), ("90d", 90)] {
            let lower = now.saturating_sub(days * 86400);
            result.push((label, (Some(lower), upper)));
            upper = lower.checked_sub(1);
            if upper.is_none() {
                return result;
            }
        }
        result.push(("older", (None, upper)));
        result
    }

    pub fn unknown_label(self) -> &'static str {
        match self {
            Self::Attribute(AttributeKey::GroupName) => "Unknown / NZB",
            Self::Attribute(AttributeKey::SetTag) => "Untagged / Ungrouped",
            Self::ReleaseSet => "Ungrouped",
            Self::SetNumber => "No set",
            _ if self.field().is_some_and(AttributeKey::is_media) => "No value read",
            _ => "Unknown",
        }
    }

    pub fn predicate(
        self,
        value: Option<&str>,
        latest: Option<i64>,
        now: i64,
        offset: i32,
    ) -> Option<MemberExpr> {
        let field = self.field()?;
        let Some(value) = value else {
            if field.is_media() {
                // This bucket also holds files the attribute cannot apply to.
                return Some(MemberExpr::Or(vec![
                    MemberExpr::Leaf(FieldPredicate::IsUnknown { field }),
                    MemberExpr::Leaf(FieldPredicate::IsNotApplicable { field }),
                    MemberExpr::Leaf(FieldPredicate::HasConflict { field }),
                ]));
            }
            return Some(MemberExpr::Leaf(FieldPredicate::IsUnknown { field }));
        };
        let bounds = match self {
            Self::Age | Self::Size | Self::Resolution | Self::Duration => {
                self.ranges(now)
                    .into_iter()
                    .find(|(label, _)| *label == value)?
                    .1
            }
            Self::Day => {
                let offset = i128::from(offset);
                let start = (i128::from(latest?) + offset).div_euclid(86400) * 86400 - offset;
                (
                    Some(start.max(i128::from(i64::MIN)) as i64),
                    Some((start + 86399).min(i128::from(i64::MAX)) as i64),
                )
            }
            Self::Month => {
                let (from, until) = month_bounds(latest?, offset);
                (Some(from), Some(until))
            }
            Self::Attribute(AttributeKey::Sender) => {
                return Some(MemberExpr::Leaf(FieldPredicate::Eq {
                    field,
                    value: super::senders::predicate_spelling(value)?,
                }));
            }
            Self::Attribute(_) => {
                return Some(MemberExpr::Leaf(FieldPredicate::Eq {
                    field,
                    value: value.into(),
                }));
            }
            _ => return None,
        };
        let lower = bounds
            .0
            .map(|value| MemberExpr::Leaf(FieldPredicate::GteI64 { field, value }));
        let upper = bounds
            .1
            .map(|value| MemberExpr::Leaf(FieldPredicate::LteI64 { field, value }));
        match (lower, upper) {
            (Some(a), Some(b)) => Some(MemberExpr::And(vec![a, b])),
            (a, b) => a.or(b),
        }
    }
}

// March-based Gregorian eras keep leap days at the end of the year. SQLite's
// built-in calendar returns NULL outside years 0000..9999, which would merge
// known timestamps with the actionable IsUnknown bucket.
pub(super) fn calendar_key(timestamp: i64, offset: i32, month_only: bool) -> String {
    let days = (i128::from(timestamp) + i128::from(offset)).div_euclid(86_400) as i64 + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let march_month = (5 * day_of_year + 2) / 153;
    let month = if march_month < 10 {
        march_month + 3
    } else {
        march_month - 9
    };
    let year = era * 400 + year_of_era + i64::from(month <= 2);
    let day = day_of_year - (153 * march_month + 2) / 5 + 1;
    if month_only {
        format!("{year:04}-{month:02}")
    } else {
        format!("{year:04}-{month:02}-{day:02}")
    }
}

/// The first and last second of the local month that this time belongs to.
fn month_bounds(timestamp: i64, offset: i32) -> (i64, i64) {
    let month = calendar_key(timestamp, offset, true);
    let offset = i128::from(offset);
    let day = (i128::from(timestamp) + offset).div_euclid(86_400);
    let second = |day: i128| {
        (day * 86_400 - offset).clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
    };
    let within = |day: i128| calendar_key(second(day), offset as i32, true) == month;
    let first = (0..31).take_while(|n| within(day - n)).last().unwrap_or(0);
    let last = (0..31).take_while(|n| within(day + n)).last().unwrap_or(0);
    (
        second(day - first),
        second(day + last).saturating_add(86_399),
    )
}

pub(super) fn register_functions(db: &Connection) -> rusqlite::Result<()> {
    use rusqlite::functions::FunctionFlags;
    super::senders::register(db)?;
    super::threaded::register_name_patterns(db)?;
    // Gives a file's number back. The database calls it as it reads the file, which is long
    // before the first row arrives when it has to sort them.
    db.create_scalar_function(
        "counted_as_read",
        1,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DIRECTONLY,
        |ctx| {
            list_jobs::read(1);
            ctx.get::<i64>(0)
        },
    )?;
    db.create_scalar_function(
        "local_calendar_key",
        3,
        FunctionFlags::SQLITE_UTF8
            | FunctionFlags::SQLITE_DETERMINISTIC
            | FunctionFlags::SQLITE_DIRECTONLY,
        |ctx| {
            let offset = ctx.get::<i32>(1)?;
            let month = ctx.get::<bool>(2)?;
            Ok(ctx
                .get::<Option<i64>>(0)?
                .map(|utc| calendar_key(utc, offset, month)))
        },
    )
}

impl Population {
    pub fn with_mode(
        scope: &QueryScope,
        content_type: Option<ContentType>,
        selector: Option<&MemberExpr>,
        hide: bool,
        inputs: &QueryInputs<'_>,
        clock: (i64, i32),
        mode: query::PopulationMode,
    ) -> Result<Self, ContractError> {
        let (now, offset) = clock;
        let (sql, args) =
            query::grouped_population(scope, content_type, selector, hide, inputs, mode)?;
        Ok(Self {
            sql,
            args,
            now,
            offset,
            newsgroups: Newsgroups::default(),
        })
    }

    pub fn bind(&mut self, value: impl Into<Value>) -> String {
        self.args.push(value.into());
        format!("?{}", self.args.len())
    }

    fn range_expression(&mut self, key: Grouping) -> String {
        let col = match key {
            Grouping::Age => "f.post_date_utc".to_owned(),
            Grouping::Size => "f.known_bytes".to_owned(),
            _ => key.field().map(query::scalar).unwrap_or_default(),
        };
        let mut case = String::from("CASE");
        for (label, (lower, upper)) in key.ranges(self.now) {
            let mut conditions = Vec::new();
            if let Some(lo) = lower {
                conditions.push(format!("{col}>={}", self.bind(lo)));
            }
            if let Some(hi) = upper {
                conditions.push(format!("{col}<={}", self.bind(hi)));
            }
            let test = conditions.join(" AND ");
            let value = self.bind(label.to_owned());
            case.push_str(&format!(" WHEN {test} THEN {value}"));
        }
        case + " END"
    }

    /// One value per file, or for collections a JSON array of values.
    pub fn key_expression(&mut self, key: Grouping) -> String {
        use AttributeKey::*;
        use Grouping::*;
        match key {
            Attribute(GroupName) => "f.groups_json".into(),
            Attribute(SetTag) => "f.tags_json".into(),
            ReleaseSet => {
                "(SELECT json_group_array(json_array(m.set_id,coalesce(m.title,'Set '||m.set_id)))
                FROM visible_members m WHERE m.file_id=f.file_id)"
                    .into()
            }
            SetStatus => {
                "CASE WHEN EXISTS (SELECT 1 FROM visible_members m WHERE m.file_id=f.file_id)
                THEN 'in_set' ELSE 'ungrouped' END"
                    .into()
            }
            Attribute(field) => query::group_scalar(field),
            Day | Month => {
                let offset = self.bind(self.offset);
                let month_only = i32::from(key == Month);
                format!("local_calendar_key(f.post_date_utc,{offset},{month_only})")
            }
            Age | Size | Resolution | Duration => self.range_expression(key),
            SubjectPattern => "subject_pattern(f.normalized_subject,f.display_filename)".into(),
            SubjectStart => "subject_start(f.normalized_subject,f.display_filename)".into(),
            SetNumber => "set_number(f.normalized_subject,f.display_filename)".into(),
            FilePattern => "file_pattern(f.normalized_subject,f.display_filename)".into(),
        }
    }

    pub fn narrow(
        &mut self,
        source: &str,
        index: usize,
        key: Grouping,
        value: Option<String>,
        set_id: Option<SetId>,
    ) -> String {
        let test = match key {
            Grouping::Attribute(AttributeKey::Sender) => {
                let expr = self.key_expression(key);
                // Path values are already canonical. Only decode the stored spelling.
                format!("sender_key({expr}) IS {}", self.bind(value))
            }
            Grouping::ReleaseSet => match set_id {
                Some(id) => format!(
                    "EXISTS (SELECT 1 FROM visible_members m WHERE m.file_id=f.file_id AND m.set_id={})",
                    self.bind(id.get())
                ),
                None => {
                    "NOT EXISTS (SELECT 1 FROM visible_members m WHERE m.file_id=f.file_id)".into()
                }
            },
            Grouping::Attribute(AttributeKey::GroupName | AttributeKey::SetTag) => {
                let list = self.key_expression(key);
                match value {
                    Some(value) => format!(
                        "EXISTS (SELECT 1 FROM json_each({list}) j WHERE j.value={})",
                        self.bind(value)
                    ),
                    None => format!("{list} IS NULL"),
                }
            }
            _ => {
                let expr = self.key_expression(key);
                format!("({expr}) IS {}", self.bind(value))
            }
        };
        let next = format!("level_{index}");
        self.sql.push_str(&format!(
            ", {next} AS (SELECT f.* FROM {source} f WHERE {test})"
        ));
        next
    }

    /// Alias-aware narrowing for grouping views and branch expansion (L11).
    pub fn narrow_with_aliases(
        &mut self,
        source: &str,
        index: usize,
        key: Grouping,
        value: Option<String>,
        set_id: Option<SetId>,
        aliases: &super::aliases::AliasMap,
    ) -> String {
        let Some((alias_key, val)) = key
            .alias_key()
            .zip(value.as_deref())
            .filter(|(ak, _)| aliases.has_aliases_for(ak))
        else {
            return self.narrow(source, index, key, value, set_id);
        };
        let class = aliases.equivalence_class(alias_key, val);
        if class.len() <= 1 {
            return self.narrow(source, index, key, value, set_id);
        }
        let placeholders: Vec<String> = class.into_iter().map(|m| self.bind(m)).collect();
        let in_list = placeholders.join(",");
        let test = match key {
            Grouping::Attribute(AttributeKey::Sender) => {
                let expr = self.key_expression(key);
                format!("sender_key({expr}) IN ({in_list})")
            }
            Grouping::Attribute(AttributeKey::GroupName | AttributeKey::SetTag) => {
                let list = self.key_expression(key);
                format!("EXISTS (SELECT 1 FROM json_each({list}) j WHERE j.value IN ({in_list}))")
            }
            _ => {
                let expr = self.key_expression(key);
                format!("({expr}) IN ({in_list})")
            }
        };
        let next = format!("level_{index}");
        self.sql.push_str(&format!(
            ", {next} AS (SELECT f.* FROM {source} f WHERE {test})"
        ));
        next
    }

    /// Count the files of `source` and bucket them by every key in one scan. Without a sizer,
    /// files whose own size is not known count as unknown.
    pub fn tally(
        &mut self,
        db: &Connection,
        source: &str,
        keys: &[Grouping],
        mut sizer: Option<&mut Sizer<'_>>,
    ) -> Result<(u64, Vec<Vec<Bucket>>), ContractError> {
        if keys.is_empty() {
            return Ok((self.count(db, source)?, Vec::new()));
        }
        let columns: String = keys
            .iter()
            .map(|&key| format!(",{}", self.key_expression(key)))
            .collect();
        let sql = format!(
            "{} SELECT f.known_bytes,f.post_date_utc,f.file_id{columns} FROM {source} f",
            self.sql
        );
        let mut stmt = db.prepare(&sql).map_err(persistence)?;
        let mut rows = stmt
            .query(params_from_iter(&self.args))
            .map_err(persistence)?;
        let mut total: u64 = 0;
        let group_name = Grouping::Attribute(AttributeKey::GroupName);
        let aliases = super::aliases::AliasMap::load(db)?;
        let newsgroups = (keys.contains(&group_name))
            .then(|| self.newsgroups.read(db, &aliases))
            .transpose()?;
        // Release sets are keyed by ID; every other grouping by its text.
        type Identity = (Option<i64>, Option<Box<str>>);
        let mut names = super::senders::Names::default();
        let mut tallies: Vec<HashMap<Identity, Tally>> =
            keys.iter().map(|_| HashMap::new()).collect();
        while let Some(row) = rows.next().map_err(persistence)? {
            total += 1;
            if total.is_multiple_of(list_jobs::STEP) {
                list_jobs::read(list_jobs::STEP);
            }
            let bytes: Option<i64> = row.get(0).map_err(persistence)?;
            let date: Option<i64> = row.get(1).map_err(persistence)?;
            let posted = match (&mut sizer, bytes) {
                (Some(sizer), None) => sizer.size(row.get(2).map_err(persistence)?)?,
                _ => None,
            };
            let add = |tally: &mut Tally| tally.add(bytes, posted, date);
            for (index, (key, tally)) in keys.iter().zip(&mut tallies).enumerate() {
                let alias_key = key.alias_key().filter(|ak| aliases.has_aliases_for(ak));
                let value = row
                    .get_ref(index + 3)
                    .and_then(|v| Ok(v.as_str_or_null()?))
                    .map_err(persistence)?;
                match key {
                    Grouping::ReleaseSet => {
                        let sets: Vec<(i64, String)> =
                            serde_json::from_str(value.unwrap_or("[]")).map_err(persistence)?;
                        if sets.is_empty() {
                            add(tally.entry((None, None)).or_default());
                        }
                        for (id, title) in sets {
                            add(tally.entry((Some(id), Some(title.into()))).or_default());
                        }
                    }
                    Grouping::Attribute(AttributeKey::GroupName | AttributeKey::SetTag) => {
                        let mut values: Vec<String> =
                            serde_json::from_str(value.unwrap_or("[]")).map_err(persistence)?;
                        if let Some(newsgroups) = &newsgroups
                            && *key == group_name
                        {
                            values = newsgroups.keep(values);
                        }
                        if let Some(ak) = alias_key {
                            for v in &mut values {
                                let c = aliases.canonical(ak, v);
                                if c != v.as_str() {
                                    *v = c.to_owned();
                                }
                            }
                            values.sort();
                            values.dedup();
                        }
                        if values.is_empty() {
                            add(tally.entry((None, None)).or_default());
                        }
                        for value in values {
                            add(tally.entry((None, Some(value.into()))).or_default());
                        }
                    }
                    Grouping::Attribute(AttributeKey::Sender) => {
                        let mapped = value.map(|raw| {
                            let base = names.observe(raw);
                            match alias_key {
                                Some(ak) => aliases.canonical(ak, base),
                                None => base,
                            }
                        });
                        add(tally.entry((None, mapped.map(Into::into))).or_default())
                    }
                    _ => {
                        let mapped = value.map(|v| match alias_key {
                            Some(ak) => aliases.canonical(ak, v),
                            None => v,
                        });
                        add(tally.entry((None, mapped.map(Into::into))).or_default())
                    }
                }
                // L4: Never discard singleton tallies mid-scan (preserves exactness across
                // repeat-straddling high-cardinality inputs).
                let _ = MAX_DISTINCT;
            }
        }
        list_jobs::read(total % list_jobs::STEP);
        list_jobs::arrange();
        let buckets = keys
            .iter()
            .zip(tallies)
            .map(|(&key, tally)| {
                let alias_key = key.alias_key().filter(|ak| aliases.has_aliases_for(ak));
                tally
                    .into_iter()
                    .map(|((set, value), tally)| {
                        let clock = (self.now, self.offset);
                        let mut bucket = Bucket::new(key, value.map(Into::into), set, tally, clock);
                        if key == Grouping::Attribute(AttributeKey::Sender) {
                            bucket.label = alias_key
                                .and_then(|ak| aliases.label(ak, &bucket.label))
                                .map(str::to_owned)
                                .unwrap_or_else(|| names.label(&bucket.label).to_owned());
                        } else if let Some(ak) = alias_key
                            && let Some(label) = aliases.label(ak, &bucket.label)
                        {
                            bucket.label = label.to_owned();
                        }
                        if (alias_key.is_some() || key == Grouping::Attribute(AttributeKey::Sender))
                            && bucket.value.is_some()
                        {
                            bucket.predicate = alias_predicate_with(
                                key,
                                bucket.value.as_deref(),
                                bucket.latest,
                                self.now,
                                self.offset,
                                &aliases,
                                Some(&names),
                            );
                        }
                        bucket
                    })
                    .collect()
            })
            .collect();
        Ok((total, buckets))
    }

    pub fn count(&self, db: &Connection, source: &str) -> Result<u64, ContractError> {
        db.query_row(
            &format!("{} SELECT count(*) FROM {source}", self.sql),
            params_from_iter(&self.args),
            |r| Ok(r.get::<_, i64>(0)? as u64),
        )
        .map_err(persistence)
    }
}
