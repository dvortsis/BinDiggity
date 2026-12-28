import type { ComponentType } from "react";

/**
 * A rule as the builder shows it: parts that can be moved, in groups. It holds no names of your app. What a part can be
 * about comes from your own table of fields, see `RuleField`.
 */
export type Op = "is" | "is_not" | "contains" | "not_contains" | "at_least" | "at_most" | "known" | "unknown";
/** Several values stand for any one of them. `draft` is typed and not yet a value of its own, but counts as one. */
export interface Condition { id: number; kind: "condition"; field: string; op: Op; values: readonly string[]; draft: string; unit: number }
export type Match = "all" | "any" | "none";
export interface Group { id: number; kind: "group"; match: Match; children: readonly RuleNode[] }
export type RuleNode = Condition | Group;

export interface Suggested { value: string; label?: string; detail?: string }
/** Something that a rule can look at, such as a name, a size or a date. */
export interface RuleField {
  label: string;
  /** In the middle of a sentence. */
  noun: string;
  icon?: ComponentType<{ size?: number }>;
  input: "text" | "choice" | "number" | "date";
  /** The first one is for a new part. Without it, all that fit the input. */
  ops?: readonly Op[];
  /** The values of a "choice". */
  choices?: readonly (readonly [value: string, label: string])[];
  /** What a number can be entered in, and how much that is of what is stored. The first one is for a new part. */
  units?: readonly (readonly [label: string, factor: number])[];
  placeholder?: string;
  /** For the tooltip. */
  hint?: string;
  /** What to say when the value is missing: "Enter a part of the name." */
  missing?: string;
  /** Values that fit what is typed, from memory or from the server. */
  suggest?: (typed: string, signal: AbortSignal) => readonly Suggested[] | Promise<readonly Suggested[]>;
}
export type RuleFields = Readonly<Record<string, RuleField>>;

const OPS: Record<Op, string> = { is: "is", is_not: "is not", contains: "contains", not_contains: "does not contain", at_least: "is at least", at_most: "is at most", known: "is known", unknown: "is not known" };
const DATE_OPS: Partial<Record<Op, string>> = { at_least: "is on or after", at_most: "is on or before" };
const USUAL: Record<RuleField["input"], readonly Op[]> = { text: ["contains", "not_contains", "is", "is_not", "known", "unknown"], choice: ["is", "is_not"], number: ["at_least", "at_most"], date: ["at_least", "at_most"] };
export const opLabel = (info: RuleField, op: Op) => info.input === "date" ? DATE_OPS[op] ?? OPS[op] : OPS[op];
export const opsOf = (info: RuleField) => info.ops ?? USUAL[info.input];
/** Whether the condition takes a value at all. */
export const takesValue = (op: Op) => op !== "known" && op !== "unknown";
/** Whether several values can stand beside each other. */
export const takesMany = (op: Op) => takesValue(op) && op !== "at_least" && op !== "at_most";

export const MATCHES: Record<Match, { label: string; joint: string; help: string }> = {
  all: { label: "All of these", joint: "and", help: "Every part must fit" },
  any: { label: "Any of these", joint: "or", help: "At least one part must fit" },
  none: { label: "None of these", joint: "nor", help: "No part may fit" },
};

let last = 0;
/** Names a part while the page is open, so that it keeps its focus when it moves. */
export const nextId = () => ++last;
export const newGroup = (match: Match = "all", children: readonly RuleNode[] = []): Group => ({ id: nextId(), kind: "group", match, children });
export function newCondition(fields: RuleFields, field: string, patch: Partial<Omit<Condition, "id" | "kind" | "field">> = {}): Condition {
  return { id: nextId(), kind: "condition", field, op: opsOf(fields[field])[0], values: [], draft: "", unit: 0, ...patch };
}

// ---- Values ----

/** The values of a condition, with the one that is still being typed. */
export function valuesOf(condition: Condition): string[] {
  const typed = condition.draft.trim();
  return [...condition.values, ...(typed && !condition.values.includes(typed) ? [typed] : [])];
}
/** A day is its first millisecond, or its last one in "on or before". */
export function dayAt(text: string, end = false): number | null {
  const [, year, month, day] = /^(\d{4})-(\d\d)-(\d\d)$/.exec(text) ?? [];
  if (!day) return null;
  const at = new Date(Number(year), Number(month) - 1, Number(day) + Number(end)).getTime();
  return Number.isNaN(at) ? null : at - Number(end);
}
export function valueText(fields: RuleFields, { field, op, unit }: Condition, value: string): string {
  const info = fields[field];
  if (info.input === "date") { const at = dayAt(value); return at === null ? value : new Date(at).toLocaleDateString(undefined, { dateStyle: "medium" }); }
  if (info.input === "number") return `${Number(value).toLocaleString()} ${info.units?.[unit]?.[0] ?? ""}`.trim();
  const known = info.choices?.find(([id]) => id === value)?.[1];
  return info.input === "choice" && known ? known.toLowerCase() : op === "is" || op === "is_not" || op === "contains" || op === "not_contains" ? `“${value}”` : value;
}

export class RuleError extends Error {
  /** `id` is the part that has to change. */
  constructor(message: string, readonly id: number) { super(message); }
}
/** Throws a `RuleError` that says what is missing, and where. */
export function checkRule(fields: RuleFields, node: RuleNode, root = true): void {
  if (node.kind === "group") {
    if (!node.children.length) throw new RuleError(root ? "Add at least one part that says what the rule is about." : "This group is empty. Add a part, or remove the group.", node.id);
    for (const child of node.children) checkRule(fields, child, false);
    return;
  }
  const info = fields[node.field], values = valuesOf(node);
  if (!takesValue(node.op)) return;
  if (info.input === "date" && (!values[0] || dayAt(values[0]) === null)) throw new RuleError("Choose a day.", node.id);
  if (info.input === "number" && !values.every(value => value !== "" && Number(value) >= 0 && Number.isFinite(Number(value)))) throw new RuleError("Enter a number of 0 or more.", node.id);
  if (!values.length) throw new RuleError(info.missing ?? (info.choices ? "Choose at least one." : `Enter a ${info.noun}.`), node.id);
}

/**
 * Whether one thing fits. `read` gives the value of a field: a text, a number in the unit that is stored, a moment in
 * milliseconds, or null when it is not known. A server that finds the matches itself doesn't need this.
 */
export function fits(fields: RuleFields, node: RuleNode, read: (field: string) => string | number | null): boolean {
  if (node.kind === "group") {
    const { match, children } = node, one = (child: RuleNode) => fits(fields, child, read);
    return match === "all" ? children.every(one) : match === "any" ? children.some(one) : !children.some(one);
  }
  const { field, op, unit } = node, info = fields[field], value = read(field), values = valuesOf(node);
  if (op === "known" || op === "unknown") return (value === null || value === "") === (op === "unknown");
  if (value === null) return false;
  if (op === "at_least" || op === "at_most") {
    const bound = info.input === "date" ? dayAt(values[0] ?? "", op === "at_most") : Number(values[0]) * (info.units?.[unit]?.[1] ?? 1);
    return bound !== null && (op === "at_least" ? Number(value) >= bound : Number(value) <= bound);
  }
  const text = String(value).toLowerCase(), same = op === "is" || op === "is_not";
  const found = values.some(wanted => info.input === "number" ? Number(value) === Number(wanted) * (info.units?.[unit]?.[1] ?? 1) : same ? text === wanted.toLowerCase() : text.includes(wanted.toLowerCase()));
  return found === (op === "is" || op === "contains");
}

// ---- A rule in words ----

/** Pieces of a sentence. Those with `part` are what the reader chose. */
export type Words = readonly { text: string; part?: boolean }[];
/** To follow "items whose". */
export function wordsOf(fields: RuleFields, node: RuleNode, inside = false): Words {
  if (node.kind === "condition") {
    const info = fields[node.field], words = `${info.noun} ${opLabel(info, node.op)}`;
    if (!takesValue(node.op)) return [{ text: words, part: true }];
    const values = valuesOf(node).map(value => valueText(fields, node, value));
    return [{ text: `${words} ${values.length ? values.join(" or ") : "…"}`, part: true }];
  }
  const { match, children } = node;
  if (!children.length) return [{ text: match === "any" ? "values are nothing at all" : "values are anything" }];
  const list = children.flatMap((child, i): Words => [...(i ? [{ text: match === "all" ? " and " : " or " }] : []), ...wordsOf(fields, child, true)]);
  if (match === "none") return [{ text: "not (" }, ...list, { text: ")" }];
  return inside && children.length > 1 ? [{ text: "(" }, ...list, { text: ")" }] : list;
}
export const asText = (words: Words) => words.map(word => word.text).join("");
/** What a part is called when it is moved or removed. */
export const nameOf = (fields: RuleFields, node: RuleNode) => node.kind === "group" ? `group “${MATCHES[node.match].label.toLowerCase()}”` : asText(wordsOf(fields, node));

// ---- Changing the tree. Every function gives a new tree and leaves the old one as it is. ----

export interface Slot { group: number; index: number }
export function find(node: RuleNode, id: number): RuleNode | null {
  if (node.id === id) return node;
  if (node.kind === "group") for (const child of node.children) { const found = find(child, id); if (found) return found; }
  return null;
}
/** Where a part stands. Null for the outermost group. */
export function slotOf(root: Group, id: number): Slot | null {
  const index = root.children.findIndex(child => child.id === id);
  if (index >= 0) return { group: root.id, index };
  for (const child of root.children) { const found = child.kind === "group" && slotOf(child, id); if (found) return found; }
  return null;
}
/** Changes the inner groups first, so that what a change puts in is not changed again. */
const inGroups = (group: Group, change: (group: Group) => Group): Group => {
  const children = group.children.map(child => child.kind === "group" ? inGroups(child, change) : child);
  return change(children.some((child, i) => child !== group.children[i]) ? { ...group, children } : group);
};
export function update(root: Group, id: number, change: (node: RuleNode) => RuleNode): Group {
  if (root.id === id) return change(root) as Group;
  return inGroups(root, group => group.children.some(child => child.id === id) ? { ...group, children: group.children.map(child => child.id === id ? change(child) : child) } : group);
}
export function remove(root: Group, id: number): Group {
  return inGroups(root, group => group.children.some(child => child.id === id) ? { ...group, children: group.children.filter(child => child.id !== id) } : group);
}
export function insert(root: Group, node: RuleNode, { group, index }: Slot): Group {
  return inGroups(root, one => one.id === group ? { ...one, children: [...one.children.slice(0, index), node, ...one.children.slice(index)] } : one);
}
/** Moves a part to a slot as it is now, before the part has left its own place. Null when nothing would change. */
export function move(root: Group, id: number, to: Slot): Group | null {
  const node = find(root, id), from = slotOf(root, id);
  if (!node || !from || find(node, to.group)) return null;
  const same = from.group === to.group;
  if (same && (to.index === from.index || to.index === from.index + 1)) return null;
  return insert(remove(root, id), node, { group: to.group, index: to.index - Number(same && to.index > from.index) });
}
/** The next place up or down, into and out of the groups on the way. Null at either end. */
export function stepSlot(root: Group, id: number, by: -1 | 1): Slot | null {
  const from = slotOf(root, id);
  if (!from) return null;
  const { children } = find(root, from.group) as Group, beside = children[from.index + by];
  if (beside?.kind === "group") return { group: beside.id, index: by < 0 ? beside.children.length : 0 };
  if (beside) return { group: from.group, index: by < 0 ? from.index - 1 : from.index + 2 };
  const out = slotOf(root, from.group);
  return out && { group: out.group, index: out.index + Number(by > 0) };
}
/** Puts a part into a group of its own, in the same place. */
export const wrap = (root: Group, id: number, match: Match = "any") => update(root, id, node => newGroup(match, [node]));
/** Takes a group away and leaves its parts in its place. */
export function unwrap(root: Group, id: number): Group {
  return inGroups(root, group => group.children.some(child => child.id === id) ? { ...group, children: group.children.flatMap(child => child.id === id && child.kind === "group" ? child.children : [child]) } : group);
}
/** The same parts under new names, for a copy. */
export const copyOf = (node: RuleNode): RuleNode => node.kind === "condition" ? { ...node, id: nextId() } : { ...node, id: nextId(), children: node.children.map(copyOf) };

// ---- The whole rule ----

export interface RuleException { id: string; name: string; about?: string }
/** This is also what to store. The numbers in `id` of the parts only matter while the page is open: read a stored rule with `copyOf(root)`. */
export interface RuleDraft { action: string; root: Group; enabled: boolean; exceptions: readonly RuleException[] }
/** A rule that is being made or changed. Keep it above the page, so that a look at another page loses nothing. */
export interface RuleWork {
  key: number;
  /** Null for a new rule. */
  id: string | null;
  /** How it is stored, or how the new one began. */
  saved: RuleDraft;
  draft: RuleDraft;
}
let works = 0;
export const newWork = (saved: RuleDraft, id: string | null = null): RuleWork => ({ key: ++works, id, saved, draft: saved });
/** The rule as it would be stored. The numbers of the parts make no difference. */
const essence = (draft: RuleDraft) => JSON.stringify(draft, (key, value: unknown) => key === "id" && typeof value === "number" ? undefined : value);
export const isChanged = ({ saved, draft }: RuleWork) => essence(saved) !== essence(draft);
