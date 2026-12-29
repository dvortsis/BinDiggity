import { useId, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { ImageIcon, VideoIcon, ArchiveIcon, FileIcon, GridIcon, ListIcon, GalleryIcon, ThreadedIcon, FilterIcon, LayersIcon,
  UserIcon, CountsIcon, CalendarIcon, DatabaseIcon, GroupsIcon, ChevronDownIcon, ChevronUpIcon, PanelRightIcon, BookmarkIcon, CloseIcon, SortIcon, SlidersIcon, RefreshIcon, NzbIcon } from "./Icons";
import { together, useBuildRule } from "./ruleStart";
import type { ViewRefresh } from "./viewRefresh";
import type { ApiClient } from "../api";
import { type AttributeKey, type ContentType, type HierarchyGroup, type MemberExpr,
  type NewsgroupDto, type Presentation, type QueryAst, type SetGateExpr, type ThreadGroupKey, type ThreadLevelSpec } from "../contracts";
import { AUDIO_CODECS, formatMediaValue, isMediaAttribute, MEDIA_LABELS, mediaFieldsFor, VIDEO_CODECS } from "./mediaFields";
import { ignoreKey } from "./interaction";
import { GROUP_LABELS, groupKeysFor, levelFor, levelInstead, type WithinGroup } from "./grouping";
import { GroupSort } from "./GroupSort";
import { allOf, isOneSender, isPinned, isPinnedGroup, partsOf, type OpenedPart } from "./openedPart";
import { PAGE_SIZES, UNLIMITED } from "./pageSize";
import { hasPictures, ListThumbnailChoice, type ListThumbnails } from "./listThumbnails";
import { PillSelect } from "./PillSelect";
import { MY_SETS } from "./SetDialog";
import { SortEditor, sortDescription, sortSummary } from "./SortEditor";
import { describeTextFilter, TextFilters, useTextFilterDrafts } from "./TextFilters";
import { readFilter } from "./filterSyntax";
import { describeSender, SenderFilter } from "./SenderFilter";
import { formatBytes, formatDay, typeCount, type CountsState, TYPE_NAMES } from "./format";
import { ValueName } from "./GroupName";

export interface BrowseQuery {
  clutter?: import("./clutter").ClutterFilter;
  collapse_archives?: boolean;
  ast: QueryAst;
  phrase: string;
  branch: MemberExpr | null;
  /** What the files are grouped by, from the outside in. At most two attributes. */
  levels?: ThreadLevelSpec[];
  /** Only files in these groups. A filter cannot name some of them, such as a subject pattern. */
  within?: WithinGroup[];
  /** Set while a part of a list is shown on a page of its own. */
  opened?: OpenedPart;
}
/** Leaves the part that is opened as it is. */
export function clearBrowseFilters(query: BrowseQuery): BrowseQuery {
  const { opened } = query;
  return { ...query, phrase: "", branch: null, within: opened?.within ?? [], ast: { ...query.ast, scope: opened?.scope ?? { scope: "followed_groups" },
    member_selector: allOf(opened?.parts ?? []), set_gate: null, hide_known_incomplete: false, include_singletons_in_sets: true } };
}

export const contentTypes: readonly ContentType[] = ["photos", "videos", "archives", "nzb", "unidentified"];
export const titleCase = (word: string) => word.charAt(0).toUpperCase() + word.slice(1);
const CONTENT_ICONS = { photos: ImageIcon, videos: VideoIcon, archives: ArchiveIcon, nzb: NzbIcon, unidentified: FileIcon };
export function ContentTabs({ value, onChange, counts, countsState }: {
  value: ContentType; onChange: (value: ContentType) => void; counts?: Partial<Record<ContentType, number>>; countsState?: CountsState;
}) {
  return <div className="tablist section-tabs" role="tablist" aria-label="Content type">
    {contentTypes.map((type, i) => { const Icon = CONTENT_ICONS[type], count = typeCount(counts?.[type], countsState);
      return <button type="button" role="tab" key={type} id={"tab-" + type}
      aria-selected={type === value} aria-controls="browse-content-panel" tabIndex={type === value ? 0 : -1}
      onClick={() => onChange(type)} onKeyDown={e => {
        if (ignoreKey(e.nativeEvent) || e.ctrlKey || e.altKey || e.shiftKey) return;
        const step = { ArrowRight: i + 1, ArrowLeft: i - 1, Home: 0, End: contentTypes.length - 1 }[e.key];
        if (step === undefined) return;
        e.preventDefault();
        const next = contentTypes[(step + contentTypes.length) % contentTypes.length];
        onChange(next); document.getElementById("tab-" + next)?.focus();
      }}><Icon size={18} />{TYPE_NAMES[type]}{count !== null &&
        <span className="tab-count item-count" title={countsState && countsState !== "about" ? "Counting…" : undefined}>{count}</span>}</button>; })}
  </div>;
}

const fieldLabels: Partial<Record<AttributeKey, string>> = { post_date_utc: "Posted", size_bytes: "Size", completeness: "Completeness",
  group_name: "Group", content_type: "File type", set_tag: "Set tag", ...MEDIA_LABELS };
const COMPLETENESS_FILTERS = [["structurally_complete", "Complete"], ["known_incomplete", "Incomplete"], ["unknown", "Not checked"]] as const;
function describeValue(field: AttributeKey, value: string | number) {
  if (isMediaAttribute(field)) return formatMediaValue(field, value);
  if (field === "post_date_utc") return formatDay(Number(value));
  if (field === "size_bytes") return formatBytes(Number(value));
  return COMPLETENESS_FILTERS.find(([key]) => field === "completeness" && key === value)?.[1] ?? String(value);
}
function describe(expr: MemberExpr): string {
  const textFilter = describeTextFilter(expr);
  if (textFilter) return textFilter;
  if (expr.node === "leaf") {
    const p = expr.value;
    const date = p.field === "post_date_utc";
    const words = { eq: "is", contains: "contains", matches: "matches", gte_i64: date ? "since" : "at least", lte_i64: date ? "until" : "at most",
      is_unknown: isMediaAttribute(p.field) ? "not read yet" : "unknown", is_not_applicable: "does not apply", has_conflict: "in conflict",
      none_in_collection: "not in" }[p.op];
    return [fieldLabels[p.field] ?? titleCase(p.field), words, "value" in p ? describeValue(p.field, p.value) : ""].join(" ").trim();
  }
  if (expr.node === "not") return "Not (" + describe(expr.value) + ")";
  return expr.value.map(describe).join(" " + expr.node.toUpperCase() + " ");
}

function describeSetGate(gate: SetGateExpr): string {
  switch (gate.node) {
    case "set_tag_eq": return "Set tag is " + gate.value;
    case "any_member": return "Any member matches " + describe(gate.value);
    case "all_members_non_empty": return "All members match " + describe(gate.value);
    case "none_members": return "No members match " + describe(gate.value);
    case "not": return "Not (" + describeSetGate(gate.value) + ")";
    default: return "(" + gate.value.map(describeSetGate).join(" " + gate.node.toUpperCase() + " ") + ")";
  }
}

/** The current search in one line, for places where it is about to be saved. */
export function describeSearch({ ast, phrase, branch, within }: BrowseQuery): string {
  const scope = { followed_groups: "followed groups", group: "one group", virtual_groups: "chosen groups", set: "one set" }[ast.scope.scope];
  return [TYPE_NAMES[ast.content_type] + " in " + scope, phrase.trim() && `“${phrase.trim()}”`,
    ...(ast.member_selector?.node === "and" ? ast.member_selector.value : ast.member_selector ? [ast.member_selector] : []).map(describe),
    branch && describe(branch), ...(within ?? []).map(group => `${GROUP_LABELS[group.key]} is ${group.label}`), ast.set_gate && describeSetGate(ast.set_gate), ast.hide_known_incomplete && "Incomplete files hidden"].filter(Boolean).join(" · ");
}

function MediaChoice<T extends number | string>({ field, values, value, onChange }: {
  field: AttributeKey; values: readonly T[]; value: number | string; onChange: (value: T | "") => void;
}) {
  const custom = value !== "" && !values.some(v => v === value);
  return <select value={String(value)} onChange={e => onChange(values.find(v => String(v) === e.target.value) ?? "")}>
    <option value="">Any</option>
    {custom && <option value={String(value)}>{formatMediaValue(field, value)}</option>}
    {values.map(v => <option key={v} value={String(v)}>{formatMediaValue(field, v)}</option>)}
  </select>;
}

export interface QueryControlsProps {
  onClutterChange?: (enabled: boolean) => void;
  /** Without it, no senders are named while one is typed. */
  client?: Pick<ApiClient, "findSenders">;
  /** Reads the list again in place. */
  refresh?: ViewRefresh;
  query: BrowseQuery;
  onQueryChange: (query: BrowseQuery) => void;
  groups: readonly NewsgroupDto[];
  hierarchy: readonly HierarchyGroup[];
  presentation: Presentation;
  onPresentationChange: (presentation: Presentation) => void;
  thumbnailSize: number;
  onThumbnailSize: (size: number) => void;
  /** The pictures in the rows of the list view. */
  listThumbnails?: ListThumbnails;
  onListThumbnails?: (size: ListThumbnails) => void;
  inspectorOpen: boolean;
  onToggleInspector: () => void;
  onSaveSearch: () => void;
  categoriesOpen: boolean;
  onToggleCategories: () => void;
  collapseDuplicates?: boolean;
  /** Absent when duplicate facts are unavailable. */
  onCollapseDuplicates?: (collapse: boolean) => void;
  collapseArchives?: boolean;
  onCollapseArchives?: (collapse: boolean) => void;
  /** Where the view controls go: beside the page title. Without it they stand above the filters. */
  viewControlsSlot?: HTMLElement | null;
  /** Without it, the controls stand where this component is. */
  toolbar?: ToolbarPlace;
  showContentTabs?: boolean;
  contentTypeCounts?: Partial<Record<ContentType, number>>;
  countsState?: CountsState;
  /** Changes the page size and remembers it. Without it, only this query changes. */
  onPageSize?: (size: number) => void;
}
/** One card for each set, in place of its files. */
const SETS = "sets", OWN_SETS = "own_sets";
/** The attributes that say something about most files stand first in the menu. */
const COMMON_GROUPS: readonly ThreadGroupKey[] = ["sender", "subject_pattern", "subject_start", "file_pattern", "set_number", "release_set", "date_day", "date_month", "group_name", "extension", "size_bucket"];
const PRESENTATIONS = [
  { id: "grid", label: "Grid view", icon: GridIcon }, { id: "gallery", label: "Gallery view", icon: GalleryIcon },
  { id: "details", label: "Details view", icon: ListIcon }, { id: "threaded", label: "Threaded view", icon: ThreadedIcon },
] as const;

/** Where the browse controls are drawn. */
export interface ToolbarPlace {
  /** The menu bar above the results. It stays in view while they scroll. */
  bar: HTMLElement | null;
  /** The place in the bar at the very top. */
  top: HTMLElement | null;
  /** The controls are icon menus in the bar at the very top. */
  collapsed: boolean;
  onCollapsedChange: (collapsed: boolean) => void;
}

/** One icon of the collapsed menu bar, with the controls of its area below it. */
export function IconMenu({ label, title = label, icon, count = 0, active, className = "", children }: {
  label: string; title?: string; icon: ReactNode; count?: number; active?: boolean; className?: string; children: ReactNode;
}) {
  const id = useId();
  return <>
    <button type="button" className="icon-button" popoverTarget={id} aria-label={label} title={label} data-active={active || count > 0 || undefined}>
      {icon}{count > 0 && <span className="icon-count" aria-hidden="true">{count}</span>}</button>
    <section popover="auto" id={id} className={"panel browse-popover icon-menu " + className} aria-label={title}><h3>{title}</h3>{children}</section>
  </>;
}

/** Choices of an icon menu, of which one applies. Choosing one closes the menu. */
export function MenuChoices<T extends string>({ label, value, choices, onChange }: {
  label: string; value: T; choices: readonly { id: T; label: string; icon?: typeof ImageIcon; count?: string | null }[]; onChange: (value: T) => void;
}) {
  return <div className="menu-choices" role="group" aria-label={label}>{choices.map(({ id, label, icon: Icon, count }) =>
    <button type="button" key={id} aria-label={label} aria-pressed={id === value} onClick={event => {
      event.currentTarget.closest<HTMLElement>("[popover]")?.hidePopover?.();
      onChange(id);
    }}>{Icon && <Icon size={18} />}{label}{count && <span className="item-count">{count}</span>}</button>)}</div>;
}

export function QueryControls({ client, onClutterChange, query, onQueryChange, groups, hierarchy, presentation, onPresentationChange,
  thumbnailSize, onThumbnailSize, listThumbnails = "none", onListThumbnails, inspectorOpen, onToggleInspector, onSaveSearch,
  categoriesOpen, onToggleCategories, collapseDuplicates = false, onCollapseDuplicates, collapseArchives = false, onCollapseArchives, viewControlsSlot, onPageSize,
  toolbar, refresh, showContentTabs = false, contentTypeCounts, countsState }: QueryControlsProps) {
  const { ast, phrase, branch } = query;
  const senderId = useId();
  const textDrafts = useTextFilterDrafts();
  const filterPanel = useRef<HTMLElement>(null);
  const filterId = useId();
  const sortId = useId();
  const viewId = useId();
  const noun = presentation === "threaded" ? "files" : ast.projection;
  // A saved view can carry a size that is not in the list.
  const pageSizes = [...new Set([...PAGE_SIZES, ...(ast.page_size === UNLIMITED ? [] : [ast.page_size])])].sort((a, b) => a - b);
  function update(patch: Partial<QueryAst>, resetBranch = false) {
    onQueryChange({ ...query, ast: { ...ast, ...patch }, branch: resetBranch ? null : branch });
  }
  const { opened } = query;
  // What makes up the page is its title, and no filter that could be changed here.
  const selectors = partsOf(ast.member_selector).filter(part => !isPinned(opened, part));
  const within = (query.within ?? []).filter(group => !isPinnedGroup(opened, group));
  function setSelectors(parts: MemberExpr[]) { update({ member_selector: allOf([...opened?.parts ?? [], ...parts]) }); }
  function applyTextFilter(expr: MemberExpr, replaced?: MemberExpr) {
    const at = replaced ? selectors.indexOf(replaced) : -1;
    const others = selectors.filter((s, i) => i === at || JSON.stringify(s) !== JSON.stringify(expr));
    setSelectors(at < 0 ? [...others, expr] : others.map(s => s === replaced ? expr : s));
  }
  function quickFilter(field: AttributeKey, op: "eq" | "gte_i64" | "lte_i64", value: number | string) {
    const parts = selectors.filter(s => !(s.node === "leaf" && s.value.field === field && s.value.op === op));
    if (typeof value === "number") parts.push({ node: "leaf", value: { op: op === "lte_i64" ? op : "gte_i64", field, value } });
    else if (value) parts.push({ node: "leaf", value: { op: "eq", field, value } });
    setSelectors(parts);
  }
  function filterValue(field: AttributeKey, op: string) {
    const s = selectors.find(s => s.node === "leaf" && s.value.field === field && s.value.op === op);
    return s?.node === "leaf" && "value" in s.value ? s.value.value : "";
  }
  const levels = ast.projection === "files" ? query.levels ?? [] : [];
  const ownSets = ast.projection === "sets" && ast.set_gate?.node === "set_tag_eq" && ast.set_gate.value === MY_SETS;
  /** Groups the files, or shows sets in their place. */
  function chooseGrouping(value: string) {
    const sets = value === SETS || value === OWN_SETS;
    // Sets cannot be limited to a group of files, so the groups of the list take the place of their cards.
    if (value === SETS && query.within?.length) { changeLevels([levelFor("release_set")]); return; }
    const second = levels[1]?.key === value ? undefined : levels[1];
    const next = sets || !value ? [] : [levelInstead(levels[0], value as ThreadGroupKey), ...(second ? [second] : [])];
    const was = ast.projection === "sets";
    onQueryChange({ ...query, levels: next, ...(sets && { within: [] }), branch: sets === was ? branch : null, ast: { ...ast, projection: sets ? "sets" : "files",
      ...(value === OWN_SETS ? { set_gate: { node: "set_tag_eq", value: MY_SETS }, include_singletons_in_sets: false } : ownSets && { set_gate: null, include_singletons_in_sets: true }) } });
  }
  function changeLevels(next: ThreadLevelSpec[]) { onQueryChange({ ...query, levels: next }); }
  function chooseScope(mode: string) {
    if (mode === "group" && groups.length) update({ scope: { scope: "group", value: groups[0].group_id } }, true);
    else if (mode === "virtual_groups") update({ scope: { scope: "virtual_groups", value: groups.map(g => g.group_id) } }, true);
    else update({ scope: { scope: "followed_groups" } }, true);
  }
  const senderFilters = selectors.filter(s => describeSender(s) !== null);
  /** One choice at a time. Another one takes its place. */
  function chooseSender(expr: MemberExpr | null) {
    const others = selectors.filter(s => !senderFilters.includes(s));
    setSelectors(expr ? [...others, expr] : others);
  }
  const posted = filterValue("post_date_utc", "gte_i64");
  const mediaFields = mediaFieldsFor(ast.content_type);
  const minimumSize = filterValue("size_bytes", "gte_i64");
  const sizePresets = [10, 100, 1000];
  const listed = new Set(groups.map(group => group.group_id));
  const savedGroups = ast.scope.scope === "virtual_groups" &&
    (ast.scope.value.length !== listed.size || ast.scope.value.some(id => !listed.has(id))) ? ast.scope.value : null;
  const chips = !!(query.clutter || phrase || within.length || selectors.length || ast.hide_known_incomplete || branch || (!ownSets && (ast.set_gate || !ast.include_singletons_in_sets)) || (!opened && ast.scope.scope !== "followed_groups"));
  const threaded = presentation === "threaded";
  const thumbnails = presentation === "grid" || presentation === "gallery";
  const ContentIcon = CONTENT_ICONS[ast.content_type];
  const ViewIcon = PRESENTATIONS.find(({ id }) => id === presentation)!.icon;
  const listPictures = presentation === "details" && !!onListThumbnails && hasPictures(ast.content_type);
  const canFold = ast.projection === "files" && !threaded && !!onCollapseDuplicates;
  const canFoldArchives = ast.projection === "files" && !!onCollapseArchives;
  const chooseContentType = (content_type: ContentType) => { if (content_type !== ast.content_type) update({ content_type }, true); };
  const filterCount = selectors.length + Number(ast.hide_known_incomplete) + Number(!!query.clutter);

  // Each control is written once. The menu bar and its icon menus only arrange them differently.
  const pageSize = <PillSelect label={titleCase(noun) + " per page"} value={ast.page_size} onChange={value => (onPageSize ?? (page_size => update({ page_size })))(Number(value))}>
    {pageSizes.map(size => <option key={size} value={size}>{size.toLocaleString()} per page</option>)}
    <option value={UNLIMITED}>Unlimited</option></PillSelect>;
  const viewOptions = <>
    {thumbnails && <label className="size-slider"><b>Thumbnail size <span>{thumbnailSize} px</span></b>
      <span><ImageIcon size={16} /><input type="range" min="160" max="340" value={thumbnailSize} aria-valuetext={thumbnailSize + " pixels"}
        onChange={e => onThumbnailSize(e.target.valueAsNumber)} /><ImageIcon size={20} /></span></label>}
    {listPictures && <ListThumbnailChoice value={listThumbnails} onChange={onListThumbnails} />}
    {canFold && <div className="setting"><input type="checkbox" id={viewId + "fold"} aria-describedby={viewId + "fold-help"} checked={collapseDuplicates}
      onChange={e => onCollapseDuplicates(e.target.checked)} />
      <label htmlFor={viewId + "fold"}>Fold identical files shown</label>
      <small id={viewId + "fold-help"}>Folds the same post and files with the same content. Files that only have similar names stay apart.</small></div>}
    {canFoldArchives && <div className="setting"><input type="checkbox" id={viewId + "fold-archives"} aria-describedby={viewId + "fold-archives-help"} checked={collapseArchives}
      onChange={e => onCollapseArchives(e.target.checked)} />
      <label htmlFor={viewId + "fold-archives"}>Collapse archive parts</label>
      <small id={viewId + "fold-archives-help"}>Combines multi-volume archive parts (.part01.rar, .r00, .001) into one row and flags missing parts.</small></div>}
  </>;
  const refreshButton = refresh && <button type="button" className="icon-button" aria-label="Refresh" aria-keyshortcuts="r" title="Refresh (r)" aria-busy={refresh.busy} onClick={refresh.refresh}><RefreshIcon /></button>;
  const detailsButton = <button type="button" className="icon-button" aria-label="Details" aria-keyshortcuts="i" aria-expanded={inspectorOpen}
    title="Details panel (i)" onClick={onToggleInspector}><PanelRightIcon /></button>;
  const toolbarToggle = toolbar && <button type="button" className="icon-button" data-toolbar-toggle="" aria-keyshortcuts="t" aria-expanded={!toolbar.collapsed}
    aria-label={toolbar.collapsed ? "Show the full menu bar" : "Collapse the menu bar"} title={toolbar.collapsed ? "Show the full menu bar (t)" : "Collapse the menu bar into icons at the top (t)"}
    onClick={() => toolbar.onCollapsedChange(!toolbar.collapsed)}>{toolbar.collapsed ? <ChevronDownIcon /> : <ChevronUpIcon />}</button>;
  const viewControls = <div className="view-controls">
    <button type="button" className="pill save-search" title="Save this search" onClick={onSaveSearch}><BookmarkIcon size={16} /><span>Save search</span></button>
    {pageSize}
    {/* Before the toggles, so that they stay under the pointer when this button goes away. */}
    {(thumbnails || listPictures || canFold || canFoldArchives) && <><button type="button" className="icon-button view-options-button" popoverTarget={viewId} aria-label="View options"
      title="View options"><SlidersIcon /></button>
    <section popover="auto" id={viewId} className="panel browse-popover" aria-label="View options"><h3>View options</h3>{viewOptions}</section></>}
    <div className="view-toggles" role="group" aria-label="Presentation">{PRESENTATIONS.map(({ id, label, icon: Icon }) =>
      <button type="button" key={id} aria-label={label} title={label} aria-pressed={presentation === id}
        onClick={() => onPresentationChange(id)}><Icon /><span className="wide-label">{label}</span></button>)}</div>
    {refreshButton}
    {detailsButton}
    {toolbarToggle}
  </div>;
  const textFilter = <>
    {onClutterChange && <label className="check-row"><input type="checkbox" checked={!!query.clutter}
      onChange={e => onClutterChange(e.target.checked)} /> Clutter filter</label>}
    <TextFilters {...textDrafts} onApply={applyTextFilter} />
    <label>Completeness <select aria-label="File completeness" value={filterValue("completeness", "eq")} onChange={e => quickFilter("completeness", "eq", e.target.value)}>
      <option value="">Any</option>{COMPLETENESS_FILTERS.map(([value, label]) => <option key={value} value={value}>{label}</option>)}</select></label>
    <label className="check-row"><input type="checkbox" checked={ast.hide_known_incomplete} onChange={e => update({ hide_known_incomplete: e.target.checked })} />
      Hide incomplete files</label>
    {!threaded && ast.projection === "sets" && <label className="check-row"><input type="checkbox" checked={ast.include_singletons_in_sets}
      onChange={e => update({ include_singletons_in_sets: e.target.checked })} /> Include files that belong to no sequence</label>}
    {mediaFields.length > 0 && <fieldset className="media-filters"><legend>Read from the file</legend>
      <label>Minimum resolution <MediaChoice field="pixel_count" values={[500_000, 2_000_000, 8_000_000]}
        value={filterValue("pixel_count", "gte_i64")} onChange={v => quickFilter("pixel_count", "gte_i64", v)} /></label>
      {ast.content_type !== "photos" && <>
        <label>Minimum duration <MediaChoice field="duration_ms" values={[60_000, 600_000, 1_200_000, 3_600_000]}
          value={filterValue("duration_ms", "gte_i64")} onChange={v => quickFilter("duration_ms", "gte_i64", v)} /></label>
        <label>Maximum duration <MediaChoice field="duration_ms" values={[60_000, 600_000, 1_200_000, 3_600_000]}
          value={filterValue("duration_ms", "lte_i64")} onChange={v => quickFilter("duration_ms", "lte_i64", v)} /></label>
        <label>Video codec <MediaChoice field="video_codec" values={VIDEO_CODECS}
          value={filterValue("video_codec", "eq")} onChange={v => quickFilter("video_codec", "eq", v)} /></label>
        <label>Audio codec <MediaChoice field="audio_codec" values={AUDIO_CODECS}
          value={filterValue("audio_codec", "eq")} onChange={v => quickFilter("audio_codec", "eq", v)} /></label>
      </>}
      <p className="muted">Only files that you previewed or downloaded have these values.</p>
    </fieldset>}
  </>;
  const buildRule = useBuildRule();
  const scopeControls = !opened && <>
    <PillSelect label="Scope" icon={<GroupsIcon size={16} />} active={ast.scope.scope !== "followed_groups"} value={savedGroups ? "saved_groups" : ast.scope.scope} onChange={chooseScope}>
      {savedGroups && <option value="saved_groups">Saved groups ({savedGroups.map(id => groups.find(g => g.group_id === id)?.group_name ?? "#" + id).join(", ") || "none"})</option>}
      <option value="followed_groups">Followed groups</option>
      <option disabled={!groups.length} value="group">Single group</option>
      <option disabled={!groups.length} value="virtual_groups">All listed groups</option>
      {ast.scope.scope === "set" && <option value="set">Set {ast.scope.value}</option>}
    </PillSelect>
    {ast.scope.scope === "group" && <PillSelect label="Group" active value={ast.scope.value}
      onChange={value => update({ scope: { scope: "group", value } }, true)}>
      {groups.map(g => <option value={g.group_id} key={g.group_id}>{g.group_name}</option>)}</PillSelect>}
  </>;
  /** Every file on the page of a sender is from that sender, so there is nothing to choose. */
  const oneSender = !!opened?.parts.some(isOneSender);
  const senderFields = (close?: () => void) => <SenderFilter client={client} contentType={ast.content_type} applied={senderFilters.length > 0}
    common={(hierarchy.find(h => h.key === "sender")?.buckets ?? []).flatMap(b => b.value ?? []).slice(0, 8)} onChoose={expr => { chooseSender(expr); close?.(); }} />;
  const ageAndSize = <>
    <PillSelect label="Posted within" icon={<CalendarIcon size={16} />} active={posted !== ""} value={posted ? "applied" : ""}
      onChange={value => quickFilter("post_date_utc", "gte_i64", value ? Math.floor(Date.now()/1000) - Number(value)*86400 : "")}>
      <option value="">Any age</option>{posted !== "" && <option disabled value="applied">Since {formatDay(Number(posted))}</option>}
      {[1,7,30,90].map(d => <option key={d} value={d}>{d === 1 ? "Last day" : `Last ${d} days`}</option>)}</PillSelect>
    <PillSelect label="Minimum file size" icon={<DatabaseIcon size={16} />} active={minimumSize !== ""} value={minimumSize}
      onChange={value => quickFilter("size_bytes", "gte_i64", value ? Number(value) : "")}>
      <option value="">Any size</option>{minimumSize !== "" && !sizePresets.some(mb => mb * 1000000 === minimumSize) &&
        <option value={minimumSize}>At least {formatBytes(Number(minimumSize))}</option>}{sizePresets.map(mb => <option key={mb} value={mb*1000000}>At least {formatBytes(mb * 1_000_000)}</option>)}</PillSelect>
  </>;
  const groupOptions = (without?: ThreadGroupKey) => {
    const keys = groupKeysFor(ast.content_type).filter(key => key !== without);
    const option = (key: ThreadGroupKey) => <option key={key} value={key}>{GROUP_LABELS[key]}</option>;
    return <>{COMMON_GROUPS.filter(key => keys.includes(key)).map(option)}<optgroup label="More">{keys.filter(key => !COMMON_GROUPS.includes(key)).map(option)}</optgroup></>;
  };
  const cards = ast.projection === "sets";
  const groupControl = !threaded && <>
    <PillSelect label="Group by" text="Group by" icon={<LayersIcon size={16} />} active={cards || levels.length > 0}
      value={ownSets ? OWN_SETS : cards ? SETS : levels[0]?.key ?? ""} onChange={chooseGrouping}>
      <option value="">None</option><optgroup label="Sets as cards"><option value={SETS}>Sequence, one card each</option><option value={OWN_SETS}>My sets</option></optgroup>
      {groupOptions()}</PillSelect>
    {levels.length > 0 && <PillSelect label="Then group by" text="then by" active={levels.length > 1} value={levels[1]?.key ?? ""}
      onChange={value => changeLevels(value ? [levels[0], levelInstead(levels[1], value as ThreadGroupKey)] : [levels[0]])}>
      <option value="">Nothing else</option>{groupOptions(levels[0].key)}</PillSelect>}
    <GroupSort levels={levels} onChange={changeLevels} />
  </>;
  const sortTitle = threaded || levels.length ? "Sort files" : "Sort";
  const sortEditor = <SortEditor mediaFields={mediaFields} keys={ast.sort_keys} onChange={sort_keys => update({ sort_keys })} />;
  // What a rule can say too. Files that are left out because they are incomplete, and sets, are only about the list.
  const phraseText = phrase.trim();
  const ruleExpr = chips ? together("and", [...selectors, branch, !!phraseText && { node: "or", value: [{ node: "leaf", value: { op: "contains", field: "subject", value: phraseText.toLowerCase() } },
    { node: "leaf", value: { op: "matches", field: "filename", value: phraseText.replace(/[*?\\]/g, "\\$&") } }] }]) : null;
  const appliedFilters = chips && <div className="filter-chips" aria-label="Applied filters" role="group">
    {query.clutter && onClutterChange && <button type="button" className="chip" aria-label="Turn off clutter filter" onClick={() => onClutterChange(false)}>Clutter filter <CloseIcon size={14} /></button>}
    {phrase && <button type="button" className="chip" aria-label={"Remove search " + phrase} onClick={() => onQueryChange({ ...query, phrase: "" })}>“{phrase}” <CloseIcon size={14} /></button>}
    {selectors.map((s, i) => {
      const words = describe(s), filter = readFilter(s);
      const remove = () => setSelectors(selectors.filter((_, j) => i !== j));
      if (!filter) return <button type="button" className="chip" key={i} aria-label={"Remove " + words} onClick={remove}>{words} <CloseIcon size={14} /></button>;
      return <span className="chip chip-pair" key={i} data-exclude={filter.exclude || undefined}>
        <button type="button" aria-label={"Change " + words} title={words} onClick={() => {
          textDrafts.edit(filter, s);
          const panel = filterPanel.current;
          if (panel && !panel.matches(":popover-open")) panel.showPopover?.();
        }}>{words}</button>
        <button type="button" aria-label={"Remove " + words} title="Remove" onClick={remove}><CloseIcon size={14} /></button></span>;
    })}
    {within.map(group => <button type="button" className="chip" key={group.key} aria-label={`Remove ${GROUP_LABELS[group.key]} is ${group.label}`}
      onClick={() => onQueryChange({ ...query, within: query.within!.filter(other => other !== group) })}>{GROUP_LABELS[group.key]} is <ValueName>{group.label}</ValueName> <CloseIcon size={14} /></button>)}
    {ast.hide_known_incomplete && <button type="button" className="chip" aria-label="Show incomplete files again" onClick={() => update({ hide_known_incomplete: false })}>Incomplete files hidden <CloseIcon size={14} /></button>}
    {ast.set_gate && !ownSets && <button type="button" className="chip" onClick={() => update({ set_gate: null })} aria-label={"Remove set filter: " + describeSetGate(ast.set_gate)}>{describeSetGate(ast.set_gate)} <CloseIcon size={14} /></button>}
    {!ast.include_singletons_in_sets && !ownSets && <button type="button" className="chip" aria-label="Include files that belong to no sequence" onClick={() => update({ include_singletons_in_sets: true })}>Only sequences <CloseIcon size={14} /></button>}
    {branch && <button type="button" className="chip" aria-label={"Remove category " + describe(branch)} onClick={() => onQueryChange({ ...query, branch: null })}>{describe(branch)} <CloseIcon size={14} /></button>}
    <button type="button" className="link-button" onClick={() => { if (query.clutter) onClutterChange?.(false); onQueryChange(clearBrowseFilters(query)); }}>Clear all</button>
    {buildRule && ruleExpr && <button type="button" className="link-button" title="Opens the rule builder with these filters, to hide, block or protect such files" onClick={() => buildRule({ axis: "hide", expr: ruleExpr, contentType: ast.content_type })}>Make a rule…</button>}
  </div>;

  if (toolbar?.collapsed) return toolbar.top && createPortal(<div className="icon-menus" role="group" aria-label="Browse controls">
    {showContentTabs && <IconMenu label="Content type" icon={<ContentIcon />}><MenuChoices label="Content type" value={ast.content_type} onChange={chooseContentType}
      choices={contentTypes.map(id => ({ id, label: TYPE_NAMES[id], icon: CONTENT_ICONS[id], count: typeCount(contentTypeCounts?.[id], countsState) }))} /></IconMenu>}
    <IconMenu label="View" icon={<ViewIcon />}><MenuChoices label="Presentation" value={presentation} choices={PRESENTATIONS} onChange={onPresentationChange} />
      {pageSize}{viewOptions}</IconMenu>
    <IconMenu label="Filters" className="filter-popover" icon={<FilterIcon />} count={filterCount} active={chips}>
      {appliedFilters}{scopeControls}{ageAndSize}
      {!oneSender && senderFields()}
      {textFilter}</IconMenu>
    <button type="button" className="icon-button" aria-label="Counts" title="Counts by sender, subject and more" aria-expanded={categoriesOpen} onClick={onToggleCategories}><CountsIcon /></button>
    {groupControl && <IconMenu label="Grouping" icon={<LayersIcon />} active={cards || levels.length > 0}>{groupControl}</IconMenu>}
    <IconMenu label={sortDescription(ast.sort_keys)} title={sortTitle} icon={<SortIcon />}>{sortEditor}</IconMenu>
    <button type="button" className="icon-button" aria-label="Save search" title="Save this search" onClick={onSaveSearch}><BookmarkIcon /></button>
    {refreshButton}
    {detailsButton}
    {toolbarToggle}
  </div>, toolbar.top);

  const bar = <div className="query-controls">
    {showContentTabs && <ContentTabs counts={contentTypeCounts} countsState={countsState} value={ast.content_type} onChange={chooseContentType} />}
    {viewControlsSlot ? createPortal(viewControls, viewControlsSlot) : viewControls}
    <div className="toolbar-row filter-row" role="group" aria-label="Browse controls">
      <button type="button" className="pill pill-menu" popoverTarget={filterId}><FilterIcon size={16} />Filters
        {filterCount > 0 && <span className="pill-count" aria-hidden="true">{filterCount}</span>}
        <ChevronDownIcon size={16} /></button>
      <section popover="auto" id={filterId} ref={filterPanel} className="panel browse-popover filter-popover" aria-label="Filters">
        <h3>Filters</h3>
        {textFilter}
      </section>
      {scopeControls}
      {!oneSender && <><button type="button" className="pill pill-menu" popoverTarget={senderId} data-active={senderFilters.length > 0 || undefined}><UserIcon size={16} />
        <span className="pill-text">{senderFilters.length ? senderFilters.map(describeSender).join(", ") : "Any sender"}</span><ChevronDownIcon size={16} /></button>
      <section popover="auto" id={senderId} className="panel browse-popover sender-popover" aria-label="Sender">
        {senderFields(() => document.getElementById(senderId)?.hidePopover?.())}</section></>}
      {ageAndSize}
      <button type="button" className="pill" aria-expanded={categoriesOpen} data-active={categoriesOpen || undefined} onClick={onToggleCategories}><CountsIcon size={16} />Counts</button>
      <div className="toolbar-end">
        {groupControl}
        <button type="button" className="pill pill-menu" popoverTarget={sortId} aria-label={sortDescription(ast.sort_keys)}>
          <SortIcon size={16} /><span className="pill-label">{sortTitle}</span>{sortSummary(ast.sort_keys)}<ChevronDownIcon size={16} /></button>
        <div popover="auto" id={sortId} className="panel browse-popover sort-popover" aria-label="Sort options">
          <h3>{sortTitle === "Sort" ? "Sort" : "Sort files in each group"}</h3>{sortEditor}</div>
      </div>
    </div>
    {appliedFilters}
  </div>;
  return toolbar ? toolbar.bar && createPortal(bar, toolbar.bar) : bar;
}
