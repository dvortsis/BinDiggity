use super::SqliteCatalog;
use super::interface::*;
use super::repository::{persistence, publication};
use rusqlite::{Row, params, params_from_iter, types::Value};
use schmooze_contracts::{
    CURRENT_SEMANTIC_VERSION, ContentType, ContractError, FileId, MembershipId, Projection,
    QueryPublicationMeta, SetId,
};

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

fn file_row(row: &Row<'_>) -> rusqlite::Result<CatalogFileRow> {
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

impl SqliteCatalog {
    // The query compiler supplies an ordered SELECT with one projected row per
    // logical result. Count and page observe the same SQLite read snapshot.
    fn page<T>(
        &self,
        request: &CompiledQueryRequest,
        projection: Projection,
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
        let mut handle = self.lock()?;
        let tx = handle.conn.transaction().map_err(persistence)?;
        let meta = publication(&tx).map_err(persistence)?;
        let args: Vec<_> = request
            .params
            .iter()
            .map(|p| match p {
                SqlParam::I64(n) => Value::Integer(*n),
                SqlParam::Text(s) => Value::Text(s.clone()),
            })
            .collect();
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
        let items = tx
            .prepare(&format!(
                "{cte} SELECT * FROM __distinct ORDER BY __first_ord LIMIT {size}"
            ))
            .and_then(|mut q| q.query_map(params_from_iter(&args), read)?.collect())
            .map_err(persistence)?;
        tx.commit().map_err(persistence)?;
        Ok(QueryResultPage {
            meta,
            items,
            total_distinct,
            next_cursor: (total_distinct > u64::from(size)).then(|| size.to_string()),
        })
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
        self.page(compiled, Projection::Files, file_row)
    }

    fn execute_set_query(
        &self,
        compiled: &CompiledQueryRequest,
    ) -> Result<QueryResultPage<CatalogSetRow>, ContractError> {
        self.page(compiled, Projection::Sets, |row| {
            Ok(CatalogSetRow {
                set_id: SetId(row.get("set_id")?),
                title: row.get("title")?,
                content_type: content_type(row)?,
                set_tag: row.get("set_tag")?,
                total_authorized_count: row.get("total_authorized_count")?,
                eligible_count: row.get("eligible_count")?,
                matching_count: row.get("matching_count")?,
            })
        })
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
