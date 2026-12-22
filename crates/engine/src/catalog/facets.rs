use super::{
    SqliteCatalog,
    browse::{PopulationSpec, ScopeSize},
    grouped::{Bucket, BucketOrder, Grouping, sort_buckets},
    repository::{persistence, publication},
};
use crate::query::{Drive, PopulationMode};
use bindiggity_contracts::*;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FacetDimension {
    ContentType,
    Extension,
    GroupName,
    Sender,
    DateDay,
    AgeBucket,
    SizeBucket,
    Completeness,
    Availability,
    SetStatus,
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

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FacetQueryRequest {
    pub scope: QueryScope,
    pub content_type: Option<ContentType>,
    pub member_selector: Option<MemberExpr>,
    pub search_phrase: Option<String>,
    pub hide_known_incomplete: bool,
    pub evaluated_at_utc_secs: i64,
    pub timezone_offset_secs: i32,
    pub dimensions: Vec<FacetDimension>,
    pub limit: Option<usize>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FacetBucket {
    pub value: Option<String>,
    pub label: String,
    pub file_count: u64,
    pub total_known_bytes: u64,
    pub unknown_size_count: u64,
    pub predicate: Option<MemberExpr>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FacetGroup {
    pub dimension: FacetDimension,
    pub buckets: Vec<FacetBucket>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FacetQueryResponse {
    pub meta: QueryPublicationMeta,
    pub total_matching: u64,
    pub facets: Vec<FacetGroup>,
    /// The counts are still being computed. Ask again for them.
    #[serde(default)]
    pub pending: bool,
}

impl From<FacetDimension> for Grouping {
    fn from(d: FacetDimension) -> Self {
        use FacetDimension::*;
        match d {
            ContentType => Self::Attribute(AttributeKey::ContentType),
            Extension => Self::Attribute(AttributeKey::Extension),
            GroupName => Self::Attribute(AttributeKey::GroupName),
            Sender => Self::Attribute(AttributeKey::Sender),
            DateDay => Self::Day,
            AgeBucket => Self::Age,
            SizeBucket => Self::Size,
            Completeness => Self::Attribute(AttributeKey::Completeness),
            Availability => Self::Attribute(AttributeKey::Availability),
            SetStatus => Self::SetStatus,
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

fn only_field(expr: &MemberExpr, field: AttributeKey) -> bool {
    use FieldPredicate::*;
    match expr {
        MemberExpr::Leaf(
            Eq { field: f, .. }
            | Contains { field: f, .. }
            | GteI64 { field: f, .. }
            | LteI64 { field: f, .. }
            | IsUnknown { field: f }
            | IsNotApplicable { field: f }
            | HasConflict { field: f }
            | NoneInCollection { field: f, .. },
        ) => *f == field,
        MemberExpr::And(v) | MemberExpr::Or(v) => {
            !v.is_empty() && v.iter().all(|e| only_field(e, field))
        }
        MemberExpr::Not(e) => only_field(e, field),
    }
}

fn contextual(selector: Option<&MemberExpr>, field: Option<AttributeKey>) -> Option<MemberExpr> {
    let e = selector?;
    let Some(field) = field else {
        return Some(e.clone());
    };
    if only_field(e, field) {
        return None;
    }
    if let MemberExpr::And(terms) = e {
        return Some(MemberExpr::And(
            terms
                .iter()
                .filter(|e| !only_field(e, field))
                .cloned()
                .collect(),
        ));
    }
    Some(e.clone())
}

fn zero_bucket(ty: ContentType) -> FacetBucket {
    let name = super::content_type_name(ty);
    FacetBucket {
        value: Some(name.into()),
        label: name.into(),
        file_count: 0,
        total_known_bytes: 0,
        unknown_size_count: 0,
        predicate: Some(MemberExpr::Leaf(FieldPredicate::Eq {
            field: AttributeKey::ContentType,
            value: name.into(),
        })),
    }
}

impl FacetQueryRequest {
    fn spec(&self, rules: &[(i64, String)]) -> PopulationSpec {
        PopulationSpec {
            scope: self.scope.clone(),
            content_type: self.content_type,
            selector: self.member_selector.clone(),
            hide_known_incomplete: self.hide_known_incomplete,
            search_phrase: self.search_phrase.clone(),
            rules: rules.to_vec(),
            now: self.evaluated_at_utc_secs,
            offset: self.timezone_offset_secs,
            mode: PopulationMode::GroupedBrowse,
            path: Vec::new(),
        }
    }

    /// Dimensions that see the same population share one scan. A dimension
    /// leaves out its own constraint, so a filtered one usually needs its own.
    fn compute(
        &self,
        db: &Connection,
        spec: &PopulationSpec,
    ) -> Result<(u64, Vec<FacetGroup>), ContractError> {
        type Scan = (Option<ContentType>, Option<MemberExpr>, Vec<usize>);
        let mut scans: Vec<Scan> =
            vec![(self.content_type, self.member_selector.clone(), Vec::new())];
        for (index, &dimension) in self.dimensions.iter().enumerate() {
            let selector = contextual(
                self.member_selector.as_ref(),
                Grouping::from(dimension).field(),
            );
            let ty = if dimension == FacetDimension::ContentType {
                None
            } else {
                self.content_type
            };
            match scans.iter_mut().find(|s| s.0 == ty && s.1 == selector) {
                Some(scan) => scan.2.push(index),
                None => scans.push((ty, selector, vec![index])),
            }
        }
        let mut total_matching = 0;
        let mut facets: Vec<Option<FacetGroup>> = self.dimensions.iter().map(|_| None).collect();
        for (position, (content_type, selector, dimensions)) in scans.into_iter().enumerate() {
            let scan = PopulationSpec {
                content_type,
                selector,
                ..spec.clone()
            };
            let drive = match ScopeSize::read(db, &scan.scope, content_type)? {
                Some(size) => size.drive(db, scan.search_phrase.as_deref())?,
                None => Drive::Files,
            };
            let keys: Vec<Grouping> = dimensions
                .iter()
                .map(|&i| self.dimensions[i].into())
                .collect();
            let (mut pop, source) = scan.build(drive)?;
            let (total, results) = pop.tally(db, &source, &keys)?;
            if position == 0 {
                total_matching = total;
            }
            for (index, buckets) in dimensions.into_iter().zip(results) {
                facets[index] = Some(self.group(self.dimensions[index], buckets));
            }
        }
        Ok((total_matching, facets.into_iter().flatten().collect()))
    }

    fn group(&self, dimension: FacetDimension, mut rows: Vec<Bucket>) -> FacetGroup {
        let limit = self.limit.unwrap_or(usize::MAX);
        sort_buckets(&mut rows, BucketOrder::Files, true);
        rows.truncate(limit);
        let mut buckets: Vec<_> = rows
            .into_iter()
            .map(|b| FacetBucket {
                value: b.value,
                label: b.label,
                file_count: b.files,
                total_known_bytes: b.bytes,
                unknown_size_count: b.unknown_sizes,
                predicate: b.predicate,
            })
            .collect();
        if dimension == FacetDimension::ContentType && buckets.len() < limit {
            // Browse has a tab for each type, including tabs with zero matches.
            for ty in [
                ContentType::Archives,
                ContentType::Photos,
                ContentType::Unidentified,
                ContentType::Videos,
            ] {
                let name = super::content_type_name(ty);
                if !buckets.iter().any(|b| b.value.as_deref() == Some(name)) {
                    buckets.push(zero_bucket(ty));
                }
            }
            buckets.truncate(limit);
        }
        FacetGroup { dimension, buckets }
    }
}

impl SqliteCatalog {
    /// Compute the facets at the current revision, however long that takes.
    pub fn compute_facets(
        &self,
        req: &FacetQueryRequest,
        inline_predicate_rules: &[(i64, String)],
    ) -> Result<FacetQueryResponse, ContractError> {
        let reader = self.checkout_reader()?;
        let tx = reader.unchecked_transaction().map_err(persistence)?;
        let meta = publication(&tx).map_err(persistence)?;
        let (total_matching, facets) = req.compute(&tx, &req.spec(inline_predicate_rules))?;
        Ok(FacetQueryResponse {
            meta,
            total_matching,
            facets,
            pending: false,
        })
    }

    /// The facets if they are ready within `wait`, and otherwise a response with
    /// `pending` set. They can describe an earlier revision, given in `meta`.
    pub fn browse_facets(
        &self,
        req: &FacetQueryRequest,
        wait: Duration,
    ) -> Result<FacetQueryResponse, ContractError> {
        let (meta, rules) = self.with_reader(|db| {
            let tx = db.unchecked_transaction().map_err(persistence)?;
            Ok((
                publication(&tx).map_err(persistence)?,
                crate::policies::inline_rules(&tx)?,
            ))
        })?;
        let spec = req.spec(&rules);
        let detail = format!("{:?}{:?}", req.dimensions, req.limit);
        let key = spec.key("facets", &detail, meta.policy_generation);
        let owned = req.clone();
        let found = self
            .aggregates
            .get(key, meta.clone(), wait, move |db| owned.compute(db, &spec))?;
        Ok(match found {
            Some(found) => FacetQueryResponse {
                meta: found.meta,
                total_matching: found.value.0,
                facets: found.value.1.clone(),
                pending: false,
            },
            None => FacetQueryResponse {
                meta,
                total_matching: 0,
                facets: Vec::new(),
                pending: true,
            },
        })
    }
}
