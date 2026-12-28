import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState, type ComponentType, type CSSProperties, type ReactNode } from "react";
import { SKINS, STORAGE_PREFIX, resolvePaletteTokens, type SkinId } from "../skins";
import { PaletteOptions, type AppearanceProps } from "./AppearanceSettings";
import { CommandPalette, type PaletteCommand } from "./CommandPalette";
import { ContextMenuHost, usePageMenu, type MenuEntries } from "./contextMenu";
import { shortCount } from "./format";
import { AlertIcon, BellIcon, CheckCircleIcon, ChevronDownIcon, ChevronLeftIcon, ChevronUpIcon, KeyboardIcon, LogOutIcon,
  PaletteIcon, PanelLeftIcon, PanelRightIcon, RefreshIcon, SearchIcon, UserIcon } from "./Icons";
import { editableTarget, ignoreKey, MODAL_SELECTOR, openPopover, useMediaQuery, useSingleOpening } from "./interaction";
import { JumpButtons } from "./JumpButtons";
import { KeepPlace } from "./KeepPlace";
import { ResizeHandle } from "./ResizeHandle";
import { useActivityLog, usePageBar, useScrollPlace } from "./shellHooks";
import { ShortcutsDialog, useSingleKeyShortcuts, type ShortcutGroups } from "./ShortcutsDialog";
import type { Speed } from "./speed";
import { SpeedLine } from "./SpeedLine";
import { parseSize, useStored } from "./stored";
import { off, tip } from "./tip";
import { Tooltips } from "./Tooltips";

type Icon = ComponentType<{ size?: number }>;
interface Picture { src: string; width: number; height: number }
/** `retro` is for the two retro skins and `word` is the name alone, for when a picture stands in the rail. Without them, `default` is used. */
interface LogoSet { default: Picture; retro?: Picture; word?: Picture }

export interface Brand {
  name: string;
  /** One set for dark bars and one for light bars. A logo made for a dark bar can't be read on a light one. */
  logos: Record<"dark" | "light", LogoSet>;
  /** A small square mark for the collapsed rail and for phones. */
  mark: Record<"dark" | "light", string>;
  /** A picture at the top of the rail. Skins with a quiet or a technical look hide it, and so do short windows. */
  railArt?: Picture;
  /** Shown by the '90s skin only, beside the logo. */
  tagline?: readonly [strong: string, light: string];
}

export interface Section<Id extends string = string> {
  id: Id;
  label: string;
  /** The title of the page, when it differs from the label. */
  title?: string;
  subtitle: string;
  icon: Icon;
  /** Sections with the same number stand together in the rail. */
  group: number;
  /** Gets Alt and a number, in the order of the list. At most nine have one. */
  shortcut?: boolean;
  count?: number | null;
  /** The number asks for attention, and does not only say how much there is. */
  attention?: boolean;
  /** What the number counts, such as "3 tasks running or waiting". */
  countTip?: string;
}

/** A state of the whole app, in the top bar. Two are plenty. */
export interface StatusWidget {
  id: string;
  label: string;
  /** One short line below the label. */
  detail: string;
  state: "ok" | "attention" | "busy" | "idle";
  /** Draws a ring in place of the icon. Leave it out while nobody knows how much there is to do. */
  percent?: number | null;
  progress?: boolean;
  /** Done and total. Wide windows show it in full, and others show it shortened. */
  amount?: readonly [done: number, total: number];
  speed?: Speed;
  title?: string;
  onClick: () => void;
}

export interface Switch { label: string; on: boolean; disabled?: boolean; onChange: (on: boolean) => void }

/** The head of a page that shows a part of a list. */
export interface OpenedHead {
  title: string;
  /** Where the part belongs, from the outside in. Those with `go` can be opened again. */
  path: readonly { label: string; go?: () => void }[];
  onBack: () => void;
  previous?: { title: string; go: () => void };
  next?: { title: string; go: () => void };
}

export interface AppShellProps<Id extends string = string> extends AppearanceProps {
  brand: Brand;
  sections: readonly Section<Id>[];
  section: Id;
  onSectionChange: (section: Id) => void;
  /** The section with the page "Appearance". */
  onAppearance: () => void;
  account: { label: string; detail?: string; onSignOut?: () => void };
  search: { placeholder: string; value: string; recent?: readonly string[]; onSearch: (text: string) => void };
  widgets?: readonly StatusWidget[];
  switches?: readonly Switch[];
  /** Short facts in the bottom bar, each one a `.footer-item`. */
  footer?: ReactNode;
  /** The last thing that happened. It is read out, shown in the bottom bar and kept in the list of recent activity. */
  status: string;
  /** What a list shows, for screen readers only. */
  resultStatus?: string;
  /** Commands for the palette, next to those of the shell. */
  commands?: readonly PaletteCommand[];
  /** Keys that the current page adds, for the list of shortcuts. */
  shortcuts?: ShortcutGroups;
  /** Entries for a right-click where nothing has a menu of its own. */
  pageMenu?: (target: Element) => MenuEntries;
  refresh?: { run: () => void; busy: boolean };
  /** Takes the place of the page title. */
  opened?: OpenedHead;
  /** Controls at the end of the title's line. */
  pageAside?: ReactNode;
  /** The menu bar of a page of results. It stays in view while the results scroll. */
  toolbar?: ReactNode;
  /** The same menus as icons, for the top bar, while the menu bar is collapsed. */
  topTools?: ReactNode;
  toolbarCollapsed?: boolean;
  onToolbarCollapsedChange?: (collapsed: boolean) => void;
  /** Names the list on the page. A return to the same list finds its place again. */
  scrollKey?: string;
  /** A warning about the whole app, above the page. */
  notice?: ReactNode;
  /** The panel for details: an `<aside className="inspector-drawer">`. */
  inspector?: ReactNode;
  inspectorOpen?: boolean;
  onInspectorChange?: (open: boolean) => void;
  /** Work that goes on in the background, in a `Tray`. */
  tray?: ReactNode;
  /** Dialogs, and the toast with Undo. */
  overlays?: ReactNode;
  children: ReactNode;
}

const MAC = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform);

/** The details panel keeps this width, and leaves the results at least this much. `layout.css` holds the same numbers. */
const PANE_MIN = 300, RESULTS_MIN = 480, PAGE_EDGE = 48;
const shellRight = (handle: HTMLElement) => handle.parentElement!.getBoundingClientRect().right;
function paneLimits(handle: HTMLElement) {
  const shell = handle.parentElement!;
  const beside = shell.dataset.inspectorOverlay === "true" ? PAGE_EDGE : RESULTS_MIN + (shell.querySelector<HTMLElement>(".nav-rail")?.offsetWidth ?? 0);
  return [PANE_MIN, Math.max(PANE_MIN, shell.clientWidth - beside)] as const;
}

/** The frame of the app: top bar, rail, page, details panel, rows for background work and bottom bar. */
export function AppShell<Id extends string>(props: AppShellProps<Id>) {
  const { brand, sections, section, opened, onSectionChange, appearance, onAppearanceChange, refresh, search } = props;
  const scheme = resolvePaletteTokens(appearance.skin, appearance.palette).scheme;
  // "auto" follows the width of the window. The button records a choice that overrides it.
  const [railPreference, setRailPreference] = useState<"auto" | "expanded" | "collapsed">("auto");
  const [searchText, setSearchText] = useState(search.value);
  useEffect(() => setSearchText(search.value), [search.value]);
  const [railOpen, setRailOpen] = useState(false);
  const [dialog, setDialog] = useState<"commands" | "search" | "shortcuts" | null>(null);
  const [summaryOpen, setSummaryOpen] = useState(false);
  const singleKeys = useSingleKeyShortcuts();
  const rail = useRef<HTMLElement>(null);
  const mobileButton = useRef<HTMLButtonElement>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const main = useRef<HTMLElement>(null);
  const pageBar = useRef<HTMLDivElement>(null);
  const sessionId = useId(), activityId = useId();
  const activity = useActivityLog(props.status);
  const inspector = !!props.inspector && !!props.inspectorOpen;
  const onInspectorChange = props.onInspectorChange;
  // The details panel stands beside the page only while the page keeps about 760 pixels.
  const overlayWidth = useMediaQuery("(width < 1100px)");
  const tightWithRail = useMediaQuery("(width < 1440px)");
  const tightCollapsed = useMediaQuery("(width < 1240px)");
  const autoCollapse = useMediaQuery("(768px <= width < 1200px)");
  const narrow = useMediaQuery("(width < 768px)");
  const collapsed = railPreference === "auto" ? autoCollapse : railPreference === "collapsed";
  const collapsedBar = !!props.toolbar && !!props.toolbarCollapsed;
  usePageBar(main, pageBar);
  useScrollPlace(main, props.scrollKey ?? section, !!props.toolbar);
  useSingleOpening();
  // Null follows the width of the window.
  const [paneWidth, setPaneWidth] = useStored(`${STORAGE_PREFIX}.paneWidth`, parseSize);
  const inspectorOverlay = inspector && (overlayWidth || (collapsed ? tightCollapsed : tightWithRail)) && !railOpen;
  const covered = railOpen || inspectorOverlay;
  const current = sections.find(s => s.id === section)!;
  const title = opened?.title ?? current.title ?? current.label;
  const withShortcut = sections.filter(s => s.shortcut).slice(0, 9);
  const shortcutOf = (s: Section<Id>) => withShortcut.includes(s) ? `Alt+${withShortcut.indexOf(s) + 1}` : undefined;
  const busyPercent = props.widgets?.find(widget => widget.state === "busy")?.percent;
  useEffect(() => { document.title = [busyPercent != null && `${busyPercent}%`, title, brand.name].filter(Boolean).join(" · "); }, [busyPercent, title, brand.name]);

  const navigate = useCallback((id: Id) => { setRailOpen(false); onSectionChange(id); }, [onSectionChange]);
  const shownSection = useRef(section);
  useLayoutEffect(() => {
    // Not on the first page: nobody has moved yet, and a ring around the title would only puzzle.
    if (shownSection.current !== section) heading.current?.focus({ preventScroll: true });
    shownSection.current = section;
  }, [section]);
  const closeRail = useCallback(() => {
    setRailOpen(false);
    requestAnimationFrame(() => {
      const trigger = mobileButton.current;
      if (trigger?.isConnected && !trigger.closest("[inert], [hidden]")) trigger.focus();
      if (document.activeElement !== trigger) heading.current?.focus({ preventScroll: true });
    });
  }, []);
  function toggleRail() {
    if (!narrow) setRailPreference(collapsed ? "expanded" : "collapsed");
    else if (railOpen) closeRail();
    else { onInspectorChange?.(false); setRailOpen(true); }
  }
  function toggleToolbar() { props.onToolbarCollapsedChange?.(!props.toolbarCollapsed); }
  const wasCollapsed = useRef(collapsedBar);
  useLayoutEffect(() => {
    // The button that was used is gone. The one that undoes it takes the focus.
    if (wasCollapsed.current !== collapsedBar && document.activeElement === document.body) document.querySelector<HTMLElement>("[data-toolbar-toggle]")?.focus();
    wasCollapsed.current = collapsedBar;
  }, [collapsedBar]);
  useEffect(() => {
    if (!railOpen) return;
    if (!narrow) { setRailOpen(false); return; }
    rail.current?.querySelector<HTMLButtonElement>('[aria-current="page"]')?.focus();
  }, [railOpen, narrow]);

  useEffect(() => {
    function shortcut(e: KeyboardEvent) {
      const number = e.altKey && !e.ctrlKey && !e.shiftKey && /^[1-9]$/.test(e.key) ? withShortcut[Number(e.key) - 1] : undefined;
      const command = e.ctrlKey !== e.metaKey && !e.altKey && !e.shiftKey && !e.repeat && !e.defaultPrevented && e.key.toLowerCase() === "k";
      if ((!command && ignoreKey(e, !!number)) || document.querySelector(MODAL_SELECTOR) || dialog || openPopover()) return;
      const plain = !e.ctrlKey && !e.altKey;
      if (railOpen && e.key === "Escape" && plain) closeRail();
      else if (inspectorOverlay && e.key === "Escape" && plain) onInspectorChange?.(false);
      else if (command) { setRailOpen(false); setDialog("commands"); }
      else if (number) navigate(number.id);
      else if (plain && singleKeys && !editableTarget(e.target)) {
        if (e.key === "[" && !e.shiftKey) toggleRail();
        else if (railOpen) return;
        else if (e.key === "/" && !e.shiftKey) setDialog("search");
        else if (e.key === "?") setDialog("shortcuts");
        else if (e.key === "i" && !e.shiftKey && props.inspector) onInspectorChange?.(!inspector);
        else if (e.key === "r" && !e.shiftKey && refresh) refresh.run();
        else if (e.key === "t" && !e.shiftKey && props.toolbar) toggleToolbar();
        else return;
      } else return;
      e.preventDefault();
    }
    document.addEventListener("keydown", shortcut);
    return () => document.removeEventListener("keydown", shortcut);
  });

  const recent: PaletteCommand[] = (search.recent ?? []).map(text => ({ label: `Search again for “${text}”`, kind: "Recent search", icon: SearchIcon, run: () => search.onSearch(text) }));
  const commands: PaletteCommand[] = [
    ...sections.map(s => ({ label: s.label, kind: "Page", icon: s.icon, shortcut: shortcutOf(s), keywords: s.title, run: () => navigate(s.id) })),
    { label: "Search", kind: "Search", icon: SearchIcon, shortcut: "/", run: () => setDialog("search") },
    ...props.commands ?? [],
    ...SKINS.map(s => ({ label: s.name + " skin", kind: "Skin", icon: PaletteIcon, keywords: s.id, run: () => onAppearanceChange({ skin: s.id }) })),
    ...(["skin-light", "skin-dark"] as const).map(palette => ({ label: palette === "skin-light" ? "Light colors" : "Dark colors", kind: "Colors", icon: PaletteIcon, keywords: "theme mode", run: () => onAppearanceChange({ palette }) })),
    ...(props.switches ?? []).map(s => ({ label: `Turn ${s.on ? "off" : "on"} ${s.label.toLowerCase()}`, kind: "Action", disabled: s.disabled, run: () => s.onChange(!s.on) })),
    ...(refresh ? [{ label: "Refresh this page", kind: "Action", icon: RefreshIcon, shortcut: "r", keywords: "reload update", run: refresh.run }] : []),
    { label: "Show or hide the navigation", kind: "Action", icon: PanelLeftIcon, shortcut: "[", run: toggleRail },
    ...(props.inspector ? [{ label: "Show or hide the details panel", kind: "Action", icon: PanelRightIcon, shortcut: "i", run: () => onInspectorChange?.(!inspector) }] : []),
    ...(props.toolbar ? [{ label: collapsedBar ? "Show the full menu bar" : "Collapse the menu bar", kind: "Action", icon: collapsedBar ? ChevronDownIcon : ChevronUpIcon, shortcut: "t", keywords: "toolbar filters", run: toggleToolbar }] : []),
    { label: "Keyboard shortcuts", kind: "Help", icon: KeyboardIcon, shortcut: "?", run: () => setDialog("shortcuts") },
  ];
  const shortcutGroups: ShortcutGroups = {
    "Everywhere": [[MAC ? "⌘K" : "Ctrl+K", "Search or run a command"], ["/", "Search"], ...withShortcut.map((s, i) => [`Alt+${i + 1}`, s.label] as const), ["[", "Show or hide the navigation"],
      ["r", "Refresh the page"], ["?", "This list"], ["Esc", "Close what is on top"]],
    ...(props.toolbar || props.inspector ? { "This page": [["i", "Show or hide the details panel"], ["t", "Collapse or expand the menu bar"]] } : {}),
    ...props.shortcuts,
  };
  usePageMenu(target => [
    ...props.pageMenu?.(target) ?? [],
    "separator",
    !!refresh && { label: "Refresh", icon: RefreshIcon, hint: "r", run: refresh.run },
    { label: "Search", icon: SearchIcon, hint: "/", run: () => setDialog("search") },
    { label: "Run a command", icon: KeyboardIcon, hint: MAC ? "⌘K" : "Ctrl+K", run: () => setDialog("commands") },
    "separator",
    !narrow && { label: "Wide navigation", icon: PanelLeftIcon, hint: "[", checked: !collapsed, run: toggleRail },
    !!props.toolbar && { label: "Full menu bar", hint: "t", checked: !collapsedBar, run: toggleToolbar },
    { label: "Appearance", icon: PaletteIcon, run: props.onAppearance },
  ], true);

  const logos = brand.logos[scheme];
  function railButton(s: Section<Id>) {
    const shown = appearance.showItemCounts && s.count ? shortCount(s.count) : null, key = shortcutOf(s);
    return <button key={s.id} type="button" aria-label={s.label} aria-description={shown ? s.countTip ?? shown : undefined} aria-current={section === s.id ? "page" : undefined}
      title={tip(s.label, shown && s.countTip, key && ["Shortcut", key])} aria-keyshortcuts={key} onClick={() => navigate(s.id)}>
      <s.icon /><span className="rail-label">{s.label}</span>{shown && <span className="rail-count" data-attention={s.attention || undefined}>{shown}</span>}</button>;
  }
  return <div className="app-shell" data-rail-collapsed={collapsed} data-rail-open={railOpen} data-rail-art={brand.railArt ? "" : undefined} data-inspector-open={inspector}
    data-inspector-overlay={inspectorOverlay} data-toolbar-collapsed={collapsedBar || undefined}
    data-pane-sized={paneWidth !== null || undefined} style={paneWidth === null ? undefined : { "--pane-width": paneWidth + "px" } as CSSProperties}>
    <a className="skip-link" href="#main-results" inert={covered}>Skip to the page</a>
    {railOpen && <div className="rail-backdrop" onClick={closeRail} />}
    {inspectorOverlay && <div className="inspector-backdrop" onClick={() => onInspectorChange?.(false)} />}
    <header className="top-bar" inert={covered}>
      <button type="button" className="mobile-nav" ref={mobileButton} aria-label="Open navigation" aria-expanded={railOpen} onClick={toggleRail}><PanelLeftIcon /></button>
      <div className="brand" role="img" aria-label={brand.name}>
        {(["default", "retro", "word"] as const).map(kind => {
          const { src, width, height } = logos[kind] ?? logos.default;
          return <img key={kind} className={"brand-logo brand-logo-" + kind} src={src} alt="" width={width} height={height} />;
        })}
        {brand.tagline && <span className="brand-tagline" aria-hidden="true"><b>{brand.tagline[0]}</b><i>{brand.tagline[1]}</i></span>}
        <img className="brand-mark" src={brand.mark[scheme]} alt="" width="44" height="44" />
      </div>
      <form className="global-search" role="search" onSubmit={e => { e.preventDefault(); search.onSearch(searchText.trim()); }}>
        <button type="submit" aria-label="Search"><SearchIcon size={18} /></button>
        <input type="search" aria-label="Search" value={searchText} onChange={e => setSearchText(e.target.value)} placeholder={narrow ? "Search" : search.placeholder} />
        <button type="button" className="kbd-chip" aria-label="Search or run a command" title="Search or run a command" onClick={() => setDialog("commands")}><kbd className="kbd-chip-text">{MAC ? "⌘ K" : "Ctrl K"}</kbd></button>
      </form>
      {props.topTools}
      {!!props.widgets?.length && <div className="status-widgets">{props.widgets.map(widget => <Widget key={widget.id} {...widget} />)}</div>}
      <button type="button" className="session-button" popoverTarget={sessionId} title="Account and appearance" aria-label={props.account.label}>
        <span className="avatar" aria-hidden="true"><UserIcon size={18} /></span><span className="utility-label">{props.account.label}</span><ChevronDownIcon size={16} /></button>
      <section id={sessionId} popover="auto" className="panel header-popover session-popover" aria-label="Account menu">
        <p className="popover-title"><UserIcon size={16} /> {props.account.detail ?? props.account.label}</p>
        <fieldset className="quick-appearance"><legend className="visually-hidden">Appearance</legend>
          <label>Skin <select value={appearance.skin} onChange={e => onAppearanceChange({ skin: e.target.value as SkinId })}>
            {SKINS.map(s => <option key={s.id} value={s.id}>{s.name}</option>)}</select></label>
          <label>Colors <select value={appearance.palette} onChange={e => onAppearanceChange({ palette: e.target.value })}>
            <option value="skin-light">Light (from the skin)</option><option value="skin-dark">Dark (from the skin)</option><PaletteOptions /></select></label>
        </fieldset>
        <button type="button" popoverTarget={sessionId} popoverTargetAction="hide" onClick={props.onAppearance}><PaletteIcon size={16} /> All appearance settings</button>
        <button type="button" popoverTarget={sessionId} popoverTargetAction="hide" onClick={() => setDialog("commands")}><SearchIcon size={16} /> Search or run a command</button>
        <button type="button" popoverTarget={sessionId} popoverTargetAction="hide" onClick={() => setDialog("shortcuts")}><KeyboardIcon size={16} /> Keyboard shortcuts</button>
        {props.account.onSignOut && <button type="button" onClick={props.account.onSignOut}><LogOutIcon size={16} /> Sign out</button>}
      </section>
      <button type="button" className="icon-button activity-button" popoverTarget={activityId} aria-label={activity.unread ? `Recent activity (${activity.unread} unread)` : "Recent activity"}
        title="Recent activity"><BellIcon />{activity.unread > 0 && <span className="unread-dot" />}</button>
      <section id={activityId} popover="auto" onToggle={e => { if (e.newState === "open") activity.markRead(); }} className="panel header-popover activity-popover" aria-label="Recent activity list">
        <h2>Recent activity</h2>
        {activity.entries.length ? <ol>{activity.entries.map(entry => <li key={entry.id}><span>{entry.text}</span><time dateTime={entry.at.toISOString()}>{entry.at.toLocaleTimeString()}</time></li>)}</ol>
          : <p>Nothing has happened since you opened this page.</p>}
      </section>
    </header>
    <nav className="nav-rail" ref={rail} aria-label="Main navigation" inert={inspectorOverlay}>
      {brand.railArt && <div className="rail-art" aria-hidden="true"><img {...brand.railArt} alt="" /></div>}
      {[...new Set(sections.map(s => s.group))].map(group => <div className="rail-group" key={group}>{sections.filter(s => s.group === group).map(railButton)}</div>)}
      <button type="button" className="rail-collapse" title={tip(collapsed ? "Expand navigation" : "Collapse navigation", ["Shortcut", "["])} aria-label={railOpen ? "Close navigation" : collapsed ? "Expand navigation" : "Collapse navigation"}
        aria-expanded={railOpen || !collapsed} onClick={toggleRail}><PanelLeftIcon /><span className="rail-label">{railOpen ? "Close" : "Collapse"}</span></button>
    </nav>
    <main id="main-results" ref={main} tabIndex={-1} inert={covered} data-section={section}>
      <div className="page-bar" ref={pageBar} data-fixed={props.toolbar ? "" : undefined}>
        <header className="page-header">
          {opened ? <div className="page-heading opened-heading">
            <button type="button" className="icon-button" aria-label={`Back to ${opened.path.findLast(place => place.go)?.label ?? "the list"}`} title="Back" onClick={opened.onBack}><ChevronLeftIcon /></button>
            {/* Before the title, so that the buttons stay under the pointer when its length changes. */}
            {(opened.previous || opened.next) && <div className="opened-steps" role="group" aria-label="Its neighbors">
              {([["Previous", opened.previous, ChevronUpIcon], ["Next", opened.next, ChevronDownIcon]] as const).map(([word, step, StepIcon]) =>
                <button type="button" className="icon-button" key={word} aria-label={word + (step ? `: ${step.title}` : "")} title={step && `${word}: ${step.title}`}
                  disabled={!step} {...off(!step && (word === "Next" ? "This is the last one" : "This is the first one"))} onClick={step?.go}><StepIcon /></button>)}</div>}
            <div className="opened-title"><nav aria-label="Where this belongs"><ol>{opened.path.map(({ label, go }, index) => <li key={index}>
              {go ? <button type="button" className="link-button" title={label} onClick={go}>{label}</button> : <span title={label}>{label}</span>}</li>)}</ol></nav>
              <h1 ref={heading} tabIndex={-1} title={opened.title}>{opened.title}</h1></div>
          </div> : <div className="page-heading"><h1 ref={heading} tabIndex={-1}>{title}</h1><p>{current.subtitle}</p></div>}
          {props.pageAside}
          {!props.toolbar && refresh && <button type="button" className="icon-button" aria-label="Refresh this page" aria-keyshortcuts="r"
            title={tip("Refresh", ["Shortcut", "r"])} aria-busy={refresh.busy} onClick={refresh.run}><RefreshIcon /></button>}
        </header>
        {props.toolbar}
      </div>
      {props.notice}
      {props.children}
    </main>
    <KeepPlace scroller={main} open={inspector} />
    {!covered && <JumpButtons scroller={main} watch={section} />}
    {inspector && !railOpen && <ResizeHandle className="pane-handle" label="Width of the details panel" orientation="vertical" direction={-1}
      measure={handle => shellRight(handle) - handle.getBoundingClientRect().left} limits={paneLimits} onResize={setPaneWidth} />}
    {inspector && !railOpen && props.inspector}
    {props.tray}
    <footer className="status-footer" inert={covered}>
      {props.footer && <details className="footer-summary" open={!narrow || summaryOpen} onToggle={e => { if (narrow) setSummaryOpen(e.currentTarget.open); }}>
        <summary>Summary</summary>{props.footer}</details>}
      {!!props.switches?.length && <div className="footer-switches">{props.switches.map(s =>
        <button type="button" key={s.label} className="switch-button" aria-pressed={s.on} disabled={s.disabled} onClick={() => s.onChange(!s.on)}><span className="switch-track" aria-hidden="true" />{s.label}</button>)}</div>}
      <div className="footer-status" role="status" aria-live="polite" title={props.status || undefined}>{props.status}</div>
    </footer>
    <div className="visually-hidden" role="status" aria-live="polite">{props.resultStatus}</div>
    {covered && <div className="visually-hidden" role="status" aria-live="polite">{props.status}</div>}
    {props.overlays}
    {(dialog === "commands" || dialog === "search") && <CommandPalette key={dialog} commands={dialog === "search" ? recent : [...commands, ...recent]} searchMode={dialog === "search"}
      onSearch={search.onSearch} onClose={() => setDialog(null)} />}
    {dialog === "shortcuts" && <ShortcutsDialog groups={shortcutGroups} onClose={() => setDialog(null)} />}
    <ContextMenuHost />
    <Tooltips />
  </div>;
}

function Widget({ label, detail, state, percent = null, progress = percent !== null, amount, speed, title, onClick }: StatusWidget) {
  const words = (count: (n: number) => string) => `${count(amount![0])} of ${count(amount![1])}`;
  return <button type="button" className={"status-widget" + (progress ? " progress-widget" : "")} data-state={state} data-measured={percent !== null || undefined}
    style={percent === null ? undefined : { "--share": percent + "%" } as CSSProperties} title={title}
    aria-label={`${label}: ${[percent !== null && `${percent}%`, detail].filter(Boolean).join(", ")}`} onClick={onClick}>
    {progress ? <span className="progress-ring" aria-hidden="true">{percent !== null && <b>{percent}</b>}</span>
      : <span className="status-icon" aria-hidden="true">{state === "attention" ? <AlertIcon /> : <CheckCircleIcon />}</span>}
    <span className="widget-words"><strong>{label}{percent !== null && ` ${percent}%`}{amount && <i><span className="count-full">{words(n => n.toLocaleString())}</span><span className="count-short">{words(shortCount)}</span></i>}</strong>
      <small><span className="widget-now" data-measured={!!speed?.now || undefined}>{detail}</span></small></span>
    {state === "busy" && speed && <SpeedLine points={speed.points} />}</button>;
}
