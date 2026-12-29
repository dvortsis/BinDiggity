use super::SqliteCatalog;
use super::interface::*;
use super::repository::{persistence, publication};
use bindiggity_contracts::{
    AttributeKey, CURRENT_SEMANTIC_VERSION, ContentType, ContractError, FileId, MembershipId,
    Projection, QueryPublicationMeta, SetId,
};
use rusqlite::{OptionalExtension, Row, params, params_from_iter, types::Value};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HierarchyBucket {
    pub value: Option<String>,
    pub count: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilePageWithHierarchy {
    pub page: QueryResultPage<CatalogFileRow>,
    pub hierarchy: Vec<(AttributeKey, Vec<HierarchyBucket>)>,
}

pub(crate) fn content_type_name(kind: ContentType) -> &'static str {
    match kind {
        ContentType::Photos => "photos",
        ContentType::Videos => "videos",
        ContentType::Archives => "archives",
        ContentType::Nzb => "nzb",
        ContentType::Unidentified => "unidentified",
    }
}

pub(super) fn content_type(row: &Row<'_>) -> rusqlite::Result<ContentType> {
    match row.get::<_, String>("content_type")?.as_str() {
        "photos" => Ok(ContentType::Photos),
        "videos" => Ok(ContentType::Videos),
        "archives" => Ok(ContentType::Archives),
        "nzb" => Ok(ContentType::Nzb),
        "unidentified" => Ok(ContentType::Unidentified),
        value => Err(rusqlite::Error::InvalidParameterName(value.to_owned())),
    }
}

pub(super) fn file_row(row: &Row<'_>) -> rusqlite::Result<CatalogFileRow> {
    Ok(CatalogFileRow {
        file_id: FileId(row.get("file_id")?),
        content_type: content_type(row)?,
        display_filename: row.get("display_filename")?,
        extension: row.get("extension")?,
        normalized_sender: row.get("normalized_sender")?,
        normalized_subject: row.get("normalized_subject")?,
        post_date_utc: row.get("post_date_utc")?,
        known_bytes: row.get::<_, Option<i64>>("known_bytes")?.map(|v| v as u64),
        completeness: row.get("completeness")?,
        availability: row.get("availability")?,
        is_personally_hidden: row.get("is_personally_hidden")?,
        is_personally_blocked: row.get("is_personally_blocked")?,
    })
}

fn read_set_row(row: &Row<'_>) -> rusqlite::Result<CatalogSetRow> {
    Ok(CatalogSetRow {
        set_id: SetId(row.get("set_id")?),
        title: row.get("title")?,
        content_type: content_type(row)?,
        set_tag: row.get("set_tag")?,
        total_authorized_count: row.get("total_authorized_count")?,
        eligible_count: row.get("eligible_count")?,
        matching_count: row.get("matching_count")?,
    })
}

pub(super) fn sql_args(request: &CompiledQueryRequest) -> Vec<Value> {
    request
        .params
        .iter()
        .map(|p| match p {
            SqlParam::I64(n) => Value::Integer(*n),
            SqlParam::Text(s) => Value::Text(s.clone()),
        })
        .collect()
}

pub(super) fn hierarchy_column(key: AttributeKey) -> Result<&'static str, ContractError> {
    match key {
        AttributeKey::Sender => Ok("normalized_sender"),
        AttributeKey::Extension => Ok("extension"),
        AttributeKey::Completeness => Ok("nullif(completeness, 'unknown')"),
        AttributeKey::Availability => Ok("nullif(availability, 'unknown')"),
        AttributeKey::Subject => Ok("normalized_subject"),
        AttributeKey::Filename => Ok("display_filename"),
        AttributeKey::ContentType => Ok("content_type"),
        AttributeKey::VideoCodec => Ok("media_video_codec"),
        AttributeKey::AudioCodec => Ok("media_audio_codec"),
        _ => Err(ContractError::InvalidQuery(format!(
            "unsupported hierarchy key: {key:?}"
        ))),
    }
}

// CompiledQueryRequest also accepts hand-written SQL and arbitrary bindings.
// Recognize the common compiler output by exact equality. Its population reads
// files by primary key, with an empty facts join and EXISTS membership filters.
// The string checks only choose a candidate to compare, never establish uniqueness.
pub(super) fn unique_file_query(request: &CompiledQueryRequest) -> bool {
    use crate::query::{QueryInputs, compile_browse};

    if request.ast.projection != Projection::Files {
        return false;
    }
    let inputs = QueryInputs {
        unbounded: !request.sql.contains(" LIMIT "),
        inline_predicate_rules: request
            .sql
            .contains("policy_rule_exceptions")
            .then(Vec::new),
        ..Default::default()
    };
    compile_browse(&request.ast, &inputs)
        .is_ok_and(|canonical| request.sql == canonical.sql && request.params == canonical.params)
}

fn distinct_cte(select: &str, key_columns: &str) -> String {
    format!(
        "WITH __src AS MATERIALIZED ({select}),
         __numbered AS (SELECT *, row_number() OVER () AS __bindiggity_ord FROM __src),
         __distinct AS MATERIALIZED (SELECT *, min(__bindiggity_ord) AS __first_ord FROM __numbered GROUP BY {key_columns} ORDER BY __first_ord)"
    )
}

fn ordered_file_page(request: &CompiledQueryRequest, offset: i64) -> Option<String> {
    if !unique_file_query(request) {
        return None;
    }
    // Page the compiler's outer SELECT directly. Its ORDER BY expressions may
    // reference population columns (such as f.conflict) absent from the result.
    let (select, tail) = request.sql.rsplit_once(" ORDER BY ")?;
    let (order, limit) = match tail.split_once(" LIMIT ") {
        Some((order, param)) if param == format!("?{}", request.params.len()) => {
            // A bounded query exposes only its original first LIMIT rows.
            (order, format!("max(0, {param} - {offset})"))
        }
        Some(_) => return None,
        None => (tail, request.ast.page_size.to_string()),
    };
    if order != crate::query::file_order(&request.ast.sort_keys, "f.file_id") {
        return None;
    }
    let size = request.ast.page_size;
    Some(format!(
        "{select} ORDER BY {order} LIMIT min({size}, {limit}) OFFSET {offset}"
    ))
}

fn read_count(row: &Row<'_>) -> rusqlite::Result<u64> {
    let count: i64 = row.get(0)?;
    u64::try_from(count).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(0, count))
}

fn run_paged_query<T>(
    tx: &rusqlite::Transaction<'_>,
    request: &CompiledQueryRequest,
    projection: Projection,
    key_columns: &str,
    offset: u64,
    expected_snapshot: Option<(i64, i64)>,
    read: fn(&Row<'_>) -> rusqlite::Result<T>,
) -> Result<QueryResultPage<T>, ContractError> {
    if request.ast.semantic_version != CURRENT_SEMANTIC_VERSION
        || request.ast.projection != projection
        || request.ast.page_size == 0
    {
        return Err(ContractError::InvalidQuery(
            "invalid version, projection or page size".into(),
        ));
    }
    let meta = publication(tx).map_err(persistence)?;
    if let Some((exp_rev, exp_pol)) = expected_snapshot
        && (meta.catalog_revision != exp_rev || meta.policy_generation != exp_pol)
    {
        return Err(ContractError::StaleRevision);
    }
    let args = sql_args(request);
    let select = request.sql.trim().trim_end_matches(';');
    let size = request.ast.page_size;
    // SQLite OFFSET and count(*) are signed. Any larger offset is past the end.
    let sql_offset = i64::try_from(offset).unwrap_or(i64::MAX);
    let (total_distinct, items) = if key_columns == "file_id"
        && let Some(page_sql) = ordered_file_page(request, sql_offset)
    {
        let total = tx
            .query_row(
                &format!("SELECT count(*) FROM ({select})"),
                params_from_iter(&args),
                read_count,
            )
            .map_err(persistence)?;
        let items = tx
            .prepare(&page_sql)
            .and_then(|mut q| q.query_map(params_from_iter(&args), read)?.collect())
            .map_err(persistence)?;
        (total, items)
    } else {
        let cte = distinct_cte(select, key_columns);
        // Anchor the result on the count so an empty or past-end page still
        // returns its total. Both consumers share the same materialized rows.
        let sql = format!("{cte},
            __page AS (SELECT * FROM __distinct ORDER BY __first_ord LIMIT {size} OFFSET {sql_offset})
            SELECT totals.n, p.* FROM (SELECT count(*) AS n FROM __distinct) totals
            LEFT JOIN __page p ON 1 ORDER BY p.__first_ord");
        let mut stmt = tx.prepare(&sql).map_err(persistence)?;
        let mut rows = stmt.query(params_from_iter(&args)).map_err(persistence)?;
        let mut total = 0;
        let mut items = Vec::new();
        while let Some(row) = rows.next().map_err(persistence)? {
            total = read_count(row).map_err(persistence)?;
            if offset < total {
                items.push(read(row).map_err(persistence)?);
            }
        }
        (total, items)
    };
    let end = offset.saturating_add(items.len() as u64);
    Ok(QueryResultPage {
        meta,
        items,
        total_distinct,
        next_cursor: (end < total_distinct).then(|| end.to_string()),
    })
}

fn run_hierarchy_buckets(
    tx: &rusqlite::Transaction<'_>,
    compiled: &CompiledQueryRequest,
    key: AttributeKey,
    limit: usize,
) -> Result<Vec<HierarchyBucket>, ContractError> {
    if compiled.ast.semantic_version != CURRENT_SEMANTIC_VERSION
        || compiled.ast.projection != Projection::Files
    {
        return Err(ContractError::InvalidQuery(
            "hierarchy buckets require semantic_version=1 and files projection".into(),
        ));
    }
    let col = hierarchy_column(key)?;
    let capped = limit.clamp(1, 256);
    let args = sql_args(compiled);
    let select = compiled.sql.trim().trim_end_matches(';');
    let source = if unique_file_query(compiled) {
        format!("({select})")
    } else {
        format!(
            "({} SELECT * FROM __distinct)",
            distinct_cte(select, "file_id")
        )
    };
    let source = if key.is_media() {
        format!(
            "(SELECT mf.video_codec AS media_video_codec, mf.audio_codec AS media_audio_codec
              FROM {source} src LEFT JOIN file_media_facts mf ON mf.file_id=src.file_id)"
        )
    } else {
        source
    };
    let group_expr = if key == AttributeKey::Sender {
        format!("sender_key({col})")
    } else {
        col.to_owned()
    };
    let sql = format!(
        "SELECT {group_expr} AS bucket_val, count(*) AS bucket_cnt
         FROM {source}
         GROUP BY {group_expr}
         ORDER BY bucket_cnt DESC, bucket_val ASC NULLS LAST
         LIMIT {capped}"
    );
    let mut stmt = tx.prepare(&sql).map_err(persistence)?;
    let rows = stmt
        .query_map(params_from_iter(&args), |r| {
            Ok(HierarchyBucket {
                value: r.get(0)?,
                count: u64::try_from(r.get::<_, i64>(1)?).unwrap_or(0),
            })
        })
        .map_err(persistence)?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(persistence)
}

pub enum BrowseSetItem {
    Set {
        row: CatalogSetRow,
        user_confirmed: bool,
        membership_locked: bool,
        sequence_locked: bool,
    },
    Singleton(CatalogFileRow),
}
pub(super) fn browse_set_item(r: &Row<'_>) -> rusqlite::Result<BrowseSetItem> {
    if r.get::<_, bool>("is_singleton")? {
        return Ok(BrowseSetItem::Singleton(file_row(r)?));
    }
    Ok(BrowseSetItem::Set {
        row: read_set_row(r)?,
        user_confirmed: r.get("user_confirmed")?,
        membership_locked: r.get("membership_locked")?,
        sequence_locked: r.get("sequence_locked")?,
    })
}
impl SqliteCatalog {
    pub fn visible_file(&self, id: FileId) -> Result<Option<CatalogFileRow>, ContractError> {
        let reader = self.checkout_reader()?;
        let tx = reader.unchecked_transaction().map_err(persistence)?;
        let row=tx.query_row("SELECT *,0 is_personally_hidden,0 is_personally_blocked FROM files WHERE file_id=?",[id.get()],file_row).optional().map_err(persistence)?;
        if row.is_some() && !crate::policies::evaluate_permissions(&tx, id)?.visible {
            return Err(ContractError::Unauthorized("file unavailable".into()));
        }
        Ok(row)
    }
    pub fn execute_browse_sets(
        &self,
        request: &CompiledQueryRequest,
        offset: u64,
        expected: Option<(i64, i64)>,
    ) -> Result<QueryResultPage<BrowseSetItem>, ContractError> {
        self.page(
            request,
            Projection::Sets,
            "is_singleton,result_id",
            offset,
            expected,
            browse_set_item,
        )
    }

    // The query compiler supplies an ordered SELECT with one projected row per
    // logical result. Count and page observe the same SQLite read snapshot.
    fn page<T>(
        &self,
        request: &CompiledQueryRequest,
        projection: Projection,
        key_columns: &str,
        offset: u64,
        expected_snapshot: Option<(i64, i64)>,
        read: fn(&Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<QueryResultPage<T>, ContractError> {
        let reader = self.checkout_reader()?;
        let tx = reader.unchecked_transaction().map_err(persistence)?;
        let result = run_paged_query(
            &tx,
            request,
            projection,
            key_columns,
            offset,
            expected_snapshot,
            read,
        )?;
        tx.commit().map_err(persistence)?;
        Ok(result)
    }

    pub fn execute_file_query_page(
        &self,
        compiled: &CompiledQueryRequest,
        offset: u64,
    ) -> Result<QueryResultPage<CatalogFileRow>, ContractError> {
        self.page(
            compiled,
            Projection::Files,
            "file_id",
            offset,
            None,
            file_row,
        )
    }

    pub fn execute_file_query_page_with_hierarchy(
        &self,
        compiled: &CompiledQueryRequest,
        offset: u64,
        expected_snapshot: Option<(i64, i64)>,
        hierarchy_keys: &[AttributeKey],
        bucket_limit: usize,
    ) -> Result<FilePageWithHierarchy, ContractError> {
        let reader = self.checkout_reader()?;
        let tx = reader.unchecked_transaction().map_err(persistence)?;
        let page = run_paged_query(
            &tx,
            compiled,
            Projection::Files,
            "file_id",
            offset,
            expected_snapshot,
            file_row,
        )?;
        let mut hierarchy = Vec::with_capacity(hierarchy_keys.len());
        for &key in hierarchy_keys {
            hierarchy.push((
                key,
                run_hierarchy_buckets(&tx, compiled, key, bucket_limit)?,
            ));
        }
        tx.commit().map_err(persistence)?;
        Ok(FilePageWithHierarchy { page, hierarchy })
    }

    pub fn execute_set_query_page(
        &self,
        compiled: &CompiledQueryRequest,
        offset: u64,
    ) -> Result<QueryResultPage<CatalogSetRow>, ContractError> {
        self.page(
            compiled,
            Projection::Sets,
            "set_id",
            offset,
            None,
            read_set_row,
        )
    }

    pub fn execute_set_query_page_checked(
        &self,
        compiled: &CompiledQueryRequest,
        offset: u64,
        expected_snapshot: Option<(i64, i64)>,
    ) -> Result<QueryResultPage<CatalogSetRow>, ContractError> {
        self.page(
            compiled,
            Projection::Sets,
            "set_id",
            offset,
            expected_snapshot,
            read_set_row,
        )
    }

    pub fn compute_hierarchy_buckets(
        &self,
        compiled: &CompiledQueryRequest,
        key: AttributeKey,
        limit: usize,
    ) -> Result<Vec<HierarchyBucket>, ContractError> {
        let reader = self.checkout_reader()?;
        let tx = reader.unchecked_transaction().map_err(persistence)?;
        let buckets = run_hierarchy_buckets(&tx, compiled, key, limit)?;
        tx.commit().map_err(persistence)?;
        Ok(buckets)
    }
}

impl CatalogReadRepository for SqliteCatalog {
    fn current_publication_meta(&self) -> Result<QueryPublicationMeta, ContractError> {
        self.with_reader(|db| publication(db).map_err(persistence))
    }

    fn execute_file_query(
        &self,
        compiled: &CompiledQueryRequest,
    ) -> Result<QueryResultPage<CatalogFileRow>, ContractError> {
        self.execute_file_query_page(compiled, 0)
    }

    fn execute_set_query(
        &self,
        compiled: &CompiledQueryRequest,
    ) -> Result<QueryResultPage<CatalogSetRow>, ContractError> {
        self.execute_set_query_page(compiled, 0)
    }

    fn list_eligible_members(
        &self,
        set_id: SetId,
        content_type: ContentType,
    ) -> Result<Vec<(CatalogMembershipRow, CatalogFileRow)>, ContractError> {
        self.eligible_members(set_id, content_type, 0, None)
    }
}

impl SqliteCatalog {
    /// Members in order, at most `limit` of them after the first `offset`.
    pub fn eligible_members(
        &self,
        set_id: SetId,
        content_type: ContentType,
        offset: usize,
        limit: Option<usize>,
    ) -> Result<Vec<(CatalogMembershipRow, CatalogFileRow)>, ContractError> {
        let reader = self.checkout_reader()?;
        let tx = reader.unchecked_transaction().map_err(persistence)?;
        // Rules that go by a sender or a name. The others are tested by the query below.
        let rules = crate::policies::inline_rules(&tx)?;
        let mut denied = Vec::new();
        if !rules.is_empty() {
            let files: String = tx
                .query_row(
                    "SELECT json_group_array(m.file_id) FROM set_members m JOIN files f USING(file_id)
                     WHERE m.set_id=? AND f.content_type=?",
                    params![set_id.get(), content_type_name(content_type)],
                    |r| r.get(0),
                )
                .map_err(persistence)?;
            let mut exempt = tx
                .prepare(
                    "SELECT 1 FROM policy_rule_exceptions
                     WHERE rule_id=? AND target_kind='logical_file' AND target_id=?",
                )
                .map_err(persistence)?;
            for (rule, body) in rules {
                let expr = crate::policies::parse_predicate_rule(&body)?;
                for file in crate::query::predicate_matches_among(&tx, &expr, &files)
                    .map_err(persistence)?
                {
                    if !exempt.exists([rule, file]).map_err(persistence)? {
                        denied.push(file);
                    }
                }
            }
        }
        tx.prepare(
            "SELECT f.*,m.membership_id,m.set_id,m.ordinal,0 AS is_personally_hidden,0 AS is_personally_blocked
             FROM set_members m JOIN files f USING(file_id)
             WHERE m.set_id=? AND f.content_type=? AND NOT EXISTS (
                 SELECT 1 FROM policy_rules p WHERE p.enabled AND p.axis IN ('hide','block') AND (
                     (p.target_kind='logical_file' AND p.target_id=f.file_id) OR
                     (p.target_kind='membership' AND p.target_id=m.membership_id) OR
                     (p.target_kind='real_set' AND p.target_id=m.set_id))
                     AND NOT EXISTS (SELECT 1 FROM policy_rule_exceptions ex
                         WHERE ex.rule_id=p.rule_id AND ex.target_kind=p.target_kind AND ex.target_id=p.target_id))
                 AND f.file_id NOT IN (SELECT value FROM json_each(?))
             ORDER BY m.ordinal,m.membership_id LIMIT ? OFFSET ?"
        ).and_then(|mut q| q.query_map(params![
            set_id.get(),
            content_type_name(content_type),
            serde_json::Value::from(denied).to_string(),
            limit.map_or(-1, |n| n.min(i64::MAX as usize) as i64),
            offset.min(i64::MAX as usize) as i64
        ], |row| {
            let file = file_row(row)?;
            Ok((CatalogMembershipRow {
                membership_id: MembershipId(row.get("membership_id")?), set_id,
                file_id: file.file_id, ordinal: row.get("ordinal")?,
            }, file))
        })?.collect()).map_err(persistence)
    }
}
