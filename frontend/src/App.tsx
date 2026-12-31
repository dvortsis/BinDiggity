import { useSingleOpening } from "./components/interaction";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { ApiClient, ApiError, arrayField, errorText } from "./api";
import {
  buildDefaultQueryAst, DEFAULT_THREAD_LEVELS, THREAD_GROUP_KEYS, type BookmarkDto, type WorkDto, type CompactEndedDto, type ContentType,
  type DecimalId, type FacetQueryRequest, type FileRowDto, type MemberExpr, type Presentation, type QueryScope, type SetRowDto, type ThreadLevelSpec, type WatchNoticeDto,
  type ListJobDto, type ListJobsDto,
} from "./contracts";
import { compactResult } from "./components/CompactPanel";
import { type AppearancePreferences, applyAppearanceToDocument, loadAppearancePreferences, saveAppearancePreferences } from "./skins";
import { WorkspaceTabs } from "./components/WorkspaceTabs";
import { createDefaultTab, duplicateTab, MAX_TABS, type WorkspaceTab } from "./components/workspaceTabModel";
import { AppShell, type OpenedHead, isBrowseSection, LIBRARY_SECTIONS, WORKSPACE_SECTIONS, type WorkspaceSection } from "./components/AppShell";
import { AboutView, readAbout } from "./components/AboutView";
import { HomeView } from "./components/HomeView";
import { AuthGate, SessionConnectionError, SessionSplash } from "./components/AuthGate";
import { BranchQuestion, BrowseView, savedView, selectionQueryKey, useBrowsePage, type BranchManifest, type BranchSelection, type BrowseQuery, type ListStart } from "./components/BrowseView";
import { catalogQuery, clutterFilter, stripClutter } from "./components/clutter";
import { refreshAllThumbnails, revokeAllThumbnails, revokeThumbnailFile } from "./components/thumbnailStream";
import { QueueSettingsContext, useUsenetSettings } from "./components/UsenetSettings";
import { policyKey } from "./components/browseCatalog";
import { loadPageSize, savedViewPageSize, usePageSizePreference } from "./components/pageSize";
import { useViews } from "./components/views";
import { announceReconnected, refreshedText, STREAM_RESTART_MS } from "./components/connection";
import { useDownloadNews } from "./components/downloadNews";
import { useRefreshable, useViewRefresh } from "./components/viewRefresh";
import { addCondition, readSearch } from "./components/filterSyntax";
import { isNarrowed } from "./components/Working";
import type { CountsState } from "./components/format";
import { useClickActions, type FileClick, type SetClick } from "./components/clickActions";
import { DownloadLocationProvider } from "./components/SavedFiles";
import { GroupNamesContext } from "./components/GroupName";
import { Tooltips } from "./components/Tooltips";
import { ContextMenuHost } from "./components/contextMenu";
import { openedPath, openedQuery, type OpenedPart, type OpenPart, type Part } from "./components/openedPart";
import { useBrowserBack } from "./components/browserBack";
import { downloadFile, ItemMenusProvider, withFilter, type SetTarget } from "./components/itemMenus";
import { groupValueLabel, isKeptOrder, segments } from "./components/grouping";
import { JobsView } from "./components/JobsView";
import { jobName, ListJobsProvider, useListJobStore } from "./components/listJobs";
import { DEFAULT_SORT } from "./components/SortEditor";
import { InspectorDrawer, type InspectorItem } from "./components/InspectorDrawer";
import { MediaViewerDialog, savedEnd } from "./components/MediaViewerDialog";
import { fileName } from "./components/FileDetails";
import { DetachedViewer } from "./viewer/DetachedViewer";
import { takeOverPane, viewerIdFromLocation, type ViewerState } from "./viewer/handoff";
import { useDetachedWindows } from "./viewer/useDetachedWindows";
import { NewsgroupsView } from "./components/NewsgroupsView";
import { withoutRemovedGroups } from "./components/groupCrawlState";
import { NzbDropTarget } from "./components/NzbDropTarget";
import { useNzbIntake } from "./components/NzbIntake";
import type { RuleWork } from "./components/RuleBuilder";
import type { RuleStart } from "./components/ruleModel";
import { RuleStartProvider } from "./components/ruleStart";
import { RulesReviewView } from "./components/RulesReviewView";
import { SavedViewsPanel } from "./components/SavedViewsPanel";
import { SettingsView, type SettingsTab } from "./components/SettingsView";
import { isDownloadJob } from "./components/JobList";
import { TransfersView } from "./components/TransfersView";
import { NzbExportTray, useNzbExport } from "./components/nzbExport";
import { BackgroundWorkProvider, OldPostRow, Tray, useBackgroundWork, useOldPostCount, WorkRows, workResult } from "./components/backgroundWork";
import { CategoryQuestionProvider, useCategoryQuestionHost } from "./components/CategoryDialogs";
import { useUndoNotice } from "./components/UndoToast";
import { useLiveRefresh } from "./components/liveRefresh";
import { useStored } from "./components/stored";
import { paceText, useDownloadQueue } from "./components/queueFigures";
import { useTransfers, type TransferTab } from "./components/useTransfers";
import { inventoryResponse, useResource } from "./components/WorkspacePanels";

export { SLIDESHOW_INTERVAL_MS } from "./components/MediaViewerDialog";
export interface AppProps { client?: ApiClient; autoLoad?: boolean }

/** Wait before live updates are asked for again when the browser gave up on them. */
/** How long the answer to "Refresh providers" stays at the top. */
const REFRESH_NOTE_MS = 10_000;
/** How long the footer shows what just happened. */
const STATUS_MS = 12_000;

const threadStorageKey = "bindiggity.threadLevels";

/** The files to move through in the viewer: those given, or only this one. */
function filesAround(file: FileRowDto, sequence?: readonly FileRowDto[]) {
  const index = sequence?.findIndex(f => f.file_id === file.file_id) ?? -1;
  return index < 0 ? { sequence: [file], index: 0 } : { sequence: sequence!, index };
}

function readThreadLevels(config: unknown): ThreadLevelSpec[] | null {
  if (typeof config === "string") {
    try { config = JSON.parse(config); } catch { return null; }
  }
  const levels = config && typeof config === "object" && "levels" in config ? config.levels : config;
  if (!Array.isArray(levels) || levels.length < 1 || levels.length > 6) return null;
  return levels.every(level => level && THREAD_GROUP_KEYS.includes(level.key) &&
    ["count", "label", "latest_date", "total_bytes"].includes(level.sort_by) &&
    ["asc", "desc"].includes(level.direction)) ? levels : null;
}

function cacheThreadLevels(levels: ThreadLevelSpec[]) {
  try { localStorage.setItem(threadStorageKey, JSON.stringify(levels)); } catch { /* Storage may be disabled. */ }
}

function useThreadLevels(client: ApiClient, autoLoad: boolean, onStatus: (message: string) => void) {
  const [threadLevels, setLevels] = useState(() => {
    try { return readThreadLevels(localStorage.getItem(threadStorageKey)) ?? DEFAULT_THREAD_LEVELS; }
    catch { return DEFAULT_THREAD_LEVELS; }
  });
  const edits = useRef(0);
  const writes = useRef(Promise.resolve());
  useEffect(() => {
    if (!autoLoad || typeof client.getUiPreferences !== "function") return;
    let current = true;
    const version = edits.current;
    void client.getUiPreferences().then(prefs => {
      const levels = readThreadLevels(prefs.thread_levels);
      if (current && edits.current === version && levels) {
        setLevels(levels);
        cacheThreadLevels(levels);
      }
    }).catch(() => { /* The local preference is available offline. */ });
    return () => { current = false; };
  }, [client, autoLoad]);

  const onThreadLevelsChange = useCallback((levels: ThreadLevelSpec[]) => {
    const version = ++edits.current;
    setLevels(levels);
    cacheThreadLevels(levels);
    if (typeof client.saveUiPreferences !== "function") return;
    // The server replaces the whole document. Merge other keys and serialize rapid edits.
    writes.current = writes.current.then(async () => {
      if (edits.current !== version) return;
      const prefs = await client.getUiPreferences?.();
      if (edits.current === version) await client.saveUiPreferences({ ...prefs, thread_levels: levels });
    }).catch(err => onStatus(errorText(err, "Could not save thread preferences.")));
  }, [client, onStatus]);
  return { threadLevels, onThreadLevelsChange };
}

/** Frames in which a list that is shown again gets back to its place. */
const RETURN_FRAMES = 30;
/** Gives the focus back to the row that a page was opened from, as soon as the list has drawn it. `moved` rows can be off the screen. */
function focusRow({ row, moved }: { row: string; moved: boolean }) {
  let frames = 0, target: HTMLElement | null | undefined, frame = requestAnimationFrame(function look() {
    if (!target) {
      const found = [...document.querySelectorAll<HTMLElement>("main [data-row-key], main [data-group-key]")].find(element => (element.dataset.rowKey ?? element.dataset.groupKey) === row);
      target = found?.dataset.groupKey ? found.querySelector<HTMLElement>(".group-toggle") : found;
      target?.focus({ preventScroll: true });
    }
    if (++frames < RETURN_FRAMES) { if (!target || moved) frame = requestAnimationFrame(look); }
    else if (target && target === document.activeElement) target.scrollIntoView?.({ block: "nearest" });
  });
  return () => cancelAnimationFrame(frame);
}

/** The payload of a server event, or an empty object when it cannot be read. */
function eventData(event: Event): unknown {
  try { return JSON.parse((event as MessageEvent<string>).data) ?? {}; } catch { return {}; }
}

function onlyContentType(expr: MemberExpr): boolean {
  if (expr.node === "leaf") return expr.value.field === "content_type";
  if (expr.node === "not") return onlyContentType(expr.value);
  return expr.value.length > 0 && expr.value.every(onlyContentType);
}

function withoutContentType(expr: MemberExpr | null): MemberExpr | null {
  if (!expr || onlyContentType(expr)) return null;
  // Match the catalog's contextual facets. Mixed OR and NOT expressions stay intact.
  if (expr.node !== "and") return expr;
  const value = expr.value.filter(part => !onlyContentType(part));
  return value.length === 1 ? value[0] : { node: "and", value };
}

function useContentTypeCounts(client: ApiClient, autoLoad: boolean, query: BrowseQuery, revision: number) {
  const [known, setKnown] = useState<{ request: string; counts?: Partial<Record<ContentType, number>>; state?: CountsState }>();
  const { scope, member_selector, hide_known_incomplete, evaluated_at_utc_secs, timezone_offset_secs } = query.ast;
  const { ast: { member_selector: selector }, max_crosspost_groups } = catalogQuery({
    ...query, ast: { ...query.ast, member_selector: withoutContentType(member_selector) },
  });
  const branchFilter = withoutContentType(query.branch);
  const within = segments(query.within);
  const request = JSON.stringify({
    scope, max_crosspost_groups, content_type: null, search_phrase: query.phrase || null,
    member_selector: selector && branchFilter ? { node: "and", value: [selector, branchFilter] } : selector ?? branchFilter,
    hide_known_incomplete, evaluated_at_utc_secs, timezone_offset_secs, dimensions: ["content_type"], without_sizes: true,
    ...(within.length && { within }),
  } satisfies FacetQueryRequest);
  const reading = useRef<AbortSignal>(undefined);
  // During a crawl the catalog changes faster than a large newsgroup is counted, so a change must not begin that again.
  const { request: refresh, now } = useLiveRefresh(async () => {
    const signal = reading.current;
    try {
      const result = await client.queryFacets(JSON.parse(request) as FacetQueryRequest, signal);
      if (signal?.aborted) return true;
      const facet = result.facets.find(group => group.dimension === "content_type");
      if (facet) {
        const next = { photos: 0, videos: 0, archives: 0, nzb: 0, unidentified: 0 };
        for (const bucket of facet.buckets) {
          const type = bucket.value;
          if (type === "photos" || type === "videos" || type === "archives" || type === "nzb" || type === "unidentified") next[type] = bucket.file_count;
        }
        const state = !result.pending ? undefined : isNarrowed(query) ? "newest" : "about";
        // Counts of a part must not take the place of complete ones.
        setKnown(old => state && old?.request === request && old.counts && !old.state ? old : { request, counts: next, state });
      } else if (!result.pending) setKnown({ request });
      return result.pending ? "soon" : true;
    } catch {
      if (!signal?.aborted) setKnown({ request });
      return true;
    }
  }, autoLoad && typeof client.queryFacets === "function");
  useEffect(() => {
    const stop = new AbortController();
    reading.current = stop.signal;
    now();
    return () => stop.abort();
  }, [client, request, now]);
  useEffect(refresh, [revision, refresh]);
  // The numbers of another search say nothing about this one.
  if (known?.request === request) return { contentTypeCounts: known.counts, countsState: known.state };
  return { contentTypeCounts: undefined, countsState: known && "none" as const };
}

export function App({ client: providedClient, autoLoad = true }: AppProps) {
  const client = useMemo(() => providedClient ?? new ApiClient(), [providedClient]);
  useSingleOpening();

  return <><Session client={client} autoLoad={autoLoad} /><ContextMenuHost /><Tooltips /></>;
}

function authErrorText(err: unknown, fallback: string) {
  if (err instanceof ApiError && err.code === "bootstrap_consumed") {
    return "This unlock code has already been used. Restart BinDiggity to write a new one to runtime/bootstrap.nonce.";
  }
  if (err instanceof ApiError && err.code === "invalid_bootstrap_nonce") {
    return "This unlock code is not right, or it is from before the last restart. Copy it again from runtime/bootstrap.nonce.";
  }
  return errorText(err, fallback);
}

function Session({ client, autoLoad }: { client: ApiClient; autoLoad: boolean }) {
  const [authState, setAuthState] = useState<"checking" | "authenticated" | "unauthenticated">("checking");
  const [authMode, setAuthMode] = useState<"loopback" | "docker" | null>(null);
  const [authError, setAuthError] = useState<string | null>(null);
  const [authBusy, setAuthBusy] = useState(false);
  const signingOut = useRef(false);
  const [detachedId] = useState(() => viewerIdFromLocation(window.location));
  const [attempt, setAttempt] = useState(0);

  const [appearance, setAppearance] = useState(loadAppearancePreferences);
  const savedAppearance = useRef(appearance);
  useLayoutEffect(() => applyAppearanceToDocument(appearance), [appearance]);
  useEffect(() => {
    if (savedAppearance.current !== appearance) {
      saveAppearancePreferences(appearance);
      savedAppearance.current = appearance;
    }
  }, [appearance]);

  function changeAppearance(changes: Partial<AppearancePreferences>) {
    setAppearance(prev => ({ ...prev, ...changes }));
  }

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
          try {
            await client.bootstrapAuth(nonce);
          } catch (err) {
            // The desktop icon opens the same link again. A browser that is signed in stays so.
            const used = err instanceof ApiError && err.code === "bootstrap_consumed";
            const status = used ? await client.getAuthStatus() : null;
            if (!status?.csrf_token) throw err;
            client.setCsrfToken?.(status.csrf_token);
          }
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
      throw new Error(authErrorText(err, "Authentication failed."));
    } finally {
      setAuthBusy(false);
    }
  }

  const expire = useCallback(() => {
    revokeAllThumbnails();
    client.setCsrfToken?.(null);
    setAuthError("Session expired or revoked. Sign in again.");
    setAuthState("unauthenticated");
  }, [client]);

  async function signOut() {
    if (signingOut.current) return;
    signingOut.current = true;
    setAuthState("checking");
    setAuthBusy(true);
    try {
      await client.logout();
      revokeAllThumbnails();
      setAuthError(null);
    } catch (err) {
      setAuthError(err instanceof ApiError && err.status === 401
        ? "Session expired or revoked. Sign in again."
        : "Could not confirm sign-out. Retry the session check.");
    } finally {
      signingOut.current = false;
      client.setCsrfToken?.(null);
      setAuthState("unauthenticated");
      setAuthBusy(false);
    }
  }

  if (authState === "checking") return <SessionSplash message={signingOut.current ? "Signing out." : undefined} />;
  if (authState === "unauthenticated" && !authMode) return <SessionConnectionError
    errorMessage={authError ?? "Unable to determine the session mode."} onRetryStatus={() => setAttempt(n => n + 1)} />;
  if (authState === "unauthenticated" && authMode) return <AuthGate mode={authMode} busy={authBusy} errorMessage={authError}
    onLogin={authenticate} onBootstrap={authenticate} onRetryStatus={() => setAttempt(n => n + 1)} />;
  if (detachedId !== null) return <DownloadLocationProvider client={client} enabled><DetachedViewer id={detachedId} client={client} onExpired={expire} /></DownloadLocationProvider>;
  return <Workspace source={client} autoLoad={autoLoad} onExpired={expire} sessionMode={authMode}
    appearance={appearance} onAppearanceChange={changeAppearance}
    signOut={typeof client.logout === "function" ? signOut : undefined} signingOut={authBusy} />;
}

function Workspace({ source, autoLoad, onExpired, signOut, signingOut, appearance, onAppearanceChange, sessionMode }: {
  source: ApiClient;
  sessionMode: "loopback" | "docker" | null;
  autoLoad: boolean;
  onExpired: () => void;
  signOut?: () => Promise<void>;
  signingOut: boolean;
  appearance: AppearancePreferences;
  onAppearanceChange: (changes: Partial<AppearancePreferences>) => void;
}) {
  const mounted = useRef(true);
  useLayoutEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; revokeAllThumbnails(); };
  }, []);
  const workBegan = useRef<(work: WorkDto) => void>(() => {});
  // Observe rejected requests from every workspace panel, including injected clients, and the work that goes on after an answer.
  const client = useMemo(() => new Proxy(source, {
    get(target, key) {
      const value = Reflect.get(target, key);
      if (typeof value !== "function") return value;
      return (...args: unknown[]) => {
        if (!mounted.current) throw new Error("Session closed.");
        const result = value.apply(target, args);
        if (typeof result?.catch !== "function") return result;
        return result.then((response: unknown) => {
          if (!mounted.current) throw new Error("Session closed.");
          if (key === "purgeCache") refreshAllThumbnails();
          if (response && typeof response === "object" && "work" in response && !Array.isArray(response.work)) workBegan.current(response.work as WorkDto);
          return response;
        }).catch((err: unknown) => {
          if (mounted.current && err instanceof ApiError && err.status === 401) { mounted.current = false; onExpired(); }
          throw err;
        });
      };
    },
  }), [source, onExpired]);

  const [tabs, setTabs] = useState<WorkspaceTab[]>(() => [
    createDefaultTab(loadPageSize(), savedView().collapseArchives, /^#(queue|downloads)$/.test(window.location.hash) ? "downloads" : "discover"),
  ]);
  const [activeTabId, setActiveTabId] = useState<string>(() => tabs[0].id);
  const activeTab = tabs.find(t => t.id === activeTabId) ?? tabs[0];
  const updateTab = useCallback((id: string, updater: (tab: WorkspaceTab) => WorkspaceTab) => {
    setTabs(prev => prev.map(t => t.id === id ? updater(t) : t));
  }, []);
  const updateActiveTab = useCallback((updater: (tab: WorkspaceTab) => WorkspaceTab) => {
    setTabs(prev => prev.map(t => t.id === activeTab.id ? updater(t) : t));
  }, [activeTab.id]);
  const setSection = useCallback((next: WorkspaceSection) => updateActiveTab(t => ({ ...t, section: next })), [updateActiveTab]);
  const setGroupDraft = useCallback((next: string) => updateActiveTab(t => ({ ...t, groupDraft: next })), [updateActiveTab]);
  const setGroupProvider = useCallback((next: DecimalId | undefined) => updateActiveTab(t => ({ ...t, groupProvider: next })), [updateActiveTab]);
  const setProviderSetup = useCallback((next: boolean) => updateActiveTab(t => ({ ...t, providerSetup: next })), [updateActiveTab]);
  const setSettingsTab = useCallback((next: SettingsTab) => updateActiveTab(t => ({ ...t, settingsTab: next })), [updateActiveTab]);
  const setTransferTab = useCallback((next: TransferTab) => updateActiveTab(t => ({ ...t, transferTab: next })), [updateActiveTab]);
  const setFocusJob = useCallback((next: DecimalId | null) => updateActiveTab(t => ({ ...t, focusJob: next })), [updateActiveTab]);
  const setSkipClutter = useCallback((next: boolean) => updateActiveTab(t => ({ ...t, skipClutter: next })), [updateActiveTab]);
  const setJobClutter = useCallback((next: BrowseQuery["clutter"] | null) => updateActiveTab(t => ({ ...t, jobClutter: next })), [updateActiveTab]);
  const setQuery = useCallback((updater: BrowseQuery | ((prev: BrowseQuery) => BrowseQuery)) => {
    updateActiveTab(t => ({ ...t, query: typeof updater === "function" ? updater(t.query) : updater }));
  }, [updateActiveTab]);
  const setListStart = useCallback((updater: ListStart | undefined | ((prev: ListStart | undefined) => ListStart | undefined)) => {
    updateActiveTab(t => ({ ...t, listStart: typeof updater === "function" ? updater(t.listStart) : updater }));
  }, [updateActiveTab]);
  const setSelection = useCallback((next: WorkspaceTab["selection"]) => updateActiveTab(t => ({ ...t, selection: next })), [updateActiveTab]);
  const setInspectorOpen = useCallback((next: boolean) => updateActiveTab(t => ({ ...t, inspectorOpen: next })), [updateActiveTab]);
  const setItem = useCallback((updater: InspectorItem | null | ((prev: InspectorItem | null) => InspectorItem | null)) => {
    updateActiveTab(t => ({ ...t, item: typeof updater === "function" ? updater(t.item) : updater }));
  }, [updateActiveTab]);

  const { section, groupDraft, groupProvider, providerSetup, settingsTab, transferTab, focusJob, skipClutter, jobClutter, query: baseQuery, listStart, selection, inspectorOpen, item } = activeTab;
  const qol = useUsenetSettings(client, autoLoad);
  const waitingForSettings = qol.supported && !qol.data && !qol.error;
  const readyToBrowse = autoLoad && !waitingForSettings;
  const hygiene = qol.data?.clutter_hygiene;
  useEffect(() => { if (!hygiene?.enabled) setSkipClutter(false); }, [hygiene?.enabled, setSkipClutter]);
  // null follows browse preferences, undefined replays a job with no filter.
  const clutter = useMemo(() => jobClutter !== null ? jobClutter : skipClutter ? undefined : clutterFilter(hygiene), [hygiene, skipClutter, jobClutter]);
  const query = useMemo(() => ({ ...baseQuery, clutter }), [baseQuery, clutter]);
  const [status, setStatus] = useState("");
  useEffect(() => {
    if (!status) return;
    // The footer is for what just happened. Later it would be read as how things stand. "Recent activity" keeps it.
    const timer = window.setTimeout(() => setStatus(""), STATUS_MS);
    return () => window.clearTimeout(timer);
  }, [status]);
  const [refreshNote, setRefreshNote] = useState("");
  useEffect(() => {
    if (!refreshNote) return;
    const timer = window.setTimeout(() => setRefreshNote(""), REFRESH_NOTE_MS);
    return () => window.clearTimeout(timer);
  }, [refreshNote]);
  const { views, saveViews, choose: chooseDefaultView } = useViews(client, autoLoad, query.ast.content_type, setStatus);
  const presentation = activeTab.borrowedViews[query.ast.content_type] ?? views[query.ast.content_type];
  const borrowPresentation = useCallback((contentType: ContentType, view?: Presentation) => {
    updateActiveTab(t => {
      const next = { ...t.borrowedViews };
      if (view) next[contentType] = view;
      else delete next[contentType];
      return { ...t, borrowedViews: next };
    });
  }, [updateActiveTab]);
  const choosePresentation = useCallback((view: Presentation) => {
    borrowPresentation(query.ast.content_type);
    chooseDefaultView(view);
  }, [borrowPresentation, chooseDefaultView, query.ast.content_type]);
  const openInNewTab = useCallback((patch: Partial<WorkspaceTab>, activate = true) => {
    let created: WorkspaceTab | null = null;
    setTabs(prev => {
      if (prev.length >= MAX_TABS) {
        setStatus(`At most ${MAX_TABS} tabs can be open at once.`);
        return prev;
      }
      created = duplicateTab(activeTab, patch);
      return [...prev, created];
    });
    if (activate && created) setActiveTabId((created as WorkspaceTab).id);
  }, [activeTab]);
  const closeTab = useCallback((id: string) => {
    setTabs(prev => {
      if (prev.length <= 1) return prev;
      const idx = prev.findIndex(t => t.id === id);
      if (idx < 0) return prev;
      const next = prev.filter(t => t.id !== id);
      if (id === activeTab.id) {
        setActiveTabId(next[Math.min(idx, next.length - 1)].id);
      }
      return next;
    });
  }, [activeTab.id]);
  const closeOtherTabs = useCallback((id: string) => {
    setTabs(prev => prev.filter(t => t.id === id));
    setActiveTabId(id);
  }, []);
  const duplicateTabById = useCallback((id: string) => {
    const sourceTab = tabs.find(t => t.id === id);
    if (!sourceTab) return;
    if (tabs.length >= MAX_TABS) {
      setStatus(`At most ${MAX_TABS} tabs can be open at once.`);
      return;
    }
    const copy = duplicateTab(sourceTab);
    setTabs(prev => [...prev, copy]);
    setActiveTabId(copy.id);
  }, [tabs]);
  const cycleTab = useCallback((delta: 1 | -1) => {
    if (tabs.length <= 1) return;
    const idx = tabs.findIndex(t => t.id === activeTab.id);
    const next = (idx + delta + tabs.length) % tabs.length;
    setActiveTabId(tabs[next].id);
  }, [tabs, activeTab.id]);
  const [resultStatus, setResultStatus] = useState("");
  const [viewControlsSlot, setViewControlsSlot] = useState<HTMLElement | null>(null);
  const [toolbarBar, setToolbarBar] = useState<HTMLElement | null>(null);
  const [toolbarTop, setToolbarTop] = useState<HTMLElement | null>(null);
  const [toolbarCollapsed, setToolbarCollapsed] = useStored("bindiggity.menuBarCollapsed", stored => stored === "true");
  const threadPreferences = useThreadLevels(client, autoLoad, setStatus);
  const setPageSize = useCallback((page_size: number) => setQuery(previous => ({ ...previous, ast: { ...previous.ast, page_size } })), [setQuery]);
  const { pageSize, savePageSize } = usePageSizePreference(client, autoLoad, setPageSize, setStatus);
  const { clicks, saveClicks } = useClickActions(client, autoLoad, setStatus);
  const [facetRevision, setFacetRevision] = useState(0);
  useEffect(() => {
    if (!autoLoad || typeof client.getAbout !== "function") return;
    // Read ahead, so that the page opens at once even while the server is busy.
    const timer = window.setTimeout(() => void readAbout(client).catch(() => { /* The page reads it again. */ }), 2000);
    return () => window.clearTimeout(timer);
  }, [client, autoLoad]);
  const { contentTypeCounts, countsState } = useContentTypeCounts(client, readyToBrowse, query, facetRevision);
  const listCounts = { counts: contentTypeCounts, state: countsState };
  // The threaded view has levels of its own, so its page needs no groups and no special order, which take long to make.
  const listed = { ...query, opened: undefined, ...(presentation === "threaded" && { levels: undefined, ast: isKeptOrder(query.ast) ? query.ast : { ...query.ast, sort_keys: [DEFAULT_SORT] } }) };
  const page = useBrowsePage(client, listed, setResultStatus, readyToBrowse, isBrowseSection(section) && presentation !== "threaded", presentation !== "threaded");
  const { refresh: refreshPage } = page;
  const markCatalogUpdated = useCallback(() => {
    refreshPage?.();
    setFacetRevision(revision => revision + 1);
  }, [refreshPage]);
  const snapshot = selectionQueryKey(query) + "/" + policyKey(page.result?.meta);
  const selected = selection?.snapshot === snapshot ? selection.ids : [];
  const [setStart, setSetStart] = useState<{ set: DecimalId; file: DecimalId } | null>(null);
  const [viewer, setViewer] = useState<{file: FileRowDto; sequence?: readonly FileRowDto[]; setId?: DecimalId; resume?: ViewerState} | null>(null);
  const [viewerDocked, setViewerDocked] = useState(false);
  const [ruleStart, setRuleStart] = useState<{ start: RuleStart; key: number } | null>(null);
  const ruleDesk = useRef<RuleWork | null>(null);
  const navigateTo = useRef<(next: WorkspaceSection) => void>(() => {});
  const buildRule = useCallback((start: RuleStart) => { navigateTo.current("rules"); setRuleStart(old => ({ start, key: (old?.key ?? 0) + 1 })); }, []);
  const jumpRequest = useRef(0);
  const { toast, onUndoNotice } = useUndoNotice();
  const { start: exportNzb, ...nzbExport } = useNzbExport(client, setStatus);
  const oldPosts = useOldPostCount(client);
  const questions = useCategoryQuestionHost();
  const pendingBranches = useRef(new Map<DecimalId, BranchSelection>());
  const [branchManifests, setBranchManifests] = useState<BranchManifest[]>([]);
  function offerBranch(selection: BranchSelection, result: { manifest_id: DecimalId; total_files: number; known_bytes?: number; unknown_size_count?: number }) {
    if (!result.total_files) return;
    setBranchManifests(old => [...old, { ...result, count: result.total_files, kind: selection.kind,
      thread: selection.thread, branchSelection: selection }]);
  }
  function finishBranch(work: WorkDto) {
    const selection = pendingBranches.current.get(work.id);
    if (!selection || work.kind !== "build_selection" || work.state === "queued" || work.state === "running") return;
    pendingBranches.current.delete(work.id);
    const result = work.result;
    if (work.state === "done" && typeof result?.manifest_id === "string") {
      offerBranch(selection, { manifest_id: result.manifest_id,
        total_files: typeof result.total_files === "number" ? result.total_files : work.total ?? work.done,
        known_bytes: typeof result.known_bytes === "number" ? result.known_bytes : undefined,
        unknown_size_count: typeof result.unknown_size_count === "number" ? result.unknown_size_count : undefined });
    }
  }
  const background = useBackgroundWork(client, autoLoad, work => {
    finishBranch(work);
    setStatus(workResult(work));
    // Live updates read the lists again, and these two are not among them.
    void hidden.refresh(); void transfers.refresh();
  });
  workBegan.current = background.put;
  const { put: putWork, remove: removeWork, refresh: refreshWork } = background;
  const services = useMemo(() => ({ works: background.works, oldPosts }), [background.works, oldPosts]);
  const liveUpdates = autoLoad && typeof EventSource !== "undefined";
  const listJobs = useListJobStore(client, autoLoad, liveUpdates);
  const { store: jobStore, refresh: refreshListJobs } = listJobs;
  useEffect(() => { jobStore.onReady = job => setStatus(`${jobName(job)}: the list is ready. Open it from Jobs.`); }, [jobStore]);
  function groupingFinished() {
    if (liveUpdates) markCatalogUpdated();
    else { setFacetRevision(revision => revision + 1); page.retry(); }
  }
  const transfers = useTransfers(client, section === "downloads" ? transferTab : null,
    groupingFinished, autoLoad);
  const downloadFigures = useDownloadQueue(client, !!transfers.summary?.some(job => isDownloadJob(job) && job.state === "running"), section === "downloads" && transferTab === "Downloads");
  const downloadPace = useMemo(() => paceText(transfers.summary?.filter(isDownloadJob) ?? [], downloadFigures.queue), [transfers.summary, downloadFigures.queue]);
  const providers = useResource(() => inventoryResponse(client.listProviders(), "providers"), autoLoad);
  const groups = useResource(() => inventoryResponse(client.listGroups(), "groups"), autoLoad);
  // The same list as long as the names are the same, so that no name is measured again for a new count.
  const nameList = groups.data?.groups.map(group => group.group_name).join("\n") ?? "";
  const groupNames = useMemo(() => nameList ? nameList.split("\n") : [], [nameList]);
  const jobs = useMemo(() => withoutRemovedGroups(transfers.summary, groups.data?.groups), [transfers.summary, groups.data]);
  const switches = useResource(() => inventoryResponse(client.listAutomationSwitches(), "switches"), autoLoad);
  const hidden = useResource(() => inventoryResponse(client.listHiddenFiles(), "files"), autoLoad);
  const watches = useResource(() => inventoryResponse(client.listWatches(), "watches"), autoLoad && typeof client.listWatches === "function");
  const [watchRevision, setWatchRevision] = useState(0);
  /** Percent of the catalog that is compacted, while that is going on. */
  const [compacting, setCompacting] = useState<number | null>(null);
  const [usageRevision, setUsageRevision] = useState(0);
  const reviewCount = watches.data?.watches.reduce((sum, watch) => sum + watch.new_items, 0) || null;
  const refreshTransfers = useRef(transfers.refresh);
  refreshTransfers.current = transfers.refresh;
  const { refresh: refreshGroups } = groups;
  const { refresh: refreshSwitches } = switches;
  const { refresh: refreshProviders } = providers;
  /** Counts how often live updates had to be started again by hand. */
  const [streamRestarts, setStreamRestarts] = useState(0);
  const { refresh: refreshWatches } = watches;
  useEffect(() => {
    if (!liveUpdates) return;
    const events = new EventSource("/api/v1/events", { withCredentials: true });
    const refreshJobs = () => refreshTransfers.current();
    events.addEventListener("job_updated", refreshJobs);
    events.addEventListener("groups_updated", refreshGroups);
    events.addEventListener("automation_updated", refreshSwitches);
    events.addEventListener("catalog_updated", markCatalogUpdated);
    for (const name of ["policy_updated", "resync_required", "cache_purged"]) events.addEventListener(name, refreshAllThumbnails);
    events.addEventListener("file_blocked", event => {
      const { file_id } = eventData(event) as { file_id?: DecimalId };
      if (file_id) revokeThumbnailFile(file_id);
      else refreshAllThumbnails();
    });
    events.addEventListener("policy_updated", markCatalogUpdated);
    events.addEventListener("file_blocked", markCatalogUpdated);
    events.addEventListener("provider_usage_updated", () => setUsageRevision(n => n + 1));
    const watchesChanged = () => { setWatchRevision(n => n + 1); void refreshWatches(); };
    events.addEventListener("watch_matches", event => {
      watchesChanged();
      const notices = arrayField<WatchNoticeDto>(eventData(event), "watches");
      if (notices.length) setStatus(notices.map(n => `${n.name}: ${n.new_items.toLocaleString()} new ${n.new_items === 1 ? "file" : "files"} to review`).join(". ") + ".");
    });
    events.addEventListener("backup_created", event => {
      const { tier } = eventData(event) as { tier?: string };
      setStatus(tier === "tier_b" ? "The full catalog backup is finished." : "The daily settings backup was created.");
    });
    events.addEventListener("compact_progress", event => {
      const { percent } = eventData(event) as { percent?: number };
      setCompacting(percent ?? 0);
    });
    events.addEventListener("compact_finished", event => {
      setCompacting(null);
      setStatus(compactResult(eventData(event) as CompactEndedDto));
    });
    events.addEventListener("blocked_copies_deleted", event => {
      const { deleted_files, kept_files } = eventData(event) as { deleted_files?: number; kept_files?: number };
      setStatus(`Deleted ${deleted_files ?? 0} downloaded copies of blocked files.` + (kept_files ? ` ${kept_files} could not be deleted.` : ""));
      refreshJobs();
    });
    events.addEventListener("work_updated", event => putWork(eventData(event) as WorkDto));
    events.addEventListener("work_removed", event => removeWork((eventData(event) as { id?: DecimalId }).id));
    events.addEventListener("list_jobs_updated", event => jobStore.put(eventData(event) as ListJobsDto));
    events.addEventListener("connection_updated", event => {
      void refreshProviders();
      if ((eventData(event) as { regained?: boolean }).regained) announceReconnected();
    });
    const readAll = () => {
      watchesChanged(); setUsageRevision(n => n + 1); setCompacting(null);
      refreshWork().catch(() => { /* The next report shows it. */ });
      refreshListJobs().catch(() => { /* The next report shows them. */ });
      refreshJobs(); void refreshGroups(); void refreshSwitches(); void refreshProviders(); markCatalogUpdated();
    };
    events.addEventListener("resync_required", readAll);
    let broken = streamRestarts > 0, restart: number | undefined;
    events.addEventListener("open", () => {
      if (!broken) return;
      broken = false;
      // The browser asks for missed events only when it reconnects by itself.
      if (streamRestarts > 0) readAll();
      announceReconnected();
    });
    events.addEventListener("revoked", onExpired);
    events.addEventListener("error", () => {
      broken = true;
      if (events.readyState !== EventSource.CLOSED || typeof client.getAuthStatus !== "function") return;
      // A session that expired between connections can return HTTP 401 without a revoked event.
      // After any other answer, such as an error from a proxy, the browser does not try again.
      const again = () => { restart ??= window.setTimeout(() => setStreamRestarts(n => n + 1), STREAM_RESTART_MS); };
      void client.getAuthStatus().then(status => { if (!status.authenticated) onExpired(); else again(); }).catch(again);
    });
    return () => { window.clearTimeout(restart); events.close(); };
  }, [liveUpdates, streamRestarts, client, refreshGroups, refreshSwitches, refreshProviders, refreshWatches, markCatalogUpdated, putWork, removeWork, refreshWork, jobStore, refreshListJobs, onExpired]);

  const scope = query.ast.scope;
  useEffect(() => {
    if (scope.scope !== "group" || !groups.data || groups.error || groups.data.groups.some(group => group.group_id === scope.value)) return;
    setQuery(previous => previous.ast.scope !== scope ? previous : {
      ...previous, ast: { ...previous.ast, scope: { scope: "followed_groups" } }, branch: null, opened: undefined,
    });
    setJobClutter(null);
    setItem(null); setInspectorOpen(false); setSelection(null);
  }, [groups.data, groups.error, scope]);
  const [pendingSwitch, setPendingSwitch] = useState<string | null>(null);
  const switchLock = useRef(false);
  async function toggleSwitch(key: string, enabled: boolean) {
    if (switchLock.current || !switches.data?.switches.some(s => s.switch_key === key)) return;
    switchLock.current = true;
    setPendingSwitch(key);
    try {
      const updated = await client.setAutomationSwitch(key, enabled, "Workspace control");
      switches.setData(current => current && { switches: current.switches.map(s => s.switch_key === key ? updated.switch : s) });
    } catch (err) { setStatus(errorText(err, "Could not change automation switch.")); }
    finally { switchLock.current = false; setPendingSwitch(null); }
  }
  function leave(next: WorkspaceSection) {
    if (next === section) return;
    jumpRequest.current++;
    setFocusJob(null); if (!viewerDocked) setViewer(null); setRuleStart(null); setGroupDraft(""); setGroupProvider(undefined); setProviderSetup(false);
    if (!isBrowseSection(next)) setInspectorOpen(false);
    // Whoever comes back later finds the branches as they left them.
    setListStart(start => start && { ...start, path: undefined });
  }
  function navigate(next: WorkspaceSection) {
    if (next === "queue") {
      next = "downloads";
      setTransferTab("Downloads");
    }
    leave(next);
    const library = LIBRARY_SECTIONS[next];
    if (library && library !== query.ast.content_type) changeQuery({ ...query, ast: { ...query.ast, content_type: library } });
    setSection(next);
  }
  function settings(tab: SettingsTab) { setSettingsTab(tab); navigate("settings"); }
  function beginProviderSetup() { settings("Providers"); setProviderSetup(true); }
  function showTransfers(tab: TransferTab) {
    navigate("downloads");
    setTransferTab(tab);
  }
  useEffect(() => {
    function followHash() {
      if (window.location.hash === "#queue") navigate("queue");
      else if (window.location.hash === "#downloads") navigate("downloads");
    }
    window.addEventListener("hashchange", followHash);
    return () => window.removeEventListener("hashchange", followHash);
  });
  function openDownloads() {
    showTransfers("Downloads");
  }
  function viewJob(id: DecimalId) { openDownloads(); setFocusJob(id); }
  /** Crawls and set rebuilds are listed on Groups. */
  function viewCrawl(id: DecimalId) { navigate("groups"); setFocusJob(id); }
  function changeQuery(next: BrowseQuery) {
    setJobClutter(null);
    applyQuery({ ...next, clutter: skipClutter ? undefined : clutterFilter(hygiene) });
  }
  function applyQuery(next: BrowseQuery) {
    // Another grouping shows the same files, so what is selected and inspected stays.
    if (selectionQueryKey(next) !== selectionQueryKey(query)) { setItem(null); setInspectorOpen(false); setSelection(null); }
    // The page of a part keeps the view that it was opened in, which changes no default.
    if (next.ast.content_type !== query.ast.content_type) borrowPresentation(next.ast.content_type, next.opened && presentation);
    setQuery({ ...next, collapse_archives: next.collapse_archives ?? query.collapse_archives, clutter: undefined });
    setListStart(undefined);
  }
  /** The parts beside each opened one, and what the preview pane showed before. */
  const beside = useRef(new WeakMap<OpenedPart, { siblings: readonly Part[]; item: InspectorItem | null; inspectorOpen: boolean; row?: string }>());
  const opened = openedPath(query);
  /** The row to go back to. Another object for each return. */
  const [returned, setReturned] = useState<{ row: string; moved: boolean } | null>(null);
  const openPart: OpenPart = (part, view, siblings = []) => {
    uncover();
    const next = openedQuery(query, part, { query, view: presentation, section });
    beside.current.set(next.opened!, { siblings, item, inspectorOpen, row: part.row });
    applyQuery(next); borrowPresentation(next.ast.content_type, view);
    if (!browsing) navigate("discover");
  };
  const openPartInNewTab = (part: Part, view: "grid" | "gallery" = "grid", siblings: readonly Part[] = []) => {
    uncover();
    const next = openedQuery(query, part, { query, view: presentation, section });
    beside.current.set(next.opened!, { siblings, item: null, inspectorOpen: false, row: part.row });
    openInNewTab({
      section: browsing ? section : "discover",
      query: { ...next, clutter: undefined },
      borrowedViews: { [next.ast.content_type]: view },
      inspectorOpen: false,
      item: null,
      selection: null,
      listStart: undefined,
      customTitle: undefined,
    });
  };
  const openSectionInNewTab = (target: WorkspaceSection) => {
    const library = LIBRARY_SECTIONS[target];
    if (library) {
      openInNewTab({
        section: target,
        query: { ...baseQuery, branch: null, opened: undefined, ast: { ...baseQuery.ast, content_type: library } },
        borrowedViews: {},
        inspectorOpen: false,
        item: null,
        selection: null,
        listStart: undefined,
        customTitle: undefined,
      });
      return;
    }
    openInNewTab({
      section: target,
      focusJob: null,
      inspectorOpen: false,
      item: null,
      selection: null,
      customTitle: undefined,
    });
  };
  const browseScopeInNewTab = (scope: QueryScope, type = query.ast.content_type) => {
    openInNewTab({
      section: isBrowseSection(section) ? section : "discover",
      query: { ast: { ...buildDefaultQueryAst(type), scope, page_size: pageSize }, phrase: "", branch: null, levels: query.levels, ...(baseQuery.collapse_archives && { collapse_archives: true }) },
      borrowedViews: {},
      jobClutter: null,
      inspectorOpen: false,
      item: null,
      selection: null,
      listStart: undefined,
      customTitle: undefined,
    });
  };
  /** Leaves the pages of parts until this many are open. */
  function backTo(depth: number) {
    const part = opened[depth];
    if (!part) return;
    const { from, row } = part, before = beside.current.get(part);
    uncover();
    applyQuery({ ...from.query, ast: { ...from.query.ast, page_size: query.ast.page_size } });
    borrowPresentation(from.query.ast.content_type, from.view === views[from.query.ast.content_type] ? undefined : from.view);
    if (from.section !== section) { leave(from.section); setSection(from.section); }
    if (before && isBrowseSection(from.section)) { setItem(before.item); setInspectorOpen(before.inspectorOpen); }
    setReturned(row ? { row, moved: row !== before?.row } : null);
  }
  /** Shows the group before or after this one, in the same way. */
  function stepTo(part: Part) {
    const now = opened.at(-1)!;
    const next = openedQuery(now.from.query, part, now.from);
    beside.current.set(next.opened!, beside.current.get(now)!);
    applyQuery({ ...next, levels: query.levels, ast: { ...next.ast, page_size: query.ast.page_size, sort_keys: query.ast.sort_keys,
      ...(next.opened!.mixed && { content_type: query.ast.content_type }) } });
    borrowPresentation(next.ast.content_type, presentation);
  }
  useBrowserBack(opened.length, depth => {
    if (viewer && !viewerDocked) { setViewer(null); return false; }
    backTo(depth);
    return true;
  });
  useEffect(() => returned ? focusRow(returned) : undefined, [returned]);
  const mixed = !!query.opened?.mixed, type = query.ast.content_type;
  /** The page whose first type of file is settled. After that the user chooses. */
  const typed = useRef<OpenedPart>(undefined);
  useEffect(() => {
    // The branch holds none of the files of the type that was shown, so its page begins with the type it has most of.
    if (!mixed || countsState || !contentTypeCounts || typed.current === query.opened) return;
    typed.current = query.opened;
    if (contentTypeCounts[type]) return;
    const [most, count] = (Object.entries(contentTypeCounts) as [ContentType, number][]).reduce((a, b) => b[1] > a[1] ? b : a);
    if (count) { setQuery(now => now.opened?.mixed ? { ...now, ast: { ...now.ast, content_type: most } } : now); borrowPresentation(most, presentation); }
  }, [mixed, countsState, contentTypeCounts, type, query.opened, presentation]);
  function browseScope(scope: QueryScope, type = query.ast.content_type) {
    changeQuery({ ast: { ...buildDefaultQueryAst(type), scope, page_size: pageSize }, phrase: "", branch: null, levels: query.levels });
    borrowPresentation(type);
    const target = isBrowseSection(section) ? section : "discover";
    leave(target); setSection(target);
  }
  /** Shows the list of a job on its page, as it was when the job began. */
  async function openListJob(job: ListJobDto, inNewTab = false) {
    const version = ++jumpRequest.current;
    const { request } = await client.getListRequest(job.id);
    if (version !== jumpRequest.current || !mounted.current) return;
    const { view, content_type } = job.about, type = content_type ?? query.ast.content_type;
    const within = (request.within ?? []).map(part => ({ ...part, label: groupValueLabel(part.key, part.value, part.value ?? "Unknown") }));
    const rawMax = "max_crosspost_groups" in request && typeof request.max_crosspost_groups === "number" ? request.max_crosspost_groups : undefined;
    const rawSelector = "ast" in request ? request.ast.member_selector : request.member_selector ?? null;
    const stripped = stripClutter(rawSelector, rawMax);
    const collapse_archives = "collapse_archives" in request && typeof request.collapse_archives === "boolean" ? request.collapse_archives : savedView().collapseArchives;
    const next: BrowseQuery = "ast" in request ? { ast: { ...request.ast, member_selector: stripped.selector, page_size: pageSize }, phrase: request.search_phrase ?? "", branch: request.branch, collapse_archives, levels: request.levels, within, clutter: stripped.clutter }
      : { ast: { ...buildDefaultQueryAst(type), scope: request.scope, member_selector: stripped.selector, hide_known_incomplete: !!request.hide_known_incomplete, evaluated_at_utc_secs: request.evaluated_at_utc_secs,
        timezone_offset_secs: request.timezone_offset_secs, page_size: pageSize, ...("leaf_sort_keys" in request && { sort_keys: request.leaf_sort_keys }) },
        phrase: request.search_phrase ?? "", branch: null, collapse_archives, levels: query.levels, within, clutter: stripped.clutter };
    const borrowedView: Presentation | undefined = view === "files" ? "details" : view === "threaded" ? "threaded" : view !== "counts" && views[type] === "threaded" ? "details" : undefined;
    const library = (Object.keys(LIBRARY_SECTIONS) as WorkspaceSection[]).find(id => LIBRARY_SECTIONS[id] === content_type) ?? "discover";
    const start: ListStart = { allTypes: view === "threaded" && !content_type, counts: view === "counts" ? job.about.dimensions?.[0] : undefined, path: job.about.path };
    if (view === "threaded" && "levels" in request) threadPreferences.onThreadLevelsChange(request.levels!);
    if (inNewTab) {
      openInNewTab({
        section: library,
        query: { ...next, clutter: undefined },
        jobClutter: stripped.clutter,
        borrowedViews: borrowedView ? { [type]: borrowedView } : {},
        listStart: start,
        inspectorOpen: false,
        item: null,
        selection: null,
        customTitle: undefined,
      });
      return;
    }
    setJobClutter(stripped.clutter);
    applyQuery(next);
    borrowPresentation(type, borrowedView);
    leave(library); setSection(library);
    setListStart(start);
  }
  function catalogChanged() {
    setFacetRevision(revision => revision + 1);
    if (!page.cancelled) page.retry();
    void hidden.refresh();
  }
  function workChanged() { catalogChanged(); transfers.refresh(); }
  const nzbIntake = useNzbIntake(client, { onStatus: setStatus, onImported: () => { workChanged(); void refreshGroups(); } });
  async function checkMediaSession() {
    try { if (!(await client.getAuthStatus()).authenticated) onExpired(); }
    catch (err) { setStatus(errorText(err, "Session check failed.")); }
  }
  function openViewer(file: FileRowDto, sequence?: readonly FileRowDto[], setId?: DecimalId) {
    const position = takeOverPane(file.file_id);
    setViewer({ file, sequence, setId, resume: position && { ...filesAround(file, sequence), setId, end: savedEnd(), position } });
  }
  function inspect(next: InspectorItem) { setItem(next); setInspectorOpen(true); }
  function inspectSet(id: DecimalId, file?: DecimalId) {
    setSetStart(file === undefined ? null : { set: id, file });
    const listed = page.result?.items.find((r): r is SetRowDto => "set_id" in r && r.set_id === id);
    const content_type = query.ast.content_type;
    inspect(listed ?? { set_id: id, content_type });
    // A list of files does not say what their sets are called. The files of the set are shown meanwhile.
    if (!listed) client.queryCatalog({ ast: { ...buildDefaultQueryAst(content_type), projection: "sets", scope: { scope: "set", value: id } } }).then(({ items }) => {
      const found = items.find((r): r is SetRowDto => "set_id" in r && r.set_id === id);
      if (found && mounted.current) setItem(now => now && "set_id" in now && !("file_id" in now) && now.set_id === id ? found : now);
    }).catch(() => { /* The set keeps its number for a name. */ });
  }
  async function jump(bookmark: BookmarkDto) {
    const version = ++jumpRequest.current;
    if (bookmark.target_kind === "set") { browseScope({ scope: "set", value: bookmark.target_id }); return; }
    try {
      let file = page.result?.items.find((r): r is FileRowDto => "file_id" in r && r.file_id === bookmark.target_id);
      if (!file && typeof client.getFile === "function") file = await client.getFile(bookmark.target_id);
      if (!file || file.file_id !== bookmark.target_id) throw new Error("Bookmarked file is unavailable.");
      if (version !== jumpRequest.current || !mounted.current) return;
      navigate("discover");
      openViewer(file);
    } catch (err) {
      if (version === jumpRequest.current && mounted.current) setStatus(errorText(err, "Bookmarked file is unavailable."));
    }
  }
  navigateTo.current = navigate;
  /** Opens a review item over the inbox, so that closing it returns there. */
  async function openFile(id: DecimalId) {
    const version = ++jumpRequest.current;
    try {
      const file = await client.getFile(id);
      if (version === jumpRequest.current && mounted.current) openViewer(file);
    } catch (err) {
      if (version === jumpRequest.current && mounted.current) setStatus(errorText(err, "This file is no longer in the catalog."));
    }
  }
  const actions = { client, onStatus: setStatus, onRefresh: workChanged, onUndoNotice, onViewJob: viewJob,
    onProtect: (file: FileRowDto) => buildRule({ axis: "protect", file }),
    onUnavailable: (id: DecimalId) => { setItem(current => current && "file_id" in current && current.file_id === id ? null : current); },
  };
  const detach = useDetachedWindows({
    onAdopted: () => setViewer(null),
    onReturned: state => { setViewerDocked(false); setViewer({ file: state.sequence[state.index], resume: state }); },
    onProtect: actions.onProtect, onViewJob: viewJob, onRefresh: workChanged,
  });
  /** Closes a viewer that covers the page. */
  function uncover() { if (!viewerDocked) setViewer(null); }
  async function openFileAs(how: FileClick, file: FileRowDto, sequence?: readonly FileRowDto[], setId?: DecimalId) {
    try {
      if (how === "pane") { uncover(); if (!browsing) navigate("discover"); inspect(file); }
      else if (how === "download") await downloadFile({ client, onStatus: setStatus }, file);
      else if (how === "window") {
        const opened = await detach({ ...filesAround(file, sequence), setId, end: "stop", position: takeOverPane(file.file_id) });
        if (!opened) { setStatus("The separate window did not open. Allow pop-ups for this address, then try again."); openViewer(file, sequence, setId); }
      } else { setViewerDocked(how === "corner"); openViewer(file, sequence, setId); }
    } catch (err) { setStatus(errorText(err, `Could not open ${fileName(file)}.`)); }
  }
  async function openSetAs(how: SetClick, set: SetTarget) {
    if (how === "pane") { uncover(); if (!browsing) navigate("discover"); inspectSet(set.set_id); }
    else if (how === "files") changeQuery({ ...query, branch: null, ast: { ...query.ast, projection: "files", scope: { scope: "set", value: set.set_id } } });
    else if (how === "viewer") {
      try {
        const { members } = await client.listSetMembers(set.set_id, set.content_type);
        if (members.length) openViewer(members[0], members, set.set_id); else setStatus("This set has no files to show.");
      } catch (err) { setStatus(errorText(err, "Could not load the files of this set.")); }
    }
  }
  /** The navigation leads to the whole list, and to the page of a part only from a page beside the lists. */
  function visit(next: WorkspaceSection) {
    if (LIBRARY_SECTIONS[next] || !opened.length || !isBrowseSection(next) || (!browsing && next === opened[0].from.section)) { navigate(next); return; }
    const { query: whole, view } = opened[0].from, library = LIBRARY_SECTIONS[next];
    leave(next); setSection(next);
    changeQuery(library && library !== whole.ast.content_type ? { ...whole, branch: null, ast: { ...whole.ast, content_type: library } } : whole);
    borrowPresentation(library ?? whole.ast.content_type, !library || library === whole.ast.content_type ? view : undefined);
  }
  function openedHead(): OpenedHead | undefined {
    const now = opened.at(-1);
    if (!now) return undefined;
    const siblings = beside.current.get(now)?.siblings ?? [], at = siblings.findIndex(part => part.row === now.row);
    const step = (part: Part | undefined) => part && { title: part.title, go: () => stepTo(part) };
    return { title: now.title, onBack: () => backTo(opened.length - 1), previous: at > 0 ? step(siblings[at - 1]) : undefined, next: at >= 0 ? step(siblings[at + 1]) : undefined, steps: siblings.length > 1,
      path: [{ label: WORKSPACE_SECTIONS.find(s => s.id === opened[0].from.section)!.title, go: () => backTo(0) }, ...opened.flatMap((part, depth) =>
        [...part.around.map(label => ({ label, go: undefined })), ...(depth < opened.length - 1 ? [{ label: part.title, go: () => backTo(depth + 1) }] : [])])] };
  }
  async function refreshConnections() {
    const say = (text: string) => { setStatus(text); setRefreshNote(text); };
    say("Refreshing the providers…");
    try { say(refreshedText(await client.refreshProviders())); }
    catch (err) { say(errorText(err, "Could not refresh the providers.")); }
    void transfers.refresh();
  }
  useDownloadNews(jobs, setStatus);
  useRefreshable("resource", transfers.refresh, autoLoad);
  const refresh = useViewRefresh(isBrowseSection(section), setStatus);
  const offline = switches.data?.switches.find(s => s.switch_key === "offline_mode");
  const paused = switches.data?.switches.find(s => s.switch_key === "pause_all");
  // Set mutations can return an identity before the next catalog page contains its metadata.
  const inspectedItem = item && "set_id" in item && !("file_id" in item) ?
    page.result?.items.find(r => "set_id" in r && r.set_id === item.set_id) ?? item : item;
  const browsing = isBrowseSection(section);
  const jobServices = useMemo(() => ({ ...listJobs, groupName: (id: DecimalId) => groups.data?.groups.find(group => group.group_id === id)?.group_name,
    onShowAll: () => navigateTo.current("jobs") }), [listJobs, groups.data]);
  const jobsError = "jobsError" in transfers && typeof transfers.jobsError === "string" ? transfers.jobsError : transfers.errors;
  const menuServices = { ...actions, clicks, onOpenPart: openPart, onOpenPartInNewTab: openPartInNewTab, onExportNzb: exportNzb, onBuildRule: buildRule, contentType: query.ast.content_type, onOpenFile: openFileAs, onOpenSet: openSetAs, onFilter: (expr: MemberExpr) => {
    uncover();
    changeQuery({ ...query, ast: { ...query.ast, member_selector: withFilter(query.ast.member_selector, expr) } });
    if (!browsing) navigate("discover");
  } };
  return <GroupNamesContext value={groupNames}><ListJobsProvider value={jobServices}><DownloadLocationProvider client={client} enabled={autoLoad}><BackgroundWorkProvider value={services}><RuleStartProvider value={buildRule}><CategoryQuestionProvider value={questions.ask}><ItemMenusProvider services={menuServices}><QueueSettingsContext value={qol}><AppShell section={section} onSectionChange={visit}
    workspaceTabs={<WorkspaceTabs tabs={tabs} activeId={activeTab.id} groups={groups.data?.groups ?? []} onSelect={setActiveTabId} onClose={closeTab} onCloseOthers={closeOtherTabs} onDuplicate={duplicateTabById} onNew={() => openSectionInNewTab(isBrowseSection(section) ? section : "discover")} canAdd={tabs.length < MAX_TABS} />}
    onOpenSectionInNewTab={openSectionInNewTab}
    onNewTab={() => openSectionInNewTab(isBrowseSection(section) ? section : "discover")}
    onCloseActiveTab={tabs.length > 1 ? () => closeTab(activeTab.id) : undefined}
    onCycleTab={tabs.length > 1 ? cycleTab : undefined}
    opened={browsing ? openedHead() : undefined} appearance={appearance} onAppearanceChange={onAppearanceChange} contentTypeCounts={listCounts.counts} countsState={listCounts.state}
    providers={providers.data?.providers ?? null} providersError={providers.error} jobsError={jobsError} jobs={jobs} jobsAtUtc={transfers.jobsAtUtc} downloadPace={downloadPace} writingSecs={transfers.writingSecs} listJobs={listJobs.active} hiddenCount={hidden.data?.files.length ?? null} reviewCount={reviewCount}
    offlineMode={offline?.enabled} pauseAll={paused?.enabled}
    switchPending={pendingSwitch !== null} onSwitch={toggleSwitch} onAppearance={() => settings("Appearance")} onClickSettings={() => settings("Browsing")}
    onProviders={() => settings("Providers")} onReconnect={() => void client.reconnectProviders().catch(err => setStatus(errorText(err, "Could not try again.")))} onRefreshProviders={() => void refreshConnections()} refreshNote={refreshNote} sessionMode={sessionMode}
    transfersStale={!!jobsError} compacting={compacting} searchPhrase={query.phrase} onSearch={text => {
      const { phrase, filter } = readSearch(text);
      changeQuery({ ...query, phrase, branch: null, ast: filter ? { ...query.ast, member_selector: addCondition(query.ast.member_selector, filter) } : query.ast });
    }} onSignOut={signOut}
    signingOut={signingOut} statusMessage={status} refresh={refresh} resultMessage={browsing ? resultStatus : ""} inspectorOpen={inspectorOpen} onInspectorChange={setInspectorOpen}
    pageAside={browsing ? <div className="page-tools" ref={setViewControlsSlot} /> : undefined}
    toolbar={browsing ? <div className="page-toolbar" ref={setToolbarBar} /> : undefined} topTools={browsing ? <div className="top-tools" ref={setToolbarTop} /> : undefined}
    scrollKey={browsing ? selectionQueryKey(query) + JSON.stringify(query.levels ?? []) + "/" + (page.pageNumber ?? 1) + "/" + opened.length : undefined} toolbarCollapsed={toolbarCollapsed} onToolbarCollapsedChange={setToolbarCollapsed}
    tray={<Tray>{questions.rows}
      {branchManifests.map(manifest => <BranchQuestion key={manifest.manifest_id} client={client} manifest={manifest}
        onStatus={setStatus} onRefresh={markCatalogUpdated} onDismiss={() => setBranchManifests(old => old.filter(item => item !== manifest))} />)}
      {!(section === "settings" && settingsTab === "Storage") && <OldPostRow {...oldPosts} onOpen={() => settings("Storage")} />}
      <NzbExportTray {...nzbExport} />{section !== "jobs" && <WorkRows {...background} onStatus={setStatus} />}</Tray>}
    overlays={<>
      {viewer && <MediaViewerDialog {...actions} {...viewer} sets={page.result?.items.filter((r): r is SetRowDto => "set_id" in r)}
        docked={viewerDocked} onDockedChange={setViewerDocked} onDetach={detach}
        onClose={() => setViewer(null)} onSessionCheck={checkMediaSession} />}
      {toast}
      <NzbDropTarget onFiles={files => { nzbIntake.addFiles(files); showTransfers("NZB"); }} />
    </>}
    drawer={<InspectorDrawer {...actions} open={inspectorOpen} item={inspectedItem} contentType={query.ast.content_type}
      showFileTypeIcons={appearance.showFileTypeIcons} onClose={() => setInspectorOpen(false)} onViewer={openViewer} onSessionCheck={checkMediaSession}
      onBrowseSet={id => browseScope({ scope: "set", value: id })} onInspectSet={inspectSet} setStart={setStart} onTransfers={viewJob} onViewCrawl={viewCrawl} onOpenQueue={openDownloads}
      groupName={query.ast.scope.scope === "group" ? groups.data?.groups.find(g => g.group_id === (query.ast.scope as {value: string}).value)?.group_name : undefined} />}>
    {section === "home" && <HomeView client={client} providers={providers} groups={groups} jobs={jobs} jobsAtUtc={transfers.jobsAtUtc} jobsError={jobsError}
      offlineMode={offline?.enabled} pauseAll={paused?.enabled} onNavigate={navigate} onViewJob={job => (isDownloadJob(job) ? viewJob : viewCrawl)(job.job_id)}
      onProviders={beginProviderSetup} onImportNzb={() => showTransfers("NZB")} />}
    {browsing && !(waitingForSettings && presentation === "threaded") && <BrowseView onBranchSelection={(selection, response) => {
      if (!("work" in response)) { offerBranch(selection, response); return; }
      pendingBranches.current.set(response.work.id, selection);
      // A terminal event may have overtaken the HTTP 202 response.
      finishBranch(background.find(response.work.id) ?? response.work);
    }} onClutterChange={hygiene?.enabled ? enabled => {
      setJobClutter(null);
      setSkipClutter(!enabled);
      setSelection(null); setItem(null); setInspectorOpen(false);
    } : undefined} {...actions} {...threadPreferences} {...{ query, page, presentation, inspectorOpen, contentTypeCounts, countsState, refresh }} catalogTick={facetRevision}
      showContentTabs={section === "discover" || mixed} start={listStart} onBack={() => backTo(opened.length - 1)} viewControlsSlot={viewControlsSlot}
      toolbar={{ bar: toolbarBar, top: toolbarTop, collapsed: toolbarCollapsed, onCollapsedChange: setToolbarCollapsed }}
      onQueryChange={changeQuery} onPageSize={size => { savePageSize(size); setPageSize(size); }} onPresentationChange={view => query.opened ? borrowPresentation(type, view) : choosePresentation(view)} groups={groups.data?.groups ?? []}
      providerCount={providers.data?.providers.filter(p => p.role !== "disabled").length ?? null} showFileTypeIcons={appearance.showFileTypeIcons}
      onToggleInspector={() => setInspectorOpen(!inspectorOpen)} onSaveSearch={() => navigate("saved")}
      onActiveItem={setItem} onInspect={inspect} onInspectSet={inspectSet}
      onPreview={openViewer} clicks={clicks} onOpenFile={openFileAs} onOpenSet={openSetAs} onFollowGroup={() => {
        navigate("groups");
        const scope = query.ast.scope;
        if (scope.scope === "group") setGroupDraft(groups.data?.groups.find(g => g.group_id === scope.value)?.group_name ?? "");
      }} onProviders={beginProviderSetup} onImportNzb={() => showTransfers("NZB")} onExportNzb={exportNzb} onManagePresets={() => showTransfers("Presets")}
      initialSelection={selected} onSelectionChange={(_, ids) => setSelection({ snapshot, ids })} />}
    {section === "groups" && <NewsgroupsView {...{ onGroupRemoved: refreshGroups }} client={client} groups={groups.data?.groups ?? null} providers={providers.data?.providers ?? null} jobs={jobs} onSettings={settings}
      error={[groups.error, providers.error].filter(Boolean).join(" ")} refresh={() => { void groups.refresh(); void providers.refresh(); }}
      initialGroup={groupDraft} initialProvider={groupProvider} onStatus={setStatus} onUndoNotice={onUndoNotice} onJobChanged={transfers.refresh} onBrowse={id => browseScope({ scope: "group", value: id })} onBrowseNewTab={id => browseScopeInNewTab({ scope: "group", value: id })} onProviders={beginProviderSetup}
      jobsError={transfers.jobsError} jobsStale={transfers.jobsStale} jobsBusy={transfers.busy} reconcileJob={transfers.reconcileJob} focusJob={focusJob} />}
    {section === "saved" && <SavedViewsPanel {...threadPreferences} {...{client, query, presentation, contentTypeCounts}} onLoad={(ast, layout, threadConfig?: string | ThreadLevelSpec[] | null, phrase = "") => {
      const levels = readThreadLevels(threadConfig);
      if (levels) threadPreferences.onThreadLevelsChange(levels);
      changeQuery({ ast: { ...ast, page_size: savedViewPageSize(ast.page_size, pageSize) }, phrase, branch: null }); borrowPresentation(ast.content_type, layout); navigate("discover");
    }} onLoadNewTab={(ast, layout, threadConfig?: string | ThreadLevelSpec[] | null, phrase = "") => {
      const levels = readThreadLevels(threadConfig);
      if (levels) threadPreferences.onThreadLevelsChange(levels);
      openInNewTab({
        section: "discover",
        query: { ast: { ...ast, page_size: savedViewPageSize(ast.page_size, pageSize) }, phrase, branch: null, ...(baseQuery.collapse_archives && { collapse_archives: true }) },
        borrowedViews: layout ? { [ast.content_type]: layout } : {},
        jobClutter: null,
        inspectorOpen: false,
        item: null,
        selection: null,
        listStart: undefined,
        customTitle: undefined,
      });
    }} onJump={jump} onJumpNewTab={bookmark => {
      if (bookmark.target_kind === "set") browseScopeInNewTab({ scope: "set", value: bookmark.target_id });
      else void jump(bookmark);
    }} watchRevision={watchRevision} onWatchesChanged={() => void refreshWatches()} onStatus={setStatus}
      onOpenFile={id => void openFile(id)} />}
    {section === "downloads" && <TransfersView client={client} tab={transferTab}
      setTab={tab => { setFocusJob(null); setTransferTab(tab); }} inventory={transfers} figures={downloadFigures} nzbIntake={nzbIntake} focusJob={focusJob}
      selectedFileIds={query.ast.projection === "files" ? [...selected] : []}
      onCatalogChanged={catalogChanged} onStatus={setStatus} onBrowseGroup={(id, type) => browseScope({ scope: "group", value: id }, type)} />}
    {section === "jobs" && <JobsView work={background} client={client} onOpen={job => openListJob(job, false)} onOpenNewTab={job => openListJob(job, true)} onStatus={setStatus} onOpenFile={id => void openFile(id)}
      onSettings={() => { setSettingsTab("Automation"); navigate("settings"); }} />}
    {section === "rules" && <RulesReviewView key={ruleStart?.key} client={client} start={ruleStart?.start} desk={ruleDesk} onReturn={() => navigate("rules")} onChanged={catalogChanged} {...{hidden, onUndoNotice}} groups={groups.data?.groups} />}
    {section === "about" && <AboutView client={client} />}
    {section === "settings" && <SettingsView qol={qol.supported ? qol : undefined} onGroups={() => navigate("groups")} onJobs={() => navigate("jobs")} usageRevision={usageRevision} clicks={clicks} onClicksChange={saveClicks} views={views} onViewsChange={next => { borrowPresentation(query.ast.content_type); saveViews(next); }} {...{client, appearance, onAppearanceChange, providers, switches, pendingSwitch}}
      onProviderCreated={providerSetup ? id => { navigate("groups"); setGroupProvider(id); } : undefined}
      tab={settingsTab} setTab={setSettingsTab} onSwitch={toggleSwitch} groups={groups.data?.groups ?? []}
      onCatalogChanged={() => { catalogChanged(); void switches.refresh(); void groups.refresh(); void providers.refresh(); }} />}
  </AppShell></QueueSettingsContext></ItemMenusProvider></CategoryQuestionProvider></RuleStartProvider></BackgroundWorkProvider></DownloadLocationProvider></ListJobsProvider></GroupNamesContext>;
}
