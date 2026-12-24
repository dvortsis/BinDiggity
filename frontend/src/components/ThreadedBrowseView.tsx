import { useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { ApiError, errorText, type ApiClient } from "../api";
import { DEFAULT_THREAD_LEVELS, THREAD_GROUP_KEYS, type DecimalId, type FileRowDto, type MemberExpr,
  type ThreadGroupKey, type ThreadLevelSpec, type ThreadNodesRequest, type ThreadNodesResponse,
  type ThreadPathSegment, type ThreadSortBy } from "../contracts";
import type { BrowseQuery } from "./BrowseQueryControls";
import { bucketLabel, CategoryActions, groupedFilter } from "./CategoryFacetsPanel";
import { CompletenessBadge, FileTypeIcon, fileName, PhotoThumbnail, relativeAge } from "./FileDetails";
import { MEDIA_GROUP_LABELS } from "./mediaFields";
import { useSingleCharacterShortcuts } from "./ShortcutsDialog";
import { LoadMore } from "./LongList";
import { UNLIMITED } from "./pageSize";
import { editableTarget, ignoreKey } from "./interaction";
import { formatBytes } from "./StorageBackupPanel";
import { useUndoNotice, type UndoNotice } from "./UndoToast";

const labels: Record<ThreadGroupKey, string> = { group_name: "Group", content_type: "File Type", extension: "Extension",
  sender: "Sender", release_set: "Release / Set", subject_pattern: "Subject Pattern", date_day: "Date", date_month: "Month",
  age_bucket: "Age", size_bucket: "Size", completeness: "Completeness", availability: "Availability", set_tag: "Set Tag",
  ...MEDIA_GROUP_LABELS };
const sorts: Record<ThreadSortBy, string> = { count: "Count", label: "Label", latest_date: "Newest", total_bytes: "Total Size" };
const presets: [string, ThreadGroupKey[]][] = [
  ["Group › Sender › Set › Extension", DEFAULT_THREAD_LEVELS.map(l => l.key)],
  ["File Type › Extension › Sender", ["content_type", "extension", "sender"]],
  ["Date › Group › Subject", ["date_day", "group_name", "subject_pattern"]],
];
function levelFor(key: ThreadGroupKey): ThreadLevelSpec {
  return DEFAULT_THREAD_LEVELS.find(level => level.key === key) ?? { key, sort_by: "count", direction: "desc" };
}

function Pipeline({ levels, change }: { levels: ThreadLevelSpec[]; change: (levels: ThreadLevelSpec[]) => void }) {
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
  return <div className="thread-pipeline">
    <ol aria-label="Thread levels" ref={list}>{levels.map((level, index) => {
      const name = labels[level.key];
      const occurrence = levels.slice(0, index).filter(l => l.key === level.key).length;
      return <li key={level.key + occurrence} tabIndex={0} draggable aria-label={name + " level"} aria-keyshortcuts="Alt+ArrowLeft Alt+ArrowRight"
        onDragStart={e => { dragged.current = index; e.dataTransfer.effectAllowed = "move"; e.dataTransfer.setData("text/plain", level.key); }}
        onDragOver={e => { if (dragged.current !== null) e.preventDefault(); }} onDragEnd={() => { dragged.current = null; }}
        onDrop={e => { e.preventDefault(); if (dragged.current !== null) move(dragged.current, index); dragged.current = null; }}
        onKeyDown={e => {
          if (e.target !== e.currentTarget || !e.altKey || e.ctrlKey || !["ArrowLeft", "ArrowRight"].includes(e.key)) return;
          e.preventDefault(); move(index, index + (e.key === "ArrowLeft" ? -1 : 1));
        }}>
        <strong>{name}</strong>
        <button aria-label={"Move " + name + " left"} disabled={!index} onClick={() => move(index, index - 1)}>←</button>
        <button aria-label={"Move " + name + " right"} disabled={index === levels.length - 1} onClick={() => move(index, index + 1)}>→</button>
        <select aria-label={"Sort " + name} value={level.sort_by} onChange={e => update(index, { sort_by: e.target.value as ThreadSortBy })}>
          {Object.entries(sorts).map(([value, label]) => <option key={value} value={value}>{label}</option>)}</select>
        <button aria-label={name + " sort direction " + level.direction} onClick={() => update(index, { direction: level.direction === "asc" ? "desc" : "asc" })}>
          {level.direction === "asc" ? "Asc" : "Desc"}</button>
        {levels.length > 1 && <button aria-label={"Remove " + name} onClick={() => change(levels.filter((_, i) => i !== index))}>×</button>}
      </li>;
    })}</ol>
    <select aria-label="Add level" value="" disabled={levels.length >= 6} onChange={e => change([...levels, levelFor(e.target.value as ThreadGroupKey)])}>
      <option value="" disabled>+ Add level</option>{THREAD_GROUP_KEYS.map(key =>
        <option key={key} value={key} disabled={levels.some(l => l.key === key)}>{labels[key]}</option>)}</select>
    <select aria-label="Thread preset" value="" onChange={e => change(presets[Number(e.target.value)][1].map(levelFor))}>
      <option value="" disabled>Presets</option>{presets.map(([label], i) => <option key={label} value={i}>{label}</option>)}</select>
  </div>;
}

interface ThreadProps {
  client: ApiClient; query: BrowseQuery; threadLevels?: ThreadLevelSpec[]; onThreadLevelsChange?: (levels: ThreadLevelSpec[]) => void;
  selected: readonly DecimalId[]; onToggle: (id: DecimalId) => void; onPreview: (file: FileRowDto, sequence: FileRowDto[]) => void;
  onInspect: (file: FileRowDto) => void; onInspectSet: (id: DecimalId) => void; onActiveItem?: (file: FileRowDto) => void;
  onUndoNotice?: (notice: UndoNotice) => void; onRefresh: () => void; onStatus?: (message: string) => void;
  busy?: boolean; snapshot?: string; showFileTypeIcons?: boolean;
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
  const reload = () => reset(n => n + 1);
  return <section className="threaded-browser panel" aria-label="Threaded browse">
    <Pipeline levels={levels} change={next => { setLevels(next); props.onThreadLevelsChange?.(next); }} />
    <label><input type="checkbox" checked={allTypes} onChange={e => {
      setLocalAllTypes(e.target.checked); props.onAllTypesChange?.(e.target.checked);
    }} /> Thread across all file types</label>
    <ThreadTree key={JSON.stringify([request, props.snapshot, epoch])} {...props} request={request} reload={reload}
      onUndoNotice={props.onUndoNotice ?? undo.onUndoNotice} onRefresh={() => { reload(); props.onRefresh(); }} />
    {undo.toast}
  </section>;
}

type TreePage = { data?: ThreadNodesResponse; error?: string; loading?: boolean };
function ThreadTree(props: ThreadProps & { request: Omit<ThreadNodesRequest, "path">; reload: () => void;
  onUndoNotice: (notice: UndoNotice) => void }) {
  const { client, request } = props;
  const [pages, setPages] = useState<Record<string, TreePage>>({});
  const [expanded, setExpanded] = useState<Set<string>>(new Set());
  const [focused, setFocused] = useState<string>();
  const singleChar = useSingleCharacterShortcuts();
  const root = useRef<HTMLDivElement>(null);
  const snapshot = useRef<string | undefined>(undefined);
  const generation = useRef(0);
  const inFlight = useRef(new Set<string>());

  async function load(path: ThreadPathSegment[], cursor?: string | null) {
    const key = JSON.stringify(path);
    const active = generation.current;
    if (inFlight.current.has(key)) return;
    inFlight.current.add(key);
    setPages(p => ({ ...p, [key]: { ...p[key], error: undefined, loading: true } }));
    try {
      let next = await client.queryThreadNodes({ ...request, path, cursor: cursor ?? null });
      // Counting a huge newsgroup takes longer than the request waits.
      for (let delay = 250; next.pending && next.kind === "branches"; delay = Math.min(delay * 2, 4000)) {
        await new Promise(done => setTimeout(done, delay));
        if (active !== generation.current) return;
        next = await client.queryThreadNodes({ ...request, path, cursor: cursor ?? null });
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
    } catch (err) {
      if (active !== generation.current) return;
      if (cursor && err instanceof ApiError && err.status === 409) { props.reload(); return; }
      setPages(p => ({ ...p, [key]: { ...p[key], loading: false, error: errorText(err, "Could not load thread.") } }));
    } finally { if (active === generation.current) inFlight.current.delete(key); }
  }
  useEffect(() => {
    void load([]);
    return () => { generation.current++; inFlight.current.clear(); };
    // The parent keys the tree by the complete request and publication.
  }, [client]);

  function toggle(path: ThreadPathSegment[]) {
    const id = JSON.stringify(path);
    const next = new Set(expanded);
    if (next.has(id)) next.delete(id);
    else { next.add(id); if (!pages[id]?.data) void load(path); }
    setExpanded(next);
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
      case " ": if (file && !props.busy && !event.repeat) props.onToggle(file.file_id); break;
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
      const next = [...path, { key: node.key, value: node.value, set_id: node.set_id }];
      const id = JSON.stringify(next);
      return id === target || (expanded.has(id) && treeContains(next, target));
    });
  }
  const activeFocus = treeContains([], focused) ? focused : null;
  function renderPage(path: ThreadPathSegment[], ancestors: MemberExpr[]): ReactNode {
    const key = JSON.stringify(path);
    const page = pages[key];
    const data = page?.data;
    return <>
      {data?.branches.map((node, index) => {
        const next = [...path, { key: node.key, value: node.value, set_id: node.set_id }];
        const id = JSON.stringify(next);
        const label = bucketLabel(node.key, node);
        const open = expanded.has(id);
        const predicates = node.predicate ? [...ancestors, node.predicate] : ancestors;
        const predicate: MemberExpr = predicates.length === 1 ? predicates[0] : { node: "and", value: predicates };
        const setId = next.find(segment => segment.set_id !== null)?.set_id;
        return <div role="treeitem" aria-label={label} aria-level={next.length} aria-expanded={open}
          tabIndex={activeFocus === id || (!activeFocus && !path.length && !index) ? 0 : -1} key={id}
          onFocus={e => { if (e.target.closest('[role="treeitem"]') === e.currentTarget) setFocused(id); }}
          onKeyDown={e => navigate(e, next)}>
          <div className="thread-line">
            <button aria-label={(open ? "Collapse " : "Expand ") + label} onClick={() => toggle(next)}>{open ? "▾" : "▸"} {label}</button>
            <span className="item-count">{node.file_count.toLocaleString()} files</span><span>{formatBytes(node.total_known_bytes)}</span>
            <span>{node.latest_post_date_utc === null ? "Unknown date" : new Date(node.latest_post_date_utc * 1000).toLocaleDateString()}</span>
            {node.predicate && <CategoryActions {...props} scope={setId ? { scope: "set", value: setId } : request.scope}
              extraScope={next.filter(s => !s.set_id).length > predicates.length ? "thread levels without a file predicate" :
                setId && request.scope.scope !== "followed_groups" ? "the outer browse scope beyond this set" : undefined}
              policyScopeNote={setId ? "The rule also includes matching files outside this set." : undefined}
              contentType={request.content_type} predicates={[predicate]} label={label} />}
            {node.set_id && <button onClick={() => props.onInspectSet(node.set_id!)}>Inspect Set</button>}
          </div>
          {open && <div role="group">{renderPage(next, predicates)}</div>}
        </div>;
      })}
      {data?.files.map((file, fileIndex) => {
        const name = fileName(file);
        const id = JSON.stringify([key, file.file_id]);
        return <div role="treeitem" className="thread-line" aria-label={name} aria-level={path.length + 1}
          aria-selected={props.selected.includes(file.file_id)}
          tabIndex={activeFocus === id || (!activeFocus && !path.length && !data.branches.length && !fileIndex) ? 0 : -1} key={id}
          onFocus={() => { setFocused(id); props.onActiveItem?.(file); }} onKeyDown={e => navigate(e, path, file, data.files)}>
          <input type="checkbox" disabled={props.busy} aria-label={"Select " + name} checked={props.selected.includes(file.file_id)} onChange={() => props.onToggle(file.file_id)} />
          {file.content_type === "photos" ? <PhotoThumbnail client={client} file={file} width={40} /> : <FileTypeIcon file={file} showIcons={props.showFileTypeIcons ?? true} />}
          <button onClick={() => props.onPreview(file, data.files)}>{name}</button><CompletenessBadge file={file} />
          <span>{file.known_bytes === null ? "Unknown size" : formatBytes(file.known_bytes)}</span>
          <span>{file.post_date_utc === null ? "Unknown date" : relativeAge(file.post_date_utc)}</span>
          <button aria-label={"Details for " + name} onClick={() => props.onInspect(file)}>Details</button>
        </div>;
      })}
      {page?.error ? <div role="alert">{page.error} <button onClick={() => load(path, data?.next_cursor)}>Retry</button></div>
        : page?.loading ? <span role="status">Loading thread…</span>
        : data?.next_cursor ? <LoadMore auto={request.page_size === UNLIMITED} onLoad={() => load(path, data.next_cursor)}>Load more…</LoadMore>
        : data && !data.branches.length && !data.files.length && <span>No matching files.</span>}
    </>;
  }
  return <div ref={root} role="tree" aria-label="Threaded files" aria-multiselectable="true">{renderPage([], [])}</div>;
}
