import type {
  ActionKind,
  CacheStatsDto,
  ContentType,
  DecimalId,
  DurableJobDto,
  FileRowDto,
  JobKind,
  LocalCopyDto,
  MemberExpr,
  NewsgroupDto,
  ProviderDto,
  QueryAst,
  QueryPublicationMeta,
  QueryResponse,
  SelectionResponse,
  SetMemberDto,
} from "./contracts";

export interface ApiClientConfig {
  csrfToken?: string;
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

export class ApiClient {
  private csrfToken: string;

  constructor(config: ApiClientConfig = {}) {
    this.csrfToken = config.csrfToken ?? "";
  }

  setCsrfToken(token: string): void {
    this.csrfToken = token;
  }

  private async request<T>(method: "GET" | "POST", path: string, body?: unknown): Promise<T> {
    const headers: Record<string, string> = {};
    if (method === "POST") {
      headers["Content-Type"] = "application/json";
      if (this.csrfToken) {
        headers["X-CSRF-Token"] = this.csrfToken;
      }
    }
    const resp = await fetch(path, {
      method,
      headers,
      credentials: "same-origin",
      body: body !== undefined ? JSON.stringify(body) : undefined,
    });
    if (!resp.ok) {
      let msg = `HTTP ${resp.status}`;
      let code: string | undefined;
      try {
        const errBody = (await resp.json()) as { error?: string; message?: string };
        if (errBody.message) {
          msg = errBody.message;
        }
        code = errBody.error;
      } catch {
        // Ignore non-JSON error body
      }
      throw new ApiError(resp.status, msg, code);
    }
    return (await resp.json()) as T;
  }

  bootstrapAuth(nonce: string): Promise<{ csrf_token: string; cookie_name: string }> {
    return this.request("POST", "/api/v1/auth/bootstrap", { nonce });
  }

  login(password: string): Promise<{ csrf_token: string; cookie_name: string }> {
    return this.request("POST", "/api/v1/auth/login", { password });
  }

  queryCatalog(payload: {
    ast: QueryAst;
    search_phrase?: string | null;
    branch?: MemberExpr | null;
    cursor?: string | null;
  }): Promise<QueryResponse> {
    return this.request("POST", "/api/v1/query", {
      ast: payload.ast,
      search_phrase: payload.search_phrase || null,
      branch: payload.branch ?? null,
      cursor: payload.cursor ?? null,
    });
  }

  createSelection(action_kind: ActionKind, file_ids: DecimalId[]): Promise<SelectionResponse> {
    return this.request("POST", "/api/v1/selections", { action_kind, file_ids });
  }

  refreshGrouping(
    content_type: ContentType,
    block_cap = 500,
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
  ): Promise<{ set_id: DecimalId; members: SetMemberDto[] }> {
    return this.request(
      "GET",
      `/api/v1/sets/${encodeURIComponent(setId)}/members?content_type=${encodeURIComponent(contentType)}`,
    );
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

  listGroups(): Promise<{ groups: NewsgroupDto[] }> {
    return this.request("GET", "/api/v1/groups");
  }

  mediaUrl(fileId: DecimalId): string {
    return `/api/v1/media/${encodeURIComponent(fileId)}`;
  }

  thumbnailUrl(fileId: DecimalId, edge = 256): string {
    return `${this.mediaUrl(fileId)}/thumbnail?edge=${edge}`;
  }

  listDownloads(): Promise<{ local_copies: LocalCopyDto[]; jobs: DurableJobDto[] }> {
    return this.request("GET", "/api/v1/downloads");
  }

  enqueueDownload(fileId: DecimalId, destRelPath?: string): Promise<{ jobs: DurableJobDto[] }> {
    return this.request("POST", "/api/v1/downloads", { file_id: fileId, dest_rel_path: destRelPath });
  }

  enqueueManifestDownload(manifestId: DecimalId): Promise<{ jobs: DurableJobDto[] }> {
    return this.request("POST", "/api/v1/downloads", { manifest_id: manifestId });
  }

  getCacheStats(): Promise<CacheStatsDto> {
    return this.request("GET", "/api/v1/cache/stats");
  }

  purgeCache(): Promise<{ stats: CacheStatsDto }> {
    return this.request("POST", "/api/v1/cache/purge", {});
  }

  listJobs(): Promise<{ jobs: DurableJobDto[] }> {
    return this.request("GET", "/api/v1/jobs");
  }

  listHiddenFiles(): Promise<{ files: FileRowDto[] }> {
    return this.request("GET", "/api/v1/files/hidden");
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
}
