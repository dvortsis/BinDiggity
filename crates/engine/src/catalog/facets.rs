use super::{
    SqliteCatalog,
    grouped::{Grouping, Population},
    repository::{persistence, publication},
};
use bindiggity_contracts::*;
use serde::{Deserialize, Serialize};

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

impl SqliteCatalog {
    pub fn compute_facets(
        &self,
        req: &FacetQueryRequest,
        inline_predicate_rules: &[(i64, String)],
    ) -> Result<FacetQueryResponse, ContractError> {
        let reader = self.checkout_reader()?;
        let tx = reader.unchecked_transaction().map_err(persistence)?;
        let meta = publication(&tx).map_err(persistence)?;
        let inputs = crate::query::QueryInputs {
            search_phrase: req.search_phrase.as_deref(),
            inline_predicate_rules: Some(inline_predicate_rules.to_vec()),
            ..Default::default()
        };
        let population = |content_type, selector: Option<&MemberExpr>| {
            Population::new(
                &req.scope,
                content_type,
                selector,
                req.hide_known_incomplete,
                &inputs,
                req.evaluated_at_utc_secs,
                req.timezone_offset_secs,
            )
        };
        let total_matching =
            population(req.content_type, req.member_selector.as_ref())?.count(&tx, "matching")?;
        let mut facets = Vec::new();
        for &dimension in &req.dimensions {
            let key = Grouping::from(dimension);
            let selector = contextual(req.member_selector.as_ref(), key.field());
            let ty = if dimension == FacetDimension::ContentType {
                None
            } else {
                req.content_type
            };
            let limit = req
                .limit
                .and_then(|n| i64::try_from(n).ok())
                .unwrap_or(i64::MAX);
            let (_, rows) = population(ty, selector.as_ref())?.buckets(
                &tx,
                "matching",
                key,
                "files DESC",
                limit,
                0,
            )?;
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
            if dimension == FacetDimension::ContentType && buckets.len() < limit as usize {
                // Browse has a tab for each type, including tabs with zero matches.
                for ty in [
                    ContentType::Archives,
                    ContentType::Photos,
                    ContentType::Unidentified,
                    ContentType::Videos,
                ] {
                    let name = super::content_type_name(ty);
                    if !buckets.iter().any(|b| b.value.as_deref() == Some(name)) {
                        buckets.push(FacetBucket {
                            value: Some(name.into()),
                            label: name.into(),
                            file_count: 0,
                            total_known_bytes: 0,
                            unknown_size_count: 0,
                            predicate: Some(MemberExpr::Leaf(FieldPredicate::Eq {
                                field: AttributeKey::ContentType,
                                value: name.into(),
                            })),
                        });
                    }
                }
                buckets.truncate(req.limit.unwrap_or(usize::MAX));
            }
            facets.push(FacetGroup { dimension, buckets });
        }
        Ok(FacetQueryResponse {
            meta,
            total_matching,
            facets,
        })
    }
}
