import type { ContentType, DecimalId, GroupHeadingDto, MemberExpr, Presentation, QueryScope, ThreadPathSegment } from "../contracts";
import type { WorkspaceSection } from "./AppShell";
import type { BrowseQuery } from "./BrowseQueryControls";
import type { MenuAction, Submenu } from "./contextMenu";
import { headingLabel, samePath, type WithinGroup } from "./grouping";
import { ExternalIcon, GalleryIcon, GridIcon } from "./Icons";

/** One value that all files of a part share. Without a filter that names it, the server limits the list to it. */
export interface PartStep extends ThreadPathSegment { label: string; predicate: MemberExpr | null }
/** Some files of a list that can be shown on a page of their own: a group, a set, or everything from one sender. */
export interface Part {
  title: string;
  /** From the outside in. */
  steps?: readonly PartStep[];
  expr?: MemberExpr;
  set?: DecimalId;
  /** The row that stands for it. It has the focus again when the reader comes back. */
  row?: string;
  /** It can hold files of every type. */
  mixed?: boolean;
}
/** The page of a part, kept in its query. */
export interface OpenedPart extends Pick<Part, "title" | "row" | "mixed"> {
  /** The groups around it, by name. */
  around: string[];
  /** What makes up the part. Clearing the filters keeps it. */
  scope: QueryScope;
  within: WithinGroup[];
  parts: MemberExpr[];
  /** What was on screen before. */
  from: { query: BrowseQuery; view: Presentation; section: WorkspaceSection };
}
export type OpenPart = (part: Part, view: "grid" | "gallery", siblings?: readonly Part[]) => void;
export type OpenPartInNewTab = (part: Part, view?: "grid" | "gallery", siblings?: readonly Part[]) => void;

export const partsOf = (expr: MemberExpr | null | undefined): readonly MemberExpr[] => expr?.node === "and" ? expr.value : expr ? [expr] : [];
const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);
const added = <T>(list: readonly T[], more: readonly T[], equal: (a: T, b: T) => boolean = same) =>
  [...list, ...more.filter((one, at) => ![...list, ...more.slice(0, at)].some(other => equal(one, other)))];
export function allOf(parts: readonly MemberExpr[]): MemberExpr | null {
  // A list of its own keeps a single "and" filter in one piece.
  return !parts.length ? null : parts.length === 1 && parts[0].node !== "and" ? parts[0] : { node: "and", value: [...parts] };
}
const sameGroup = (a: WithinGroup, b: WithinGroup) => a.key === b.key && a.value === b.value && a.set_id === b.set_id;
const isType = (value: string | null): value is ContentType => value === "photos" || value === "videos" || value === "archives" || value === "nzb" || value === "unidentified";

/** The query for the page of a part. The filters of the list it comes from still apply. */
export function openedQuery(query: BrowseQuery, part: Part, from: OpenedPart["from"]): BrowseQuery {
  const { ast, opened: outer } = query;
  const steps = part.steps ?? [];
  // Every condition is added to those that are there, because each of them holds for the files that were counted.
  const exprs = [...steps.flatMap(step => step.key === "content_type" ? [] : partsOf(step.predicate)), ...partsOf(part.expr)];
  const groups = steps.filter(step => step.key !== "content_type" && !step.predicate).map(({ key, value, set_id, label }): WithinGroup => ({ key, value, set_id, label }));
  const type = steps.find(step => step.key === "content_type")?.value ?? null;
  const scope: QueryScope = part.set === undefined ? ast.scope : { scope: "set", value: part.set };
  // The threaded view and a set show files that no filter on sets applies to.
  const wholeSets = part.set !== undefined || from.view === "threaded" || ast.projection === "sets";
  return { ...query, levels: [], within: added(query.within ?? [], groups, sameGroup),
    ast: { ...ast, scope, projection: "files", content_type: isType(type) ? type : ast.content_type, member_selector: allOf(added(partsOf(ast.member_selector), exprs)),
      ...(wholeSets && { set_gate: null, include_singletons_in_sets: true }) },
    opened: { title: part.title, row: part.row, mixed: part.mixed && !isType(type), around: steps.slice(0, -1).map(step => step.label), scope, from,
      within: added(outer?.within ?? [], groups, sameGroup), parts: added(outer?.parts ?? [], exprs) } };
}

/** The pages that are open on top of each other, the first one first. */
export function openedPath(query: BrowseQuery): OpenedPart[] {
  const path: OpenedPart[] = [];
  for (let { opened } = query; opened; opened = opened.from.query.opened) path.unshift(opened);
  return path;
}
export const isPinned = (opened: OpenedPart | undefined, part: MemberExpr) => !!opened?.parts.some(other => same(other, part));
/** Whether a part holds the files of a single sender. */
export const isOneSender = (part: MemberExpr) => part.node === "leaf" && part.value.op === "eq" && part.value.field === "sender";
export const isPinnedGroup = (opened: OpenedPart | undefined, group: WithinGroup) => !!opened?.within.some(other => sameGroup(other, group));

export const headingRow = (heading: GroupHeadingDto) => "group:" + JSON.stringify(heading.path);
const partOfHeading = (heading: GroupHeadingDto, around: readonly GroupHeadingDto[]): Part => ({ title: headingLabel(heading), row: headingRow(heading),
  steps: [...around, heading].map(group => ({ key: group.key, value: group.value, set_id: group.set_id, predicate: group.predicate, label: headingLabel(group) })) });
const groupsAround = (heading: GroupHeadingDto, headings: readonly GroupHeadingDto[]) =>
  headings.filter(other => other.path.length < heading.path.length && samePath(other.path, heading.path.slice(0, other.path.length)));
/** The group under a heading and those beside it, or null for files that share nothing. */
export function headingPart(heading: GroupHeadingDto, headings: readonly GroupHeadingDto[]): { part: Part; siblings: Part[] } | null {
  if (heading.single) return null;
  const around = groupsAround(heading, headings), outer = heading.path.slice(0, -1);
  const seen = new Set<string>();
  const beside = headings.filter(other => !other.single && other.path.length === heading.path.length && samePath(other.path.slice(0, -1), outer) &&
    !seen.has(headingRow(other)) && !!seen.add(headingRow(other)));
  return { part: partOfHeading(heading, around), siblings: beside.map(other => partOfHeading(other, around)) };
}
/** The groups that hold the file at this place of a grouped list, the closest one first. */
export function partsAround(at: number, headings: readonly GroupHeadingDto[]): Part[] {
  const before = headings.filter(heading => heading.at <= at), closest = before.at(-1);
  return closest ? [...groupsAround(closest, before), closest].filter(heading => !heading.single).map(heading => partOfHeading(heading, groupsAround(heading, before))).reverse() : [];
}

const VIEWS = [{ view: "grid", label: "Open in grid view", icon: GridIcon }, { view: "gallery", label: "Open in gallery view", icon: GalleryIcon }] as const;
/** The menu entries that show a part on a page of its own. */
export function openEntries(open: OpenPart | undefined, part: Part, siblings?: readonly Part[], openInNewTab?: OpenPartInNewTab): MenuAction[] {
  return [
    ...(openInNewTab ? [{ label: "Open in new tab", icon: ExternalIcon, run: () => openInNewTab(part, "grid", siblings) }] : []),
    ...(open ? VIEWS.map(({ view, label, icon }) => ({ label, icon, run: () => open(part, view, siblings) })) : []),
  ];
}
/** The same for a file, which is part of several. Each choice says what it opens. */
export function openChoices(open: OpenPart | undefined, choices: readonly { label: string; part: Part }[], openInNewTab?: OpenPartInNewTab): Submenu[] {
  if (!choices.length) return [];
  return [
    ...(openInNewTab ? [{ label: "Open in new tab", icon: ExternalIcon, entries: choices.map(({ label, part }) => ({ label, run: () => openInNewTab(part, "grid") })) }] : []),
    ...(open ? VIEWS.map(({ view, label, icon }) => ({ label, icon, entries: choices.map(({ label, part }) => ({ label, run: () => open(part, view) })) })) : []),
  ];
}
