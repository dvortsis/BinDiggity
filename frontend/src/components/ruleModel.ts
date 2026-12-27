import type { AttributeKey, ContentType, FileRowDto, MediaAttribute, MemberExpr, PolicyExceptionDto, PolicyRuleDto } from "../contracts";
import { contentTypes } from "./BrowseQueryControls";
import { AUDIO_CODECS, formatMediaValue, MEDIA_LABELS, VIDEO_CODECS } from "./mediaFields";
import { isMemberExpr, normalizePredicateText } from "./queryValidation";
import { formatBytes, formatDay, formatUtc, TYPE_NAMES } from "./format";

/**
 * A rule as the builder shows it: parts that can be moved, in groups, in place of the nested conditions that the server
 * stores. Reading a stored rule and writing it again gives the same conditions, so opening one never changes it.
 */
export const AXES = ["hide", "block", "protect"] as const;
export type Axis = typeof AXES[number];

/** The words of a condition. Those from "less" on are only found in rules that were written by hand. */
export type Op = "is" | "is_not" | "contains" | "not_contains" | "matches" | "not_matches" | "at_least" | "at_most" | "known" | "unknown" |
  "less" | "more" | "contains_exact" | "not_contains_exact" | "not_applicable" | "conflict";
/** Several values stand for any one of them. `draft` is typed and not yet a value of its own, but counts as one. */
export interface Condition { id: number; kind: "condition"; field: AttributeKey; op: Op; values: readonly string[]; draft: string; unit: number }
export type Match = "all" | "any" | "none" | "not_all";
export interface Group { id: number; kind: "group"; match: Match; children: readonly RuleNode[] }
export type RuleNode = Condition | Group;

type Input = "text" | "choice" | "number" | "date";
export interface FieldInfo {
  label: string;
  /** In the middle of a sentence. */
  noun: string;
  input: Input;
  ops: readonly Op[];
  choices?: readonly (readonly [value: string, label: string])[];
  /** What a number can be entered in, and how much that is of what is stored. The first one is for a new condition. */
  units?: readonly (readonly [label: string, factor: number])[];
  placeholder?: string;
  hint?: string;
}

const TEXT: readonly Op[] = ["contains", "not_contains", "is", "is_not", "matches", "not_matches", "known", "unknown"];
const EITHER: readonly Op[] = ["is", "is_not"];
const RANGE: readonly Op[] = ["at_least", "at_most"];
const READ = "Known once BinDiggity has read the file, after a preview or a download.";
const media = (field: MediaAttribute, units?: FieldInfo["units"], more: Partial<FieldInfo> = {}): FieldInfo => ({ label: MEDIA_LABELS[field], noun: MEDIA_LABELS[field].toLowerCase(),
  input: "number", ops: units ? [...RANGE, "known", "unknown"] : [...EITHER, "known", "unknown"], units, hint: READ, ...more });
const codecs = (names: readonly string[]) => names.map(name => [name, name.toUpperCase()] as const);

export const FIELDS: Record<AttributeKey, FieldInfo> = {
  sender: { label: "Sender", noun: "sender", input: "text", ops: TEXT, placeholder: "Name or address" },
  subject: { label: "Subject", noun: "subject", input: "text", ops: TEXT, placeholder: "Words from the subject" },
  group_name: { label: "Newsgroup", noun: "newsgroup", input: "text", ops: ["is", "is_not", "contains", "not_contains"], placeholder: "alt.binaries.example" },
  post_date_utc: { label: "Posted", noun: "date", input: "date", ops: RANGE },
  filename: { label: "File name", noun: "file name", input: "text", ops: TEXT, placeholder: "Part of the name" },
  extension: { label: "Extension", noun: "extension", input: "text", ops: [...EITHER, "known", "unknown"], placeholder: "jpg" },
  content_type: { label: "Type", noun: "type", input: "choice", ops: EITHER, choices: contentTypes.map(type => [type, TYPE_NAMES[type]] as const) },
  size_bytes: { label: "Size", noun: "size", input: "number", ops: RANGE, units: [["MB", 1e6], ["GB", 1e9], ["KB", 1e3]], placeholder: "100" },
  completeness: { label: "Completeness", noun: "completeness", input: "choice", ops: EITHER,
    choices: [["structurally_complete", "Complete"], ["known_incomplete", "Incomplete"]] },
  availability: { label: "Availability", noun: "availability", input: "choice", ops: EITHER, choices: [["available", "Available"], ["unavailable", "Unavailable"]] },
  set_tag: { label: "Set tag", noun: "set tag", input: "text", ops: ["is", "is_not", "contains", "not_contains"] },
  width: media("width", [["px", 1]], { placeholder: "1920" }),
  height: media("height", [["px", 1]], { placeholder: "1080" }),
  pixel_count: media("pixel_count", [["MP", 1e6]], { placeholder: "2" }),
  duration_ms: media("duration_ms", [["minutes", 60_000], ["seconds", 1000], ["hours", 3_600_000]], { placeholder: "10" }),
  aspect_ratio_milli: media("aspect_ratio_milli", [[": 1", 1000]], { placeholder: "1.78" }),
  video_codec: media("video_codec", undefined, { input: "text", choices: codecs(VIDEO_CODECS), placeholder: "h264" }),
  audio_codec: media("audio_codec", undefined, { input: "text", choices: codecs(AUDIO_CODECS), placeholder: "aac" }),
  frame_rate_milli: media("frame_rate_milli", [["fps", 1000]], { placeholder: "50" }),
  bit_rate: media("bit_rate", [["Mbit/s", 1e6]], { placeholder: "5" }),
  audio_sample_rate: media("audio_sample_rate", [["kHz", 1000]], { placeholder: "44.1" }),
  audio_channels: media("audio_channels", [["channels", 1]], { placeholder: "2" }),
};

/** The parts to drag, in the order of the palette. */
export const PALETTE: readonly { title: string; fields: readonly AttributeKey[]; more?: boolean }[] = [
  { title: "Post", fields: ["sender", "subject", "group_name", "post_date_utc"] },
  { title: "File", fields: ["filename", "extension", "content_type", "size_bytes", "completeness"] },
  { title: "Photo and video", more: true, fields: ["pixel_count", "width", "height", "duration_ms", "video_codec", "audio_codec", "frame_rate_milli", "bit_rate"] },
];

const OPS: Record<Op, string> = { is: "is", is_not: "is not", contains: "contains", not_contains: "does not contain", matches: "fits the pattern", not_matches: "does not fit the pattern",
  at_least: "is at least", at_most: "is at most", known: "is known", unknown: "is not known", less: "is less than", more: "is more than",
  contains_exact: "contains, with these capitals", not_contains_exact: "does not contain, with these capitals", not_applicable: "does not apply", conflict: "is in conflict" };
const DATE_OPS: Partial<Record<Op, string>> = { at_least: "is on or after", at_most: "is on or before", less: "is before", more: "is after" };
export const opLabel = (field: AttributeKey, op: Op) => FIELDS[field].input === "date" ? DATE_OPS[op] ?? OPS[op] : OPS[op];
/** What can be chosen for a condition. Words that only a stored rule brought along stay in the list. */
export const opsFor = ({ field, op }: Pick<Condition, "field" | "op">) => FIELDS[field].ops.includes(op) ? FIELDS[field].ops : [...FIELDS[field].ops, op];
/** Whether the condition takes a value at all. */
export const takesValue = (op: Op) => !["known", "unknown", "not_applicable", "conflict"].includes(op);
const single = (field: AttributeKey, op: Op) => FIELDS[field].input === "date" || ["at_least", "at_most", "less", "more"].includes(op);
/** Whether several values can stand beside each other. */
export const takesMany = ({ field, op }: Pick<Condition, "field" | "op">) => takesValue(op) && !single(field, op);

export const MATCHES: Record<Match, { label: string; joint: string; help: string }> = {
  all: { label: "All of these", joint: "and", help: "A file must fit every part" },
  any: { label: "Any of these", joint: "or", help: "A file must fit at least one part" },
  none: { label: "None of these", joint: "nor", help: "A file must not fit any part" },
  not_all: { label: "Not all of these", joint: "and", help: "A file that fits every part is left out" },
};

let last = 0;
/** Names a part while the page is open, so that it keeps its focus when it moves. */
export const nextId = () => ++last;
export const newGroup = (match: Match, children: readonly RuleNode[] = []): Group => ({ id: nextId(), kind: "group", match, children });
export function newCondition(field: AttributeKey, patch: Partial<Omit<Condition, "id" | "kind" | "field">> = {}): Condition {
  return { id: nextId(), kind: "condition", field, op: FIELDS[field].ops[0], values: [], draft: "", unit: 0, ...patch };
}

// ---- Between the parts and the stored conditions ----

const leaf = (value: Extract<MemberExpr, { node: "leaf" }>["value"]): MemberExpr => ({ node: "leaf", value });
const negated = (value: MemberExpr): MemberExpr => ({ node: "not", value });
const escaped = (text: string) => text.replace(/[*?\\]/g, "\\$&");
/** The text that a pattern without `*` and `?` stands for, or null. */
function plainText(pattern: string): string | null {
  const text = pattern.replace(/\\(.)/gs, "");
  return /[*?]/.test(text) ? null : pattern.replace(/\\(.)/gs, "$1");
}

const pad = (n: number, length = 2) => String(n).padStart(length, "0");
const dayText = (date: Date) => `${pad(date.getFullYear(), 4)}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
/** A day stands for its first second, or for its last one in "on or before". */
export function secondsOf(text: string, end: boolean): number | null {
  const [, day, time] = /^(\d{4,}-\d\d-\d\d)(T[\d:]+)?$/.exec(text) ?? [];
  if (!day) return null;
  const date = new Date(day + (time ?? "T00:00:00"));
  if (Number.isNaN(date.getTime())) return null;
  if (!time && end) date.setDate(date.getDate() + 1);
  return Math.floor(date.getTime() / 1000) - Number(!time && end);
}
function dateText(seconds: number, end: boolean): string {
  const date = new Date(seconds * 1000), day = dayText(date);
  return secondsOf(day, end) === seconds ? day : `${day}T${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;
}
const endOfDay = (op: Op) => op === "at_most" || op === "more";

/** A stored number in the largest unit in which it is short. */
function numberText(field: AttributeKey, value: number): { text: string; unit: number } {
  const units = FIELDS[field].units ?? [["", 1]];
  const order = units.map((_, i) => i).sort((a, b) => units[b][1] - units[a][1]);
  const short = order.find(i => value >= units[i][1] && Number.isInteger(value / units[i][1] * 100));
  const unit = short ?? 0;
  return { text: String(value / units[unit][1]), unit };
}

export class RuleError extends Error {
  /** `id` is the part that has to change. */
  constructor(message: string, readonly id: number) { super(message); }
}

const MISSING: Partial<Record<AttributeKey, string>> = { sender: "Enter a part of the sender’s name or address.", subject: "Enter words from the subject.",
  group_name: "Enter the name of a newsgroup.", extension: "Enter an extension, such as jpg.", filename: "Enter a part of the file name.", size_bytes: "Enter a size.", post_date_utc: "Choose a day." };

/** The values of a condition, with the one that is still being typed. */
export function valuesOf(condition: Condition): string[] {
  const typed = condition.draft.trim();
  return [...condition.values, ...(typed && !condition.values.includes(typed) ? [typed] : [])];
}

function conditionExpr(condition: Condition): MemberExpr {
  const { id, field, op, unit } = condition, info = FIELDS[field];
  if (op === "unknown") return leaf({ op: "is_unknown", field });
  if (op === "known") return negated(leaf({ op: "is_unknown", field }));
  if (op === "not_applicable") return leaf({ op: "is_not_applicable", field });
  if (op === "conflict") return leaf({ op: "has_conflict", field });
  const values = valuesOf(condition);
  if (!values.length) throw new RuleError(MISSING[field] ?? (info.choices ? "Choose at least one." : "Enter a value."), id);
  if (info.input === "date" || (info.input === "number" && single(field, op))) {
    const stored = info.input === "date" ? secondsOf(values[0], endOfDay(op)) : Math.round(Number(values[0]) * info.units![unit][1]);
    if (stored === null || !Number.isSafeInteger(stored) || (info.input === "number" && stored < 0)) {
      throw new RuleError(info.input === "date" ? "Choose a day." : "Enter a number of 0 or more.", id);
    }
    const least = op === "at_least" || op === "less";
    const bound = leaf({ op: least ? "gte_i64" : "lte_i64", field, value: stored });
    return op === "less" || op === "more" ? negated(bound) : bound;
  }
  const each = values.map((typed): MemberExpr => {
    if (info.input === "number") {
      if (!/^\d+$/.test(typed)) throw new RuleError("Enter a whole number.", id);
      return leaf({ op: "eq", field, value: typed });
    }
    const text = normalizePredicateText(field, typed), value = field === "extension" ? text.replace(/^\./, "") : text;
    if (!value && typed) throw new RuleError(MISSING[field] ?? "Enter a value.", id);
    switch (op) {
      case "is": case "is_not": return leaf({ op: "eq", field, value });
      // File names keep their capitals in the catalog, and a pattern does not count them.
      case "contains": case "not_contains": return leaf(field === "filename" ? { op: "matches", field, value: escaped(value) } : { op: "contains", field, value });
      case "contains_exact": case "not_contains_exact": return leaf({ op: "contains", field, value });
      default:
        if (!/[^*]/.test(value)) throw new RuleError("Add at least one letter or digit. A * alone fits every file.", id);
        return leaf({ op: "matches", field, value });
    }
  });
  const any: MemberExpr = each.length === 1 ? each[0] : { node: "or", value: each };
  if (!["is_not", "not_contains", "not_matches", "not_contains_exact"].includes(op)) return any;
  // A file can be in several newsgroups, and none of them may be the one that is named.
  return field === "group_name" && op === "is_not" && each.length === 1 ? leaf({ op: "none_in_collection", field, value: normalizePredicateText(field, values[0]) }) : negated(any);
}

/** The conditions that a part stands for. Throws a `RuleError` that says what is missing, and where. */
export function toExpr(node: RuleNode, root = true): MemberExpr {
  if (node.kind === "condition") return conditionExpr(node);
  if (!node.children.length) throw new RuleError(root ? "Add at least one part that says which files the rule is about." : "This group is empty. Add a part, or remove the group.", node.id);
  const each = node.children.map(child => toExpr(child, false));
  switch (node.match) {
    case "all": case "any": return root && each.length === 1 ? each[0] : { node: node.match === "all" ? "and" : "or", value: each };
    case "none": return negated(each.length === 1 ? each[0] : { node: "or", value: each });
    case "not_all": return negated({ node: "and", value: each });
  }
}

/** One condition, where a single one can say it. */
function readCondition(expr: MemberExpr): Condition | null {
  if (expr.node === "not") {
    const inside = readCondition(expr.value);
    const opposite: Partial<Record<Op, Op>> = { is: "is_not", contains: "not_contains", matches: "not_matches", contains_exact: "not_contains_exact", unknown: "known", at_least: "less", at_most: "more" };
    const op = inside && opposite[inside.op];
    // "Is not" one newsgroup is written in another way, see `conditionExpr`.
    if (!op || (op === "is_not" && inside.field === "group_name" && inside.values.length === 1)) return null;
    return { ...inside, op };
  }
  if (expr.node === "or" && expr.value.length > 1) {
    const each = expr.value.map(part => part.node === "leaf" ? readCondition(part) : null);
    const first = each[0];
    if (!first || !takesMany(first) || first.op === "is_not" || each.some(one => !one || one.field !== first.field || one.op !== first.op)) return null;
    const values = each.map(one => one!.values[0]);
    return new Set(values).size === values.length && !values.includes("") ? { ...first, values } : null;
  }
  if (expr.node !== "leaf") return null;
  const p = expr.value, make = (op: Op, value?: string, unit = 0) => newCondition(p.field, { op, values: value === undefined ? [] : [value], unit });
  switch (p.op) {
    case "is_unknown": return make("unknown");
    case "is_not_applicable": return make("not_applicable");
    case "has_conflict": return make("conflict");
    case "none_in_collection": return make("is_not", p.value);
    case "eq": return make("is", p.value);
    case "contains": return make(p.field === "filename" ? "contains_exact" : "contains", p.value);
    case "matches": {
      const plain = p.field === "filename" ? plainText(p.value) : null;
      return plain !== null && escaped(plain) === p.value ? make("contains", plain) : make("matches", p.value);
    }
    case "gte_i64": case "lte_i64": {
      const op = p.op === "gte_i64" ? "at_least" : "at_most";
      if (FIELDS[p.field].input === "date") return make(op, dateText(p.value, endOfDay(op)));
      const { text, unit } = numberText(p.field, p.value);
      return make(op, text, unit);
    }
  }
}

export function fromExpr(expr: MemberExpr): RuleNode {
  const condition = readCondition(expr);
  if (condition) return condition;
  if (expr.node === "and" || expr.node === "or") return newGroup(expr.node === "and" ? "all" : "any", expr.value.map(fromExpr));
  const inside = (expr as Extract<MemberExpr, { node: "not" }>).value;
  if (inside.node === "and") return newGroup("not_all", inside.value.map(fromExpr));
  return newGroup("none", inside.node === "or" ? inside.value.map(fromExpr) : [fromExpr(inside)]);
}
/** The outermost group of a rule. */
export function rootOf(expr: MemberExpr): Group {
  const node = fromExpr(expr);
  return node.kind === "group" ? node : newGroup("all", [node]);
}
/** The conditions of a stored rule, or null when this version does not know them. */
export function readConditions(json: string | null): MemberExpr | null {
  if (!json) return null;
  try { const expr: unknown = JSON.parse(json); return isMemberExpr(expr) ? expr : null; } catch { return null; }
}

// ---- A rule in words ----

/** Pieces of a sentence. Those with `part` are what the reader chose. */
export type Words = { text: string; part?: boolean }[];
export function valueText({ field, op, unit }: Condition, value: string): string {
  const info = FIELDS[field];
  if (info.input === "date") {
    const seconds = secondsOf(value, endOfDay(op));
    return seconds === null ? value : value.includes("T") ? formatUtc(seconds) : formatDay(seconds);
  }
  if (info.input === "number" && single(field, op)) {
    const stored = Math.round(Number(value) * info.units![unit][1]);
    return !Number.isFinite(stored) ? value : field === "size_bytes" ? formatBytes(stored) : formatMediaValue(field, stored);
  }
  if (info.input === "number") return formatMediaValue(field, value);
  const known = info.choices?.find(([id]) => id === value)?.[1];
  if (!known || info.input !== "choice") return `“${value}”`;
  return known === known.toUpperCase() ? known : known.toLowerCase();
}
function conditionWords(condition: Condition): Words {
  const { field, op } = condition, words = FIELDS[field].noun + " " + opLabel(field, op);
  if (!takesValue(op)) return [{ text: words, part: true }];
  const values = valuesOf(condition).map(value => valueText(condition, value));
  return [{ text: `${words} ${values.length ? values.join(" or ") : "…"}`, part: true }];
}
/** To follow "files whose". */
export function wordsOf(node: RuleNode, inside = false): Words {
  if (node.kind === "condition") return conditionWords(node);
  const { match, children } = node;
  if (!children.length) return [{ text: match === "all" || match === "none" ? "values are anything" : "values are nothing at all" }];
  const joint = match === "all" || match === "not_all" ? " and " : " or ", negative = match === "none" || match === "not_all";
  const list = children.flatMap((child, i): Words => [...(i ? [{ text: joint }] : []), ...wordsOf(child, true)]);
  if (negative) return [{ text: "not (" }, ...list, { text: ")" }];
  return inside && children.length > 1 ? [{ text: "(" }, ...list, { text: ")" }] : list;
}
export const asText = (words: Words) => words.map(word => word.text).join("");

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
export const wrap = (root: Group, id: number, match: Match) => update(root, id, node => newGroup(match, [node]));
/** Takes a group away and leaves its parts in its place. */
export function unwrap(root: Group, id: number): Group {
  return inGroups(root, group => group.children.some(child => child.id === id) ? { ...group, children: group.children.flatMap(child => child.id === id && child.kind === "group" ? child.children : [child]) } : group);
}
/** The same parts under new names, for a copy. */
export const copyOf = (node: RuleNode): RuleNode => node.kind === "condition" ? { ...node, id: nextId() } : { ...node, id: nextId(), children: node.children.map(copyOf) };

// ---- The whole rule ----

export interface Exception { target_kind: string; target_id: string; name?: string }
export type Target = { kind: "conditions"; root: Group } | { kind: "logical_file" | "real_set"; id: string | null; name?: string } | { kind: "other"; target_kind: string; id: string };
export interface RuleDraft { axis: Axis; target: Target; enabled: boolean; exceptions: readonly Exception[] }

/** A rule for one thing that hides or blocks it is deleted or turned off, in place of an exception. */
export const takesExceptions = ({ axis, target }: Pick<RuleDraft, "axis" | "target">) => target.kind === "conditions" || axis === "protect";
export const emptyDraft = (axis: Axis = "hide"): RuleDraft => ({ axis, target: { kind: "conditions", root: newGroup("all") }, enabled: true, exceptions: [] });

export interface RulePayload { axis: Axis; target_kind: string; target_id: string | null; predicate_json: string | null; enabled: boolean; exceptions: { target_kind: string; target_id: string }[] }
export function payloadOf(draft: RuleDraft): RulePayload {
  const { axis, target, enabled } = draft;
  const exceptions = takesExceptions(draft) ? draft.exceptions.map(({ target_kind, target_id }) => ({ target_kind, target_id })) : [];
  if (target.kind === "conditions") {
    const predicate_json = JSON.stringify(toExpr(target.root));
    if (new TextEncoder().encode(predicate_json).length > 65536) throw new RuleError("The rule is too long. Make two rules of it.", target.root.id);
    return { axis, target_kind: "predicate", target_id: null, predicate_json, enabled, exceptions };
  }
  if (target.id === null) throw new RuleError(target.kind === "real_set" ? "Find a set and choose it." : "Find a file and choose it.", 0);
  return { axis, target_kind: target.kind === "other" ? target.target_kind : target.kind, target_id: target.id, predicate_json: null, enabled, exceptions };
}

/** How another page begins a rule. */
export interface RuleStart {
  axis: Axis; file?: FileRowDto; expr?: MemberExpr;
  /** The type that a search is about. In a rule it is a part like any other. */
  contentType?: ContentType;
}
export function draftOf({ axis, file, expr, contentType }: RuleStart, name?: string): RuleDraft {
  const draft = emptyDraft(axis);
  if (file) return { ...draft, target: { kind: "logical_file", id: file.file_id, name } };
  if (!expr) return draft;
  const root = rootOf(expr);
  const type = contentType && newCondition("content_type", { op: "is", values: [contentType] });
  return { ...draft, target: { kind: "conditions", root: !type ? root : root.match === "all" ? { ...root, children: [type, ...root.children] } : newGroup("all", [type, root]) } };
}
/** A stored rule in the builder, or null when it holds something that the builder does not know. */
export function readRule(rule: PolicyRuleDto, exceptions: readonly PolicyExceptionDto[]): RuleDraft | null {
  const axis = AXES.find(known => known === rule.axis);
  if (!axis) return null;
  const rest = { axis, enabled: rule.enabled, exceptions: exceptions.map(e => ({ target_kind: e.target_kind, target_id: String(e.target_id) })) };
  if (rule.target_kind === "predicate") {
    const expr = readConditions(rule.predicate_json);
    return expr && { ...rest, target: { kind: "conditions", root: rootOf(expr) } };
  }
  const id = String(rule.target_id);
  return { ...rest, target: rule.target_kind === "logical_file" || rule.target_kind === "real_set" ? { kind: rule.target_kind, id } : { kind: "other", target_kind: rule.target_kind, id } };
}
