use super::repository::persistence;
use super::{NewsgroupRow, SqliteCatalog};
use crate::nntp::ActiveGroupEntry;
use bindiggity_contracts::{ContractError, GroupId, ProviderEndpointId};
use rusqlite::{Row, TransactionBehavior, params, params_from_iter, types::Value};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupCatalogStats {
    pub observed_articles: u64,
    pub total_files: u64,
    pub photos: u64,
    pub videos: u64,
    pub archives: u64,
    pub unidentified: u64,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct DirectorySyncStats {
    pub endpoint_id: ProviderEndpointId,
    pub total_groups: usize,
    pub descriptions_count: usize,
    pub synced_at_utc: i64,
}
#[derive(Default, Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DirectorySort {
    #[default]
    EstimatedArticlesDesc,
    NameAsc,
    IndexedFilesDesc,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct DirectorySearchQuery {
    pub q: Option<String>,
    pub endpoint_id: Option<ProviderEndpointId>,
    pub followed_only: bool,
    pub crawled_only: bool,
    pub min_articles: Option<u64>,
    pub sort: DirectorySort,
    pub limit: usize,
    pub offset: usize,
}
impl Default for DirectorySearchQuery {
    fn default() -> Self {
        Self {
            q: None,
            endpoint_id: None,
            followed_only: false,
            crawled_only: false,
            min_articles: None,
            sort: DirectorySort::default(),
            limit: 100,
            offset: 0,
        }
    }
}
#[derive(Debug, Serialize, Deserialize)]
pub struct DirectoryGroupEntry {
    pub group_name: String,
    pub group_id: Option<GroupId>,
    pub followed: bool,
    pub endpoint_ids: Vec<ProviderEndpointId>,
    pub low_water: u64,
    pub high_water: u64,
    pub estimated_articles: u64,
    pub posting_status: String,
    pub description: Option<String>,
    pub synced_at_utc: i64,
    pub catalog_stats: Option<GroupCatalogStats>,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct DirectorySearchPage {
    pub items: Vec<DirectoryGroupEntry>,
    pub total: u64,
    pub last_synced_utc: Option<i64>,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct EnrichedNewsgroupRow {
    pub group_id: GroupId,
    pub group_name: String,
    pub followed: bool,
    pub endpoint_ids: Vec<ProviderEndpointId>,
    pub estimated_articles: Option<u64>,
    pub description: Option<String>,
    pub catalog_stats: Option<GroupCatalogStats>,
}

// Count distinct logical articles/files: multiple servers, segments and crossposts can refer to one file.
fn stats_cte(restrict: &str) -> String {
    format!("stats AS (
 SELECT e.group_id, count(DISTINCT l.article_id) observed_articles, count(DISTINCT f.file_id) total_files,
 count(DISTINCT f.file_id) FILTER(WHERE f.content_type='photos') photos,
 count(DISTINCT f.file_id) FILTER(WHERE f.content_type='videos') videos,
 count(DISTINCT f.file_id) FILTER(WHERE f.content_type='archives') archives,
 count(DISTINCT f.file_id) FILTER(WHERE f.content_type='unidentified') unidentified
 FROM numbering_epochs e JOIN article_locations l USING(epoch_id)
 LEFT JOIN file_segments seg USING(article_id) LEFT JOIN files f USING(file_id)
 {restrict} GROUP BY e.group_id)")
}
fn stats(row: &Row<'_>) -> rusqlite::Result<Option<GroupCatalogStats>> {
    let Some(observed_articles) = row
        .get::<_, Option<i64>>("observed_articles")?
        .map(|v| v as u64)
    else {
        return Ok(None);
    };
    Ok(Some(GroupCatalogStats {
        observed_articles,
        total_files: row.get::<_, i64>("total_files")? as u64,
        photos: row.get::<_, i64>("photos")? as u64,
        videos: row.get::<_, i64>("videos")? as u64,
        archives: row.get::<_, i64>("archives")? as u64,
        unidentified: row.get::<_, i64>("unidentified")? as u64,
    }))
}
fn endpoints(row: &Row<'_>) -> rusqlite::Result<Vec<ProviderEndpointId>> {
    let json: String = row.get("endpoint_ids")?;
    let ids: Vec<i64> = serde_json::from_str(&json).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
    })?;
    Ok(ids.into_iter().map(ProviderEndpointId).collect())
}

impl SqliteCatalog {
    pub fn upsert_directory_entries(
        &self,
        endpoint_id: ProviderEndpointId,
        entries: &[ActiveGroupEntry],
        descriptions: &HashMap<String, String>,
        replace_all: bool,
    ) -> Result<DirectorySyncStats, ContractError> {
        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let synced_at_utc: i64 = tx
            .query_row("SELECT unixepoch()", [], |r| r.get(0))
            .map_err(persistence)?;
        let mut descriptions_count = 0;
        {
            let mut insert=tx.prepare("INSERT INTO newsgroup_directory(endpoint_id,group_name,low_water,high_water,estimated_articles,posting_status,description,synced_at_utc)
                VALUES(?,?,?,?,?,?,?,?) ON CONFLICT(endpoint_id,group_name) DO UPDATE SET low_water=excluded.low_water,high_water=excluded.high_water,
                estimated_articles=excluded.estimated_articles,posting_status=excluded.posting_status,description=COALESCE(excluded.description,description),synced_at_utc=excluded.synced_at_utc").map_err(persistence)?;
            for entry in entries {
                let description = descriptions.get(&entry.group_name);
                insert
                    .execute(params![
                        endpoint_id.get(),
                        entry.group_name,
                        i64::try_from(entry.low).map_err(persistence)?,
                        i64::try_from(entry.high).map_err(persistence)?,
                        i64::try_from(entry.estimated_articles).map_err(persistence)?,
                        entry.status,
                        description,
                        synced_at_utc
                    ])
                    .map_err(persistence)?;
                descriptions_count += usize::from(description.is_some());
            }
        }
        if replace_all {
            let names: Vec<_> = entries
                .iter()
                .map(|entry| entry.group_name.as_str())
                .collect();
            tx.execute("DELETE FROM newsgroup_directory WHERE endpoint_id=?1 AND group_name NOT IN (SELECT value FROM json_each(?2))",
                params![endpoint_id.get(),serde_json::to_string(&names).map_err(persistence)?]).map_err(persistence)?;
        }
        tx.commit().map_err(persistence)?;
        Ok(DirectorySyncStats {
            endpoint_id,
            total_groups: entries.len(),
            descriptions_count,
            synced_at_utc,
        })
    }
    pub fn search_group_directory(
        &self,
        query: &DirectorySearchQuery,
    ) -> Result<DirectorySearchPage, ContractError> {
        let handle = self.checkout_reader()?;
        let tx = handle.unchecked_transaction().map_err(persistence)?;
        let mut args: Vec<Value> = Vec::new();
        let filter = if let Some(endpoint) = query.endpoint_id {
            args.push(endpoint.get().into());
            "WHERE endpoint_id=?1"
        } else {
            ""
        };
        let mut predicates = vec!["1".to_owned()];
        if query.followed_only {
            predicates.push("g.followed=1".into())
        }
        if query.crawled_only {
            predicates.push("EXISTS(SELECT 1 FROM numbering_epochs e JOIN article_locations l USING(epoch_id) WHERE e.group_id=g.group_id)".into())
        }
        if let Some(n) = query.min_articles {
            if let Ok(n) = i64::try_from(n) {
                args.push(n.into());
                predicates.push(format!("d.estimated_articles>=?{}", args.len()));
            } else {
                predicates.push("0".into());
            }
        }
        // Bind tokens as one JSON array so a search cannot exhaust SQLite's variable or expression depth limits.
        if let Some(q) = &query.q {
            args.push(
                serde_json::json!(q.split_whitespace().collect::<Vec<_>>())
                    .to_string()
                    .into(),
            );
            predicates.push(format!("NOT EXISTS(SELECT 1 FROM json_each(?{}) WHERE instr(lower(d.group_name),lower(value))=0 AND instr(lower(coalesce(d.description,'')),lower(value))=0)",args.len()));
        }
        let where_clause = predicates.join(" AND ");
        let cte=format!("WITH filtered AS (SELECT * FROM newsgroup_directory {filter}), d AS (
            SELECT group_name, MIN(low_water) low_water, MAX(high_water) high_water, MAX(estimated_articles) estimated_articles,
            MIN(posting_status) posting_status, json_group_array(endpoint_id ORDER BY endpoint_id) endpoint_ids,
            (json_group_array(description ORDER BY endpoint_id) FILTER (WHERE description IS NOT NULL))->>0 description,
            MAX(synced_at_utc) synced_at_utc FROM filtered GROUP BY group_name),
            matches AS (SELECT d.*,g.group_id,coalesce(g.followed,0) followed
            FROM d LEFT JOIN newsgroups g USING(group_name) WHERE {where_clause})");
        let (total, last_synced_utc) = tx
            .query_row(
                &format!("{cte} SELECT count(*),max(synced_at_utc) FROM matches"),
                params_from_iter(&args),
                |r| Ok((r.get::<_, i64>(0)? as u64, r.get(1)?)),
            )
            .map_err(persistence)?;
        let limit = i64::try_from(query.limit).unwrap_or(i64::MAX);
        let offset = i64::try_from(query.offset).unwrap_or(i64::MAX);
        let order = match query.sort {
            DirectorySort::NameAsc => "group_name",
            DirectorySort::EstimatedArticlesDesc => "estimated_articles DESC,group_name",
            DirectorySort::IndexedFilesDesc => "coalesce(total_files,0) DESC,group_name",
        };
        let sql = if matches!(query.sort, DirectorySort::IndexedFilesDesc) {
            let stats = stats_cte("WHERE e.group_id IN (SELECT group_id FROM matches)");
            format!(
                "{cte}, {stats} SELECT * FROM matches LEFT JOIN stats USING(group_id) ORDER BY {order} LIMIT {limit} OFFSET {offset}"
            )
        } else {
            let stats = stats_cte("WHERE e.group_id IN (SELECT group_id FROM page)");
            format!("{cte},page AS MATERIALIZED (SELECT * FROM matches ORDER BY {order} LIMIT {limit} OFFSET {offset}),{stats}
                SELECT * FROM page LEFT JOIN stats USING(group_id) ORDER BY {order}")
        };
        let items = tx
            .prepare(&sql)
            .and_then(|mut s| {
                s.query_map(params_from_iter(&args), |r| {
                    Ok(DirectoryGroupEntry {
                        group_name: r.get("group_name")?,
                        group_id: r.get::<_, Option<i64>>("group_id")?.map(GroupId),
                        followed: r.get("followed")?,
                        endpoint_ids: endpoints(r)?,
                        low_water: r.get::<_, i64>("low_water")? as u64,
                        high_water: r.get::<_, i64>("high_water")? as u64,
                        estimated_articles: r.get::<_, i64>("estimated_articles")? as u64,
                        posting_status: r.get("posting_status")?,
                        description: r.get("description")?,
                        synced_at_utc: r.get("synced_at_utc")?,
                        catalog_stats: stats(r)?,
                    })
                })?
                .collect()
            })
            .map_err(persistence)?;
        Ok(DirectorySearchPage {
            items,
            total,
            last_synced_utc,
        })
    }
    pub fn list_newsgroups_enriched(&self) -> Result<Vec<EnrichedNewsgroupRow>, ContractError> {
        let stats_sql = stats_cte("");
        let sql = format!("WITH {stats_sql} SELECT g.*,
            (SELECT json_group_array(endpoint_id ORDER BY endpoint_id) FROM
            (SELECT endpoint_id FROM numbering_epochs WHERE group_id=g.group_id UNION SELECT endpoint_id FROM newsgroup_directory WHERE group_name=g.group_name)) endpoint_ids,
            (SELECT max(estimated_articles) FROM newsgroup_directory WHERE group_name=g.group_name) estimated_articles,
            (SELECT description FROM newsgroup_directory WHERE group_name=g.group_name AND description IS NOT NULL ORDER BY endpoint_id LIMIT 1) description, st.*
            FROM newsgroups g LEFT JOIN stats st USING(group_id) ORDER BY g.group_name");
        let handle = self.checkout_reader()?;
        let mut stmt = handle.prepare(&sql).map_err(persistence)?;
        let rows = stmt
            .query_map([], |row| {
                Ok(EnrichedNewsgroupRow {
                    group_id: GroupId(row.get("group_id")?),
                    group_name: row.get("group_name")?,
                    followed: row.get("followed")?,
                    endpoint_ids: endpoints(row)?,
                    estimated_articles: row
                        .get::<_, Option<i64>>("estimated_articles")?
                        .map(|n| n as u64),
                    description: row.get("description")?,
                    catalog_stats: stats(row)?,
                })
            })
            .map_err(persistence)?;
        rows.collect::<rusqlite::Result<_>>().map_err(persistence)
    }
    pub fn set_group_followed(
        &self,
        group_id: GroupId,
        followed: bool,
    ) -> Result<NewsgroupRow, ContractError> {
        let mut h = self.lock()?;
        let tx = h
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let group_name = tx
            .query_row(
                "UPDATE newsgroups SET followed=? WHERE group_id=? RETURNING group_name",
                params![followed, group_id.get()],
                |r| r.get(0),
            )
            .map_err(persistence)?;
        crate::policies::bump_catalog_revision(&tx)?;
        tx.commit().map_err(persistence)?;
        Ok(NewsgroupRow {
            group_id,
            group_name,
            followed,
        })
    }
}
