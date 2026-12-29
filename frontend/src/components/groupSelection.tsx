import { useLayoutEffect, useRef } from "react";
import type { ApiClient } from "../api";
import type { ContentType, DecimalId, GroupHeadingDto, QueryResponse, ThreadPathSegment } from "../contracts";
import { catalogQuery } from "./clutter";
import { contentTypes, type BrowseQuery } from "./BrowseQueryControls";
import { segments } from "./grouping";
import { off } from "./tip";

/** How much of a group is selected. */
export type Mark = "all" | "some" | "none";
export function markOf(ids: readonly DecimalId[], selected: ReadonlySet<DecimalId>): Mark {
  let count = 0;
  for (const id of ids) if (selected.has(id)) count++;
  return count === 0 ? "none" : count === ids.length ? "all" : "some";
}

/** The files of the groups that were selected or cleared as a whole, by the path of the group. */
export type KnownGroups = Map<string, readonly DecimalId[]>;
const remembered = new WeakMap<ApiClient, { scope: string; groups: KnownGroups }>();
/** Outlives the list, because a selection does too. Another query or grouping starts anew. */
export function knownGroups(client: ApiClient, scope: string): KnownGroups {
  const last = remembered.get(client);
  if (last?.scope === scope) return last.groups;
  const groups: KnownGroups = new Map();
  remembered.set(client, { scope, groups });
  return groups;
}
/** Files can have arrived since the files of the group were read. */
export function knownMark(ids: readonly DecimalId[], file_count: number, selected: ReadonlySet<DecimalId>): Mark {
  const mark = markOf(ids, selected);
  return mark === "all" && ids.length < file_count ? "some" : mark;
}
/** What the parts of a group say about the whole of it. */
export function joinMarks(parts: readonly Mark[], complete: boolean): Mark {
  if (parts.every(mark => mark === "none")) return "none";
  return complete && parts.every(mark => mark === "all") ? "all" : "some";
}
/** The files of a known group that nothing on the screen accounts for. They are in the groups inside it that are not loaded. */
export interface Rest { mark: Mark; count: number }
export function restOf(files: readonly DecimalId[], located: Iterable<readonly DecimalId[]>, selected: ReadonlySet<DecimalId>): Rest {
  const seen = new Set<DecimalId>();
  for (const ids of located) for (const id of ids) seen.add(id);
  const left = files.filter(id => !seen.has(id));
  return { mark: markOf(left, selected), count: left.length };
}
/** The mark of a group of which only `parts` are loaded, with `loaded` files, inside a known group that leaves `rest`. */
export function partlyLoaded(parts: readonly Mark[], loaded: number, file_count: number, rest: Rest | undefined): Mark {
  if (!rest) return joinMarks(parts, false);
  return joinMarks([...parts, rest.mark], loaded + rest.count >= file_count);
}

export const headingKey = (heading: GroupHeadingDto) => JSON.stringify(heading.path);
/** The files of a group that are in the list. A closed group shows none, and a page can end inside a group. */
export function shownFiles({ items, headings = [] }: QueryResponse, index: number): DecimalId[] {
  const { at, path, closed } = headings[index];
  if (closed) return [];
  let next = index + 1;
  while (next < headings.length && headings[next].path.length > path.length) next++;
  return items.slice(at, headings[next]?.at).flatMap(row => "file_id" in row ? [row.file_id] : []);
}

/** The marks of all groups of a list, by `headingKey`. */
export function headingMarks(result: QueryResponse, selected: ReadonlySet<DecimalId>, known: KnownGroups): Map<string, Mark> {
  const headings = result.headings ?? [], marks = new Map<string, Mark>();
  const single = (index: number, rest?: Rest): Mark => {
    const { file_count } = headings[index], files = known.get(headingKey(headings[index]));
    const shown = shownFiles(result, index), mark = markOf(shown, selected);
    if (shown.length >= file_count) return mark;
    return files ? knownMark(files, file_count, selected) : partlyLoaded(shown.length ? [mark] : [], shown.length, file_count, rest);
  };
  for (let index = 0; index < headings.length;) {
    const outer = headings[index], files = known.get(headingKey(outer));
    const inside: number[] = [];
    while (headings[index + inside.length + 1]?.path.length > outer.path.length) inside.push(index + inside.length + 1);
    const rest = files && inside.length ? restOf(files, [shownFiles(result, index), ...inside.map(i => known.get(headingKey(headings[i])) ?? [])], selected) : undefined;
    const parts = inside.map(i => single(i, rest));
    inside.forEach((i, at) => marks.set(headingKey(headings[i]), parts[at]));
    const counted = inside.reduce((sum, i) => sum + headings[i].file_count, 0);
    marks.set(headingKey(outer), !inside.length ? single(index) : files ? knownMark(files, outer.file_count, selected) : joinMarks(parts, counted >= outer.file_count));
    index += inside.length + 1;
  }
  return marks;
}

/** Every file of a branch of the threaded view, also those that are not loaded. */
export async function filesOfBranch(client: ApiClient, query: BrowseQuery, type: ContentType | null, path: readonly ThreadPathSegment[]): Promise<DecimalId[]> {
  const request = catalogQuery(query);
  const { ast } = request;
  const { within } = query;
  // The server lists one type of file at a time.
  const named = path.find(part => part.key === "content_type")?.value;
  const types = type ? [type] : contentTypes.filter(one => !named || one === named);
  const lists = await Promise.all(types.map(content_type => client.queryGroupedFiles(
    { ...request, ast: { ...ast, content_type, projection: "files", set_gate: null } },
    { levels: [], within: [...segments(within), ...path], evaluated_at_utc_secs: ast.evaluated_at_utc_secs,
      timezone_offset_secs: ast.timezone_offset_secs, closed: false, toggled: [] }, [])));
  return [...new Set(lists.flat())];
}

/** A checkbox for several files at once. */
export function MarkBox({ mark, label, title = label, disabled, why, onChange }: {
  mark: Mark; label: string; title?: string; disabled?: boolean; /** Why it is off. */ why?: string | false; onChange: (on: boolean) => void;
}) {
  const input = useRef<HTMLInputElement>(null);
  useLayoutEffect(() => { if (input.current) input.current.indeterminate = mark === "some"; }, [mark]);
  return <input type="checkbox" ref={input} aria-label={label} title={title} disabled={disabled} {...off(why)} checked={mark === "all"} onChange={e => onChange(e.target.checked)} />;
}
