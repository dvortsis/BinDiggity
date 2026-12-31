import type { MenuEntries } from "./contextMenu";
import { ExternalIcon, InfoIcon, KeyboardIcon, PaletteIcon, RefreshIcon, SearchIcon, SettingsIcon } from "./Icons";
import { refreshEntry, type ViewRefresh } from "./viewRefresh";

/** What the menus of the frame around the pages need. */
export interface ShellPlaces {
  section: string;
  browsing: boolean;
  singleChar: boolean;
  /** Absent where the page has nothing to read again. */
  refresh?: ViewRefresh;
  /** Null where the width leaves no choice. */
  wideRail: boolean | null;
  onToggleRail: () => void;
  /** Null on a page without a menu bar. */
  fullBar: boolean | null;
  onToggleBar: () => void;
  offlineMode?: boolean;
  pauseAll?: boolean;
  switchPending?: boolean;
  onSwitch: (key: "offline_mode" | "pause_all", enabled: boolean) => void;
  /** The name and the way to the page of a button in the navigation. */
  pageOf: (button: Element) => { label: string; current: boolean; open: () => void; openInNewTab?: () => void } | null;
  onSearch: () => void;
  onCommands: () => void;
  onShortcuts: () => void;
  onAppearance: () => void;
  onProviders: () => void;
  onRefreshProviders?: () => void;
  onNavigate: (section: "groups" | "downloads" | "about") => void;
  onClickSettings?: () => void;
}

/** The menu of the place that was clicked in the frame. The lists, files and other rows bring their own. */
export function shellEntries(target: Element, shell: ShellPlaces): MenuEntries {
  const at = (selector: string) => target.closest(selector);
  const key = (letter: string) => shell.singleChar ? letter : undefined;
  const pause = shell.pauseAll !== undefined && { label: "Pause all work", checked: shell.pauseAll, disabled: shell.switchPending, run: () => shell.onSwitch("pause_all", !shell.pauseAll) };
  const providers: MenuEntries = [
    { label: "Provider settings", icon: SettingsIcon, run: shell.onProviders },
    !!shell.onRefreshProviders && { label: "Refresh providers", icon: RefreshIcon, run: shell.onRefreshProviders },
  ];
  const bar = shell.fullBar !== null && { label: "Full menu bar", checked: shell.fullBar, hint: key("T"), run: shell.onToggleBar };

  if (at(".nav-rail")) {
    const button = at("button");
    const page = button && shell.pageOf(button);
    return [
      page && !page.current && { label: "Open " + page.label, run: page.open },
      page?.openInNewTab && { label: `Open ${page.label} in new tab`, icon: ExternalIcon, run: page.openInNewTab },
      page?.current && !!shell.refresh && refreshEntry(shell.refresh, shell.singleChar),
      page?.label === "Downloads" && pause,
      "separator",
      shell.wideRail !== null && { label: "Wide navigation", checked: shell.wideRail, hint: key("["), run: shell.onToggleRail },
    ];
  }
  if (at(".status-footer")) return at(".footer-provider") ? providers : at(".footer-jobs") ? [{ label: "Open Downloads", run: () => shell.onNavigate("downloads") }, pause] : [
    shell.offlineMode !== undefined && { label: "Offline mode", checked: shell.offlineMode, disabled: shell.switchPending, run: () => shell.onSwitch("offline_mode", !shell.offlineMode) },
    pause,
  ];
  if (at(".brand")) return [
    { label: "About BinDiggity", icon: InfoIcon, run: () => shell.onNavigate("about") },
    { label: "Reload BinDiggity", icon: RefreshIcon, run: () => window.location.reload() },
  ];
  if (at(".crawl-widget")) return [{ label: "Open Groups", run: () => shell.onNavigate("groups") }, pause];
  if (at(".status-widgets")) return providers;
  if (at(".session-button")) return [
    { label: "Appearance settings", icon: PaletteIcon, run: shell.onAppearance },
    { label: "Keyboard shortcuts", icon: KeyboardIcon, hint: key("?"), run: shell.onShortcuts },
  ];
  if (shell.browsing && at(".top-tools, .page-bar")) return [bar];
  if (at("main") && shell.refresh) return [
    // A list of files puts Refresh above its own entries.
    !shell.browsing && refreshEntry(shell.refresh, shell.singleChar), "separator",
    shell.browsing && !!shell.onClickSettings && { label: "Choose what a click does…", icon: SettingsIcon, run: shell.onClickSettings },
  ];
  return [
    { label: "Search files", icon: SearchIcon, hint: key("/"), run: shell.onSearch },
    { label: "Run a command", icon: KeyboardIcon, hint: "Ctrl+K", run: shell.onCommands },
    "separator", bar,
    { label: "Keyboard shortcuts", hint: key("?"), run: shell.onShortcuts },
  ];
}
