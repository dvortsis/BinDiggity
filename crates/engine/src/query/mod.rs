//! Version-one query compilation. SQL parameters are numbered so a bound value
//! can be reused in multiple clauses without depending on traversal order.

use crate::catalog::interface::{CompiledQueryRequest, SqlParam};
use rusqlite::{Connection, Row, params_from_iter, types::ToSql};
use schmooze_contracts::*;
use std::collections::BTreeMap;

mod expr;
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
    /// Omit SQL `LIMIT` so repository pagination can count total matches and slice arbitrary pages.
    pub unbounded: bool,
    /// Logical files denied by enabled hide/block `predicate` rules, already resolved by
    /// `PolicyEngine::resolve_predicate_denied_files` (rule-scoped exceptions applied).
    /// `None` keeps the fail-closed behavior: any enabled predicate denial hides every file.
    /// `Some` also enables rule-scoped `policy_rule_exceptions` (schema 0004) on every denial.
    pub resolved_predicate_denials: Option<Vec<FileId>>,
}

#[derive(Default)]
struct Compiler {
    params: Vec<SqlParam>,
}

impl Compiler {
    fn bind(&mut self, param: SqlParam) -> String {
        self.params.push(param);
        format!("?{}", self.params.len())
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

/// Logical files matching a personal predicate rule across the whole catalog, independent of
/// content type, follow state, or query scope (imported NZB files have no group sources).
/// Facts that the schema cannot persist (tags, not-applicable, conflicts) stay unknown.
pub(crate) fn predicate_matching_file_ids(
    db: &Connection,
    expr: &MemberExpr,
    only: Option<FileId>,
) -> rusqlite::Result<Vec<FileId>> {
    let mut c = Compiler::default();
    let selector = c.member(expr);
    let restrict = only
        .map(|id| format!("WHERE raw.file_id={}", c.integer(id.get())))
        .unwrap_or_default();
    let sql = format!(
        "WITH candidates AS (
          SELECT raw.*,NULL AS tags_json,0 AS na,0 AS conflict,
            (SELECT CASE WHEN count(*)>0 THEN json_group_array(DISTINCT ng.group_name) END
             FROM file_segments seg
             JOIN article_locations loc ON loc.article_id=seg.article_id
             JOIN numbering_epochs ep ON ep.epoch_id=loc.epoch_id
             JOIN newsgroups ng ON ng.group_id=ep.group_id
             WHERE seg.file_id=raw.file_id) AS groups_json
          FROM files raw {restrict}
        ) SELECT f.file_id FROM candidates f WHERE ({selector}) IS TRUE ORDER BY f.file_id"
    );
    let values = c.params.iter().map(|p| -> &dyn ToSql {
        match p {
            SqlParam::I64(v) => v,
            SqlParam::Text(v) => v,
        }
    });
    let mut stmt = db.prepare(&sql)?;
    let mut out = Vec::new();
    for row in stmt.query_map(params_from_iter(values), |r| r.get::<_, i64>(0))? {
        out.push(FileId(row?));
    }
    Ok(out)
}

fn ordering(ast: &QueryAst, sets: bool) -> String {
    let mut keys = Vec::new();
    for key in &ast.sort_keys {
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
    keys.push(if sets { "s.set_id" } else { "f.file_id" }.into());
    keys.join(", ")
}

pub fn compile_query(ast: &QueryAst) -> Result<CompiledQueryRequest, ContractError> {
    compile_with_inputs(ast, &QueryInputs::default())
}

pub fn compile_with_inputs(
    ast: &QueryAst,
    inputs: &QueryInputs<'_>,
) -> Result<CompiledQueryRequest, ContractError> {
    if ast.semantic_version != CURRENT_SEMANTIC_VERSION {
        return Err(ContractError::InvalidQuery(format!(
            "unsupported semantic version {}",
            ast.semantic_version
        )));
    }
    let mut c = Compiler::default();
    let ty = c.text(content_name(ast.content_type));
    let honor = inputs.resolved_predicate_denials.is_some();
    let group_sources = format!(
        "{GROUP_SOURCES}{})",
        exempt(honor, "source_observation", "loc.location_id")
    );
    let mut set_scope = String::from("1");
    let scope = match &ast.scope {
        QueryScope::Set(id) => {
            let id = c.integer(id.get());
            set_scope = format!("s.set_id={id}");
            format!(
                "EXISTS (SELECT 1 FROM set_members m WHERE m.file_id=raw.file_id AND m.set_id={id})"
            )
        }
        QueryScope::FollowedGroups => {
            format!("EXISTS (SELECT 1 {group_sources} AND ng.followed=1)")
        }
        QueryScope::Group(id) => format!(
            "EXISTS (SELECT 1 {group_sources} AND ng.group_id={})",
            c.integer(id.get())
        ),
        QueryScope::VirtualGroups(ids) => {
            let ids = ids
                .iter()
                .map(|id| c.integer(id.get()))
                .collect::<Vec<_>>()
                .join(",");
            format!("EXISTS (SELECT 1 {group_sources} AND ng.group_id IN ({ids}))")
        }
    };
    let file_denial = match &inputs.resolved_predicate_denials {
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
    let complete = if ast.hide_known_incomplete {
        "raw.completeness <> 'known_incomplete'"
    } else {
        "1"
    };
    let search = if let Some(phrase) = inputs.search_phrase {
        let literal = format!("\"{}\"", phrase.replace('"', "\"\""));
        format!(
            "raw.file_id IN (SELECT rowid FROM files_fts WHERE files_fts MATCH {})",
            c.text(&literal)
        )
    } else {
        "1".into()
    };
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
    let mut sql = format!("WITH denied AS (
        SELECT rule_id,axis,target_kind,target_id FROM policy_rules WHERE enabled=1 AND axis IN ('hide','block')
      ), facts AS (
        SELECT value->>0 AS id,value->>1 AS tags,value->>2 AS na,value->>3 AS conflict FROM json_each({facts})
      ), scoped AS (
        SELECT raw.*,facts.tags AS tags_json,coalesce(facts.na,0) AS na,coalesce(facts.conflict,0) AS conflict,
          (SELECT CASE WHEN count(*)>0 THEN json_group_array(DISTINCT ng.group_name) END {group_sources}) AS groups_json
        FROM files raw LEFT JOIN facts ON facts.id=raw.file_id
        WHERE raw.content_type={ty} AND {scope} AND {complete} AND {search}
        {file_denial}
      ), population AS (
        SELECT f.*,(({selector}) AND ({witness})) IS TRUE AS selected FROM scoped f
      ), eligible AS (
        SELECT f.*,m.set_id,m.ordinal FROM population f JOIN set_members m ON m.file_id=f.file_id
        WHERE NOT EXISTS (SELECT 1 FROM denied d WHERE d.target_kind='membership' AND d.target_id=m.membership_id{membership_exempt})
      )");
    let from_sets = format!(
        "FROM sets s JOIN eligible f ON f.set_id=s.set_id
        WHERE s.content_type={ty} AND {set_scope} AND NOT EXISTS
          (SELECT 1 FROM denied d WHERE d.target_kind='real_set' AND d.target_id=s.set_id{set_exempt})
        GROUP BY s.set_id HAVING ({gate}) IS TRUE {branch_having}"
    );
    match ast.projection {
        Projection::Sets => {
            let order = ordering(ast, true);
            sql.push_str(&format!(" SELECT s.set_id,s.title,s.content_type,s.set_tag,
                (SELECT count(*) FROM set_members m WHERE m.set_id=s.set_id) AS total_authorized_count,
                count(*) AS eligible_count,sum(f.selected) AS matching_count,
                group_concat(f.file_id,',' ORDER BY f.ordinal,f.file_id) AS eligible_ids,
                group_concat(f.file_id,',' ORDER BY f.ordinal,f.file_id) FILTER (WHERE f.selected) AS matching_ids
                {from_sets} ORDER BY {order}{limit_clause}"));
        }
        Projection::Files => {
            let in_set = if ast.set_gate.is_some() || matches!(ast.scope, QueryScope::Set(_)) {
                sql.push_str(&format!(", qualified AS (SELECT s.set_id {from_sets})"));
                "AND EXISTS (SELECT 1 FROM eligible e JOIN qualified q ON q.set_id=e.set_id WHERE e.file_id=f.file_id)"
            } else {
                ""
            };
            let order = ordering(ast, false);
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
    let values = request.params.iter().map(|p| -> &dyn ToSql {
        match p {
            SqlParam::I64(v) => v,
            SqlParam::Text(v) => v,
        }
    });
    db.prepare(&request.sql)?
        .query_map(params_from_iter(values), map)?
        .collect()
}
