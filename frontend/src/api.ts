import type {
  PauseScope,
  QuietHoursDto,
  GroupRefreshDto,
  WorkScheduleResponse,
  ActionKind,
  AuthStatusDto,
  ProviderUpsertPayload,
  ProviderDraftPayload,
  DraftTestResponse,
  GroupCreatePayload,
  ArchiveEntriesDto,
  QueueAutoClearRule,
  UsenetQolSettings,
  VolumeGapReport,
  AutomationSwitchDto,
  CheckResultDto,
  ContentChecksDto,
  ContentCheckSettingsDto,
  ContentFactsDto,
  PlaybackPlanDto,
  PlaybackPolicyDto,
  PlaybackSeekDto,
  PlaybackSettingsDto,
  PictureChoice,
  SubtitleListDto,
  ThumbnailPolicyDto,
  ThumbnailSettingsDto,
  BackupPolicyDto,
  BackupReceiptDto,
  BackupsResponse,
  CompactResponse,
  BackupTier,
  BookmarkDto,
  CacheStatsDto,
  HandedOver,
  WorkDto,
  ListJobsDto,
  ListRequest,
  WhenAnotherStarts,
  CategoryDeleteOutcomeDto,
  CategoryDeletePlanDto,
  CategoryPolicyPlanDto,
  CategoryPolicyResponse,
  ContentType,
  DecimalId,
  DecisionEvidenceDto,
  DownloadDeletionDto,
  DownloadReceiptDto,
  DirectorySearchPageDto,
  DirectorySyncResponseDto,
  DurableJobDto,
  EffectiveLimitsDto,
  FacetQueryRequest,
  FacetQueryResponse,
  FileSetDto,
  GroupedListOptions,
  FileRowDto,
  GroupRemovalOutcomeDto,
  GroupRemovalPlanDto,
  JobKind,
  LocalCopyDto,
  DownloadQueueDto,
  JobState,
  QueueAction,
  QueuePlace,
  AboutDto,
  DownloadLocationDto,
  MemberExpr,
  NewsgroupDto,
  FilePasswordsDto,
  NzbDocument,
  NzbExportDto,
  NzbNewsgroup,
  NzbPreviewDto,
  PartialDownloadDto,
  RepairPlanDto,
  SupplementalProposalDto,
  PolicyAxis,
  PolicyExceptionDto,
  PolicyRuleDto,
  Presentation,
  ProfileSettingsDto,
  ProviderDto,
  ProviderStatsResponse,
  PruneCriteria,
  RetentionPlanDto,
  RetentionResponse,
  PruneOutcomeDto,
  PrunePlanDto,
  QueryAst,
  QueryPublicationMeta,
  QueryResponse,
  QuerySummary,
  QueryScope,
  ThreadPathSegment,
  ResourceProfile,
  SavedSearchDto,
  SelectionResponse,
  SetMemberDto,
  StorageDiagnosticsDto, StorageRole, StorageLocations, StoragePick,
  ThreadNodesRequest,
  ThreadDownload,
  ThreadNodesResponse,
  VirtualScopeDto,
  AllowancePayload,
  BandwidthPolicyDto,
  BandwidthResponse,
  ConnectionReportDto,
  DownloadHistoryDto,
  DuplicateReportDto,
  FileStatusDto,
  MediaFactsDto,
  PlannedDownloadDto,
  PresetDto,
  PresetPayload,
  ProviderUsageResponse,
  ReviewPageDto,
  ThroughputReportDto,
  ThroughputTestPayload,
  WatchDto,
  WatchPayload,
  CrawlEstimateDto,
  ProviderCoverageDto,
  HeaderCrawlPayload,
} from "./contracts";
import { askAgain, loadList } from "./turns";

export interface ApiClientConfig {
  csrfToken?: string;
}

export interface CategoryDeleteRequest {
  scope: QueryScope;
  content_type: ContentType | null;
  predicates: MemberExpr[];
  delete_local_copies?: boolean;
  include_protected?: boolean;
  /** Only files in these groups. Predicates can be left out then. */
  within?: ThreadPathSegment[];
  search_phrase?: string | null;
  evaluated_at_utc_secs?: number;
  timezone_offset_secs?: number;
  /** Also blocks everything that matches one of these. */
  block_predicates?: MemberExpr[];
}

/** Predicates, or exactly these files. */
export interface CategoryPolicyRequest {
  action: "hide" | "block";
  predicates: MemberExpr[];
  file_ids?: DecimalId[];
  mode?: "per_category" | "combined";
  delete_local_copies?: boolean;
}

export interface PolicyRequest {
  axis: PolicyAxis;
  target_kind: string;
  target_id: DecimalId | null;
  predicate_json?: string | null;
  enabled?: boolean;
  /** All exceptions of the rule. Without a list a changed rule keeps those that it has. */
  exceptions?: { target_kind: string; target_id: DecimalId }[];
}

export class ApiError extends Error {
  readonly status: number;
  readonly code?: string;

  constructor(status: number, message: string, code?: string) {
    super(message);
    this.name = "ApiError";
    this.status = status;
    this.code = code;
  }
}

export const isHandedOver = <T extends object>(answer: T | HandedOver): answer is HandedOver => "work" in answer;

/** Reads `value[key]` as an array, tolerating missing or malformed responses. */
export function arrayField<T>(value: unknown, key: string): T[] {
  const field = (value as Record<string, unknown> | null | undefined)?.[key];
  return Array.isArray(field) ? (field as T[]) : [];
}

/** The server names its error category first. The person only needs the reason. */
const ERROR_CATEGORY = /^invalid query AST: /;

export function errorText(err: unknown, fallback: string): string {
  if (!(err instanceof Error)) return fallback;
  const reason = err.message.replace(ERROR_CATEGORY, "");
  return reason === err.message ? reason : reason.charAt(0).toUpperCase() + reason.slice(1);
}

async function responseError(resp: Response): Promise<ApiError> {
  let msg = `HTTP ${resp.status}`;
  let code: string | undefined;
  try {
    const body = (await resp.json()) as { error?: string; message?: string };
    if (body.message) msg = body.message;
    code = body.error;
  } catch {
    // Ignore non-JSON error body
  }
  return new ApiError(resp.status, msg, code);
}

export interface VideoStillData { url: string; durationMs: number | null }

/** `waiting` means that the connections are new, and that the jobs start again once the catalog is free. */
export type RefreshReply = { restarted_jobs: number; resumed_jobs: number; waiting?: undefined } | { waiting: true };

interface CatalogQuery {
  ast: QueryAst;
  search_phrase?: string | null;
  branch?: MemberExpr | null;
  max_crosspost_groups?: number;
}

export interface ThumbnailStreamFrame {
  file_id: DecimalId;
  edge: number;
  ok: boolean;
  content_type?: string;
  duration_ms?: number;
  body_len: number;
  code?: string;
  error?: string;
  body: Uint8Array<ArrayBuffer>;
}

export class ApiClient {
  private csrfToken: string;

  constructor(config: ApiClientConfig = {}) {
    this.csrfToken = config.csrfToken ?? "";
  }

  setCsrfToken(token: string | null): void {
    this.csrfToken = token ?? "";
  }

  private async request<T>(method: "GET" | "POST" | "PUT" | "PATCH" | "DELETE", path: string, body?: unknown, signal?: AbortSignal,
    headers: Record<string, string> = {}): Promise<T> {
    if (body !== undefined) {
      headers["Content-Type"] = body instanceof Blob ? "application/x-nzb" : "application/json";
    }
    if (method !== "GET" && this.csrfToken) {
      headers["X-CSRF-Token"] = this.csrfToken;
    }
    const resp = await fetch(path, {
      method,
      headers,
      credentials: "same-origin",
      body: body === undefined || body instanceof Blob ? body : JSON.stringify(body),
      signal,
    });
    if (!resp.ok) throw await responseError(resp);
    if (resp.status === 204) {
      return {} as T;
    }
    const text = await resp.text();
    if (resp.headers?.get("Content-Type")?.startsWith("text/csv")) return text as T;
    return (text ? JSON.parse(text) : {}) as T;
  }

  /** For what only has to be found out, however long that takes. The server ends it when `signal` does or the page is gone. */
  private async untilDone<T extends object>(ask: () => Promise<T | HandedOver>, signal?: AbortSignal): Promise<T> {
    const answer = await ask();
    if (!isHandedOver(answer)) return answer;
    const { id } = answer.work;
    try {
      for (let turn = 0, failed = 0; ; turn++) {
        await askAgain(Math.min(turn, 3));
        signal?.throwIfAborted();
        let work: WorkDto;
        try { ({ work } = await this.getWork(id)); failed = 0; }
        catch (err) {
          // The connection can be gone for a moment. An answer of the server counts.
          if (err instanceof ApiError || ++failed > 5) throw err;
          continue;
        }
        if (work.state === "done") return work.result as T;
        if (work.state !== "running") throw new Error(work.error ?? "This was stopped.");
      }
    } finally {
      void this.dismissWork(id).catch(() => { /* Somebody dismissed it before, or it is a change that goes on. */ });
    }
  }

  listWork(): Promise<{ work: WorkDto[] }> {
    return this.request("GET", "/api/v1/work");
  }

  getWork(id: DecimalId): Promise<{ work: WorkDto }> {
    return this.request("GET", `/api/v1/work/${encodeURIComponent(id)}`);
  }

  /** What it did until then stays done. */
  stopWork(id: DecimalId): Promise<{ work: WorkDto }> {
    return this.request("POST", `/api/v1/work/${encodeURIComponent(id)}/stop`, {});
  }

  dismissWork(id: DecimalId): Promise<{ removed: boolean }> {
    return this.request("DELETE", `/api/v1/work/${encodeURIComponent(id)}`);
  }

  /** The long lists that the server makes, which go on when their page is left. */
  getListJobs(): Promise<ListJobsDto> {
    return this.request("GET", "/api/v1/list-jobs");
  }

  /** What opens the list of a job again. */
  getListRequest(id: DecimalId): Promise<{ request: ListRequest | ThreadNodesRequest | FacetQueryRequest }> {
    return this.request("GET", `/api/v1/list-jobs/${encodeURIComponent(id)}`);
  }

  runListJobNow(id: DecimalId): Promise<ListJobsDto> {
    return this.request("POST", `/api/v1/list-jobs/${encodeURIComponent(id)}/run-now`, {});
  }

  cancelListJob(id: DecimalId): Promise<ListJobsDto> {
    return this.request("POST", `/api/v1/list-jobs/${encodeURIComponent(id)}/cancel`, {});
  }

  /** Cancels an expanded threaded branch job and any open descendant branch jobs. */
  cancelBranchJob(request: ThreadNodesRequest): Promise<ListJobsDto> {
    return this.request("POST", "/api/v1/list-jobs/cancel-branch", request);
  }

  listGroupAliases(groupKey?: string): Promise<import("./contracts").GroupAliasesResponse> {
    const query = groupKey ? `?group_key=${encodeURIComponent(groupKey)}` : "";
    return this.request("GET", `/api/v1/group-aliases${query}`);
  }

  combineGroups(body: { group_key: string; members: string[]; canonical_key?: string; display_label?: string }):
    Promise<{ group: import("./contracts").CombinedGroupDto; alias_generation: number }> {
    return this.request("POST", "/api/v1/group-aliases/combine", body);
  }

  uncombineGroup(body: { group_key: string; member_key?: string; canonical_key?: string }):
    Promise<{ removed: number; alias_generation: number }> {
    return this.request("POST", "/api/v1/group-aliases/uncombine", body);
  }

  /** Takes one job that has ended off the list, or all of them. */
  clearListJobs(id?: DecimalId): Promise<ListJobsDto> {
    return id === undefined ? this.request("POST", "/api/v1/list-jobs/clear", {}) : this.request("DELETE", `/api/v1/list-jobs/${encodeURIComponent(id)}`);
  }

  setWhenAnotherListStarts(when_another_starts: WhenAnotherStarts): Promise<ListJobsDto> {
    return this.request("PUT", "/api/v1/list-jobs/setting", { when_another_starts });
  }

  /** For what can take long in a large newsgroup, see `loadList`. */
  private requestList<T>(path: string, body: unknown, signal?: AbortSignal): Promise<T> {
    return loadList(() => this.request<T>("POST", path, body, signal), signal);
  }

  getAuthStatus(): Promise<AuthStatusDto> {
    return this.request("GET", "/api/v1/auth/status");
  }

  private async authenticate(path: string, body: { nonce: string } | { password: string }) {
    const result = await this.request<{ csrf_token: string; cookie_name: string }>("POST", path, body);
    this.setCsrfToken(result.csrf_token);
    return result;
  }

  bootstrapAuth(nonce: string) {
    return this.authenticate("/api/v1/auth/bootstrap", { nonce });
  }

  login(password: string) {
    return this.authenticate("/api/v1/auth/login", { password });
  }

  async logout(): Promise<{ status: string }> {
    try {
      return await this.request("POST", "/api/v1/auth/logout");
    } finally {
      this.setCsrfToken(null);
    }
  }

  // The server stops a query when its request is aborted. Abort one as soon as something else takes its place.
  /**
   * `opens` says whether the user has just opened this list, or the page only asks again for one that it shows. A long list
   * then goes on as a job when its page is left. Without it, the server drops what nobody waits for. This holds for groups,
   * branches and counts, too.
   */
  queryCatalog(payload: CatalogQuery & { cursor?: string | null; opens?: boolean; collapse_archives?: boolean }, signal?: AbortSignal): Promise<QueryResponse> {
    return this.requestList("/api/v1/query", {
      ast: payload.ast,
      search_phrase: payload.search_phrase || null,
      branch: payload.branch ?? null,
      cursor: payload.cursor ?? null,
      max_crosspost_groups: payload.max_crosspost_groups,
      opens: payload.opens,
      ...(payload.collapse_archives ? { collapse_archives: true } : {}),
    }, signal);
  }

  /** Counts for a page that came back with `pending` set. The server waits up to two seconds for them. */
  queryCatalogSummary(payload: CatalogQuery & { opens?: boolean; collapse_archives?: boolean }, signal?: AbortSignal): Promise<QuerySummary> {
    return this.requestList("/api/v1/query/summary", {
      ast: payload.ast,
      search_phrase: payload.search_phrase || null,
      branch: payload.branch ?? null,
      max_crosspost_groups: payload.max_crosspost_groups,
      opens: payload.opens,
      ...(payload.collapse_archives ? { collapse_archives: true } : {}),
    }, signal);
  }

  /** Senders whose name or address contains the text, for someone who is typing it. */
  async findSenders(containing: string, content_type: ContentType | null, signal?: AbortSignal): Promise<string[]> {
    const { senders } = await this.request<{ senders: string[] }>("GET", "/api/v1/senders?" + new URLSearchParams({ containing, ...(content_type && { content_type }) }), undefined, signal);
    return senders;
  }

  /** Files under the headings of their groups. */
  queryGrouped(query: CatalogQuery & { cursor?: string | null; opens?: boolean; collapse_archives?: boolean },
    options: GroupedListOptions, signal?: AbortSignal): Promise<QueryResponse> {
    return this.requestList("/api/v1/query/grouped", { query: { ...query, search_phrase: query.search_phrase || null, ...(query.collapse_archives ? { collapse_archives: true } : {}) }, ...options }, signal);
  }

  /** Every file of one group, in the order of the list. */
  async queryGroupedFiles(query: CatalogQuery,
    options: GroupedListOptions, group: string[]): Promise<DecimalId[]> {
    for (let turn = 0; ; turn++) {
      const answer = await this.requestList<{ pending: boolean; file_ids: DecimalId[] }>("/api/v1/query/grouped/files",
        { query: { ...query, search_phrase: query.search_phrase || null }, ...options, group });
      if (!answer.pending) return answer.file_ids;
      await askAgain(turn);
    }
  }

  /** Fast bounded preview of a few newest files in a query or group. */
  quickPreview(body: {
    query: CatalogQuery & { collapse_archives?: boolean };
    options?: GroupedListOptions;
    group?: string[];
    limit?: number;
  }, signal?: AbortSignal): Promise<{ meta: QueryPublicationMeta; files: FileRowDto[]; has_more: boolean }> {
    return this.request("POST", "/api/v1/query/quick-preview", {
      ...body.query,
      search_phrase: body.query.search_phrase || null,
      options: body.options,
      group: body.group ?? [],
      limit: body.limit ?? 6,
    }, signal);
  }

  /** Which of up to 1,000 files the query matches. */
  matchFiles(payload: CatalogQuery, file_ids: readonly DecimalId[]):
    Promise<{ meta: QueryPublicationMeta; file_ids: DecimalId[] }> {
    return this.request("POST", "/api/v1/query/matches", {
      query: { ast: payload.ast, max_crosspost_groups: payload.max_crosspost_groups, search_phrase: payload.search_phrase || null, branch: payload.branch ?? null }, file_ids });
  }

  createSelection(action_kind: ActionKind, file_ids: DecimalId[]): Promise<SelectionResponse> {
    return this.request("POST", "/api/v1/selections", { action_kind, file_ids });
  }

  createSelectionFromQuery(body: {
    action_kind: ActionKind;
    query: CatalogQuery;
    options?: GroupedListOptions;
    group?: string[];
    expected_catalog_revision?: number;
    expected_policy_generation?: number;
    expected_alias_generation?: number;
    label?: string;
  }): Promise<(SelectionResponse & { total_files: number; alias_generation: number }) | HandedOver> {
    return this.request("POST", "/api/v1/selection-manifests/from-query", {
      ...body,
      query: { ...body.query, search_phrase: body.query.search_phrase || null },
    });
  }

  getSelectionManifestStatus(manifestId: DecimalId): Promise<{
    manifest_id: DecimalId;
    state: string;
    action_kind: string;
    catalog_revision: number;
    policy_generation: number;
    total_files: number | null;
    progress_done: number;
  }> {
    return this.request("GET", `/api/v1/selection-manifests/${encodeURIComponent(manifestId)}/status`);
  }

  executeSelectionManifest(manifestId: DecimalId, options: { confirmed: boolean; set_id?: DecimalId }):
    Promise<{ manifest_id: DecimalId; changed: number; failed_local_paths?: string[]; meta: QueryPublicationMeta } | HandedOver> {
    return this.request("POST", `/api/v1/selections/${encodeURIComponent(manifestId)}/execute`, options);
  }

  queryFacets(req: FacetQueryRequest & { opens?: boolean }, signal?: AbortSignal): Promise<FacetQueryResponse> {
    return this.requestList("/api/v1/query/facets", req, signal);
  }

  queryThreadNodes(req: ThreadNodesRequest & { opens?: boolean }, signal?: AbortSignal): Promise<ThreadNodesResponse> {
    return this.requestList("/api/v1/query/thread-nodes", req, signal);
  }

  refreshGrouping(
    content_type: ContentType,
    block_cap?: number,
  ): Promise<{
    sets_created: number;
    sets_updated: number;
    sets_removed: number;
    deferred_blocks: number;
    meta: QueryPublicationMeta;
  }> {
    return this.request("POST", "/api/v1/grouping/refresh", { content_type, block_cap });
  }

  listSetMembers(
    setId: DecimalId,
    contentType: ContentType,
    page?: { offset: number; limit: number },
  ): Promise<{ set_id: DecimalId; members: SetMemberDto[]; volume_gaps?: VolumeGapReport | null }> {
    return this.request(
      "GET",
      `/api/v1/sets/${encodeURIComponent(setId)}/members?content_type=${encodeURIComponent(contentType)}` +
        (page ? `&offset=${page.offset}&limit=${page.limit}` : ""),
    );
  }

  /** The sets that a file belongs to, those that the user made first. */
  listFileSets(fileId: DecimalId): Promise<{ sets: FileSetDto[] }> {
    return this.request("GET", `/api/v1/files/${encodeURIComponent(fileId)}/sets`);
  }

  /** Puts files together into a new set. Without a title it gets the one that their subjects share. */
  createSet(fileIds: readonly DecimalId[], title?: string, setTag?: string): Promise<{ set_id: DecimalId; meta: QueryPublicationMeta }> {
    return this.request("POST", "/api/v1/sets", { file_ids: fileIds, title: title || null, set_tag: setTag || null });
  }

  addSetMembers(setId: DecimalId, fileIds: readonly DecimalId[]): Promise<{ set_id: DecimalId; added: number; meta: QueryPublicationMeta }> {
    return this.request("POST", `/api/v1/sets/${encodeURIComponent(setId)}/add-members`, { file_ids: fileIds });
  }

  /** Takes a set apart that the user made. Its files stay in the catalog. */
  dissolveSet(setId: DecimalId): Promise<{ set_id: DecimalId; meta: QueryPublicationMeta }> {
    return this.request("POST", `/api/v1/sets/${encodeURIComponent(setId)}/dissolve`);
  }

  lockSet(
    setId: DecimalId,
    patch: {
      title?: string | null;
      set_tag?: string | null;
      user_confirmed?: boolean;
      membership_locked?: boolean;
      sequence_locked?: boolean;
    },
  ): Promise<{ set_id: DecimalId; meta: QueryPublicationMeta }> {
    return this.request("POST", `/api/v1/sets/${encodeURIComponent(setId)}/lock`, patch);
  }

  rejectSetMember(
    setId: DecimalId,
    fileId: DecimalId,
  ): Promise<{ set_id: DecimalId; file_id: DecimalId; meta: QueryPublicationMeta }> {
    return this.request("POST", `/api/v1/sets/${encodeURIComponent(setId)}/reject-member`, {
      file_id: fileId,
    });
  }

  reorderSetMembers(
    setId: DecimalId,
    fileIds: DecimalId[],
  ): Promise<{ set_id: DecimalId; meta: QueryPublicationMeta }> {
    return this.request("POST", `/api/v1/sets/${encodeURIComponent(setId)}/reorder`, {
      file_ids: fileIds,
    });
  }

  mergeSets(
    targetSetId: DecimalId,
    sourceSetIds: DecimalId[],
    title?: string,
  ): Promise<{ target_set_id: DecimalId; meta: QueryPublicationMeta }> {
    return this.request("POST", "/api/v1/sets/merge", {
      target_set_id: targetSetId,
      source_set_ids: sourceSetIds,
      title,
    });
  }

  splitSet(
    sourceSetId: DecimalId,
    fileIds: DecimalId[],
    title?: string,
  ): Promise<{ set_id: DecimalId; meta: QueryPublicationMeta }> {
    return this.request("POST", `/api/v1/sets/${encodeURIComponent(sourceSetId)}/split`, {
      file_ids: fileIds,
      title,
    });
  }

  hideFile(fileId: DecimalId): Promise<{ file_id: DecimalId; hidden: boolean }> {
    return this.request("POST", `/api/v1/files/${encodeURIComponent(fileId)}/hide`, {});
  }

  unhideFile(fileId: DecimalId): Promise<{ file_id: DecimalId; hidden: boolean }> {
    return this.request("POST", `/api/v1/files/${encodeURIComponent(fileId)}/unhide`, {});
  }

  blockFile(fileId: DecimalId): Promise<{ file_id: DecimalId }> {
    return this.request("POST", `/api/v1/files/${encodeURIComponent(fileId)}/block`, {});
  }

  listProviders(): Promise<{ providers: ProviderDto[] }> {
    return this.request("GET", "/api/v1/providers");
  }

  /** Gives up all connections and starts the network jobs again, for when they seem stuck. */
  refreshProviders(): Promise<RefreshReply> {
    return this.request("POST", "/api/v1/providers/refresh");
  }

  /** Tries providers that cannot be reached at once, instead of after the next pause. */
  reconnectProviders(): Promise<{ trying: boolean }> {
    return this.request("POST", "/api/v1/providers/reconnect");
  }

  createProvider(payload: ProviderUpsertPayload): Promise<{ provider: ProviderDto; credentials_locked: boolean }> {
    return this.request("POST", "/api/v1/providers", payload);
  }

  updateProvider(endpointId: DecimalId, payload: ProviderUpsertPayload): Promise<{ provider: ProviderDto; credentials_locked: boolean }> {
    return this.request("PUT", `/api/v1/providers/${encodeURIComponent(endpointId)}`, payload);
  }

  deleteProvider(endpointId: DecimalId): Promise<{ status: "deleted" | "disabled_in_use" }> {
    return this.request("DELETE", `/api/v1/providers/${encodeURIComponent(endpointId)}`);
  }

  createGroup(payload: GroupCreatePayload): Promise<{ group: NewsgroupDto; epoch_id: DecimalId }> {
    return this.request("POST", "/api/v1/groups", payload);
  }

  listGroups(): Promise<{ groups: NewsgroupDto[] }> {
    return this.request("GET", "/api/v1/groups");
  }

  /** How completely a group was read from each provider that was crawled for it. */
  groupCoverage(groupId: DecimalId): Promise<{ providers: ProviderCoverageDto[] }> {
    return this.request("GET", `/api/v1/groups/${encodeURIComponent(groupId)}/coverage`);
  }

  syncGroupDirectory(req: { endpoint_id?: DecimalId; wildmat?: string | null; include_descriptions?: boolean }):
    Promise<DirectorySyncResponseDto> {
    return this.request("POST", "/api/v1/groups/directory/sync", req);
  }

  searchGroupDirectory(params: {
    q?: string;
    endpoint_id?: DecimalId;
    followed_only?: boolean;
    crawled_only?: boolean;
    min_articles?: number;
    sort?: "estimated_articles_desc" | "name_asc" | "indexed_files_desc" | "best_match";
    limit?: number;
    offset?: number;
  }): Promise<DirectorySearchPageDto> {
    const search = new URLSearchParams();
    for (const [key, value] of Object.entries(params)) {
      if (value !== undefined) search.set(key, String(value));
    }
    return this.request("GET", "/api/v1/groups/directory" + (search.size ? "?" + search : ""));
  }

  setGroupFollowed(groupId: DecimalId, followed: boolean): Promise<NewsgroupDto> {
    return this.request("PATCH", `/api/v1/groups/${encodeURIComponent(groupId)}`, { followed });
  }

  planGroupRemoval(groupId: DecimalId, signal?: AbortSignal): Promise<GroupRemovalPlanDto> {
    return this.untilDone(() => this.request("POST", `/api/v1/groups/${encodeURIComponent(groupId)}/remove/plan`, undefined, signal), signal);
  }

  removeGroup(groupId: DecimalId, options: { confirmed: boolean; delete_local_copies: boolean; override_protections?: boolean }):
    Promise<GroupRemovalOutcomeDto | HandedOver> {
    return this.request("DELETE", `/api/v1/groups/${encodeURIComponent(groupId)}`, options);
  }

  getFile(fileId: DecimalId): Promise<FileRowDto & { original_subject?: string | null }> {
    return this.request("GET", `/api/v1/files/${encodeURIComponent(fileId)}`);
  }

  mediaUrl(fileId: DecimalId): string {
    return `/api/v1/media/${encodeURIComponent(fileId)}`;
  }

  /** Rejects with the server's reason when the file cannot be read. */
  async checkMedia(fileId: DecimalId): Promise<void> {
    const response = await fetch(this.mediaUrl(fileId), { credentials: "same-origin", headers: { Range: "bytes=0-0" } });
    if (!response.ok) throw await responseError(response);
    await response.body?.cancel();
  }

  async streamThumbnails(items: readonly { file_id: DecimalId; edge: number }[],
    onFrame: (frame: ThumbnailStreamFrame) => void, signal?: AbortSignal): Promise<void> {
    const response = await fetch("/api/v1/media/thumbnails/stream", {
      method: "POST", credentials: "same-origin", cache: "no-store", signal,
      headers: { "Content-Type": "application/json", ...(this.csrfToken && { "X-CSRF-Token": this.csrfToken }) },
      body: JSON.stringify({ items }),
    });
    if (!response.ok) throw await responseError(response);
    if (!response.body) throw new Error("Missing thumbnail stream");
    const reader = response.body.getReader();
    let chunk: Uint8Array = new Uint8Array(), offset = 0;
    async function read(size: number, allowEnd = false) {
      const bytes = new Uint8Array(size);
      for (let at = 0; at < size;) {
        signal?.throwIfAborted();
        if (offset === chunk.length) {
          const result = await reader.read();
          signal?.throwIfAborted();
          if (result.done) {
            if (allowEnd && !at) return null;
            throw new Error("Truncated thumbnail frame");
          }
          chunk = result.value;
          offset = 0;
        }
        const n = Math.min(size - at, chunk.length - offset);
        bytes.set(chunk.subarray(offset, offset + n), at);
        offset += n;
        at += n;
      }
      return bytes;
    }
    const abort = () => { void reader.cancel().catch(() => {}); };
    signal?.addEventListener("abort", abort);
    try {
      const decoder = new TextDecoder("utf-8", { fatal: true });
      const remaining = new Set(items.map(item => item.file_id + ":" + item.edge));
      for (;;) {
        const prefix = await read(4, true);
        if (!prefix) break;
        const length = new DataView(prefix.buffer).getUint32(0);
        if (!length || length > 65536) throw new Error("Invalid thumbnail header length");
        const header = JSON.parse(decoder.decode((await read(length))!));
        if (typeof header?.file_id !== "string" || !Number.isInteger(header.edge) || typeof header.ok !== "boolean"
          || !remaining.delete(header.file_id + ":" + header.edge)
          || !Number.isSafeInteger(header.body_len) || header.body_len < 0 || header.body_len > 16 * 1024 * 1024)
          throw new Error("Invalid thumbnail frame");
        const body = (await read(header.body_len))!;
        signal?.throwIfAborted();
        onFrame({ ...header, body });
      }
    } finally {
      signal?.removeEventListener("abort", abort);
      abort();
      reader.releaseLock();
    }
  }

  thumbnailUrl(fileId: DecimalId, edge: 256 | 512 = 256, includeDuration?: boolean): string {
    return `${this.mediaUrl(fileId)}/thumbnail?edge=${edge}` + (includeDuration === false ? "&include_duration=false" : "");
  }

  /** The caller must revoke `url`. */
  async getVideoStill(fileId: DecimalId, edge: 256 | 512, signal: AbortSignal): Promise<VideoStillData> {
    const response = await fetch(this.thumbnailUrl(fileId, edge), { credentials: "same-origin", signal });
    if (!response.ok) throw new ApiError(response.status, `HTTP ${response.status}`);
    const length = Number(response.headers.get("X-Media-Duration-Ms"));
    return { url: URL.createObjectURL(await response.blob()), durationMs: length > 0 ? length : null };
  }

  /** Only a thumbnail that exists already. It is never made for this. */
  storedThumbnailUrl(fileId: DecimalId, edge: 256 | 512 = 512, includeDuration?: boolean): string {
    return this.thumbnailUrl(fileId, edge, includeDuration) + "&stored=true";
  }

  getThumbnailSettings(): Promise<ThumbnailSettingsDto> {
    return this.request("GET", "/api/v1/settings/thumbnails");
  }

  saveThumbnailSettings(policy: ThumbnailPolicyDto): Promise<ThumbnailSettingsDto> {
    return this.request("POST", "/api/v1/settings/thumbnails", policy);
  }

  getPlaybackPlan(fileId: DecimalId, codecs: readonly string[], directFailed = false, quality: PictureChoice = "auto"): Promise<PlaybackPlanDto> {
    const params = new URLSearchParams({ codecs: codecs.join(","), direct_failed: String(directFailed), quality });
    return this.request("GET", `/api/v1/playback/${encodeURIComponent(fileId)}?${params}`);
  }

  planSeek(fileId: DecimalId, codecs: readonly string[], targetMs: number, quality: PictureChoice = "auto"): Promise<PlaybackSeekDto> {
    const params = new URLSearchParams({ codecs: codecs.join(","), t_ms: String(targetMs), quality });
    return this.request("GET", `/api/v1/playback/${encodeURIComponent(fileId)}/seek?${params}`);
  }

  playbackStreamUrl(fileId: DecimalId, codecs: readonly string[], startMs: number, quality: PictureChoice = "auto"): string {
    const params = new URLSearchParams({ codecs: codecs.join(","), start_ms: String(startMs), quality });
    return `/api/v1/playback/${encodeURIComponent(fileId)}/stream?${params}`;
  }

  /** Without `fetch`, nothing is downloaded to look inside the video. */
  getSubtitles(fileId: DecimalId, fetch = false): Promise<SubtitleListDto> {
    return this.request("GET", `/api/v1/playback/${encodeURIComponent(fileId)}/subtitles?fetch=${fetch}`);
  }

  subtitleUrl(fileId: DecimalId, track: string, startMs: number): string {
    return `/api/v1/playback/${encodeURIComponent(fileId)}/subtitles/${encodeURIComponent(track)}.vtt?start_ms=${startMs}`;
  }

  getPlaybackSettings(): Promise<PlaybackSettingsDto> {
    return this.request("GET", "/api/v1/settings/playback");
  }

  savePlaybackSettings(policy: PlaybackPolicyDto): Promise<PlaybackSettingsDto> {
    return this.request("POST", "/api/v1/settings/playback", policy);
  }

  /** Declares what is on screen, so nearby media can be fetched early. */
  declareViewerScope(scope: { generation: number; current: DecimalId | null; candidates: readonly DecimalId[] }): Promise<{ accepted: number }> {
    return this.request("POST", "/api/v1/prefetch", scope);
  }

  listDownloads(): Promise<{ local_copies: LocalCopyDto[]; partials?: PartialDownloadDto[]; jobs: DurableJobDto[] }> {
    return this.request("GET", "/api/v1/downloads");
  }

  enqueueDownload(fileId: DecimalId, destRelPath?: string, thread?: ThreadDownload): Promise<DownloadReceiptDto> {
    return this.untilDone(() => this.request("POST", "/api/v1/downloads", { file_id: fileId, dest_rel_path: destRelPath, thread }));
  }

  // ---- Files with random names ----

  getContentChecks(): Promise<ContentChecksDto> {
    return this.request("GET", "/api/v1/content-checks");
  }

  saveContentCheckSettings(settings: ContentCheckSettingsDto): Promise<ContentChecksDto> {
    return this.request("PUT", "/api/v1/content-checks/settings", settings);
  }

  /** Looks into these files now. Many of them go on in the background. */
  identifyFiles(fileIds: readonly DecimalId[]): Promise<CheckResultDto | HandedOver> {
    return this.request("POST", "/api/v1/content-checks/files", { file_ids: fileIds });
  }

  /** What a look into this file has brought, or `null` without one. */
  getFileContent(fileId: DecimalId): Promise<{ content: ContentFactsDto | null }> {
    return this.request("GET", `/api/v1/files/${encodeURIComponent(fileId)}/content`);
  }

  // ---- The download queue ----

  getDownloadQueue(): Promise<DownloadQueueDto> {
    return this.request("GET", "/api/v1/downloads/queue");
  }

  /** Without a number of minutes, the queue stays paused until it is resumed. */
  pauseDownloadQueue(minutes?: number): Promise<DownloadQueueDto> {
    return this.request("POST", "/api/v1/downloads/queue/pause", { minutes });
  }

  resumeDownloadQueue(): Promise<DownloadQueueDto> {
    return this.request("POST", "/api/v1/downloads/queue/resume", {});
  }

  setDownloadsAtOnce(downloads: number): Promise<DownloadQueueDto> {
    return this.request("POST", "/api/v1/downloads/queue/at-once", { downloads });
  }

  /** Moves downloads that are open. They keep the order they have among each other. */
  moveDownloads(jobIds: readonly DecimalId[], to: QueuePlace): Promise<{ changed: boolean }> {
    return this.request("POST", "/api/v1/downloads/queue/move", { job_ids: jobIds, to });
  }

  /** Puts a download first, and makes room for it if all places are taken. */
  startDownloadNow(jobId: DecimalId): Promise<{ changed: boolean }> {
    return this.request("POST", "/api/v1/downloads/queue/start", { job_id: jobId });
  }

  /** Returns how many downloads it changed. The others were in a state that the action does not fit. */
  changeDownloads(jobIds: readonly DecimalId[], action: QueueAction): Promise<{ changed: number }> {
    return this.request("POST", "/api/v1/downloads/queue/change", { job_ids: jobIds, action });
  }

  /** Takes ended downloads off the list, all of them or only those named. Files on the disk stay. */
  clearDownloads(states: readonly JobState[], jobIds?: readonly DecimalId[]): Promise<{ cleared: number }> {
    return this.request("POST", "/api/v1/downloads/queue/clear", { states, job_ids: jobIds });
  }

  /** Deletes the files of these downloads from the disk, and takes the downloads off the list. */
  deleteDownloads(what: { job_ids?: readonly DecimalId[]; local_copy_ids?: readonly DecimalId[]; partial_file_ids?: readonly DecimalId[] }): Promise<DownloadDeletionDto | HandedOver> {
    return this.request("POST", "/api/v1/downloads/delete", { ...what, confirmed: true });
  }

  /** Checks whether PAR2 data can complete a file. Fetches a small recovery file if none is cached. */
  getRepairPlan(fileId: DecimalId): Promise<RepairPlanDto> {
    return this.request("GET", `/api/v1/files/${encodeURIComponent(fileId)}/repair-plan`);
  }

  enqueueRepair(fileId: DecimalId): Promise<{ jobs: DurableJobDto[] }> {
    return this.untilDone(() => this.request("POST", "/api/v1/downloads", { file_id: fileId, repair: true }));
  }

  /** Forget saved copies without deleting their files or catalog posts. */
  clearLocalCopies(localCopyIds: readonly DecimalId[]): Promise<{ cleared: number }> {
    return this.request("POST", "/api/v1/downloads/local-copies/clear", { local_copy_ids: localCopyIds });
  }

  /** Takes the interrupted downloads of these files off the list. Their parts stay on the disk. */
  clearPartialDownloads(fileIds: readonly DecimalId[]): Promise<{ cleared: number }> {
    return this.request("POST", "/api/v1/downloads/partials/clear", { file_ids: fileIds });
  }

  enqueueManifestDownload(manifestId: DecimalId, thread?: ThreadDownload): Promise<DownloadReceiptDto | HandedOver> {
    return this.request("POST", "/api/v1/downloads", { manifest_id: manifestId, thread });
  }

  enqueueQueryDownload(body: {
    query: CatalogQuery;
    options?: GroupedListOptions;
    group?: string[];
    thread?: ThreadDownload;
    label?: string;
    expected_catalog_revision?: number;
    expected_policy_generation?: number;
    expected_alias_generation?: number;
  }): Promise<DownloadReceiptDto | HandedOver> {
    return this.request("POST", "/api/v1/downloads", {
      ...body,
      query: { ...body.query, search_phrase: body.query.search_phrase || null },
    });
  }

  getCacheStats(): Promise<CacheStatsDto> {
    return this.request("GET", "/api/v1/cache/stats");
  }

  purgeCache(): Promise<{ stats: CacheStatsDto }> {
    return this.request("POST", "/api/v1/cache/purge", {});
  }

  /** `now_utc` is the server's time, to compare with that of the jobs. `writing_secs` is how long one write has
   *  kept all others waiting. */
  listJobs(): Promise<{ jobs: DurableJobDto[]; now_utc?: number; writing_secs?: number }> {
    return this.request("GET", "/api/v1/jobs");
  }

  listHiddenFiles(): Promise<{ files: FileRowDto[] }> {
    return this.request("GET", "/api/v1/files/hidden");
  }

  /** IDs may be left out for a group that is not followed yet. The provider then says whom to ask. */
  async estimateCrawl(payload: Omit<HeaderCrawlPayload, "group_id" | "epoch_id"> & Partial<HeaderCrawlPayload> & { endpoint_id?: DecimalId },
    { onSearching, signal }: { onSearching?: (share: number) => void; signal?: AbortSignal } = {}): Promise<CrawlEstimateDto> {
    // Finding a date can take a while, so the server reports how far it is and
    // carries on with the next request.
    for (let turn = 0; turn < 30 && !signal?.aborted; turn++) {
      const answer = await this.request<CrawlEstimateDto | { searching: number }>("POST", "/api/v1/crawls/estimate", payload);
      if (!("searching" in answer)) return answer;
      onSearching?.(answer.searching);
    }
    throw new Error("The provider did not answer in time.");
  }

  enqueueJob(req: {
    kind: JobKind;
    payload?: unknown;
    dedupe_key?: string;
    max_attempts?: number;
  }): Promise<DurableJobDto> {
    return this.request("POST", "/api/v1/jobs", req);
  }

  pauseJob(jobId: DecimalId): Promise<{ changed: boolean; job: DurableJobDto }> {
    return this.request("POST", `/api/v1/jobs/${encodeURIComponent(jobId)}/pause`, {});
  }

  resumeJob(jobId: DecimalId): Promise<{ changed: boolean; job: DurableJobDto }> {
    return this.request("POST", `/api/v1/jobs/${encodeURIComponent(jobId)}/resume`, {});
  }

  cancelJob(jobId: DecimalId): Promise<{ changed: boolean; job: DurableJobDto }> {
    return this.request("POST", `/api/v1/jobs/${encodeURIComponent(jobId)}/cancel`, {});
  }

  retryJob(jobId: DecimalId): Promise<{ changed: boolean; job: DurableJobDto }> {
    return this.request("POST", `/api/v1/jobs/${encodeURIComponent(jobId)}/retry`);
  }

  // ---- Phase 5: policies ----

  listPolicies(): Promise<{ rules: PolicyRuleDto[]; exceptions: PolicyExceptionDto[] }> {
    return this.request("GET", "/api/v1/policies");
  }

  deletePolicy(ruleId: number): Promise<{ deleted: boolean }> {
    return this.request("DELETE", `/api/v1/policies/${encodeURIComponent(ruleId)}`);
  }

  /** `label` is what the page calls the category. The list of running work shows it. */
  applyCategoryPolicy(req: CategoryPolicyRequest & { label?: string }): Promise<CategoryPolicyResponse> {
    return this.request("POST", "/api/v1/categories/policy", req);
  }

  planCategoryPolicy(req: CategoryPolicyRequest, signal?: AbortSignal): Promise<CategoryPolicyPlanDto> {
    return this.untilDone(() => this.request("POST", "/api/v1/categories/policy/plan", req, signal), signal);
  }

  undoCategoryPolicy(rule_ids: DecimalId[]): Promise<{ deleted: number; meta: QueryPublicationMeta }> {
    return this.request("POST", "/api/v1/categories/policy/undo", { rule_ids });
  }

  planCategoryDelete(req: CategoryDeleteRequest, signal?: AbortSignal): Promise<CategoryDeletePlanDto> {
    return this.untilDone(() => this.request("POST", "/api/v1/categories/delete/plan", req, signal), signal);
  }

  executeCategoryDelete(req: CategoryDeleteRequest & { confirmed: boolean; label?: string }): Promise<CategoryDeleteOutcomeDto | HandedOver> {
    return this.request("POST", "/api/v1/categories/delete/execute", req);
  }

  createPolicy(rule: PolicyRequest): Promise<{ rule: PolicyRuleDto; meta: QueryPublicationMeta }> {
    return this.request("POST", "/api/v1/policies", { predicate_json: null, enabled: true, ...rule });
  }

  /** Changes a rule and its exceptions in one step. Rejects with 409 when the rule is no longer at `rule_revision`. */
  updatePolicy(ruleId: number, rule: PolicyRequest & { rule_revision: number }): Promise<{ rule: PolicyRuleDto; meta: QueryPublicationMeta }> {
    return this.request("PUT", `/api/v1/policies/${encodeURIComponent(ruleId)}`, rule);
  }

  togglePolicy(ruleId: number, enabled: boolean): Promise<{ rule: PolicyRuleDto; meta: QueryPublicationMeta }> {
    return this.request("POST", `/api/v1/policies/${encodeURIComponent(ruleId)}/toggle`, { enabled });
  }

  getAbout(): Promise<AboutDto> {
    return this.request("GET", "/api/v1/about");
  }

  getDownloadLocation(): Promise<DownloadLocationDto> {
    return this.request("GET", "/api/v1/downloads/location");
  }

  showDownloadsFolder(): Promise<{ opened: boolean }> {
    return this.request("POST", "/api/v1/downloads/location/show");
  }

  /** Opens a downloaded file on the computer that the application runs on, or shows it in its folder. */
  openSavedFile(localCopyId: DecimalId, inFolder = false): Promise<{ opened: boolean }> {
    return this.request("POST", `/api/v1/downloads/${encodeURIComponent(localCopyId)}/open`, { in_folder: inFolder });
  }

  /** Where the browser gets a downloaded file to save it. */
  savedFileUrl(localCopyId: DecimalId): string {
    return `/api/v1/downloads/${encodeURIComponent(localCopyId)}/content`;
  }

  deleteLocalCopy(localCopyId: DecimalId): Promise<{ local_copy_id: DecimalId; deleted: boolean }> {
    return this.request("DELETE", `/api/v1/downloads/${encodeURIComponent(localCopyId)}`);
  }

  purgeFileMetadata(fileId: DecimalId): Promise<{ file_id: DecimalId; meta: QueryPublicationMeta }> {
    return this.request("DELETE", `/api/v1/files/${encodeURIComponent(fileId)}/metadata`);
  }

  // ---- Phase 5: NZB & archives ----

  /**
   * Text goes as JSON. A file goes as it is, with the options in the query. Its name can hold the
   * archive password, so it goes in a header instead: proxies write addresses to their logs.
   */
  private sendNzb<T>(path: string, nzb: NzbDocument, options: Record<string, string | boolean | null> = {}, fileName?: string): Promise<T> {
    if (typeof nzb === "string") return this.request("POST", path, { xml: nzb, ...options, ...(fileName && { file_name: fileName }) });
    const query = new URLSearchParams();
    for (const [key, value] of Object.entries(options)) if (value !== null) query.set(key, String(value));
    return this.request("POST", query.size ? `${path}?${query}` : path, nzb, undefined,
      fileName ? { "Content-Disposition": `attachment; filename*=UTF-8''${encodeURIComponent(fileName)}` } : {});
  }

  previewNzb(nzb: NzbDocument, fileName?: string): Promise<NzbPreviewDto> {
    return this.sendNzb("/api/v1/nzb/preview", nzb, {}, fileName);
  }

  importNzb(
    nzb: NzbDocument,
    groupName?: string,
    fileName?: string,
  ): Promise<{ imported_files: number; imported_articles: number; skipped_duplicates?: number; stored_passwords?: number;
    newsgroup?: NzbNewsgroup | null; meta: QueryPublicationMeta }> {
    return this.sendNzb("/api/v1/nzb/import", nzb, { group_name: groupName || null }, fileName);
  }

  /** The server stops when `signal` aborts. */
  exportNzb(fileIds: DecimalId[], allowIncomplete = false, signal?: AbortSignal): Promise<NzbExportDto> {
    return this.request("POST", "/api/v1/nzb/export", { file_ids: fileIds, ...(allowIncomplete && { allow_incomplete: true }) }, signal);
  }

  previewSupplementalNzb(jobId: DecimalId, nzb: NzbDocument): Promise<SupplementalProposalDto> {
    return this.sendNzb(`/api/v1/jobs/${encodeURIComponent(jobId)}/supplemental-nzb/preview`, nzb);
  }

  supplementalNzb(jobId: DecimalId, nzb: NzbDocument, acceptNameMatch = false): Promise<{
    job_id: DecimalId; added_segments: number; added_alternatives?: number; missing_parts?: number;
  }> {
    return this.sendNzb(`/api/v1/jobs/${encodeURIComponent(jobId)}/supplemental-nzb`, nzb, acceptNameMatch ? { accept_name_match: true } : {});
  }

  listArchiveEntries(fileId: DecimalId): Promise<ArchiveEntriesDto> {
    return this.request("GET", `/api/v1/archives/${encodeURIComponent(fileId)}/entries`);
  }

  inspectArchive(fileId: DecimalId): Promise<ArchiveEntriesDto> {
    return this.request("POST", `/api/v1/archives/${encodeURIComponent(fileId)}/inspect`, {});
  }

  listPasswords(fileId: DecimalId): Promise<FilePasswordsDto> {
    return this.request("GET", `/api/v1/files/${encodeURIComponent(fileId)}/passwords`);
  }

  addPassword(fileId: DecimalId, value: string): Promise<FilePasswordsDto> {
    return this.request("POST", `/api/v1/files/${encodeURIComponent(fileId)}/passwords`, { value });
  }

  removePassword(fileId: DecimalId, passwordId: number): Promise<FilePasswordsDto> {
    return this.request("DELETE", `/api/v1/files/${encodeURIComponent(fileId)}/passwords/${passwordId}`);
  }

  /** Reads the small text files posted with the archive. It downloads them from the provider. */
  searchPasswords(fileId: DecimalId): Promise<FilePasswordsDto> {
    return this.request("POST", `/api/v1/files/${encodeURIComponent(fileId)}/passwords/search`, {});
  }

  // ---- Phase 5: saved searches, bookmarks, virtual scopes ----

  listSavedSearches(): Promise<{ searches: SavedSearchDto[] }> {
    return this.request("GET", "/api/v1/saved-searches");
  }

  createSavedSearch(name: string, ast: QueryAst, presentation: Presentation, threadConfigJson?: string | null, phrase = ""): Promise<{ search: SavedSearchDto }> {
    return this.request("POST", "/api/v1/saved-searches", { name, query_ast: ast, presentation, thread_config_json: threadConfigJson, search_phrase: phrase.trim() || null });
  }

  deleteVirtualScope(scopeId: number): Promise<{ deleted: boolean }> {
    return this.request("DELETE", `/api/v1/virtual-scopes/${encodeURIComponent(scopeId)}`);
  }

  getUiPreferences(): Promise<Record<string, unknown>> {
    return this.request("GET", "/api/v1/settings/ui-preferences");
  }

  saveUiPreferences(prefs: Record<string, unknown>): Promise<Record<string, unknown>> {
    return this.request("POST", "/api/v1/settings/ui-preferences", prefs);
  }

  deleteSavedSearch(searchId: number): Promise<{ deleted: boolean }> {
    return this.request("DELETE", `/api/v1/saved-searches/${encodeURIComponent(searchId)}`);
  }

  listBookmarks(): Promise<{ bookmarks: BookmarkDto[] }> {
    return this.request("GET", "/api/v1/bookmarks");
  }

  createBookmark(bookmark: {
    target_kind: "file" | "set";
    target_id: DecimalId;
    label: string;
    note?: string | null;
  }): Promise<{ bookmark: BookmarkDto }> {
    return this.request("POST", "/api/v1/bookmarks", { ...bookmark, note: bookmark.note ?? null });
  }

  deleteBookmark(bookmarkId: number): Promise<{ deleted: boolean }> {
    return this.request("DELETE", `/api/v1/bookmarks/${encodeURIComponent(bookmarkId)}`);
  }

  listVirtualScopes(): Promise<{ scopes: VirtualScopeDto[] }> {
    return this.request("GET", "/api/v1/virtual-scopes");
  }

  createVirtualScope(name: string, ast: QueryAst, phrase = ""): Promise<{ scope: VirtualScopeDto }> {
    return this.request("POST", "/api/v1/virtual-scopes", { name, query_ast: ast, search_phrase: phrase.trim() || null });
  }

  /** Files that arrived after the count on the page stay new. */
  markVirtualScopeReviewed(scopeId: number, upToRevision: number): Promise<{ scope: VirtualScopeDto }> {
    return this.request("POST", `/api/v1/virtual-scopes/${encodeURIComponent(scopeId)}/mark-reviewed`, { up_to_revision: upToRevision });
  }

  getStorageLocations(): Promise<StorageLocations> {
    return this.request("GET", "/api/v1/storage/locations");
  }

  pickStorageLocation(role: StorageRole): Promise<StoragePick | null> {
    return this.request("POST", "/api/v1/storage/locations/pick", { role });
  }

  setStorageLocation(role: StorageRole, choice?: { token: string; accept_different_volume: boolean; accept_no_permissions: boolean }): Promise<StorageLocations> {
    return this.request("POST", "/api/v1/storage/locations/pending", choice ? { role, ...choice } : { role, action: "reset_default" });
  }

  cancelStorageLocation(role: StorageRole): Promise<StorageLocations> {
    return this.request("DELETE", "/api/v1/storage/locations/pending/" + role);
  }

  // ---- Phase 5: storage & backups ----

  /** With `follow`, it hears of the measurement that goes on, and starts no other. */
  getStorageDiagnostics(follow = false): Promise<StorageDiagnosticsDto> {
    return this.request("GET", "/api/v1/storage/diagnostics" + (follow ? "?follow=true" : ""));
  }

  planPrune(criteria: PruneCriteria, signal?: AbortSignal): Promise<PrunePlanDto> {
    return this.untilDone(() => this.request("POST", "/api/v1/storage/prune/plan", criteria, signal), signal);
  }

  executePrune(criteria: PruneCriteria): Promise<PruneOutcomeDto | HandedOver> {
    return this.request("POST", "/api/v1/storage/prune/execute", { ...criteria, confirmed: true });
  }

  getRetention(): Promise<RetentionResponse> {
    return this.request("GET", "/api/v1/storage/retention");
  }

  planRetention(groupId: DecimalId, keepDays: number): Promise<RetentionPlanDto> {
    return this.request("POST", "/api/v1/storage/retention/plan", { group_id: groupId, keep_days: keepDays });
  }

  /** `null` turns the cleanup of the newsgroup off. */
  setRetention(groupId: DecimalId, keepDays: number | null): Promise<RetentionResponse> {
    return this.request("PUT", "/api/v1/storage/retention", { group_id: groupId, keep_days: keepDays, confirmed: true });
  }

  runMaintenance(): Promise<{ freed_bytes: number; integrity_ok: boolean } | HandedOver> {
    return this.request("POST", "/api/v1/storage/maintenance", {});
  }

  getCompact(): Promise<CompactResponse> {
    return this.request("GET", "/api/v1/storage/compact");
  }

  startCompact(): Promise<CompactResponse> {
    return this.request("POST", "/api/v1/storage/compact", {});
  }

  cancelCompact(): Promise<CompactResponse> {
    return this.request("POST", "/api/v1/storage/compact/cancel", {});
  }

  listBackups(): Promise<BackupsResponse> {
    return this.request("GET", "/api/v1/backups");
  }

  createBackup(tier: BackupTier): Promise<{ receipt: BackupReceiptDto } | HandedOver> {
    return this.request("POST", "/api/v1/backups", { tier });
  }

  saveBackupPolicy(policy: BackupPolicyDto): Promise<BackupsResponse> {
    return this.request("PUT", "/api/v1/backups/policy", policy);
  }

  deleteBackup(receiptId: number): Promise<BackupsResponse> {
    return this.request("DELETE", `/api/v1/backups/${encodeURIComponent(receiptId)}`);
  }

  /** Restores a settings backup from the backups folder. */
  restoreBackup(receiptId: number): Promise<{ restored_rows: number; meta: QueryPublicationMeta }> {
    return this.request("POST", `/api/v1/backups/${encodeURIComponent(receiptId)}/restore`, {});
  }

  restoreTierA(bundleJson: string): Promise<{ restored_rows: number; meta: QueryPublicationMeta }> {
    return this.request("POST", "/api/v1/backups/restore-tier-a", { bundle_json: bundleJson });
  }

  // ---- Phase 5: settings & coordinator ----

  getUsenetQolSettings(): Promise<UsenetQolSettings> {
    return this.request("GET", "/api/v1/settings/usenet-qol");
  }

  updateUsenetQolSettings(settings: UsenetQolSettings): Promise<UsenetQolSettings> {
    return this.request("PUT", "/api/v1/settings/usenet-qol", settings);
  }

  updateQueueAutoClear(queue: "downloads" | "jobs", rule: QueueAutoClearRule): Promise<UsenetQolSettings> {
    return this.request("PUT", `/api/v1/qol/queue-auto-clear/${encodeURIComponent(queue)}`, rule);
  }

  getProfileSettings(): Promise<ProfileSettingsDto> {
    return this.request("GET", "/api/v1/settings/profile");
  }

  updateProfileSettings(update: {
    profile_name: ResourceProfile;
    custom_limits?: EffectiveLimitsDto | null;
  }): Promise<ProfileSettingsDto> {
    return this.request("POST", "/api/v1/settings/profile", {
      profile_name: update.profile_name,
      custom_limits: update.custom_limits ?? null,
    });
  }

  getWorkSchedule(): Promise<WorkScheduleResponse> {
    return this.request("GET", "/api/v1/automation/schedule");
  }

  updateWorkSchedule(settings: { quiet_hours: QuietHoursDto; fixed_connections: boolean }): Promise<WorkScheduleResponse> {
    return this.request("PUT", "/api/v1/automation/schedule", settings);
  }

  updateCrawlRefresh(settings: { headers_per_refresh: number | null; read_older: boolean }): Promise<WorkScheduleResponse> {
    return this.request("PUT", "/api/v1/automation/refresh", settings);
  }

  /** What a newsgroup has instead of the defaults. */
  updateGroupRefresh(groupId: DecimalId, settings: GroupRefreshDto): Promise<WorkScheduleResponse> {
    return this.request("PUT", `/api/v1/automation/groups/${encodeURIComponent(groupId)}`, settings);
  }

  /** Crawls a followed newsgroup now, at each provider that has it. Also ends its stop. */
  startGroup(groupId: DecimalId): Promise<WorkScheduleResponse> {
    return this.request("POST", `/api/v1/automation/groups/${encodeURIComponent(groupId)}/start`, {});
  }

  /** How many newsgroups are crawled side by side. The others wait for their turn. */
  updateGroupsAtOnce(count: number): Promise<WorkScheduleResponse> {
    return this.request("PUT", "/api/v1/automation/groups-at-once", { count });
  }

  /** From first to last. An empty list lets the newsgroups take turns. */
  updateCrawlOrder(groupIds: DecimalId[]): Promise<WorkScheduleResponse> {
    return this.request("PUT", "/api/v1/automation/crawl-order", { group_ids: groupIds });
  }

  /** Pauses until resumed by hand when `minutes` is null. */
  pauseWork(scope: PauseScope, minutes: number | null): Promise<WorkScheduleResponse> {
    return this.request("POST", "/api/v1/automation/pause", { ...scope, minutes });
  }

  resumeWork(scope: PauseScope): Promise<WorkScheduleResponse> {
    return this.request("POST", "/api/v1/automation/resume", scope);
  }

  listAutomationSwitches(): Promise<{ switches: AutomationSwitchDto[] }> {
    return this.request("GET", "/api/v1/automation/switches");
  }

  setAutomationSwitch(
    switchKey: string,
    enabled: boolean,
    reason?: string,
  ): Promise<{ switch: AutomationSwitchDto }> {
    return this.request("POST", `/api/v1/automation/switches/${encodeURIComponent(switchKey)}`, {
      enabled,
      reason: reason ?? null,
    });
  }

  listProviderStats(): Promise<ProviderStatsResponse> {
    return this.request("GET", "/api/v1/providers/stats");
  }

  listDecisionEvidence(limit = 50): Promise<{ events: DecisionEvidenceDto[] }> {
    return this.request("GET", `/api/v1/decision-evidence?limit=${encodeURIComponent(limit)}`);
  }

  // ---- Accounts ----

  getProviderUsage(): Promise<ProviderUsageResponse> {
    return this.request("GET", "/api/v1/provider-usage");
  }

  setProviderAllowance(id: DecimalId, allowance: AllowancePayload): Promise<ProviderUsageResponse> {
    return this.request("PUT", `/api/v1/provider-usage/${encodeURIComponent(id)}`, allowance);
  }

  resetProviderUsage(id: DecimalId): Promise<ProviderUsageResponse> {
    return this.request("POST", `/api/v1/provider-usage/${encodeURIComponent(id)}/reset`, {});
  }

  /** Tries a provider form without saving it. Aborting any test request stops the test. */
  testProviderDraft(draft: ProviderDraftPayload, signal?: AbortSignal): Promise<DraftTestResponse> {
    return this.request("POST", "/api/v1/providers/test", draft, signal);
  }

  testProvider(id: DecimalId, signal?: AbortSignal): Promise<{ report: ConnectionReportDto; group_name: string | null }> {
    return this.request("POST", `/api/v1/providers/${encodeURIComponent(id)}/test`, {}, signal);
  }

  testProviderThroughput(id: DecimalId, limits: ThroughputTestPayload, signal?: AbortSignal): Promise<{ report: ThroughputReportDto }> {
    return this.request("POST", `/api/v1/providers/${encodeURIComponent(id)}/test-throughput`, limits, signal);
  }

  getBandwidth(): Promise<BandwidthResponse> {
    return this.request("GET", "/api/v1/bandwidth");
  }

  setBandwidth(policy: BandwidthPolicyDto): Promise<BandwidthResponse> {
    return this.request("PUT", "/api/v1/bandwidth", policy);
  }

  // ---- Watches ----

  listWatches(): Promise<{ watches: WatchDto[] }> {
    return this.request("GET", "/api/v1/watches");
  }

  createWatch(watch: WatchPayload): Promise<{ watch: WatchDto }> {
    return this.request("POST", "/api/v1/watches", watch);
  }

  updateWatch(id: number, watch: WatchPayload): Promise<{ watch: WatchDto }> {
    return this.request("PUT", `/api/v1/watches/${encodeURIComponent(id)}`, watch);
  }

  setWatchEnabled(id: number, enabled: boolean): Promise<{ watch: WatchDto }> {
    return this.request("POST", `/api/v1/watches/${encodeURIComponent(id)}/enabled`, { enabled });
  }

  deleteWatch(id: number): Promise<{ deleted: boolean }> {
    return this.request("DELETE", `/api/v1/watches/${encodeURIComponent(id)}`);
  }

  listReviewItems(options: { watch_id?: number; include_reviewed?: boolean; before?: number } = {}): Promise<ReviewPageDto> {
    const params = new URLSearchParams();
    for (const [key, value] of Object.entries(options)) if (value !== undefined) params.set(key, String(value));
    return this.request("GET", `/api/v1/review-items?${params}`);
  }

  /** Without `item_ids`, marks every item, or every item of `watch_id`. */
  markReviewItems(request: { watch_id?: number; item_ids?: number[] }): Promise<{ reviewed: number }> {
    return this.request("POST", "/api/v1/review-items/reviewed", request);
  }

  // ---- Duplicate evidence, history, media facts and export ----

  getFileStatuses(ids: DecimalId[], signal?: AbortSignal): Promise<{ files: FileStatusDto[] }> {
    return this.request("POST", "/api/v1/files/status", { file_ids: ids }, signal);
  }

  getDuplicates(id: DecimalId): Promise<DuplicateReportDto> {
    return this.request("GET", `/api/v1/files/${encodeURIComponent(id)}/duplicates`);
  }

  getMediaFacts(id: DecimalId): Promise<{ facts: MediaFactsDto | null }> {
    return this.request("GET", `/api/v1/files/${encodeURIComponent(id)}/media-facts`);
  }

  probeMediaFacts(id: DecimalId): Promise<{ facts: MediaFactsDto | null }> {
    return this.request("POST", `/api/v1/files/${encodeURIComponent(id)}/media-facts`, {});
  }

  exportFilesCsv(ids: DecimalId[]): Promise<string> {
    return this.request("POST", "/api/v1/files/export", { file_ids: ids });
  }

  getDownloadHistory(): Promise<DownloadHistoryDto> {
    return this.request("GET", "/api/v1/download-history");
  }

  setDownloadHistory(enabled: boolean): Promise<DownloadHistoryDto> {
    return this.request("PUT", "/api/v1/download-history", { enabled });
  }

  clearDownloadHistory(): Promise<DownloadHistoryDto> {
    return this.request("DELETE", "/api/v1/download-history");
  }

  // ---- Destination presets and priority ----

  listPresets(): Promise<{ presets: PresetDto[]; tokens: string[] }> {
    return this.request("GET", "/api/v1/destination-presets");
  }

  createPreset(preset: PresetPayload): Promise<{ preset: PresetDto }> {
    return this.request("POST", "/api/v1/destination-presets", preset);
  }

  updatePreset(id: number, preset: PresetPayload): Promise<{ preset: PresetDto }> {
    return this.request("PUT", `/api/v1/destination-presets/${encodeURIComponent(id)}`, preset);
  }

  deletePreset(id: number): Promise<{ deleted: boolean }> {
    return this.request("DELETE", `/api/v1/destination-presets/${encodeURIComponent(id)}`);
  }

  previewPreset(presetId: number, ids: DecimalId[]): Promise<{ items: PlannedDownloadDto[] }> {
    return this.request("POST", "/api/v1/destination-presets/preview", { preset_id: presetId, file_ids: ids });
  }

  downloadWithPreset(presetId: number, items: { file_id: DecimalId; dest_rel_path: string }[]): Promise<DownloadReceiptDto | HandedOver> {
    return this.request("POST", "/api/v1/downloads/preset", { preset_id: presetId, items });
  }

  setJobPriority(id: DecimalId, priority: number): Promise<{ job: DurableJobDto }> {
    return this.request("POST", `/api/v1/jobs/${encodeURIComponent(id)}/priority`, { priority });
  }
}
