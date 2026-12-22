use super::repository::persistence;
use crate::query::{self, QueryInputs};
use bindiggity_contracts::*;
use rusqlite::{Connection, params_from_iter, types::Value};

#[derive(Clone, Copy, PartialEq, Eq)]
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
}

pub(super) struct Population {
    pub sql: String,
    pub args: Vec<Value>,
    now: i64,
    offset: i32,
}

pub(super) struct Bucket {
    pub value: Option<String>,
    pub label: String,
    pub set_id: Option<SetId>,
    pub files: u64,
    pub bytes: u64,
    pub unknown_sizes: u64,
    pub latest: Option<i64>,
    pub predicate: Option<MemberExpr>,
}

type Bounds = (Option<i64>, Option<i64>);

impl Grouping {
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

    fn ranges(self, now: i64) -> Vec<(&'static str, Bounds)> {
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

    fn unknown_label(self) -> &'static str {
        match self {
            Self::Attribute(AttributeKey::GroupName) => "Unknown / NZB",
            Self::Attribute(AttributeKey::SetTag) => "Untagged / Ungrouped",
            Self::ReleaseSet => "Ungrouped",
            _ if self.field().is_some_and(AttributeKey::is_media) => "No value read",
            _ => "Unknown",
        }
    }

    fn predicate(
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
fn calendar_key(timestamp: i64, offset: i32, month_only: bool) -> String {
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

pub(super) fn register_functions(db: &Connection) -> rusqlite::Result<()> {
    use rusqlite::functions::FunctionFlags;
    super::threaded::register_subject_stem(db)?;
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
    pub fn new(
        scope: &QueryScope,
        content_type: Option<ContentType>,
        selector: Option<&MemberExpr>,
        hide: bool,
        inputs: &QueryInputs<'_>,
        now: i64,
        offset: i32,
    ) -> Result<Self, ContractError> {
        let (sql, args) = query::grouped_population(
            scope,
            content_type,
            selector,
            hide,
            inputs,
            query::PopulationMode::GroupedBrowse,
        )?;
        Ok(Self {
            sql,
            args,
            now,
            offset,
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

    /// Return a relation with one row per (file, key identity). Collection facts
    /// are distinct in scoped_ctes, and release membership is unique per file/set.
    fn key_rows(&mut self, key: Grouping, source: &str) -> String {
        use AttributeKey::*;
        use Grouping::*;
        let (join, set_id, expr) = match key {
            Attribute(GroupName) => (
                "LEFT JOIN json_each(f.groups_json) j",
                "NULL",
                "j.value".into(),
            ),
            Attribute(SetTag) => (
                "LEFT JOIN json_each(f.tags_json) j",
                "NULL",
                "j.value".into(),
            ),
            ReleaseSet => (
                "LEFT JOIN visible_members m ON m.file_id=f.file_id",
                "m.set_id",
                "CASE WHEN m.set_id IS NOT NULL THEN coalesce(m.title,'Set '||m.set_id) END".into(),
            ),
            SetStatus => (
                "",
                "NULL",
                "CASE WHEN EXISTS (SELECT 1 FROM visible_members m WHERE m.file_id=f.file_id)
                THEN 'in_set' ELSE 'ungrouped' END"
                    .into(),
            ),
            Attribute(field) => ("", "NULL", query::group_scalar(field)),
            Day | Month => {
                let offset = self.bind(self.offset);
                let month_only = i32::from(key == Month);
                (
                    "",
                    "NULL",
                    format!("local_calendar_key(f.post_date_utc,{offset},{month_only})"),
                )
            }
            Age | Size | Resolution | Duration => ("", "NULL", self.range_expression(key)),
            SubjectPattern => ("", "NULL", "subject_stem(f.normalized_subject)".into()),
        };
        format!(
            "SELECT f.file_id,f.known_bytes,f.post_date_utc,{expr} AS value,{set_id} AS set_id FROM {source} f {join}"
        )
    }

    pub fn narrow(
        &mut self,
        source: &str,
        index: usize,
        key: Grouping,
        value: Option<String>,
        set_id: Option<SetId>,
    ) -> String {
        let rows = self.key_rows(key, "matching");
        let test = if key == Grouping::ReleaseSet {
            format!("k.set_id IS {}", self.bind(set_id.map(|id| id.get())))
        } else {
            format!("k.value IS {}", self.bind(value))
        };
        let next = format!("level_{index}");
        self.sql.push_str(&format!(", {next} AS (SELECT f.* FROM {source} f WHERE f.file_id IN (SELECT k.file_id FROM ({rows}) k WHERE {test}))"));
        next
    }

    pub fn count(&self, db: &Connection, source: &str) -> Result<u64, ContractError> {
        db.query_row(
            &format!("{} SELECT count(*) FROM {source}", self.sql),
            params_from_iter(&self.args),
            |r| Ok(r.get::<_, i64>(0)? as u64),
        )
        .map_err(persistence)
    }

    pub fn buckets(
        &mut self,
        db: &Connection,
        source: &str,
        key: Grouping,
        order: &str,
        limit: i64,
        offset: i64,
    ) -> Result<(u64, Vec<Bucket>), ContractError> {
        let rows = self.key_rows(key, source);
        let label = self.bind(key.unknown_label().to_owned());
        self.sql.push_str(&format!(", buckets AS MATERIALIZED (SELECT value,set_id,coalesce(value,{label}) AS label,count(*) AS files,
            coalesce(sum(known_bytes),0) AS bytes,count(*)-count(known_bytes) AS unknown_sizes,max(post_date_utc) AS latest
            FROM ({rows}) GROUP BY value,set_id)"));
        // Materializing the buckets once also returns the correct total for an
        // empty page (including an offset beyond the final bucket).
        let limit = self.bind(limit);
        let offset = self.bind(offset);
        let order = format!("{order},label,value,set_id");
        let sql=format!("{} SELECT p.*,t.total FROM (SELECT count(*) AS total FROM buckets) t
            LEFT JOIN (SELECT * FROM buckets ORDER BY {order} LIMIT {limit} OFFSET {offset}) p ON true
            ORDER BY {order}",self.sql);
        let mut stmt = db.prepare(&sql).map_err(persistence)?;
        let mut rows = stmt
            .query(params_from_iter(&self.args))
            .map_err(persistence)?;
        let mut total = 0;
        let mut buckets = Vec::new();
        while let Some(row) = rows.next().map_err(persistence)? {
            total = row.get::<_, i64>("total").map_err(persistence)? as u64;
            let Some(files) = row.get::<_, Option<i64>>("files").map_err(persistence)? else {
                continue;
            };
            let value: Option<String> = row.get("value").map_err(persistence)?;
            let latest = row.get("latest").map_err(persistence)?;
            let predicate = key.predicate(value.as_deref(), latest, self.now, self.offset);
            buckets.push(Bucket {
                value,
                label: row.get("label").map_err(persistence)?,
                set_id: row
                    .get::<_, Option<i64>>("set_id")
                    .map_err(persistence)?
                    .map(SetId),
                files: files as u64,
                bytes: row.get::<_, i64>("bytes").map_err(persistence)? as u64,
                unknown_sizes: row.get::<_, i64>("unknown_sizes").map_err(persistence)? as u64,
                latest,
                predicate,
            });
        }
        Ok((total, buckets))
    }
}
