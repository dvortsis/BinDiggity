import { Fragment, useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type KeyboardEvent, type ReactNode } from "react";
import type { ApiClient } from "../api";
import type { ActionKind, ContentType, DecimalId, FileRowDto, NewsgroupDto, NzbExportDto, Presentation, SelectionResponse, SetRowDto, ThreadLevelSpec } from "../contracts";
import { DEFAULT_THREAD_LEVELS, buildDefaultQueryAst } from "../contracts";
import { ContentTabs, QueryControls, clearBrowseFilters, titleCase, type BrowseQuery, type PageGrouping } from "./BrowseQueryControls";
import { countLabel, publicationKey, resolveSelectionFiles, useBrowsePage as useCatalogPage, type BrowsePage as CatalogPage } from "./browseCatalog";
import { CompletenessBadge, downloadStatus, FileTypeIcon, fileName, PhotoThumbnail, relativeAge, useOperation } from "./FileDetails";
import { VideoStill } from "./VideoStill";
import { ConfirmButton } from "./ConfirmButton";
import { FolderIcon, GroupsIcon, FileIcon, LayersIcon, PlayIcon, InfoIcon, ImageIcon, VideoIcon, ArchiveIcon, CloseIcon,
  ChevronLeftIcon, ChevronRightIcon, GaugeIcon } from "./Icons";
import { collapseDuplicates, StatusBadges, useFileStatuses } from "./FileEvidence";
import { PresetDownloadDialog } from "./PresetDownloads";
import { formatBytes } from "./StorageBackupPanel";
import { CategoryFacetsPanel } from "./CategoryFacetsPanel";
import { LoadMore, LongList } from "./LongList";
import { ThreadedBrowseView } from "./ThreadedBrowseView";
import { NzbExportResult } from "./NzbExchange";
import { UndoToast, useUndoNotice, type UndoNotice } from "./UndoToast";
import { editableTarget, ignoreKey, openPopover, MODAL_SELECTOR } from "./interaction";
import { useSingleCharacterShortcuts } from "./ShortcutsDialog";

interface BrowsePage extends CatalogPage { pageNumber?: number }

export function useBrowsePage(...args: Parameters<typeof useCatalogPage>): BrowsePage {
  const page = useCatalogPage(...args);
  const [number, setNumber] = useState(1);
  const first = !page.loading && !page.previous;
  useEffect(() => { if (first) setNumber(1); }, [first]);
  return { ...page, pageNumber: first ? 1 : number,
    previous: page.previous && (() => { setNumber(n => Math.max(1, n - 1)); page.previous?.(); }),
    next: page.next && (() => { setNumber(n => n + 1); page.next?.(); }) };
}
export type { BrowsePage, BrowseQuery };
type Row = FileRowDto | SetRowDto;
export interface BrowseViewProps {
  activeCrawls: number | null;
  followedCount: number | null;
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
  catalogUpdatePending?: boolean;
  contentTypeCounts?: Partial<Record<ContentType, number>>;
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
  onRefresh: () => void;
  onStatus: (message: string) => void;
  onFollowGroup: () => void;
  onProviders: () => void;
  initialSelection?: readonly DecimalId[];
  onImportNzb: () => void;
  onManagePresets?: () => void;
  onSelectionChange?: (projection: "sets" | "files", ids: readonly DecimalId[]) => void;
}

/** Names a query for its selection, which another page size does not change. */
export function selectionQueryKey(query: BrowseQuery) {
  return JSON.stringify({ ...query, ast: { ...query.ast, page_size: 0 } });
}

/** Page-header summary. Every figure comes from a loaded inventory; unknown values show a dash. */
export function BrowseMetrics({ followedCount, matching, activeCrawls, projection }: {
  followedCount: number | null; matching: number | null; activeCrawls: number | null; projection: "sets" | "files";
}) {
  return <dl className="browse-metrics">
    <div><GroupsIcon /><dt>Followed groups</dt><dd>{followedCount?.toLocaleString() ?? "—"}</dd></div>
    <div><FileIcon /><dt>Matching {projection}</dt><dd>{matching?.toLocaleString() ?? "—"}</dd></div>
    <div><GaugeIcon /><dt>Running crawls</dt><dd>{activeCrawls?.toLocaleString() ?? "—"}</dd></div>
  </dl>;
}

interface FrozenManifest extends SelectionResponse { kind: ActionKind; count: number; exportIds?: DecimalId[] }
const NO_IDS: readonly DecimalId[] = [];
function rowId(row: Row) { return "file_id" in row ? row.file_id : row.set_id; }
function rowKey(row: Row) { return ("file_id" in row ? "file:" : "set:") + rowId(row); }
function rowName(row: Row) { return "file_id" in row ? fileName(row) : row.title ?? "Set " + row.set_id; }
const kinds = {
  download_matching: "Download Matching", download_entire_set: "Download Entire Set",
  export_nzb: "Export NZB", delete_local_copy: "Delete Local Copy",
} as const;
const MEDIA_ICONS: Record<ContentType, typeof ImageIcon> = { photos: ImageIcon, videos: VideoIcon, archives: ArchiveIcon, unidentified: FileIcon };

/** A designed tile for media without a decoded thumbnail. */
function MediaTile({ file, showIcons }: { file: FileRowDto; showIcons: boolean }) {
  const Icon = MEDIA_ICONS[file.content_type];
  return <div className="file-cover" data-medium={file.content_type} aria-hidden="true">
    {file.content_type === "videos" ? <span className="play-glyph"><PlayIcon /></span> :
      showIcons ? <FileTypeIcon file={file} showIcons /> : <Icon />}
    <b>{file.extension?.replace(/^\./, "").toUpperCase() || titleCase(file.content_type)}</b>
  </div>;
}

function Thumb({ file, client, showIcons, width }: { file: FileRowDto; client: ApiClient; showIcons: boolean; width: number }) {
  if (file.content_type === "photos") return <PhotoThumbnail client={client} file={file} width={width} />;
  const tile = <MediaTile file={file} showIcons={showIcons} />;
  return file.content_type === "videos" ? <VideoStill client={client} file={file} width={width}>{tile}</VideoStill> : tile;
}

/** Reads the first four permitted members once the card is visible, for the mosaic and its byline. */
function useSetSample(client: ApiClient, set: SetRowDto, root: React.RefObject<HTMLElement | null>) {
  const [sample, setSample] = useState<FileRowDto[] | null>(null);
  useEffect(() => {
    setSample(null);
    if (!root.current || typeof IntersectionObserver === "undefined") return;
    let current = true;
    const observer = new IntersectionObserver(entries => {
      if (!entries.some(entry => entry.isIntersecting)) return;
      observer.disconnect();
      const ast = { ...buildDefaultQueryAst(set.content_type), scope: { scope: "set" as const, value: set.set_id },
        hierarchy_keys: [], page_size: 4 };
      void client.queryCatalog({ ast }).then(result => {
        if (current) setSample(result.items.filter((item): item is FileRowDto => "file_id" in item).slice(0, 4));
      }).catch(() => { if (current) setSample([]); });
    });
    observer.observe(root.current);
    return () => { current = false; observer.disconnect(); };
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

export function BrowseView(props: BrowseViewProps) {
  const [grouping, setGrouping] = useState<PageGrouping>("None");
  const undo = useUndoNotice();
  const [levels, setLevels] = useState(props.threadLevels ?? DEFAULT_THREAD_LEVELS);
  useEffect(() => { if (props.threadLevels) setLevels(props.threadLevels); }, [props.threadLevels]);
  const [allTypes, setAllTypes] = useState(false);
  const [size, setSize] = useState(236);
  const [collapse, setCollapse] = useState(false);
  const [manifest, setManifest] = useState<FrozenManifest | null>(null);
  const merged = useRef<{ key: string; id: DecimalId } | null>(null);
  const { query, page, showContentTabs = true } = props;
  const selectionKind = props.presentation === "threaded" ? "files" : query.ast.projection;
  const queryKey = selectionQueryKey(query);
  const selectionScope = JSON.stringify([queryKey, selectionKind, props.presentation === "threaded" && allTypes]);
  const lastSelectionScope = useRef(selectionScope);
  const snapshot = queryKey + "/" + publicationKey(page.result?.meta);
  useEffect(() => {
    if (merged.current?.key === snapshot) merged.current = null;
  }, [snapshot]);
  const panel = { id: "browse-content-panel", tabIndex: 0, ...(showContentTabs
    ? { role: "tabpanel", "aria-labelledby": "tab-" + query.ast.content_type }
    : { role: "region", "aria-label": titleCase(query.ast.content_type) + " results" }) };
  return <section className="browse-workspace" aria-label="Browse">
    {props.catalogUpdatePending && <div className="row-inline"><span role="status">New catalog updates available</span>
      <button onClick={props.onRefresh}>Refresh</button></div>}
    {showContentTabs && <ContentTabs counts={props.contentTypeCounts} value={query.ast.content_type} onChange={content_type => {
      if (content_type !== query.ast.content_type) props.onQueryChange({ ...query, branch: null, ast: { ...query.ast, content_type } });
    }} />}
    <div {...panel}>
      <QueryControls {...props} grouping={grouping} onGrouping={setGrouping} hierarchy={page.result?.hierarchy ?? []} thumbnailSize={size} onThumbnailSize={setSize}
        collapseDuplicates={collapse} onCollapseDuplicates={typeof props.client.getFileStatuses === "function" ? setCollapse : undefined} />
      <CategoryFacetsPanel {...props} snapshot={snapshot} onUndoNotice={props.onUndoNotice ?? undo.onUndoNotice} />
      <Results key={snapshot + selectionScope} {...props} allTypes={allTypes} onAllTypesChange={setAllTypes}
        threadLevels={levels} onThreadLevelsChange={next => { setLevels(next); props.onThreadLevelsChange?.(next); }}
        onUndoNotice={props.onUndoNotice ?? undo.onUndoNotice}
        onSelectionChange={(projection, ids) => { lastSelectionScope.current = selectionScope; props.onSelectionChange?.(projection, ids); }} grouping={grouping} collapse={collapse} size={size} manifest={manifest} onManifest={setManifest}
        initialSelection={merged.current?.key === snapshot ? [merged.current.id] : lastSelectionScope.current === selectionScope ? [...(props.initialSelection ?? [])] : []}
        onMerged={(id, meta) => { merged.current = { key: queryKey + "/" + publicationKey(meta), id }; }} />
    </div>{undo.toast}
  </section>;
}

function Results(props: BrowseViewProps & {
  grouping: PageGrouping;
  collapse: boolean;
  size: number;
  manifest: FrozenManifest | null;
  onManifest: (manifest: FrozenManifest | null) => void;
  allTypes: boolean;
  onAllTypesChange: (allTypes: boolean) => void;
  initialSelection: DecimalId[];
  onMerged: (id: DecimalId, meta: SelectionResponse["meta"]) => void;
}) {
  const { client, query, page, presentation, manifest } = props;
  const { result } = page;
  const fileIds = useMemo(() => (result?.items ?? []).flatMap(row => "file_id" in row ? [row.file_id] : []), [result]);
  const statuses = useFileStatuses(client, presentation === "threaded" ? NO_IDS : fileIds);
  const [unfolded, setUnfolded] = useState<ReadonlySet<DecimalId>>(new Set());
  const {items, headings, copies} = useMemo(() => {
    const folded = collapseDuplicates(result?.items ?? [], row => props.collapse && "file_id" in row ? statuses.get(row.file_id) : undefined);
    const copies = folded.hidden;
    const rows = folded.rows.flatMap(row => unfolded.has(rowId(row)) ? [row, ...copies.get(row)?.copies ?? []] : [row]);
    const headings = new Map<Row,string>();
    if (query.ast.projection === "sets" || props.grouping === "None") return {items: rows, headings, copies};
    const groups = new Map<string, Row[]>();
    for (const row of rows) {
      if (!("file_id" in row)) continue;
      const key = props.grouping === "Sender" ? row.normalized_sender :
        props.grouping === "Date" ? (row.post_date_utc === null ? null : new Date(row.post_date_utc*1000).toLocaleDateString()) :
        row.normalized_subject?.replace(/\b\d+\s*(?:of|\/)\s*\d+\b/gi, "#/#");
      const label = key || "Unknown";
      if (!groups.has(label)) groups.set(label, []);
      groups.get(label)!.push(row);
    }
    for (const [label, members] of groups) headings.set(members[0], label + " · " + members.length + " on this page");
    return {items: [...groups.values()].flat(), headings, copies};
  }, [result, props.grouping, query.ast.projection, props.collapse, statuses, unfolded]);
  const [selected, setSelected] = useState<DecimalId[]>(props.initialSelection);
  const [singletons, setSingletons] = useState<DecimalId[]>([]);
  const totalSelected = selected.length + singletons.length;
  const selectionProjection = presentation === "threaded" ? "files" : query.ast.projection;
  const flatPagePending = presentation !== "threaded" && ((page.loading && !page.refreshing) || !!page.error || !result);
  const [active, setActive] = useState<string | null>(null);
  const [notice, setNotice] = useState<UndoNotice | null>(null);
  const [kind, setKind] = useState<ActionKind>("download_matching");
  const [presetFiles, setPresetFiles] = useState<DecimalId[] | null>(null);
  const [exported, setExported] = useState<{ ids: DecimalId[]; result: NzbExportDto } | null>(null);
  const { run, busy, error } = useOperation();
  const singleChar = useSingleCharacterShortcuts();
  const list = useRef<HTMLDivElement>(null);
  const mounted = useRef(true);
  const selectionCallback = useRef(props.onSelectionChange);
  selectionCallback.current = props.onSelectionChange;
  useLayoutEffect(() => { mounted.current = true; return () => { mounted.current = false; }; }, []);
  useEffect(() => { selectionCallback.current?.(selectionProjection, selected); }, [selectionProjection, selected]);
  // The narrowest column the grid allows (`.items-grid` and `.items-gallery` in workspace.css).
  const tileWidth = presentation === "gallery" ? props.size * 1.45 : props.size;
  const visibleActive = items.some(r => rowKey(r) === active) ? active : items[0] && rowKey(items[0]);
  const pinned = items.findIndex(row => rowKey(row) === visibleActive);
  const scopeGroup = query.ast.scope.scope === "group" ? props.groups.find(g => g.group_id === (query.ast.scope as { value: string }).value)?.group_name : undefined;
  function toggle(id: DecimalId) {
    setSelected(prev => prev.includes(id) ? prev.filter(value => value !== id) : [...prev, id]); setNotice(null);
  }
  function toggleRow(row: Row) {
    if (query.ast.projection === "sets" && "file_id" in row) {
      setSingletons(ids => ids.includes(row.file_id) ? ids.filter(id => id !== row.file_id) : [...ids, row.file_id]);
      setNotice(null);
    } else toggle(rowId(row));
  }
  const awaited = useRef<string | null>(null);
  function focus(key: string | null | undefined) {
    const entry = Array.from(list.current?.querySelectorAll<HTMLElement>("[data-result]") ?? [])
      .find(el => el.dataset.rowKey === key);
    if (entry) { entry.focus(); entry.scrollIntoView?.({ block: "nearest" }); }
    // A long list draws only what is near the screen, and always the active row.
    else if (key && key !== active && items.some(row => rowKey(row) === key)) { awaited.current = key; setActive(key); }
  }
  useLayoutEffect(() => {
    if (awaited.current === null || awaited.current !== active) return;
    awaited.current = null;
    focus(active);
  });
  function open(item: Row) {
    setActive(rowKey(item));
    if ("file_id" in item) props.onPreview(item, items.filter((r): r is FileRowDto => "file_id" in r));
    else props.onInspect(item);
  }
  function clearSelection() {
    if (totalSelected >= 2) {
      const previous = [...selected], previousFiles = [...singletons], previousActive = visibleActive;
      setNotice({ message: `Cleared ${totalSelected} selected items.`, undoLabel: "Undo clear selection", onUndo: () => {
        setSelected(previous); setSingletons(previousFiles); setActive(previousActive ?? null); focus(previousActive);
      } });
    }
    setSelected([]); setSingletons([]);
  }
  useEffect(() => {
    function escape(event: globalThis.KeyboardEvent) {
      if (event.key !== "Escape" || ignoreKey(event) || event.altKey || event.ctrlKey || event.shiftKey ||
        busy || !totalSelected || editableTarget(event.target) || openPopover() || document.querySelector(MODAL_SELECTOR)) return;
      const main = list.current?.closest("main");
      if (!main || main.inert || !(event.target === document || event.target === document.body || main === event.target ||
        (event.target instanceof Node && list.current?.contains(event.target)))) return;
      event.preventDefault();
      clearSelection();
    }
    document.addEventListener("keydown", escape);
    return () => document.removeEventListener("keydown", escape);
  });
  function keydown(e: KeyboardEvent<HTMLElement>, index: number) {
    const navigation = e.key.startsWith("Arrow") || (singleChar && (e.key === "j" || e.key === "k"));
    if (ignoreKey(e.nativeEvent, navigation) || e.altKey || e.ctrlKey || e.shiftKey) return;
    if (e.key === "Escape" && totalSelected && !busy) { e.preventDefault(); clearSelection(); return; }
    if (e.target !== e.currentTarget) return;
    const item = items[index];
    if (e.key === " " || (singleChar && e.key === "x")) { if (!busy) toggleRow(item); }
    else if (e.key === "Enter") open(item);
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
  async function freeze() {
    let members = selected;
    if (selectionProjection === "sets" && selected.length) {
      if (!result) return;
      members = await resolveSelectionFiles(client, query, result.meta, selected, kind, () => mounted.current);
    }
    const ids = [...new Set([...members, ...singletons])];
    if (!mounted.current) return;
    if (!ids.length) throw new Error("No eligible files match the selection.");
    const frozen = await client.createSelection(kind, ids);
    if (mounted.current) props.onManifest({ ...frozen, kind, count: ids.length, exportIds: kind === "export_nzb" ? ids : undefined });
  }
  async function exportNzb(ids: DecimalId[], allowIncomplete = false) {
    const result = await client.exportNzb(ids, allowIncomplete);
    setExported({ ids, result });
    props.onStatus(result.xml === null ? "Some parts are missing. Review the warnings before exporting." : `Exported ${result.file_count} files to NZB.`);
  }
  function renderRow(item: Row, index: number) {
    const heading = headings.get(item);
    return <Fragment key={rowKey(item)}>{heading && (presentation === "details" ? <tr><th colSpan={5}>{heading}</th></tr> :
      <h3 className="result-group-heading">{heading}</h3>)}
      {"set_id" in item && presentation !== "details"
        ? <SetCard key={rowId(item)} set={item} index={index} render={renderItem} client={client} showIcons={props.showFileTypeIcons} width={tileWidth} />
        : renderItem(item, index)}</Fragment>;
  }
  function renderItem(item: Row, index: number, sample?: FileRowDto[] | null, cover?: ReactNode, cardRef?: React.Ref<HTMLElement>) {
    const id = rowId(item), name = rowName(item);
    const file = "file_id" in item ? item : null;
    const set = "set_id" in item ? item : null;
    const singleton = file?.is_singleton && query.ast.projection === "sets" ? <span className="badge">Singleton</span> : null;
    const copyInfo = copies.get(item);
    const unfoldedHere = unfolded.has(id);
    const evidenceBadges = file && <><StatusBadges status={statuses.get(file.file_id)} />
      {copyInfo && <button type="button" className="badge badge-info" aria-expanded={unfoldedHere} title={copyInfo.reason}
        aria-label={`${unfoldedHere ? "Hide" : "Show"} ${copyInfo.copies.length} more ${copyInfo.copies.length === 1 ? "copy" : "copies"} of ${name}: ${copyInfo.reason}`}
        onClick={() => setUnfolded(old => { const next = new Set(old); if (!next.delete(id)) next.add(id); return next; })}>+{copyInfo.copies.length} {copyInfo.copies.length === 1 ? "copy" : "copies"}</button>}</>;
    const isSelected = (file && query.ast.projection === "sets" ? singletons : selected).includes(id);
    const check = <input type="checkbox" disabled={busy} aria-label={`Select ${file ? "file" : "set"} ${name}`}
      checked={isSelected} onChange={() => toggleRow(item)} />;
    const icon = file ? <FileTypeIcon file={file} showIcons={props.showFileTypeIcons} /> : <LayersIcon />;
    const lead = sample?.[0];
    const sender = file ? file.normalized_sender : lead?.normalized_sender ?? null;
    const posted = file ? file.post_date_utc : sample?.reduce<number | null>((max, f) => f.post_date_utc !== null && (max === null || f.post_date_utc > max) ? f.post_date_utc : max, null) ?? null;
    const source = file ? file.normalized_sender ?? "Unknown sender" : set?.set_tag ?? "Unknown tag";
    const evidence = file ? [file.extension?.toUpperCase(), file.known_bytes === null ? null : formatBytes(file.known_bytes),
      file.completeness === "structurally_complete" ? "Complete" : file.completeness.replaceAll("_", " "),
      file.availability.replaceAll("_", " ")].filter(Boolean).join(" · ") : `${set!.matching_count} matching of ${set!.eligible_count} eligible`;
    const title = file ? <button type="button" className="file-title" aria-label={`Preview ${name}`}
      onClick={() => open(item)}>{name}</button> : <span className="set-title">{name}</span>;
    const actions = <div className="card-actions">
      {set && <button type="button" aria-label={`Inspect Set ${name}`} onClick={() => open(item)}><InfoIcon size={16} />Inspect Set</button>}
      {file && <button type="button" aria-label={"Details for " + name} title="Details" onClick={() => props.onInspect(item)}><InfoIcon size={16} /><span className="visually-hidden">Details</span></button>}
      {set && <button aria-label={`Browse Set Files ${name}`} type="button" onClick={() => props.onQueryChange({ ...query, branch: null,
        ast: { ...query.ast, projection: "files", scope: { scope: "set", value: id } } })}><FolderIcon size={16} />Browse Set Files</button>}
    </div>;
    const key = rowKey(item);
    const attrs = { "data-result": id, "data-row-key": key, "data-inspected": props.inspectorOpen && active === key, tabIndex: visibleActive === key ? 0 : -1,
      "data-selected": isSelected || undefined,
      onClick: (event: React.MouseEvent<HTMLElement>) => {
        if (!(event.target instanceof Element) || event.target.closest("button, input, label, a, select, summary")) return;
        event.currentTarget.focus();
        open(item);
      },
      onFocus: () => { setActive(key); props.onActiveItem(item); },
      onKeyDown: (e: KeyboardEvent<HTMLElement>) => keydown(e, index) };
    if (presentation === "details") return <tr key={id} {...attrs}><td>{check}</td><th scope="row"><span className="cell-name">{icon} {title} {singleton}{evidenceBadges}</span></th>
      <td>{source}</td><td>{file ? <span className="cell-status"><CompletenessBadge file={file} />{[file.extension?.toUpperCase(),
        file.known_bytes === null ? null : formatBytes(file.known_bytes), file.availability.replaceAll("_", " ")].filter(Boolean).join(" · ")}</span> : evidence}</td>
      <td>{actions}</td></tr>;
    const facts = file ? [posted !== null ? relativeAge(posted) : null, file.extension?.replace(/^\./, "").toUpperCase(),
      file.known_bytes === null ? null : formatBytes(file.known_bytes)] :
      [posted !== null ? relativeAge(posted) : null, `${set!.eligible_count.toLocaleString()} files`,
        set!.matching_count < set!.eligible_count ? `${set!.matching_count.toLocaleString()} matching` : null];
    return <article key={id} {...attrs} ref={cardRef} className="result-card" data-kind={set ? "set" : file!.content_type}>
      <div className="card-media">
        {cover ?? (file && <Thumb file={file} client={client} showIcons={props.showFileTypeIcons} width={tileWidth} />)}
        <label className="card-check" title="Select">{check}</label>
        {actions}
      </div>
      <div className="card-body">
        <div className="card-title-row">{icon}<strong>{title}</strong>{singleton}
          {file ? <CompletenessBadge file={file} /> : set!.matching_count < set!.eligible_count &&
            <span className="badge badge-info">{set!.matching_count} of {set!.eligible_count} match</span>}</div>
        <div className="card-meta">
          <span>Sender: <b>{sender ?? (set && sample === null ? "…" : "Unknown")}</b></span>
          {(scopeGroup || set?.set_tag) && <span>{scopeGroup ? "Group" : "Tag"}: <b>{scopeGroup ?? set?.set_tag}</b></span>}
        </div>
        {evidenceBadges && <div className="card-evidence">{evidenceBadges}</div>}
        <div className="card-facts">{facts.filter(Boolean).map((fact, i) => <span key={i}>{fact}</span>)}</div>
        {file && file.availability !== "available" && <span className="status-banner">Availability: {file.availability.replaceAll("_", " ")}</span>}
      </div>
    </article>;
  }
  const hasConstraints = !!(query.phrase || query.branch || query.ast.member_selector || query.ast.hide_known_incomplete ||
    query.ast.set_gate || query.ast.scope.scope !== "followed_groups" || !query.ast.include_singletons_in_sets);
  const onboarding = props.providerCount === 0 && !hasConstraints;
  const noun = query.ast.projection === "sets" ? ["set", "sets"] : ["file", "files"];
  return <div className="browse-results" aria-busy={page.loading} ref={list}>
    {error && <p role="alert">{error}</p>}
    {exported && <div className="panel export-panel">
      <NzbExportResult result={exported.result} busy={busy} onDismiss={() => setExported(null)}
        onAllow={() => run(() => exportNzb(exported.ids, true))} />
    </div>}
    {presentation === "threaded" ? <ThreadedBrowseView {...props} busy={busy} selected={selected} onToggle={toggle}
      snapshot={publicationKey(result?.meta)} /> : page.loading && !page.refreshing ? <div className="results-skeleton" role="status"><span className="visually-hidden">Loading catalog.</span>
      {Array.from({ length: 8 }, (_, i) => <span key={i} aria-hidden="true" />)}</div> : page.error ? <div className="browse-state">
      <img src="/branding/illustrations/08-connection-problem.webp" alt="" width="720" height="540" />
      <p role="alert">{page.error}</p><button type="button" className="primary-btn" onClick={page.retry}>Retry</button></div> :
      result && !items.length ? <div className="browse-state">
        <img src={`/branding/illustrations/${hasConstraints ? "07-no-results" : onboarding ? "01-onboarding-welcome" : "06-empty-state"}.webp`}
          alt="" width="720" height="540" />
        <h2>{hasConstraints ? "No matching results" : onboarding ? "Connect your first provider" : "No catalog results"}</h2>
        <p>{hasConstraints ? "Try a different search or remove a filter." : onboarding
          ? "Add a Usenet provider, then follow a group to start indexing." : "Follow a group and crawl it, or import an NZB."}</p>
        <div className="row-inline">
        {query.ast.scope.scope === "group" && <button onClick={props.onFollowGroup}>Crawl Now in Groups</button>}
        {onboarding && <button className="primary-btn" onClick={props.onProviders}>Add Provider</button>}
        {hasConstraints ? <button type="button" className="primary-btn" onClick={() => props.onQueryChange(clearBrowseFilters(query))}>Clear Filters</button> : <>
          {!onboarding && <button type="button" className="primary-btn" onClick={props.onFollowGroup}>Follow Group</button>}<button type="button" onClick={props.onImportNzb}>Import NZB</button>
        </>}</div></div> :
      result && <><p className="result-count"><strong>{countLabel(result)} {result.total_distinct === 1 ? noun[0] : noun[1]}</strong>
        <span>(showing {items.length.toLocaleString()})</span>{result.pending && <span role="status">Counting…</span>}<span className="muted">Revision {result.meta.catalog_revision}</span></p>
      {presentation === "details" ? <div className="table-scroll panel" role="region" aria-label="Browse comparison" tabIndex={0}>
        <table className="data-table" aria-label="Browse results" aria-rowcount={items.length + headings.size + 1}><thead><tr>{["Select", "Name", "Sender / tag", "Status", "Actions"].map(h =>
          <th key={h} scope="col">{h}</th>)}</tr></thead><LongList kind="details" tableColumns={5} {...{items, headings}} itemKey={rowKey} render={renderRow} pinned={pinned} /></table></div> :
        <LongList kind={[presentation, query.ast.projection].join("/")} {...{items, headings}} itemKey={rowKey} render={renderRow} pinned={pinned}
          className={"items-" + presentation} style={{ "--thumbnail-size": props.size + "px" } as CSSProperties} />}
      </>}
    {presentation !== "threaded" && result && page.more !== undefined && <div className="pagination" role="group" aria-label="More results">
      <span role="status">{page.moreError ?? `${items.length.toLocaleString()} of ${countLabel(result)} results`}{page.loadingMore && " · Loading more…"}</span>
      {page.more && <LoadMore auto={!page.moreError} onLoad={page.more}>{page.moreError ? "Load Again" : "Load More"}</LoadMore>}</div>}
    {presentation !== "threaded" && result && page.more === undefined && <nav className="pagination" aria-label="Pages">
      <button type="button" disabled={page.loading || !!page.error || !page.previous} onClick={() => page.previous?.()}><ChevronLeftIcon size={16} />Previous Page</button>
      <span>Page {page.pageNumber ?? 1} · {items.length.toLocaleString()} of {countLabel(result)} results</span>
      <button type="button" disabled={page.loading || !!page.error || !page.next} onClick={() => page.next?.()}>Next Page<ChevronRightIcon size={16} /></button></nav>}
    {(totalSelected > 0 || manifest) && <section aria-label="Bulk selection" className="bulk-bar">
      <strong className="bulk-count">{totalSelected} selected</strong>
      <label>Action <select value={kind} disabled={busy} onChange={e => setKind(e.target.value as ActionKind)}>
        {Object.entries(kinds).map(([k, label]) => <option key={k} value={k}>{label}</option>)}</select></label>
      <button type="button" className="primary-btn" disabled={busy || !totalSelected || flatPagePending} onClick={() => run(freeze)}>Freeze Selection Manifest</button>
      {selectionProjection === "sets" && !singletons.length && selected.length >= 2 && <ConfirmButton label="Merge Selected Sets" confirmLabel="Merge Sets"
        target={JSON.stringify(selected)} disabled={busy || page.loading || !!page.error}
        description={`Merge source sets ${selected.slice(1).join(", ")} into target set ${selected[0]}? Source set identities will be lost.`}
        onConfirm={() => run(async () => {
          const r = await client.mergeSets(selected[0], selected.slice(1));
          if (!mounted.current) return;
          props.onMerged(r.target_set_id, r.meta); setSelected([r.target_set_id]); props.onInspectSet(r.target_set_id); props.onRefresh();
        })} />}
      {selectionProjection === "files" && selected.length > 0 && <button type="button" disabled={busy || flatPagePending} onClick={() => run(() => exportNzb(selected))}>Export Selected NZB</button>}
      {selectionProjection === "files" && selected.length > 0 && typeof client.previewPreset === "function" && <button type="button" disabled={busy || flatPagePending}
        onClick={() => setPresetFiles(selected)}>Download with Preset…</button>}
      {selectionProjection === "files" && selected.length > 0 && typeof client.exportFilesCsv === "function" && <button type="button" disabled={busy || flatPagePending}
        onClick={() => run(async () => {
          const link = document.createElement("a");
          link.href = "data:text/csv;charset=utf-8," + encodeURIComponent(await client.exportFilesCsv(selected));
          link.download = "bindiggity-files.csv"; link.click();
          props.onStatus(`Exported details of ${selected.length} files.`);
        })}>Export Details (CSV)</button>}
      {manifest && <div className="manifest-receipt"><span>Manifest {manifest.manifest_id} · {manifest.count} files · {manifest.kind} · Digest {manifest.digest_hex}
        {" "}· Revision {manifest.meta.catalog_revision} · Policy {manifest.meta.policy_generation} · Version {manifest.meta.semantic_version}</span>
        {manifest.known_bytes !== undefined && <span>Known size {formatBytes(manifest.known_bytes)}</span>}
        {manifest.unknown_size_count !== undefined && <span>Unknown size {manifest.unknown_size_count.toLocaleString()}</span>}
        {manifest.excluded_blocked_count !== undefined && <span>Excluded blocked {manifest.excluded_blocked_count.toLocaleString()}</span>}
        {manifest.excluded_hidden_count !== undefined && <span>Excluded hidden {manifest.excluded_hidden_count.toLocaleString()}</span>}
        {manifest.exportIds && <button disabled={busy} onClick={() => run(() => exportNzb(manifest.exportIds!))}>Export NZB</button>}
        {manifest.kind === "delete_local_copy" && <ConfirmButton label="Execute Local Copy Deletion" target={manifest.manifest_id}
          description={`Delete local copies for manifest ${manifest.manifest_id}?`} onConfirm={async () => {
            const outcome = await client.executeSelectionManifest(manifest.manifest_id, { confirmed: true });
            props.onStatus(`Deleted ${outcome.changed} local copies.` + (outcome.failed_local_paths?.length ?
              ` ${outcome.failed_local_paths.length} paths could not be deleted.` : ""));
            props.onManifest(null); props.onRefresh();
          }} />}
        <button type="button" className="primary-btn" disabled={busy || !["download_matching", "download_entire_set"].includes(manifest.kind)} onClick={() => run(async () => {
          const r = await client.enqueueManifestDownload(manifest.manifest_id); props.onStatus(downloadStatus(r, `Queued ${r.jobs.length} download jobs.`)); if (r.jobs.length || !r.already_downloaded?.length) props.onRefresh();
        })}>Queue Manifest Downloads</button></div>}
      {totalSelected > 0 && <button type="button" className="icon-button" aria-label="Clear selection" title="Clear selection (Esc)"
        disabled={busy} onClick={clearSelection}><CloseIcon size={16} /></button>}
    </section>}
    {notice && <UndoToast {...notice} onDismiss={() => setNotice(null)} />}
    {presetFiles && <PresetDownloadDialog client={client} fileIds={presetFiles} onClose={() => setPresetFiles(null)}
      onManage={props.onManagePresets} onQueued={jobs => { props.onStatus(`Queued ${jobs.length} download jobs.`); props.onRefresh(); }} />}
  </div>;
}

function SetCard({ set, index, render, client, showIcons, width }: {
  set: SetRowDto; index: number; client: ApiClient; showIcons: boolean; width: number;
  render: (item: Row, index: number, sample?: FileRowDto[] | null, cover?: ReactNode, ref?: React.Ref<HTMLElement>) => ReactNode;
}) {
  const ref = useRef<HTMLElement>(null);
  const sample = useSetSample(client, set, ref);
  return <>{render(set, index, sample, <SetMosaic set={set} sample={sample} client={client} showIcons={showIcons} width={width} />, ref)}</>;
}
