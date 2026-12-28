import type { ApiClient } from "../api";
import { MEDIA_GROUP_KEYS, type AttributeKey, type ContentType, type DecimalId, type GroupHeadingDto, type GroupedListOptions, type MediaGroupKey, type QueryResponse,
  type ThreadGroupKey, type ThreadLevelSpec, type ThreadPathSegment, type ThreadSortBy } from "../contracts";
import type { BrowseQuery } from "./BrowseQueryControls";
import { formatDay, senderName } from "./format";
import { formatMediaValue, MEDIA_GROUP_LABELS, mediaGroupsFor } from "./mediaFields";

/** A group that the list is limited to, with the name that the user saw. */
export interface WithinGroup extends ThreadPathSegment { label: string }

/** What files can be grouped by, in the order of the menu. */
export const GROUP_LABELS: Record<ThreadGroupKey, string> = {
  sender: "Sender", subject_pattern: "Subject up to number", subject_start: "Subject, first two words", file_pattern: "File pattern", set_number: "Set number", release_set: "Sequence", date_day: "Date", date_month: "Month",
  group_name: "Newsgroup", extension: "Extension", size_bucket: "Size", age_bucket: "Age", completeness: "Completeness",
  availability: "Availability", set_tag: "Set tag", content_type: "File type", ...MEDIA_GROUP_LABELS,
};
const mediaKeys: readonly string[] = MEDIA_GROUP_KEYS;

export function groupKeysFor(type: ContentType): ThreadGroupKey[] {
  const media: readonly string[] = mediaGroupsFor(type);
  // Browse shows one file type at a time.
  return (Object.keys(GROUP_LABELS) as ThreadGroupKey[]).filter(key => key !== "content_type" && (!mediaKeys.includes(key) || media.includes(key)));
}

export const GROUP_ORDERS: { id: string; label: string; sort_by: ThreadSortBy; direction: "asc" | "desc" }[] = [
  { id: "most", label: "Most files first", sort_by: "count", direction: "desc" },
  { id: "fewest", label: "Fewest files first", sort_by: "count", direction: "asc" },
  { id: "name", label: "By name, A–Z", sort_by: "label", direction: "asc" },
  { id: "name_down", label: "By name, Z–A", sort_by: "label", direction: "desc" },
  { id: "newest", label: "Newest file first", sort_by: "latest_date", direction: "desc" },
  { id: "oldest", label: "Oldest file first", sort_by: "latest_date", direction: "asc" },
  { id: "largest", label: "Largest total size first", sort_by: "total_bytes", direction: "desc" },
  { id: "smallest", label: "Smallest total size first", sort_by: "total_bytes", direction: "asc" },
];
export const orderOf = (level: ThreadLevelSpec) => GROUP_ORDERS.find(o => o.sort_by === level.sort_by && o.direction === level.direction)?.id ?? "newest";
export function withOrder(level: ThreadLevelSpec, id: string): ThreadLevelSpec {
  const { sort_by, direction } = GROUP_ORDERS.find(order => order.id === id)!;
  return { ...level, sort_by, direction };
}

/** Values that have an order of their own keep it. */
export function levelFor(key: ThreadGroupKey): ThreadLevelSpec {
  if (key === "size_bucket" || key === "age_bucket" || key === "extension") return { key, sort_by: "label", direction: "asc" };
  if (key === "date_day" || key === "date_month") return { key, sort_by: "label", direction: "desc" };
  return { key, sort_by: "latest_date", direction: "desc" };
}

/** Another attribute in the place of `old`. An order that the user chose stays. */
export function levelInstead(old: ThreadLevelSpec | undefined, key: ThreadGroupKey): ThreadLevelSpec {
  const level = levelFor(key);
  return old && orderOf(old) !== orderOf(levelFor(old.key)) ? { ...level, sort_by: old.sort_by, direction: old.direction } : level;
}

/** The orders in which the catalog keeps the files of a type. In any other one it has to put them first, which can take long. */
const KEPT_ORDERS: readonly AttributeKey[] = ["size_bytes", "filename", "subject", "sender", "extension"];
export function isKeptOrder({ sort_keys: [first, ...rest], content_type }: BrowseQuery["ast"]): boolean {
  return !first || (!rest.length && (first.field === "post_date_utc" || (content_type !== "unidentified" && KEPT_ORDERS.includes(first.field))));
}
/** Whether the server makes the whole list before it gives a part of it: in groups, limited to some, or in an order of its own. */
export function isGrouped({ ast, levels, within }: BrowseQuery): boolean {
  return ast.projection === "files" && !!(levels?.length || within?.length || !isKeptOrder(ast));
}
export const segments = (within: readonly WithinGroup[] | undefined): ThreadPathSegment[] => (within ?? []).map(({ key, value, set_id }) => ({ key, value, set_id }));

/** Which groups are closed: all or none, except those named here. */
export interface Folds { closed: boolean; toggled: string[][] }
export const NO_FOLDS: Folds = { closed: false, toggled: [] };
export const samePath = (a: readonly string[], b: readonly string[]) => a.length === b.length && a.every((part, i) => part === b[i]);
export function toggleFold({ closed, toggled }: Folds, path: string[]): Folds {
  const rest = toggled.filter(other => !samePath(other, path));
  return { closed, toggled: rest.length < toggled.length ? rest : [...toggled, path] };
}

export function groupedOptions({ ast, levels = [], within }: BrowseQuery, folds: Folds = NO_FOLDS): GroupedListOptions {
  return { levels, within: segments(within), evaluated_at_utc_secs: ast.evaluated_at_utc_secs, timezone_offset_secs: ast.timezone_offset_secs, ...folds };
}

/** Groups by these can hold files with several values, or are no single value. */
const NOT_ONE_VALUE: readonly ThreadGroupKey[] = ["group_name", "set_tag", "release_set"];
/** Every file of a group, also those that are not on the page. `headings` are those of the list that names the group. */
export function filesOfGroup(client: ApiClient, query: BrowseQuery, path: string[], headings: readonly GroupHeadingDto[] = []): Promise<DecimalId[]> {
  const around = path.map((_, i) => headings.find(heading => samePath(heading.path, path.slice(0, i + 1))));
  // The server finds the files with a value at once. For any other group it has to group the whole list first.
  if (path.length && around.every(heading => heading && !heading.single && !NOT_ONE_VALUE.includes(heading.key)))
    return client.queryGroupedFiles({ ast: query.ast, search_phrase: query.phrase, branch: query.branch }, { ...groupedOptions(query), levels: [],
      within: [...segments(query.within), ...around.map(heading => ({ key: heading!.key, value: heading!.value, set_id: heading!.set_id }))] }, []);
  return client.queryGroupedFiles({ ast: query.ast, search_phrase: query.phrase, branch: query.branch }, groupedOptions(query), path);
}

/** Limits the list to a group, in place of another group of the same kind. */
export function withinGroup(query: BrowseQuery, group: WithinGroup): BrowseQuery {
  return { ...query, ast: { ...query.ast, projection: "files" }, levels: (query.levels ?? []).filter(level => level.key !== group.key),
    within: [...(query.within ?? []).filter(other => other.key !== group.key), group] };
}

/** A value as people read it. The server names days, senders and measurements as they are stored. */
export function groupValueLabel(key: string, value: string | null, label: string): string {
  if (value === null) return label;
  if (key === "sender") return senderName(label);
  if (mediaKeys.includes(key)) return formatMediaValue(key as MediaGroupKey, label);
  const day = /^(\d{4})-(\d\d)(?:-(\d\d))?$/.exec(value);
  if (key === "date_day" && day) return formatDay(new Date(Number(day[1]), Number(day[2]) - 1, Number(day[3])).getTime() / 1000);
  if (key === "date_month" && day) return new Date(Number(day[1]), Number(day[2]) - 1, 1).toLocaleDateString(undefined, { month: "long", year: "numeric" });
  return label;
}
export const headingLabel = (heading: GroupHeadingDto) => groupValueLabel(heading.key, heading.single ? null : heading.value, heading.label);

/** Shows a group closed at once. Opening one needs its files from the server. */
export function closeGroup(result: QueryResponse, path: string[]): QueryResponse {
  const headings = result.headings ?? [];
  const start = headings.findIndex(heading => samePath(heading.path, path));
  if (start < 0) return result;
  let end = start + 1;
  while (end < headings.length && headings[end].path.length > path.length) end++;
  const from = headings[start].at, until = end < headings.length ? headings[end].at : result.items.length;
  return { ...result, items: [...result.items.slice(0, from), ...result.items.slice(until)],
    headings: [...headings.slice(0, start), { ...headings[start], closed: true }, ...headings.slice(end).map(heading => ({ ...heading, at: heading.at - (until - from) }))] };
}

/** Adds the headings of the next part of a list whose first part has `items` files. */
export function appendHeadings(shown: readonly GroupHeadingDto[], next: readonly GroupHeadingDto[], items: number, itemAt: (index: number) => number): GroupHeadingDto[] {
  // The part begins inside groups that have their headings already.
  const known = (heading: GroupHeadingDto) => heading.continued && shown.some(other => samePath(other.path, heading.path));
  return [...shown, ...next.filter(heading => !known(heading)).map(heading => ({ ...heading, at: items + itemAt(heading.at) }))];
}

/** New counts for the groups on screen, which stay where they are. */
export function recount(shown: readonly GroupHeadingDto[], fresh: readonly GroupHeadingDto[]): GroupHeadingDto[] {
  return shown.map(heading => {
    const now = fresh.find(other => samePath(other.path, heading.path));
    return now ? { ...now, at: heading.at, closed: heading.closed, continued: heading.continued } : heading;
  });
}
