export const CURRENT_SEMANTIC_VERSION = 1 as const;

export type DecimalId = string;

export type CrawlDirection = "forward" | "backward";

export interface HeaderCrawlPayload {
  group_name: string;
  group_id: DecimalId;
  epoch_id: DecimalId;
  chunk_size?: number;
  initial_window?: number;
  backfill?: boolean;
  direction?: CrawlDirection;
  range_start?: number;
  range_end?: number;
  since_utc?: number;
  until_utc?: number;
  backfill_count?: number;
  stop_at_catalog_bytes?: number;
  confirmed_headers?: number;
  /** Read new posts, then older ones, up to the saved limit. */
  refresh?: boolean;
  /** Read headers on record again, to find missing posts. */
  recrawl?: boolean;
}

/** One provider's part of a newsgroup. Each listed header is in exactly one of the five counts below `listed`. */
export interface ProviderCoverageDto {
  endpoint_id: DecimalId;
  epoch_id: DecimalId;
  /** Null until a crawl has asked for them. */
  first_article: number | null;
  last_article: number | null;
  listed: number;
  read: number;
  unread: number;
  unanswered: number;
  unreadable: number;
  removed: number;
  last_recrawl: {
    job_id: DecimalId;
    state: string;
    updated_at_utc: number;
    outcome: { headers: number; parts: number; identified: number; photos: number; videos: number; archives: number; nzb: number; unidentified: number };
  } | null;
}

export interface CrawlEstimateDto {
  headers: number;
  seconds: number;
  speed_measured: boolean;
  catalog_bytes: number;
  first_article: number | null;
  last_article: number | null;
  catalog_total_bytes: number;
  volume_free_bytes: number;
  confirmation_required: boolean;
}

export type ContentType = "photos" | "videos" | "archives" | "nzb" | "unidentified";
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
  | "content_type"
  | MediaAttribute;

/** Values read from file contents. A file that was never read has no value. */
export type MediaAttribute =
  | "width"
  | "height"
  | "pixel_count"
  | "duration_ms"
  | "aspect_ratio_milli"
  | "video_codec"
  | "audio_codec"
  | "frame_rate_milli"
  | "bit_rate"
  | "audio_sample_rate"
  | "audio_channels";

export type FieldPredicate =
  | { op: "eq"; field: AttributeKey; value: string }
  | { op: "contains"; field: AttributeKey; value: string }
  /** A pattern anywhere in the text: `*` is any run of characters, `?` one character, `\` makes the next one literal. Ignores the case of A to Z. */
  | { op: "matches"; field: AttributeKey; value: string }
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

export interface CollapsedArchiveDto {
  base_name: string;
  pattern: string;
  member_file_ids: DecimalId[];
  present_count: number;
  missing_parts: number[];
  missing_count: number;
  has_duplicates: boolean;
  unknown_completeness: boolean;
  members: FileRowDto[];
}

export interface FileRowDto {
  file_id: DecimalId;
  is_singleton?: boolean;
  content_type: ContentType;
  display_filename: string | null;
  extension: string | null;
  normalized_sender: string | null;
  normalized_subject: string | null;
  /** What the files of one post share in their subjects, up to its first number. Browsing groups by it. */
  subject_pattern?: string | null;
  /** The same with the numbers of the title. */
  subject_title?: string | null;
  post_date_utc: number | null;
  known_bytes: number | null;
  /** About how large it is by its posts, while `known_bytes` is null. Not in lists, which ask for the statuses of their files. */
  posted_bytes?: number | null;
  completeness: string;
  availability: string;
  /** Present when `collapse_archives` is enabled and this row represents multiple volume parts. */
  collapsed_archive?: CollapsedArchiveDto;
}

export interface SetRowDto {
  set_id: DecimalId;
  user_confirmed?: boolean;
  membership_locked?: boolean;
  sequence_locked?: boolean;
  title: string | null;
  content_type: ContentType;
  set_tag: string | null;
  total_authorized_count: number;
  eligible_count: number;
  matching_count: number;
}

export interface VolumeGap {
  base_name: string;
  pattern: string;
  first_part: number;
  last_part: number;
  present_count: number;
  missing_parts: number[];
  missing_count: number;
}

export interface VolumeGapReport { has_gaps: boolean; gaps: VolumeGap[] }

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

/** Counts can lag behind the page they came with. An absent field means exact and complete. */
export interface CountState {
  cancelled?: boolean;
  /** False while the count is an upper bound or belongs to an earlier catalog revision. */
  total_is_exact?: boolean;
  /** The server is still counting. Groups, if there are any, are those of the newest files only. */
  pending?: boolean;
  /** Sizes of some files are still being added up. Asking again gets them. */
  sizes_pending?: boolean;
  /** The job that makes the list, while it is `pending`. */
  job_id?: DecimalId;
}

export interface QuerySummary extends CountState {
  meta: QueryPublicationMeta;
  total_distinct: number;
  hierarchy: HierarchyGroup[];
}

export interface QueryResponse extends CountState {
  meta: QueryPublicationMeta;
  total_distinct: number;
  next_cursor: string | null;
  items: (FileRowDto | SetRowDto)[];
  hierarchy: HierarchyGroup[];
  /** Only for a grouped list. */
  headings?: GroupHeadingDto[];
  total_groups?: number;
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
  known_bytes?: number;
  unknown_size_count?: number;
  excluded_blocked_count?: number;
  excluded_hidden_count?: number;
  digest_hex: string;
  meta: QueryPublicationMeta;
}

export interface NewsgroupDto {
  group_id: DecimalId;
  group_name: string;
  followed: boolean;
  endpoint_ids?: DecimalId[];
  estimated_articles?: number | null;
  description?: string | null;
  catalog_stats?: GroupCatalogStatsDto | null;
  /** Why it is still here after someone removed it. */
  removal_error?: string | null;
}

export interface GroupCatalogStatsDto {
  total_files: number;
  photos: number;
  videos: number;
  archives: number;
  nzb: number;
  unidentified: number;
}

export interface DirectoryGroupEntryDto {
  group_name: string;
  group_id: DecimalId | null;
  followed: boolean;
  endpoint_ids: DecimalId[];
  low_water: number;
  high_water: number;
  estimated_articles: number;
  posting_status: string;
  description: string | null;
  synced_at_utc: number;
  catalog_stats: GroupCatalogStatsDto | null;
}

export interface DirectorySearchPageDto {
  items: DirectoryGroupEntryDto[];
  total: number;
  last_synced_utc: number | null;
}

export interface DirectorySyncResponseDto {
  endpoints: {
    endpoint_id: DecimalId;
    total_groups: number;
    descriptions_count: number;
    synced_at_utc: number;
  }[];
}

export interface GroupRemovalPlanDto {
  group_id: DecimalId;
  group_name: string;
  exclusive_files: number;
  shared_files_preserved: number;
  exclusive_articles: number;
  emptied_sets: number;
  protected_files: number;
  bookmarked_files: number;
  local_copies_count: number;
  local_copies_bytes: number;
  active_jobs: number;
}

/** The answer when a removal takes longer than a moment. */

export interface GroupRemovalOutcomeDto {
  group_id: DecimalId;
  group_name: string;
  deleted_files: number;
  shared_files_preserved: number;
  deleted_articles: number;
  deleted_sets: number;
  deleted_file_ids: DecimalId[];
  deleted_local_paths: string[];
  failed_local_paths?: string[];
  meta: QueryPublicationMeta;
}

export type FacetDimension = "content_type" | "extension" | "group_name" | "sender" | "subject_pattern" | "subject_start" | "file_pattern" | "set_number" | "date_day" | "date_month" |
  "age_bucket" | "size_bucket" | "completeness" | "availability" | "set_status" | "set_tag" | MediaGroupKey;

/** The size of many files. */
export interface TotalSizeDto {
  total_known_bytes: number;
  /** Of the files whose own size is not known, by the size of their posts. */
  estimated_bytes?: number;
  /** Files that count in neither. */
  unknown_size_count?: number;
}

export interface FacetBucketDto extends TotalSizeDto {
  value: string | null;
  label: string;
  file_count: number;
  predicate: MemberExpr | null;
}

export interface FacetGroupDto {
  dimension: FacetDimension;
  buckets: FacetBucketDto[];
  /** How many values there are, also those that this answer leaves out. */
  total_values?: number;
}

interface GroupedQueryFilter {
  max_crosspost_groups?: number;
  scope: QueryScope;
  content_type: ContentType | null;
  member_selector: MemberExpr | null;
  search_phrase: string | null;
  hide_known_incomplete: boolean;
  evaluated_at_utc_secs: number;
  timezone_offset_secs: number;
  /** Only files in these groups. */
  within?: ThreadPathSegment[];
}

export interface FacetQueryRequest extends GroupedQueryFilter {
  dimensions: FacetDimension[];
  limit?: number;
  offset?: number;
  /** Most files first unless given. */
  sort_by?: ThreadSortBy;
  ascending?: boolean;
  /** Only values that contain this text. */
  containing?: string | null;
  /** Counts files only, which is much cheaper for a large newsgroup. */
  without_sizes?: boolean;
}

export interface FacetQueryResponse {
  meta: QueryPublicationMeta;
  total_matching: number;
  /** While `pending`, those of the newest files, or about right for the content types. Empty when nothing is known yet. */
  facets: FacetGroupDto[];
  pending?: boolean;
  /** Sizes of some files are still being added up. Asking again gets them. */
  sizes_pending?: boolean;
  /** The job that makes the counts, while they are `pending`. */
  job_id?: DecimalId;
}

/** The order in which files are looked into. */
export type ContentStage = "saved" | "nzb" | "small" | "repair" | "volume" | "large";
export type CheckHold = "switched_off" | "paused" | "quiet_hours" | "offline" | "no_provider" | "provider_errors" | "downloads" | "crawl" |
  "requested_work" | "daily_limit" | "low_disk";
export interface ContentCheckSettingsDto {
  /** What the background may download in a day, or `null` for no limit. */
  daily_bytes: number | null;
  /** Also the many larger files that nothing is known about. */
  thorough: boolean;
}
export interface ContentCountsDto { checked: number; nzb: number; archives: number; named: number; bytes: number }
/** A file that was recognised by its contents. */
export interface ContentFindDto { file_id: DecimalId; found: string; content_type: ContentType; name: string | null; posted_name: string | null }
/** The search for NZB files and archives among files with random names. */
export interface ContentChecksDto {
  enabled: boolean;
  settings: ContentCheckSettingsDto;
  /** Why nothing is downloaded at the moment. */
  hold: CheckHold | null;
  working: boolean;
  /** The search for files that are worth a look. `done` goes from 0 to 1. */
  search: { finished: boolean; done: number };
  /** `left_out` are in newsgroups where checks have found nothing. */
  stages: Record<ContentStage, { waiting: number; waiting_bytes: number; checked: number; found: number; left_out: number; left_out_groups: number }>;
  waiting: number;
  waiting_bytes: number;
  today: ContentCountsDto;
  total: ContentCountsDto;
  recent: ContentFindDto[];
}
export interface ContentFactsDto {
  /** `null` when the name came to light through another file of the post. */
  found: string | null;
  renamed: boolean;
  posted_name: string | null;
  source: string | null;
  details: { title: string | null; category: string | null; has_password: boolean; files: number | null; bytes: number | null } | null;
  checked_at_utc: number;
}
export type CheckResultDto = Record<"checked" | "nzb" | "archives" | "named" | "photos" | "videos" | "pieces" | "unknown" | "missing" | "unreadable" | "blocked" | "kept" | "failed", number>;

export type WorkKind = "count_delete" | "count_block" | "count_prune" | "count_group" | "delete_files" | "delete_copies" |
  "delete_downloads" | "delete_blocked_copies" | "remove_group" | "queue_downloads" | "identify_files" | "build_selection" | "prune" | "check_catalog" | "back_up_settings" | "back_up_catalog";
/** Something long that the server does by itself, while the page goes on. */
export interface WorkDto {
  id: DecimalId;
  kind: WorkKind;
  /** What the page called the thing that it is about, or nothing. */
  label: string;
  started_at_utc: number;
  state: "queued" | "running" | "done" | "stopped" | "failed";
  /** 1-based position while `state === "queued"`. */
  queue_position?: number | null;
  /** It was told to stop, and ends after its current step. */
  stopping: boolean;
  done: number;
  total: number | null;
  /** What the request would have been answered with. Long lists in it are given by their length. */
  result: Record<string, unknown> | null;
  error: string | null;
}

export interface CombinedGroupDto {
  group_key: string;
  canonical_key: string;
  display_label: string | null;
  members: string[];
  created_at_utc: number;
}

export interface GroupAliasesResponse {
  alias_generation: number;
  groups: CombinedGroupDto[];
}
/** The answer to a request that takes long. The row above the footer shows how it goes on. */
export interface HandedOver { work: WorkDto }

export type ListView = "files" | "sets" | "sorted" | "grouped" | "threaded" | "counts";
export type ListJobState = "waiting" | "running" | "paused" | "done" | "cancelled" | "failed";
/** A long list that the server makes, also while another page is open. */
export interface ListJobDto {
  id: DecimalId;
  about: {
    view: ListView; scope: QueryScope; content_type: ContentType | null; phrase: string | null;
    /** Whether filters apply. */
    filtered: boolean;
    within: ThreadPathSegment[]; levels?: ThreadLevelSpec[];
    /** The branch of a threaded view that is made. Absent for its first level. */
    path?: ThreadPathSegment[]; sort?: SortKey[]; dimensions?: FacetDimension[];
  };
  state: ListJobState;
  /** Percent of the index of files that this list waits for, or null when it does not wait for it. */
  preparing?: number | null;
  /** Every file is read, and they are being put in order. */
  arranging: boolean;
  /** Files read so far. */
  done: number;
  /** Null when only reading them tells how many there are. Hide and block rules can leave some of them out. */
  total: number | null;
  /** By the speed so far. */
  secs_left: number | null;
  worked_secs: number;
  created_at_utc: number;
  ended_at_utc: number | null;
  error: string | null;
}
/** What happens to the job that runs when the user opens another long list. */
export type WhenAnotherStarts = "finish" | "queue" | "cancel";
/** The jobs in the order in which they run, followed by those that have ended, the latest first. */
export interface ListJobsDto { jobs: ListJobDto[]; when_another_starts: WhenAnotherStarts }
/** What opens the list of a job again. */
export type ListRequest = { collapse_archives?: boolean; max_crosspost_groups?: number; ast: QueryAst; search_phrase: string | null; branch: MemberExpr | null; levels?: ThreadLevelSpec[]; within?: ThreadPathSegment[] };

export interface CategoryPolicyResponse {
  rule_ids: DecimalId[];
  /** `null` when counting them would have taken too long. */
  affected_files: number | null;
  /** Files whose downloads were deleted, and those of which some stay. */
  deleted_copies?: number;
  kept_copies?: number;
  /** The rule holds already. The downloads are still being deleted. */
  work?: WorkDto;
  meta: QueryPublicationMeta;
}

export interface CategoryPolicyPlanDto {
  affected_files: number;
  local_copies_count: number;
  local_copies_bytes: number;
  protected_copies: number;
}

export interface CategoryDeletePlanDto {
  matching_files: number;
  eligible_files: number;
  skipped_protected_files: number;
  local_copies_count: number;
  local_copies_bytes: number;
  affected_sets: number;
}

export interface CategoryDeleteOutcomeDto {
  deleted_files: number;
  deleted_articles: number;
  deleted_sets: number;
  skipped_protected_files: number;
  deleted_file_ids?: DecimalId[];
  deleted_local_paths?: string[];
  failed_local_paths?: string[];
  meta: QueryPublicationMeta;
}

export const MEDIA_GROUP_KEYS = ["resolution_bucket", "duration_bucket", "aspect_ratio", "video_codec", "audio_codec",
  "frame_rate", "audio_sample_rate", "audio_channels"] as const;
export type MediaGroupKey = typeof MEDIA_GROUP_KEYS[number];

export const THREAD_GROUP_KEYS = ["group_name", "content_type", "extension", "sender", "release_set",
  "subject_pattern", "subject_start", "file_pattern", "set_number", "date_day", "date_month", "age_bucket", "size_bucket", "completeness", "availability", "set_tag", ...MEDIA_GROUP_KEYS] as const;
export interface ThreadDownload {
  scope: QueryScope;
  evaluated_at_utc_secs: number;
  timezone_offset_secs: number;
  levels: ThreadGroupKey[];
  starts: { files: DecimalId[]; at: number; label: string | null }[];
}
export type ThreadGroupKey = typeof THREAD_GROUP_KEYS[number];
export type ThreadSortBy = "count" | "label" | "latest_date" | "total_bytes";

export interface ThreadLevelSpec {
  key: ThreadGroupKey;
  sort_by: ThreadSortBy;
  direction: SortDirection;
}

export const DEFAULT_THREAD_LEVELS: ThreadLevelSpec[] = [
  { key: "group_name", sort_by: "count", direction: "desc" },
  { key: "sender", sort_by: "count", direction: "desc" },
  { key: "release_set", sort_by: "latest_date", direction: "desc" },
  { key: "extension", sort_by: "label", direction: "asc" },
];

export interface ThreadPathSegment {
  key: ThreadGroupKey;
  value: string | null;
  set_id: DecimalId | null;
}

/** A heading above files that have a value in common. */
export interface GroupHeadingDto extends ThreadPathSegment, TotalSizeDto {
  /** Names the group. It stays the same on every page and after a crawl. */
  path: string[];
  label: string;
  /** Files that share their value with no other file. */
  single: boolean;
  /** Counts every file of the group, not only those on the page. */
  file_count: number;
  latest_post_date_utc: number | null;
  predicate: MemberExpr | null;
  /** The heading stands before this item of the page. */
  at: number;
  closed: boolean;
  /** The group began on an earlier page. */
  continued: boolean;
}

export interface GroupedListOptions {
  /** At most two. Without any, the answer is a plain list of the files in `within`. */
  levels: ThreadLevelSpec[];
  within: ThreadPathSegment[];
  evaluated_at_utc_secs: number;
  timezone_offset_secs: number;
  /** Whether groups are closed, except those that `toggled` names. */
  closed?: boolean;
  toggled?: string[][];
}

/** A set that a file belongs to. */
export interface FileSetDto {
  set_id: DecimalId;
  title: string | null;
  content_type: ContentType;
  /** Put together by the user, not found automatically. */
  hand_made: boolean;
  files: number;
  /** Which of these files this one is, from 1. */
  position: number;
}

export interface ThreadBranchNodeDto extends ThreadPathSegment, FacetBucketDto {
  latest_post_date_utc: number | null;
}

export interface ThreadFileItemDto extends FileRowDto {
  set_id: DecimalId | null;
  set_title: string | null;
  group_names: string[];
}

export interface ThreadNodesRequest extends GroupedQueryFilter {
  levels: ThreadLevelSpec[];
  path: ThreadPathSegment[];
  leaf_sort_keys: SortKey[];
  cursor?: string | null;
  page_size?: number | null;
  collapse_archives?: boolean;
}

export interface ThreadNodesResponse extends CountState {
  meta: QueryPublicationMeta;
  total_distinct: number;
  next_cursor: string | null;
  kind: "branches" | "files";
  branches: ThreadBranchNodeDto[];
  files: ThreadFileItemDto[];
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

/** Unsaved connection settings to try. */
export interface ProviderDraftPayload extends Pick<ProviderUpsertPayload,
  "host" | "port" | "tls_mode" | "username" | "password" | "clear_credentials"> {
  /** The provider being edited. Its stored credentials are used only for the target they were saved for. */
  endpoint_id?: DecimalId;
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
  /** Null while it answers. Set once a second attempt to connect has failed. */
  unreachable_since_utc?: number | null;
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

/** A downloaded file on the disk. */
export interface SavedCopyDto {
  local_copy_id: DecimalId;
  managed_rel_path: string;
  /** Whether it may be opened directly. Files that could run something may not. */
  openable: boolean;
}

/** Which build is running, and the pages about BinDiggity on the web. */
export interface AboutDto {
  version: string;
  /** Null for a program that was built without its Git history. */
  build: { commit: string; committed_at: string } | null;
  /** The operating system and the processor, such as "windows x86_64". */
  system: string;
  /** `support` is the page for donations on Ko-fi. */
  links: { source: string; changes: string; guide: string; issues: string; license: string; support: string };
}

export interface DownloadLocationDto {
  folder: string;
  /** Whether the application runs on this computer and can open files on it. */
  opens_files: boolean;
}

export interface LocalCopyDto extends SavedCopyDto {
  file_id: DecimalId;
  blake3_hex: string;
  byte_size: number;
  state: string;
  verified_at_utc: number;
}

export interface DownloadDeletionDto {
  /** Files that were deleted from the disk. */
  changed: number;
  total_copies: number;
  /** Files that stay, because they are protected, in use or changed by another program. */
  failed_local_paths: string[];
  /** Downloads that left the queue. */
  cleared: number;
  /** Interrupted downloads whose parts were deleted by themselves. */
  partials: number;
  stopped: boolean;
}

/** The newsgroup under which most files of an imported NZB are listed. */
export interface NzbNewsgroup { group_id: DecimalId; group_name: string; followed: boolean }

export interface DownloadReceiptDto {
  jobs: DurableJobDto[];
  /** Files with an unchanged finished copy at their destination, for which no job was needed. */
  already_downloaded?: { file_id: DecimalId; managed_rel_path: string }[];
}

export interface CacheStatsDto {
  payload_entries: number;
  payload_bytes: number;
  payload_budget_bytes: number;
  thumbnail_entries: number;
  thumbnail_bytes: number;
  thumbnail_budget_bytes: number;
  thumbnail_disk_entries: number;
  thumbnail_disk_bytes: number;
  thumbnail_disk_budget_bytes: number;
}

export interface DurableJobDto {
  propagation_wait_until_utc?: number | null;
  waiting_propagation?: boolean;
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
  /** -1 low, 0 normal, 1 high. */
  priority?: number;
  /** The place of a download among those of the same priority. The lowest one comes first. */
  queue_rank?: number;
  /** Why a crawl is still in the queue, as of the last reading of the list. */
  waits?: CrawlWait;
  created_at_utc: number;
  updated_at_utc: number;
}
/** `crawl` is another one of the same newsgroup, and `turn` the limit of newsgroups at once. */
export type CrawlWait = { for: "provider" | "turn" | "paused" | "offline" | "quiet_hours" } | { for: "crawl"; job_id: DecimalId };

/** Why no download starts at the moment. */
export type QueueHold = "offline" | "pause_all" | "paused" | "quiet_hours" | "catalog" | "no_provider" | "unreachable";

/** What the running downloads bring in, and the settings of the queue. */
export interface DownloadQueueDto {
  now_utc: number;
  paused: boolean;
  /** When the pause ends by itself. */
  paused_until_utc: number | null;
  /** How many downloads run side by side. */
  at_once: number;
  hold: QueueHold | null;
  connections: { active: number; limit: number };
  /** The limit for all network work together, in bytes a second. */
  speed_limit: number | null;
  /** Null while nothing runs, and until it is measured. */
  bytes_per_sec: number | null;
  /** The speeds up to now, oldest first. */
  history: number[];
  history_step_secs: number;
  /** What came in since the application started. */
  session_bytes: number;
  /** The running downloads, by job. */
  jobs: Record<DecimalId, DownloadFiguresDto | PropagationWaitDto>;
}
export interface PropagationWaitDto {
  state: "queued";
  waiting_propagation: true;
  propagation_wait_until_utc: number;
}
export interface DownloadFiguresDto {
  propagation_wait_until_utc?: never;
  bytes_per_sec: number | null;
  bytes_done: number;
  bytes_total: number | null;
  parts_done: number;
  parts_total: number;
  parts_missing: number;
}
export type QueuePlace = "first" | "last" | { before: DecimalId };
export type QueueAction = "pause" | "resume" | "cancel" | "retry";

// ---- Phase 5: policies, NZB/archives, workflow, storage/backups, settings ----

export type PolicyAxis = "hide" | "block" | "protect" | "auto_delete";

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

/** An NZB as text, or the file itself when it is large or not UTF-8. */
export type NzbDocument = string | Blob;

export interface NzbExportReportDto {
  file_count: number;
  total_segments: number;
  missing_parts: number;
  incomplete_files: DecimalId[];
  empty_files: DecimalId[];
  unnamed_files: number;
  without_groups: number;
  unconfirmed_availability: number;
  unavailable_files: number;
  includes_password?: boolean;
}

/** `xml` is null when parts are missing and an incomplete export was not allowed. */
export interface NzbExportDto {
  xml: string | null;
  file_count: number;
  report?: NzbExportReportDto;
}

export interface SupplementalProposalDto {
  file_id: DecimalId;
  expected_parts: number;
  missing_parts_before: number;
  missing_parts_after: number;
  matches: {
    subject: string;
    evidence: "shared_articles" | "name_and_poster";
    shared_articles: number;
    new_parts: number[];
    alternative_parts: number[];
    new_declared_bytes: number;
  }[];
  unmatched_files: number;
  needs_confirmation: boolean;
}

/** An interrupted download whose finished parts are kept on disk. */
export interface PartialDownloadDto {
  file_id: DecimalId;
  dest_rel_path: string;
  bytes_done: number;
  byte_size: number | null;
  updated_at_utc: number;
}

export interface RepairPlanDto {
  file_id: DecimalId;
  verdict: "nothing_missing" | "possible" | "needs_downloads" | "not_enough_recovery_blocks" | "unknown" | "no_recovery_files";
  block_size: number;
  total_blocks: number;
  missing_blocks: number;
  recovery_blocks: number;
  recovery_files: number;
  fetch_bytes: number;
  files: {
    filename: string;
    file_id: DecimalId | null;
    byte_size: number;
    blocks: number;
    missing_blocks: number;
    state: "downloaded" | "partly_downloaded" | "not_downloaded" | "not_in_catalog";
  }[];
}

export interface NzbPreviewDto {
  file_count: number;
  total_segments: number;
  total_declared_bytes: number;
  unknown_size_files: number;
  existing_article_overlaps: number;
  existing_files?: number;
  has_password?: boolean;
  files: {
    subject: string;
    filename: string | null;
    content_type: ContentType;
    groups: string[];
    declared_bytes: number | null;
    segment_count: number;
    missing_segment_count?: number;
    duplicate_segment_count?: number;
    existing_file_id?: DecimalId | null;
    download_active?: boolean;
  }[];
}

export interface ArchivePasswordDto {
  /** Null for one read from the subject, which is not stored. */
  password_id: number | null;
  value: string;
  source: "nzb" | "nzb_name" | "subject" | "text_file" | "user";
  source_name: string | null;
}

export interface FilePasswordsDto {
  passwords: ArchivePasswordDto[];
  /** A listed member of the archive, or of another archive in its set, is encrypted. */
  encrypted: boolean;
  /** Only after a search: the text files that were read. */
  searched?: string[];
}

export interface ArchiveEntriesDto {
  file_id: DecimalId;
  entries: ArchiveEntryDto[];
  has_dangerous_entries?: boolean;
  dangerous_entries?: string[];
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
  thread_config_json?: string | null;
  name: string;
  query_ast_json: string;
  presentation: string;
  created_at_utc: number;
  updated_at_utc: number;
  search_phrase?: string | null;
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
  /** Counting ends above MAX_NEW_COUNT. Null when the server could not count. */
  new_since_reviewed_count: number | null;
  /** What the count includes. */
  counted_revision: number;
  created_at_utc: number;
  updated_at_utc: number;
  search_phrase?: string | null;
}
export const MAX_NEW_COUNT = 10_000;

export type StorageRole = "downloads" | "cache";
export interface StorageLocation {
  path: string;
  custom: boolean;
  file_system: string;
  has_permissions: boolean;
  free_bytes: number | null;
  used_bytes: number | null;
  available: boolean;
  different_volume: boolean;
  pending: string | null;
  pending_error: string | null;
}
export interface StorageLocations {
  data: StorageLocation;
  downloads: StorageLocation;
  cache: StorageLocation;
  downloads_blocking: {
    local_copies: number; local_bytes: number; partials: number; partial_bytes: number;
    deletions: number; deletion_bytes: number;
  };
  restart_required: boolean;
  can_edit: boolean;
}
export interface StoragePick {
  token: string;
  preview: Pick<StorageLocation, "path" | "different_volume" | "has_permissions" | "file_system" | "free_bytes"> & { role: StorageRole };
}
export interface StorageDiagnosticsDto {
  downloads_free_bytes?: number | null;
  cache_free_bytes?: number | null;
  root_path: string;
  root_uuid: string;
  volume_total_bytes: number;
  volume_free_bytes: number;
  catalog_db_bytes: number;
  catalog_wal_bytes: number;
  catalog_shm_bytes: number;
  media_memory_cache_bytes: number;
  sqlite_page_size: number;
  sqlite_page_count: number;
  sqlite_freelist_count: number;
  dbstat_allocated_bytes: number;
  /** The rest takes minutes to find out with a large catalog on a slow drive, and comes later. */
  measuring?: boolean;
  downloads_bytes?: number;
  cache_dir_bytes?: number;
  staging_bytes?: number;
  backups_bytes?: number;
  scratch_bytes?: number;
  logs_bytes?: number;
  article_count?: number;
  file_count?: number;
  estimated_bytes_per_article?: number;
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

export type RetentionHold = "compacting" | "protect_rule" | "switched_off" | "pause_all" | "optional_paused" | "quiet_hours";

export interface RetentionRuleDto {
  group_id: DecimalId;
  group_name: string;
  keep_days: number;
  last_run_utc: number | null;
  last_removed_files: number;
  last_kept_files: number;
  last_error: string | null;
}

export interface RetentionResponse {
  rules: RetentionRuleDto[];
  /** Why no newsgroup is cleaned up now. */
  hold: RetentionHold | null;
}

export interface RetentionPlanDto {
  /** Before protections are checked. */
  expired_files: number;
  oldest_post_utc: number | null;
  undated_files: number;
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
  origin: "manual" | "auto";
  /** The file is in the backups folder and has the recorded size. */
  file_present: boolean;
}

/** How many automatic backups of each kind stay. */
export interface BackupPolicyDto {
  keep_settings: number;
  keep_full: number;
}

export interface BackupKindStatusDto {
  last_auto_utc: number | null;
  /** Why an automatic backup that is due was not made. */
  problem: "jobs_running" | "failed" | { low_space: { needed_bytes: number } } | null;
  problem_at_utc: number | null;
}

export interface BackupsResponse {
  receipts: BackupReceiptDto[];
  policy: BackupPolicyDto;
  status: { settings: BackupKindStatusDto; full: BackupKindStatusDto };
  full_backup_bytes: number;
  /** The full backup that is being made now. */
  running: { origin: "manual" | "auto"; started_at_utc: number } | null;
}

export interface CompactPlanDto {
  catalog_bytes: number;
  reclaimable_bytes: number;
  after_bytes: number;
  /** Free space that the copy needs for a while. */
  needed_bytes: number;
  free_bytes: number;
  estimated_seconds: number;
  refusal: "little_to_gain" | "low_space" | "unfinished" | null;
}

export interface CompactProgressDto {
  phase: "copying" | "checking" | "switching";
  percent: number;
  cancelling: boolean;
  started_at_utc: number;
}

export type CompactEndedDto =
  | { result: "done"; before_bytes: number; after_bytes: number; seconds: number }
  | { result: "cancelled" }
  | { result: "failed"; message: string };

export interface CompactResponse {
  plan: CompactPlanDto;
  running: CompactProgressDto | null;
  /** How the last run ended since the application started. */
  last: CompactEndedDto | null;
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

export type AutoClearMode = "never" | "on_restart" | "immediately" | "after_duration";
export interface QueueAutoClearRule {
  mode: AutoClearMode;
  after_minutes: number;
  include_failed: boolean;
}
export interface QueueAutoClearSettings {
  downloads: QueueAutoClearRule;
  jobs: QueueAutoClearRule;
}

export interface UsenetQolSettings {
  queue_auto_clear?: QueueAutoClearSettings;
  propagation_delay: {
    enabled: boolean;
    min_post_age_minutes: number;
    retry_window_minutes: number;
    retry_delay_minutes: number;
  };
  provider_routing: {
    priority_tiers_enabled: boolean;
    retention_skip_enabled: boolean;
    overrides: Record<DecimalId, { priority: number | null; max_retention_days: number | null }>;
  };
  disk_and_io: {
    custom_free_space_enabled: boolean;
    min_free_download_mib: number;
    min_free_crawl_mib: number;
    background_io_priority_enabled: boolean;
  };
  archive_trap_warnings: { enabled: boolean; dangerous_extensions: string[] };
  par2_deobfuscation: { enabled: boolean };
  volume_gap_detection: { enabled: boolean };
  clutter_hygiene: {
    enabled: boolean;
    hide_tiny_files: boolean;
    tiny_file_max_bytes: number;
    hide_companion_junk: boolean;
    companion_extensions: string[];
    hide_crosspost_floods: boolean;
    max_crosspost_groups: number;
  };
}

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
  /** Absent while the posts are counted for the first time. */
  location_count: number | null;
  unscanned_or_partial_ranges: number;
  unresolved_ranges: number;
  pruned_ranges: number;
}

export interface ProviderStatsResponse {
  providers: ProviderStatsDto[];
  /** How far the first count of the posts is. */
  counting?: { done: number; total: number } | null;
}

// ---- Accounts: allowances, bandwidth and provider tests ----

export interface ProviderUsageDto {
  endpoint_id: DecimalId;
  name: string;
  role: string;
  allowance_bytes: number | null;
  reset_at_utc: number | null;
  reset_timezone: string | null;
  allow_optional: boolean;
  observed_bytes: number;
  reserved_bytes: number;
  period_started_at_utc: number | null;
  reported_remaining_bytes: number | null;
  reported_at_utc: number | null;
  exhausted: boolean;
  optional_work_allowed: boolean;
}

export type AllowancePayload = Pick<ProviderUsageDto,
  "allowance_bytes" | "reset_at_utc" | "reset_timezone" | "allow_optional" | "reported_remaining_bytes">;

export interface ProviderUsageResponse {
  providers: ProviderUsageDto[];
  connections: Record<DecimalId, { connection_limit: number; connection_cap: number }>;
}

export interface BandwidthPolicyDto {
  bytes_per_sec: number | null;
  until_utc: number | null;
  then_bytes_per_sec: number | null;
}

export interface BandwidthResponse {
  policy: BandwidthPolicyDto;
  effective_bytes_per_sec: number | null;
}

export interface ConnectionReportDto {
  ok: boolean;
  compressed: boolean;
  capabilities: string[];
  stages: {
    stage: string;
    status: "passed" | "failed" | "skipped";
    elapsed_ms: number;
    detail: string;
    failure_class: string | null;
  }[];
}

export interface DraftTestResponse {
  report: ConnectionReportDto;
  credentials: "entered" | "stored" | "none";
}

export interface ThroughputTestPayload {
  max_bytes: number;
  max_seconds: number;
  connections: number;
  confirmed: true;
  allow_fill: boolean;
}

export interface ThroughputReportDto {
  received_bytes: number;
  elapsed_ms: number;
  bytes_per_second: number;
  articles_read: number;
  articles_missing: number;
  ended_by: string;
  bandwidth_cap: number | null;
  connection_limit: number;
  error: string | null;
}

// ---- Watches and the review inbox ----

export interface WatchPayload {
  name: string;
  query_ast: QueryAst;
  search_phrase: string | null;
  include_existing: boolean;
}

export interface WatchDto extends WatchPayload {
  watch_id: number;
  enabled: boolean;
  watch_revision: number;
  seed_state: "pending" | "complete" | "too_large";
  backlog: number;
  new_items: number;
  dropped_items: number;
  evaluated_at_utc: number | null;
  last_error: string | null;
}

/** One entry of the `watch_matches` event. */
export interface WatchNoticeDto {
  watch_id: number;
  name: string;
  new_items: number;
}

export interface ReviewItemDto {
  item_id: number;
  watch_id: number;
  watch_name: string;
  file_id: DecimalId;
  display_filename: string | null;
  normalized_subject: string | null;
  content_type: ContentType;
  known_bytes: number | null;
  post_date_utc: number | null;
  reason: string;
  state: string;
  created_at_utc: number;
}

export interface ReviewPageDto {
  items: ReviewItemDto[];
  next_before: number | null;
}

// ---- Duplicate evidence, download history and media facts ----

export interface FileStatusDto {
  file_id: DecimalId;
  queued: boolean;
  local_copy: "present" | "modified" | "missing" | null;
  /** The copy in the downloads folder. Absent when that file is missing or was replaced. */
  saved?: SavedCopyDto | null;
  history:
    | { state: "off" }
    | { state: "completed"; completed_at_utc: number }
    | { state: "no_record"; since_utc: number };
  source_key: string | null;
  content_key: string | null;
  /** Size of the posts, when the file's own size is not known yet. */
  posted_bytes?: number | null;
}

export interface DuplicateReportDto {
  status: FileStatusDto;
  matches: {
    file_id: DecimalId;
    kind: "same_source" | "same_bytes" | "possible_repost";
    display_filename: string | null;
    normalized_sender: string | null;
    post_date_utc: number | null;
    known_bytes: number | null;
    reason: string;
  }[];
}

export interface DownloadHistoryDto {
  enabled: boolean;
  since_utc: number;
  entries: number;
  max_entries: number;
}

export interface MediaFactsDto {
  file_id: DecimalId;
  container: string | null;
  width: number | null;
  height: number | null;
  duration_ms: number | null;
  duration_conflict: boolean;
  video_codec: string | null;
  audio_codec: string | null;
  frame_rate_milli: number | null;
  bit_rate: number | null;
  audio_sample_rate: number | null;
  audio_channels: number | null;
  evidence: string;
  read_at_utc: number;
}

// ---- Destination presets ----

export interface PresetPayload {
  name: string;
  path_template: string;
  collision: "reject" | "rename";
  priority: number;
}

export interface PresetDto extends PresetPayload {
  preset_id: number;
}

export interface PlannedDownloadDto {
  file_id: DecimalId;
  dest_rel_path: string;
  state: "ready" | "renamed" | "conflict" | "rejected";
  reason: string | null;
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

/** How a video will be played. Only `ready` plans have a usable `mode`. */
export interface PlaybackPlanDto {
  status: "ready" | "unsupported" | "unavailable" | "blocked";
  mode: "direct" | "remux" | "transcode";
  reason: string | null;
  duration_ms: number | null;
  container: string | null;
  video_codec: string | null;
  audio_codec: string | null;
  width: number | null;
  height: number | null;
  transcode_available: boolean;
  transcode_enabled: boolean;
  original_plays: boolean;
  /** Conversion sizes that are not larger than the picture, largest first. */
  sizes: PictureSize[];
  converted_to: PictureSize | null;
}
export type PictureSize = "720p" | "480p" | "360p";
export type PictureChoice = "auto" | "original" | PictureSize;
export interface SubtitleTrackDto {
  id: string;
  language: string | null;
  title: string | null;
  default: boolean;
  forced: boolean;
  /** The name of a subtitle file beside the video. Null for a track inside it. */
  file: string | null;
  /** False for subtitles that are pictures. */
  playable: boolean;
}
export interface SubtitleListDto {
  /** Whether the tracks inside the video are known, or what finding them would take. */
  inside: "ready" | "fetch" | "too_large" | "unavailable" | "not_installed";
  /** The whole video is on the server, so only the way from there can be slow. */
  local: boolean;
  tracks: SubtitleTrackDto[];
}
export interface PlaybackSeekDto { requested_ms: number; actual_ms: number }
export interface PlaybackPolicyDto { remux: boolean; transcode: boolean }
export interface ThumbnailPolicyDto { remote_stills: boolean }
export interface ThumbnailSettingsDto { policy: ThumbnailPolicyDto; engine_available: boolean; max_fetch_bytes: number }
export interface PlaybackSettingsDto { policy: PlaybackPolicyDto; engine_available: boolean; engine_detail: string }

export interface QuietHoursDto {
  enabled: boolean;
  start_minute: number;
  end_minute: number;
  timezone: string;
  hold_queue: boolean;
}

export interface PauseDto {
  until_utc: number | null;
}

export type PauseScope =
  | { scope: "all" }
  | { scope: "optional" }
  | { scope: "group"; id: DecimalId }
  | { scope: "provider"; id: DecimalId };

export interface ScanCadenceDto {
  interval_secs: number;
  next_due_utc: number;
  error_streak: number;
  last_completed_utc: number | null;
  last_new_articles: number | null;
}

export type ScanHold =
  | "pause_all" | "offline" | "automation_off" | "switched_off" | "optional_paused"
  | "quiet_hours" | "no_provider" | "low_disk" | "backlog";

export type OlderHold = "switched_off" | "low_disk";

export interface GroupReadBackDto {
  epoch_id: DecimalId;
  reached: "more" | "start" | "keep_limit";
  covered: number;
  articles: number;
  oldest_post_utc: number | null;
  keep_days: number | null;
  updated_utc: number;
}

/** What a newsgroup has instead of the default. Null follows the default. */
export interface GroupRefreshDto {
  auto_refresh: boolean | null;
  /** `most` is null for no limit. */
  headers_per_refresh: { most: number | null } | null;
  read_older: boolean | null;
  /** The accounts it is crawled from. Null for every one that has it. */
  providers: DecimalId[] | null;
}

/** A followed newsgroup at one provider. */
export interface GroupSourceDto {
  endpoint_id: DecimalId;
  cadence: ScanCadenceDto | null;
  read_back: GroupReadBackDto | null;
  reading_older: boolean;
  /** The numbering that its crawls read. Null before the first one. */
  epoch_id: DecimalId | null;
  /** The date of the oldest posts that were crawled here. */
  oldest_post_utc: number | null;
  /** Whether the newsgroup is crawled from here. */
  used: boolean;
}

export interface GroupScheduleDto {
  group_id: DecimalId;
  group_name: string;
  settings: GroupRefreshDto;
  effective: { auto_refresh: boolean; headers_per_refresh: number | null; read_older: boolean };
  /** Started by hand, and not covered yet. */
  started: boolean;
  sources: GroupSourceDto[];
  keep_days: number | null;
}

export type PrefetchHold =
  | "switched_off" | "profile" | "paused" | "quiet_hours" | "offline"
  | "no_provider" | "requested_work" | "low_disk" | "provider_errors" | "rarely_used";

export interface WorkScheduleResponse {
  schedule: {
    quiet_hours: QuietHoursDto;
    pause_all_until_utc: number | null;
    optional: PauseDto | null;
    providers: Record<DecimalId, PauseDto>;
    groups: Record<DecimalId, PauseDto>;
    fixed_connections: boolean;
    /** No limit when null. */
    headers_per_refresh: number | null;
    read_older: boolean;
    /** How many newsgroups are crawled side by side. */
    groups_at_once: number;
  };
  scan_hold: ScanHold | null;
  older_hold: OlderHold | null;
  /** Whether newsgroups without their own setting refresh by themselves. */
  auto_refresh: boolean;
  /** Empty while the newsgroups take turns. */
  crawl_order: DecimalId[];
  /** The followed newsgroups, in crawl order. */
  groups: GroupScheduleDto[];
  connections: Array<{ endpoint_id: DecimalId; load: { active: number; waiting: number; active_limit: number; hard_cap: number } }>;
  prefetch: { hold: PrefetchHold | null; ready_files: number; ready_bytes: number; used: number; unused: number };
  now_utc: number;
}
