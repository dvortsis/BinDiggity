import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { ApiError, errorText, type ApiClient } from "../api";
import { DEFAULT_THREAD_LEVELS, THREAD_GROUP_KEYS, type DecimalId, type FileRowDto, type MemberExpr,
  type ThreadBranchNodeDto, type ThreadGroupKey, type ThreadLevelSpec, type ThreadNodesRequest, type ThreadNodesResponse,
  type ThreadPathSegment, type ThreadSortBy } from "../contracts";
import type { BrowseQuery } from "./BrowseQueryControls";
import { bucketLabel, CategoryActions, groupedFilter } from "./CategoryFacetsPanel";
import { FileProblems, FileTypeIcon, fileName, PhotoThumbnail, relativeAge } from "./FileDetails";
import { MEDIA_GROUP_LABELS } from "./mediaFields";
import { useSingleCharacterShortcuts } from "./ShortcutsDialog";
import { GroupSort } from "./GroupSort";
import { LoadMore } from "./LongList";
import { useLiveRefresh } from "./liveRefresh";
import { UNLIMITED } from "./pageSize";
import { editableTarget, ignoreKey } from "./interaction";
import { openMenu } from "./contextMenu";
import { rowEntries } from "./rowEntries";
import { joinMarks, knownMark, MarkBox, markOf, partlyLoaded, restOf, type KnownGroups, type Mark, type Rest } from "./groupSelection";
import { groupCopies, patternFact, useItemMenus } from "./itemMenus";
import { fileSize, useFileStatuses } from "./FileEvidence";
import { askAgain } from "../turns";
import { filesInGroup, formatDay, NEWEST_ONLY, senderName, totalSize } from "./format";
import { CheckCircleIcon, ChevronDownIcon, ChevronRightIcon, ChevronUpIcon, CloseIcon, FilterIcon, InfoIcon, LayersIcon } from "./Icons";
import { useUndoNotice, type UndoNotice } from "./UndoToast";

const labels: Record<ThreadGroupKey, string> = { group_name: "Group", content_type: "File type", extension: "Extension",
  sender: "Sender", release_set: "Set", subject_pattern: "Subject pattern", file_pattern: "File pattern", date_day: "Date", date_month: "Month",
  age_bucket: "Age", size_bucket: "Size", completeness: "Completeness", availability: "Availability", set_tag: "Set tag",
  ...MEDIA_GROUP_LABELS };
const sorts: Record<ThreadSortBy, { label: string; asc: string; desc: string }> = {
  count: { label: "Number of files", asc: "Fewest", desc: "Most" }, label: { label: "Name", asc: "A–Z", desc: "Z–A" },
  latest_date: { label: "Date", asc: "Oldest", desc: "Newest" }, total_bytes: { label: "Total size", asc: "Smallest", desc: "Largest" },
};
const presets: [string, ThreadGroupKey[]][] = [
  ["Group › Sender › Set › Extension", DEFAULT_THREAD_LEVELS.map(l => l.key)],
  ["File type › Extension › Sender", ["content_type", "extension", "sender"]],
  ["Date › Group › Subject", ["date_day", "group_name", "subject_pattern"]],
];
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
          <button type="button" className="icon-button" aria-label={"Move " + name + " up"} disabled={!index} onClick={() => move(index, index - 1)}><ChevronUpIcon size={16} /></button>
          <button type="button" className="icon-button" aria-label={"Move " + name + " down"} disabled={index === levels.length - 1} onClick={() => move(index, index + 1)}><ChevronDownIcon size={16} /></button>
          <button type="button" className="icon-button" aria-label={"Remove " + name} disabled={levels.length === 1} onClick={() => change(levels.filter((_, i) => i !== index))}><CloseIcon size={16} /></button>
        </span>
      </li>;
    })}</ol>
    <div className="level-editor-foot"><select aria-label="Add level" value="" disabled={levels.length >= 6} onChange={e => change([...levels, levelFor(e.target.value as ThreadGroupKey)])}>
      <option value="" disabled>Add a level…</option>{THREAD_GROUP_KEYS.map(key =>
        <option key={key} value={key} disabled={levels.some(l => l.key === key)}>{labels[key]}</option>)}</select>
    <select aria-label="Thread preset" value="" onChange={e => change(presets[Number(e.target.value)][1].map(levelFor))}>
      <option value="" disabled>Use a preset…</option>{presets.map(([label], i) => <option key={label} value={i}>{label}</option>)}</select></div>
    </div></>;
}

interface ThreadProps {
  client: ApiClient; query: BrowseQuery; threadLevels?: ThreadLevelSpec[]; onThreadLevelsChange?: (levels: ThreadLevelSpec[]) => void;
  selected: ReadonlySet<DecimalId>; onToggle: (id: DecimalId) => void;
  /** The files of branches that were selected or cleared as a whole, by path. */
  known: KnownGroups;
  /** `shown` holds the files of the branch when all of them are loaded. */
  onSelectBranch: (path: ThreadPathSegment[], shown: DecimalId[] | null, on: boolean) => void;
  onPreview: (file: FileRowDto, sequence: FileRowDto[]) => void;
  onInspect: (file: FileRowDto) => void; onInspectSet: (id: DecimalId) => void; onActiveItem?: (file: FileRowDto) => void;
  onUndoNotice?: (notice: UndoNotice) => void; onRefresh: () => void; onStatus?: (message: string) => void;
  busy?: boolean; snapshot?: string; catalogTick?: number; showFileTypeIcons?: boolean;
  allTypes?: boolean; onAllTypesChange?: (allTypes: boolean) => void;
}

export function ThreadedBrowseView(props: ThreadProps) {
  const [localLevels, setLevels] = useState(props.threadLevels ?? DEFAULT_THREAD_LEVELS);
  useEffect(() => { if (props.threadLevels) setLevels(props.threadLevels); }, [props.threadLevels]);
  const [localAllTypes, setLocalAllTypes] = useState(false);
  const allTypes = props.allTypes ?? localAllTypes;
  const [epoch, reset] = useState(0);
  const undo = useUndoNotice();
  const levels = props.onThreadLevelsChange ? props.threadLevels ?? localLevels : localLevels;
  const { query } = props;
  const request = { ...groupedFilter(query, allTypes ? null : query.ast.content_type), levels,
    leaf_sort_keys: query.ast.sort_keys, page_size: query.ast.page_size };
  /** After a change by the user, a tree from before it could show what is gone. */
  const reload = () => { treesOf(props.client).trees.clear(); reset(n => n + 1); };
  return <section className="threaded-browser panel" aria-label="Threaded browse">
    <div className="panel-toolbar"><Pipeline levels={levels} change={next => { setLevels(next); props.onThreadLevelsChange?.(next); }} />
    <GroupSort levels={levels} labels={labels} onChange={next => { setLevels(next); props.onThreadLevelsChange?.(next); }} />
    <label className="check-label"><input type="checkbox" checked={allTypes} onChange={e => {
      setLocalAllTypes(e.target.checked); props.onAllTypesChange?.(e.target.checked);
    }} /> Include all file types</label></div>
    <ThreadTree key={JSON.stringify([request, props.snapshot, epoch])} {...props} request={request} reload={reload}
      onUndoNotice={props.onUndoNotice ?? undo.onUndoNotice} onRefresh={() => { reload(); props.onRefresh(); }} />
    {undo.toast}
  </section>;
}

const segment = ({ key, value, set_id }: ThreadBranchNodeDto): ThreadPathSegment => ({ key, value, set_id });
/** Longer lists are not read again by themselves. */
const LIVE_ROWS = 5000;
type TreePage = { data?: ThreadNodesResponse; error?: string; loading?: boolean };
interface Tree { pages: Record<string, TreePage>; expanded: Set<string>; stamp?: string }
/** Trees that are kept after the reader left them, such as the one from before a filter. */
const KEPT_TREES = 6;
/** The trees of each client by their requests, the latest one last, and what the latest one was grouped by. */
const keptTrees = new WeakMap<ApiClient, { trees: Map<string, Tree>; latest?: { shape: string; tree: Tree } }>();
function treesOf(client: ApiClient) {
  let kept = keptTrees.get(client);
  if (!kept) keptTrees.set(client, kept = { trees: new Map() });
  return kept;
}
/** What stays open when only a filter changes. */
const shapeOf = (request: Omit<ThreadNodesRequest, "path">) => JSON.stringify([request.content_type, request.levels.map(level => level.key)]);
function ThreadTree(props: ThreadProps & { request: Omit<ThreadNodesRequest, "path">; reload: () => void;
  onUndoNotice: (notice: UndoNotice) => void }) {
  const { client, request } = props;
  const identity = JSON.stringify(request), shape = shapeOf(request);
  const [start] = useState(() => {
    const { trees, latest } = treesOf(client);
    return { known: trees.get(identity), before: latest?.shape === shape ? latest.tree : undefined };
  });
  const [ownPages, setPages] = useState<Record<string, TreePage>>(start.known?.pages ?? {});
  // Until the first level of this tree is read, the tree from before stays on screen.
  const top = ownPages["[]"];
  const outgoing = !top?.data && !top?.error && !!start.before?.pages["[]"]?.data;
  const pages = outgoing ? start.before!.pages : ownPages;
  const statuses = useFileStatuses(client, Object.values(pages).flatMap(page => page.data?.files.filter(file => file.known_bytes === null).map(file => file.file_id) ?? []));
  const [expanded, setExpanded] = useState<Set<string>>(start.known?.expanded ?? start.before?.expanded ?? new Set());
  const [focused, setFocused] = useState<string>();
  const singleChar = useSingleCharacterShortcuts();
  const menus = useItemMenus();
  const root = useRef<HTMLDivElement>(null);
  const snapshot = useRef<string | undefined>(start.known?.stamp);
  const generation = useRef(0);
  const inFlight = useRef(new Set<string>());
  const reading = useRef<AbortSignal>(undefined);
  const opened = useRef(expanded);
  opened.current = expanded;
  useEffect(() => {
    if (!top?.data) return;
    const { trees } = treesOf(client);
    // What is still being read is read again when this tree comes back.
    const settled = Object.fromEntries(Object.entries(ownPages).flatMap(([key, { data }]) => data ? [[key, { data }]] : []));
    const tree = { pages: settled, expanded, stamp: snapshot.current };
    trees.delete(identity);
    trees.set(identity, tree);
    for (const key of trees.keys()) if (trees.size > KEPT_TREES) trees.delete(key);
    treesOf(client).latest = { shape, tree };
  }, [client, identity, shape, ownPages, expanded]);

  async function load(path: ThreadPathSegment[], cursor?: string | null) {
    const key = JSON.stringify(path);
    const active = generation.current, signal = reading.current;
    if (inFlight.current.has(key)) return;
    inFlight.current.add(key);
    setPages(p => ({ ...p, [key]: { ...p[key], error: undefined, loading: true } }));
    try {
      let next = await client.queryThreadNodes({ ...request, path, cursor: cursor ?? null }, signal);
      // Counting a huge newsgroup takes long. Meanwhile the server names the branches of its newest files.
      for (let turn = 0; next.pending && next.kind === "branches" && !next.branches.length; turn++) {
        await askAgain(turn);
        if (active !== generation.current) return;
        next = await client.queryThreadNodes({ ...request, path, cursor: cursor ?? null }, signal);
      }
      if (active !== generation.current) return;
      // Pages stay valid while a crawl adds files. A policy change can hide what is already shown.
      const stamp = String(next.meta.policy_generation);
      if (snapshot.current && snapshot.current !== stamp) { props.reload(); return; }
      snapshot.current = stamp;
      setPages(p => {
        const prev = cursor && p[key]?.data;
        const data = prev ? { ...next, branches: [...prev.branches, ...next.branches], files: [...prev.files, ...next.files] } : next;
        return { ...p, [key]: { data } };
      });
      if (next.sizes_pending || (next.pending && next.kind === "branches")) refresh();
      // Branches that were open before a filter changed are open again.
      for (const node of next.branches) {
        const inside = [...path, segment(node)];
        if (opened.current.has(JSON.stringify(inside))) void load(inside);
      }
    } catch (err) {
      if (active !== generation.current) return;
      if (cursor && err instanceof ApiError && err.status === 409) { props.reload(); return; }
      setPages(p => ({ ...p, [key]: { ...p[key], loading: false, error: errorText(err, "Could not load thread.") } }));
    } finally { if (active === generation.current) inFlight.current.delete(key); }
  }
  useEffect(() => {
    const stop = new AbortController();
    reading.current = stop.signal;
    if (start.known) {
      refresh();
      for (const id of start.known.expanded) if (!start.known.pages[id]) void load(JSON.parse(id) as ThreadPathSegment[]);
    } else void load([]);
    return () => { stop.abort(); generation.current++; inFlight.current.clear(); };
    // The parent keys the tree by the complete request and the policy generation.
  }, [client]);

  const visible = useRef<() => [string, TreePage][]>(() => []);
  visible.current = () => Object.entries(pages).filter(([key]) => {
    const path = JSON.parse(key) as ThreadPathSegment[];
    return path.every((_, i) => expanded.has(JSON.stringify(path.slice(0, i + 1))));
  });
  /** Reads what is open again, in place. Closed branches are read when they are opened. */
  const { request: refresh } = useLiveRefresh(async () => {
    if (inFlight.current.size) return false;
    const active = generation.current;
    const open = visible.current();
    const fresh: Record<string, TreePage> = {};
    let settled = true, soon = false;
    for (const [key, page] of open) {
      const size = page.data ? Math.max(request.page_size ?? 0, page.data.branches.length + page.data.files.length) : 0;
      if (!page.data || size > LIVE_ROWS) continue;
      const next = await client.queryThreadNodes({ ...request, page_size: size, path: JSON.parse(key) as ThreadPathSegment[], cursor: null }, reading.current);
      if (active !== generation.current) return true;
      if (snapshot.current && snapshot.current !== String(next.meta.policy_generation)) { props.reload(); return true; }
      if (next.pending || next.total_is_exact === false || next.sizes_pending) settled = false;
      const growing = !!next.pending && next.kind === "branches";
      soon ||= growing;
      // Branches of the newest files must not take the place of complete ones.
      if (!next.pending || (growing && next.branches.length && page.data.pending)) fresh[key] = { data: next };
    }
    const keys = new Set(open.map(([key]) => key));
    // Leave alone what the reader changed meanwhile.
    setPages(now => Object.fromEntries(Object.entries(now).flatMap(([key, page]) =>
      page.loading || page.data !== pages[key]?.data ? [[key, page]] : !keys.has(key) ? [] : [[key, fresh[key] ?? page]])));
    return soon ? "soon" : settled;
  }, true);
  const tick = useRef(props.catalogTick);
  useEffect(() => {
    if (tick.current === props.catalogTick) return;
    tick.current = props.catalogTick;
    refresh();
  }, [props.catalogTick, refresh]);

  function toggle(path: ThreadPathSegment[]) {
    const id = JSON.stringify(path);
    const next = new Set(expanded);
    if (next.has(id)) next.delete(id);
    else { next.add(id); if (!pages[id]?.data) void load(path); }
    setExpanded(next);
  }
  const fileIds = (data: ThreadNodesResponse) => data.files.map(file => file.file_id);
  /** What each known branch leaves for the branches inside it that are not loaded. */
  const rests = useMemo(() => new Map<string, Rest>(), [props.selected, pages]);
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
  function markBranch(path: ThreadPathSegment[], file_count: number, rest?: Rest): Mark {
    const key = JSON.stringify(path), data = pages[key]?.data, files = props.known.get(key);
    if (data?.kind === "files") {
      const mark = markOf(fileIds(data), props.selected);
      if (!data.next_cursor) return mark;
      return files ? knownMark(files, file_count, props.selected) : partlyLoaded([mark], data.files.length, file_count, rest);
    }
    if (files) return knownMark(files, file_count, props.selected);
    if (!data) return partlyLoaded([], 0, file_count, rest);
    const parts = data.branches.map(node => markBranch([...path, segment(node)], node.file_count, rest));
    return data.next_cursor ? partlyLoaded(parts, data.branches.reduce((sum, node) => sum + node.file_count, 0), file_count, rest) : joinMarks(parts, true);
  }
  function selectBranch(path: ThreadPathSegment[], on: boolean) {
    const data = pages[JSON.stringify(path)]?.data;
    props.onSelectBranch(path, data?.kind === "files" && !data.next_cursor ? fileIds(data) : null, on);
  }
  function navigate(event: KeyboardEvent<HTMLElement>, path: ThreadPathSegment[], file?: FileRowDto, sequence: FileRowDto[] = []) {
    const navigation = event.key.startsWith("Arrow") || event.key === "j" || event.key === "k";
    if (editableTarget(event.target) || ignoreKey(event.nativeEvent, navigation) || event.target !== event.currentTarget || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    const item = event.currentTarget;
    const nodes = Array.from(root.current!.querySelectorAll<HTMLElement>('[role="treeitem"]'));
    const index = nodes.indexOf(item);
    const open = expanded.has(JSON.stringify(path));
    const key = singleChar && event.key === "j" ? "ArrowDown" : singleChar && event.key === "k" ? "ArrowUp" : event.key;
    switch (key) {
      case "ArrowDown": nodes[index + 1]?.focus(); break;
      case "ArrowUp": nodes[index - 1]?.focus(); break;
      case "Home": nodes[0]?.focus(); break;
      case "End": nodes.at(-1)?.focus(); break;
      case "ArrowRight":
        if (!file && !open) toggle(path);
        else item.querySelector<HTMLElement>('[role="group"] [role="treeitem"]')?.focus();
        break;
      case "ArrowLeft":
        if (!file && open) toggle(path);
        else item.parentElement?.closest<HTMLElement>('[role="treeitem"]')?.focus();
        break;
      case "Enter": if (file) props.onPreview(file, sequence); else toggle(path); break;
      case "x": if (!singleChar) return;
      case " ":
        if (props.busy || event.repeat) break;
        if (file) props.onToggle(file.file_id); else selectBranch(path, item.getAttribute("aria-selected") !== "true");
        break;
      default: return;
    }
    event.preventDefault(); event.stopPropagation();
  }
  function treeContains(path: ThreadPathSegment[], target?: string | null): boolean {
    if (!target) return false;
    const key = JSON.stringify(path);
    const data = pages[key]?.data;
    if (!data) return false;
    if (data.files.some(file => JSON.stringify([key, file.file_id]) === target)) return true;
    return data.branches.some(node => {
      const next = [...path, segment(node)];
      const id = JSON.stringify(next);
      return id === target || (expanded.has(id) && treeContains(next, target));
    });
  }
  const activeFocus = treeContains([], focused) ? focused : null;
  /** `ancestors` holds what filters say about the levels above, or null when no filter can name one of them. */
  function renderPage(path: ThreadPathSegment[], ancestors: MemberExpr[] | null, names: string[], rest?: Rest): ReactNode {
    const key = JSON.stringify(path);
    const page = pages[key];
    const data = page?.data;
    const growing = !!data?.pending && data.kind === "branches";
    return <>
      {data?.branches.map((node, index) => {
        const next = [...path, segment(node)];
        const mark = markBranch(next, node.file_count, rest);
        const id = JSON.stringify(next);
        const label = bucketLabel(node.key, node), files = filesInGroup(node.file_count, growing);
        const name = node.key === "sender" ? senderName(label) : label;
        const section = [...names, name];
        const open = expanded.has(id);
        const own = node.key === "subject_pattern" ? patternFact(node.value)?.expr : node.predicate;
        const predicates = ancestors && own ? [...ancestors, own] : null;
        const predicate: MemberExpr | null = !predicates ? null : predicates.length === 1 ? predicates[0] : { node: "and", value: predicates };
        const byText = predicates && next.some(part => part.key === "subject_pattern");
        return <div role="treeitem" aria-label={label} aria-level={next.length} aria-expanded={open} aria-selected={mark === "all"}
          tabIndex={activeFocus === id || (!activeFocus && !path.length && !index) ? 0 : -1} key={id}
          onFocus={e => { if (e.target.closest('[role="treeitem"]') === e.currentTarget) setFocused(id); }}
          onKeyDown={e => navigate(e, next)} onContextMenu={e => openMenu(e, () => [
            menus.filter && predicate && !byText && { label: "Show only these", icon: FilterIcon, run: () => menus.filter?.(predicate) },
            { label: mark === "all" ? `Clear ${files} from the selection` : `Select ${files}`,
              icon: mark === "all" ? CloseIcon : CheckCircleIcon, disabled: props.busy, run: () => selectBranch(next, mark !== "all") }, "separator", ...rowEntries(e.currentTarget, groupCopies(node.key, node.value, label))], label)}>
          <div className="thread-line" data-selected={mark === "all" || undefined}>
            <MarkBox mark={mark} label={"Select group " + label} title={`Select ${files}`} disabled={props.busy} onChange={on => selectBranch(next, on)} />
            <button type="button" className="thread-toggle" title={label} data-menu-label={open ? "Collapse" : "Expand"} aria-label={(open ? "Collapse " : "Expand ") + label} onClick={() => toggle(next)}>
              {open ? <ChevronDownIcon size={16} /> : <ChevronRightIcon size={16} />}<span>{name}</span>
              <span className="item-count">{files}</span></button><span className="item-size">{!growing && totalSize(node)}</span>
            <span className="item-date">{node.latest_post_date_utc !== null && formatDay(node.latest_post_date_utc)}</span>
            <CategoryActions {...props} scope={request.scope} contentType={request.content_type} predicates={predicate ? [predicate] : []} label={label}
              branch={{ path: next, count: node.file_count, section }} senders={node.key === "sender" && node.value ? [node.value] : undefined}
              policyScopeNote={byText ? "The rule goes by the text, so it covers every subject that contains it." : undefined} />
            {node.set_id && <button type="button" className="quiet-btn" onClick={() => props.onInspectSet(node.set_id!)}>Set details</button>}
          </div>
          {open && <div role="group">{renderPage(next, predicates, section, restIn(id) ?? rest)}</div>}
        </div>;
      })}
      {data?.files.map((file, fileIndex) => {
        const name = fileName(file);
        const id = JSON.stringify([key, file.file_id]);
        return <div role="treeitem" className="thread-line" aria-label={name} aria-level={path.length + 1}
          aria-selected={props.selected.has(file.file_id)}
          tabIndex={activeFocus === id || (!activeFocus && !path.length && !data.branches.length && !fileIndex) ? 0 : -1} key={id}
          onFocus={() => { setFocused(id); props.onActiveItem?.(file); }} onKeyDown={e => navigate(e, path, file, data.files)}
          onContextMenu={e => menus.file(e, file, { sequence: data.files, select: { selected: props.selected.has(file.file_id), disabled: props.busy, toggle: () => props.onToggle(file.file_id) } })}>
          <input type="checkbox" disabled={props.busy} aria-label={"Select " + name} checked={props.selected.has(file.file_id)} onChange={() => props.onToggle(file.file_id)} />
          {file.content_type === "photos" ? <PhotoThumbnail client={client} file={file} width={40} /> : <FileTypeIcon file={file} showIcons={props.showFileTypeIcons ?? true} />}
          <button type="button" className="thread-toggle" title={name} onClick={() => props.onPreview(file, data.files)}><span>{name}</span></button><FileProblems file={file} />
          <span className="item-size">{fileSize(file, statuses.get(file.file_id))}</span>
          <span className="item-date">{file.post_date_utc !== null && relativeAge(file.post_date_utc)}</span>
          <button type="button" className="icon-button" title="Details" aria-label={"Details for " + name} onClick={() => props.onInspect(file)}><InfoIcon size={16} /></button>
        </div>;
      })}
      {page?.error ? <div role="alert">{page.error} <button onClick={() => load(path, data?.next_cursor)}>Retry</button></div>
        : page?.loading ? <span role="status">Loading thread…</span>
        : data?.next_cursor ? <LoadMore auto={request.page_size === UNLIMITED} onLoad={() => load(path, data.next_cursor)}>Load more…</LoadMore>
        : data && !data.branches.length && !data.files.length && <span>No matching files.</span>}
    </>;
  }
  const growing = visible.current().some(([, { data }]) => data?.pending && data.branches.length > 0);
  return <div className="results-list" data-outgoing={outgoing || undefined}>
    {growing && !outgoing && <p className="thread-note" role="status">{NEWEST_ONLY}</p>}
    {outgoing && <p className="reading-list" role="status">Grouping the files…</p>}
    <div ref={root} role="tree" aria-label="Threaded files" aria-multiselectable="true" inert={outgoing}>{renderPage([], [], [])}</div></div>;
}
