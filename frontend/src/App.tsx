import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { ApiClient, ApiError, arrayField, errorText } from "./api";
import { AuthGate } from "./components/AuthGate";
import { ProvidersPanel } from "./components/ProvidersPanel";
import { StorageBackupPanel } from "./components/StorageBackupPanel";
import { PoliciesPanel, ThemeOptions, ThemesSettings, humanizeKey } from "./components/ThemesSettings";
import { ArchiveEntriesTable, NzbArchivesView, SavedScopesView, loadArchiveEntries } from "./components/WorkflowViews";
import {
  type DensityMode,
  DEFAULT_DENSITY,
  DEFAULT_THEME_ID,
  applyThemeToDocument,
  findTheme,
  isDensityMode,
} from "./themes";
import {
  type ActionKind,
  type ArchiveEntryDto,
  type AttributeKey,
  type AutomationSwitchDto,
  type BookmarkDto,
  type CacheStatsDto,
  type ContentType,
  type DecimalId,
  type DurableJobDto,
  type FileRowDto,
  type HierarchyGroup,
  type LocalCopyDto,
  type MemberExpr,
  type NewsgroupDto,
  type NullOrdering,
  type Presentation,
  type Projection,
  type ProviderDto,
  type QueryAst,
  type QueryPublicationMeta,
  type QueryResponse,
  type SelectionResponse,
  type SetMemberDto,
  type SetRowDto,
  type SortDirection,
  branchForBucket,
  buildDefaultQueryAst,
} from "./contracts";

const CONTENT_TYPES: { id: ContentType; label: string }[] = [
  { id: "photos", label: "Photos" },
  { id: "videos", label: "Videos" },
  { id: "archives", label: "Archives" },
  { id: "unidentified", label: "Unidentified" },
];

const PRESENTATIONS: { id: Presentation; label: string }[] = [
  { id: "grid", label: "Grid" },
  { id: "details", label: "Details" },
  { id: "threaded", label: "Threaded" },
  { id: "gallery", label: "Gallery" },
];

type WorkspaceSection = "browse" | "saved" | "nzb" | "policies" | "storage" | "settings";

const WORKSPACE_SECTIONS: { id: WorkspaceSection; label: string }[] = [
  { id: "browse", label: "Browse" },
  { id: "saved", label: "Saved & Scopes" },
  { id: "nzb", label: "NZB & Archives" },
  { id: "policies", label: "Policies" },
  { id: "storage", label: "Storage & Backups" },
  { id: "settings", label: "Settings & Activity" },
];

type SlideshowEnd = "stop" | "next_set" | "loop";

export const SLIDESHOW_INTERVAL_MS = 4000;
const THEME_STORAGE_KEY = "schmoozenet.theme";
const DENSITY_STORAGE_KEY = "schmoozenet.density";

function readStored(key: string): string | null {
  try {
    return window.localStorage.getItem(key);
  } catch {
    return null;
  }
}

function writeStored(key: string, value: string) {
  try {
    window.localStorage.setItem(key, value);
  } catch {
    // Storage may be unavailable (private mode); the theme still applies for this session.
  }
}

export interface AppProps {
  client?: ApiClient;
  autoLoad?: boolean;
}

function isFileRow(item: FileRowDto | SetRowDto): item is FileRowDto {
  return "file_id" in item;
}

function PhotoThumbnail({ client, item }: { client: ApiClient; item: FileRowDto }) {
  const [failed, setFailed] = useState(false);
  if (failed) return <span className="thumbnail-placeholder">Thumbnail unavailable</span>;
  return (
    <img className="photo-thumbnail" loading="lazy" src={client.thumbnailUrl(item.file_id, 256)}
      alt={`Thumbnail of ${item.display_filename ?? item.file_id}`} onError={() => setFailed(true)} />
  );
}

function megabytes(bytes: number) {
  return (bytes / 1_000_000).toLocaleString(undefined, { maximumFractionDigits: 2 });
}

export function App({ client: providedClient, autoLoad = true }: AppProps) {
  const client = useMemo(() => providedClient ?? new ApiClient(), [providedClient]);

  return <Session client={client} autoLoad={autoLoad} />;
}

function authErrorText(err: unknown, fallback: string) {
  if (err instanceof ApiError && err.code === "bootstrap_consumed") {
    return "This single-use bootstrap nonce has already been used. Restart schmooze-app to generate a new nonce in runtime/bootstrap.nonce.";
  }
  return errorText(err, fallback);
}

function Session({ client, autoLoad }: { client: ApiClient; autoLoad: boolean }) {
  const [authState, setAuthState] = useState<"checking" | "authenticated" | "unauthenticated">("checking");
  const [authMode, setAuthMode] = useState<"loopback" | "docker" | null>(null);
  const [authError, setAuthError] = useState<string | null>(null);
  const [authBusy, setAuthBusy] = useState(false);
  const [attempt, setAttempt] = useState(0);

  useEffect(() => {
    const density = readStored(DENSITY_STORAGE_KEY);
    applyThemeToDocument(findTheme(readStored(THEME_STORAGE_KEY) ?? DEFAULT_THEME_ID).id,
      isDensityMode(density) ? density : DEFAULT_DENSITY);
  }, []);

  useEffect(() => {
    let current = true;
    setAuthState("checking");
    setAuthError(null);
    // Defer consumption until the effect survives StrictMode's setup/cleanup replay.
    void Promise.resolve().then(async () => {
      if (!current) return;
      try {
        const fragment = new URLSearchParams(window.location.hash.slice(1));
        if (autoLoad && fragment.has("bootstrap") && typeof client.bootstrapAuth === "function") {
          const nonce = fragment.get("bootstrap")!;
          window.history.replaceState(null, "", window.location.pathname + window.location.search);
          setAuthMode("loopback");
          await client.bootstrapAuth(nonce);
        } else if (autoLoad && typeof client.getAuthStatus === "function") {
          const status = await client.getAuthStatus();
          if (!current) return;
          setAuthMode(status.mode);
          if (!status.authenticated) {
            client.setCsrfToken?.(null);
            setAuthState("unauthenticated");
            return;
          }
          if (status.csrf_token) client.setCsrfToken?.(status.csrf_token);
        }
        if (current) setAuthState("authenticated");
      } catch (err) {
        if (!current) return;
        client.setCsrfToken?.(null);
        setAuthError(authErrorText(err, "Unable to check the session."));
        setAuthState("unauthenticated");
      }
    });
    return () => { current = false; };
  }, [client, autoLoad, attempt]);

  async function authenticate(secret: string) {
    setAuthBusy(true);
    setAuthError(null);
    try {
      const method = authMode === "docker" ? client.login : client.bootstrapAuth;
      if (typeof method !== "function") throw new Error("Authentication is unavailable.");
      await method.call(client, secret);
      setAuthState("authenticated");
    } catch (err) {
      setAuthError(authErrorText(err, "Authentication failed."));
    } finally {
      setAuthBusy(false);
    }
  }

  const expire = useCallback(() => {
    client.setCsrfToken?.(null);
    setAuthError("Session expired or revoked. Sign in again.");
    setAuthState("unauthenticated");
  }, [client]);

  async function signOut() {
    setAuthBusy(true);
    try {
      await client.logout();
      setAuthError(null);
    } catch (err) {
      setAuthError(err instanceof ApiError && err.status === 401
        ? "Session expired or revoked. Sign in again."
        : "Could not confirm sign-out. Retry the session check.");
    } finally {
      setAuthState("unauthenticated");
      setAuthBusy(false);
    }
  }

  if (authState === "checking") return <main className="auth-gate panel"><h1>schmoozeNET</h1><p role="status">Checking session…</p></main>;
  if (authState === "unauthenticated" && !authMode) return <main className="auth-gate panel">
    <h1>schmoozeNET</h1><p role="alert">{authError}</p>
    <button type="button" onClick={() => setAttempt(n => n + 1)}>Retry Session Check</button>
  </main>;
  if (authState === "unauthenticated" && authMode) return <AuthGate mode={authMode} busy={authBusy} errorMessage={authError}
    onLogin={authenticate} onBootstrap={authenticate} onRetryStatus={() => setAttempt(n => n + 1)} />;
  return <Workspace source={client} autoLoad={autoLoad} onExpired={expire}
    signOut={typeof client.logout === "function" ? signOut : undefined} signingOut={authBusy} />;
}

function Workspace({ source, autoLoad, onExpired, signOut, signingOut }: {
  source: ApiClient;
  autoLoad: boolean;
  onExpired: () => void;
  signOut?: () => Promise<void>;
  signingOut: boolean;
}) {
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; };
  }, []);
  // Observe rejected requests from every workspace panel, including injected clients.
  const client = useMemo(() => new Proxy(source, {
    get(target, key) {
      const value = Reflect.get(target, key);
      if (typeof value !== "function") return value;
      return (...args: unknown[]) => {
        const result = value.apply(target, args);
        if (typeof result?.catch !== "function") return result;
        return result.catch((err: unknown) => {
          if (mounted.current && err instanceof ApiError && err.status === 401) onExpired();
          throw err;
        });
      };
    },
  }), [source, onExpired]);

  const [ast, setAst] = useState<QueryAst>(() => buildDefaultQueryAst("photos"));
  const [presentation, setPresentation] = useState<Presentation>("grid");
  const [searchDraft, setSearchDraft] = useState("");
  const [searchPhrase, setSearchPhrase] = useState("");
  const [filterField, setFilterField] = useState<AttributeKey>("filename");
  const [filterText, setFilterText] = useState("");
  const [branch, setBranch] = useState<MemberExpr | null>(null);
  const [cursorHistory, setCursorHistory] = useState<(string | null)[]>([null]);
  const [cursorIndex, setCursorIndex] = useState(0);

  const [items, setItems] = useState<(FileRowDto | SetRowDto)[]>([]);
  const [hierarchy, setHierarchy] = useState<HierarchyGroup[]>([]);
  const [totalDistinct, setTotalDistinct] = useState(0);
  const [nextCursor, setNextCursor] = useState<string | null>(null);
  const [meta, setMeta] = useState<QueryPublicationMeta | null>(null);

  const [selectedIds, setSelectedIds] = useState<DecimalId[]>([]);
  const [actionKind, setActionKind] = useState<ActionKind>("download_matching");
  const [lastManifest, setLastManifest] = useState<SelectionResponse | null>(null);

  const [inspectedSetId, setInspectedSetId] = useState<DecimalId | null>(null);
  const [setMembers, setSetMembers] = useState<SetMemberDto[]>([]);
  const [splitIds, setSplitIds] = useState<DecimalId[]>([]);
  const [splitTitle, setSplitTitle] = useState("");

  const [groups, setGroups] = useState<NewsgroupDto[]>([]);
  const [providers, setProviders] = useState<ProviderDto[]>([]);
  const [jobs, setJobs] = useState<DurableJobDto[]>([]);
  const [hiddenFiles, setHiddenFiles] = useState<FileRowDto[]>([]);
  const [statusMessage, setStatusMessage] = useState("Ready");
  const [errorMessage, setErrorMessage] = useState<string | null>(null);

  const [previewFile, setPreviewFile] = useState<FileRowDto | null>(null);
  const dialogRef = useRef<HTMLDialogElement>(null);
  const [localCopies, setLocalCopies] = useState<LocalCopyDto[]>([]);
  const [downloadJobs, setDownloadJobs] = useState<DurableJobDto[]>([]);
  const [cacheStats, setCacheStats] = useState<CacheStatsDto | null>(null);
  const skipNextAutoQuery = useRef(false);

  const [section, setSection] = useState<WorkspaceSection>("browse");
  const [switches, setSwitches] = useState<AutomationSwitchDto[]>([]);
  const [themeId, setThemeId] = useState(() => findTheme(readStored(THEME_STORAGE_KEY) ?? DEFAULT_THEME_ID).id);
  const [density, setDensity] = useState<DensityMode>(() => {
    const stored = readStored(DENSITY_STORAGE_KEY);
    return isDensityMode(stored) ? stored : DEFAULT_DENSITY;
  });
  const [previewList, setPreviewList] = useState<FileRowDto[]>([]);
  const [slideshowOn, setSlideshowOn] = useState(false);
  const [slideshowEnd, setSlideshowEnd] = useState<SlideshowEnd>("stop");
  const [archiveEntries, setArchiveEntries] = useState<ArchiveEntryDto[] | null>(null);
  const [armedAction, setArmedAction] = useState<string | null>(null);
  const stepPreviewRef = useRef<(delta: 1 | -1, fromUser: boolean) => void>(() => {});

  const offlineMode = switches.find((s) => s.switch_key === "offline_mode")?.enabled ?? false;
  const pauseAll = switches.find((s) => s.switch_key === "pause_all")?.enabled ?? false;

  useEffect(() => {
    applyThemeToDocument(themeId, density);
    writeStored(THEME_STORAGE_KEY, themeId);
    writeStored(DENSITY_STORAGE_KEY, density);
  }, [themeId, density]);

  const closePreview = useCallback(() => {
    setPreviewFile(null);
    setSlideshowOn(false);
    setArmedAction(null);
  }, []);

  const previewOpen = previewFile !== null;
  const previewFileId = previewFile?.file_id ?? null;

  useLayoutEffect(() => {
    if (!previewOpen) return;
    const dialog = dialogRef.current!;
    dialog.showModal();
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        closePreview();
        return;
      }
      if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
      // Leave arrow keys to form controls and media seeking.
      const target = event.target;
      if (target instanceof HTMLElement && target.closest("input, select, textarea, video, audio")) return;
      event.preventDefault();
      stepPreviewRef.current(event.key === "ArrowRight" ? 1 : -1, true);
    };
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("keydown", onKeyDown);
      dialog.close();
    };
  }, [previewOpen, closePreview]);

  useEffect(() => {
    setArchiveEntries(null);
  }, [previewFileId]);

  useEffect(() => {
    if (!slideshowOn || !previewOpen) return;
    const id = setInterval(() => stepPreviewRef.current(1, false), SLIDESHOW_INTERVAL_MS);
    return () => clearInterval(id);
  }, [slideshowOn, previewOpen]);

  const currentCursor = cursorHistory[cursorIndex] ?? null;

  const runQuery = useCallback(
    async (
      targetAst: QueryAst,
      targetPhrase: string,
      targetBranch: MemberExpr | null,
      targetCursor: string | null,
    ) => {
      const applyResponse = (res: QueryResponse, customStatus?: string) => {
        setItems(res.items);
        setHierarchy(res.hierarchy ?? []);
        setTotalDistinct(res.total_distinct);
        setNextCursor(res.next_cursor);
        setMeta(res.meta);
        setStatusMessage(
          customStatus ??
            `Loaded ${res.items.length} of ${res.total_distinct} results (rev ${res.meta.catalog_revision})`,
        );
      };

      try {
        setErrorMessage(null);
        const res = await client.queryCatalog({
          ast: targetAst,
          search_phrase: targetPhrase || null,
          branch: targetBranch,
          cursor: targetCursor,
        });
        applyResponse(res);
      } catch (err) {
        if (err instanceof ApiError && err.status === 409 && targetCursor !== null) {
          skipNextAutoQuery.current = true;
          setCursorHistory([null]);
          setCursorIndex(0);
          try {
            const fresh = await client.queryCatalog({
              ast: targetAst,
              search_phrase: targetPhrase || null,
              branch: targetBranch,
              cursor: null,
            });
            applyResponse(
              fresh,
              `Catalog updated; reloaded page 1 (${fresh.total_distinct} results, rev ${fresh.meta.catalog_revision})`,
            );
            return;
          } catch (retryErr) {
            setErrorMessage(retryErr instanceof Error ? retryErr.message : "Query failed");
            return;
          }
        }
        setErrorMessage(err instanceof Error ? err.message : "Query failed");
      }
    },
    [client],
  );

  const loadAuxData = useCallback(async () => {
    const [gRes, pRes, jRes, hRes, downloads, stats, switchRes] = await Promise.allSettled([
      client.listGroups(),
      client.listProviders(),
      client.listJobs(),
      client.listHiddenFiles(),
      client.listDownloads(),
      client.getCacheStats(),
      // Phase 5 getters are optional: older servers and test doubles may not provide them.
      Promise.resolve().then(() => client.listAutomationSwitches()),
    ]);
    if (switchRes.status === "fulfilled") {
      setSwitches(
        arrayField<AutomationSwitchDto>(switchRes.value, "switches").filter(
          (s) => typeof s?.switch_key === "string" && typeof s.enabled === "boolean",
        ),
      );
    }
    if (gRes.status === "fulfilled") setGroups(gRes.value.groups);
    if (pRes.status === "fulfilled") setProviders(pRes.value.providers);
    if (jRes.status === "fulfilled") setJobs(jRes.value.jobs);
    if (hRes.status === "fulfilled") setHiddenFiles(hRes.value.files ?? []);
    if (downloads.status === "fulfilled") {
      setLocalCopies(downloads.value.local_copies);
      setDownloadJobs(downloads.value.jobs);
    }
    if (stats.status === "fulfilled") setCacheStats(stats.value);
  }, [client]);

  const queueDownload = async (id: DecimalId, source: "file" | "manifest") => {
    try {
      setErrorMessage(null);
      const result = await (source === "file" ? client.enqueueDownload(id) : client.enqueueManifestDownload(id));
      setStatusMessage(`Queued ${result.jobs.length} download job(s)`);
      await loadAuxData();
    } catch (err) {
      setErrorMessage(err instanceof Error ? err.message : "Download failed");
    }
  };

  const handlePurge = async () => {
    try {
      setErrorMessage(null);
      const result = await client.purgeCache();
      setCacheStats(result.stats);
      setStatusMessage("Cache purged");
    } catch (err) {
      setErrorMessage(err instanceof Error ? err.message : "Cache purge failed");
    }
  };

  const handleFilePolicy = async (
    action: "hide" | "unhide" | "block",
    fileId: DecimalId,
  ) => {
    try {
      setErrorMessage(null);
      if (action === "hide") {
        await client.hideFile(fileId);
        setStatusMessage(`Hidden file ${fileId}`);
      } else if (action === "unhide") {
        await client.unhideFile(fileId);
        setStatusMessage(`Restored file ${fileId}`);
      } else {
        await client.blockFile(fileId);
        setStatusMessage(`Blocked file ${fileId}`);
      }
      await Promise.all([
        runQuery(ast, searchPhrase, branch, currentCursor),
        loadAuxData(),
      ]);
    } catch (err) {
      setErrorMessage(err instanceof Error ? err.message : `File ${action} failed`);
    }
  };

  const refreshCatalog = () => {
    void Promise.all([runQuery(ast, searchPhrase, branch, currentCursor), loadAuxData()]);
  };

  const handleProtect = async (file: FileRowDto) => {
    try {
      setErrorMessage(null);
      await client.createPolicy({ axis: "protect", target_kind: "logical_file", target_id: file.file_id });
      setStatusMessage(`Protected file ${file.display_filename ?? file.file_id}`);
    } catch (err) {
      setErrorMessage(errorText(err, "Protect failed"));
    }
  };

  const handleBookmark = async (targetKind: "file" | "set", targetId: DecimalId, label: string) => {
    try {
      setErrorMessage(null);
      await client.createBookmark({ target_kind: targetKind, target_id: targetId, label });
      setStatusMessage(`Bookmarked ${targetKind} ${label}`);
    } catch (err) {
      setErrorMessage(errorText(err, "Bookmark failed"));
    }
  };

  const handleDeleteLocalCopy = async (localCopyId: DecimalId) => {
    try {
      setErrorMessage(null);
      await client.deleteLocalCopy(localCopyId);
      setStatusMessage(`Deleted local copy ${localCopyId}`);
      await loadAuxData();
    } catch (err) {
      setErrorMessage(errorText(err, "Delete local copy failed"));
    }
  };

  const handlePurgeMetadata = async (fileId: DecimalId) => {
    try {
      setErrorMessage(null);
      await client.purgeFileMetadata(fileId);
      if (previewFile?.file_id === fileId) closePreview();
      await Promise.all([runQuery(ast, searchPhrase, branch, currentCursor), loadAuxData()]);
      setStatusMessage(`Purged metadata for file ${fileId}`);
    } catch (err) {
      setErrorMessage(errorText(err, "Purge metadata failed"));
    }
  };

  const handleToggleSwitch = async (switchKey: string, enabled: boolean, reason = "settings_panel") => {
    try {
      setErrorMessage(null);
      const res = await client.setAutomationSwitch(switchKey, enabled, reason);
      const confirmed = typeof res?.switch?.enabled === "boolean" ? res.switch.enabled : enabled;
      const updated: AutomationSwitchDto = {
        switch_key: switchKey,
        enabled: confirmed,
        updated_at_utc: res?.switch?.updated_at_utc ?? Math.floor(Date.now() / 1000),
      };
      setSwitches((prev) =>
        prev.some((s) => s.switch_key === switchKey)
          ? prev.map((s) => (s.switch_key === switchKey ? updated : s))
          : [...prev, updated],
      );
      setStatusMessage(`${humanizeKey(switchKey)} ${confirmed ? "on" : "off"}`);
    } catch (err) {
      setErrorMessage(errorText(err, "Automation switch update failed"));
    }
  };

  const openPreview = (file: FileRowDto, list?: FileRowDto[]) => {
    const inSet = inspectedSetId !== null && setMembers.some((m) => m.file_id === file.file_id);
    const fileRows = items.filter(isFileRow);
    setPreviewList(list ?? (inSet ? setMembers : fileRows.some((f) => f.file_id === file.file_id) ? fileRows : [file]));
    setArmedAction(null);
    setPreviewFile(file);
  };

  const handleInspectArchive = async (fileId: DecimalId) => {
    try {
      setErrorMessage(null);
      const entries = await loadArchiveEntries(client, fileId);
      setArchiveEntries(entries);
      setStatusMessage(`Archive ${fileId}: ${entries.length} member(s)`);
    } catch (err) {
      setErrorMessage(errorText(err, "Archive inspection failed"));
    }
  };

  const advanceToNextSet = async (): Promise<boolean> => {
    if (inspectedSetId === null) return false;
    const setRows = items.filter((i): i is SetRowDto => !isFileRow(i));
    const idx = setRows.findIndex((s) => s.set_id === inspectedSetId);
    const next = idx >= 0 ? setRows[idx + 1] : undefined;
    if (!next) return false;
    try {
      const res = await client.listSetMembers(next.set_id, ast.content_type);
      const members = res.members ?? [];
      if (members.length === 0) return false;
      setInspectedSetId(next.set_id);
      setSetMembers(members);
      setSplitIds([]);
      setPreviewList(members);
      setPreviewFile(members[0]);
      setStatusMessage(`Slideshow advanced to set ${next.set_id}`);
      return true;
    } catch (err) {
      setErrorMessage(errorText(err, "Failed to load next set"));
      return false;
    }
  };

  const previewSequence = previewFile ? (previewList.length > 0 ? previewList : [previewFile]) : [];
  const previewIndex = previewFile ? previewSequence.findIndex((f) => f.file_id === previewFile.file_id) : -1;

  stepPreviewRef.current = (delta, fromUser) => {
    if (!previewFile) return;
    if (fromUser) setSlideshowOn(false);
    setArmedAction(null);
    const nextIdx = previewIndex + delta;
    if (nextIdx >= 0 && nextIdx < previewSequence.length) {
      setPreviewFile(previewSequence[nextIdx]);
    } else if (slideshowEnd === "loop") {
      setPreviewFile(previewSequence[(nextIdx + previewSequence.length) % previewSequence.length]);
    } else if (delta > 0 && slideshowEnd === "next_set") {
      void advanceToNextSet().then((advanced) => {
        if (!advanced) setSlideshowOn(false);
      });
    } else {
      setSlideshowOn(false);
    }
  };

  const openQuery = (nextAst: QueryAst, nextPresentation: Presentation) => {
    setBranch(null);
    setSearchDraft("");
    setSearchPhrase("");
    setPresentation(nextPresentation);
    resetPaginationAndUpdateAst(() => ({
      ...buildDefaultQueryAst(nextAst.content_type),
      ...nextAst,
      evaluated_at_utc_secs: Math.floor(Date.now() / 1000),
    }));
    setSection("browse");
  };

  const jumpToBookmark = (bookmark: BookmarkDto) => {
    setSection("browse");
    if (bookmark.target_kind === "set") {
      setBranch(null);
      resetPaginationAndUpdateAst((prev) => ({
        ...prev,
        projection: "files",
        scope: { scope: "set", value: bookmark.target_id },
      }));
      return;
    }
    const known = items.find((i): i is FileRowDto => isFileRow(i) && i.file_id === bookmark.target_id);
    openPreview(known ?? {
      file_id: bookmark.target_id,
      content_type: "unidentified",
      display_filename: bookmark.label,
      extension: null,
      normalized_sender: null,
      normalized_subject: null,
      post_date_utc: null,
      known_bytes: null,
      completeness: "unknown",
      availability: "unknown",
    });
  };

  /** Two-step destructive button: first click arms, second click confirms. */
  const confirmButton = (key: string, label: string, action: () => Promise<void>) =>
    armedAction === key ? (
      <span className="row-inline confirm-inline">
        <button type="button" className="danger-btn" onClick={() => {
          setArmedAction(null);
          void action();
        }}>
          Confirm {label}
        </button>
        <button type="button" aria-label={`Cancel ${label}`} onClick={() => setArmedAction(null)}>Cancel</button>
      </span>
    ) : (
      <button type="button" className="danger-btn" onClick={() => setArmedAction(key)}>{label}</button>
    );

  useEffect(() => {
    if (!autoLoad) return;
    if (skipNextAutoQuery.current) {
      skipNextAutoQuery.current = false;
      if (currentCursor === null) return;
    }
    void runQuery(ast, searchPhrase, branch, currentCursor);
  }, [autoLoad, ast, searchPhrase, branch, currentCursor, runQuery]);

  useEffect(() => {
    if (!autoLoad) return;
    void loadAuxData();
  }, [autoLoad, loadAuxData]);

  const resetPaginationAndUpdateAst = (updater: (prev: QueryAst) => QueryAst) => {
    setCursorHistory([null]);
    setCursorIndex(0);
    setSelectedIds([]);
    setAst((prev) => updater(prev));
  };

  const handleApplyFilters = () => {
    setSearchPhrase(searchDraft);
    const trimmed = filterText.trim();
    const selector: MemberExpr | null = trimmed
      ? { node: "leaf", value: { op: "contains", field: filterField, value: trimmed } }
      : null;
    resetPaginationAndUpdateAst((prev) => ({
      ...prev,
      member_selector: selector,
    }));
  };

  const toggleSelected = (id: DecimalId) => {
    setSelectedIds((prev) =>
      prev.includes(id) ? prev.filter((item) => item !== id) : [...prev, id],
    );
  };

  const handleCreateSelection = async () => {
    if (selectedIds.length === 0) return;
    try {
      const res = await client.createSelection(actionKind, selectedIds);
      setLastManifest(res);
      setStatusMessage(
        `Frozen manifest ${res.manifest_id} (${res.digest_hex.slice(0, 12)}...)`,
      );
    } catch (err) {
      setErrorMessage(err instanceof Error ? err.message : "Selection failed");
    }
  };

  const inspectSet = async (setId: DecimalId) => {
    try {
      const res = await client.listSetMembers(setId, ast.content_type);
      setInspectedSetId(setId);
      setSetMembers(res.members ?? []);
      setSplitIds([]);
      setStatusMessage(`Inspecting set ${setId} (${(res.members ?? []).length} eligible members)`);
    } catch (err) {
      setErrorMessage(err instanceof Error ? err.message : "Failed to load set members");
    }
  };

  const moveMember = (index: number, delta: -1 | 1) => {
    const nextIdx = index + delta;
    if (nextIdx < 0 || nextIdx >= setMembers.length) return;
    setSetMembers((prev) => {
      const copy = [...prev];
      const [moved] = copy.splice(index, 1);
      copy.splice(nextIdx, 0, moved);
      return copy;
    });
  };

  const handleSaveReorder = async () => {
    if (!inspectedSetId) return;
    try {
      await client.reorderSetMembers(
        inspectedSetId,
        setMembers.map((m) => m.file_id),
      );
      await inspectSet(inspectedSetId);
      await runQuery(ast, searchPhrase, branch, currentCursor);
    } catch (err) {
      setErrorMessage(err instanceof Error ? err.message : "Reorder failed");
    }
  };

  const handleRejectMember = async (fileId: DecimalId) => {
    if (!inspectedSetId) return;
    try {
      await client.rejectSetMember(inspectedSetId, fileId);
      await inspectSet(inspectedSetId);
      await runQuery(ast, searchPhrase, branch, currentCursor);
    } catch (err) {
      setErrorMessage(err instanceof Error ? err.message : "Reject member failed");
    }
  };

  const handleLockSet = async (membershipLocked: boolean, sequenceLocked: boolean) => {
    if (!inspectedSetId) return;
    try {
      await client.lockSet(inspectedSetId, {
        user_confirmed: true,
        membership_locked: membershipLocked,
        sequence_locked: sequenceLocked,
      });
      setStatusMessage(`Updated locks on set ${inspectedSetId}`);
    } catch (err) {
      setErrorMessage(err instanceof Error ? err.message : "Lock update failed");
    }
  };

  const handleSplitSet = async () => {
    if (!inspectedSetId || splitIds.length === 0) return;
    try {
      const res = await client.splitSet(
        inspectedSetId,
        splitIds,
        splitTitle.trim() || undefined,
      );
      setStatusMessage(`Split ${splitIds.length} member(s) into set ${res.set_id}`);
      await inspectSet(res.set_id);
      await runQuery(ast, searchPhrase, branch, currentCursor);
    } catch (err) {
      setErrorMessage(err instanceof Error ? err.message : "Split set failed");
    }
  };

  const handleMergeSelectedSets = async () => {
    if (ast.projection !== "sets" || selectedIds.length < 2) return;
    const [target, ...sources] = selectedIds;
    try {
      await client.mergeSets(target, sources);
      setSelectedIds([target]);
      await inspectSet(target);
      await runQuery(ast, searchPhrase, branch, currentCursor);
    } catch (err) {
      setErrorMessage(err instanceof Error ? err.message : "Merge sets failed");
    }
  };

  const handleRefreshGrouping = async (enqueueAsync: boolean) => {
    try {
      if (enqueueAsync) {
        const job = await client.enqueueJob({
          kind: "grouping_refresh",
          payload: { content_type: ast.content_type, block_cap: 500 },
        });
        setStatusMessage(`Enqueued grouping job ${job.job_id}`);
      } else {
        const sum = await client.refreshGrouping(ast.content_type, 500);
        setStatusMessage(
          `Grouped: +${sum.sets_created} / ~${sum.sets_updated} / -${sum.sets_removed}`,
        );
        await runQuery(ast, searchPhrase, branch, currentCursor);
      }
      await loadAuxData();
    } catch (err) {
      setErrorMessage(err instanceof Error ? err.message : "Grouping action failed");
    }
  };

  const fileActions = (file: FileRowDto, inDialog = false) => (
    <>
      {inDialog ? (
        <button type="button" className="primary-btn" onClick={() => void queueDownload(file.file_id, "file")}>
          Download current media
        </button>
      ) : (
        <>
          <button type="button" onClick={() => openPreview(file)}>Preview</button>
          <button type="button" onClick={() => void queueDownload(file.file_id, "file")}>Download</button>
        </>
      )}
      {(["hide", "block"] as const).map((action) => (
        <button key={action} type="button" className={action === "block" ? "danger-btn" : undefined}
          onClick={() => {
            if (inDialog) closePreview();
            void handleFilePolicy(action, file.file_id);
          }}>
          {action === "hide" ? "Hide" : "Block"}
        </button>
      ))}
      <button type="button" onClick={() => void handleProtect(file)}>Protect</button>
      <button type="button" onClick={() => void handleBookmark("file", file.file_id, file.display_filename ?? file.file_id)}>
        Bookmark
      </button>
      {inDialog && confirmButton(`purge:${file.file_id}`, "Purge Metadata", () => handlePurgeMetadata(file.file_id))}
    </>
  );

  const primarySort = ast.sort_keys[0] ?? {
    field: "post_date_utc" as AttributeKey,
    direction: "desc" as SortDirection,
    null_ordering: "unknown_last" as NullOrdering,
  };

  return (
    <div className="app-shell">
      <a className="skip-link" href="#main-results">
        Skip to results
      </a>

      <header className="top-bar">
        <div className="row-inline">
          <h1>schmoozeNET</h1>
          <div className="tablist" role="tablist" aria-label="Content type">
            {CONTENT_TYPES.map((ct, idx) => (
              <button
                key={ct.id}
                id={`tab-${ct.id}`}
                type="button"
                role="tab"
                aria-selected={ast.content_type === ct.id}
                aria-controls="main-results"
                tabIndex={ast.content_type === ct.id ? 0 : -1}
                onKeyDown={(e) => {
                  const count = CONTENT_TYPES.length;
                  let nextIdx: number;
                  switch (e.key) {
                    case "Home":
                      nextIdx = 0;
                      break;
                    case "End":
                      nextIdx = count - 1;
                      break;
                    case "ArrowRight":
                      nextIdx = (idx + 1) % count;
                      break;
                    case "ArrowLeft":
                      nextIdx = (idx - 1 + count) % count;
                      break;
                    default:
                      return;
                  }
                  e.preventDefault();
                  const nextCt = CONTENT_TYPES[nextIdx].id;
                  setBranch(null);
                  resetPaginationAndUpdateAst((prev) => ({
                    ...prev,
                    content_type: nextCt,
                  }));
                  document.getElementById(`tab-${nextCt}`)?.focus();
                }}
                onClick={() => {
                  setBranch(null);
                  resetPaginationAndUpdateAst((prev) => ({
                    ...prev,
                    content_type: ct.id,
                  }));
                }}
              >
                {ct.label}
              </button>
            ))}
          </div>
        </div>

        <div className="row-inline">
          <div role="group" aria-label="Projection" className="row-inline">
            <button
              type="button"
              aria-pressed={ast.projection === "files"}
              onClick={() =>
                resetPaginationAndUpdateAst((prev) => ({ ...prev, projection: "files" }))
              }
            >
              Files
            </button>
            <button
              type="button"
              aria-pressed={ast.projection === "sets"}
              onClick={() => {
                setBranch(null);
                resetPaginationAndUpdateAst((prev) => ({ ...prev, projection: "sets" }));
              }}
            >
              Sets
            </button>
          </div>

          <div role="group" aria-label="Presentation" className="row-inline">
            {PRESENTATIONS.map((p) => (
              <button
                key={p.id}
                type="button"
                aria-pressed={presentation === p.id}
                onClick={() => setPresentation(p.id)}
              >
                {p.label}
              </button>
            ))}
          </div>
        </div>

        <div className="row-inline global-controls">
          {signOut && <button type="button" disabled={signingOut} onClick={signOut}>Sign Out</button>}
          <button type="button" aria-pressed={offlineMode}
            onClick={() => void handleToggleSwitch("offline_mode", !offlineMode, "header_toggle")}>
            Offline Mode
          </button>
          <button type="button" aria-pressed={pauseAll}
            onClick={() => void handleToggleSwitch("pause_all", !pauseAll, "header_toggle")}>
            Pause All
          </button>
          <select aria-label="Theme" value={themeId} onChange={(e) => setThemeId(findTheme(e.target.value).id)}>
            <ThemeOptions />
          </select>
        </div>
      </header>

      <nav className="workspace-nav" aria-label="Workspace sections">
        {WORKSPACE_SECTIONS.map((s) => (
          <button key={s.id} type="button" aria-current={section === s.id ? "page" : undefined}
            onClick={() => setSection(s.id)}>
            {s.label}
          </button>
        ))}
      </nav>

      <div className="browse-view" hidden={section !== "browse"}>
      <nav className="controls-bar" aria-label="Query filters and controls">
        <label>
          Scope{" "}
          <select
            aria-label="Query scope"
            value={ast.scope.scope}
            onChange={(e) => {
              const mode = e.target.value;
              resetPaginationAndUpdateAst((prev) => {
                if (mode === "group" && groups[0]) {
                  return { ...prev, scope: { scope: "group", value: groups[0].group_id } };
                }
                if (mode === "virtual_groups" && groups.length > 0) {
                  return {
                    ...prev,
                    scope: {
                      scope: "virtual_groups",
                      value: groups.map((g) => g.group_id),
                    },
                  };
                }
                return { ...prev, scope: { scope: "followed_groups" } };
              });
            }}
          >
            <option value="followed_groups">Followed Groups</option>
            <option value="group">Single Group</option>
            <option value="virtual_groups">All Listed Virtual Groups</option>
          </select>
        </label>

        {ast.scope.scope === "group" && groups.length > 0 && (
          <label>
            Group{" "}
            <select
              aria-label="Select group"
              value={ast.scope.value}
              onChange={(e) => {
                const gid = e.target.value;
                resetPaginationAndUpdateAst((prev) => ({
                  ...prev,
                  scope: { scope: "group", value: gid },
                }));
              }}
            >
              {groups.map((g) => (
                <option key={g.group_id} value={g.group_id}>
                  {g.group_name}
                </option>
              ))}
            </select>
          </label>
        )}

        <label>
          Search{" "}
          <input
            aria-label="Search phrase"
            type="search"
            value={searchDraft}
            onChange={(e) => setSearchDraft(e.target.value)}
            placeholder="Literal FTS5 phrase..."
          />
        </label>

        <label>
          Filter Field{" "}
          <select
            aria-label="Filter attribute"
            value={filterField}
            onChange={(e) => setFilterField(e.target.value as AttributeKey)}
          >
            <option value="filename">Filename</option>
            <option value="sender">Sender</option>
            <option value="extension">Extension</option>
            <option value="subject">Subject</option>
          </select>
        </label>

        <input
          aria-label="Filter contains value"
          type="text"
          value={filterText}
          onChange={(e) => setFilterText(e.target.value)}
          placeholder="Contains..."
        />

        <button type="button" className="primary-btn" onClick={handleApplyFilters}>
          Apply Filters
        </button>

        <label className="row-inline">
          <input
            type="checkbox"
            checked={ast.hide_known_incomplete}
            onChange={(e) =>
              resetPaginationAndUpdateAst((prev) => ({
                ...prev,
                hide_known_incomplete: e.target.checked,
              }))
            }
          />
          Hide Incomplete
        </label>

        <label>
          Sort{" "}
          <select
            aria-label="Sort field"
            value={primarySort.field}
            onChange={(e) => {
              const field = e.target.value as AttributeKey;
              resetPaginationAndUpdateAst((prev) => ({
                ...prev,
                sort_keys: [{ ...primarySort, field }],
              }));
            }}
          >
            <option value="post_date_utc">Date</option>
            <option value="filename">Filename</option>
            <option value="size_bytes">Size</option>
            <option value="sender">Sender</option>
          </select>
        </label>

        <button
          type="button"
          onClick={() =>
            resetPaginationAndUpdateAst((prev) => ({
              ...prev,
              sort_keys: [
                {
                  ...primarySort,
                  direction: primarySort.direction === "asc" ? "desc" : "asc",
                },
              ],
            }))
          }
        >
          Order: {primarySort.direction.toUpperCase()}
        </button>

        <button
          type="button"
          onClick={() =>
            resetPaginationAndUpdateAst((prev) => ({
              ...prev,
              sort_keys: [
                {
                  ...primarySort,
                  null_ordering:
                    primarySort.null_ordering === "unknown_last"
                      ? "unknown_first"
                      : "unknown_last",
                },
              ],
            }))
          }
        >
          Nulls: {primarySort.null_ordering === "unknown_last" ? "Last" : "First"}
        </button>
      </nav>

      <div className="workspace-grid">
        <aside className="panel" aria-label="Hierarchy tree">
          <div className="row-inline">
            <h2>Hierarchy</h2>
            {branch && (
              <button
                type="button"
                onClick={() => {
                  setCursorHistory([null]);
                  setCursorIndex(0);
                  setBranch(null);
                }}
              >
                Clear Branch
              </button>
            )}
          </div>
          {hierarchy.length === 0 ? (
            <p className="status-banner">Switch to Files projection to view hierarchy buckets.</p>
          ) : (
            hierarchy.map((group) => (
              <section key={group.key}>
                <h3>{group.key}</h3>
                <ul className="bucket-list">
                  {group.buckets.map((bucket) => (
                    <li key={`${group.key}:${bucket.value ?? "__null__"}`}>
                      <button
                        type="button"
                        onClick={() => {
                          setCursorHistory([null]);
                          setCursorIndex(0);
                          setBranch(branchForBucket(group.key, bucket.value));
                        }}
                      >
                        {bucket.value ?? "(unknown)"} ({bucket.count})
                      </button>
                    </li>
                  ))}
                </ul>
              </section>
            ))
          )}
        </aside>

        <main
          id="main-results"
          role="tabpanel"
          aria-labelledby={`tab-${ast.content_type}`}
          className="panel"
        >
          <div role="status" aria-live="polite" className="status-banner">
            {errorMessage ? `Error: ${errorMessage}` : statusMessage}
            {meta ? ` · Policy gen ${meta.policy_generation}` : ""}
          </div>

          <div className="row-inline" style={{ marginTop: "0.5rem" }}>
            <span>Selected: {selectedIds.length}</span>
            <select
              aria-label="Selection action kind"
              value={actionKind}
              onChange={(e) => setActionKind(e.target.value as ActionKind)}
            >
              <option value="download_matching">Download Matching</option>
              <option value="download_entire_set">Download Entire Set</option>
              <option value="export_nzb">Export NZB</option>
              <option value="delete_local_copy">Delete Local Copy</option>
            </select>
            <button
              type="button"
              disabled={selectedIds.length === 0}
              onClick={() => void handleCreateSelection()}
            >
              Freeze Selection Manifest
            </button>
            {ast.projection === "sets" && selectedIds.length >= 2 && (
              <button type="button" onClick={() => void handleMergeSelectedSets()}>
                Merge Selected Sets
              </button>
            )}
            <button
              type="button"
              disabled={cursorIndex === 0}
              onClick={() => setCursorIndex((i) => Math.max(0, i - 1))}
            >
              Previous Page
            </button>
            <button
              type="button"
              disabled={!nextCursor}
              onClick={() => {
                if (!nextCursor) return;
                const nextHist = [...cursorHistory.slice(0, cursorIndex + 1), nextCursor];
                setCursorHistory(nextHist);
                setCursorIndex(nextHist.length - 1);
              }}
            >
              Next Page
            </button>
            <span>Total: {totalDistinct}</span>
          </div>

          {lastManifest && (
            <p className="status-banner">
              Manifest {lastManifest.manifest_id} (SHA/BLAKE3 {lastManifest.digest_hex}){" "}
              <button type="button" onClick={() => void queueDownload(lastManifest.manifest_id, "manifest")}>
                Queue Manifest Downloads
              </button>
            </p>
          )}

          {presentation === "details" ? (
            <table className="data-table">
              <thead>
                <tr>
                  <th>Sel</th>
                  <th>Name / Title</th>
                  <th>Sender / Tag</th>
                  <th>Status</th>
                  <th>Actions</th>
                </tr>
              </thead>
              <tbody>
                {items.map((item) =>
                  isFileRow(item) ? (
                    <tr key={item.file_id}>
                      <td>
                        <input
                          type="checkbox"
                          aria-label={`Select file ${item.display_filename ?? item.file_id}`}
                          checked={selectedIds.includes(item.file_id)}
                          onChange={() => toggleSelected(item.file_id)}
                        />
                      </td>
                      <td>{item.display_filename ?? item.normalized_subject ?? item.file_id}</td>
                      <td>{item.normalized_sender ?? "—"}</td>
                      <td>
                        {item.completeness} / {item.availability}
                      </td>
                      <td className="row-inline">
                        {fileActions(item)}
                      </td>
                    </tr>
                  ) : (
                    <tr key={item.set_id}>
                      <td>
                        <input
                          type="checkbox"
                          aria-label={`Select set ${item.title ?? item.set_id}`}
                          checked={selectedIds.includes(item.set_id)}
                          onChange={() => toggleSelected(item.set_id)}
                        />
                      </td>
                      <td>{item.title ?? `Set ${item.set_id}`}</td>
                      <td>{item.set_tag ?? "—"}</td>
                      <td>
                        {item.matching_count}/{item.eligible_count} matching
                      </td>
                      <td className="row-inline">
                        <button type="button" onClick={() => void inspectSet(item.set_id)}>
                          Inspect Set
                        </button>
                        <button
                          type="button"
                          onClick={() =>
                            resetPaginationAndUpdateAst((prev) => ({
                              ...prev,
                              projection: "files",
                              scope: { scope: "set", value: item.set_id },
                            }))
                          }
                        >
                          Browse Set Files
                        </button>
                      </td>
                    </tr>
                  ),
                )}
              </tbody>
            </table>
          ) : (
            <div
              className={
                presentation === "gallery"
                  ? "items-gallery"
                  : presentation === "threaded"
                    ? "member-list"
                    : "items-grid"
              }
            >
              {items.map((item) =>
                isFileRow(item) ? (
                  <article key={item.file_id} className="item-card">
                    {item.content_type === "photos" && <PhotoThumbnail client={client} item={item} />}
                    <label className="row-inline">
                      <input
                        type="checkbox"
                        aria-label={`Select file ${item.display_filename ?? item.file_id}`}
                        checked={selectedIds.includes(item.file_id)}
                        onChange={() => toggleSelected(item.file_id)}
                      />
                      <strong>{item.display_filename ?? item.normalized_subject ?? item.file_id}</strong>
                    </label>
                    <div className="status-banner">
                      {item.normalized_sender ?? "unknown sender"} · {item.known_bytes ?? "?"} B
                    </div>
                    <div className="row-inline">
                      {fileActions(item)}
                    </div>
                  </article>
                ) : (
                  <article key={item.set_id} className="item-card">
                    <label className="row-inline">
                      <input
                        type="checkbox"
                        aria-label={`Select set ${item.title ?? item.set_id}`}
                        checked={selectedIds.includes(item.set_id)}
                        onChange={() => toggleSelected(item.set_id)}
                      />
                      <strong>{item.title ?? `Set ${item.set_id}`}</strong>
                    </label>
                    <div className="status-banner">
                      {item.matching_count}/{item.eligible_count} matching (total{" "}
                      {item.total_authorized_count})
                    </div>
                    <div className="row-inline">
                      <button type="button" onClick={() => void inspectSet(item.set_id)}>
                        Inspect Set
                      </button>
                      <button
                        type="button"
                        onClick={() =>
                          resetPaginationAndUpdateAst((prev) => ({
                            ...prev,
                            projection: "files",
                            scope: { scope: "set", value: item.set_id },
                          }))
                        }
                      >
                        Browse Set Files
                      </button>
                      <button type="button"
                        onClick={() => void handleBookmark("set", item.set_id, item.title ?? `Set ${item.set_id}`)}>
                        Bookmark
                      </button>
                    </div>
                  </article>
                ),
              )}
            </div>
          )}
        </main>

        <aside className="panel" aria-label="Set Inspector and Jobs">
          <section>
            <div className="row-inline">
              <h2>Grouping & Set Inspector</h2>
              <button type="button" onClick={() => void handleRefreshGrouping(false)}>
                Refresh Grouping
              </button>
            </div>
            {inspectedSetId ? (
              <div>
                <p className="status-banner">Set #{inspectedSetId}</p>
                <div className="row-inline">
                  <button type="button" onClick={() => void handleLockSet(true, false)}>
                    Lock Membership
                  </button>
                  <button type="button" onClick={() => void handleLockSet(true, true)}>
                    Lock Sequence
                  </button>
                  <button type="button" onClick={() => void handleSaveReorder()}>
                    Save Order
                  </button>
                </div>
                <ul className="member-list">
                  {setMembers.map((m, idx) => (
                    <li key={m.membership_id} className="row-inline">
                      <input
                        type="checkbox"
                        aria-label={`Split select ${m.display_filename ?? m.file_id}`}
                        checked={splitIds.includes(m.file_id)}
                        onChange={() =>
                          setSplitIds((prev) =>
                            prev.includes(m.file_id)
                              ? prev.filter((id) => id !== m.file_id)
                              : [...prev, m.file_id],
                          )
                        }
                      />
                      <span>{m.display_filename ?? m.file_id}</span>
                      <button type="button" aria-label={`View ${m.display_filename ?? m.file_id}`}
                        onClick={() => openPreview(m, setMembers)}>
                        View
                      </button>
                      <button type="button" onClick={() => moveMember(idx, -1)}>
                        Up
                      </button>
                      <button type="button" onClick={() => moveMember(idx, 1)}>
                        Down
                      </button>
                      <button
                        type="button"
                        className="danger-btn"
                        onClick={() => void handleRejectMember(m.file_id)}
                      >
                        Reject
                      </button>
                    </li>
                  ))}
                </ul>
                <div className="row-inline" style={{ marginTop: "0.5rem" }}>
                  <input
                    aria-label="New split set title"
                    type="text"
                    value={splitTitle}
                    onChange={(e) => setSplitTitle(e.target.value)}
                    placeholder="Split set title..."
                  />
                  <button
                    type="button"
                    disabled={splitIds.length === 0}
                    onClick={() => void handleSplitSet()}
                  >
                    Split Selected
                  </button>
                </div>
              </div>
            ) : (
              <p className="status-banner">Select Inspect Set on a set card to edit members.</p>
            )}
          </section>

          <section style={{ marginTop: "1rem" }}>
            <div className="row-inline">
              <h2>Jobs & Providers</h2>
              <button type="button" onClick={() => void handleRefreshGrouping(true)}>
                Queue Grouping Job
              </button>
            </div>
            <p className="status-banner">
              Providers: {providers.length} · Groups: {groups.length}
            </p>
            <ul className="job-list">
              {jobs.map((job) => (
                <li key={job.job_id} className="row-inline">
                  <span>
                    #{job.job_id} {job.kind} [{job.state}]
                  </span>
                  <button type="button" onClick={() => void client.pauseJob(job.job_id).catch(err => setErrorMessage(errorText(err, "Unable to pause job.")))}>
                    Pause
                  </button>
                  <button type="button" onClick={() => void client.resumeJob(job.job_id).catch(err => setErrorMessage(errorText(err, "Unable to resume job.")))}>
                    Resume
                  </button>
                  <button
                    type="button"
                    className="danger-btn"
                    onClick={() => void client.cancelJob(job.job_id).catch(err => setErrorMessage(errorText(err, "Unable to cancel job.")))}
                  >
                    Cancel
                  </button>
                </li>
              ))}
            </ul>
          </section>

          <section className="download-inspector">
            <h2>Downloads &amp; Cache</h2>
            {cacheStats && (
              <div>
                <p>Payload: {megabytes(cacheStats.payload_bytes)} / {megabytes(cacheStats.payload_budget_bytes)} MB</p>
                <p>Thumbnails: {megabytes(cacheStats.thumbnail_bytes)} / {megabytes(cacheStats.thumbnail_budget_bytes)} MB</p>
              </div>
            )}
            <button type="button" onClick={() => void handlePurge()}>Purge Cache</button>
            <h3>Local copies</h3>
            {localCopies.length === 0 && <p>No local copies.</p>}
            <ul className="job-list">
              {localCopies.map((copy) => (
                <li key={copy.local_copy_id} className="row-inline">
                  <span className="grow">{copy.managed_rel_path} · {copy.byte_size} B · {copy.state}</span>
                  {confirmButton(`delete:${copy.local_copy_id}`, "Delete Local Copy",
                    () => handleDeleteLocalCopy(copy.local_copy_id))}
                  {confirmButton(`purge-copy:${copy.local_copy_id}`, "Purge Metadata",
                    () => handlePurgeMetadata(copy.file_id))}
                </li>
              ))}
            </ul>
            <h3>Download jobs</h3>
            {downloadJobs.length === 0 && <p>No download jobs.</p>}
            <ul className="job-list">
              {downloadJobs.map((job) => <li key={job.job_id}>#{job.job_id} · {job.state}</li>)}
            </ul>
          </section>
          <section style={{ marginTop: "1rem" }}>
            <h2>Hidden Files</h2>
            {hiddenFiles.length === 0 ? (
              <p className="status-banner">No personally hidden files.</p>
            ) : (
              <ul className="member-list">
                {hiddenFiles.map((f) => (
                  <li key={f.file_id} className="row-inline">
                    <span>{f.display_filename ?? f.normalized_subject ?? f.file_id}</span>
                    <button
                      type="button"
                      onClick={() => void handleFilePolicy("unhide", f.file_id)}
                    >
                      Unhide
                    </button>
                  </li>
                ))}
              </ul>
            )}
          </section>
        </aside>
      </div>
      </div>

      {section !== "browse" && (
        <div className="section-view" role="region"
          aria-label={WORKSPACE_SECTIONS.find((s) => s.id === section)?.label}>
          {section === "saved" && (
            <SavedScopesView client={client} currentAst={ast} presentation={presentation}
              onOpenQuery={openQuery} onJumpBookmark={jumpToBookmark} />
          )}
          {section === "nzb" && (
            <NzbArchivesView client={client} selectedFileIds={ast.projection === "files" ? selectedIds : []}
              onCatalogChanged={refreshCatalog} />
          )}
          {section === "policies" && <PoliciesPanel client={client} onPoliciesChanged={refreshCatalog} />}
          {section === "storage" && <StorageBackupPanel client={client} />}
          {section === "settings" && (
            <>
              <ProvidersPanel client={client} providers={providers} onChanged={loadAuxData} />
              <ThemesSettings client={client} themeId={themeId} density={density}
              onThemeChange={(id) => setThemeId(findTheme(id).id)} onDensityChange={setDensity}
              switches={switches} onToggleSwitch={(key, enabled) => void handleToggleSwitch(key, enabled)} />
            </>
          )}
        </div>
      )}

      {previewFile && (
        <dialog ref={dialogRef} role="dialog" aria-modal="true" aria-labelledby="preview-dialog-title"
          className="preview-dialog" onCancel={closePreview}>
          <header className="row-inline">
            <h2 id="preview-dialog-title">{previewFile.display_filename ?? `File ${previewFile.file_id}`}</h2>
            <button type="button" onClick={closePreview}>Close</button>
          </header>
          {previewFile.content_type === "photos" ? (
            <img src={client.mediaUrl(previewFile.file_id)} alt={previewFile.display_filename ?? "Photo preview"} />
          ) : previewFile.content_type === "videos" ? (
            <video key={previewFile.file_id} controls src={client.mediaUrl(previewFile.file_id)} />
          ) : (
            <dl>
              <dt>Sender</dt><dd>{previewFile.normalized_sender ?? "Unknown"}</dd>
              <dt>Completeness</dt><dd>{previewFile.completeness}</dd>
              <dt>Availability</dt><dd>{previewFile.availability}</dd>
              <dt>Size</dt><dd>{previewFile.known_bytes === null ? "Unknown" : `${previewFile.known_bytes} B`}</dd>
            </dl>
          )}
          <div className="row-inline preview-nav" role="group" aria-label="Preview navigation">
            <button type="button" aria-label="Previous file"
              disabled={previewIndex <= 0 && slideshowEnd !== "loop"}
              onClick={() => stepPreviewRef.current(-1, true)}>
              Previous
            </button>
            <span className="status-banner">
              {previewIndex >= 0 ? previewIndex + 1 : "?"} / {previewSequence.length}
            </span>
            <button type="button" aria-label="Next file"
              disabled={previewIndex >= previewSequence.length - 1 && slideshowEnd === "stop"}
              onClick={() => stepPreviewRef.current(1, true)}>
              Next
            </button>
            <button type="button" aria-pressed={slideshowOn} onClick={() => setSlideshowOn((on) => !on)}>
              Slideshow
            </button>
            <label>
              At end{" "}
              <select aria-label="End of set behavior" value={slideshowEnd}
                onChange={(e) => setSlideshowEnd(e.target.value as SlideshowEnd)}>
                <option value="stop">Stop</option>
                <option value="next_set">Next Set</option>
                <option value="loop">Loop</option>
              </select>
            </label>
          </div>
          {previewFile.content_type === "archives" && (
            <section className="archive-members">
              <button type="button" onClick={() => void handleInspectArchive(previewFile.file_id)}>
                Inspect Archive
              </button>
              {archiveEntries && <ArchiveEntriesTable entries={archiveEntries} />}
            </section>
          )}
          <p className="status-banner" aria-live="polite">
            {errorMessage ? `Error: ${errorMessage}` : statusMessage}
          </p>
          <div className="row-inline">{fileActions(previewFile, true)}</div>
        </dialog>
      )}
    </div>
  );
}
