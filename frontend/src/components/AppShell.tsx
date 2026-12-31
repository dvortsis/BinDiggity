import { useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode } from "react";
import type { ContentType, DurableJobDto, ProviderDto } from "../contracts";
import { resolvePaletteTokens, SKINS, type AppearancePreferences, type SkinId } from "../skins";
import { ThemeOptions } from "./ThemesSettings";
import { CompassIcon, GroupsIcon, SavedViewsIcon, QueueIcon, DownloadIcon, RulesIcon, SettingsIcon, SearchIcon,
  PanelLeftIcon, PaletteIcon, LogOutIcon, HomeIcon, ImageIcon, VideoIcon, ArchiveIcon, BellIcon, UserIcon,
  ChevronDownIcon, ChevronLeftIcon, ChevronUpIcon, CloseIcon, CheckCircleIcon, AlertIcon, InfoIcon, KeyboardIcon, PlusIcon, RefreshIcon, NzbIcon, JobsIcon } from "./Icons";
import { CommandPalette, type PaletteCommand } from "./CommandPalette";
import { usePageMenu } from "./contextMenu";
import { shellEntries } from "./placeMenus";
import type { ViewRefresh } from "./viewRefresh";
import { KeepPlace } from "./KeepPlace";
import { JumpButtons } from "./JumpButtons";
import { isDownloadJob } from "./JobList";
import { runningByGroup, summarizeCrawls } from "./crawlProgress";
import { CrawlSpeedContext, speedText, useCrawlSpeed } from "./crawlSpeed";
import { CrawlPaceContext, useCrawlPace } from "./crawlLeft";
import { CrawlFinds, SpeedLine } from "./CrawlStatus";
import { lostProviders, outageText } from "./connection";
import { clearRecentSearches, recentSearches, rememberSearch } from "./recentSearches";
import { readSearch } from "./filterSyntax";
import { shortCount, typeCount, typeCountTip, type CountsState } from "./format";
import { tip, off } from "./tip";
import { ResizeHandle } from "./ResizeHandle";
import { parseSize, useStored } from "./stored";
import { ShortcutsDialog, useSingleCharacterShortcuts } from "./ShortcutsDialog";
import { editableTarget, ignoreKey, openPopover, useMediaQuery, MODAL_SELECTOR } from "./interaction";
import { ValueName } from "./GroupName";

/** The logo for each kind of skin. On a dark bar it has a white edge like a sticker. On a light one that edge would only be a thin line around it. */
const LOGOS = {
  dark: [["default", "horizontal", 520, 168], ["retro", "retro-horizontal", 520, 174], ["word", "wordmark", 400, 140]],
  light: [["default", "horizontal-light", 520, 158], ["retro", "retro-horizontal-light", 520, 177], ["word", "wordmark-light", 400, 128]],
} as const;

export type WorkspaceSection = "home" | "discover" | "groups" | "photos" | "videos" | "archives" | "nzb" | "saved" |
  "queue" | "downloads" | "jobs" | "rules" | "settings" | "about";
type Icon = typeof HomeIcon;
export interface SectionDefinition {
  id: WorkspaceSection; label: string; title: string; subtitle: string; icon: Icon; group: 0 | 1 | 2; shortcut?: string;
}
// Rail order. Alt+number shortcuts follow the order of the sections that carry one.
export const WORKSPACE_SECTIONS: readonly SectionDefinition[] = [
  { id: "home", label: "Home", title: "Home", subtitle: "What is new, what is running and what needs you.", icon: HomeIcon, group: 0, shortcut: "Alt+1" },
  { id: "discover", label: "Discover", title: "Discover", subtitle: "Find, preview and download files from your newsgroups.", icon: CompassIcon, group: 0, shortcut: "Alt+2" },
  { id: "photos", label: "Photos", title: "Photos", subtitle: "All photos in the chosen groups.", icon: ImageIcon, group: 0 },
  { id: "videos", label: "Videos", title: "Videos", subtitle: "All videos in the chosen groups.", icon: VideoIcon, group: 0 },
  { id: "archives", label: "Archives", title: "Archives", subtitle: "All archives in the chosen groups.", icon: ArchiveIcon, group: 0 },
  { id: "nzb", label: "NZB", title: "NZB", subtitle: "All .nzb files that were posted in the chosen groups.", icon: NzbIcon, group: 0 },
  { id: "saved", label: "Saved views", title: "Saved views", subtitle: "Saved searches, bookmarks and watches.", icon: SavedViewsIcon, group: 0, shortcut: "Alt+3" },
  { id: "groups", label: "Groups", title: "Groups", subtitle: "Your newsgroups, what they hold and how their crawls are doing.", icon: GroupsIcon, group: 1, shortcut: "Alt+4" },
  { id: "downloads", label: "Downloads", title: "Downloads", subtitle: "Active and saved downloads, NZB import and export, and presets.", icon: DownloadIcon, group: 1, shortcut: "Alt+5" },
  { id: "jobs", label: "Jobs", title: "Jobs", subtitle: "Long lists that are being sorted, grouped or counted, and other long work.", icon: JobsIcon, group: 1 },
  { id: "rules", label: "Rules", title: "Rules & review", subtitle: "Files you hid, blocked or protected, and the rules that do it.", icon: RulesIcon, group: 2, shortcut: "Alt+6" },
  { id: "settings", label: "Settings", title: "Settings", subtitle: "Appearance, providers, automation, storage and shortcuts.", icon: SettingsIcon, group: 2, shortcut: "Alt+7" },
  { id: "about", label: "About", title: "About", subtitle: "The version you run, and where to find the project.", icon: InfoIcon, group: 2 },
];
const SHORTCUT_SECTIONS = WORKSPACE_SECTIONS.filter(s => s.shortcut);
export const LIBRARY_SECTIONS: Partial<Record<WorkspaceSection, ContentType>> = { photos: "photos", videos: "videos", archives: "archives", nzb: "nzb" };
export function isBrowseSection(section: WorkspaceSection) { return section === "discover" || section in LIBRARY_SECTIONS; }
export function isTransferSection(section: WorkspaceSection) { return section === "downloads"; }

/** The head of a page that shows a part of a list. */
export interface OpenedHead {
  title: string;
  /** Where the part belongs, from the outside in. Those with `go` can be opened again. */
  path: readonly { label: string; go?: () => void }[];
  onBack: () => void;
  /** Whether there are groups beside it, and the ones next to it. */
  steps: boolean;
  previous?: { title: string; go: () => void };
  next?: { title: string; go: () => void };
}

export interface AppShellProps {
  /** In-app workspace tabs rendered above the main area when more than one tab is open. */
  workspaceTabs?: ReactNode;
  /** Opens a workspace section in a new tab (middle-click / Ctrl+click / context menu). */
  onOpenSectionInNewTab?: (section: WorkspaceSection) => void;
  /** Opens a new workspace tab (Command Palette / keyboard shortcut). */
  onNewTab?: () => void;
  /** Closes the active workspace tab when more than one tab is open. */
  onCloseActiveTab?: () => void;
  /** Cycles through open workspace tabs. */
  onCycleTab?: (delta: 1 | -1) => void;
  /** Takes the place of the page title. */
  opened?: OpenedHead;
  section: WorkspaceSection;
  onSectionChange: (section: WorkspaceSection) => void;
  appearance: AppearancePreferences;
  onAppearanceChange: (patch: Partial<AppearancePreferences>) => void;
  providers: readonly ProviderDto[] | null;
  providersError?: string;
  jobsError?: string;
  jobs: readonly DurableJobDto[] | null;
  /** The server's time when it listed the jobs. */
  jobsAtUtc?: number | null;
  /** The speed of the running downloads and the time they still take. */
  downloadPace?: string;
  /** How long one write to the catalog has kept all others waiting. */
  writingSecs?: number;
  /** Long lists that are being made or wait for their turn. */
  listJobs?: number;
  hiddenCount: number | null;
  /** Unreviewed files found by watches. */
  reviewCount?: number | null;
  contentTypeCounts?: Partial<Record<ContentType, number>>;
  countsState?: CountsState;
  offlineMode?: boolean;
  pauseAll?: boolean;
  switchPending: boolean;
  transfersStale: boolean;
  /** Percent of the catalog that is compacted, while that is going on. */
  compacting?: number | null;
  sessionMode?: "loopback" | "docker" | null;
  /** Reads what the page shows again. */
  refresh?: ViewRefresh;
  onAppearance: () => void;
  onClickSettings?: () => void;
  onProviders: () => void;
  /** Tries providers that cannot be reached at once. */
  onReconnect?: () => void;
  /** Gives up all connections and starts the network jobs again. */
  onRefreshProviders?: () => void;
  /** How that goes, for as long as it is news. */
  refreshNote?: string;
  onSwitch: (key: "offline_mode" | "pause_all", enabled: boolean) => void;
  onSearch: (literal: string) => void;
  searchPhrase: string;
  onSignOut?: () => void;
  signingOut?: boolean;
  statusMessage: string;
  /** What the result list shows. It is announced, but it is not an event worth a place in the footer. */
  resultMessage?: string;
  inspectorOpen: boolean;
  onInspectorChange: (open: boolean) => void;
  pageAside?: ReactNode;
  /** The menu bar of the page. It stays in view while the results scroll. */
  toolbar?: ReactNode;
  /** The same menus as icons in the bar at the very top, while the menu bar is collapsed. */
  topTools?: ReactNode;
  toolbarCollapsed?: boolean;
  /** Names the list on the page. Another list begins at its top, and a return to the same one finds its place. */
  scrollKey?: string;
  onToolbarCollapsedChange?: (collapsed: boolean) => void;
  drawer?: ReactNode;
  overlays?: ReactNode;
  /** Work that goes on in the background, above the footer. */
  tray?: ReactNode;
  children: ReactNode;
}

interface ActivityEntry { id: number; text: string; at: Date }

// Session-local record of status announcements. It is a UI observation, not a server notification feed.
function useActivityLog(message: string) {
  const [entries, setEntries] = useState<ActivityEntry[]>([]);
  const [unread, setUnread] = useState(0);
  const next = useRef(0);
  useEffect(() => {
    if (!message) return;
    setEntries(list => [{ id: ++next.current, text: message, at: new Date() }, ...list].slice(0, 30));
    setUnread(n => n + 1);
  }, [message]);
  return { entries, unread, markRead: () => setUnread(0) };
}

function plural(n: number, word: string) { return `${n.toLocaleString()} ${word}${n === 1 ? "" : "s"}`; }

/** The preview pane keeps this width, and leaves the results at least this much. `layout.css` holds the same numbers. */
const PANE_MIN = 300, RESULTS_MIN = 480, PAGE_EDGE = 48;
const shellRight = (handle: HTMLElement) => handle.parentElement!.getBoundingClientRect().right;
function paneLimits(handle: HTMLElement) {
  const shell = handle.parentElement!;
  const overlay = shell.dataset.inspectorOverlay === "true";
  const beside = overlay ? PAGE_EDGE : RESULTS_MIN + (shell.querySelector<HTMLElement>(".nav-rail")?.offsetWidth ?? 0);
  return [PANE_MIN, Math.max(PANE_MIN, shell.clientWidth - beside)] as const;
}

/** Tells the style sheet how high the fixed menu bar is, and whether results have scrolled below it. */
function usePageBar(main: React.RefObject<HTMLElement | null>, bar: React.RefObject<HTMLElement | null>) {
  useLayoutEffect(() => {
    const scroller = main.current!, element = bar.current!;
    const measure = () => {
      scroller.style.setProperty("--page-bar-height", element.offsetHeight + "px");
      scroller.style.setProperty("--page-title-height", (element.querySelector<HTMLElement>(".page-header")?.offsetHeight ?? 0) + "px");
    };
    const scrolled = () => { scroller.toggleAttribute("data-scrolled", scroller.scrollTop > 0); };
    measure(); scrolled();
    scroller.addEventListener("scroll", scrolled, { passive: true });
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(measure);
    observer?.observe(element);
    return () => { scroller.removeEventListener("scroll", scrolled); observer?.disconnect(); };
  }, [main, bar]);
}

const RETURN_FRAMES = 20;

/** Lists whose place is remembered, such as the one from before a filter. */
const PLACES = 20;

/** Remembers how far each of the last lists was scrolled, for when the reader comes back to it. */
function useScrollPlace(main: React.RefObject<HTMLElement | null>, key: string, results: boolean) {
  const places = useRef(new Map<string, number>());
  useLayoutEffect(() => {
    const scroller = main.current!;
    const top = results && places.current.get(key) || 0;
    scroller.scrollTop = top;
    if (!results) return;
    const keep = (top: number) => {
      places.current.delete(key);
      places.current.set(key, top);
      for (const old of places.current.keys()) if (places.current.size > PLACES) places.current.delete(old);
    };
    keep(top);
    // A long list first guesses its height and measures it as it is drawn, so the place may not exist yet.
    let frames = top ? RETURN_FRAMES : 0, frame = 0;
    const settle = () => {
      if (Math.abs(scroller.scrollTop - top) > 1) scroller.scrollTop = top;
      frame = --frames > 0 ? requestAnimationFrame(settle) : 0;
    };
    if (frames) frame = requestAnimationFrame(settle);
    const remember = () => { if (!frame) keep(scroller.scrollTop); };
    const stop = () => { cancelAnimationFrame(frame); frame = 0; };
    scroller.addEventListener("scroll", remember, { passive: true });
    for (const type of ["wheel", "pointerdown", "keydown"]) scroller.addEventListener(type, stop, { passive: true });
    return () => {
      stop();
      scroller.removeEventListener("scroll", remember);
      for (const type of ["wheel", "pointerdown", "keydown"]) scroller.removeEventListener(type, stop);
    };
  }, [main, key, results]);
}

/** A crawl without news for this long gets a notice. */
const STUCK_MINUTES = 3;
/** The server starts it again after this long. */
const RESTART_MINUTES = 10;

export function AppShell(props: AppShellProps) {
  const { section, opened, onSectionChange, appearance, onAppearanceChange, onInspectorChange } = props;
  const light = resolvePaletteTokens(appearance.skin, appearance.palette).scheme === "light";
  // "auto" follows the window width; the toggle records an explicit choice that overrides it.
  const [railPreference, setRailPreference] = useState<"auto" | "expanded" | "collapsed">("auto");
  const [searchText, setSearchText] = useState(props.searchPhrase);
  useEffect(() => setSearchText(props.searchPhrase), [props.searchPhrase]);
  const [railOpen, setRailOpen] = useState(false);
  const [dialog, setDialog] = useState<"commands" | "search" | "shortcuts" | null>(null);
  const singleChar = useSingleCharacterShortcuts();
  const rail = useRef<HTMLElement>(null);
  const mobileButton = useRef<HTMLButtonElement>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const sessionId = useId();
  const activityId = useId();
  const activity = useActivityLog(props.statusMessage);
  const browsing = isBrowseSection(section);
  const inspector = browsing && props.inspectorOpen;
  const overlayWidth = useMediaQuery("(width < 1100px)");
  const autoCompact = useMediaQuery("(768px <= width < 1200px)");
  // Dock the inspector only while the results column keeps roughly 760px beside it.
  const tightWithRail = useMediaQuery("(width < 1440px)");
  const tightCollapsed = useMediaQuery("(width < 1240px)");
  const narrow = useMediaQuery("(width < 768px)");
  const collapsed = railPreference === "auto" ? autoCompact : railPreference === "collapsed";
  const [summaryOpen, setSummaryOpen] = useState(false);
  const main = useRef<HTMLElement>(null);
  const pageBar = useRef<HTMLDivElement>(null);
  const collapsedBar = !!props.toolbar && !!props.toolbarCollapsed;
  usePageBar(main, pageBar);
  useScrollPlace(main, props.scrollKey ?? section, browsing);
  // Null follows the window width.
  const [paneWidth, setPaneWidth] = useStored("bindiggity.previewPaneWidth", parseSize);
  const inspectorOverlay = inspector && (overlayWidth || (collapsed ? tightCollapsed : tightWithRail)) && !railOpen;
  const covered = railOpen || inspectorOverlay;
  const current = WORKSPACE_SECTIONS.find(s => s.id === section)!;
  // The queue holds files. Crawls and the sets made from them belong to Groups.
  const queueJobs = useMemo(() => props.jobs?.filter(isDownloadJob), [props.jobs]);
  const activeJobs = queueJobs?.filter(job => job.state === "running" || job.state === "queued").length;
  const crawl = useMemo(() => summarizeCrawls(props.jobs, props.jobsAtUtc), [props.jobs, props.jobsAtUtc]);
  const crawls = useMemo(() => runningByGroup(props.jobs ?? []).map(({ name, jobs }) => {
    const { percent, done } = summarizeCrawls(jobs);
    return { name, percent: percent === null ? `${shortCount(done)} headers` : `${percent}%` };
  }), [props.jobs]);
  const writingMinutes = Math.floor((props.writingSecs ?? 0) / 60);
  const speed = useCrawlSpeed(props.jobs);
  const pace = useCrawlPace(props.jobs);
  const enabledProviders = props.providers?.filter(p => p.role !== "disabled").length ?? 0;
  // Nothing is tried in offline mode or while all work is paused.
  const lost = props.offlineMode || props.pauseAll ? [] : lostProviders(props.providers);
  const providersHealthy = !!props.providers && enabledProviders > 0 && props.offlineMode === false && !lost.length;
  const primaryProvider = props.providers?.find(p => p.role === "primary") ?? props.providers?.find(p => p.role !== "disabled");
  const jobCount = (state: DurableJobDto["state"]) => queueJobs?.filter(job => job.state === state).length ?? 0;
  const downloading = jobCount("running") > 0;
  const providerDetail = props.providers === null ? (props.providersError ? "Providers unavailable" : "Loading providers")
    : lost.length ? lost.length === 1 ? `No connection to ${lost[0].name}` : `No connection to ${lost.length} providers`
    : props.providers.length ? `${props.offlineMode ? "Offline · " : ""}${enabledProviders} of ${props.providers.length} enabled` : "No provider configured";
  const headersText = (count: (n: number) => string) => crawl.total !== null ? `${count(crawl.done)} of ${count(crawl.total)}` : crawl.done ? count(crawl.done) : "";
  const crawlHeaders = headersText(n => n.toLocaleString());
  const crawlState = props.jobsError ? "Crawls unavailable" : props.jobs === null ? "Loading crawls" : !crawl.running ? crawl.waitingForProvider && !props.pauseAll ? "Waiting for the provider" : "Crawls idle"
    : crawl.quietMinutes ? `No news for ${crawl.quietMinutes} min`
    : speed.now !== null ? speedText(speed.now) : crawl.done ? "Measuring speed" : "Starting";
  const crawlExtras = props.jobsError || !props.jobs ? [] : [crawl.groups > 1 && `${crawl.groups} groups`,
    crawl.queued > 0 && `${crawl.queued.toLocaleString()} queued${props.pauseAll ? " · paused" : ""}`].filter(Boolean);
  const crawlRates = speed.points.map(point => point.rate);
  const speedRange = crawl.running > 0 && crawlRates.length > 1
    && `${speedText(Math.min(...crawlRates))} to ${speedText(Math.max(...crawlRates))}`;
  const pageTitle = [crawl.percent !== null && `${crawl.percent}%`, opened?.title ?? current.title, "BinDiggity"].filter(Boolean).join(" · ");
  useEffect(() => { document.title = pageTitle; }, [pageTitle]);
  const sessionLabel = props.sessionMode === "docker" ? "Docker session" : "Local session";

  const navigate = useCallback((id: WorkspaceSection) => {
    setRailOpen(false);
    onSectionChange(id);
    requestAnimationFrame(() => heading.current?.focus({ preventScroll: true }));
  }, [onSectionChange]);
  const shownSection = useRef(section);
  useLayoutEffect(() => {
    // Not on the first page: nobody has moved yet, and the ring around the title would only puzzle.
    if (shownSection.current !== section) heading.current?.focus({ preventScroll: true });
    shownSection.current = section;
  }, [section]);
  const openedDepth = opened?.path.length ?? 0;
  const headed = useRef(openedDepth);
  useLayoutEffect(() => {
    // The button to the next group keeps the focus until there is none.
    const lost = document.activeElement === document.body || document.activeElement?.matches(":disabled");
    if (openedDepth && (headed.current !== openedDepth || lost)) heading.current?.focus({ preventScroll: true });
    headed.current = openedDepth;
  }, [openedDepth, opened?.title]);
  const closeRail = useCallback(() => {
    setRailOpen(false);
    requestAnimationFrame(() => {
      const trigger = mobileButton.current;
      if (trigger?.isConnected && !trigger.closest("[inert], [hidden]")) trigger.focus();
      if (document.activeElement !== trigger) heading.current?.focus({ preventScroll: true });
    });
  }, []);
  function toggleRail() {
    if (narrow) {
      if (railOpen) closeRail();
      else { onInspectorChange(false); setRailOpen(true); }
    } else setRailPreference(collapsed ? "expanded" : "collapsed");
  }
  function toggleToolbar() { props.onToolbarCollapsedChange?.(!props.toolbarCollapsed); }
  const wasCollapsed = useRef(collapsedBar);
  useLayoutEffect(() => {
    // The button that was used is gone. The one that undoes it takes the focus.
    if (wasCollapsed.current !== collapsedBar && document.activeElement === document.body) {
      document.querySelector<HTMLElement>("[data-toolbar-toggle]")?.focus();
    }
    wasCollapsed.current = collapsedBar;
  }, [collapsedBar]);
  useEffect(() => {
    if (!railOpen) return;
    if (!narrow) { setRailOpen(false); return; }
    rail.current?.querySelector<HTMLButtonElement>('[aria-current="page"]')?.focus();
  }, [railOpen, narrow]);

  useEffect(() => {
    function shortcut(e: KeyboardEvent) {
      const sectionShortcut = e.altKey && !e.ctrlKey && !e.shiftKey && new RegExp(`^[1-${SHORTCUT_SECTIONS.length}]$`).test(e.key);
      if (ignoreKey(e, sectionShortcut) || document.querySelector(MODAL_SELECTOR) || dialog) return;
      if (openPopover()) return;
      const plain = !e.ctrlKey && !e.altKey;
      if (railOpen && e.key === "Escape" && plain) closeRail();
      else if (inspectorOverlay && e.key === "Escape" && plain) onInspectorChange(false);
      else if (e.ctrlKey && !e.altKey && !e.shiftKey && e.key.toLowerCase() === "k") {
        setRailOpen(false); setDialog("commands");
      } else if (e.altKey && !e.ctrlKey && !e.shiftKey && e.key.toLowerCase() === "t" && props.onNewTab) {
        props.onNewTab();
      } else if (e.altKey && !e.ctrlKey && !e.shiftKey && e.key.toLowerCase() === "w" && props.onCloseActiveTab) {
        props.onCloseActiveTab();
      } else if (e.altKey && !e.ctrlKey && !e.shiftKey && e.key === "PageDown" && props.onCycleTab) {
        props.onCycleTab(1);
      } else if (e.altKey && !e.ctrlKey && !e.shiftKey && e.key === "PageUp" && props.onCycleTab) {
        props.onCycleTab(-1);
      } else if (sectionShortcut) {
        navigate(SHORTCUT_SECTIONS[Number(e.key) - 1].id);
      } else if (plain && singleChar && !editableTarget(e.target)) {
        if (e.key === "[" && !e.shiftKey) toggleRail();
        else if (railOpen) return;
        else if (e.key === "/" && !e.shiftKey) setDialog("search");
        else if (e.key === "?") setDialog("shortcuts");
        else if (browsing && e.key === "i" && !e.shiftKey) onInspectorChange(!inspector);
        else if (e.key === "r" && !e.shiftKey && refresh) refresh.refresh();
        else if (props.toolbar && e.key === "t" && !e.shiftKey) toggleToolbar();
        else return;
      } else return;
      e.preventDefault();
    }
    document.addEventListener("keydown", shortcut);
    return () => document.removeEventListener("keydown", shortcut);
  });

  function search(literal: string) {
    rememberSearch(literal);
    if (!browsing) navigate("discover");
    props.onSearch(literal);
    // It is a filter now, with a chip of its own. Left here, a changed text would be added to it.
    if (readSearch(literal).filter) setSearchText("");
  }
  const recent = dialog === "commands" || dialog === "search" ? recentSearches() : [];
  const recentCommands: PaletteCommand[] = recent.map(text => ({ label: `Search again for “${text}”`, kind: "Recent search", icon: SearchIcon, run: () => search(text) }));
  if (recent.length) recentCommands.push({ label: "Clear recent searches", kind: "Action", icon: CloseIcon, run: clearRecentSearches });
  const commands: PaletteCommand[] = [
    ...WORKSPACE_SECTIONS.map(s => ({ label: s.label, kind: "Page", icon: s.icon, shortcut: s.shortcut, keywords: [s.title, s.shortcut, s.id === "downloads" && "queue"].filter(Boolean).join(" "), run: () => navigate(s.id) })),
    ...(props.onNewTab ? [{ label: "New tab", kind: "Action", icon: PlusIcon, shortcut: "Alt+T", keywords: "open workspace tab", run: props.onNewTab }] : []),
    { label: "Search files", kind: "Search", icon: SearchIcon, shortcut: "/", run: () => setDialog("search") },
    ...SKINS.map(s => ({ label: s.name + " skin", kind: "Skin", icon: PaletteIcon, keywords: s.id, run: () => onAppearanceChange({ skin: s.id }) })),
    ...(["skin-light", "skin-dark"] as const).map(palette => ({ label: palette === "skin-light" ? "Light colors" : "Dark colors", kind: "Colors", icon: PaletteIcon, keywords: palette + " theme mode", run: () => onAppearanceChange({ palette }) })),
    { label: props.offlineMode ? "Turn off offline mode" : "Turn on offline mode", kind: "Action", icon: SettingsIcon, disabled: props.offlineMode === undefined || props.switchPending, run: () => props.onSwitch("offline_mode", !props.offlineMode) },
    { label: props.pauseAll ? "Resume all work" : "Pause all work", kind: "Action", icon: SettingsIcon, disabled: props.pauseAll === undefined || props.switchPending, run: () => props.onSwitch("pause_all", !props.pauseAll) },
    ...(props.refresh && section !== "settings" && section !== "about" ? [{ label: "Refresh this page", kind: "Action", icon: RefreshIcon, shortcut: "r", keywords: "reload list update", run: props.refresh.refresh }] : []),
    { label: "Reload BinDiggity", kind: "Action", icon: RefreshIcon, keywords: "restart window", run: () => window.location.reload() },
    ...(props.onRefreshProviders ? [{ label: "Refresh providers", kind: "Action", icon: RefreshIcon, keywords: "reconnect stuck connections usenet crawl", run: props.onRefreshProviders }] : []),
    { label: "Show or hide the navigation", kind: "Action", icon: PanelLeftIcon, shortcut: "[", run: toggleRail },
    { label: "Show or hide the details panel", kind: "Action", icon: PanelLeftIcon, shortcut: "i", keywords: "inspector", run: () => { if (!browsing) navigate("discover"); onInspectorChange(!inspector); } },
    ...(props.toolbar ? [{ label: collapsedBar ? "Show the full menu bar" : "Collapse the menu bar", kind: "Action", icon: collapsedBar ? ChevronDownIcon : ChevronUpIcon, shortcut: "t", keywords: "toolbar filters icons", run: toggleToolbar }] : []),
    { label: "Keyboard shortcuts", kind: "Help", icon: KeyboardIcon, shortcut: "?", run: () => setDialog("shortcuts") },
  ];
  // Settings hold values that are being typed, and About never changes.
  const refresh = section === "settings" || section === "about" ? undefined : props.refresh;
  usePageMenu(target => shellEntries(target, {
    section, browsing, singleChar, refresh, wideRail: narrow ? null : !collapsed, onToggleRail: toggleRail,
    fullBar: props.toolbar ? !collapsedBar : null, onToggleBar: toggleToolbar,
    offlineMode: props.offlineMode, pauseAll: props.pauseAll, switchPending: props.switchPending, onSwitch: props.onSwitch,
    pageOf: button => {
      const page = WORKSPACE_SECTIONS.find(s => s.label === button.getAttribute("aria-label"));
      return page ? { label: page.label, current: page.id === section, open: () => navigate(page.id),
        openInNewTab: props.onOpenSectionInNewTab ? () => props.onOpenSectionInNewTab!(page.id) : undefined } : null;
    },
    onSearch: () => setDialog("search"), onCommands: () => setDialog("commands"), onShortcuts: () => setDialog("shortcuts"),
    onAppearance: props.onAppearance, onProviders: props.onProviders, onRefreshProviders: enabledProviders > 0 ? props.onRefreshProviders : undefined,
    onNavigate: navigate, onClickSettings: props.onClickSettings,
  }), true);
  function railButton(s: SectionDefinition) {
    const library = LIBRARY_SECTIONS[s.id];
    const count = library ? props.contentTypeCounts?.[library] :
      s.id === "downloads" ? activeJobs : s.id === "jobs" ? props.listJobs ?? 0 : s.id === "rules" ? props.hiddenCount : s.id === "saved" ? props.reviewCount ?? null : null;
    const shown = library ? typeCount(props.contentTypeCounts?.[library], props.countsState) : count ? shortCount(count) : null;
    const exact = library ? typeCountTip(props.contentTypeCounts?.[library], props.countsState)
      : !!count && (s.id === "rules" ? plural(count, "hidden file") : s.id === "saved" ? `${plural(count, "new file")} from your watches` : s.id === "jobs" ? `${plural(count, "list")} running or waiting` : `${plural(count, "download")} running or waiting`);
    const showCount = appearance.showItemCounts && shown !== null;
    return <button key={s.id} type="button" aria-label={s.label} aria-description={showCount
        ? shown === "…" ? "Counting files" : shown + (library ? " matching files" : s.id === "rules" ? " hidden files" : " active or queued jobs") : undefined}
      aria-current={section === s.id ? "page" : undefined} title={tip(s.label, exact, s.shortcut && ["Shortcut", s.shortcut])}
      aria-keyshortcuts={s.shortcut}
      onClick={e => {
        if ((e.ctrlKey || e.metaKey) && props.onOpenSectionInNewTab) { e.preventDefault(); props.onOpenSectionInNewTab(s.id); }
        else navigate(s.id);
      }}
      onAuxClick={e => {
        if (e.button === 1 && props.onOpenSectionInNewTab) { e.preventDefault(); props.onOpenSectionInNewTab(s.id); }
      }}><s.icon /><span className="rail-label">{s.label}</span>
      {showCount && <span className="rail-count" data-attention={!library || undefined}>{shown}</span>}</button>;
  }
  return <div className="app-shell" data-rail-collapsed={collapsed} data-rail-open={railOpen} data-inspector-open={inspector}
    data-inspector-overlay={inspectorOverlay} data-toolbar-collapsed={collapsedBar || undefined}
    data-pane-sized={paneWidth !== null || undefined} style={paneWidth === null ? undefined : { "--pane-width": paneWidth + "px" } as CSSProperties}>
    <a className="skip-link" href="#main-results" inert={covered}>Skip to results</a>
    {railOpen && <div className="rail-backdrop" onClick={closeRail} />}
    {inspectorOverlay && <div className="inspector-backdrop" onClick={() => onInspectorChange(false)} />}
    <header className="top-bar" inert={covered}>
      <button type="button" className="mobile-nav" ref={mobileButton} aria-label="Open navigation" aria-expanded={railOpen}
        onClick={toggleRail}><PanelLeftIcon /></button>
      <div className="brand" role="img" aria-label="BinDiggity" title="BinDiggity">
        {LOGOS[light ? "light" : "dark"].map(([kind, file, width, height]) =>
          <img key={kind} className={"brand-logo brand-logo-" + kind} src={`/branding/logos/${file}.webp`} alt="" width={width} height={height} />)}
        <img className="brand-mark" src="/branding/favicons/favicon-192.png" alt="" width="44" height="44" />
      </div>
      <form className="catalog-search" role="search" onSubmit={e => { e.preventDefault(); search(searchText.trim()); }}>
        <button type="submit" aria-label="Search catalog"><SearchIcon size={18} /></button>
        <input type="search" aria-label="Search" value={searchText} onChange={e => setSearchText(e.target.value)}
          placeholder={narrow ? "Search" : "Search files and senders"} />
        <button type="button" className="kbd-chip" aria-label="Search or run a command" onClick={() => setDialog("commands")} title="Command palette (Ctrl+K)"><kbd className="kbd-chip-text">Ctrl K</kbd></button>
      </form>
      {props.topTools}
      <div className="status-widgets">
        <button type="button" className="status-widget" data-state={providersHealthy ? "ok" : "attention"} onClick={props.onProviders}
          title={tip("Your providers", ...(props.providers ?? []).map(p => [p.name, p.role === "disabled" ? "Off" : lost.includes(p) ? "No connection" : props.offlineMode ? "Offline" : "Ready"] as const), "Click for the provider settings")} aria-label={`Providers: ${providerDetail}`}>
          <span className="status-icon">{providersHealthy ? <CheckCircleIcon /> : <AlertIcon />}</span>
          <span className="widget-words"><strong>{props.offlineMode ? <><span className="provider-word">Providers</span><span className="provider-offline">Offline</span></> : "Providers"}</strong><small>{providerDetail}</small></span></button>
        <button type="button" className="status-widget crawl-widget" data-state={crawl.running ? "busy" : "idle"} data-measured={crawl.percent !== null || undefined}
          style={crawl.percent === null ? undefined : { "--crawled": crawl.percent + "%" } as CSSProperties} onClick={() => navigate("groups")}
          title={tip(crawl.running ? `Crawling ${plural(crawl.groups, "newsgroup")}` : "Crawls", crawlHeaders && ["Headers read", crawl.done], crawl.total !== null && ["Headers to read", crawl.total],
            crawl.running > 0 && speed.now !== null && ["Speed now", speedText(speed.now)], speedRange && ["In the last 2 minutes", speedRange], speedRange && "The speed is an average of about 8 seconds.", crawl.queued > 0 && ["Crawls waiting", crawl.queued], crawls.length > 1 && "Each newsgroup:", ...(crawls.length > 1 ? crawls.slice(0, 6).map((one): [string, string] => [one.name, one.percent]) : []), "Click to open Groups")}
          aria-label={"Crawl: " + [crawl.percent !== null && `${crawl.percent}%`, crawlHeaders && crawlHeaders + " headers", crawlState, ...crawlExtras].filter(Boolean).join(", ")}>
          <span className="crawl-ring" aria-hidden="true">{crawl.percent !== null && <b>{crawl.percent}</b>}</span>
          <span className="widget-words"><strong>Crawl{crawl.percent !== null && ` ${crawl.percent}%`}{crawlHeaders && <i><span className="count-full">{crawlHeaders} headers</span><span className="count-short">{headersText(shortCount)}</span></i>}</strong>
            <small><span className="crawl-speed" data-measured={(crawl.running > 0 && speed.now !== null) || undefined}>{crawlState}</span>{crawlExtras.length > 0 && <span className="crawl-extras">{crawlExtras.map(extra => ` · ${extra}`)}</span>}</small></span>
          {crawl.running > 0 && <SpeedLine points={speed.points} />}</button>
      </div>
      <button type="button" className="session-button" popoverTarget={sessionId} title="Session and appearance" aria-label={sessionLabel}>
        <span className="avatar" aria-hidden="true"><UserIcon size={18} /></span>
        <span className="utility-label">{sessionLabel}</span><ChevronDownIcon size={16} /></button>
      <section id={sessionId} popover="auto" className="panel header-popover session-popover" aria-label="Session menu">
        <p className="popover-title"><UserIcon size={16} /> {props.sessionMode === "docker" ? "Signed in as admin" : "Local session"}</p>
        <fieldset className="quick-appearance"><legend className="visually-hidden">Appearance</legend>
          <label>Skin <select value={appearance.skin} onChange={e => onAppearanceChange({ skin: e.target.value as SkinId })}>
            {SKINS.map(s => <option key={s.id} value={s.id}>{s.name}</option>)}</select></label>
          <label>Colors <select value={appearance.palette} onChange={e => onAppearanceChange({ palette: e.target.value })}>
            <option value="skin-light">Light (from the skin)</option><option value="skin-dark">Dark (from the skin)</option><ThemeOptions /></select></label>
        </fieldset>
        <button type="button" popoverTarget={sessionId} popoverTargetAction="hide" onClick={props.onAppearance}>
          <PaletteIcon size={16} /> All appearance settings</button>
        <button type="button" popoverTarget={sessionId} popoverTargetAction="hide" onClick={() => setDialog("commands")}>
          <SearchIcon size={16} /> Search or run a command</button>
        <button type="button" popoverTarget={sessionId} popoverTargetAction="hide" onClick={() => setDialog("shortcuts")}>
          <KeyboardIcon size={16} /> Keyboard shortcuts</button>
        {props.onSignOut && <button type="button" disabled={props.signingOut} onClick={props.onSignOut}><LogOutIcon size={16} /> Sign out</button>}
      </section>
      <button type="button" className="icon-button activity-button" popoverTarget={activityId} aria-label={activity.unread ? `Recent activity (${activity.unread} unread)` : "Recent activity"}
        title="Recent activity"><BellIcon />{activity.unread > 0 && <span className="unread-dot" />}</button>
      <section id={activityId} popover="auto" onToggle={e => { if (e.newState === "open") activity.markRead(); }} className="panel header-popover activity-popover" aria-label="Recent activity list">
        <h2>Recent activity</h2>
        {activity.entries.length ? <ol>{activity.entries.map(entry => <li key={entry.id}>
          <span>{entry.text}</span><time dateTime={entry.at.toISOString()}>{entry.at.toLocaleTimeString()}</time></li>)}</ol>
          : <p>No activity in this session yet.</p>}
      </section>
    </header>
    <nav className="nav-rail" ref={rail} aria-label="Workspace sections" inert={inspectorOverlay}>
      <div className="rail-mascot" aria-hidden="true">
        <img src="/branding/mascot/rail-mascot.webp" alt="" width="400" height="364" />
      </div>
      {([0, 1, 2] as const).map(group => <div className="rail-group" key={group}>
        {WORKSPACE_SECTIONS.filter(s => s.group === group).map(railButton)}</div>)}
      <button type="button" className="rail-collapse" title="Toggle navigation [" aria-label={railOpen ? "Close navigation" : collapsed ? "Expand navigation" : "Collapse navigation"}
        aria-expanded={railOpen || !collapsed} onClick={toggleRail}><PanelLeftIcon /><span className="rail-label">{railOpen ? "Close" : "Collapse"}</span></button>
    </nav>
    {props.workspaceTabs}
    <main id="main-results" ref={main} tabIndex={-1} inert={covered} data-section={section}>
      <div className="page-bar" ref={pageBar} data-fixed={props.toolbar ? "" : undefined}>
        <header className="page-header">
          {opened ? <div className="page-heading opened-heading">
            <button type="button" className="icon-button" aria-label={`Back to ${opened.path.filter(place => place.go).at(-1)!.label}`} title="Back (Esc)" onClick={opened.onBack}><ChevronLeftIcon /></button>
            {/* Before the title, so that the buttons stay under the pointer when its length changes. */}
            {opened.steps && <div className="opened-steps" role="group" aria-label="Other groups">{([["Previous", opened.previous, ChevronUpIcon], ["Next", opened.next, ChevronDownIcon]] as const).map(([word, step, Icon]) =>
              <button type="button" className="icon-button" key={word} aria-label={`${word} group${step ? `: ${step.title}` : ""}`} title={step && `${word}: ${step.title}`}
                disabled={!step} {...off(!step && `No ${word.toLowerCase()} group`)} onClick={step?.go}><Icon /></button>)}</div>}
            <div className="opened-title"><nav aria-label="Where this belongs"><ol>{opened.path.map(({ label, go }, index) => <li key={index}>
              {go ? <button type="button" className="link-button" title={label} onClick={go}><ValueName>{label}</ValueName></button> : <span title={label}><ValueName>{label}</ValueName></span>}</li>)}</ol></nav>
              <h1 ref={heading} tabIndex={-1} title={opened.title}><ValueName>{opened.title}</ValueName></h1></div>
          </div> : <div className="page-heading"><h1 ref={heading} tabIndex={-1}>{current.title}</h1><p>{current.subtitle}</p></div>}
          {props.pageAside}
          {!props.toolbar && refresh && ["home", "groups", "saved", "rules"].includes(section) && <button type="button" className="icon-button" aria-label="Refresh this page" aria-keyshortcuts="r"
            title="Refresh (r)" aria-busy={refresh.busy} onClick={refresh.refresh}><RefreshIcon /></button>}
        </header>
        {props.toolbar}
      </div>
      {lost.length > 0 && <div className="connection-notice" role="status"><AlertIcon />
        <p><strong>{outageText(lost)}</strong> Crawls and downloads wait, and go on by themselves when it is back.</p>
        {props.onReconnect && <button type="button" onClick={props.onReconnect}>Try now</button>}</div>}
      {props.refreshNote && <div className="connection-notice" data-tone="calm"><RefreshIcon /><p>{props.refreshNote}</p></div>}
      {!lost.length && !props.jobsError && crawl.quietMinutes >= STUCK_MINUTES && <div className="connection-notice" role="status"><AlertIcon />
        <p><strong>The crawl has had no news for {crawl.quietMinutes} minutes.</strong> {writingMinutes > 0
          ? `The catalog is busy with one long write, for ${writingMinutes} ${writingMinutes === 1 ? "minute" : "minutes"} so far. The crawl goes on after that.`
          : `${crawl.quietMinutes < RESTART_MINUTES ? `It is started again by itself after ${RESTART_MINUTES} minutes without news.` : "It is started again by itself soon."} What it read is kept.`}</p>
        {props.onRefreshProviders && !writingMinutes && <button type="button" onClick={props.onRefreshProviders}>Refresh providers</button>}</div>}
      <CrawlSpeedContext.Provider value={speed}><CrawlPaceContext.Provider value={pace}>{props.children}</CrawlPaceContext.Provider></CrawlSpeedContext.Provider>
    </main>
    <KeepPlace scroller={main} open={inspector} />
    {!covered && <JumpButtons scroller={main} watch={section} />}
    {inspector && !railOpen && <ResizeHandle className="pane-handle" label="Width of the preview pane" orientation="vertical" direction={-1}
      measure={handle => shellRight(handle) - handle.getBoundingClientRect().left} limits={paneLimits} onResize={setPaneWidth} />}
    {inspector && !railOpen && props.drawer}
    {props.tray}
    <footer className="status-footer" inert={covered}>
      <details className="footer-summary" open={!narrow || summaryOpen}
        onToggle={e => { if (narrow) setSummaryOpen(e.currentTarget.open); }}>
      <summary>Transfer summary</summary>
      <span className="footer-item footer-provider" title={[!lost.length && primaryProvider?.name, providerDetail].filter(Boolean).join(" · ")}><span className={"connection-dot" + (providersHealthy ? " ok" : "")} aria-hidden="true" />
        <span className="footer-text">{[!lost.length && primaryProvider?.name, providerDetail].filter(Boolean).join(" · ")}</span></span>
      <a className="footer-item footer-jobs" href="#downloads" data-active={downloading || undefined} title={tip("Downloads", ...(["running", "queued", "paused", "failed"] as const).filter(state => jobCount(state) > 0)
        .map(state => [state[0].toUpperCase() + state.slice(1), jobCount(state)] as const), props.downloadPace && ["Speed", props.downloadPace], "Click to open Downloads")}
        onClick={e => { e.preventDefault(); navigate("downloads"); }}>{downloading ? <span className="busy-bars" aria-hidden="true"><i /><i /><i /></span> : <QueueIcon size={16} />}
        <span className="footer-text">{props.jobs ? ["Downloads", ...(["running", "queued", "paused"] as const).filter(state => jobCount(state) > 0)
          .map(state => `${shortCount(jobCount(state))} ${state}`), props.downloadPace].filter(Boolean).join(" · ") : "Downloads"}
        {props.transfersStale && " · Stale"}</span></a>
      {!props.jobsError && <CrawlFinds finds={crawl.finds} empty={crawl.nothingFound} onOpen={() => navigate("groups")} />}
      {props.compacting != null && <span className="footer-item footer-compacting">Compacting catalog {props.compacting}%</span>}
      </details>
      <div className="footer-switches">
        <button type="button" className="switch-button" aria-pressed={props.offlineMode} disabled={props.offlineMode === undefined || props.switchPending}
          onClick={() => props.onSwitch("offline_mode", !props.offlineMode)}><span className="switch-track" aria-hidden="true" />Offline mode{props.offlineMode === undefined && " · Unavailable"}</button>
        <button type="button" className="switch-button" aria-pressed={props.pauseAll} disabled={props.pauseAll === undefined || props.switchPending}
          onClick={() => props.onSwitch("pause_all", !props.pauseAll)}><span className="switch-track" aria-hidden="true" />Pause all{props.pauseAll === undefined && " · Unavailable"}</button>
      </div>
      <div className="footer-status" role="status" aria-live="polite" title={props.statusMessage || undefined}>{props.statusMessage}</div>
    </footer>
    <div className="visually-hidden" role="status" aria-live="polite">{props.resultMessage}</div>
    {covered && <div className="visually-hidden" role="status" aria-live="polite">{props.statusMessage}</div>}
    {props.overlays}
    {(dialog === "commands" || dialog === "search") && <CommandPalette key={dialog} commands={dialog === "search" ? recentCommands : [...commands, ...recentCommands]} searchMode={dialog === "search"}
      onSearch={search} onClose={() => setDialog(null)} />}
    {dialog === "shortcuts" && <ShortcutsDialog onClose={() => setDialog(null)} />}
  </div>;
}
