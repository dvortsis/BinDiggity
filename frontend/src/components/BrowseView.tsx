import { useDeferredValue, useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type KeyboardEvent, type ReactNode } from "react";
import { errorText, isHandedOver, type ApiClient } from "../api";
import type { ActionKind, AttributeKey, ContentType, DecimalId, FacetDimension, FileRowDto, GroupHeadingDto, NewsgroupDto, Presentation, SelectionResponse, SetRowDto, SortKey, ThreadLevelSpec, ThreadPathSegment } from "../contracts";
import { DEFAULT_THREAD_LEVELS, buildDefaultQueryAst } from "../contracts";
import { QueryControls, clearBrowseFilters, contentTypes, type BrowseQuery, type ToolbarPlace } from "./BrowseQueryControls";
import { catalogQuery } from "./clutter";
import { TrayRow } from "./backgroundWork";
import { countLabel, policyKey, totalLabel, rowKey, resolveSelectionFiles, useBrowsePage, type BrowsePage, type Place } from "./browseCatalog";
import { downloadStatus, QUEUING, ArchiveToggle, FileProblems, FileTypeIcon, fileName, PhotoThumbnail, relativeAge, useOperation } from "./FileDetails";
import { VideoStill } from "./VideoStill";
import { loadInView } from "./inView";
import { takeTurns } from "../turns";
import { hasPictures, isListThumbnails, LIST_THUMBNAILS, type ListThumbnails } from "./listThumbnails";
import { checkResult } from "./ContentChecks";
import { ConfirmButton } from "./ConfirmButton";
import { DEFAULT_CLICKS, type ClickActions, type FileClick, type SetClick } from "./clickActions";
import { openMenu, openMenuBelow, usePageMenu } from "./contextMenu";
import { filesOfGroup, groupedOptions, headingLabel, isGrouped, segments } from "./grouping";
import { threadDownload, type ThreadOrigin } from "./threadRows";
import { filesOfBranch, headingKey, headingMarks, knownGroups, MarkBox, shownFiles } from "./groupSelection";
import { groupCopies, headingFacts, onlyGroup, useItemMenus } from "./itemMenus";
import { selectionEntries } from "./selectionMenu";
import { FolderIcon, FileIcon, LayersIcon, PlayIcon, InfoIcon, ImageIcon, VideoIcon, ArchiveIcon, CloseIcon,
  ChevronDownIcon, ChevronLeftIcon, ChevronRightIcon, ChevronUpIcon, CheckCircleIcon, FilterIcon, DownloadIcon, MoreIcon, BookmarkIcon, NzbIcon, PreviewIcon } from "./Icons";
import { QuickPreviewDialog } from "./QuickPreviewDialog";
import { refreshEntry, type ViewRefresh } from "./viewRefresh";
import { collapseDuplicates, fileSize, StatusBadges, useFileStatuses } from "./FileEvidence";
import { PresetDownloadDialog } from "./PresetDownloads";
import { filesInGroup, formatBytes, formatDay, formatUtc, plural, senderName, totalSize, type CountsState, TYPE_NAMES } from "./format";
import { headingPart, headingRow, isOneSender, openedPath, openEntries, partsAround } from "./openedPart";
import { suggestedName } from "./SetDialog";
import { CategoryFacetsPanel } from "./CategoryFacetsPanel";
import { LoadMore, LongList, useViewportCheck } from "./LongList";
import { ThreadedBrowseView } from "./ThreadedBrowseView";
import type { StartExport } from "./nzbExport";
import { UndoToast, useUndoNotice, type UndoNotice } from "./UndoToast";
import { editableTarget, ignoreKey, openPopover, MODAL_SELECTOR } from "./interaction";
import { Skeleton, useBriefly } from "./Skeleton";
import { isHeld, ListJobNote, useJobOnPage, useListJob } from "./listJobs";
import { groupingText, isNarrowed, readingText, useJobSince, useSince, Working, WorkingBar } from "./Working";
import { SearchInstead } from "./SearchInstead";
import { useSingleCharacterShortcuts } from "./ShortcutsDialog";
import { ValueName } from "./GroupName";
import { off } from "./tip";

export { useBrowsePage };
export type { BrowsePage, BrowseQuery };
type Row = FileRowDto | SetRowDto;
export interface BrowseViewProps {
  onClutterChange?: (enabled: boolean) => void;
  client: ApiClient;
  query: BrowseQuery;
  page: BrowsePage;
  onQueryChange: (query: BrowseQuery) => void;
  onPageSize?: (size: number) => void;
  presentation: Presentation;
  onPresentationChange: (presentation: Presentation) => void;
  groups: readonly NewsgroupDto[];
  providerCount: number | null;
  showFileTypeIcons: boolean;
  showContentTabs?: boolean;
  /** Changes when the catalog does. */
  catalogTick?: number;
  contentTypeCounts?: Partial<Record<ContentType, number>>;
  countsState?: CountsState;
  threadLevels?: ThreadLevelSpec[];
  onThreadLevelsChange?: (levels: ThreadLevelSpec[]) => void;
  onUndoNotice?: (notice: UndoNotice) => void;
  inspectorOpen: boolean;
  onToggleInspector: () => void;
  onSaveSearch: () => void;
  onActiveItem: (item: Row | null) => void;
  onInspect: (item: Row) => void;
  onInspectSet: (id: DecimalId) => void;
  onPreview: (file: FileRowDto, sequence: FileRowDto[]) => void;
  /** What a click does. The page carries it out, except for selecting. */
  clicks?: ClickActions;
  onOpenFile?: (how: FileClick, file: FileRowDto, sequence: FileRowDto[]) => void;
  onOpenSet?: (how: SetClick, set: SetRowDto) => void;
  onRefresh: () => void;
  /** Reads the list again in place, from its button and the menu. */
  refresh?: ViewRefresh;
  onStatus: (message: string) => void;
  onBranchSelection?: (selection: BranchSelection, response: Awaited<ReturnType<ApiClient["createSelectionFromQuery"]>>) => void;
  onFollowGroup: () => void;
  onProviders: () => void;
  initialSelection?: readonly DecimalId[];
  onImportNzb: () => void;
  onExportNzb: StartExport;
  onManagePresets?: () => void;
  /** Where the view controls go, beside the page title. */
  viewControlsSlot?: HTMLElement | null;
  /** Where the tabs and filters go, and whether they are icon menus. Without it they stand above the results. */
  toolbar?: ToolbarPlace;
  /** Opens the page like this, for a job that made such a list. Another object starts anew. */
  start?: ListStart;
  onSelectionChange?: (projection: "sets" | "files", ids: readonly DecimalId[]) => void;
  /** Leaves the page of a part of a list. */
  onBack?: () => void;
}

export interface ListStart { allTypes?: boolean; counts?: FacetDimension; /** The branch of the threaded view that is open. */ path?: ThreadPathSegment[] }

/** Names a query for its selection, which another page size or grouping does not change. */
export function selectionQueryKey({ levels: _, opened: __, ...query }: BrowseQuery) {
  return JSON.stringify({ ...query, within: query.within ?? [], ast: { ...query.ast, page_size: 0 } });
}

/** What the list draws: the files and sets, and the headings between them. */
type Entry = Row | GroupHeadingDto | { archiveId: DecimalId; member: FileRowDto; members: FileRowDto[] };
const isHeading = (entry: Entry): entry is GroupHeadingDto => "path" in entry;
const entryKey = (entry: Entry) => isHeading(entry) ? headingRow(entry) :
  "archiveId" in entry ? `part/${entry.archiveId}/${entry.member.file_id}` : rowKey(entry);

/** The server names the files of a group up to this number. */
const MOST_FILES = 100_000;
type Thread = ReturnType<typeof threadDownload>;
export interface BranchSelection {
  kind: "download_matching";
  label: string;
  thread: Thread;
  query: Parameters<ApiClient["queryGrouped"]>[0];
  options: Parameters<ApiClient["queryGrouped"]>[1];
}
type FrozenManifest = Omit<SelectionResponse, "digest_hex" | "meta"> & {
  thread?: Thread; kind: ActionKind; count: number; branchSelection?: BranchSelection;
};
export type BranchManifest = FrozenManifest & { branchSelection: BranchSelection };

/** The manifest response gives totals only. Server wildcard ThreadDownload preserves folder destinations without re-paging. */
async function enqueueFrozen(client: ApiClient, manifest: FrozenManifest) {
  const { thread } = manifest;
  const receipt = await (thread ? client.enqueueManifestDownload(manifest.manifest_id, thread) : client.enqueueManifestDownload(manifest.manifest_id));
  return isHandedOver(receipt) ? QUEUING : downloadStatus(receipt, `Queued ${plural(receipt.jobs.length, "download")}.`);
}

/** A prepared branch can finish after the reader has left Browse. */
export function BranchQuestion({ client, manifest, onStatus, onDismiss, onRefresh }: {
  client: ApiClient; manifest: BranchManifest; onStatus: (message: string) => void; onDismiss: () => void; onRefresh: () => void;
}) {
  const { busy, run, error, pending } = useOperation();
  return <TrayRow label="Download branch" phase="question" title={`${manifest.branchSelection.label} · ${describeManifest(manifest)}`}
    actions={<><button type="button" className="primary-btn" disabled={busy || !manifest.count}
      onClick={() => void run(async () => {
        onStatus(await enqueueFrozen(client, manifest)); onDismiss(); onRefresh();
      }, "Preparing download folders")}>Start download</button>
      <button type="button" disabled={busy} onClick={onDismiss}>Cancel</button></>}>
    {error ? <span role="alert">{error}</span> : pending}
  </TrayRow>;
}
const NO_IDS: readonly DecimalId[] = [];
/** The value, when all have the same. */
function shared(values: readonly (string | null | undefined)[]) { return values.length && values.every(value => value === values[0]) ? values[0] ?? "" : ""; }
function merge(old: readonly DecimalId[], ids: readonly DecimalId[], on: boolean) {
  if (on) return [...new Set([...old, ...ids])];
  const gone = new Set(ids);
  return old.filter(id => !gone.has(id));
}
function rowId(row: Row) { return "file_id" in row ? row.file_id : row.set_id; }
function memberIdsOf(row: FileRowDto) { return row.collapsed_archive?.member_file_ids ?? [row.file_id]; }
function rowName(row: Row) { return "file_id" in row ? fileName(row) : row.title ?? "Set " + row.set_id; }
/** What a frozen selection will do, before it is started. */
function leftOut(m: FrozenManifest) { return (m.excluded_blocked_count ?? 0) + (m.excluded_hidden_count ?? 0); }
function describeManifest(m: FrozenManifest) {
  const left = leftOut(m);
  const count = m.count - left;
  if (count <= 0) return left ? "Nothing to do. All of the files you selected are hidden or blocked." : "Nothing to do. The selection holds no files.";
  const known = m.known_bytes ? formatBytes(m.known_bytes) : null;
  const size = m.unknown_size_count ? (known ? `at least ${known}` : "size unknown") : known;
  return `${m.kind === "delete_local_copy" ? "Delete the downloaded copies of" : "Download"} ${plural(count, "file")}` + (size && m.kind !== "delete_local_copy" ? ` (${size})?` : "?") +
    (left ? ` ${plural(left, "hidden or blocked file is", "hidden or blocked files are")} left out.` : "");
}
/** Columns of the Details table. Their widths are set in the style sheet, because a long list draws only the rows in view. */
const COLUMNS: { id: string; label: string; field?: AttributeKey; first?: SortKey["direction"] }[] = [
  { id: "select", label: "Select" }, { id: "name", label: "Name", field: "filename", first: "asc" },
  { id: "type", label: "Type", field: "extension", first: "asc" }, { id: "size", label: "Size", field: "size_bytes", first: "desc" },
  { id: "posted", label: "Posted", field: "post_date_utc", first: "desc" }, { id: "sender", label: "Sender", field: "sender", first: "asc" },
  { id: "status", label: "Status", field: "completeness", first: "asc" }, { id: "actions", label: "Actions" },
];
const VIEW_KEY = "bindiggity.browseView";
export function savedView(): { size: number; collapse: boolean; collapseArchives: boolean; rows: ListThumbnails } {
  try {
    const { size, collapse, collapseArchives, rows } = JSON.parse(localStorage.getItem(VIEW_KEY) ?? "{}") as { size?: unknown; collapse?: unknown; collapseArchives?: unknown; rows?: unknown };
    return { size: typeof size === "number" && size >= 160 && size <= 340 ? size : 236, collapse: collapse === true, collapseArchives: collapseArchives === true, rows: isListThumbnails(rows) ? rows : "none" };
  } catch { return { size: 236, collapse: false, collapseArchives: false, rows: "none" }; }
}
const MEDIA_ICONS: Record<ContentType, typeof ImageIcon> = { photos: ImageIcon, videos: VideoIcon, archives: ArchiveIcon, nzb: NzbIcon, unidentified: FileIcon };

/** A designed tile for media without a decoded thumbnail. */
function MediaTile({ file, showIcons }: { file: FileRowDto; showIcons: boolean }) {
  const Icon = MEDIA_ICONS[file.content_type];
  return <div className="file-cover" data-medium={file.content_type} aria-hidden="true">
    {file.content_type === "videos" ? <span className="play-glyph"><PlayIcon /></span> :
      showIcons ? <FileTypeIcon file={file} showIcons /> : <Icon />}
    <b>{file.extension?.replace(/^\./, "").toUpperCase() || TYPE_NAMES[file.content_type]}</b>
  </div>;
}

function Thumb({ file, client, showIcons, width }: { file: FileRowDto; client: ApiClient; showIcons: boolean; width: number }) {
  if (file.content_type === "photos") return <PhotoThumbnail client={client} file={file} width={width} />;
  const tile = <MediaTile file={file} showIcons={showIcons} />;
  return file.content_type === "videos" ? <VideoStill client={client} file={file} width={width}>{tile}</VideoStill> : tile;
}

/** Few at a time, so that the covers never hold every connection while the next files of the list are read. */
const loadCover = takeTurns(3);

/** Reads the first four permitted members while the card is in view, for the mosaic and its byline. */
function useSetSample(client: ApiClient, set: SetRowDto, root: React.RefObject<HTMLElement | null>) {
  const [sample, setSample] = useState<FileRowDto[] | null>(null);
  useEffect(() => {
    setSample(null);
    if (!root.current || typeof IntersectionObserver === "undefined") return;
    const ast = { ...buildDefaultQueryAst(set.content_type), scope: { scope: "set" as const, value: set.set_id },
      hierarchy_keys: [], page_size: 4 };
    return loadInView(root.current, 150, (signal, done) => {
      const show = (files: FileRowDto[]) => { if (!signal.aborted) { done(); setSample(files); } };
      loadCover(() => client.queryCatalog({ ast }, signal), signal).then(
        result => show(result.items.filter((item): item is FileRowDto => "file_id" in item).slice(0, 4)), () => show([]));
    });
  }, [client, set.set_id, set.content_type, root]);
  return sample;
}

function SetMosaic({ set, sample, client, showIcons, width }: { set: SetRowDto; sample: FileRowDto[] | null; client: ApiClient; showIcons: boolean; width: number }) {
  const shown = sample ?? [];
  // The lead picture takes about half of the mosaic, and the others share the rest.
  const share = (index: number) => shown.length === 1 ? 1 : index === 0 ? .6 : .35;
  const extra = set.eligible_count - shown.length;
  return <div className="set-cover" data-count={shown.length} data-extra={extra > 0 || undefined} aria-hidden="true">
    {shown.length ? shown.map((file, index) => <Thumb key={file.file_id} file={file} client={client} showIcons={showIcons} width={width * share(index)} />) :
      <span className="set-cover-empty"><FolderIcon /></span>}
    {shown.length > 0 && extra > 0 && <span className="cover-extra"><ImageIcon size={16} />+{extra.toLocaleString()}</span>}
  </div>;
}

/** Why the actions on a list are off after it failed to load. */
const NOT_READ = "The list could not be read. Refresh it first.";

export function BrowseView(props: BrowseViewProps) {
  const undo = useUndoNotice();
  const [levels, setLevels] = useState(props.threadLevels ?? DEFAULT_THREAD_LEVELS);
  useEffect(() => { if (props.threadLevels) setLevels(props.threadLevels); }, [props.threadLevels]);
  const { start } = props;
  const [allTypes, setAllTypes] = useState(!!start?.allTypes);
  const [{ size, collapse, collapseArchives, rows }, setView] = useState(savedView);
  useEffect(() => {
    try { localStorage.setItem(VIEW_KEY, JSON.stringify({ size, collapse, collapseArchives, rows })); } catch { /* Storage may be disabled. */ }
  }, [size, collapse, collapseArchives, rows]);
  const [categoriesOpen, setCategoriesOpen] = useState(!!start?.counts);
  const started = useRef(start);
  if (started.current !== start) {
    started.current = start;
    if (start) { setAllTypes(!!start.allTypes); if (start.counts) setCategoriesOpen(true); }
  }
  const [manifest, setManifest] = useState<FrozenManifest | null>(null);
  const merged = useRef<{ key: string; id: DecimalId } | null>(null);
  const { query, page, showContentTabs = true } = props;
  const selectionKind = props.presentation === "threaded" ? "files" : query.ast.projection;
  const queryKey = selectionQueryKey(query);
  const selectionScope = JSON.stringify([queryKey, selectionKind, props.presentation === "threaded" && allTypes]);
  const lastSelectionScope = useRef(selectionScope);
  const snapshot = queryKey + "/" + policyKey(page.result?.meta);
  /** What was selected in each list that has a page of one of its parts on top of it. */
  const covered = useRef<{ scope: string; ids: readonly DecimalId[] }[]>([]);
  const reported = useRef<{ scope: string; ids: readonly DecimalId[] } | null>(null);
  const depth = openedPath(query).length, shownDepth = useRef(depth);
  if (depth > shownDepth.current && reported.current) covered.current[shownDepth.current] = reported.current;
  useEffect(() => { shownDepth.current = depth; covered.current.length = Math.min(covered.current.length, depth + 1); }, [depth]);
  const before = covered.current[depth]?.scope === selectionScope ? covered.current[depth].ids : null;
  useEffect(() => {
    if (merged.current?.key === snapshot) merged.current = null;
  }, [snapshot]);
  const since = useSince(JSON.stringify(query), !page.cancelled && (page.loading || !!page.result?.pending));
  // Before the first provider and the first file there is nothing to filter, and the way to begin should stand out.
  const nothingYet = !props.onClutterChange && props.providerCount === 0 && !props.countsState && !!props.contentTypeCounts && !Object.values(props.contentTypeCounts).some(Boolean) &&
    !page.result?.items.length && JSON.stringify(clearBrowseFilters(query)) === JSON.stringify({ ...query, within: query.within ?? [] });
  const panel = { id: "browse-content-panel", tabIndex: 0, ...(showContentTabs && !props.toolbar?.collapsed
    ? { role: "tabpanel", "aria-labelledby": "tab-" + query.ast.content_type }
    : { role: "region", "aria-label": TYPE_NAMES[query.ast.content_type] + " results" }) };
  return <section className="browse-workspace" aria-label="Browse">
    {!nothingYet && <QueryControls {...props} onQueryChange={next => props.onQueryChange(next.ast.content_type === query.ast.content_type
      ? next : { ...next, branch: query.branch })} showContentTabs={showContentTabs} hierarchy={page.result?.hierarchy ?? []}
      thumbnailSize={size} onThumbnailSize={size => setView(view => ({ ...view, size }))}
      listThumbnails={rows} onListThumbnails={rows => setView(view => ({ ...view, rows }))}
      categoriesOpen={categoriesOpen} onToggleCategories={() => setCategoriesOpen(!categoriesOpen)}
      collapseDuplicates={collapse} onCollapseDuplicates={typeof props.client.getFileStatuses === "function" ? collapse => setView(view => ({ ...view, collapse })) : undefined}
      collapseArchives={query.collapse_archives ?? collapseArchives} onCollapseArchives={next => {
        setView(view => ({ ...view, collapseArchives: next }));
        props.onQueryChange({ ...query, collapse_archives: next });
      }} />}
    <div {...panel}>
      <CategoryFacetsPanel {...props} open={categoriesOpen} startDimension={start?.counts} snapshot={snapshot} onUndoNotice={props.onUndoNotice ?? undo.onUndoNotice} />
      {/* The tree reads itself again when rules change, without starting anew. */}
      <Results key={(props.presentation === "threaded" ? "" : snapshot) + selectionScope} {...props} since={since} allTypes={allTypes} onAllTypesChange={setAllTypes}
        threadLevels={levels} onThreadLevelsChange={next => { setLevels(next); props.onThreadLevelsChange?.(next); }}
        onUndoNotice={props.onUndoNotice ?? undo.onUndoNotice}
        onSelectionChange={(projection, ids) => { 
          lastSelectionScope.current = selectionScope; props.onSelectionChange?.(projection, ids);
          reported.current = { scope: selectionScope, ids };
          if (ids !== before) delete covered.current[depth];
        }} collapse={collapse} collapseArchives={query.collapse_archives ?? collapseArchives} size={size} rows={hasPictures(query.ast.content_type) ? rows : "none"} manifest={manifest} onManifest={setManifest}
        initialSelection={merged.current?.key === snapshot ? [merged.current.id] : before ?? (lastSelectionScope.current === selectionScope ? [...(props.initialSelection ?? [])] : [])}
        onMerged={(id, meta) => {
          // The results only start anew, and need the selection back, when a rule names one of the sets.
          const key = queryKey + "/" + policyKey(meta);
          if (key !== snapshot) merged.current = { key, id };
        }} />
    </div>{undo.toast}
  </section>;
}

function Results(props: BrowseViewProps & {
  collapse: boolean;
  collapseArchives: boolean;
  size: number;
  /** The pictures in the rows of the list view. */
  rows: ListThumbnails;
  /** When the list began to be read. */
  since?: number;
  manifest: FrozenManifest | null;
  onManifest: (manifest: FrozenManifest | null) => void;
  allTypes: boolean;
  onAllTypesChange: (allTypes: boolean) => void;
  initialSelection: readonly DecimalId[];
  onMerged: (id: DecimalId, meta: SelectionResponse["meta"]) => void;
}) {
  const { client, query, page, presentation, manifest } = props;
  // While another list is read, the rows of the last one stay in view for a moment, faded and out of reach.
  const brief = useBriefly(!page.result && !page.error && presentation !== "threaded" && !!page.outgoing?.items.length);
  const outgoing = brief ? page.outgoing! : null;
  // Many rows take a moment to draw. The page and its buttons answer first, and the rows follow.
  const drawn = useDeferredValue(presentation, null) === presentation;
  const result = outgoing ?? page.result;
  const fileIds = useMemo(() => (result?.items ?? []).flatMap(row => "file_id" in row ? [row.file_id] : []), [result]);
  const statuses = useFileStatuses(client, presentation === "threaded" ? NO_IDS : fileIds);
  const [unfolded, setUnfolded] = useState<ReadonlySet<DecimalId>>(new Set());
  const [expandedArchives, setExpandedArchives] = useState<ReadonlySet<DecimalId>>(new Set());
  const { items, entries, places, copies } = useMemo(() => {
    const rows = result?.items ?? [], headings = result?.headings ?? [];
    const items: Row[] = [], entries: Entry[] = [], copies: ReturnType<typeof collapseDuplicates<Row>>["hidden"] = new Map();
    // Copies are folded inside their group, so that no group is left empty.
    for (let at = 0, next = 0; at < rows.length || next < headings.length;) {
      while (next < headings.length && headings[next].at <= at) entries.push(headings[next++]);
      const until = next < headings.length ? Math.min(headings[next].at, rows.length) : rows.length;
      const folded = collapseDuplicates(rows.slice(at, until), row => props.collapse && "file_id" in row && !row.collapsed_archive ? statuses.get(row.file_id) : undefined);
      for (const row of folded.rows) {
        const hidden = folded.hidden.get(row);
        if (hidden) copies.set(row, hidden);
        for (const shown of unfolded.has(rowId(row)) ? [row, ...hidden?.copies ?? []] : [row]) {
          items.push(shown); entries.push(shown);
          if (presentation === "details" && "file_id" in shown && shown.collapsed_archive && expandedArchives.has(shown.file_id)) {
            const { members } = shown.collapsed_archive;
            for (const member of members) entries.push({ archiveId: shown.file_id, member, members });
          }
        }
      }
      at = until;
      // A heading after the last file, which a list read during a crawl can have.
      if (at === rows.length) while (next < headings.length) entries.push(headings[next++]);
    }
    return { items, entries, places: new Map(items.map((row, index) => [row, index])), copies };
  }, [result, props.collapse, statuses, unfolded, presentation, expandedArchives]);
  const threadShape = props.threadLevels?.map(level => level.key).join("/");
  const origins = useMemo(() => new Map<DecimalId, ThreadOrigin>(), [threadShape]);
  const [selected, setSelected] = useState<readonly DecimalId[]>(props.initialSelection);
  const [singletons, setSingletons] = useState<DecimalId[]>([]);
  const totalSelected = selected.length + singletons.length;
  const selectedIds = useMemo(() => new Set(selected), [selected]);
  const singletonIds = useMemo(() => new Set(singletons), [singletons]);
  const isSelected = (row: Row) => "file_id" in row
    ? memberIdsOf(row).every(mid => (query.ast.projection === "sets" ? singletonIds : selectedIds).has(mid))
    : selectedIds.has(row.set_id);
  const known = knownGroups(client, JSON.stringify([selectionQueryKey(query), presentation === "threaded"
    ? [props.allTypes, props.threadLevels?.map(level => level.key)] : query.levels?.map(level => level.key)]));
  const marks = useMemo(() => result?.headings?.length ? headingMarks(result, selectedIds, known) : null, [result, selectedIds, known]);
  const selectionProjection = presentation === "threaded" ? "files" : query.ast.projection;
  /** Groups whose files are being read for the selection, and whether they will be selected. */
  const [selecting, setSelecting] = useState<ReadonlyMap<string, boolean>>(new Map());
  const pendingGroupQueries = useRef(new Map<string, { label: string; query: Parameters<ApiClient["queryGrouped"]>[0]; options: Parameters<ApiClient["queryGrouped"]>[1]; group: string[] }>());
  const [previewHeading, setPreviewHeading] = useState<GroupHeadingDto | null>(null);
  const [selectError, setSelectError] = useState<string | null>(null);
  const latestTurn = useRef(new Map<string, number>());
  /** The selection may still change without the user, so nothing may act on it. */
  const unready = selecting.size > 0 || (presentation !== "threaded" && ((page.loading && !page.refreshing) || !!page.error || !page.result));
  const unreadyWhy = presentation !== "threaded" && !!page.error && NOT_READ;
  const [active, setActive] = useState<string | null>(null);
  const [notice, setNotice] = useState<UndoNotice | null>(null);
  const bulkMenu = useId();
  const [presetFiles, setPresetFiles] = useState<DecimalId[] | null>(null);
  /** Only for what takes a moment, because the selection cannot change meanwhile. Anything longer goes through `aside`. */
  const { run, busy: working, error } = useOperation();
  const busy = working || !!outgoing;
  const [asideError, setAsideError] = useState("");
  /** Runs what can take a while. The page stays usable. */
  async function aside(action: () => Promise<void>) {
    setAsideError("");
    try { await action(); }
    catch (err) { if (mounted.current) setAsideError(errorText(err, "Operation failed. Try again.")); }
  }
  const singleChar = useSingleCharacterShortcuts();
  const list = useRef<HTMLDivElement>(null);
  const mounted = useRef(true);
  const selectionCallback = useRef(props.onSelectionChange);
  selectionCallback.current = props.onSelectionChange;
  useLayoutEffect(() => { mounted.current = true; return () => { mounted.current = false; }; }, []);
  useEffect(() => { selectionCallback.current?.(selectionProjection, selected); }, [selectionProjection, selected]);
  /** The question that the server prepares for the selection. Another selection needs another question. */
  const [checking, setChecking] = useState(false);
  const question = useRef(0);
  const dropQuestion = () => { question.current++; setChecking(false); };
  useEffect(dropQuestion, [selected, singletons]);
  // The narrowest column the grid allows (`.items-grid` and `.items-gallery` in workspace.css).
  const tileWidth = presentation === "details" ? LIST_THUMBNAILS.find(({ id }) => id === props.rows)!.width :
    presentation === "gallery" ? props.size * 1.45 : props.size;
  const visibleActive = entries.some(entry => entryKey(entry) === active) ? active : items[0] && rowKey(items[0]);
  const pinned = entries.findIndex(entry => entryKey(entry) === visibleActive);
  /** The title of the page names the sender already. */
  const oneSender = !!query.opened?.parts.some(isOneSender);
  const scopeGroup = query.ast.scope.scope === "group" ? props.groups.find(g => g.group_id === (query.ast.scope as { value: string }).value)?.group_name : undefined;
  function toggle(id: DecimalId) {
    setSelected(prev => prev.includes(id) ? prev.filter(value => value !== id) : [...prev, id]); setNotice(null); props.onManifest(null);
  }
  function toggleRow(row: Row) {
    selectRows([row], !isSelected(row));
  }
  const { place, waiting } = page;
  function readPlace(): Place {
    const rows = Array.from(list.current?.querySelectorAll<HTMLElement>("[data-result]") ?? []);
    const main = list.current?.closest("main");
    // Bars that stick to the top cover the rows behind them.
    const edge = main ? main.getBoundingClientRect().top + (parseFloat(getComputedStyle(main).scrollPaddingTop) || 0) : 0;
    const row = rows.find(el => el.getBoundingClientRect().bottom > edge)?.dataset.rowKey;
    if (!row || !items.length || row === rowKey(items[0])) return "top";
    return { row };
  }
  useLayoutEffect(() => {
    if (!place) return;
    place.current = readPlace;
    return () => { place.current = null; };
  });
  useViewportCheck(() => { if (waiting?.count && readPlace() === "top") waiting.show(); });
  /** The row that a selection with Shift reaches from: the last one that was used. */
  const rangeStart = useRef<string | null>(null);
  /** Ctrl selects one more row, and Shift every row up to this one. Without them the click opens the row. */
  function selectByClick(event: { shiftKey: boolean; ctrlKey: boolean; metaKey: boolean }, item: Row) {
    if (busy || !(event.shiftKey || event.ctrlKey || event.metaKey)) { rangeStart.current = rowKey(item); return false; }
    const to = items.indexOf(item);
    const from = items.findIndex(row => rowKey(row) === (rangeStart.current ?? visibleActive));
    if (event.shiftKey && from >= 0) selectRows(items.slice(Math.min(from, to), Math.max(from, to) + 1), true);
    else { toggleRow(item); rangeStart.current = rowKey(item); }
    setActive(rowKey(item));
    return true;
  }
  const awaited = useRef<string | null>(null);
  function focus(key: string | null | undefined) {
    const entry = Array.from(list.current?.querySelectorAll<HTMLElement>("[data-row-key]") ?? [])
      .find(el => el.dataset.rowKey === key);
    if (entry) { entry.focus(); entry.scrollIntoView?.({ block: "nearest" }); }
    // A long list draws only what is near the screen, and always the active row.
    else if (key && key !== active && entries.some(entry => entryKey(entry) === key)) { awaited.current = key; setActive(key); }
  }
  useLayoutEffect(() => {
    if (awaited.current === null || awaited.current !== active) return;
    awaited.current = null;
    focus(active);
  });
  const menus = useItemMenus();
  const clicks = props.clicks ?? DEFAULT_CLICKS;
  const filesShown = () => items.filter((r): r is FileRowDto => "file_id" in r);
  function open(item: Row, double = false) {
    setActive(rowKey(item));
    if ("file_id" in item) {
      const how = double ? clicks.file_double : clicks.file;
      if (how === "select") { if (!busy) toggleRow(item); }
      else if (props.onOpenFile) props.onOpenFile(how, item, filesShown());
      else props.onPreview(item, filesShown());
    } else {
      const how = double ? clicks.set_double : clicks.set;
      if (how === "select") { if (!busy) toggleRow(item); }
      else if (props.onOpenSet) props.onOpenSet(how, item);
      else props.onInspect(item);
    }
  }
  /** The row of the last single click. A click can change the list, and the second one would then open another row. */
  const clicked = useRef<string | null>(null);
  function click(event: React.MouseEvent, item: Row) {
    if (selectByClick(event, item)) { clicked.current = null; return; }
    if (event.detail > 1) return;
    clicked.current = rowKey(item);
    open(item);
  }
  function doubleClick(item: Row) {
    if (clicked.current === rowKey(item) && !("file_id" in item ? clicks.file === clicks.file_double : clicks.set === clicks.set_double)) open(item, true);
  }
  /** The selection when the row is part of a larger one, and otherwise the row alone. */
  function rowMenu(event: React.MouseEvent, item: Row, isSelected: boolean, lead?: FileRowDto) {
    if (isSelected && totalSelected > 1) {
      openMenu(event, selectionEntries({ client, count: totalSelected, fileIds: selectionProjection === "files" ? selected : null, disabled: busy || unready,
        onDownload: () => aside(() => freeze("download_matching")),
        onPreset: selectionProjection === "files" && typeof client.previewPreset === "function" ? () => setPresetFiles([...selected]) : undefined,
        onCollect: menus.collect && collectSelected,
        onExportNzb: exportSelected,
        onIdentify: typeof client.identifyFiles === "function" && ["unidentified", "nzb", "archives"].includes(query.ast.content_type ?? "unidentified") ? () => aside(identifySelected) : undefined,
        onExportCsv: selectionProjection === "files" && typeof client.exportFilesCsv === "function" ? () => aside(exportCsv) : undefined,
        onDeleteCopies: () => aside(() => freeze("delete_local_copy")), onClear: clearSelection,
        onUndoNotice: props.onUndoNotice, onRefresh: props.onRefresh }), plural(totalSelected, "selected item"));
      return;
    }
    const select = { selected: isSelected, disabled: busy, toggle: () => toggleRow(item) };
    if ("file_id" in item) menus.file(event, item, { sequence: filesShown(), select, around: partsAround(result!.items.indexOf(item), result!.headings ?? []), saved: statuses.get(item.file_id)?.saved });
    else menus.set(event, item, { lead, select });
  }
  usePageMenu(target => target.closest(".top-tools, .page-bar") ? [
    hasConstraints && { label: "Clear all filters", icon: FilterIcon, run: clearAllFilters },
    { label: "Save this search", icon: BookmarkIcon, run: props.onSaveSearch },
  ] : target.closest("main") ? [
    !!props.refresh && refreshEntry(props.refresh, singleChar), "separator",
    presentation !== "threaded" && { label: "Select all shown", icon: CheckCircleIcon, hint: "Ctrl+A", disabled: busy || !items.length, run: () => selectPage(true) },
    totalSelected > 0 && { label: "Deselect all", hint: "Esc", run: clearSelection }, "separator",
    { label: "Preview pane", checked: props.inspectorOpen, hint: singleChar ? "I" : undefined, run: props.onToggleInspector },
  ] : []);
  function clearSelection() {
    if (totalSelected >= 2) {
      const previous = [...selected], previousFiles = [...singletons], previousActive = visibleActive;
      setNotice({ message: `Deselected ${plural(totalSelected, "item")}.`, undoLabel: "Select them again", onUndo: () => {
        setSelected(previous); setSingletons(previousFiles); setActive(previousActive ?? null); focus(previousActive);
      } });
    }
    latestTurn.current = new Map([...latestTurn.current].map(([key, turn]) => [key, turn + 1]));
    setSelecting(new Map()); setSelected([]); setSingletons([]); props.onManifest(null);
  }
  /** Selects or clears every row of this page. */
  function selectPage(on: boolean) { selectRows(items, on); }
  function selectRows(some: readonly Row[], on: boolean) {
    const files = some.filter((row): row is FileRowDto => "file_id" in row && query.ast.projection === "sets").flatMap(memberIdsOf);
    const rows = some.flatMap(row => "set_id" in row ? [row.set_id] : query.ast.projection === "files" ? memberIdsOf(row) : []);
    setSelected(old => merge(old, rows, on)); setSingletons(old => merge(old, files, on)); setNotice(null); props.onManifest(null);
  }
  /** Selects or clears a whole group. `shown` holds its files when all of them are in the list, and otherwise the server names them. */
  function selectGroup(key: string, count: number, shown: readonly DecimalId[] | null, read: () => Promise<DecimalId[]>, on: boolean, origin?: ThreadOrigin) {
    if (!shown && count > MOST_FILES) {
      props.onStatus(`Large group (${count.toLocaleString()} files): use Download branch… or Download… to queue the action in Jobs.`);
      return;
    }
    setSelecting(old => { const next = new Map(old); next.delete(key); if (!shown) next.set(key, on); return next; });
    if (!on) pendingGroupQueries.current.delete(key);
    const turn = latestTurn.current.get(key) ?? 0;
    latestTurn.current.set(key, turn + 1);
    const apply = (ids: readonly DecimalId[]) => {
      pendingGroupQueries.current.delete(key);
      if (on && origin) for (const id of ids) origins.set(id, origin);
      known.set(key, ids); setSelectError(null);
      setSelected(old => merge(old, ids, on)); setNotice(null); props.onManifest(null);
    };
    if (shown) { apply(shown); return; }
    // The box shows the choice at once, and everything else stays usable. A later click on the same group replaces this one.
    const current = () => mounted.current && latestTurn.current.get(key) === turn + 1;
    read().then(ids => { if (current()) apply(ids); }, err => {
      if (!current()) return;
      const message = errorText(err, "Could not read the files of this group.");
      setSelectError(message);
      // The message above the list can be far away from the group.
      props.onStatus(message);
    }).finally(() => { if (current()) { pendingGroupQueries.current.delete(key); setSelecting(old => { const next = new Map(old); next.delete(key); return next; }); } });
  }
  function selectHeading(heading: GroupHeadingDto, on: boolean) {
    const key = headingKey(heading);
    if (on) {
      pendingGroupQueries.current.set(key, { label: headingLabel(heading), query: catalogQuery(query), options: groupedOptions(query), group: heading.path });
    } else {
      pendingGroupQueries.current.delete(key);
    }
    const representatives = shownFiles(result!, result!.headings!.indexOf(heading));
    const archives = new Map(result!.items.flatMap(row => "file_id" in row && row.collapsed_archive
      ? [[row.file_id, memberIdsOf(row)] as const] : []));
    const shown = [...new Set(representatives.flatMap(id => archives.get(id) ?? [id]))];
    // While the groups are still being counted, a group has more files than its heading says.
    const complete = !result!.pending && shown.length >= heading.file_count;
    selectGroup(key, heading.file_count, complete ? shown : null, () => filesOfGroup(client, query, heading.path, result!.headings), on);
  }
  async function queueGroupDownload(heading: GroupHeadingDto) {
    const label = headingLabel(heading);
    const req = catalogQuery(query);
    if (typeof client.enqueueQueryDownload === "function") {
      const receipt = await client.enqueueQueryDownload({
        query: req, options: groupedOptions(query), group: heading.path, label,
        expected_policy_generation: result?.meta.policy_generation,
      });
      props.onStatus(isHandedOver(receipt) ? `Queued download for “${label}” in Jobs.` : downloadStatus(receipt, `Queued ${plural(receipt.jobs.length, "download")} for ${label}.`));
      props.onRefresh();
      return;
    }
    const ids = await filesOfGroup(client, query, heading.path, result?.headings);
    if (!ids.length) throw new Error("No files match the group.");
    const { manifest_id } = await client.createSelection("download_matching", ids);
    const receipt = await client.enqueueManifestDownload(manifest_id);
    props.onStatus(isHandedOver(receipt) ? QUEUING : downloadStatus(receipt, `Queued ${plural(receipt.jobs.length, "download")} for ${label}.`));
    props.onRefresh();
  }
  useEffect(() => {
    function escape(event: globalThis.KeyboardEvent) {
      const leave = !totalSelected && !!query.opened && !!props.onBack;
      const all = event.key.toLowerCase() === "a" && (event.ctrlKey || event.metaKey) && !event.altKey && !event.shiftKey && presentation !== "threaded" && items.length > 0;
      if (!all && (event.key !== "Escape" || ignoreKey(event) || event.altKey || event.ctrlKey || event.shiftKey || event.repeat || !(totalSelected || leave))) return;
      if (busy || editableTarget(event.target) || openPopover() || document.querySelector(MODAL_SELECTOR)) return;
      const main = list.current?.closest("main");
      if (!main || main.inert || !(event.target === document || event.target === document.body || main === event.target ||
        (event.target instanceof Node && (leave && !all ? main : list.current)?.contains(event.target)))) return;
      event.preventDefault();
      if (all) selectPage(true); else if (leave) props.onBack!(); else clearSelection();
    }
    document.addEventListener("keydown", escape);
    return () => document.removeEventListener("keydown", escape);
  });
  // Expanded volumes are navigable entries, but never change selection range or page counts.
  function moveInTable(e: KeyboardEvent<HTMLElement>, key: string) {
    const down = e.key === "ArrowDown" || (singleChar && e.key === "j");
    const up = e.key === "ArrowUp" || (singleChar && e.key === "k");
    if (!down && !up && e.key !== "Home" && e.key !== "End") return false;
    const step = up || e.key === "End" ? -1 : 1;
    let at = e.key === "Home" ? 0 : e.key === "End" ? entries.length - 1 : entries.findIndex(entry => entryKey(entry) === key) + step;
    while (entries[at] && isHeading(entries[at])) at += step;
    if (entries[at]) focus(entryKey(entries[at]));
    e.preventDefault();
    return true;
  }
  function keydown(e: KeyboardEvent<HTMLElement>, index: number) {
    const navigation = e.key.startsWith("Arrow") || (singleChar && (e.key === "j" || e.key === "k"));
    if (ignoreKey(e.nativeEvent, navigation) || e.altKey || e.ctrlKey || e.shiftKey) return;
    if (e.key === "Escape" && totalSelected && !busy) { e.preventDefault(); clearSelection(); return; }
    if (e.target !== e.currentTarget) return;
    const item = items[index];
    if (presentation === "details" && moveInTable(e, rowKey(item))) return;
    if (e.key === " " || (singleChar && e.key === "x")) { if (!busy) toggleRow(item); }
    else if (e.key === "Enter") open(item);
    else if (e.key === "Home" || e.key === "End") focus(rowKey(items[e.key === "Home" ? 0 : items.length - 1]));
    else {
      let stride = 1;
      const grid = presentation === "grid" || presentation === "gallery";
      if (grid && (e.key === "ArrowDown" || e.key === "ArrowUp")) {
        const nodes = Array.from(list.current?.querySelectorAll<HTMLElement>("[data-result]") ?? []);
        const secondRow = nodes.findIndex(el => el.offsetTop > nodes[0].offsetTop);
        stride = secondRow === -1 ? nodes.length : secondRow;
      }
      const forward = e.key === "ArrowDown" || (grid && e.key === "ArrowRight") || (singleChar && e.key === "j");
      const backward = e.key === "ArrowUp" || (grid && e.key === "ArrowLeft") || (singleChar && e.key === "k");
      if (!forward && !backward) return;
      focus(rowKey(items[Math.max(0, Math.min(items.length - 1, index + (forward ? stride : -stride)))]));
    }
    e.preventDefault();
  }
  /** The files behind the selection. Sets are read from the server. */
  async function selectedFiles(kind: ActionKind, current = () => mounted.current): Promise<DecimalId[]> {
    const members = selectionProjection === "sets" && selected.length && result
      ? await resolveSelectionFiles(client, query, result.meta, selected, kind, current) : selected;
    const ids = [...new Set([...members, ...singletons])];
    if (!ids.length) throw new Error("No files match the selection.");
    return ids;
  }
  function collectSelected() {
    menus.collect?.({ files: () => selectedFiles("download_entire_set"), count: selectionProjection === "files" ? selected.length : null,
      title: suggestedName(shared(items.filter((row): row is FileRowDto => "file_id" in row && selected.includes(row.file_id)).map(row => row.subject_title))) });
  }
  /** Fixes the exact files on the server. The question that follows names their number and size. */
  async function freeze(kind: ActionKind, branch?: { path: ThreadPathSegment[]; origin: ThreadOrigin }) {
    const mine = ++question.current, current = () => mounted.current && question.current === mine;
    setChecking(true);
    try {
      const ids = branch
        ? await filesOfBranch(client, query, props.allTypes ? null : query.ast.content_type, branch.path)
        : await selectedFiles(kind, current);
      if (!ids.length) throw new Error("No files match the selection.");
      if (!current()) return;
      const frozen = await client.createSelection(kind, ids);
      const thread = presentation === "threaded" && props.threadLevels
        ? threadDownload(query.ast, props.threadLevels, ids, branch ? new Map(ids.map(id => [id, branch.origin])) : origins) : undefined;
      if (current()) props.onManifest({ ...frozen, kind, count: ids.length, thread });
    } catch (err) { if (current()) throw err; }
    finally { if (current()) setChecking(false); }
  }
  async function execute(manifest: FrozenManifest) {
    if (manifest.kind === "delete_local_copy") {
      const outcome = await client.executeSelectionManifest(manifest.manifest_id, { confirmed: true });
      props.onStatus(isHandedOver(outcome) ? "The downloaded copies are being deleted in the background." : `Deleted ${plural(outcome.changed, "local copy", "local copies")}.` + (outcome.failed_local_paths?.length ?
        ` ${outcome.failed_local_paths.length} could not be deleted.` : ""));
    } else {
      props.onStatus(await enqueueFrozen(client, manifest));
    }
    props.onManifest(null);
    props.onRefresh();
  }
  async function download(file: FileRowDto) {
    const receipt = await client.enqueueDownload(file.file_id);
    props.onStatus(downloadStatus(receipt, `Queued ${fileName(file)}.`));
  }
  /** Not with `run`: a large export takes a while, and the bar stays usable meanwhile. */
  function exportSelected() {
    props.onExportNzb(selectionProjection === "files" ? [...selected] : signal => selectedFiles("export_nzb", () => !signal.aborted));
  }
  async function identifySelected() {
    const files = await selectedFiles("download_matching");
    props.onStatus(`Looking into ${plural(files.length, "file")}…`);
    const result = await client.identifyFiles(files);
    if (!isHandedOver(result)) { props.onStatus(checkResult(result)); props.onRefresh(); }
  }
  async function exportCsv() {
    props.onStatus(`Exporting the details of ${plural(selected.length, "file")}…`);
    const link = document.createElement("a");
    link.href = "data:text/csv;charset=utf-8," + encodeURIComponent(await client.exportFilesCsv([...selected]));
    link.download = "bindiggity-files.csv"; link.click();
    props.onStatus(`Exported the details of ${plural(selected.length, "file")}.`);
  }
  function headingMenu(event: React.MouseEvent, heading: GroupHeadingDto) {
    const label = headingLabel(heading), files = filesInGroup(heading.file_count, result?.pending);
    const inside = heading.closed ? undefined : result?.items[heading.at];
    const sample = inside && "file_id" in inside && inside.subject_pattern === heading.value ? inside : null;
    const read = () => filesOfGroup(client, query, heading.path, result?.headings);
    const all = marks?.get(headingKey(heading)) === "all";
    const found = headingPart(heading, result?.headings ?? []);
    menus.facts(event, headingFacts(heading, sample), label, [
      heading.file_count > 0 && typeof client.quickPreview === "function" && { label: "Quick preview", icon: PreviewIcon, run: () => setPreviewHeading(heading) },
      ...(found ? openEntries(menus.openPart, found.part, found.siblings, menus.openPartInNewTab) : []), "separator",
      heading.set_id !== null && { label: "Show the set in the preview pane", icon: InfoIcon, run: () => props.onInspectSet(heading.set_id!) },
      !heading.single && { label: "Show only this group", icon: FilterIcon, run: () => props.onQueryChange(onlyGroup(query, heading, result?.headings ?? [])) },
      heading.file_count > 0 && { label: "Download group", icon: DownloadIcon, run: () => void aside(() => queueGroupDownload(heading)) },
      { label: all ? `Deselect ${files}` : `Select ${files}`, icon: all ? CloseIcon : CheckCircleIcon, disabled: busy, run: () => selectHeading(heading, !all) },
      heading.set_id === null && menus.collect && { label: "Make a set of these files…", icon: LayersIcon,
        run: () => menus.collect!({ files: read, count: heading.file_count, title: heading.single || heading.value === null ? "" : heading.key === "subject_pattern" ? suggestedName(heading.value) : label }) },
      "separator",
      { label: "Close all groups", icon: ChevronUpIcon, run: () => page.folds?.setAll(true) },
      { label: "Open all groups", icon: ChevronDownIcon, run: () => page.folds?.setAll(false) },
    ], heading.single ? [] : groupCopies(heading.key, heading.value, label));
  }
  function renderHeading(heading: GroupHeadingDto) {
    const label = headingLabel(heading), key = entryKey(heading), coming = selecting.get(headingKey(heading));
    const mark = coming === undefined ? marks?.get(headingKey(heading)) ?? "none" : coming ? "all" : "none";
    const title = <div className="group-heading">
      <MarkBox mark={mark} label={`Select group ${label}`} title={`Select ${filesInGroup(heading.file_count, result?.pending)}`} disabled={busy} onChange={on => selectHeading(heading, on)} />
      <button type="button" className="group-toggle" aria-expanded={!heading.closed} aria-label={`${heading.closed ? "Open" : "Close"} group ${label}`}
        onClick={event => {
          if (event.ctrlKey || event.metaKey) { if (!busy) selectHeading(heading, mark !== "all"); }
          else page.folds?.toggle(heading.path, !heading.closed);
        }}>{heading.closed ? <ChevronRightIcon size={16} /> : <ChevronDownIcon size={16} />}
        <span className="group-label" title={heading.value ?? undefined}><ValueName>{label}</ValueName></span></button>
      <span className="item-count">{filesInGroup(heading.file_count, result?.pending)}{totalSize(heading) && !result?.pending && <span className="group-size"> · {totalSize(heading)}</span>}
        {heading.continued && " · continued"}</span>
      <button type="button" className="icon-button" aria-label={"More actions for group " + label} title="More actions" aria-haspopup="menu" onClick={openMenuBelow}><MoreIcon size={16} /></button>
    </div>;
    const attrs = { "data-level": heading.path.length, "data-group-key": key, onContextMenu: (event: React.MouseEvent) => headingMenu(event, heading) };
    return presentation === "details"
      ? <tr key={key} className="group-row-heading" {...attrs}><th colSpan={2} scope="rowgroup">{title}</th>{COLUMNS.slice(2).map(column => <td key={column.id} className={"col-" + column.id} />)}</tr>
      : <div key={key} role="heading" aria-level={heading.path.length + 2} className="result-group-heading" {...attrs}>{title}</div>;
  }
  function renderEntry(entry: Entry) {
    if (isHeading(entry)) return renderHeading(entry);
    if ("archiveId" in entry) {
      const { member, members } = entry, posted = member.post_date_utc;
      const key = entryKey(entry), name = fileName(member);
      return <tr key={key} className="archive-member"><td className="col-select" />
        <th scope="row"><span className="cell-name">
          <button type="button" className="file-title" title={name} aria-label={`Preview archive part ${name}`} data-row-key={key}
            onFocus={() => { setActive(key); props.onActiveItem(member); }}
            onKeyDown={e => {
              if (!e.altKey && !e.ctrlKey && !e.metaKey && !e.shiftKey && !ignoreKey(e.nativeEvent, true)) moveInTable(e, key);
            }} onClick={() => props.onPreview(member, members)}>{name}</button>
        </span><span className="cell-status"><FileProblems file={member} /></span></th>
        <td className="col-type">{member.extension?.toUpperCase() || "—"}</td>
        <td className="col-size">{fileSize(member, statuses.get(member.file_id)) ?? "—"}</td>
        <td className="col-posted" title={posted === null ? undefined : formatUtc(posted)}>{posted === null ? "—" : relativeAge(posted)}</td>
        <td className="col-sender">{member.normalized_sender ? senderName(member.normalized_sender) : "—"}</td>
        <td className="col-status" /><td className="col-actions" /></tr>;
    }
    const index = places.get(entry)!;
    return "set_id" in entry
      ? <SetCard key={rowKey(entry)} set={entry} index={index} render={renderItem} client={client} showIcons={props.showFileTypeIcons} width={tileWidth} />
      : renderItem(entry, index);
  }
  function renderItem(item: Row, index: number, sample?: FileRowDto[] | null, cover?: ReactNode, cardRef?: React.Ref<HTMLElement>) {
    const id = rowId(item), name = rowName(item);
    const file = "file_id" in item ? item : null;
    const set = "set_id" in item ? item : null;
    const copyInfo = copies.get(item);
    const unfoldedHere = unfolded.has(id);
    const evidenceBadges = file && <><StatusBadges status={statuses.get(file.file_id)} />
      {copyInfo && <button type="button" className="badge badge-info" aria-expanded={unfoldedHere} title={copyInfo.reason}
        aria-label={`${unfoldedHere ? "Hide" : "Show"} ${copyInfo.copies.length} more ${copyInfo.copies.length === 1 ? "copy" : "copies"} of ${name}: ${copyInfo.reason}`}
        onClick={() => setUnfolded(old => { const next = new Set(old); if (!next.delete(id)) next.add(id); return next; })}>+{copyInfo.copies.length} {copyInfo.copies.length === 1 ? "copy" : "copies"}</button>}</>;
    const checked = isSelected(item);
    const check = <input type="checkbox" disabled={busy} aria-label={`Select ${file ? "file" : "set"} ${name}`}
      ref={file?.collapsed_archive ? input => {
        if (input) input.indeterminate = !checked && memberIdsOf(file).some(mid => (query.ast.projection === "sets" ? singletonIds : selectedIds).has(mid));
      } : undefined}
      checked={checked} onChange={event => {
        const { shiftKey } = event.nativeEvent as globalThis.MouseEvent;
        if (!shiftKey || !selectByClick({ shiftKey, ctrlKey: false, metaKey: false }, item)) { toggleRow(item); rangeStart.current = rowKey(item); }
      }} />;
    const lead = sample?.[0];
    const sender = file ? file.normalized_sender : lead?.normalized_sender ?? null;
    const posted = file ? file.post_date_utc : sample?.reduce<number | null>((max, f) => f.post_date_utc !== null && (max === null || f.post_date_utc > max) ? f.post_date_utc : max, null) ?? null;
    const type = file ? file.extension?.replace(/^\./, "").toUpperCase() || "—" : "Set";
    const size = file ? fileSize(file, statuses.get(file.file_id)) : plural(set!.eligible_count, "file");
    const partial = set && set.matching_count < set.eligible_count ? `${set.matching_count.toLocaleString()} of ${set.eligible_count.toLocaleString()} match` : null;
    // Only a problem is worth a badge. Nearly every file is complete and available.
    const archive = file?.collapsed_archive;
    const expanded = expandedArchives.has(id);
    const disclosure = archive && <ArchiveToggle name={archive.base_name || name} expanded={expanded}
      onToggle={() => setExpandedArchives(old => { const next = new Set(old); if (!next.delete(id)) next.add(id); return next; })} />;
    const problems = file ? <><FileProblems file={file} />{evidenceBadges}</> : partial && <span className="badge badge-info">{partial}</span>;
    const title = file ? <button type="button" className="file-title" aria-label={`Preview ${name}`} title={name}
      onClick={event => click(event, item)}>{name}</button> : <span className="set-title" title={name}>{name}</span>;
    const actions = <div className="card-actions">
      {file && <button type="button" aria-label={"Download " + name} title="Download" onClick={() => void aside(() => download(file))}><DownloadIcon size={16} /></button>}
      {set && <button aria-label={`Browse set files ${name}`} title="Browse the files" type="button" onClick={() => props.onQueryChange({ ...query, branch: null,
        ast: { ...query.ast, projection: "files", scope: { scope: "set", value: id } } })}><FolderIcon size={16} /></button>}
      <button type="button" aria-label={(set ? "Inspect set " : "Details for ") + name} title="Details" onClick={() => props.onInspect(item)}><InfoIcon size={16} /></button>
      <button type="button" aria-label={"More actions for " + name} title="More actions" aria-haspopup="menu" onClick={openMenuBelow}><MoreIcon size={16} /></button>
    </div>;
    const key = rowKey(item);
    const attrs = { "data-result": id, "data-row-key": key, "data-inspected": props.inspectorOpen && active === key, tabIndex: visibleActive === key ? 0 : -1,
      "data-selected": checked || undefined,
      onClick: (event: React.MouseEvent<HTMLElement>) => {
        if (!(event.target instanceof Element) || event.target.closest("button, input, label, a, select, summary")) return;
        event.currentTarget.focus();
        click(event, item);
      },
      onDoubleClick: (event: React.MouseEvent<HTMLElement>) => {
        if (event.target instanceof Element && !event.target.closest("button:not(.file-title), input, label, a, select, summary")) doubleClick(item);
      },
      onContextMenu: (event: React.MouseEvent<HTMLElement>) => rowMenu(event, item, checked, lead),
      // Shift would mark the text between the two rows.
      onMouseDown: (event: React.MouseEvent<HTMLElement>) => { if (event.shiftKey) event.preventDefault(); },
      onFocus: () => { setActive(key); props.onActiveItem(item); },
      onKeyDown: (e: KeyboardEvent<HTMLElement>) => keydown(e, index) };
    if (presentation === "details") return <tr key={id} {...attrs} ref={cardRef as React.Ref<HTMLTableRowElement>}><td className="col-select">{check}</td>
      <th scope="row"><span className="cell-name">
        {disclosure}
        {props.rows !== "none" ? <span className="row-picture">{file ?? lead
        ? <Thumb file={(file ?? lead)!} client={client} showIcons={props.showFileTypeIcons} width={tileWidth} /> : <LayersIcon />}</span>
        : file ? <FileTypeIcon file={file} showIcons={props.showFileTypeIcons} /> : <LayersIcon />}{title}</span>
        {archive && <span className="cell-status">{problems}</span>}</th>
      <td className="col-type">{type}</td><td className="col-size">{size ?? "—"}</td>
      <td className="col-posted" title={posted === null ? undefined : formatUtc(posted)}>{posted === null ? "—" : relativeAge(posted)}</td>
      <td className="col-sender" title={sender ?? undefined}>{sender ? senderName(sender) : set?.set_tag ?? "—"}</td>
      <td className="col-status">{!archive && <span className="cell-status">{problems}</span>}</td>
      <td className="col-actions">{actions}</td></tr>;
    const facts = [posted !== null ? relativeAge(posted) : null, file ? type !== "—" && type : null, size].filter(Boolean);
    const origin = [oneSender ? null : sender ? senderName(sender) : set && sample === null ? "…" : "Unknown sender", scopeGroup ? null : set?.set_tag].filter(Boolean).join(" · ");
    return <article key={id} {...attrs} ref={cardRef} className="result-card" data-kind={set ? "set" : file!.content_type}>
      <div className="card-media">
        {cover ?? (file && <Thumb file={file} client={client} showIcons={props.showFileTypeIcons} width={tileWidth} />)}
        <label className="card-check" title="Select">{check}</label>
        {actions}
      </div>
      <div className="card-body">
        <strong className="card-title">{title}</strong>
        {origin && <span className="card-origin" title={sender ?? undefined}>{origin}</span>}
        <div className="card-facts">{facts.map((fact, i) => <span key={i}>{fact}</span>)}</div>
        <div className="card-evidence">{disclosure}{problems}</div>
        {archive && expanded && <ul className="archive-parts" aria-label={`Parts of ${archive.base_name || name}`}>
          {archive.members.map(member => <li className="archive-member" key={member.file_id}>
            <button type="button" className="file-title" aria-label={`Preview archive part ${fileName(member)}`}
              onDoubleClick={event => event.stopPropagation()} onClick={() => props.onPreview(member, archive.members)}>{fileName(member)}</button>
            <span className="cell-status"><FileProblems file={member} /></span>
          </li>)}
        </ul>}
      </div>
    </article>;
  }
  function clearAllFilters() {
    if (query.clutter) props.onClutterChange?.(false);
    props.onQueryChange(clearBrowseFilters(query));
  }
  const hasConstraints = !!query.clutter || (query.opened ? JSON.stringify(clearBrowseFilters(query)) !== JSON.stringify({ ...query, within: query.within ?? [] }) : !!(query.phrase || query.branch || query.ast.member_selector || query.ast.hide_known_incomplete ||
    query.within?.length || query.ast.set_gate || query.ast.scope.scope !== "followed_groups" || !query.ast.include_singletons_in_sets));
  const onboarding = props.providerCount === 0 && !hasConstraints;
  const noun = query.ast.projection === "sets" ? ["set", "sets"] : ["file", "files"];
  const first = ((page.pageNumber ?? 1) - 1) * query.ast.page_size + 1;
  // A count from before the last files arrived can be smaller than what is shown.
  const last = result?.items.length ? first + result.items.length - 1 : 0;
  // What the server found so far can grow, and an empty list is only empty when all of it was searched.
  const searching = presentation !== "threaded" && !page.error && !outgoing && ((page.loading && !page.refreshing) || (!!result && !entries.length && !!result.pending));
  const job = useListJob(presentation === "threaded" ? undefined : page.job);
  useJobOnPage(JSON.stringify(query), presentation === "threaded" ? undefined : page.job);
  const since = useJobSince(props.since, job);
  const note = <ListJobNote id={presentation === "threaded" ? undefined : page.job} cancelled={page.cancelled} onAgain={page.retry} />;
  const doing = presentation === "threaded" || page.error || page.cancelled || isHeld(job) ? null : searching ? readingText(query, isGrouped(query))
    : page.refreshing ? "Reading the list again…" : !result?.pending || outgoing ? null
    : result.headings?.length ? groupingText(query) : isNarrowed(query) ? "Counting all matches…" : "Counting…";
  const total = result && totalLabel({ ...result, total_distinct: Math.max(result.total_distinct, last) }, query);
  const selectedOnPage = items.filter(isSelected).length;
  const pageMark = !selectedOnPage ? "none" : selectedOnPage === items.length ? "all" : "some";
  const setTitle = (id: DecimalId) => items.map(row => rowId(row) === id && rowName(row)).find(Boolean) || "Set " + id;
  return <div className="browse-results" aria-busy={page.loading} ref={list}>
    {doing && <WorkingBar />}
    <div className="new-rows" data-rows={presentation === "details" || undefined} role="status">{waiting && presentation !== "threaded" && <button type="button" className="primary-btn" onClick={() => {
      list.current?.closest("main")?.scrollTo({ top: 0 }); waiting.show();
    }}><ChevronUpIcon size={16} />{waiting.count === null ? "Show new files" : waiting.count === Infinity ? "New " + noun[1] : plural(waiting.count, "new " + noun[0])}</button>}</div>
    {(error || selectError || asideError) && <p role="alert">{error || selectError || asideError}</p>}
    {presentation === "threaded" ? <ThreadedBrowseView {...props} busy={busy || checking} selecting={selecting} selected={selectedIds} onToggle={toggle} known={known}
      collapseArchives={props.collapseArchives}
      onDownloadBranch={(path, count, origin) => {
        if (typeof client.enqueueQueryDownload === "function") {
          void aside(async () => {
            const request = catalogQuery(query), { ast } = request;
            const within = [...segments(query.within), ...path];
            const named = within.find(part => part.key === "content_type")?.value;
            const types = props.allTypes ? contentTypes.filter(type => !named || type === named) : [ast.content_type];
            const thread = threadDownload(ast, props.threadLevels ?? DEFAULT_THREAD_LEVELS, [], new Map());
            thread.starts.push({ ...origin, files: [] });
            const options = { levels: [], within, evaluated_at_utc_secs: ast.evaluated_at_utc_secs, timezone_offset_secs: ast.timezone_offset_secs };
            await Promise.all(types.map(async content_type => {
              const label = (origin.label ?? "Branch") + (types.length > 1 ? ` · ${TYPE_NAMES[content_type]}` : "");
              const receipt = await client.enqueueQueryDownload({
                query: { ...request, ast: { ...ast, content_type, projection: "files", set_gate: null } },
                options, thread, label,
                expected_policy_generation: result?.meta.policy_generation,
              });
              props.onStatus(isHandedOver(receipt)
                ? `Queued download for “${label}” in Jobs.`
                : downloadStatus(receipt, `Queued ${plural(receipt.jobs.length, "download")} for ${label}.`));
            }));
            props.onRefresh();
          });
        } else if (count > MOST_FILES && typeof client.createSelectionFromQuery === "function") {
          void aside(async () => {
            const request = catalogQuery(query), { ast } = request;
            const within = [...segments(query.within), ...path];
            const named = within.find(part => part.key === "content_type")?.value;
            // As in filesOfBranch, the catalog accepts one concrete file type per query.
            const types = props.allTypes ? contentTypes.filter(type => !named || type === named) : [ast.content_type];
            const thread = threadDownload(ast, props.threadLevels ?? DEFAULT_THREAD_LEVELS, [], new Map());
            thread.starts.push({ ...origin, files: [] });
            const options = { levels: [], within, evaluated_at_utc_secs: ast.evaluated_at_utc_secs, timezone_offset_secs: ast.timezone_offset_secs };
            await Promise.all(types.map(async content_type => {
              const label = (origin.label ?? "Branch") + (types.length > 1 ? ` · ${TYPE_NAMES[content_type]}` : "");
              const selection: BranchSelection = { kind: "download_matching", label, thread, options,
                query: { ...request, ast: { ...ast, content_type, projection: "files", set_gate: null } } };
              const created = await client.createSelectionFromQuery({
                action_kind: selection.kind, query: selection.query, options, label,
                expected_catalog_revision: result?.meta.catalog_revision,
                expected_policy_generation: result?.meta.policy_generation,
              });
              if (props.onBranchSelection) props.onBranchSelection(selection, created);
              else if (!("work" in created)) props.onManifest({ ...created, kind: selection.kind, count: created.total_files, thread, branchSelection: selection });
              if ("work" in created) props.onStatus(`Queued large selection from “${label}” in Jobs.`);
            }));
          });
        } else {
          void aside(() => freeze("download_matching", { path, origin }));
        }
      }}
      onLeafOrigin={(id, origin) => origins.set(id, origin)}
      onSelectBranch={(path, count, shown, on, origin) => {
        const key = JSON.stringify(path);
        if (on && !shown) {
          const request = catalogQuery(query);
          const within = [...segments(query.within), ...path];
          pendingGroupQueries.current.set(key, {
            label: origin.label ?? "Branch",
            query: request,
            options: { levels: [], within, evaluated_at_utc_secs: request.ast.evaluated_at_utc_secs, timezone_offset_secs: request.ast.timezone_offset_secs },
            group: [],
          });
        } else {
          pendingGroupQueries.current.delete(key);
        }
        selectGroup(key, count, shown, () => filesOfBranch(client, query, props.allTypes ? null : query.ast.content_type, path), on, origin);
      }}
      snapshot={policyKey(result?.meta)} /> : page.cancelled && !entries.length ? note : searching ? <>{doing && <div className="result-count"><Working since={since}>{doing}</Working></div>}{note}{job?.state !== "cancelled" && <WaitingRows rows={presentation === "details"} label="" />}</> : page.error ? <div className="browse-state">
      <img src="/branding/illustrations/08-connection-problem.webp" alt="" width="720" height="470" />
      <p role="alert">{page.error}</p><button type="button" className="primary-btn" onClick={page.retry}>Retry</button></div> :
      result && !entries.length ? <div className="browse-state">
        <img src={`/branding/illustrations/${hasConstraints ? "07-no-results" : onboarding ? "01-onboarding-welcome" : "06-empty-state"}.webp`}
          alt="" width="720" height={hasConstraints ? 582 : onboarding ? 449 : 463} />
        <h2>{hasConstraints ? "No matching results" : query.opened ? "Nothing here any more" : onboarding ? "Connect your first provider" : "No catalog results"}</h2>
        <p>{hasConstraints ? "Try a different search or remove a filter." : query.opened ? "These files are no longer in the list." : onboarding
          ? "Add a Usenet provider, then follow a group to start indexing." : "Follow a group and crawl it, or import an NZB."}</p>
        <SearchInstead query={query} onQueryChange={props.onQueryChange} />
        <div className="row-inline">
        {query.ast.scope.scope === "group" && !query.opened && <button onClick={props.onFollowGroup}>Crawl now in Groups</button>}
        {onboarding && <button className="primary-btn" onClick={props.onProviders}>Add provider</button>}
        {hasConstraints ? <button type="button" className="primary-btn" onClick={clearAllFilters}>Clear filters</button> : query.opened ? <button type="button" className="primary-btn" onClick={props.onBack}>Go back</button> : <>
          {!onboarding && <button type="button" className="primary-btn" onClick={props.onFollowGroup}>Follow a group</button>}<button type="button" onClick={props.onImportNzb}>Import NZB</button>
        </>}</div></div> :
      result && <div className="results-list" data-outgoing={outgoing ? "" : undefined} inert={!!outgoing}><div className="result-count">
        {presentation !== "details" && <MarkBox mark={pageMark} label="Select all shown" disabled={busy || !items.length} why={!page.loading && !items.length && "Nothing is listed"} onChange={selectPage} />}
        {result.headings?.length ? <>{!result.pending && <span><strong>{countLabel(result)}</strong> {result.total_distinct === 1 ? noun[0] : noun[1]} in {plural(result.total_groups ?? 0, "group")}</span>}
          <span className="group-folds"><button type="button" className="link-button" onClick={() => page.folds?.setAll(true)}>Close all groups</button>
          <button type="button" className="link-button" onClick={() => page.folds?.setAll(false)}>Open all groups</button></span></> :
        <span><strong>{result.items.length ? `${first.toLocaleString()}–${last.toLocaleString()}` : "0"}</strong>{total && ` of ${total}`} {total && result.total_distinct === 1 ? noun[0] : noun[1]}</span>}
        {doing && <Working since={since}>{doing}</Working>}</div>
      {note}
      {!drawn ? <WaitingRows rows={presentation === "details"} label="" /> : presentation === "details" ? <div className="table-scroll panel" role="region" aria-label="Browse comparison" tabIndex={0}>
        <table className="data-table results-table" data-thumbnails={props.rows === "none" ? undefined : props.rows} aria-label="Browse results" aria-rowcount={entries.length + 1}>
          <colgroup>{COLUMNS.map(column => <col key={column.id} className={"col-" + column.id} />)}</colgroup>
          <thead><tr>{COLUMNS.map(column => <ColumnHead key={column.id} column={column} grouped={!!query.levels?.length} sort={query.ast.sort_keys[0]}
            onSort={key => props.onQueryChange({ ...query, ast: { ...query.ast, sort_keys: [key] } })}>
            {column.id === "select" && <MarkBox mark={pageMark} label="Select all shown" disabled={busy || !items.length} why={!page.loading && !items.length && "Nothing is listed"} onChange={selectPage} />}</ColumnHead>)}</tr></thead>
          <LongList key={props.rows} kind={"details/" + props.rows} table items={entries} isWide={isHeading} itemKey={entryKey} render={renderEntry} pinned={pinned} /></table></div> :
        <LongList kind={[presentation, query.ast.projection].join("/")} items={entries} isWide={isHeading} itemKey={entryKey} render={renderEntry} pinned={pinned}
          className={"items-" + presentation} style={{ "--thumbnail-size": props.size + "px" } as CSSProperties} />}
      </div>}
    {presentation !== "threaded" && result && !page.moreError && (page.more || page.loadingMore) && <WaitingRows rows={presentation === "details"} />}
    {presentation !== "threaded" && result && page.more !== undefined && (page.more || page.moreError) && <div className="pagination" role="group" aria-label="More results">
      <span role="status">{page.moreError ?? `${items.length.toLocaleString()}${total ? ` of ${total}` : ""} loaded`}{page.loadingMore && " · Loading more…"}</span>
      {page.more && <LoadMore auto={!page.moreError} onLoad={page.more}>{page.moreError ? "Try again" : "Load more"}</LoadMore>}</div>}
    {presentation !== "threaded" && result && page.more === undefined && (page.previous || page.next) && <nav className="pagination" aria-label="Pages">
      <button type="button" disabled={page.loading || !!page.error || !page.previous} {...off(!!page.error && NOT_READ, !page.loading && !page.previous && "This is the first page")} onClick={() => page.previous?.()}><ChevronLeftIcon size={16} />Previous page</button>
      <span>Page {page.pageNumber ?? 1}</span>
      <button type="button" disabled={page.loading || !!page.error || !page.next} {...off(!!page.error && NOT_READ, !page.loading && !page.next && "This is the last page")} onClick={() => page.next?.()}>Next page<ChevronRightIcon size={16} /></button></nav>}
    {(totalSelected > 0 || selecting.size > 0 || manifest) && <section aria-label="Bulk selection" className="bulk-bar">
      {manifest ? <div className="bulk-question"><p role="status">{describeManifest(manifest)}</p>
        <button type="button" className={manifest.kind === "delete_local_copy" ? "danger-btn" : "primary-btn"} disabled={busy || manifest.count <= leftOut(manifest)}
          {...off(manifest.count <= leftOut(manifest) && "All of these files are hidden or blocked")}
          onClick={() => run(() => execute(manifest))}>{manifest.kind === "delete_local_copy" ? "Delete copies" : "Start download"}</button>
        <button type="button" disabled={busy} onClick={() => props.onManifest(null)}>Cancel</button></div> : <>
      <button type="button" className="icon-button" aria-label="Deselect all" title="Deselect all (Esc)"
        disabled={busy} onClick={clearSelection}><CloseIcon size={16} /></button>
      <strong className="bulk-count">{totalSelected.toLocaleString()} selected</strong>
      {selecting.size > 0 && <span className="muted" role="status">Selecting…</span>}
      {selecting.size > 0 && pendingGroupQueries.current.size > 0 && typeof client.enqueueQueryDownload === "function" && <button type="button" className="primary-btn" onClick={() => void aside(async () => {
        const pending = [...pendingGroupQueries.current.values()];
        const resolved = [...selected, ...singletons];
        clearSelection();
        await Promise.all(pending.map(p => client.enqueueQueryDownload({
          query: p.query, options: p.options, group: p.group, label: p.label,
          expected_policy_generation: result?.meta.policy_generation,
        })));
        if (resolved.length) {
          const { manifest_id } = await client.createSelection("download_matching", [...new Set(resolved)]);
          await client.enqueueManifestDownload(manifest_id);
        }
        props.onStatus(`Queued download for ${plural(pending.length + (resolved.length ? 1 : 0), "selection")} in Jobs.`);
        props.onRefresh();
      })}>Queue in Jobs</button>}
      {checking && <><span className="muted" role="status">Checking the files…</span><button type="button" className="quiet-btn" onClick={dropQuestion}>Cancel</button></>}
      <button type="button" className="primary-btn" disabled={busy || unready || checking} {...off(unreadyWhy)} onClick={() => void aside(() => freeze("download_matching"))}><DownloadIcon size={16} />Download…</button>
      {selectionProjection === "files" && selected.length > 0 && typeof client.previewPreset === "function" && <button type="button" disabled={busy || unready} {...off(unreadyWhy)}
        aria-label="Download with preset…" title="Download with a preset" onClick={() => setPresetFiles([...selected])}>With preset…</button>}
      {menus.collect && <button type="button" disabled={busy || unready} {...off(unreadyWhy)} title="Put the selected files together in a set" onClick={collectSelected}><LayersIcon size={16} />Put in a set…</button>}
      <button type="button" disabled={busy || unready} {...off(unreadyWhy)} onClick={exportSelected}>Export NZB</button>
      <button type="button" className="icon-button" popoverTarget={bulkMenu} aria-label="More actions" title="More actions" disabled={busy || unready} {...off(unreadyWhy)}><MoreIcon size={18} /></button>
      <div popover="auto" id={bulkMenu} className="panel browse-popover menu-popover" aria-label="More actions">
        {selectionProjection === "sets" && <button type="button" popoverTarget={bulkMenu} popoverTargetAction="hide"
          onClick={() => void aside(() => freeze("download_entire_set"))}>Download whole sets, without the filters…</button>}
        {selectionProjection === "files" && selected.length > 0 && typeof client.exportFilesCsv === "function" && <button type="button" popoverTarget={bulkMenu} popoverTargetAction="hide"
          onClick={() => void aside(exportCsv)}>Export the list as CSV</button>}
        <button type="button" className="menu-danger" popoverTarget={bulkMenu} popoverTargetAction="hide"
          onClick={() => void aside(() => freeze("delete_local_copy"))}>Delete downloaded copies…</button>
      </div>
      {selectionProjection === "sets" && !singletons.length && selected.length >= 2 && <ConfirmButton label="Merge sets…" confirmLabel="merge" variant="default"
        target={JSON.stringify(selected)} disabled={busy || page.loading || !!page.error} why={!!page.error && NOT_READ}
        description={`Merge ${plural(selected.length, "set")} into “${setTitle(selected[0])}”? The others stop being separate sets.`}
        onConfirm={() => run(async () => {
          const r = await client.mergeSets(selected[0], selected.slice(1));
          if (!mounted.current) return;
          props.onMerged(r.target_set_id, r.meta); setSelected([r.target_set_id]); props.onInspectSet(r.target_set_id); props.onRefresh();
        })} />}
</>}
    </section>}
    {notice && <UndoToast {...notice} onDismiss={() => setNotice(null)} />}
    {presetFiles && <PresetDownloadDialog client={client} fileIds={presetFiles} onClose={() => setPresetFiles(null)}
      onManage={props.onManagePresets} onQueued={jobs => { props.onStatus(jobs ? `Queued ${jobs.length} download jobs.` : QUEUING); props.onRefresh(); }} />}
    {previewHeading && (() => {
      const found = headingPart(previewHeading, result?.headings ?? []);
      return <QuickPreviewDialog
        client={client}
        title={headingLabel(previewHeading)}
        subtitle={filesInGroup(previewHeading.file_count, result?.pending)}
        totalCount={previewHeading.file_count}
        showFileTypeIcons={props.showFileTypeIcons}
        load={signal => client.quickPreview({
          query: { ...catalogQuery(query), ...(props.collapseArchives ? { collapse_archives: true } : {}) },
          options: groupedOptions(query),
          group: previewHeading.path,
          limit: 6,
        }, signal)}
        onOpenFile={(file, seq) => props.onPreview(file, seq)}
        onOpenGrid={found && menus.openPart ? () => menus.openPart!(found.part, "grid", found.siblings) : undefined}
        onOpenGallery={found && menus.openPart ? () => menus.openPart!(found.part, "gallery", found.siblings) : undefined}
        onOpenNewTab={found && menus.openPartInNewTab ? () => menus.openPartInNewTab!(found.part, "grid", found.siblings) : undefined}
        onDownload={previewHeading.file_count > 0 ? () => void aside(() => queueGroupDownload(previewHeading)) : undefined}
        onClose={() => setPreviewHeading(null)}
      />;
    })()}
  </div>;
}

/** Stands for rows or cards that are still being read. */
function WaitingRows({ rows, label }: { rows: boolean; label?: string }) {
  if (rows) return <Skeleton label={label ?? "Loading more."} rows={12} />;
  return <div className="results-skeleton" role={label && "status"} aria-hidden={!label || undefined}>{label && <span className="visually-hidden">{label}</span>}
    {Array.from({ length: 8 }, (_, i) => <span key={i} aria-hidden="true" />)}</div>;
}

function ColumnHead({ column, sort, grouped, onSort, children }: {
  column: typeof COLUMNS[number]; sort?: SortKey; grouped?: boolean; onSort: (key: SortKey) => void; children?: ReactNode;
}) {
  const { id, label, field, first = "asc" } = column;
  const current = field && sort?.field === field ? sort.direction : null;
  if (!field) return <th scope="col" className={"col-" + id}>{children || null}<span className="visually-hidden">{label}</span></th>;
  return <th scope="col" className={"col-" + id} aria-sort={current ? (current === "asc" ? "ascending" : "descending") : undefined}>
    <button type="button" className="sort-head" title={`${grouped ? "Sort the files in each group by" : "Sort by"} ${label.toLowerCase()}`} onClick={() => onSort({ field, null_ordering: "unknown_last",
      direction: current ? (current === "asc" ? "desc" : "asc") : first })}>{label}{current === "asc" ? <ChevronUpIcon size={14} /> : current === "desc" ? <ChevronDownIcon size={14} /> : null}</button></th>;
}

function SetCard({ set, index, render, client, showIcons, width }: {
  set: SetRowDto; index: number; client: ApiClient; showIcons: boolean; width: number;
  render: (item: Row, index: number, sample?: FileRowDto[] | null, cover?: ReactNode, ref?: React.Ref<HTMLElement>) => ReactNode;
}) {
  const ref = useRef<HTMLElement>(null);
  const sample = useSetSample(client, set, ref);
  return <>{render(set, index, sample, <SetMosaic set={set} sample={sample} client={client} showIcons={showIcons} width={width} />, ref)}</>;
}
