//! FROZEN Phase-0 interface between `catalog` (Worker B) and `query` (Worker C).
//! Do NOT modify without Lead escalation (`AGENTS.md`).

use bindiggity_contracts::{
    ContentType, ContractError, FileId, MembershipId, QueryAst, QueryPublicationMeta, SetId,
    TriBool,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogFileRow {
    pub file_id: FileId,
    pub content_type: ContentType,
    pub display_filename: Option<String>,
    pub extension: Option<String>,
    pub normalized_sender: Option<String>,
    pub normalized_subject: Option<String>,
    pub post_date_utc: Option<i64>,
    pub known_bytes: Option<u64>,
    pub completeness: String,
    pub availability: String,
    pub is_personally_hidden: bool,
    pub is_personally_blocked: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogSetRow {
    pub set_id: SetId,
    pub title: Option<String>,
    pub content_type: ContentType,
    pub set_tag: Option<String>,
    pub total_authorized_count: u32,
    pub eligible_count: u32,
    pub matching_count: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogMembershipRow {
    pub membership_id: MembershipId,
    pub set_id: SetId,
    pub file_id: FileId,
    pub ordinal: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompiledQueryRequest {
    pub ast: QueryAst,
    pub sql: String,
    pub params: Vec<SqlParam>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SqlParam {
    I64(i64),
    Text(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryResultPage<T> {
    pub meta: QueryPublicationMeta,
    pub items: Vec<T>,
    pub total_distinct: u64,
    pub next_cursor: Option<String>,
}

/// Read-only query repository trait owned by `catalog` (Worker B) and consumed by `query` (Worker C).
pub trait CatalogReadRepository: Send + Sync {
    fn current_publication_meta(&self) -> Result<QueryPublicationMeta, ContractError>;

    fn execute_file_query(
        &self,
        compiled: &CompiledQueryRequest,
    ) -> Result<QueryResultPage<CatalogFileRow>, ContractError>;

    fn execute_set_query(
        &self,
        compiled: &CompiledQueryRequest,
    ) -> Result<QueryResultPage<CatalogSetRow>, ContractError>;

    fn list_eligible_members(
        &self,
        set_id: SetId,
        content_type: ContentType,
    ) -> Result<Vec<(CatalogMembershipRow, CatalogFileRow)>, ContractError>;

    fn evaluate_tri_predicate_sql_check(&self, tri: TriBool) -> bool {
        tri.is_true()
    }
}
