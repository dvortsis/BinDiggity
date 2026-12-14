use super::SqliteCatalog;
use super::interface::*;
use super::repository::{persistence, publication};
use rusqlite::{Row, params, params_from_iter, types::Value};
use schmooze_contracts::{
    AttributeKey, CURRENT_SEMANTIC_VERSION, ContentType, ContractError, FileId, MembershipId,
    Projection, QueryPublicationMeta, SetId,
};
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

pub(super) fn content_type_name(kind: ContentType) -> &'static str {
    match kind {
        ContentType::Photos => "photos",
        ContentType::Videos => "videos",
        ContentType::Archives => "archives",
        ContentType::Unidentified => "unidentified",
    }
}

fn content_type(row: &Row<'_>) -> rusqlite::Result<ContentType> {
    match row.get::<_, String>("content_type")?.as_str() {
        "photos" => Ok(ContentType::Photos),
        "videos" => Ok(ContentType::Videos),
        "archives" => Ok(ContentType::Archives),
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

fn sql_args(request: &CompiledQueryRequest) -> Vec<Value> {
    request
        .params
        .iter()
        .map(|p| match p {
            SqlParam::I64(n) => Value::Integer(*n),
            SqlParam::Text(s) => Value::Text(s.clone()),
        })
        .collect()
}

fn hierarchy_column(key: AttributeKey) -> Result<&'static str, ContractError> {
    match key {
        AttributeKey::Sender => Ok("normalized_sender"),
        AttributeKey::Extension => Ok("extension"),
        AttributeKey::Completeness => Ok("nullif(completeness, 'unknown')"),
        AttributeKey::Availability => Ok("nullif(availability, 'unknown')"),
        AttributeKey::Subject => Ok("normalized_subject"),
        AttributeKey::Filename => Ok("display_filename"),
        AttributeKey::ContentType => Ok("content_type"),
        _ => Err(ContractError::InvalidQuery(format!(
            "unsupported hierarchy key: {key:?}"
        ))),
    }
}

fn run_paged_query<T>(
    tx: &rusqlite::Transaction<'_>,
    request: &CompiledQueryRequest,
    projection: Projection,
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
    let pk = match projection {
        Projection::Files => "file_id",
        Projection::Sets => "set_id",
    };
    let cte = format!(
        "WITH __src AS MATERIALIZED ({select}),
         __numbered AS (SELECT *, row_number() OVER () AS __schmooze_ord FROM __src),
         __distinct AS (SELECT *, min(__schmooze_ord) AS __first_ord FROM __numbered GROUP BY {pk} ORDER BY __first_ord)"
    );
    let total_distinct: u64 = tx
        .query_row(
            &format!("{cte} SELECT count(*) FROM __distinct"),
            params_from_iter(&args),
            |r| r.get::<_, i64>(0),
        )
        .map_err(persistence)? as u64;
    let size = request.ast.page_size;
    let items: Vec<T> = tx
        .prepare(&format!(
            "{cte} SELECT * FROM __distinct ORDER BY __first_ord LIMIT {size} OFFSET {offset}"
        ))
        .and_then(|mut q| q.query_map(params_from_iter(&args), read)?.collect())
        .map_err(persistence)?;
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
    let sql = format!(
        "WITH __src AS MATERIALIZED ({select}),
         __numbered AS (SELECT *, row_number() OVER () AS __schmooze_ord FROM __src),
         __distinct AS (SELECT *, min(__schmooze_ord) AS __first_ord FROM __numbered GROUP BY file_id ORDER BY __first_ord)
         SELECT {col} AS bucket_val, count(*) AS bucket_cnt
         FROM __distinct
         GROUP BY {col}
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

impl SqliteCatalog {
    // The query compiler supplies an ordered SELECT with one projected row per
    // logical result. Count and page observe the same SQLite read snapshot.
    fn page<T>(
        &self,
        request: &CompiledQueryRequest,
        projection: Projection,
        offset: u64,
        expected_snapshot: Option<(i64, i64)>,
        read: fn(&Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<QueryResultPage<T>, ContractError> {
        let mut handle = self.lock()?;
        let tx = handle.conn.transaction().map_err(persistence)?;
        let result = run_paged_query(&tx, request, projection, offset, expected_snapshot, read)?;
        tx.commit().map_err(persistence)?;
        Ok(result)
    }

    pub fn execute_file_query_page(
        &self,
        compiled: &CompiledQueryRequest,
        offset: u64,
    ) -> Result<QueryResultPage<CatalogFileRow>, ContractError> {
        self.page(compiled, Projection::Files, offset, None, file_row)
    }

    pub fn execute_file_query_page_with_hierarchy(
        &self,
        compiled: &CompiledQueryRequest,
        offset: u64,
        expected_snapshot: Option<(i64, i64)>,
        hierarchy_keys: &[AttributeKey],
        bucket_limit: usize,
    ) -> Result<FilePageWithHierarchy, ContractError> {
        let mut handle = self.lock()?;
        let tx = handle.conn.transaction().map_err(persistence)?;
        let page = run_paged_query(
            &tx,
            compiled,
            Projection::Files,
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
        self.page(compiled, Projection::Sets, offset, None, read_set_row)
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
        let mut handle = self.lock()?;
        let tx = handle.conn.transaction().map_err(persistence)?;
        let buckets = run_hierarchy_buckets(&tx, compiled, key, limit)?;
        tx.commit().map_err(persistence)?;
        Ok(buckets)
    }
}

impl CatalogReadRepository for SqliteCatalog {
    fn current_publication_meta(&self) -> Result<QueryPublicationMeta, ContractError> {
        publication(&self.lock()?.conn).map_err(persistence)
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
        let handle = self.lock()?;
        handle.conn.prepare(
            "SELECT f.*,m.membership_id,m.set_id,m.ordinal,0 AS is_personally_hidden,0 AS is_personally_blocked
             FROM set_members m JOIN files f USING(file_id)
             WHERE m.set_id=? AND f.content_type=? AND NOT EXISTS (
                 SELECT 1 FROM policy_rules p WHERE p.enabled AND p.axis IN ('hide','block') AND (
                     (p.target_kind='logical_file' AND p.target_id=f.file_id) OR
                     (p.target_kind='membership' AND p.target_id=m.membership_id) OR
                     (p.target_kind='real_set' AND p.target_id=m.set_id)))
             ORDER BY m.ordinal,m.membership_id"
        ).and_then(|mut q| q.query_map(params![set_id.get(),content_type_name(content_type)], |row| {
            let file = file_row(row)?;
            Ok((CatalogMembershipRow {
                membership_id: MembershipId(row.get("membership_id")?), set_id,
                file_id: file.file_id, ordinal: row.get("ordinal")?,
            }, file))
        })?.collect()).map_err(persistence)
    }
}
