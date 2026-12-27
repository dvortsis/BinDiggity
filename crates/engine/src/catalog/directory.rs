use super::directory_list::Added;
use super::repository::persistence;
use super::{NewsgroupRow, SqliteCatalog};
use crate::nntp::ActiveGroupEntry;
use bindiggity_contracts::{ContractError, GroupId, ProviderEndpointId};
use rusqlite::{Connection, Row, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupCatalogStats {
    pub total_files: u64,
    pub photos: u64,
    pub videos: u64,
    pub archives: u64,
    pub nzb: u64,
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
    /// For suggestions while someone types a name: the closest names first, then the most headers.
    BestMatch,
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

/// Files of each newsgroup by kind, from the counters that every change of the catalog keeps exact.
fn file_counts(db: &Connection) -> rusqlite::Result<HashMap<i64, GroupCatalogStats>> {
    let mut counts = HashMap::new();
    let mut stmt =
        db.prepare("SELECT group_id,kind,file_count FROM group_file_counts WHERE file_count>0")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let stats: &mut GroupCatalogStats = counts.entry(row.get(0)?).or_default();
        let files = row.get::<_, i64>(2)? as u64;
        stats.total_files += files;
        match row.get(1)? {
            0 => stats.photos = files,
            1 => stats.videos = files,
            2 => stats.archives = files,
            4 => stats.nzb = files,
            _ => stats.unidentified = files,
        }
    }
    Ok(counts)
}
fn endpoints(row: &Row<'_>) -> rusqlite::Result<Vec<ProviderEndpointId>> {
    let json: String = row.get("endpoint_ids")?;
    let ids: Vec<i64> = serde_json::from_str(&json).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
    })?;
    Ok(ids.into_iter().map(ProviderEndpointId).collect())
}

fn added_groups(
    db: &Connection,
    with_crawled: bool,
    files: &HashMap<i64, GroupCatalogStats>,
) -> rusqlite::Result<HashMap<String, Added>> {
    let crawled: HashSet<i64> = if with_crawled {
        db.prepare(
            "SELECT group_id FROM numbering_epochs e WHERE EXISTS(
                 SELECT 1 FROM article_locations l WHERE l.epoch_id=e.epoch_id)",
        )?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?
    } else {
        HashSet::new()
    };
    db.prepare("SELECT group_name,group_id,followed FROM newsgroups")?
        .query_map([], |r| {
            let group_id = r.get(1)?;
            let group = Added {
                group_id,
                followed: r.get(2)?,
                crawled: crawled.contains(&group_id),
                files: files.get(&group_id).map_or(0, |f| f.total_files as i64),
            };
            Ok((r.get(0)?, group))
        })?
        .collect()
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
        self.directory.changed();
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
        let list = self.directory.current(self)?;
        let (added, mut files) = self.with_reader(|db| {
            // One snapshot for both.
            let tx = db.unchecked_transaction().map_err(persistence)?;
            let files = file_counts(&tx).map_err(persistence)?;
            let added = added_groups(&tx, query.crawled_only, &files).map_err(persistence)?;
            Ok((added, files))
        })?;
        let (page, total, last_synced_utc) = list.search(query, &added);
        let items = page
            .into_iter()
            .map(|found| {
                let group = added.get(found.name);
                DirectoryGroupEntry {
                    group_name: found.name.to_owned(),
                    group_id: group.map(|g| GroupId(g.group_id)),
                    followed: group.is_some_and(|g| g.followed),
                    endpoint_ids: (found.endpoints.into_iter())
                        .map(ProviderEndpointId)
                        .collect(),
                    low_water: found.low_water as u64,
                    high_water: found.high_water as u64,
                    estimated_articles: found.estimated_articles as u64,
                    posting_status: found.posting_status.to_owned(),
                    description: found.description.map(str::to_owned),
                    synced_at_utc: found.synced_at_utc,
                    catalog_stats: group.and_then(|g| files.remove(&g.group_id)),
                }
            })
            .collect();
        Ok(DirectorySearchPage {
            items,
            total,
            last_synced_utc,
        })
    }
    pub fn list_newsgroups_enriched(&self) -> Result<Vec<EnrichedNewsgroupRow>, ContractError> {
        let sql = "SELECT g.*,
            (SELECT json_group_array(endpoint_id ORDER BY endpoint_id) FROM
            (SELECT endpoint_id FROM numbering_epochs WHERE group_id=g.group_id UNION SELECT endpoint_id FROM newsgroup_directory WHERE group_name=g.group_name)) endpoint_ids,
            (SELECT max(estimated_articles) FROM newsgroup_directory WHERE group_name=g.group_name) estimated_articles,
            (SELECT description FROM newsgroup_directory WHERE group_name=g.group_name AND description IS NOT NULL ORDER BY endpoint_id LIMIT 1) description
            FROM newsgroups g ORDER BY g.group_name";
        let handle = self.checkout_reader()?;
        let tx = handle.unchecked_transaction().map_err(persistence)?;
        let mut files = file_counts(&tx).map_err(persistence)?;
        let mut stmt = tx.prepare(sql).map_err(persistence)?;
        let rows = stmt
            .query_map([], |row| {
                let group_id = row.get("group_id")?;
                Ok(EnrichedNewsgroupRow {
                    group_id: GroupId(group_id),
                    group_name: row.get("group_name")?,
                    followed: row.get("followed")?,
                    endpoint_ids: endpoints(row)?,
                    estimated_articles: row
                        .get::<_, Option<i64>>("estimated_articles")?
                        .map(|n| n as u64),
                    description: row.get("description")?,
                    catalog_stats: files.remove(&group_id),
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
