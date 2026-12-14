export const CURRENT_SEMANTIC_VERSION = 1 as const;

export type DecimalId = string;

export type ContentType = "photos" | "videos" | "archives" | "unidentified";
export type Projection = "files" | "sets";
export type Presentation = "grid" | "details" | "threaded" | "gallery";
export type SortDirection = "asc" | "desc";
export type NullOrdering = "unknown_last" | "unknown_first";

export type AttributeKey =
  | "sender"
  | "subject"
  | "filename"
  | "extension"
  | "post_date_utc"
  | "size_bytes"
  | "group_name"
  | "completeness"
  | "availability"
  | "set_tag"
  | "content_type";

export type FieldPredicate =
  | { op: "eq"; field: AttributeKey; value: string }
  | { op: "contains"; field: AttributeKey; value: string }
  | { op: "gte_i64"; field: AttributeKey; value: number }
  | { op: "lte_i64"; field: AttributeKey; value: number }
  | { op: "is_unknown"; field: AttributeKey }
  | { op: "is_not_applicable"; field: AttributeKey }
  | { op: "has_conflict"; field: AttributeKey }
  | { op: "none_in_collection"; field: AttributeKey; value: string };

export type MemberExpr =
  | { node: "leaf"; value: FieldPredicate }
  | { node: "and"; value: MemberExpr[] }
  | { node: "or"; value: MemberExpr[] }
  | { node: "not"; value: MemberExpr };

export type SetGateExpr =
  | { node: "set_tag_eq"; value: string }
  | { node: "any_member"; value: MemberExpr }
  | { node: "all_members_non_empty"; value: MemberExpr }
  | { node: "none_members"; value: MemberExpr }
  | { node: "and"; value: SetGateExpr[] }
  | { node: "or"; value: SetGateExpr[] }
  | { node: "not"; value: SetGateExpr };

export type QueryScope =
  | { scope: "followed_groups" }
  | { scope: "group"; value: DecimalId }
  | { scope: "virtual_groups"; value: DecimalId[] }
  | { scope: "set"; value: DecimalId };

export interface SortKey {
  field: AttributeKey;
  direction: SortDirection;
  null_ordering: NullOrdering;
}

export interface QueryAst {
  semantic_version: number;
  content_type: ContentType;
  projection: Projection;
  scope: QueryScope;
  set_gate: SetGateExpr | null;
  member_selector: MemberExpr | null;
  hierarchy_keys: AttributeKey[];
  sort_keys: SortKey[];
  include_singletons_in_sets: boolean;
  hide_known_incomplete: boolean;
  evaluated_at_utc_secs: number;
  timezone_offset_secs: number;
  page_size: number;
}

export interface QueryPublicationMeta {
  semantic_version: number;
  catalog_revision: number;
  policy_generation: number;
}

export interface FileRowDto {
  file_id: DecimalId;
  content_type: ContentType;
  display_filename: string | null;
  extension: string | null;
  normalized_sender: string | null;
  normalized_subject: string | null;
  post_date_utc: number | null;
  known_bytes: number | null;
  completeness: string;
  availability: string;
}

export interface SetRowDto {
  set_id: DecimalId;
  title: string | null;
  content_type: ContentType;
  set_tag: string | null;
  total_authorized_count: number;
  eligible_count: number;
  matching_count: number;
}

export interface SetMemberDto extends FileRowDto {
  membership_id: DecimalId;
  set_id: DecimalId;
  ordinal: number;
}

export interface HierarchyBucket {
  value: string | null;
  count: number;
}

export interface HierarchyGroup {
  key: AttributeKey;
  buckets: HierarchyBucket[];
}

export interface QueryResponse {
  meta: QueryPublicationMeta;
  total_distinct: number;
  next_cursor: string | null;
  items: (FileRowDto | SetRowDto)[];
  hierarchy: HierarchyGroup[];
}

export type ActionKind =
  | "download_matching"
  | "download_entire_set"
  | "remove_from_set"
  | "delete_set_relationship"
  | "delete_local_copy"
  | "export_nzb";

export interface SelectionResponse {
  manifest_id: DecimalId;
  digest_hex: string;
  meta: QueryPublicationMeta;
}

export interface NewsgroupDto {
  group_id: DecimalId;
  group_name: string;
  followed: boolean;
}

export interface AuthStatusDto {
  authenticated: boolean;
  mode: "loopback" | "docker";
  csrf_token?: string | null;
}

export interface ProviderUpsertPayload {
  name: string;
  host: string;
  port: number;
  tls_mode: "implicit_tls" | "starttls";
  role: "primary" | "fill" | "disabled";
  max_connections: number;
  username?: string | null;
  password?: string | null;
  clear_credentials?: boolean;
}

export interface GroupCreatePayload {
  endpoint_id: DecimalId;
  group_name: string;
  followed?: boolean;
}

export interface ProviderDto {
  has_credentials?: boolean;
  credentials_locked?: boolean;
  endpoint_id: DecimalId;
  name: string;
  host: string;
  port: number;
  tls_mode: string;
  role: string;
  max_connections: number;
}

export type JobKind =
  | "header_crawl"
  | "file_retrieve"
  | "file_download"
  | "grouping_refresh";

export type JobState =
  | "queued"
  | "running"
  | "paused"
  | "succeeded"
  | "failed"
  | "cancelled";

export interface LocalCopyDto {
  local_copy_id: DecimalId;
  file_id: DecimalId;
  managed_rel_path: string;
  blake3_hex: string;
  byte_size: number;
  state: string;
  verified_at_utc: number;
}

export interface CacheStatsDto {
  payload_entries: number;
  payload_bytes: number;
  payload_budget_bytes: number;
  thumbnail_entries: number;
  thumbnail_bytes: number;
  thumbnail_budget_bytes: number;
}

export interface DurableJobDto {
  job_id: DecimalId;
  kind: JobKind;
  state: JobState;
  payload_json: string;
  dedupe_key: string | null;
  attempts: number;
  max_attempts: number;
  failure_class: string | null;
  last_error: string | null;
  progress_done: number;
  progress_total: number | null;
  created_at_utc: number;
  updated_at_utc: number;
}

// ---- Phase 5: policies, NZB/archives, workflow, storage/backups, settings ----

export type PolicyAxis = "hide" | "block" | "protect";

export interface PolicyRuleDto {
  rule_id: number;
  axis: string;
  target_kind: string;
  target_id: number | null;
  predicate_json: string | null;
  enabled: boolean;
  rule_revision: number;
}

export interface PolicyExceptionDto {
  exception_id: number;
  rule_id: number;
  target_kind: string;
  target_id: number;
  created_at_utc: number;
}

export interface NzbPreviewDto {
  file_count: number;
  total_segments: number;
  total_declared_bytes: number;
  unknown_size_files: number;
  existing_article_overlaps: number;
  files: {
    subject: string;
    filename: string | null;
    content_type: ContentType;
    groups: string[];
    declared_bytes: number | null;
    segment_count: number;
  }[];
}

export interface ArchiveEntryDto {
  entry_id: number;
  file_id: DecimalId;
  format: string;
  member_path: string;
  uncompressed_bytes: number | null;
  compressed_bytes: number | null;
  encrypted: boolean;
  observed_at_utc: number;
}

export interface SavedSearchDto {
  search_id: number;
  name: string;
  query_ast_json: string;
  presentation: string;
  created_at_utc: number;
  updated_at_utc: number;
}

export interface BookmarkDto {
  bookmark_id: number;
  target_kind: "file" | "set";
  target_id: DecimalId;
  label: string;
  note: string | null;
  created_at_utc: number;
}

export interface VirtualScopeDto {
  scope_id: number;
  name: string;
  query_ast_json: string;
  last_reviewed_revision: number;
  new_since_reviewed_count: number;
  created_at_utc: number;
  updated_at_utc: number;
}

export interface StorageDiagnosticsDto {
  root_path: string;
  root_uuid: string;
  volume_total_bytes: number;
  volume_free_bytes: number;
  catalog_db_bytes: number;
  catalog_wal_bytes: number;
  catalog_shm_bytes: number;
  downloads_bytes: number;
  cache_dir_bytes: number;
  media_memory_cache_bytes: number;
  staging_bytes: number;
  backups_bytes: number;
  scratch_bytes: number;
  logs_bytes: number;
  sqlite_page_size: number;
  sqlite_page_count: number;
  sqlite_freelist_count: number;
  dbstat_allocated_bytes: number;
  article_count: number;
  file_count: number;
  estimated_bytes_per_article: number;
}

export interface PruneCriteria {
  older_than_utc: number | null;
  group_id: DecimalId | null;
}

export interface PrunePlanDto {
  eligible_files: number;
  eligible_articles: number;
  affected_ranges: number;
  skipped_protected_files: number;
}

export interface PruneOutcomeDto {
  deleted_files: number;
  deleted_articles: number;
  pruned_ranges: number;
  meta: QueryPublicationMeta;
}

export type BackupTier = "tier_a" | "tier_b";

export interface BackupReceiptDto {
  receipt_id: number;
  tier: BackupTier;
  rel_path: string;
  blake3_hex: string;
  byte_size: number;
  schema_version: number;
  created_at_utc: number;
}

export interface AutomationSwitchDto {
  switch_key: string;
  enabled: boolean;
  updated_at_utc: number;
}

export interface EffectiveLimitsDto {
  max_connections_per_provider: number;
  prefetch_window: number;
  batch_size: number;
  max_concurrent_downloads: number;
}

export type ResourceProfile = "balanced" | "browsing" | "crawl" | "download" | "background" | "custom";

export interface ProfileSettingsDto {
  profile_name: ResourceProfile;
  effective_limits: EffectiveLimitsDto;
  custom_limits: EffectiveLimitsDto | null;
}

export interface DecisionEvidenceDto {
  event_id: number;
  policy_version: number;
  trigger: string;
  scope_id: string | null;
  reason: string;
  recorded_at_utc: number;
}

export interface ProviderStatsDto {
  endpoint_id: DecimalId;
  name: string;
  host: string;
  port: number;
  role: string;
  max_connections: number;
  epoch_count: number;
  location_count: number;
  unscanned_or_partial_ranges: number;
  unresolved_ranges: number;
  pruned_ranges: number;
}

export function buildDefaultQueryAst(contentType: ContentType = "photos"): QueryAst {
  return {
    semantic_version: CURRENT_SEMANTIC_VERSION,
    content_type: contentType,
    projection: "files",
    scope: { scope: "followed_groups" },
    set_gate: null,
    member_selector: null,
    hierarchy_keys: ["sender", "extension", "completeness"],
    sort_keys: [
      {
        field: "post_date_utc",
        direction: "desc",
        null_ordering: "unknown_last",
      },
    ],
    include_singletons_in_sets: true,
    hide_known_incomplete: false,
    evaluated_at_utc_secs: Math.floor(Date.now() / 1000),
    timezone_offset_secs: -new Date().getTimezoneOffset() * 60,
    page_size: 25,
  };
}

export function branchForBucket(key: AttributeKey, value: string | null): MemberExpr {
  if (value === null) {
    return { node: "leaf", value: { op: "is_unknown", field: key } };
  }
  return { node: "leaf", value: { op: "eq", field: key, value } };
}
