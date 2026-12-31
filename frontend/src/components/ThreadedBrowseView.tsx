import { useEffect, useId, useLayoutEffect, useMemo, useReducer, useRef, useState, type CSSProperties, type KeyboardEvent } from "react";
import { ApiError, errorText, type ApiClient } from "../api";
import { DEFAULT_THREAD_LEVELS, THREAD_GROUP_KEYS, type CombinedGroupDto, type DecimalId, type FileRowDto, type MemberExpr,
  type ThreadGroupKey, type ThreadLevelSpec, type ThreadNodesRequest, type ThreadNodesResponse,
  type ThreadPathSegment, type ThreadSortBy } from "../contracts";
import type { BrowseQuery } from "./BrowseQueryControls";
import { bucketLabel, CategoryActions, groupedFilter, VALUES } from "./CategoryFacetsPanel";
import { ArchiveToggle, FileProblems, FileTypeIcon, fileName, PhotoThumbnail, relativeAge } from "./FileDetails";
import { MEDIA_GROUP_LABELS } from "./mediaFields";
import { openEntries, type Part } from "./openedPart";
import { useSingleCharacterShortcuts } from "./ShortcutsDialog";
import { GroupSort } from "./GroupSort";
import { LongList, useViewportCheck } from "./LongList";
import { useStored } from "./stored";
import { useLiveRefresh } from "./liveRefresh";
import { UNLIMITED } from "./pageSize";
import { editableTarget, ignoreKey } from "./interaction";
import { openMenu, openMenuBelow } from "./contextMenu";
import { rowEntries } from "./rowEntries";
import { joinMarks, knownMark, MarkBox, markOf, partlyLoaded, restOf, type KnownGroups, type Mark, type Rest } from "./groupSelection";
import { groupCopies, patternFact, useItemMenus } from "./itemMenus";
import { fileSize, useFileStatuses } from "./FileEvidence";
import { askAgain } from "../turns";
import { filesInGroup, formatDay, plural, senderName, totalSize } from "./format";
import { CheckCircleIcon, ChevronDownIcon, ChevronRightIcon, ChevronUpIcon, CloseIcon, DownloadIcon, FilterIcon, InfoIcon, LayersIcon, MoreIcon, PreviewIcon } from "./Icons";
import { QuickPreviewDialog } from "./QuickPreviewDialog";
import { SearchInstead } from "./SearchInstead";
import { useBriefly } from "./Skeleton";
import { isHeld, ListJobNote, useJobsOnPage, useListJobs, useMainJob } from "./listJobs";
import { groupingText, readingText, useJobSince, useSince, Working, WorkingBar } from "./Working";
import { threadDownload, type ThreadOrigin, appendNodes, branchId, openPages, pathKey, segment, treeRows, updateNodes, type BranchRow, type FileRow as Leaf, type TreePages, type TreeRow as BaseRow } from "./threadRows";
import { useUndoNotice, type UndoNotice } from "./UndoToast";
import { off } from "./tip";

const labels: Record<ThreadGroupKey, string> = { group_name: "Group", content_type: "File type", extension: "Extension",
  sender: "Sender", release_set: "Set", subject_pattern: "Subject up to number", subject_start: "Subject, first two words", file_pattern: "File pattern", set_number: "Set number", date_day: "Date", date_month: "Month",
  age_bucket: "Age", size_bucket: "Size", completeness: "Completeness", availability: "Availability", set_tag: "Set tag",
  ...MEDIA_GROUP_LABELS };
const sorts: Record<ThreadSortBy, { label: string; asc: string; desc: string }> = {
  count: { label: "Number of files", asc: "Fewest", desc: "Most" }, label: { label: "Name", asc: "A–Z", desc: "Z–A" },
  latest_date: { label: "Date", asc: "Oldest", desc: "Newest" }, total_bytes: { label: "Total size", asc: "Smallest", desc: "Largest" },
};
const presets: [string, ThreadGroupKey[]][] = [
  ["Group › Sender › Set › Extension", DEFAULT_THREAD_LEVELS.map(l => l.key)],
  ["File type › Extension › Sender", ["content_type", "extension", "sender"]],
  ["First two words › Subject", ["subject_start", "subject_pattern"]],
  ["Subject up to number › Set number", ["subject_pattern", "set_number"]],
  ["File pattern › Set number", ["file_pattern", "set_number"]],
  ["Date › Group › Subject", ["date_day", "group_name", "subject_pattern"]],
];
/** The branch predicate knows the senders even before the alias list arrives. */
function branchSenders({ key, value, predicate }: BranchRow["node"], alias?: CombinedGroupDto) {
  if (key !== "sender") return undefined;
  const parts = predicate?.node === "or" ? predicate.value : [predicate];
  const senders = parts.flatMap(part => part?.node === "leaf" && part.value.op === "eq" && part.value.field === "sender" ? [part.value.value] : []);
  return senders.length ? senders : alias?.members ?? (value ? [value] : undefined);
}

function levelFor(key: ThreadGroupKey): ThreadLevelSpec {
  return DEFAULT_THREAD_LEVELS.find(level => level.key === key) ?? { key, sort_by: "count", direction: "desc" };
}

function Pipeline({ levels, change }: { levels: ThreadLevelSpec[]; change: (levels: ThreadLevelSpec[]) => void }) {
  const id = useId();
  const dragged = useRef<number | null>(null);
  const list = useRef<HTMLOListElement>(null);
  const nextFocus = useRef<number | null>(null);
  useLayoutEffect(() => {
    if (nextFocus.current === null) return;
    (list.current?.children[nextFocus.current] as HTMLElement | undefined)?.focus();
    nextFocus.current = null;
  }, [levels]);
  function move(from: number, to: number) {
    if (from < 0 || to < 0 || to >= levels.length || from === to) return;
    const next = [...levels];
    next.splice(to, 0, next.splice(from, 1)[0]);
    nextFocus.current = to;
    change(next);
  }
  function update(index: number, patch: Partial<ThreadLevelSpec>) {
    change(levels.map((level, i) => i === index ? { ...level, ...patch } : level));
  }
  return <><button type="button" className="pill pill-menu" popoverTarget={id} aria-label="Thread levels"><LayersIcon size={16} />
      <span className="pill-label">Levels</span><span className="pill-text">{levels.map(level => labels[level.key]).join(" › ")}</span><ChevronDownIcon size={16} /></button>
    <div id={id} popover="auto" className="panel browse-popover level-editor" aria-label="Thread levels">
    <ol aria-label="Thread levels" ref={list}>{levels.map((level, index) => {
      const name = labels[level.key];
      const occurrence = levels.slice(0, index).filter(l => l.key === level.key).length;
      return <li key={level.key + occurrence} tabIndex={0} draggable aria-label={name + " level"} aria-keyshortcuts="Alt+ArrowUp Alt+ArrowDown"
        onDragStart={e => { dragged.current = index; e.dataTransfer.effectAllowed = "move"; e.dataTransfer.setData("text/plain", level.key); }}
        onDragOver={e => { if (dragged.current !== null) e.preventDefault(); }} onDragEnd={() => { dragged.current = null; }}
        onDrop={e => { e.preventDefault(); if (dragged.current !== null) move(dragged.current, index); dragged.current = null; }}
        onKeyDown={e => {
          if (e.target !== e.currentTarget || !e.altKey || e.ctrlKey || !["ArrowUp", "ArrowDown"].includes(e.key)) return;
          e.preventDefault(); move(index, index + (e.key === "ArrowUp" ? -1 : 1));
        }}>
        <strong>{name}</strong>
        <select aria-label={"Sort " + name} value={level.sort_by} onChange={e => update(index, { sort_by: e.target.value as ThreadSortBy })}>
          {Object.entries(sorts).map(([value, words]) => <option key={value} value={value}>{words.label}</option>)}</select>
        <select aria-label={name + " sort direction"} value={level.direction} onChange={e => update(index, { direction: e.target.value as ThreadLevelSpec["direction"] })}>
          <option value="asc">{sorts[level.sort_by].asc}</option><option value="desc">{sorts[level.sort_by].desc}</option></select>
        <span className="sort-actions">
          <button type="button" className="icon-button" aria-label={"Move " + name + " up"} disabled={!index} {...off(!index && "Already at the top")} onClick={() => move(index, index - 1)}><ChevronUpIcon size={16} /></button>
          <button type="button" className="icon-button" aria-label={"Move " + name + " down"} disabled={index === levels.length - 1} {...off(index === levels.length - 1 && "Already at the bottom")} onClick={() => move(index, index + 1)}><ChevronDownIcon size={16} /></button>
          <button type="button" className="icon-button" aria-label={"Remove " + name} disabled={levels.length === 1} {...off(levels.length === 1 && "At least one level is needed")} onClick={() => change(levels.filter((_, i) => i !== index))}><CloseIcon size={16} /></button>
        </span>
      </li>;
    })}</ol>
    <div className="level-editor-foot"><select aria-label="Add level" value="" disabled={levels.length >= 6} {...off(levels.length >= 6 && "At most 6 levels")} onChange={e => change([...levels, levelFor(e.target.value as ThreadGroupKey)])}>
      <option value="" disabled>Add a level…</option>{THREAD_GROUP_KEYS.map(key =>
        <option key={key} value={key} disabled={levels.some(l => l.key === key)}>{labels[key]}</option>)}</select>
    <select aria-label="Thread preset" value="" onChange={e => change(presets[Number(e.target.value)][1].map(levelFor))}>
      <option value="" disabled>Use a preset…</option>{presets.map(([label], i) => <option key={label} value={i}>{label}</option>)}</select></div>
    </div></>;
}

interface ThreadProps {
  client: ApiClient; query: BrowseQuery; onQueryChange?: (query: BrowseQuery) => void; threadLevels?: ThreadLevelSpec[]; onThreadLevelsChange?: (levels: ThreadLevelSpec[]) => void;
  onDownloadBranch?: (path: ThreadPathSegment[], count: number, origin: ThreadOrigin) => void;
  onLeafOrigin?: (id: DecimalId, origin: ThreadOrigin) => void;
  selected: ReadonlySet<DecimalId>; onToggle: (id: DecimalId) => void;
  /** The files of branches that were selected or cleared as a whole, by path. */
  known: KnownGroups;
  /** `shown` holds the files of the branch when all of them are loaded. */
  onSelectBranch: (path: ThreadPathSegment[], file_count: number, shown: DecimalId[] | null, on: boolean, origin: ThreadOrigin) => void;
  onPreview: (file: FileRowDto, sequence: FileRowDto[]) => void;
  onInspect: (file: FileRowDto) => void; onInspectSet: (id: DecimalId) => void; onActiveItem?: (file: FileRowDto) => void;
  onUndoNotice?: (notice: UndoNotice) => void; onRefresh: () => void; onStatus?: (message: string) => void;
  /** Branches whose files are being read for the selection, by path, and whether they will be selected. */
  selecting?: ReadonlyMap<string, boolean>;
  /** Changes with the rules that hide and block files. */
  snapshot?: string;
  busy?: boolean; catalogTick?: number; showFileTypeIcons?: boolean;
  allTypes?: boolean; onAllTypesChange?: (allTypes: boolean) => void;
  /** The branch that the tree begins with. */
  start?: { path?: ThreadPathSegment[] };
  /** Opt-in collapsing of multi-volume archive parts inside leaf listings. */
  collapseArchives?: boolean;
}

export function ThreadedBrowseView(props: ThreadProps) {
  const [thumbnails, setThumbnails] = useStored("bindiggity.threadedThumbnails", value => value !== "false");
  const [localLevels, setLevels] = useState(props.threadLevels ?? DEFAULT_THREAD_LEVELS);
  useEffect(() => { if (props.threadLevels) setLevels(props.threadLevels); }, [props.threadLevels]);
  const [localAllTypes, setLocalAllTypes] = useState(false);
  const allTypes = props.allTypes ?? localAllTypes;
  const undo = useUndoNotice();
  const levels = props.onThreadLevelsChange ? props.threadLevels ?? localLevels : localLevels;
  const { query } = props;
  const request = { ...groupedFilter(query, allTypes ? null : query.ast.content_type), levels,
    leaf_sort_keys: query.ast.sort_keys, page_size: query.ast.page_size,
    ...(props.collapseArchives ? { collapse_archives: true } : {}) };
  return <section className="threaded-browser panel" aria-label="Threaded browse">
    <div className="panel-toolbar"><Pipeline levels={levels} change={next => { setLevels(next); props.onThreadLevelsChange?.(next); }} />
    <GroupSort levels={levels} labels={labels} onChange={next => { setLevels(next); props.onThreadLevelsChange?.(next); }} />
    <label className="check-label"><input type="checkbox" checked={thumbnails} onChange={e => setThumbnails(e.target.checked)} /> Thumbnails</label>
    <label className="check-label"><input type="checkbox" checked={allTypes} onChange={e => {
      setLocalAllTypes(e.target.checked); props.onAllTypesChange?.(e.target.checked);
    }} /> Include all file types</label></div>
    <ThreadTree thumbnails={thumbnails} key={JSON.stringify(request)} {...props} request={request} onUndoNotice={props.onUndoNotice ?? undo.onUndoNotice} />
    {undo.toast}
  </section>;
}

/** The most rows of a branch that are kept up to date. Those after them stay as they were read. */
const LIVE_ROWS = 2000;
/** The most rows that the server gives at once. */
const MOST_ROWS = 5000;
interface Tree { pages: TreePages; expanded: Set<string>; stamp?: string }
/** Trees that are kept after the reader left them, such as the one from before a filter. */
const KEPT_TREES = 12;
/** The trees of each client by their requests, the latest one last, and what the latest one was grouped by. */
const keptTrees = new WeakMap<ApiClient, { trees: Map<string, Tree>; latest?: { shape: string; scope: string; tree: Tree } }>();
function treesOf(client: ApiClient) {
  let kept = keptTrees.get(client);
  if (!kept) keptTrees.set(client, kept = { trees: new Map() });
  return kept;
}
/** What stays open when only a filter changes. */
const shapeOf = (request: Omit<ThreadNodesRequest, "path">) => JSON.stringify([request.content_type, request.levels.map(level => level.key)]);
const rowsOf = (data: ThreadNodesResponse) => data.branches.length + data.files.length;
const memberIdsOf = (file: FileRowDto) => file.collapsed_archive?.member_file_ids ?? [file.file_id];
const fileIds = (data: ThreadNodesResponse) => data.files.flatMap(memberIdsOf);
const rulesStamp = ({ meta }: ThreadNodesResponse) =>
  JSON.stringify([meta.policy_generation, (meta as { alias_generation?: number }).alias_generation]);
// A volume has its own keyboard position and preview sequence, but keeps the branch's download origin.
type FileRow = Omit<Leaf, "file"> & { file: FileRowDto; archiveParent?: Leaf };
type TreeRow = Exclude<BaseRow, Leaf> | FileRow;
const sequenceOf = (row: FileRow) => row.archiveParent?.file.collapsed_archive?.members ?? row.data.files;
const canFocus = (row: TreeRow | undefined): row is BranchRow | FileRow => row?.kind === "branch" || row?.kind === "file";

function ThreadTree(props: ThreadProps & { thumbnails: boolean; request: Omit<ThreadNodesRequest, "path">; onUndoNotice: (notice: UndoNotice) => void }) {
  const { client, request } = props;
  const identity = JSON.stringify(request), shape = shapeOf(request), scope = JSON.stringify(request.scope);
  const endless = request.page_size === UNLIMITED;
  const [start] = useState(() => {
    const { trees, latest } = treesOf(client);
    const before = latest?.shape === shape ? latest : undefined;
    // The rows of one newsgroup must not stand in for those of another.
    return { known: trees.get(identity), before: before?.tree, rows: before?.scope === scope ? before.tree.pages : undefined };
  });
  const [ownPages, setPages] = useState<TreePages>(start.known?.pages ?? {});
  /** The same pages, up to date as soon as an answer has come in. */
  const store = useRef(ownPages);
  function put(change: (pages: TreePages) => TreePages) { store.current = change(store.current); setPages(store.current); }
  // The tree from before stays on screen for a moment, because most answers come in that time.
  const top = ownPages["[]"];
  const outgoing = useBriefly(!top?.data && !top?.error && !!start.rows?.["[]"]?.data);
  const pages = outgoing ? start.rows! : ownPages;
  const unsized = useMemo(() => Object.values(pages).flatMap(page => page.data?.files.filter(file => file.known_bytes === null).map(file => file.file_id) ?? []), [pages]);
  const statuses = useFileStatuses(client, unsized);
  const [expanded, setExpanded] = useState<Set<string>>(() => new Set([...start.known?.expanded ?? start.before?.expanded ?? [],
    ...(props.start?.path ?? []).map((_, at, path) => pathKey(path.slice(0, at + 1)))]));
  const [focused, setFocused] = useState<string>();
  const singleChar = useSingleCharacterShortcuts();
  const menus = useItemMenus();
  const root = useRef<HTMLDivElement>(null);
  const snapshot = useRef<string | undefined>(start.known?.stamp);
  const generation = useRef(0);
  const inFlight = useRef(new Set<string>());
  const loadToken = useRef(new Map<string, number>());
  /** Everything is being read again, so the places to read on from are out of date. */
  const renewing = useRef(false);
  const [, redraw] = useReducer((n: number) => n + 1, 0);
  /** How often in a row the server refused to read on. */
  const refused = useRef(0);
  const reading = useRef<AbortSignal>(undefined);
  const opened = useRef(expanded);
  opened.current = expanded;
  /** The list has a new order, which it takes on when the reader is back at the top. */
  const reordered = useRef(false);
  useEffect(() => {
    if (!top?.data) return;
    const { trees } = treesOf(client);
    // What is still being read is read again when this tree comes back.
    const settled = Object.fromEntries(Object.entries(ownPages).flatMap(([key, { data }]) => data ? [[key, { data }]] : []));
    const tree = { pages: settled, expanded, stamp: snapshot.current };
    trees.delete(identity);
    trees.set(identity, tree);
    for (const key of trees.keys()) if (trees.size > KEPT_TREES) trees.delete(key);
    treesOf(client).latest = { shape, scope, tree };
  }, [client, identity, shape, scope, ownPages, expanded]);

  /** The jobs of the levels that are being made, by path. Those that are complete have none any more. */
  const [jobs, setJobs] = useState<Record<string, DecimalId | undefined>>({});
  const [previewRow, setPreviewRow] = useState<BranchRow | null>(null);
  const mounted = useRef(true);
  /** The levels that were not complete when the tree was left. The next request opens them again. */
  const reopened = useRef(new Set(Object.entries(start.known?.pages ?? {}).flatMap(([key, { data }]) => data?.pending ? [key] : [])));
  /** Every branch expansion registers as a job so progress and cancellation live in Jobs. */
  function isLong(_path: ThreadPathSegment[]) {
    return true;
  }
  const read = (path: ThreadPathSegment[], cursor: string | null, page_size = request.page_size, opens = false) =>
    client.queryThreadNodes({ ...request, page_size, path, cursor, ...(isLong(path) && { opens }) }, reading.current);
  function noteJob(key: string, next: ThreadNodesResponse) {
    const job = next.pending ? next.job_id : undefined;
    if (mounted.current) setJobs(jobs => jobs[key] === job ? jobs : { ...jobs, [key]: job });
  }
  /** Hide and block rules can take away anything that is shown. */
  const rulesChanged = (next: ThreadNodesResponse) => !!snapshot.current && snapshot.current !== rulesStamp(next);

  async function load(path: ThreadPathSegment[], cursor: string | null = null) {
    const key = pathKey(path), active = generation.current;
    if (inFlight.current.has(key)) return;
    const myToken = (loadToken.current.get(key) ?? 0) + 1;
    loadToken.current.set(key, myToken);
    const current = () => active === generation.current && loadToken.current.get(key) === myToken;
    inFlight.current.add(key);
    put(pages => ({ ...pages, [key]: { data: pages[key]?.data, loading: true } }));
    try {
      let next = await read(path, cursor, undefined, !cursor || path.length === request.levels.length);
      if (!current()) return;
      noteJob(key, next);
      // A queued level has no rows yet. Poll its original cursor, keeping the same job.
      for (let turn = 0; next.pending && !rowsOf(next) && !next.next_cursor; turn++) {
        await askAgain(turn);
        if (!current()) return;
        if (jobStore.find(next.job_id)?.state === "cancelled") {
          put(pages => ({ ...pages, [key]: { data: pages[key]?.data, error: next.kind === "files" ? "File load cancelled." : "Branch load cancelled." } }));
          return;
        }
        if (next.kind === "files" && !next.job_id && turn >= 5) throw new Error("File list is still unavailable. Please retry.");
        next = await read(path, cursor);
        if (!current()) return;
        noteJob(key, next);
      }
      if (cursor && next.next_cursor === cursor) throw new Error("File list did not advance. Please retry.");
      if (rulesChanged(next)) { void renew(); return; }
      snapshot.current = rulesStamp(next);
      if (cursor) refused.current = 0;
      put(pages => {
        const shown = pages[key]?.data;
        if (cursor && shown?.next_cursor !== cursor) return { ...pages, [key]: { data: shown } }; // Another part ends the list now.
        return { ...pages, [key]: { data: cursor && shown ? appendNodes(shown, next) : next } };
      });
      if (next.sizes_pending || next.pending || next.total_is_exact === false) refresh();
      // Branches that were open before a filter changed are open again.
      for (const node of next.branches) {
        const inside = branchId(path, node);
        if (opened.current.has(inside) && !store.current[inside]?.data) void load([...path, segment(node)]);
      }
    } catch (err) {
      if (!current()) return;
      if (err instanceof ApiError && err.status === 409 && (cursor || !renewing.current)) {
        put(pages => ({ ...pages, [key]: { data: pages[key]?.data } }));
        if (cursor) void catchUp();
        else void renew();
        return;
      }
      put(pages => ({ ...pages, [key]: { data: pages[key]?.data, error: errorText(err, "Could not load thread.") } }));
    } finally { if (current()) inFlight.current.delete(key); }
  }

  function atTop() {
    const main = root.current?.closest("main");
    if (!root.current || !main) return true;
    return root.current.getBoundingClientRect().top >= main.getBoundingClientRect().top + (parseFloat(getComputedStyle(main).scrollPaddingTop) || 0) - 1;
  }
  /** What was read inside closed branches is not read again with the rest, so it goes. Opening one reads it anew. */
  function dropClosed() {
    const open = openPages(store.current, opened.current);
    const kept = Object.entries(store.current).filter(([key]) => open.has(key) || inFlight.current.has(key));
    if (kept.length < Object.keys(store.current).length) put(() => Object.fromEntries(kept));
  }
  /**
   * Reads a branch and what is open inside it again, in place. With `all` the answer replaces what is shown. Otherwise the
   * rows stay where they are unless the reader is at the top. False when a newer reading has taken over.
   */
  async function readAgain(path: ThreadPathSegment[], all: boolean, found: { settled: boolean; soon: boolean }, most = all ? MOST_ROWS : LIVE_ROWS): Promise<boolean> {
    const key = pathKey(path), active = generation.current, before = store.current[key]?.data;
    if (!before) {
      if (all) await load(path);
      return active === generation.current;
    }
    const first = !all && endless && atTop();
    // While the branches are still being counted, asking for more than there are makes the server look at more files.
    const wanted = rowsOf(before) + (before.pending && !before.next_cursor ? request.page_size ?? 0 : 0);
    const opens = reopened.current.delete(key);
    const token = loadToken.current.get(key);
    let next: ThreadNodesResponse;
    try {
      next = await read(path, null, first ? request.page_size : Math.min(most, Math.max(request.page_size ?? 0, wanted)), opens);
    } catch (err) {
      if (token !== loadToken.current.get(key)) return true;
      throw err;
    }
    if (active !== generation.current) return false;
    if (token !== loadToken.current.get(key)) return true;
    noteJob(key, next);
    if (rulesChanged(next)) { void renew(); return false; }
    snapshot.current = rulesStamp(next);
    const growing = !!next.pending && next.kind === "branches";
    if (next.pending || next.total_is_exact === false || next.sizes_pending) found.settled = false;
    found.soon ||= growing;
    // Branches of the newest files must not take the place of complete ones.
    if (all || !next.pending || (growing && next.branches.length && before.pending)) put(pages => {
      const shown = pages[key]?.data, busy = inFlight.current.has(key);
      if (all || !shown || (atTop() && !busy)) return { ...pages, [key]: { data: next } };
      const { data, moved } = updateNodes(shown, next, busy);
      reordered.current ||= moved;
      // The old place to read on from is refused, so what comes from an earlier one is read and dropped.
      if (most === MOST_ROWS) data.next_cursor = next.next_cursor;
      return { ...pages, [key]: { ...pages[key], data } };
    });
    dropClosed();
    for (const node of store.current[key]?.data?.branches ?? []) {
      if (active !== generation.current) return false;
      if (token !== loadToken.current.get(key)) return true;
      const inside = branchId(path, node);
      if (opened.current.has(inside)) { if (!await readAgain([...path, segment(node)], all, found, most)) return false; }
      else if (store.current[inside]) dropClosed(); // It was closed a moment ago.
    }
    return true;
  }
  /** After a change of rules nothing may stay as it was read, but the rows do not blink. */
  async function renew() {
    const active = ++generation.current;
    treesOf(client).trees.clear();
    inFlight.current.clear();
    snapshot.current = undefined;
    renewing.current = true;
    const found = { settled: true, soon: false };
    try { await readAgain([], true, found); }
    catch (err) {
      if (active !== generation.current) return;
      renewing.current = false;
      put(pages => ({ ...pages, "[]": { data: pages["[]"]?.data, error: errorText(err, "Could not load thread.") } }));
      return;
    }
    if (active !== generation.current) return;
    renewing.current = false;
    redraw(); // What is near the screen may be read now.
    if (!found.settled) refresh();
  }
  /** The list has changed so much that the server cannot go on from the old place. The rows stay, and get a new one. */
  async function catchUp() {
    if (renewing.current) return;
    renewing.current = true;
    const active = generation.current;
    await askAgain(refused.current++);
    if (active !== generation.current) return;
    const done = await readAgain([], false, { settled: true, soon: false }, MOST_ROWS).catch(() => true);
    if (!done || active !== generation.current) return;
    renewing.current = false;
    redraw();
  }
  useEffect(() => {
    const stop = new AbortController();
    reading.current = stop.signal;
    mounted.current = true;
    if (start.known) {
      refresh();
      for (const id of openPages(start.known.pages, opened.current)) {
        if (!start.known.pages[id]) void load(JSON.parse(id) as ThreadPathSegment[]);
      }
    } else void load([]);
    return () => {
      // Only abort the browser fetch on unmount; pinned server branch jobs keep running
      // until the branch is explicitly collapsed or cancelled on the Jobs page.
      stop.abort();
      mounted.current = false;
      generation.current++;
      inFlight.current.clear();
    };
    // The parent keys the tree by the complete request.
  }, [client]);

  const { request: refresh, now: refreshNow } = useLiveRefresh(async () => {
    if (!store.current["[]"]?.data) return !inFlight.current.has("[]");
    if (renewing.current) return false;
    const found = { settled: true, soon: false };
    reordered.current = false;
    if (!await readAgain([], false, found)) return true;
    return found.soon ? "soon" : found.settled;
  }, true);
  useViewportCheck(moved => { if (moved && reordered.current && atTop()) { reordered.current = false; refreshNow(); } });
  const seen = useRef({ tick: props.catalogTick, rules: props.snapshot });
  useEffect(() => {
    const { tick, rules } = seen.current;
    seen.current = { tick: props.catalogTick, rules: props.snapshot ?? rules };
    if (tick !== props.catalogTick || (rules && props.snapshot && rules !== props.snapshot)) refresh();
  }, [props.catalogTick, props.snapshot, refresh]);
  /** After a change by the user, a tree from before it could show what is gone. */
  function changed() { void renew(); props.onRefresh(); }

  const treeId = useId();
  const [expandedArchives, setExpandedArchives] = useState<Set<string>>(() => new Set());
  function toggleArchive(id: string) {
    setExpandedArchives(prev => { const next = new Set(prev); if (!next.delete(id)) next.add(id); return next; });
  }
  const rows = useMemo(() => {
    const base = treeRows(pages, expanded, endless);
    if (!expandedArchives.size) return base;
    const visible: TreeRow[] = [];
    for (const row of base) {
      visible.push(row);
      if (row.kind !== "file" || !expandedArchives.has(row.id)) continue;
      row.file.collapsed_archive?.members.forEach((file, index, members) => visible.push({
        ...row, id: `${row.id}/part/${file.file_id}`, level: row.level + 1, index, size: members.length, file, archiveParent: row,
      }));
    }
    return visible;
  }, [pages, expanded, endless, expandedArchives]);
  const places = useMemo(() => new Map(rows.map((row, index) => [row.id, index])), [rows]);
  /** Manual combine state for sibling branches at the same combinable level. */
  const [aliases, setAliases] = useState<CombinedGroupDto[]>([]);
  const [combinePick, setCombinePick] = useState<{ parentId: string; key: ThreadGroupKey; values: Map<string, string> } | null>(null);
  useEffect(() => {
    if (typeof client.listGroupAliases !== "function") return;
    let active = true;
    void client.listGroupAliases().then(res => { if (active) setAliases(res.groups ?? []); }, () => {});
    return () => { active = false; };
  }, [client, props.catalogTick]);

  const COMBINABLE_KEYS = new Set<ThreadGroupKey>([
    "group_name", "content_type", "extension", "sender", "subject_pattern",
    "subject_start", "file_pattern", "set_number", "set_tag",
    "aspect_ratio", "video_codec", "audio_codec",
  ]);
  const combinedMatch = (key: ThreadGroupKey, value: string | null): CombinedGroupDto | undefined => {
    if (!value) return undefined;
    return aliases.find(g => g.group_key === key && (g.canonical_key === value || g.members.includes(value)));
  };
  async function commitCombine(key: ThreadGroupKey, members: string[], label?: string) {
    if (members.length < 2) return;
    try {
      await client.combineGroups({ group_key: key, members, canonical_key: members[0], display_label: label?.trim() || undefined });
      setCombinePick(null);
      const res = await client.listGroupAliases();
      setAliases(res.groups ?? []);
      props.onStatus?.(`Combined ${members.length} ${labels[key]} groups.`);
      changed();
    } catch (err) {
      props.onStatus?.(errorText(err, "Could not combine groups."));
    }
  }
  async function uncombineBranch(group: CombinedGroupDto) {
    try {
      await client.uncombineGroup({ group_key: group.group_key, canonical_key: group.canonical_key });
      const res = await client.listGroupAliases();
      setAliases(res.groups ?? []);
      props.onStatus?.(`Uncombined ${group.display_label || group.canonical_key}.`);
      changed();
    } catch (err) {
      props.onStatus?.(errorText(err, "Could not uncombine group."));
    }
  }

  function toggle(row: BranchRow) {
    const next = new Set(opened.current);
    if (!next.delete(row.id)) {
      next.add(row.id);
      const cached = store.current[row.id]?.data;
      if (!cached) void load(row.path);
      else for (const node of cached.branches) {
        const inside = branchId(row.path, node);
        if (next.has(inside) && !store.current[inside]?.data) void load([...row.path, segment(node)]);
      }
    } else {
      // Explicit collapse cancels this branch job and any open descendant branch jobs.
      if (typeof client.cancelBranchJob === "function") {
        void client.cancelBranchJob({ ...request, path: row.path, page_size: request.page_size }).catch(() => {});
      }
      const prefix = row.id.slice(0, -1) + ",";
      const inside = (key: string) => key === row.id || key.startsWith(prefix);
      const kept = { ...store.current };
      for (const key of new Set([row.id, ...Object.keys(kept), ...inFlight.current, ...next])) {
        if (!inside(key)) continue;
        const page = kept[key];
        const unsettled = inFlight.current.has(key) || !!page?.loading || !!page?.data?.pending || !!page?.error || jobs[key] !== undefined;
        if (!unsettled) continue;
        loadToken.current.set(key, (loadToken.current.get(key) ?? 0) + 1);
        inFlight.current.delete(key);
        reopened.current.delete(key);
        delete kept[key];
      }
      put(() => kept);
      setJobs(prev => {
        const copy = { ...prev };
        for (const k of Object.keys(copy)) {
          if (inside(k)) delete copy[k];
        }
        return copy;
      });
    }
    opened.current = next;
    setExpanded(next);
  }
  /** Reads what the reader is about to see. */
  function near(first: number, last: number) {
    if (outgoing || renewing.current) return;
    for (let i = first; i <= last; i++) {
      const row = rows[i];
      if (row?.kind === "waiting" && row.cursor) void load(row.path, row.cursor);
    }
  }

  /** What each known branch leaves for the branches inside it that are not loaded, and how much of each branch is selected. */
  const { rests, marks } = useMemo(() => ({ rests: new Map<string, Rest>(), marks: new Map<string, Mark>() }), [props.selected, props.selecting, pages]);
  function restIn(key: string): Rest | undefined {
    const files = props.known.get(key);
    if (!files) return undefined;
    let rest = rests.get(key);
    if (!rest) {
      const inside = (other: string) => other.startsWith(key.slice(0, -1) + ",");
      rest = restOf(files, [...[...props.known].filter(([other]) => inside(other)).map(([, ids]) => ids),
        ...Object.entries(pages).flatMap(([other, { data }]) => data?.files.length && (other === key || inside(other)) ? [fileIds(data)] : [])], props.selected);
      rests.set(key, rest);
    }
    return rest;
  }
  /** How much of a branch is selected. `rest` is what the nearest known branch around it leaves. */
  function markBranch(path: ThreadPathSegment[], key: string, file_count: number, rest?: Rest): Mark {
    const data = pages[key]?.data, files = props.known.get(key);
    if (data?.kind === "files") {
      const ids = fileIds(data), mark = markOf(ids, props.selected);
      if (!data.next_cursor) return mark;
      return files ? knownMark(files, file_count, props.selected) : partlyLoaded([mark], ids.length, file_count, rest);
    }
    if (files) return knownMark(files, file_count, props.selected);
    if (!data) return partlyLoaded([], 0, file_count, rest);
    const parts = data.branches.map(node => markBranch([...path, segment(node)], branchId(path, node), node.file_count, rest));
    return data.next_cursor ? partlyLoaded(parts, data.branches.reduce((sum, node) => sum + node.file_count, 0), file_count, rest) : joinMarks(parts, true);
  }
  function markOfRow(row: BranchRow): Mark {
    let mark = marks.get(row.id);
    if (mark) return mark;
    let rest: Rest | undefined, coming: boolean | undefined;
    for (let around: BranchRow | null = row; around; around = around.parent) {
      if (around !== row) rest ??= restIn(around.id);
      coming ??= props.selecting?.get(around.id);
    }
    // The box shows the choice at once, while the files are still being read.
    mark = coming !== undefined ? coming ? "all" : "none" : markBranch(row.path, row.id, row.node.file_count, rest);
    marks.set(row.id, mark);
    return mark;
  }
  function origin(row: BranchRow): ThreadOrigin {
    return { at: row.path.length - 1, label: row.node.value === null ? null : nameOf(row) };
  }
  function toggleLeaf(row: FileRow) {
    const ids = memberIdsOf(row.file), selected = ids.every(id => props.selected.has(id));
    const from = row.parent && origin(row.parent);
    for (const id of ids) {
      if (props.selected.has(id) !== selected) continue;
      if (from) props.onLeafOrigin?.(id, from);
      props.onToggle(id);
    }
  }
  function selectBranch(row: BranchRow, on: boolean) {
    const data = pages[row.id]?.data;
    // While the reader is further down, new files are counted before they are listed.
    const shown = data?.kind === "files" && !data.next_cursor ? fileIds(data) : [];
    props.onSelectBranch(row.path, row.node.file_count, shown.length >= row.node.file_count ? shown : null, on, origin(row));
  }

  const active = focused !== undefined && canFocus(rows[places.get(focused) ?? -1]) ? focused : rows.find(canFocus)?.id;
  const awaited = useRef<string | null>(null);
  function focusRow(row: TreeRow | undefined) {
    if (!row) return;
    const element = [...root.current?.querySelectorAll<HTMLElement>('[role="treeitem"]') ?? []].find(item => item.dataset.rowKey === row.id);
    if (element) element.focus();
    // A long tree draws only what is near the screen, and always the row that has the focus.
    else if (row.id !== active) { awaited.current = row.id; setFocused(row.id); }
  }
  useLayoutEffect(() => {
    if (awaited.current === null || awaited.current !== active) return;
    awaited.current = null;
    focusRow(rows[places.get(active)!]);
  });
  function navigate(event: KeyboardEvent<HTMLElement>, row: BranchRow | FileRow) {
    const navigation = event.key.startsWith("Arrow") || event.key === "j" || event.key === "k";
    if (editableTarget(event.target) || ignoreKey(event.nativeEvent, navigation) || event.target !== event.currentTarget || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    const at = places.get(row.id)!;
    const step = (from: number, by: number) => { let to = from; while (rows[to] && !canFocus(rows[to])) to += by; focusRow(rows[to]); };
    const key = singleChar && event.key === "j" ? "ArrowDown" : singleChar && event.key === "k" ? "ArrowUp" : event.key;
    switch (key) {
      case "ArrowDown": step(at + 1, 1); break;
      case "ArrowUp": step(at - 1, -1); break;
      case "Home": step(0, 1); break;
      case "End": step(rows.length - 1, -1); break;
      case "ArrowRight":
        if (row.kind === "file" && !row.file.collapsed_archive) break;
        if (row.kind === "file" && !expandedArchives.has(row.id)) toggleArchive(row.id);
        else if (row.kind === "branch" && !row.open) toggle(row);
        else if (canFocus(rows[at + 1]) && rows[at + 1].level > row.level) focusRow(rows[at + 1]);
        break;
      case "ArrowLeft":
        if (row.kind === "branch" && row.open) toggle(row);
        else if (row.kind === "file" && expandedArchives.has(row.id)) toggleArchive(row.id);
        else focusRow((row.kind === "file" && row.archiveParent) || row.parent || undefined);
        break;
      case "Enter": if (row.kind === "file") props.onPreview(row.file, sequenceOf(row)); else toggle(row); break;
      case "x": if (!singleChar) return;
      case " ":
        if (props.busy || event.repeat) break;
        if (row.kind === "file") toggleLeaf(row); else selectBranch(row, markOfRow(row) !== "all");
        break;
      default: return;
    }
    event.preventDefault(); event.stopPropagation();
  }

  const nameOf = (row: BranchRow) => { const label = bucketLabel(row.node.key, row.node); return row.node.key === "sender" ? senderName(label) : label; };
  const sectionOf = (row: BranchRow): string[] => [...row.parent ? sectionOf(row.parent) : [], nameOf(row)];
  /** What filters say about a branch and the levels above it, or null when no filter can name one of them. */
  function filtersOf(row: BranchRow): MemberExpr[] | null {
    const above = row.parent ? filtersOf(row.parent) : [];
    const own = row.node.key === "subject_pattern" ? patternFact(row.node.value)?.expr : row.node.predicate;
    return above && own ? [...above, own] : null;
  }
  /** What a branch stands for, when its files are shown on a page of their own. */
  function partOf(row: BranchRow): Part {
    const steps: Part["steps"] = [...row.parent ? partOf(row.parent).steps! : [], { ...segment(row.node), predicate: row.node.predicate, label: nameOf(row) }];
    return { title: nameOf(row), steps, row: row.id, mixed: !request.content_type };
  }
  const beside = (row: BranchRow) => rows.filter((other): other is BranchRow => other.kind === "branch" && other.parent?.id === row.parent?.id).map(partOf);
  function around(row: BranchRow | null): Part[] { return row ? [partOf(row), ...around(row.parent)] : []; }
  const place = (row: TreeRow) => ({ "--level": row.level - 1 } as CSSProperties);
  function itemProps(row: BranchRow | FileRow) {
    return { role: "treeitem", className: "thread-line", "data-row-key": row.id, "aria-level": row.level, "aria-posinset": row.index + 1, "aria-setsize": row.size,
      tabIndex: row.id === active ? 0 : -1, style: place(row), onKeyDown: (e: KeyboardEvent<HTMLElement>) => navigate(e, row) };
  }
  function renderBranch(row: BranchRow) {
    const { node, id, open, growing } = row;
    const mark = markOfRow(row);
    const label = bucketLabel(node.key, node), files = filesInGroup(node.file_count, growing);
    const filters = filtersOf(row);
    const predicate: MemberExpr | null = !filters ? null : filters.length === 1 ? filters[0] : { node: "and", value: filters };
    const byText = filters && row.path.some(part => part.key === "subject_pattern");
    const combinable = COMBINABLE_KEYS.has(node.key) && node.value !== null && typeof client.combineGroups === "function";
    const existingAlias = combinable ? combinedMatch(node.key, node.value) : undefined;
    const parentId = row.parent?.id ?? "[]";
    const pickingHere = combinePick?.parentId === parentId && combinePick.key === node.key;
    const isPicked = pickingHere && node.value !== null && combinePick.values.has(node.value);
    const combination = [existingAlias && "Combined", isPicked && "Selected to combine"].filter(Boolean).join(". ") || undefined;
    const togglePick = () => {
      if (!node.value) return;
      setCombinePick(prev => {
        const base = prev && prev.parentId === parentId && prev.key === node.key
          ? new Map(prev.values) : new Map<string, string>();
        if (base.has(node.value!)) base.delete(node.value!);
        else base.set(node.value!, nameOf(row));
        return base.size ? { parentId, key: node.key, values: base } : null;
      });
    };
    return <div {...itemProps(row)} key={id} data-branch="" aria-label={label} aria-description={combination} aria-expanded={open} aria-selected={mark === "all"} data-selected={mark === "all" || undefined}
      aria-busy={props.selecting?.has(id) || undefined}
      onFocus={() => setFocused(id)} onContextMenu={e => openMenu(e, () => [
        node.file_count > 0 && typeof client.quickPreview === "function" && { label: "Quick preview", icon: PreviewIcon, run: () => setPreviewRow(row) },
        ...openEntries(menus.openPart, partOf(row), beside(row), menus.openPartInNewTab), "separator",
        menus.filter && predicate && !byText && { label: "Show only these", icon: FilterIcon, run: () => menus.filter?.(predicate) },
        combinable && { label: isPicked ? "Remove from combine" : "Combine with…", icon: LayersIcon, run: togglePick },
        existingAlias && { label: "Uncombine group", icon: CloseIcon, run: () => void uncombineBranch(existingAlias) },
        props.onDownloadBranch && { label: "Download branch…", icon: DownloadIcon,
          disabled: props.busy && typeof client.enqueueQueryDownload !== "function",
          run: () => props.onDownloadBranch?.(row.path, row.node.file_count, origin(row)) },
        { label: mark === "all" ? `Deselect ${files}` : `Select ${files}`,
          icon: mark === "all" ? CloseIcon : CheckCircleIcon, disabled: props.busy, run: () => selectBranch(row, mark !== "all") }, "separator", // The box in the row does the same as the entry above.
        ...rowEntries(e.currentTarget, groupCopies(node.key, node.value, nameOf(row))).filter(entry => !entry || entry === "separator" || entry.label !== `Select ${files}`)], label)}>
      <MarkBox mark={mark} label={"Select group " + label} title={`Select ${files}`} disabled={props.busy} onChange={on => selectBranch(row, on)} />
      <button type="button" className="thread-toggle" title={label} aria-expanded={open} aria-description={combination} data-menu-label={open ? "Collapse" : "Expand"} aria-label={(open ? "Collapse " : "Expand ") + label} onClick={() => toggle(row)}>
        {open ? <ChevronDownIcon size={16} /> : <ChevronRightIcon size={16} />}<span>{nameOf(row)}</span>
        <span className="item-count">{files}</span>
        {existingAlias && <span className="pill combination" title={`Combined (${existingAlias.members.length} groups)`}>Combined</span>}
        {isPicked && <span className="pill combination" data-picked="">Combine ✓</span>}</button><span className="item-size">{!growing && totalSize(node)}</span>
      <span className="item-date">{node.latest_post_date_utc !== null && formatDay(node.latest_post_date_utc)}</span>
      <CategoryActions {...props} onRefresh={changed} scope={request.scope} contentType={request.content_type} predicates={predicate ? [predicate] : []} label={label}
        branch={{ path: row.path, count: node.file_count, section: sectionOf(row) }} senders={branchSenders(node, existingAlias)}
        policyScopeNote={byText ? "The rule goes by the text, so it covers every subject that contains it." : undefined} />
      {node.set_id && <button type="button" className="quiet-btn" onClick={() => props.onInspectSet(node.set_id!)}>Set details</button>}
      <button type="button" className="icon-button" aria-label={"More actions for " + label} title="More actions" aria-haspopup="menu" onClick={openMenuBelow}><MoreIcon size={16} /></button>
    </div>;
  }
  function renderFile(row: FileRow) {
    const { file, id } = row, name = fileName(file);
    const archive = file.collapsed_archive;
    const memberIds = memberIdsOf(file);
    const mark = markOf(memberIds, props.selected);
    const selected = mark === "all";
    const toggleMembers = () => toggleLeaf(row);
    const isExpanded = archive ? expandedArchives.has(id) : false;
    const sequence = sequenceOf(row);
    const description = `${treeId}-status-${places.get(id)}`;
    return <div key={id} {...itemProps(row)} data-member={row.archiveParent ? "" : undefined}
        aria-label={archive?.base_name || name} aria-selected={selected} aria-expanded={archive ? isExpanded : undefined}
        aria-describedby={description}
        onFocus={() => { setFocused(id); props.onActiveItem?.(file); }}
        onContextMenu={e => menus.file(e, file, {
          thread: row.parent ? threadDownload(props.query.ast, request.levels, memberIds, new Map(memberIds.map(mid => [mid, origin(row.parent!)]))) : undefined,
          sequence, around: around(row.parent), select: { selected, disabled: props.busy, toggle: toggleMembers } })}>
        <MarkBox mark={mark} disabled={props.busy} label={archive ? "Select archive " + (archive.base_name || name) : "Select " + name} onChange={toggleMembers} />
        {archive && <ArchiveToggle name={archive.base_name || name} expanded={isExpanded} onToggle={() => toggleArchive(id)} />}
        {file.content_type === "photos" ? props.thumbnails && <PhotoThumbnail client={client} file={file} width={40} /> : <FileTypeIcon file={file} showIcons={props.showFileTypeIcons ?? true} />}
        <button type="button" className="thread-toggle" title={name} onClick={() => props.onPreview(file, sequence)}><span>{archive?.base_name || name}</span></button>
        <span className="cell-status" id={description}><FileProblems file={file} /></span>
        <span className="item-size">{fileSize(file, statuses.get(file.file_id))}</span>
        <span className="item-date">{file.post_date_utc !== null && relativeAge(file.post_date_utc)}</span>
        <button type="button" className="icon-button" title="Details" aria-label={"Details for " + name} onClick={() => props.onInspect(file)}><InfoIcon size={16} /></button>
    </div>;
  }
  function renderRow(row: TreeRow) {
    if (row.kind === "branch") return renderBranch(row);
    if (row.kind === "file") return renderFile(row);
    const shared = { className: "thread-line", style: place(row) };
    if (row.kind === "waiting") return <div key={row.id} {...shared} className="thread-line skeleton-row" aria-hidden={!row.first || undefined}>
      <i aria-hidden="true" /><i aria-hidden="true" />{row.first && <span className="visually-hidden" role="status">Loading thread…</span>}</div>;
    if (row.kind === "error") return <div key={row.id} {...shared} role="alert">{row.text} <button type="button" onClick={() => load(row.path, row.cursor)}>Retry</button></div>;
    if (row.kind === "more") return <div key={row.id} {...shared}><button type="button" disabled={row.loading} onClick={() => load(row.path, row.cursor)}>{row.loading ? "Loading more…" : "Load more…"}</button></div>;
    return <div key={row.id} {...shared}>No matching files.</div>;
  }
  const data = pages["[]"]?.data, [one, many] = data?.kind === "files" ? ["file", "files"] : VALUES[request.levels[0]?.key as keyof typeof VALUES] ?? ["group", "groups"];
  const shows = (key: string) => key === "[]" || places.has(key);
  const { store: jobStore } = useListJobs();
  const making = useMainJob(Object.entries(jobs).flatMap(([key, id]) => id !== undefined && shows(key) ? [id] : []));
  useJobsOnPage(Object.fromEntries(Object.entries(jobs).filter(([key]) => shows(key)).map(([key, id]) => [identity + key, id])));
  /** Whether something is read for a level now, and not only later. */
  const growing = Object.entries(pages).some(([key, { data }]) => shows(key) && (data ? data.pending && data.branches.length > 0 : jobs[key]) && !isHeld(jobStore.find(jobs[key])));
  const failed = !!pages["[]"]?.error;
  function again() {
    for (const [key, id] of Object.entries(jobs)) if (id !== undefined && id === making?.id) reopened.current.add(key);
    const missing = data ? Object.keys(ownPages).filter(key => shows(key) && !ownPages[key].data) : ["[]"];
    if (missing.length) { generation.current++; inFlight.current.clear(); }
    for (const key of missing) void load(JSON.parse(key) as ThreadPathSegment[]);
    if (data) refreshNow();
  }
  const doing = failed ? null : !data ? isHeld(making) ? null : readingText(props.query, true) : growing ? groupingText(props.query) : null;
  const since = useJobSince(useSince(JSON.stringify(request), !!doing), making);
  return <div className="results-list" data-outgoing={outgoing || undefined}>
    {doing && <WorkingBar />}
    <p className="facet-total">{doing ? <Working since={since}>{doing}</Working> : data && rowsOf(data) ? plural(Math.max(data.total_distinct, rowsOf(data)), one, many) : "\u00a0"}</p>
    {combinePick && <div className="tray-row combine-bar" role="region" aria-label="Combine groups">
      <span className="tray-text" role="status">Combine {combinePick.values.size} {labels[combinePick.key]} groups: {[...combinePick.values.values()].slice(0, 3).join(", ")}{combinePick.values.size > 3 ? "…" : ""}</span>
      <div className="row-inline">
        {combinePick.values.size >= 2 && <button type="button" className="primary-btn" onClick={() => {
          const members = [...combinePick.values.keys()];
          const chosen = window.prompt("Display name for combined group (optional):", [...combinePick.values.values()][0]);
          if (chosen === null) return;
          void commitCombine(combinePick.key, members, chosen);
        }}>Combine {combinePick.values.size}</button>}
        <button type="button" aria-label="Cancel combining groups" onClick={() => { setCombinePick(null); focusRow(rows[places.get(active ?? "") ?? -1]); }}>Cancel</button>
      </div>
    </div>}
    <ListJobNote id={making?.id} onAgain={again} />
    <div ref={root} role="tree" aria-label="Threaded files" aria-multiselectable="true" inert={outgoing}>
      <LongList kind="threaded" items={rows} itemKey={row => row.id} render={renderRow} pinned={places.get(active ?? "") ?? -1} onNear={near} /></div>
    {props.onQueryChange && data && !data.pending && !rowsOf(data) && <SearchInstead query={props.query} onQueryChange={props.onQueryChange} />}
    {previewRow && <QuickPreviewDialog
      client={client}
      title={nameOf(previewRow)}
      subtitle={filesInGroup(previewRow.node.file_count, previewRow.growing)}
      totalCount={previewRow.node.file_count}
      showFileTypeIcons={props.showFileTypeIcons ?? true}
      load={async signal => {
        const within = [...(request.within ?? []), ...previewRow.path];
        const namedType = within.find(seg => seg.key === "content_type")?.value;
        const baseAst = { ...props.query.ast, projection: "files" as const, set_gate: null, member_selector: request.member_selector ?? null,
          hide_known_incomplete: !!request.hide_known_incomplete, evaluated_at_utc_secs: request.evaluated_at_utc_secs, timezone_offset_secs: request.timezone_offset_secs };
        const options = { levels: [] as ThreadLevelSpec[], within, evaluated_at_utc_secs: request.evaluated_at_utc_secs, timezone_offset_secs: request.timezone_offset_secs };
        const types = namedType ? [namedType as typeof baseAst.content_type] : !request.content_type ? ["photos", "videos", "archives", "nzb", "unidentified"] as const : [request.content_type];
        for (const content_type of types) {
          const answer = await client.quickPreview({
            query: { ast: { ...baseAst, content_type }, search_phrase: request.search_phrase ?? null, max_crosspost_groups: request.max_crosspost_groups,
              ...(props.collapseArchives ? { collapse_archives: true } : {}) },
            options, limit: 6,
          }, signal);
          if (answer.files.length > 0 || content_type === types[types.length - 1]) return answer;
        }
        return { meta: data?.meta ?? { semantic_version: 1, catalog_revision: 0, policy_generation: 0 }, files: [], has_more: false };
      }}
      onOpenFile={(file, seq) => props.onPreview(file, seq)}
      onOpenGrid={menus.openPart ? () => menus.openPart!(partOf(previewRow), "grid", beside(previewRow)) : undefined}
      onOpenGallery={menus.openPart ? () => menus.openPart!(partOf(previewRow), "gallery", beside(previewRow)) : undefined}
      onOpenNewTab={menus.openPartInNewTab ? () => menus.openPartInNewTab!(partOf(previewRow), "grid", beside(previewRow)) : undefined}
      onDownload={props.onDownloadBranch ? () => props.onDownloadBranch!(previewRow.path, previewRow.node.file_count, origin(previewRow)) : undefined}
      onClose={() => setPreviewRow(null)}
    />}</div>;
}
