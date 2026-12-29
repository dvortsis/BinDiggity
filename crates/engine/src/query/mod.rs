//! Version-one query compilation. SQL parameters are numbered so a bound value
//! can be reused in multiple clauses without depending on traversal order.

use crate::catalog::interface::{CompiledQueryRequest, SqlParam};
use bindiggity_contracts::*;
use rusqlite::{Connection, Row, params_from_iter, types::ToSql};
use std::collections::BTreeMap;

mod expr;
pub(crate) mod pattern;

/// What `LIKE … ESCAPE '\\'` needs for a pattern of the `matches` predicate.
pub(crate) fn like_operand(pattern: &str) -> Result<String, ContractError> {
    Ok(pattern::Pattern::parse(pattern)?.like())
}
pub(crate) use expr::{scalar, text_scalar as group_scalar};
#[cfg(test)]
mod tests;

/// Optional observations that schema 0001 cannot persist. Missing tags are
/// unknown, while a present, empty list is a known observation.
#[derive(Default, Debug)]
pub struct FileFacts {
    pub tags: Option<Vec<String>>,
    pub not_applicable: Vec<AttributeKey>,
    pub conflicts: Vec<AttributeKey>,
}

#[derive(Default)]
pub struct QueryInputs<'a> {
    pub facts: BTreeMap<FileId, FileFacts>,
    /// Intersect the selector with this branch *after* evaluating the gate on E.
    pub branch: Option<&'a MemberExpr>,
    /// Optional literal FTS5 phrase filter on the population.
    pub search_phrase: Option<&'a str>,
    /// Maximum number of visible newsgroups for a file, including those outside the scope.
    pub max_crosspost_groups: Option<u32>,
    /// Omit SQL `LIMIT` so repository pagination can count total matches and slice arbitrary pages.
    pub unbounded: bool,
    /// Logical files denied by enabled hide/block `predicate` rules, already resolved by
    /// `PolicyEngine::resolve_predicate_denied_files` (rule-scoped exceptions applied).
    /// `None` keeps the fail-closed behavior: any enabled predicate denial hides every file.
    /// `Some` also enables rule-scoped `policy_rule_exceptions` (schema 0004) on every denial.
    pub resolved_predicate_denials: Option<Vec<FileId>>,
    /// Canonical hide/block predicates from the read snapshot, keyed by rule ID.
    pub inline_predicate_rules: Option<Vec<(i64, String)>>,
    /// Look only at these files, by primary key, instead of the whole scope.
    pub candidates: Option<&'a [FileId]>,
    /// For the sets projection: look only at these sets, by primary key.
    pub sets: Option<&'a [i64]>,
    /// For the sets projection: return only the ordered `set_id`s.
    pub set_ids_only: bool,
    /// Which table leads the scan. This never changes the result, only its cost.
    #[doc(hidden)]
    pub drive: Drive,
    /// Reads this newsgroup with [`Drive::Scope`], when a later condition limits the files to
    /// it anyway.
    #[doc(hidden)]
    pub lead_group: Option<&'a str>,
}

/// The leading table for a population scan. SQLite has no statistics that
/// relate a newsgroup to the catalog around it, so the caller, which knows the
/// row counts, decides.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum Drive {
    /// Walk `files` by content type and test the scope per row.
    #[default]
    Files,
    /// Collect the scope's file IDs first: right for a small part of the catalog.
    Scope,
    /// Test only the file IDs in the JSON array bound to parameter 1.
    Ids,
    /// Collect the full-text matches first.
    Search,
    /// Collect the members of sets first: all that a list of sets needs.
    Members,
}

#[derive(Default)]
struct Compiler {
    params: Vec<SqlParam>,
    patterns: usize,
    /// The first condition that cannot be compiled. Whoever uses the SQL must look here first.
    error: Option<ContractError>,
}

impl Compiler {
    fn bind(&mut self, param: SqlParam) -> String {
        self.params.push(param);
        format!("?{}", self.params.len())
    }
    fn checked(&mut self) -> Result<(), ContractError> {
        self.error.take().map_or(Ok(()), Err)
    }
    /// `checked` where only a database error can be returned.
    fn checked_sql(&mut self) -> rusqlite::Result<()> {
        self.checked()
            .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))
    }
    fn integer(&mut self, val: i64) -> String {
        self.bind(SqlParam::I64(val))
    }
    fn text(&mut self, val: &str) -> String {
        self.bind(SqlParam::Text(val.to_owned()))
    }
}

fn content_name(t: ContentType) -> &'static str {
    match t {
        ContentType::Photos => "photos",
        ContentType::Videos => "videos",
        ContentType::Archives => "archives",
        ContentType::Nzb => "nzb",
        ContentType::Unidentified => "unidentified",
    }
}

const GROUP_SOURCES: &str = "FROM file_segments seg
    JOIN article_locations loc ON loc.article_id=seg.article_id
    JOIN numbering_epochs ep ON ep.epoch_id=loc.epoch_id
    JOIN newsgroups ng ON ng.group_id=ep.group_id
    WHERE seg.file_id=raw.file_id AND NOT EXISTS
      (SELECT 1 FROM denied d WHERE d.target_kind='source_observation' AND d.target_id=loc.location_id";

/// Rule-scoped exception filter for a `denied d` row. Empty unless exceptions are honored,
/// because schema-0001-only oracle fixtures have no `policy_rule_exceptions` table.
fn exempt(honor: bool, kind: &str, target: &str) -> String {
    if honor {
        format!(
            " AND NOT EXISTS (SELECT 1 FROM policy_rule_exceptions ex
              WHERE ex.rule_id=d.rule_id AND ex.target_kind='{kind}' AND ex.target_id={target})"
        )
    } else {
        String::new()
    }
}

/// Matches files known only from an NZB, whose groups are the ones the NZB names. A crawled
/// file has locations, and only those decide its groups, so hiding them keeps it hidden.
const NZB_GROUPS: &str = "FROM nzb_file_groups ng WHERE ng.file_id=raw.file_id AND NOT EXISTS
    (SELECT 1 FROM file_segments seg JOIN article_locations loc ON loc.article_id=seg.article_id
     WHERE seg.file_id=raw.file_id)";

/// Logical files matching a personal predicate rule across the whole catalog, independent of
/// content type, follow state, or query scope (a file known only from an NZB has the groups the NZB names).
/// Release-set tags come from visible memberships. Non-persisted conflict and applicability facts remain unknown.
fn predicate_candidates() -> String {
    format!(
        "SELECT raw.*,(SELECT CASE WHEN count(*)>0 THEN json_group_array(DISTINCT s.set_tag) END
                FROM set_members m JOIN sets s USING(set_id) WHERE m.file_id=raw.file_id AND s.set_tag IS NOT NULL
                AND NOT EXISTS(SELECT 1 FROM policy_rules d WHERE d.enabled AND d.axis IN ('hide','block')
                  AND ((d.target_kind='membership' AND d.target_id=m.membership_id) OR (d.target_kind='real_set' AND d.target_id=s.set_id))
                  AND NOT EXISTS(SELECT 1 FROM policy_rule_exceptions ex WHERE ex.rule_id=d.rule_id AND ex.target_kind=d.target_kind AND ex.target_id=d.target_id))) AS tags_json,0 AS na,0 AS conflict,
            coalesce((SELECT CASE WHEN count(*)>0 THEN json_group_array(DISTINCT ng.group_name) END
             FROM file_segments seg
             JOIN article_locations loc ON loc.article_id=seg.article_id
             JOIN numbering_epochs ep ON ep.epoch_id=loc.epoch_id
             JOIN newsgroups ng ON ng.group_id=ep.group_id
             WHERE seg.file_id=raw.file_id),
             (SELECT CASE WHEN count(*)>0 THEN json_group_array(ng.group_name) END {NZB_GROUPS})) AS groups_json
          FROM files raw"
    )
}

/// One condition that holds when any of these does. SQLite allows a depth of 1,000, which a
/// plain chain of a few hundred rules exceeds, so the tree is balanced.
fn any_of(tests: &[String]) -> String {
    match tests {
        [] => "FALSE".into(),
        [test] => test.clone(),
        _ => {
            let (left, right) = tests.split_at(tests.len() / 2);
            format!("({} OR {})", any_of(left), any_of(right))
        }
    }
}

/// `predicate_candidates` for the one file named by an enclosing `raw` row.
/// Its columns are only computed when a rule reads them.
fn correlated_candidate() -> String {
    format!(
        "{} WHERE cand.file_id=raw.file_id",
        predicate_candidates()
            .replace("raw.", "cand.")
            .replace("files raw", "files cand")
    )
}

fn predicate_selection(c: &mut Compiler, expr: &MemberExpr, only: Option<FileId>) -> String {
    if only.is_none()
        && let Some(files) = c.listed(expr)
    {
        return format!("SELECT f.file_id FROM ({files}) f");
    }
    let selector = c.member(expr);
    let restrict = match only {
        Some(id) => format!("WHERE raw.file_id={}", c.integer(id.get())),
        None => c
            .indexed(expr)
            .map(|condition| format!("WHERE {condition}"))
            .unwrap_or_default(),
    };
    format!(
        "WITH candidates AS ({} {restrict}) SELECT f.file_id FROM candidates f WHERE ({selector}) IS TRUE",
        predicate_candidates()
    )
}

fn sql_values(params: &[SqlParam]) -> impl Iterator<Item = &dyn ToSql> {
    params.iter().map(|p| -> &dyn ToSql {
        match p {
            SqlParam::I64(v) => v,
            SqlParam::Text(v) => v,
        }
    })
}

/// Whether a condition that is about to be stored can be compiled.
pub(crate) fn check_predicate(expr: &MemberExpr) -> Result<(), ContractError> {
    let mut c = Compiler::default();
    c.member(expr);
    c.checked()
}

pub(crate) fn predicate_match_count(db: &Connection, expr: &MemberExpr) -> rusqlite::Result<u64> {
    let mut c = Compiler::default();
    let selection = predicate_selection(&mut c, expr, None);
    c.checked_sql()?;
    db.query_row(
        &format!("SELECT count(*) FROM ({selection})"),
        params_from_iter(sql_values(&c.params)),
        |r| Ok(r.get::<_, i64>(0)? as u64),
    )
}

pub(crate) fn predicate_matching_file_ids(
    db: &Connection,
    expr: &MemberExpr,
    only: Option<FileId>,
) -> rusqlite::Result<Vec<FileId>> {
    let mut c = Compiler::default();
    let sql = predicate_selection(&mut c, expr, only) + " ORDER BY f.file_id";
    c.checked_sql()?;
    let values = sql_values(&c.params);
    let mut stmt = db.prepare(&sql)?;
    let mut out = Vec::new();
    for row in stmt.query_map(params_from_iter(values), |r| r.get::<_, i64>(0))? {
        out.push(FileId(row?));
    }
    Ok(out)
}

/// Those of `files` that match. One query for all of them.
pub(crate) fn predicate_matches_among(
    db: &Connection,
    expr: &MemberExpr,
    files: &str,
) -> rusqlite::Result<Vec<i64>> {
    let mut c = Compiler::default();
    let selector = c.member(expr);
    let files = c.text(files);
    let sql = format!(
        "WITH candidates AS ({} WHERE raw.file_id IN (SELECT value FROM json_each({files})))
         SELECT f.file_id FROM candidates f WHERE ({selector}) IS TRUE",
        predicate_candidates()
    );
    c.checked_sql()?;
    db.prepare(&sql)?
        .query_map(params_from_iter(sql_values(&c.params)), |r| r.get(0))?
        .collect()
}

fn ordering(sort_keys: &[SortKey], sets: bool, tie_breaker: &str) -> String {
    let mut keys = Vec::new();
    for key in sort_keys {
        let col = if sets && key.field == AttributeKey::SetTag {
            "s.set_tag".into()
        } else if sets {
            // Set-level ordering uses the lowest known eligible member value.
            format!("min({})", expr::scalar(key.field))
        } else {
            expr::scalar(key.field)
        };
        let dir = match key.direction {
            SortDirection::Asc => "ASC",
            SortDirection::Desc => "DESC",
        };
        let nulls = match key.null_ordering {
            NullOrdering::UnknownLast => "LAST",
            NullOrdering::UnknownFirst => "FIRST",
        };
        keys.push(format!("{col} {dir} NULLS {nulls}"));
    }
    keys.push(tie_breaker.into());
    keys.join(", ")
}

pub fn compile_query(ast: &QueryAst) -> Result<CompiledQueryRequest, ContractError> {
    compile_with_inputs(ast, &QueryInputs::default())
}

pub fn compile_with_inputs(
    ast: &QueryAst,
    inputs: &QueryInputs<'_>,
) -> Result<CompiledQueryRequest, ContractError> {
    compile(ast, inputs, false)
}

/// Browse results can include a tagged file for a singleton. Repository/oracle set queries
/// keep their original real-set-only row contract.
pub fn compile_browse(
    ast: &QueryAst,
    inputs: &QueryInputs<'_>,
) -> Result<CompiledQueryRequest, ContractError> {
    compile(ast, inputs, true)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PopulationMode {
    QueryV1,
    GroupedBrowse,
    CategoryDelete,
}

pub(crate) fn validate_crosspost_limit(limit: Option<u32>) -> Result<(), ContractError> {
    if limit.is_some_and(|n| !(2..=50).contains(&n)) {
        return Err(ContractError::InvalidQuery(
            "max_crosspost_groups must be between 2 and 50".into(),
        ));
    }
    Ok(())
}

fn scoped_ctes(
    c: &mut Compiler,
    scope: &QueryScope,
    content_type: Option<ContentType>,
    hide_known_incomplete: bool,
    inputs: &QueryInputs<'_>,
    mode: PopulationMode,
) -> Result<String, ContractError> {
    // A leading ID list must not lose to the content type index.
    let unindexed = if inputs.drive == Drive::Files
        && inputs.sets.is_none()
        && !matches!(scope, QueryScope::Set(_))
    {
        ""
    } else {
        "+"
    };
    let type_filter = content_type
        .map(|t| format!("{unindexed}raw.content_type={}", c.text(content_name(t))))
        .unwrap_or_else(|| "1".into());
    let honor =
        inputs.resolved_predicate_denials.is_some() || inputs.inline_predicate_rules.is_some();
    let group_sources = format!(
        "{GROUP_SOURCES}{})",
        exempt(honor, "source_observation", "loc.location_id")
    );
    // The newsgroups list their files by type, and one with 40 million files can have a
    // thousand of a type.
    let kind = content_type.map_or_else(String::new, |t| format!(" AND fg.kind={}", t as u8));
    let leading = match (inputs.drive, scope) {
        (Drive::Ids, _) => " AND raw.file_id IN (SELECT value FROM json_each(?1))".to_owned(),
        (Drive::Scope, _) if inputs.lead_group.is_some() => format!(
            " AND raw.file_id IN (SELECT fg.file_id FROM file_groups fg
            WHERE fg.group_id=(SELECT group_id FROM newsgroups WHERE group_name={}){kind})",
            c.text(inputs.lead_group.unwrap_or_default())
        ),
        (Drive::Scope, QueryScope::FollowedGroups) => {
            format!(
                " AND raw.file_id IN (SELECT fg.file_id FROM file_groups fg
                WHERE fg.group_id IN (SELECT group_id FROM newsgroups WHERE followed=1){kind})"
            )
        }
        (Drive::Scope, QueryScope::Group(id)) => format!(
            " AND raw.file_id IN (SELECT fg.file_id FROM file_groups fg WHERE fg.group_id={}{kind})",
            c.integer(id.get())
        ),
        (Drive::Scope, QueryScope::VirtualGroups(ids)) => {
            let ids: Vec<_> = ids.iter().map(|id| c.integer(id.get())).collect();
            format!(
                " AND raw.file_id IN (SELECT fg.file_id FROM file_groups fg WHERE fg.group_id IN ({}){kind})",
                ids.join(",")
            )
        }
        (Drive::Members, _) => " AND raw.file_id IN (SELECT file_id FROM set_members)".to_owned(),
        // One set is always a small part of the catalog.
        (_, QueryScope::Set(id)) => format!(
            " AND raw.file_id IN (SELECT file_id FROM set_members WHERE set_id={})",
            c.integer(id.get())
        ),
        _ => String::new(),
    };
    // `file_groups` holds the newsgroups of crawled and NZB files alike, except that it knows
    // nothing of hidden observations. Oracle fixtures use schema 0001, which has neither table.
    let by_group = |filter: &str| {
        let crawled = format!("EXISTS (SELECT 1 {group_sources} AND {filter})");
        if !honor {
            return crawled;
        }
        format!(
            "CASE WHEN EXISTS (SELECT 1 FROM denied WHERE target_kind='source_observation')
              THEN {crawled} OR EXISTS (SELECT 1 {NZB_GROUPS} AND ng.group_name IN
                (SELECT ng.group_name FROM newsgroups ng WHERE {filter}))
              ELSE EXISTS (SELECT 1 FROM file_groups fg JOIN newsgroups ng ON ng.group_id=fg.group_id
                WHERE fg.file_id=raw.file_id AND {filter}) END"
        )
    };
    let scope = match scope {
        QueryScope::Set(id) => {
            let id = c.integer(id.get());
            format!(
                "EXISTS (SELECT 1 FROM visible_members m WHERE m.file_id=raw.file_id AND m.set_id={id} AND m.content_type=raw.content_type)"
            )
        }
        QueryScope::FollowedGroups => by_group("ng.followed=1"),
        QueryScope::Group(id) => by_group(&format!("ng.group_id={}", c.integer(id.get()))),
        QueryScope::VirtualGroups(ids) => {
            let ids = ids
                .iter()
                .map(|id| c.integer(id.get()))
                .collect::<Vec<_>>()
                .join(",");
            by_group(&format!("ng.group_id IN ({ids})"))
        }
    };
    let file_denial = if mode == PopulationMode::CategoryDelete {
        // Hide/block controls presentation and retrieval. Explicit category cleanup
        // also applies to hidden files in the requested scope.
        String::new()
    } else if let Some(rules) = &inputs.inline_predicate_rules {
        let mut tests = Vec::new();
        for (id, body) in rules {
            let expr = crate::policies::parse_predicate_rule(body)?;
            // `parse_predicate_rule` held the rule to the limit. Rules must not use up the
            // allowance of the search, or enough of them would refuse every list.
            let counted = std::mem::take(&mut c.patterns);
            let predicate = c.member(&expr);
            c.patterns = counted;
            let rule = c.integer(*id);
            tests.push(format!("(({predicate}) IS TRUE AND NOT EXISTS(SELECT 1 FROM policy_rule_exceptions ex WHERE ex.rule_id={rule} AND ex.target_kind='logical_file' AND ex.target_id=f.file_id))"));
        }
        let direct = exempt(true, "logical_file", "raw.file_id");
        let mut denial = format!(
            "AND NOT EXISTS (SELECT 1 FROM denied d WHERE d.target_kind='logical_file' AND d.target_id=raw.file_id{direct})"
        );
        if !tests.is_empty() {
            denial.push_str(&format!(
                " AND NOT EXISTS(SELECT 1 FROM ({}) f WHERE {})",
                correlated_candidate(),
                any_of(&tests)
            ));
        }
        denial
    } else {
        match &inputs.resolved_predicate_denials {
        None => "AND NOT EXISTS (SELECT 1 FROM denied d WHERE (d.target_kind='logical_file' AND d.target_id=raw.file_id)
          OR d.target_kind='predicate')"
            .to_owned(),
        Some(ids) => {
            let ids = serde_json::Value::from(ids.iter().map(|id| id.get()).collect::<Vec<_>>());
            let bound = c.text(&ids.to_string());
            format!(
                "AND NOT EXISTS (SELECT 1 FROM denied d WHERE d.target_kind='logical_file' AND d.target_id=raw.file_id{})
          AND raw.file_id NOT IN (SELECT value FROM json_each({bound}))",
                exempt(honor, "logical_file", "raw.file_id")
            )
        }
    }
    };
    let membership_exempt = exempt(honor, "membership", "m.membership_id");
    let set_exempt = exempt(honor, "real_set", "s.set_id");
    let observations: Vec<_> = inputs
        .facts
        .iter()
        .map(|(id, facts)| {
            let mask =
                |fields: &[AttributeKey]| fields.iter().fold(0i64, |mask, &f| mask | field_bit(f));
            serde_json::json!([
                id.get(),
                facts.tags,
                mask(&facts.not_applicable),
                mask(&facts.conflicts)
            ])
        })
        .collect();
    let facts = c.text(&serde_json::Value::Array(observations).to_string());
    let complete = if hide_known_incomplete {
        "raw.completeness <> 'known_incomplete'"
    } else {
        "1"
    };
    let search = if let Some(phrase) = inputs.search_phrase {
        let literal = format!("\"{}\"", phrase.replace('"', "\"\""));
        let literal = c.text(&literal);
        if inputs.drive == Drive::Ids || inputs.candidates.is_some() || inputs.sets.is_some() {
            // One index probe per candidate, not the full match list per batch.
            format!(
                "EXISTS (SELECT 1 FROM files_fts WHERE files_fts MATCH {literal} AND files_fts.rowid=raw.file_id)"
            )
        } else {
            format!("raw.file_id IN (SELECT rowid FROM files_fts WHERE files_fts MATCH {literal})")
        }
    } else {
        "1".into()
    };
    // CROSS JOIN fixes the join order, so a short candidate list never scans the catalog.
    let files = match inputs.candidates {
        Some(ids) => {
            let ids = serde_json::Value::from(ids.iter().map(|id| id.get()).collect::<Vec<_>>());
            format!(
                "json_each({}) candidate CROSS JOIN files raw ON raw.file_id=candidate.value",
                c.text(&ids.to_string())
            )
        }
        None => "files raw".into(),
    };
    // V1 queries carry independent member tag observations in FileFacts.
    // Grouped browsing explicitly projects the tags of visible release sets.
    let tags = if mode != PopulationMode::QueryV1 {
        "(SELECT CASE WHEN count(*)>0 THEN json_group_array(DISTINCT v.set_tag) END FROM visible_members v
        WHERE v.file_id=raw.file_id AND v.set_tag IS NOT NULL)"
    } else {
        "facts.tags"
    };
    let groups = if honor {
        format!(
            "CASE WHEN EXISTS (SELECT 1 FROM denied WHERE target_kind='source_observation')
              THEN coalesce((SELECT CASE WHEN count(*)>0 THEN json_group_array(DISTINCT ng.group_name) END {group_sources}),
                (SELECT CASE WHEN count(*)>0 THEN json_group_array(ng.group_name) END {NZB_GROUPS}))
              ELSE coalesce((SELECT CASE WHEN count(*)>0 THEN json_group_array(ng.group_name) END
                FROM file_groups fg JOIN newsgroups ng ON ng.group_id=fg.group_id WHERE fg.file_id=raw.file_id),
                (SELECT CASE WHEN count(*)>0 THEN json_group_array(ng.group_name) END {NZB_GROUPS})) END"
        )
    } else {
        format!(
            "(SELECT CASE WHEN count(*)>0 THEN json_group_array(DISTINCT ng.group_name) END {group_sources})"
        )
    };
    // Reuse the policy-aware group projection. Keep the original SQL for unrestricted requests.
    let (scope_name, filter) = if let Some(limit) = inputs.max_crosspost_groups {
        validate_crosspost_limit(Some(limit))?;
        let bound = c.integer(i64::from(limit));
        (
            "with_groups",
            format!(
                ", scoped AS (SELECT f.* FROM with_groups f WHERE coalesce(json_array_length(f.groups_json), 0) <= {bound})"
            ),
        )
    } else {
        ("scoped", String::new())
    };
    Ok(format!("WITH denied AS (
        SELECT rule_id,axis,target_kind,target_id FROM policy_rules WHERE enabled=1 AND axis IN ('hide','block')
      ), visible_members AS (
        SELECT m.file_id,m.set_id,m.ordinal,s.title,s.set_tag,s.content_type FROM set_members m JOIN sets s USING(set_id)
        WHERE NOT EXISTS (SELECT 1 FROM denied d WHERE d.target_kind='membership' AND d.target_id=m.membership_id{membership_exempt})
          AND NOT EXISTS (SELECT 1 FROM denied d WHERE d.target_kind='real_set' AND d.target_id=s.set_id{set_exempt})
      ), facts AS (
        SELECT value->>0 AS id,value->>1 AS tags,value->>2 AS na,value->>3 AS conflict FROM json_each({facts})
      ), {scope_name} AS (
        SELECT raw.*,{tags} AS tags_json,coalesce(facts.na,0) AS na,coalesce(facts.conflict,0) AS conflict,
          {groups} AS groups_json
        FROM {files} LEFT JOIN facts ON facts.id=raw.file_id
        WHERE {type_filter}{leading} AND {scope} AND {complete} AND {search}
        {file_denial}
      ){filter}"))
}

/// Base CTEs for grouped readers. Each matching file appears exactly once.
pub(crate) fn grouped_population(
    scope: &QueryScope,
    content_type: Option<ContentType>,
    selector: Option<&MemberExpr>,
    hide_known_incomplete: bool,
    inputs: &QueryInputs<'_>,
    mode: PopulationMode,
) -> Result<(String, Vec<rusqlite::types::Value>), ContractError> {
    let mut c = Compiler::default();
    if inputs.drive == Drive::Ids {
        c.text("[]");
    }
    let mut sql = scoped_ctes(
        &mut c,
        scope,
        content_type,
        hide_known_incomplete,
        inputs,
        mode,
    )?;
    let filter = selector
        .map(|expr| c.member(expr))
        .unwrap_or_else(|| "1".to_owned());
    c.checked()?;
    sql.push_str(&format!(
        ", matching AS (SELECT f.* FROM scoped f WHERE ({filter}) IS TRUE)"
    ));
    Ok((
        sql,
        c.params
            .into_iter()
            .map(|p| match p {
                SqlParam::I64(v) => v.into(),
                SqlParam::Text(v) => v.into(),
            })
            .collect(),
    ))
}

pub(crate) fn file_order(keys: &[SortKey], tie_breaker: &str) -> String {
    ordering(keys, false, tie_breaker)
}
fn compile(
    ast: &QueryAst,
    inputs: &QueryInputs<'_>,
    browse: bool,
) -> Result<CompiledQueryRequest, ContractError> {
    if ast.semantic_version != CURRENT_SEMANTIC_VERSION {
        return Err(ContractError::InvalidQuery(format!(
            "unsupported semantic version {}",
            ast.semantic_version
        )));
    }
    let mut c = Compiler::default();
    let ty = c.text(content_name(ast.content_type));
    let mut sql = scoped_ctes(
        &mut c,
        &ast.scope,
        Some(ast.content_type),
        ast.hide_known_incomplete,
        inputs,
        PopulationMode::QueryV1,
    )?;
    let set_scope = match ast.scope {
        QueryScope::Set(id) => format!("s.set_id={}", c.integer(id.get())),
        _ => match inputs.sets {
            Some(sets) => format!(
                "s.set_id IN (SELECT value FROM json_each({}))",
                c.text(&serde_json::Value::from(sets).to_string())
            ),
            None => "1".to_owned(),
        },
    };
    let honor =
        inputs.resolved_predicate_denials.is_some() || inputs.inline_predicate_rules.is_some();
    let membership_exempt = exempt(honor, "membership", "m.membership_id");
    let set_exempt = exempt(honor, "real_set", "s.set_id");
    let selector = ast
        .member_selector
        .as_ref()
        .map(|e| c.member(e))
        .unwrap_or_else(|| "1".into());
    let witness = inputs
        .branch
        .map(|e| c.member(e))
        .unwrap_or_else(|| "1".into());
    let gate = ast
        .set_gate
        .as_ref()
        .map(|g| c.gate(g))
        .unwrap_or_else(|| "1".into());
    c.checked()?;
    let branch_having = if inputs.branch.is_some() {
        "AND count(*) FILTER (WHERE f.selected)>0"
    } else {
        ""
    };
    let limit_clause = if inputs.unbounded {
        String::new()
    } else {
        format!(" LIMIT {}", c.integer(i64::from(ast.page_size)))
    };
    sql.push_str(&format!(", population AS (
        SELECT f.*,(({selector}) AND ({witness})) IS TRUE AS selected FROM scoped f
      ), eligible AS (
        SELECT f.*,m.set_id,m.ordinal FROM population f JOIN set_members m ON m.file_id=f.file_id
        WHERE NOT EXISTS (SELECT 1 FROM denied d WHERE d.target_kind='membership' AND d.target_id=m.membership_id{membership_exempt})
      )"));
    let mixed = browse
        && ast.projection == Projection::Sets
        && ast.include_singletons_in_sets
        && !matches!(ast.scope, QueryScope::Set(_));
    let (set_join, group_by) = if mixed {
        sql.push_str(&format!(", singletons AS (
            SELECT f.* FROM population f WHERE f.selected AND NOT EXISTS (
                SELECT 1 FROM eligible e JOIN sets s ON s.set_id=e.set_id WHERE e.file_id=f.file_id
                AND NOT EXISTS(SELECT 1 FROM denied d WHERE d.target_kind='real_set' AND d.target_id=s.set_id{set_exempt}))),
            browse_sets AS (SELECT set_id AS result_id,0 AS is_singleton,set_id,title,content_type,set_tag,user_confirmed,membership_locked,sequence_locked FROM sets
                UNION ALL SELECT file_id,1,NULL,NULL,content_type,NULL,0,0,0 FROM singletons),
            browse_members AS (SELECT e.*,e.set_id AS result_id,0 AS is_singleton FROM eligible e
                UNION ALL SELECT f.*,NULL,0,f.file_id,1 FROM singletons f)"));
        (
            "browse_sets s JOIN browse_members f USING(is_singleton,result_id)",
            "s.is_singleton,s.result_id",
        )
    } else {
        ("sets s JOIN eligible f ON f.set_id=s.set_id", "s.set_id")
    };
    let from_sets = format!(
        "FROM {set_join}
        WHERE s.content_type={ty} AND {set_scope} AND NOT EXISTS
          (SELECT 1 FROM denied d WHERE d.target_kind='real_set' AND d.target_id=s.set_id{set_exempt})
        GROUP BY {group_by} HAVING ({gate}) IS TRUE {branch_having}"
    );
    match ast.projection {
        Projection::Sets => {
            let order = ordering(
                &ast.sort_keys,
                true,
                if mixed { "s.result_id" } else { "s.set_id" },
            );
            let flags = if browse {
                ",s.user_confirmed,s.membership_locked,s.sequence_locked"
            } else {
                ""
            };
            let file_columns = if mixed {
                ",f.display_filename,f.extension,f.normalized_sender,f.normalized_subject,f.post_date_utc,f.known_bytes,f.completeness,f.availability,0 AS is_personally_hidden,0 AS is_personally_blocked,f.file_id AS file_id,s.is_singleton,s.result_id"
            } else {
                ""
            };
            let real_key = if browse && !mixed {
                ",0 AS is_singleton,s.set_id AS result_id"
            } else {
                ""
            };
            let order = if mixed {
                format!("s.is_singleton,{order}")
            } else {
                order
            };
            if inputs.set_ids_only {
                sql.push_str(&format!(
                    " SELECT s.set_id {from_sets} ORDER BY {order}{limit_clause}"
                ));
                return Ok(CompiledQueryRequest {
                    ast: ast.clone(),
                    sql,
                    params: c.params,
                });
            }
            sql.push_str(&format!(" SELECT s.set_id,s.title,s.content_type,s.set_tag,
                (SELECT count(*) FROM set_members m WHERE m.set_id=s.set_id) AS total_authorized_count,
                count(*) AS eligible_count,sum(f.selected) AS matching_count,
                group_concat(f.file_id,',' ORDER BY f.ordinal,f.file_id) AS eligible_ids,
                group_concat(f.file_id,',' ORDER BY f.ordinal,f.file_id) FILTER (WHERE f.selected) AS matching_ids{flags}{file_columns}{real_key}
                {from_sets} ORDER BY {order}{limit_clause}"));
        }
        Projection::Files => {
            let in_set = if ast.set_gate.is_some() || matches!(ast.scope, QueryScope::Set(_)) {
                sql.push_str(&format!(", qualified AS (SELECT s.set_id {from_sets})"));
                "AND EXISTS (SELECT 1 FROM eligible e JOIN qualified q ON q.set_id=e.set_id WHERE e.file_id=f.file_id)"
            } else {
                ""
            };
            let order = ordering(&ast.sort_keys, false, "f.file_id");
            sql.push_str(&format!(" SELECT f.file_id,f.content_type,f.display_filename,f.extension,
                f.normalized_sender,f.normalized_subject,f.post_date_utc,f.known_bytes,f.completeness,f.availability,
                0 AS is_personally_hidden,0 AS is_personally_blocked FROM population f WHERE f.selected {in_set}
                ORDER BY {order}{limit_clause}"));
        }
    }
    Ok(CompiledQueryRequest {
        ast: ast.clone(),
        sql,
        params: c.params,
    })
}

fn field_bit(field: AttributeKey) -> i64 {
    1 << field as u32
}

/// Execute the same bound statement accepted by the catalog repository.
/// The first columns follow the projection's catalog row. Set rows also carry
/// eligible and selected IDs in membership ordinal order for witness consumers.
pub fn execute<T>(
    db: &Connection,
    request: &CompiledQueryRequest,
    map: impl FnMut(&Row<'_>) -> rusqlite::Result<T>,
) -> rusqlite::Result<Vec<T>> {
    let values = sql_values(&request.params);
    db.prepare(&request.sql)?
        .query_map(params_from_iter(values), map)?
        .collect()
}
