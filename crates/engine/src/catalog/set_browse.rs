//! Browsing sets, followed by the files that belong to none, for catalogs of any size.
//!
//! Every set has to be examined to order them, so the ordered list of set IDs is
//! computed once and kept by the aggregate cache. A page reads just its own sets.
//! The files after them are paged like any other file list. The cursor names the last
//! row, so rows that a crawl adds meanwhile neither shift nor repeat the rest.
use super::{
    SqliteCatalog,
    aggregate::Rank,
    browse::{
        AggregateWait, Cursor, FileBrowseRequest, PopulationSpec, PopulationSummary, SMALL,
        ScopeSize, file_rows, matches,
    },
    grouped::Grouping,
    read::{BrowseSetItem, browse_set_item, sql_args},
    repository::{persistence, publication},
};
use crate::query::{Drive, QueryInputs, compile_browse};
use bindiggity_contracts::*;
use rusqlite::{Connection, params_from_iter};
use std::{collections::HashMap, sync::Arc, time::Duration};

/// A list that takes longer returns an empty page first, and the caller asks again.
const LIST_WAIT: Duration = Duration::from_secs(2);

pub struct SetBrowsePage {
    pub meta: QueryPublicationMeta,
    pub items: Vec<BrowseSetItem>,
    pub next_cursor: Option<String>,
    pub summary: PopulationSummary,
}

/// Where a page starts.
enum Start {
    /// After this set, or after this many rows when it is gone.
    Set {
        revision: i64,
        policy: i64,
        after: i64,
        rows: u64,
    },
    /// After this file, which belongs to no set.
    File(Cursor),
}

impl Start {
    fn parse(text: &str, sort_keys: usize) -> Result<Self, ContractError> {
        let invalid = || ContractError::InvalidQuery("invalid pagination cursor".into());
        if let Some(file) = text.strip_prefix('f') {
            return Cursor::parse(file, sort_keys).map(Self::File);
        }
        let parts: Vec<_> = text
            .strip_prefix('s')
            .ok_or_else(invalid)?
            .split(':')
            .collect();
        let [revision, policy, after, rows] = parts[..] else {
            return Err(invalid());
        };
        Ok(Self::Set {
            revision: revision.parse().map_err(|_| invalid())?,
            policy: policy.parse().map_err(|_| invalid())?,
            after: after.parse().map_err(|_| invalid())?,
            rows: rows.parse().map_err(|_| invalid())?,
        })
    }

    fn check(&self, meta: &QueryPublicationMeta) -> Result<(), ContractError> {
        match self {
            Self::File(cursor) => cursor.check(meta),
            Self::Set {
                revision, policy, ..
            } if *policy != meta.policy_generation || *revision > meta.catalog_revision => {
                Err(ContractError::StaleRevision)
            }
            Self::Set { .. } => Ok(()),
        }
    }
}

fn set_cursor(meta: &QueryPublicationMeta, after: i64, rows: u64) -> String {
    format!(
        "s{}:{}:{after}:{rows}",
        meta.catalog_revision, meta.policy_generation
    )
}

/// Every set of a query in display order.
struct SetList {
    ids: Arc<Vec<i64>>,
    /// Computed at the current revision, not at an earlier one.
    exact: bool,
}

/// What a request asks for, in the parts that find sets and files.
struct Plan {
    ast: QueryAst,
    search_phrase: Option<String>,
    branch: Option<MemberExpr>,
    /// The files that belong to no visible set.
    files: PopulationSpec,
    size: ScopeSize,
    meta: QueryPublicationMeta,
}

impl Plan {
    /// Sets only, because the files come from their own list.
    fn sets(&self) -> (QueryAst, QueryInputs<'static>) {
        let ast = QueryAst {
            include_singletons_in_sets: false,
            ..self.ast.clone()
        };
        let inputs = QueryInputs {
            inline_predicate_rules: Some(self.files.rules.clone()),
            max_crosspost_groups: self.files.max_crosspost_groups,
            unbounded: true,
            ..Default::default()
        };
        (ast, inputs)
    }

    fn ordered_sets(
        &self,
        catalog: &SqliteCatalog,
        wait: Duration,
    ) -> Result<Option<SetList>, ContractError> {
        let detail = format!(
            "{:?}|{:?}|{:?}|{:?}",
            self.ast.sort_keys, self.ast.member_selector, self.ast.set_gate, self.branch
        );
        let key = self
            .files
            .key("set-list", &detail, self.meta.policy_generation);
        let (ast, _) = self.sets();
        let rules = self.files.rules.clone();
        let max_crosspost_groups = self.files.max_crosspost_groups;
        let (search, branch) = (self.search_phrase.clone(), self.branch.clone());
        let files = self.size.files;
        let list = catalog
            .aggregates
            .get(key, Rank::List, self.meta.clone(), wait, move |db| {
                let drive = list_drive(db, search.as_deref(), files)?;
                let compiled = compile_browse(
                    &ast,
                    &QueryInputs {
                        search_phrase: search.as_deref(),
                        max_crosspost_groups,
                        branch: branch.as_ref(),
                        set_ids_only: true,
                        drive,
                        inline_predicate_rules: Some(rules.clone()),
                        unbounded: true,
                        ..Default::default()
                    },
                )?;
                db.prepare(&compiled.sql)
                    .and_then(|mut q| {
                        q.query_map(params_from_iter(sql_args(&compiled)), |r| r.get(0))?
                            .collect::<rusqlite::Result<Vec<i64>>>()
                    })
                    .map_err(persistence)
            })?;
        Ok(list.map(|list| {
            let exact = list.meta.catalog_revision == self.meta.catalog_revision;
            SetList {
                ids: list.value,
                exact,
            }
        }))
    }

    /// The sets as they are now. One that no longer qualifies is left out.
    fn read_sets(&self, db: &Connection, ids: &[i64]) -> Result<Vec<BrowseSetItem>, ContractError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let (ast, inputs) = self.sets();
        let compiled = compile_browse(
            &ast,
            &QueryInputs {
                search_phrase: self.search_phrase.as_deref(),
                branch: self.branch.as_ref(),
                sets: Some(ids),
                ..inputs
            },
        )?;
        let mut found: HashMap<i64, BrowseSetItem> = HashMap::with_capacity(ids.len());
        let mut query = db.prepare(&compiled.sql).map_err(persistence)?;
        let mut rows = query
            .query(params_from_iter(sql_args(&compiled)))
            .map_err(persistence)?;
        while let Some(row) = rows.next().map_err(persistence)? {
            let id = row.get("set_id").map_err(persistence)?;
            found.insert(id, browse_set_item(row).map_err(persistence)?);
        }
        Ok(ids.iter().filter_map(|id| found.remove(id)).collect())
    }
}

/// The cheapest table to lead the scan for the list of sets.
fn list_drive(db: &Connection, search: Option<&str>, files: u64) -> Result<Drive, ContractError> {
    if matches(db, search, SMALL)?.is_some() {
        return Ok(Drive::Search);
    }
    let members: i64 = db
        .query_row(
            "SELECT coalesce(max(membership_id),0) FROM set_members",
            [],
            |r| r.get(0),
        )
        .map_err(persistence)?;
    Ok(if files < members as u64 / 4 {
        Drive::Scope
    } else {
        Drive::Members
    })
}

impl SqliteCatalog {
    /// Whether [`Self::browse_sets`] serves this query. A set gate also judges the files
    /// outside sets, and those have no tag to sort by, so such queries take the general path.
    pub fn browses_sets_by_position(ast: &QueryAst) -> bool {
        ast.projection == Projection::Sets
            && !matches!(ast.scope, QueryScope::Set(_))
            && (!ast.include_singletons_in_sets
                || (ast.set_gate.is_none()
                    && ast
                        .sort_keys
                        .iter()
                        .all(|key| key.field != AttributeKey::SetTag)))
    }

    fn set_plan(
        &self,
        db: &Connection,
        req: &FileBrowseRequest<'_>,
    ) -> Result<Plan, ContractError> {
        let files = QueryAst {
            projection: Projection::Files,
            set_gate: None,
            ..req.ast.clone()
        };
        let (mut spec, size, meta) = self.browse_spec(
            db,
            &FileBrowseRequest {
                ast: &files,
                ..*req
            },
        )?;
        spec.path.push((Grouping::ReleaseSet, None, None));
        Ok(Plan {
            ast: req.ast.clone(),
            search_phrase: req.search_phrase.map(str::to_owned),
            branch: req.branch.cloned(),
            files: spec,
            size,
            meta,
        })
    }

    /// One page of sets in display order, and after the last set the files that belong to none.
    pub fn browse_sets(
        &self,
        req: FileBrowseRequest<'_>,
        wait: AggregateWait,
    ) -> Result<SetBrowsePage, ContractError> {
        let start = req
            .cursor
            .filter(|c| !c.is_empty())
            .map(|c| Start::parse(c, req.ast.sort_keys.len()))
            .transpose()?;
        let limit = req.ast.page_size as usize;
        let reader = self.checkout_reader()?;
        // The list can take long. Do not hold an old snapshot meanwhile.
        let plan = self.set_plan(&reader, &req)?;
        if let Some(start) = &start {
            start.check(&plan.meta)?;
        }
        let list = plan.ordered_sets(self, LIST_WAIT)?;
        let tx = reader.unchecked_transaction().map_err(persistence)?;
        let meta = publication(&tx).map_err(persistence)?;
        if meta.policy_generation != plan.meta.policy_generation {
            return Err(ContractError::StaleRevision);
        }
        let Some(SetList { ids: list, exact }) = list else {
            return Ok(SetBrowsePage {
                next_cursor: Some(
                    req.cursor
                        .filter(|c| !c.is_empty())
                        .map_or_else(|| set_cursor(&meta, 0, 0), str::to_owned),
                ),
                meta,
                items: Vec::new(),
                summary: PopulationSummary {
                    total: plan.size.files,
                    total_is_exact: false,
                    pending: true,
                    hierarchy: Vec::new(),
                },
            });
        };
        let (from, mut rows, after_file) = match start {
            None => (0, 0, None),
            Some(Start::Set { after, rows, .. }) => {
                let from = list
                    .iter()
                    .position(|&id| id == after)
                    .map_or(rows as usize, |i| i + 1);
                (from.min(list.len()), rows, None)
            }
            Some(Start::File(cursor)) => (list.len(), cursor.rows, Some(cursor)),
        };
        let until = from.saturating_add(limit).min(list.len());
        let mut items = plan.read_sets(&tx, &list[from..until])?;
        rows += items.len() as u64;
        let mut next_cursor =
            (until < list.len()).then(|| set_cursor(&meta, list[until - 1], rows));
        if next_cursor.is_none() && req.ast.include_singletons_in_sets {
            let left = limit.saturating_sub(items.len());
            next_cursor = if left == 0 {
                let last = until.checked_sub(1).map_or(0, |i| list[i]);
                Some(set_cursor(&meta, last, rows))
            } else {
                let after = after_file.and_then(|c| c.after);
                let page = plan.files.page(
                    &tx,
                    &self.file_index,
                    &plan.size,
                    &req.ast.sort_keys,
                    after,
                    0,
                    left,
                )?;
                let files = file_rows(&tx, &page.ids)?;
                rows += files.len() as u64;
                items.extend(files.into_iter().map(BrowseSetItem::Singleton));
                page.next
                    .map(|p| format!("f{}", Cursor::format(&meta, &p, rows)))
            };
        }
        let mut summary = if req.ast.include_singletons_in_sets {
            self.summary(&tx, plan.files, &plan.size, &meta, &[], wait)?
        } else {
            no_files()
        };
        summary.total += list.len() as u64;
        summary.total_is_exact &= exact;
        Ok(SetBrowsePage {
            meta,
            items,
            next_cursor,
            summary,
        })
    }

    /// The count alone, for a page that was returned before it was ready.
    pub fn browse_sets_summary(
        &self,
        req: FileBrowseRequest<'_>,
        wait: AggregateWait,
    ) -> Result<(QueryPublicationMeta, PopulationSummary), ContractError> {
        let reader = self.checkout_reader()?;
        let plan = self.set_plan(&reader, &req)?;
        drop(reader);
        let Some(SetList { ids: list, exact }) = plan.ordered_sets(self, wait.large)? else {
            return Ok((
                plan.meta,
                PopulationSummary {
                    total: plan.size.files,
                    total_is_exact: false,
                    pending: true,
                    hierarchy: Vec::new(),
                },
            ));
        };
        let mut summary = if req.ast.include_singletons_in_sets {
            let reader = self.checkout_reader()?;
            self.summary(&reader, plan.files, &plan.size, &plan.meta, &[], wait)?
        } else {
            no_files()
        };
        summary.total += list.len() as u64;
        summary.total_is_exact &= exact;
        Ok((plan.meta, summary))
    }
}

fn no_files() -> PopulationSummary {
    PopulationSummary {
        total: 0,
        total_is_exact: true,
        pending: false,
        hierarchy: Vec::new(),
    }
}
