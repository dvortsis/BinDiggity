import type { QueryAst, ThreadDownload, ThreadLevelSpec, DecimalId, ThreadBranchNodeDto, ThreadFileItemDto, ThreadNodesResponse, ThreadPathSegment } from "../contracts";

/** What was read of one branch. `loading` says that more of it is on the way. */
export interface TreePage { data?: ThreadNodesResponse; error?: string; loading?: boolean }
export type TreePages = Record<string, TreePage>;

export const segment = ({ key, value, set_id }: ThreadBranchNodeDto): ThreadPathSegment => ({ key, value, set_id });
export const pathKey = (path: readonly ThreadPathSegment[]) => JSON.stringify(path);

export type ThreadOrigin = Pick<ThreadDownload["starts"][number], "at" | "label">;

export function threadDownload(ast: QueryAst, levels: readonly ThreadLevelSpec[], ids: readonly DecimalId[], origins: ReadonlyMap<DecimalId, ThreadOrigin>): ThreadDownload {
  const starts = new Map<ThreadOrigin, DecimalId[]>();
  const root = { at: levels.length - 1, label: null };
  for (const id of ids) {
    const origin = origins.get(id) ?? root;
    if (!starts.has(origin)) starts.set(origin, []);
    starts.get(origin)!.push(id);
  }
  const { scope, evaluated_at_utc_secs, timezone_offset_secs } = ast;
  return { scope, evaluated_at_utc_secs, timezone_offset_secs, levels: levels.map(level => level.key),
    starts: [...starts].map(([origin, files]) => ({ ...origin, files })) };
}

interface Place { id: string; level: number; /** The place in its branch, from zero. */ index: number; size: number; parent: BranchRow | null }
export interface BranchRow extends Place { kind: "branch"; path: ThreadPathSegment[]; node: ThreadBranchNodeDto; open: boolean; /** Only the newest files are counted so far. */ growing: boolean }
export interface FileRow extends Place { kind: "file"; file: ThreadFileItemDto; data: ThreadNodesResponse }
interface Note { id: string; level: number; path: ThreadPathSegment[] }
export type TreeRow = BranchRow | FileRow
  /** Stands for a row that is not read yet. `cursor` is where it can be read from. */
  | Note & { kind: "waiting"; first: boolean; cursor: string | null }
  | Note & { kind: "more"; cursor: string; loading: boolean }
  | Note & { kind: "error"; text: string; cursor: string | null }
  | Note & { kind: "empty" };

/** Rows that wait below the ones that are read. More would only make the scroll bar shorter. */
const MOST_WAITING = 400;
/** Rows that stand for the inside of a branch before anything of it is read. */
const FIRST_WAITING = 12;
const ids = new WeakMap<ThreadBranchNodeDto, string>();
/** The key of a branch. Making it takes long enough to matter in a list of thousands. */
export function branchId(path: readonly ThreadPathSegment[], node: ThreadBranchNodeDto): string {
  let id = ids.get(node);
  if (id === undefined) ids.set(node, id = pathKey([...path, segment(node)]));
  return id;
}
const fileRowId = (key: string, id: DecimalId) => JSON.stringify([key, id]);

/** The tree as one list of rows, in the order in which it is read. `endless` lists have no button for more. */
export function treeRows(pages: TreePages, expanded: ReadonlySet<string>, endless: boolean): TreeRow[] {
  const rows: TreeRow[] = [];
  function add(path: ThreadPathSegment[], key: string, parent: BranchRow | null) {
    const page = pages[key], data = page?.data, level = path.length + 1;
    const wait = (count: number, cursor: string | null) => {
      for (let i = 0; i < count; i++) rows.push({ kind: "waiting", id: key + "#" + i, level, path, first: i === 0, cursor });
    };
    const shown = data ? data.branches.length + data.files.length : 0;
    if (data) {
      const size = Math.max(data.total_distinct, shown), growing = !!data.pending && data.kind === "branches";
      data.branches.forEach((node, index) => {
        const id = branchId(path, node);
        const row: BranchRow = { kind: "branch", id, level, index, size, parent, path: [...path, segment(node)], node, open: expanded.has(id), growing };
        rows.push(row);
        if (row.open) add(row.path, id, row);
      });
      data.files.forEach((file, index) => rows.push({ kind: "file", id: fileRowId(key, file.file_id), level, index, size, parent, file, data }));
    }
    const cursor = data?.next_cursor ?? null;
    if (page?.error) rows.push({ kind: "error", id: key + "!", level, path, text: page.error, cursor });
    else if (!data) wait(Math.min(FIRST_WAITING, parent?.node.file_count ?? FIRST_WAITING), null);
    else if (cursor && !endless) rows.push({ kind: "more", id: key + "+", level, path, cursor, loading: !!page.loading });
    else if (cursor) wait(Math.min(MOST_WAITING, Math.max(3, data.total_distinct - shown)), cursor);
    // The other branches follow as soon as all files are counted.
    else if (data.pending && data.kind === "branches") wait(FIRST_WAITING, null);
    else if (!shown) rows.push({ kind: "empty", id: key + "0", level, path });
  }
  add([], "[]", null);
  return rows;
}

/** The keys of the branches whose inside is on screen: they are open, and so is every branch around them. */
export function openPages(pages: TreePages, expanded: ReadonlySet<string>): Set<string> {
  const open = new Set<string>();
  function add(path: ThreadPathSegment[], key: string) {
    open.add(key);
    for (const node of pages[key]?.data?.branches ?? []) {
      const id = branchId(path, node);
      if (expanded.has(id)) add([...path, segment(node)], id);
    }
  }
  add([], "[]");
  return open;
}

const branchKey = (node: ThreadBranchNodeDto) => JSON.stringify([node.value, node.set_id]);

/** Adds the next part. The catalog can have grown since the first one, so a row can come twice. */
export function appendNodes(shown: ThreadNodesResponse, next: ThreadNodesResponse): ThreadNodesResponse {
  const branches = new Set(shown.branches.map(branchKey)), files = new Set(shown.files.map(file => file.file_id));
  return { ...shown, next_cursor: next.next_cursor, total_distinct: next.kind === "branches" ? next.total_distinct : shown.total_distinct,
    branches: [...shown.branches, ...next.branches.filter(node => !branches.has(branchKey(node)))],
    files: [...shown.files, ...next.files.filter(file => !files.has(file.file_id))] };
}

/**
 * Puts new counts into the branches on screen without moving any of them. `fresh` is the first part of the same list,
 * read again. While the next part is under way (`reading`), the place where it begins stays. New branches wait at the end until the reader is back at the top, where the list takes on its new order.
 */
export function updateNodes(shown: ThreadNodesResponse, fresh: ThreadNodesResponse, reading: boolean): { data: ThreadNodesResponse; moved: boolean } {
  const { total_distinct, total_is_exact, pending, sizes_pending, meta } = fresh;
  const counts = { total_distinct, total_is_exact, pending, sizes_pending, meta };
  if (shown.kind === "files" || fresh.kind === "files") {
    const same = fresh.files.length > 0 && shown.files[0]?.file_id === fresh.files[0].file_id;
    return { data: { ...shown, ...counts }, moved: !same };
  }
  const now = new Map(fresh.branches.map(node => [branchKey(node), node]));
  const complete = !fresh.next_cursor && !fresh.pending;
  const branches: ThreadBranchNodeDto[] = [];
  let moved = false;
  for (const old of shown.branches) {
    const key = branchKey(old), node = now.get(key);
    // A branch that is not in this part has moved down, unless this is the whole list.
    if (!node && complete) continue;
    moved ||= branchKey(fresh.branches[branches.length] ?? old) !== key;
    branches.push(node ?? old);
    now.delete(key);
  }
  moved ||= now.size > 0;
  const covers = !reading && fresh.branches.length >= shown.branches.length || (complete && !reading);
  return { data: { ...shown, ...counts, branches: [...branches, ...now.values()], next_cursor: covers ? fresh.next_cursor : shown.next_cursor }, moved };
}
