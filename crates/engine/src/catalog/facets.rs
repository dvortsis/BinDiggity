use super::{
    SqliteCatalog,
    aggregate::{Held, Rank},
    browse::{Look, PopulationSpec, ScopeSize},
    file_index::FileIndex,
    grouped::{Bucket, BucketOrder, Grouping, sort_buckets},
    posted_size::{SizeProgress, Sizer},
    repository::{persistence, publication},
    threaded::{ThreadGroupKey, ThreadPathSegment, ThreadSortBy, check_path, narrowing},
};
use crate::query::PopulationMode;
use bindiggity_contracts::*;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::{sync::Arc, time::Duration};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FacetDimension {
    ContentType,
    Extension,
    GroupName,
    Sender,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_crosspost_groups: Option<u32>,
    pub hide_known_incomplete: bool,
    pub evaluated_at_utc_secs: i64,
    pub timezone_offset_secs: i32,
    pub dimensions: Vec<FacetDimension>,
    pub limit: Option<usize>,
    /// Values to pass over, for the next page.
    #[serde(default)]
    pub offset: usize,
    /// Most files first unless given.
    #[serde(default)]
    pub sort_by: Option<ThreadSortBy>,
    #[serde(default)]
    pub ascending: bool,
    /// Only values that contain this text, in any case.
    #[serde(default)]
    pub containing: Option<String>,
    /// Only files in these groups. Like filters, those of a dimension don't limit it.
    #[serde(default)]
    pub within: Vec<ThreadPathSegment>,
    /// Counts files only, which is much cheaper for a large newsgroup.
    #[serde(default)]
    pub without_sizes: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FacetBucket {
    pub value: Option<String>,
    pub label: String,
    pub file_count: u64,
    pub total_known_bytes: u64,
    /// Of the files whose own size is not known, by the size of their posts.
    pub estimated_bytes: u64,
    /// Files that count in neither.
    pub unknown_size_count: u64,
    pub predicate: Option<MemberExpr>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FacetGroup {
    pub dimension: FacetDimension,
    pub buckets: Vec<FacetBucket>,
    /// How many values there are, on this page and the others.
    #[serde(default)]
    pub total_values: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FacetQueryResponse {
    pub meta: QueryPublicationMeta,
    pub total_matching: u64,
    pub facets: Vec<FacetGroup>,
    /// The counts are still being computed. Facets, if there are any, are those of the newest
    /// files, or about right for the content types. Ask again for them.
    #[serde(default)]
    pub pending: bool,
    /// Sizes of some files are still being added up. Ask again for them.
    #[serde(default)]
    pub sizes_pending: bool,
}

impl From<FacetDimension> for Grouping {
    fn from(d: FacetDimension) -> Self {
        use FacetDimension::*;
        match d {
            ContentType => Self::Attribute(AttributeKey::ContentType),
            Extension => Self::Attribute(AttributeKey::Extension),
            GroupName => Self::Attribute(AttributeKey::GroupName),
            Sender => Self::Attribute(AttributeKey::Sender),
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
            | Matches { field: f, .. }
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
        estimated_bytes: 0,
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
            max_crosspost_groups: self.max_crosspost_groups,
            rules: rules.to_vec(),
            now: self.evaluated_at_utc_secs,
            offset: self.timezone_offset_secs,
            mode: PopulationMode::GroupedBrowse,
            path: narrowing(&self.within),
        }
    }

    /// Whether a group in `within` limits this dimension's own values.
    fn is_own(dimension: FacetDimension, key: ThreadGroupKey) -> bool {
        let (own, other) = (Grouping::from(dimension), Grouping::from(key));
        own == other
            || own
                .field()
                .is_some_and(|field| other.field() == Some(field))
    }

    /// The populations to scan, each with the dimensions to count there. The first one is
    /// that of the request itself.
    ///
    /// Dimensions that see the same population share one scan. A dimension
    /// leaves out its own constraint, so a filtered one usually needs its own.
    fn scans(&self, spec: &PopulationSpec) -> Vec<(PopulationSpec, Vec<usize>)> {
        type Scan = (
            Option<ContentType>,
            Option<MemberExpr>,
            Vec<ThreadPathSegment>,
            Vec<usize>,
        );
        let mut scans: Vec<Scan> = vec![(
            self.content_type,
            self.member_selector.clone(),
            self.within.clone(),
            Vec::new(),
        )];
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
            let mut within = self.within.clone();
            within.retain(|segment| !Self::is_own(dimension, segment.key));
            match scans
                .iter_mut()
                .find(|s| s.0 == ty && s.1 == selector && s.2 == within)
            {
                Some(scan) => scan.3.push(index),
                None => scans.push((ty, selector, within, vec![index])),
            }
        }
        scans
            .into_iter()
            .map(|(content_type, selector, within, dimensions)| {
                let scan = PopulationSpec {
                    content_type,
                    selector,
                    path: narrowing(&within),
                    ..spec.clone()
                };
                (scan, dimensions)
            })
            .collect()
    }

    /// Counts all files, or only the newest ones without the index of files.
    fn compute(
        &self,
        db: &Connection,
        spec: &PopulationSpec,
        mut sizer: Sizer<'_>,
        index: Option<&FileIndex>,
    ) -> Result<Counts, ContractError> {
        let mut total = 0;
        let mut found: Vec<Vec<Bucket>> = self.dimensions.iter().map(|_| Vec::new()).collect();
        for (position, (scan, dimensions)) in self.scans(spec).into_iter().enumerate() {
            let keys: Vec<Grouping> = dimensions
                .iter()
                .map(|&i| self.dimensions[i].into())
                .collect();
            let sized = (!self.without_sizes).then_some(&mut sizer);
            let (matching, results) = match index {
                Some(index) => scan.tally(db, index, &keys, sized)?,
                None => {
                    let (mut pop, source) = scan.among_with_aliases(db, &scan.newest(db)?.0)?;
                    pop.tally(db, &source, &keys, sized)?
                }
            };
            if position == 0 {
                total = matching;
            }
            for (index, mut buckets) in dimensions.into_iter().zip(results) {
                let order = match self.sort_by.unwrap_or(ThreadSortBy::Count) {
                    ThreadSortBy::Count => BucketOrder::Files,
                    ThreadSortBy::Label => BucketOrder::Label,
                    ThreadSortBy::LatestDate => BucketOrder::Latest,
                    ThreadSortBy::TotalBytes => BucketOrder::Bytes,
                };
                sort_buckets(&mut buckets, order, !self.ascending);
                found[index] = buckets;
            }
        }
        Ok(Counts {
            total,
            found,
            sizes: sizer.progress,
        })
    }

    /// About how many files of each content type there are. The catalog always knows the
    /// numbers of its newsgroups, but not what a filter or a block rule leaves out. With
    /// `exact`, there is no answer when a file could be left out or counted twice.
    fn content_types(
        &self,
        db: &Connection,
        spec: &PopulationSpec,
        exact: bool,
    ) -> Result<Option<FacetGroup>, ContractError> {
        let all = PopulationSpec {
            content_type: None,
            ..spec.clone()
        };
        if self.dimensions != [FacetDimension::ContentType]
            || !all.rules.is_empty()
            || !all.unfiltered(db)?
        {
            return Ok(None);
        }
        let Some(size) = ScopeSize::of(db, &all)? else {
            return Ok(None);
        };
        if exact && !(self.without_sizes && size.one_newsgroup()) {
            return Ok(None);
        }
        use ContentType::*;
        // In the order of their numbers in `kind`.
        let types = [Photos, Videos, Archives, Unidentified, Nzb];
        let mut buckets: Vec<_> = (types.into_iter().zip(size.kinds(db)?))
            .map(|(ty, files)| FacetBucket {
                file_count: files,
                ..zero_bucket(ty)
            })
            .collect();
        buckets.sort_by_key(|b| std::cmp::Reverse(b.file_count));
        Ok(Some(FacetGroup {
            dimension: FacetDimension::ContentType,
            total_values: buckets.len() as u64,
            buckets,
        }))
    }

    /// The part of the counts that this request asks for.
    fn groups(&self, counts: &Counts) -> Vec<FacetGroup> {
        (self.dimensions.iter().zip(&counts.found))
            .map(|(&dimension, buckets)| self.group(dimension, buckets))
            .collect()
    }

    fn group(&self, dimension: FacetDimension, rows: &[Bucket]) -> FacetGroup {
        let limit = self.limit.unwrap_or(usize::MAX);
        let text = self.containing.as_deref().map(str::trim).unwrap_or("");
        let text = text.to_lowercase();
        let wanted: Vec<&Bucket> = rows
            .iter()
            .filter(|b| text.is_empty() || b.label.to_lowercase().contains(&text))
            .collect();
        let total_values = wanted.len() as u64;
        let mut buckets: Vec<_> = wanted
            .into_iter()
            .skip(self.offset)
            .take(limit)
            .map(|b| FacetBucket {
                value: b.value.clone(),
                label: b.label.clone(),
                file_count: b.files,
                total_known_bytes: b.bytes,
                estimated_bytes: b.estimated,
                unknown_size_count: b.unknown_sizes,
                predicate: b.predicate.clone(),
            })
            .collect();
        if dimension == FacetDimension::ContentType
            && text.is_empty()
            && self.offset == 0
            && buckets.len() < limit
        {
            // Browse has a tab for each type, including tabs with zero matches.
            for ty in [
                ContentType::Archives,
                ContentType::Nzb,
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
        FacetGroup {
            dimension,
            total_values: total_values.max(buckets.len() as u64),
            buckets,
        }
    }
}

/// The values of every dimension with their counts, in display order.
struct Counts {
    total: u64,
    found: Vec<Vec<Bucket>>,
    sizes: SizeProgress,
}

impl Held for Counts {
    fn held_bytes(&self) -> usize {
        self.found.iter().map(Held::held_bytes).sum::<usize>() + self.sizes.held_bytes()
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
        crate::query::validate_crosspost_limit(req.max_crosspost_groups)?;
        check_path(&req.within)?;
        let sizer = Sizer::patient(&tx, &self.posted_sizes)?;
        let index = Some(&*self.file_index);
        let counts = req.compute(&tx, &req.spec(inline_predicate_rules), sizer, index)?;
        Ok(FacetQueryResponse {
            meta,
            total_matching: counts.total,
            facets: req.groups(&counts),
            pending: false,
            sizes_pending: false,
        })
    }

    /// The facets if they are ready within `wait`, and otherwise a response with
    /// `pending` set. They can describe an earlier revision, given in `meta`.
    pub fn browse_facets(
        &self,
        req: &FacetQueryRequest,
        wait: Duration,
    ) -> Result<FacetQueryResponse, ContractError> {
        crate::query::validate_crosspost_limit(req.max_crosspost_groups)?;
        check_path(&req.within)?;
        let (meta, rules, alias_gen) = self.with_reader(|db| {
            let tx = db.unchecked_transaction().map_err(persistence)?;
            Ok((
                publication(&tx).map_err(persistence)?,
                crate::policies::inline_rules(&tx)?,
                super::aliases::read_alias_generation(&tx)?,
            ))
        })?;
        let spec = req.spec(&rules);
        if let Some(types) = self.with_reader(|db| req.content_types(db, &spec, true))? {
            return Ok(FacetQueryResponse {
                meta,
                total_matching: (types.buckets.iter())
                    .filter(|b| match req.content_type {
                        Some(ty) => b.value.as_deref() == Some(super::content_type_name(ty)),
                        None => true,
                    })
                    .map(|b| b.file_count)
                    .sum(),
                facets: vec![types],
                pending: false,
                sizes_pending: false,
            });
        }
        // Pages and searches of one list share the counts.
        let detail = format!(
            "{:?}{:?}{}{}|alias={alias_gen}",
            req.dimensions, req.sort_by, req.ascending, req.without_sizes
        );
        let key = spec.key("facets", &detail, meta.policy_generation);
        let (owned, population) = (req.clone(), spec.clone());
        let sizes = Arc::clone(&self.posted_sizes);
        let index = Arc::clone(&self.file_index);
        let wait = self.aggregates.patience(&key, index.patience(wait));
        let rank = Rank::Beside;
        let found = self.aggregates.get_checked(
            key,
            rank,
            meta.clone(),
            alias_gen,
            wait,
            move |db, _| {
                let sizer = Sizer::hurried(db, &sizes)?;
                owned.compute(db, &population, sizer, Some(&index))
            },
        )?;
        Ok(match found {
            Some(found) => FacetQueryResponse {
                sizes_pending: match req.scans(&spec).pop() {
                    Some((widest, _)) => {
                        self.sizes_pending(&widest, &meta, &key, &found.value.sizes)?
                    }
                    None => false,
                },
                meta: found.meta,
                total_matching: found.value.total,
                facets: req.groups(&found.value),
                pending: false,
            },
            None => FacetQueryResponse {
                meta,
                total_matching: 0,
                facets: match self.with_reader(|db| req.content_types(db, &spec, false))? {
                    Some(types) => vec![types],
                    None => {
                        let look = self.first_look(&key, |db| {
                            let sizer = Sizer::brief(db, &self.posted_sizes);
                            let list = req.compute(db, &spec, sizer, None)?;
                            // Said to be incomplete, because each dimension can have its own files.
                            Ok(Look {
                                list,
                                complete: false,
                            })
                        })?;
                        req.groups(&look.list)
                    }
                },
                pending: true,
                sizes_pending: false,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::browse_tests::{catalog, sql};

    #[test]
    fn pending_content_types_respect_policies_and_filters() {
        let (fx, _, _) = catalog(20);
        let cat = &fx.catalog;
        let mut req = FacetQueryRequest {
            scope: QueryScope::FollowedGroups,
            content_type: None,
            member_selector: None,
            search_phrase: None,
            max_crosspost_groups: None,
            hide_known_incomplete: false,
            evaluated_at_utc_secs: 0,
            timezone_offset_secs: 0,
            dimensions: vec![FacetDimension::ContentType],
            limit: None,
            offset: 0,
            sort_by: None,
            ascending: false,
            containing: None,
            within: vec![],
            without_sizes: true,
        };
        let pending_count = |req: &FacetQueryRequest| {
            let result = cat.browse_facets(req, Duration::ZERO).unwrap();
            assert!(result.pending);
            result.facets[0]
                .buckets
                .iter()
                .map(|b| b.file_count)
                .sum::<u64>()
        };
        assert!(pending_count(&req) >= 20);
        req.search_phrase = Some("nonexistentfilename".into());
        assert_eq!(pending_count(&req), 0);
        req.search_phrase = None;
        sql(
            cat,
            "INSERT INTO policy_rules(axis,target_kind,target_id,enabled)
                  SELECT CASE WHEN file_id%2=0 THEN 'hide' ELSE 'block' END,
                         'logical_file',file_id,1 FROM files WHERE file_id<>1;
                  UPDATE catalog_meta SET policy_generation=policy_generation+1;",
        );
        assert_eq!(pending_count(&req), 1);
        fx.cleanup();
    }
}
