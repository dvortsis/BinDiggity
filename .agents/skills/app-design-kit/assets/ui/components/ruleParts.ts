import { useEffect, useState } from "react";
import { MATCHES, newCondition, newGroup, opLabel, opsOf, valuesOf, valueText, type Condition, type Match, type RuleFields, type RuleNode, type Suggested } from "./ruleModel";

const PAUSE_MS = 200, MOST = 8;

/** The fields to drag, in the order of the palette. */
export type RulePalette = readonly { title: string; fields: readonly string[]; /** Closed at first. */ more?: boolean }[];

/** Reads what fits the typed text, once the reader pauses. What was found before stays meanwhile. */
export function useFound<T>(key: string, read: ((signal: AbortSignal) => T | Promise<T>) | null, none: T): { found: T; waiting: boolean } {
  const [answer, setAnswer] = useState<{ key: string; found: T }>({ key: "", found: none });
  const wanted = read ? key : "";
  useEffect(() => {
    if (!wanted || !read) return;
    const stop = new AbortController();
    const done = (found: T) => { if (!stop.signal.aborted) setAnswer({ key: wanted, found }); };
    const timer = window.setTimeout(() => void Promise.resolve().then(() => read(stop.signal)).then(done, () => done(none)), PAUSE_MS);
    return () => { window.clearTimeout(timer); stop.abort(); };
    // The key says all that the answer depends on.
  }, [wanted]);
  return wanted ? { found: answer.found, waiting: answer.key !== wanted } : { found: none, waiting: false };
}

const NOTHING: readonly Suggested[] = [];
/** Values that fit what is typed into a part. */
export function useValues(fields: RuleFields, { id, field, values, draft }: Condition) {
  const { suggest } = fields[field], typed = draft.trim();
  const { found, waiting } = useFound(`${id} ${typed} `, suggest ? signal => suggest(typed, signal) : null, NOTHING);
  return { values: found.filter(({ value }) => !values.includes(value)).slice(0, MOST), waiting };
}

/** Something that can be added to a rule. */
export interface Part { key: string; label: string; detail?: string; field?: string; make: () => RuleNode }
export const fieldPart = (fields: RuleFields, field: string): Part => ({ key: field, field, label: fields[field].label, detail: fields[field].hint, make: () => newCondition(fields, field) });
export const GROUP_PARTS: readonly Part[] = (["all", "any", "none"] as const).map((match: Match) => ({ key: match, label: MATCHES[match].label, detail: MATCHES[match].help, make: () => newGroup(match) }));

function filled(fields: RuleFields, field: string, patch: Partial<Condition>): Part {
  const make = () => newCondition(fields, field, patch), sample = make();
  const value = valuesOf(sample).map(text => valueText(fields, sample, text)).join(" or ");
  return { key: field + sample.op + value, field, label: `${fields[field].label} ${opLabel(fields[field], sample.op)} ${value}`, make };
}

/** The values that the fields themselves know for a few typed letters, for `partsFor`. */
export function useKnown(fields: RuleFields, palette: RulePalette, typed: string) {
  const text = typed.trim();
  return useFound(text, text.length > 1 ? async signal => Object.fromEntries(await Promise.all(palette.flatMap(section => section.fields).filter(field => fields[field].suggest)
    .map(async field => [field, (await fields[field].suggest!(text, signal)).slice(0, 3)] as const))) : null, {} as Record<string, readonly Suggested[]>);
}

/** The parts that a few typed words can stand for, the most likely ones first: "500 MB", "2024", "video", a name. */
export function partsFor(fields: RuleFields, palette: RulePalette, typed: string, known: Record<string, readonly Suggested[]>): Part[] {
  const text = typed.trim(), lower = text.toLowerCase(), all = palette.flatMap(section => section.fields);
  const plain = [...all.map(field => fieldPart(fields, field)), ...GROUP_PARTS];
  if (!text) return plain;
  const parts: Part[] = [];
  const [, sign, amount, name] = /^([<>]?)=?\s*(\d+(?:\.\d+)?)\s*([a-z%]+)$/.exec(lower) ?? [];
  const day = /^((?:19|20)\d\d)(?:-(\d\d))?(?:-(\d\d))?$/.exec(text);
  for (const field of all) {
    const info = fields[field], can = opsOf(info);
    const bounds = (patch: Partial<Condition>) => {
      const both = (["at_least", "at_most"] as const).filter(op => can.includes(op)).map(op => filled(fields, field, { op, ...patch }));
      parts.push(...(sign === "<" ? both.reverse() : both));
    };
    if (info.input === "number" && amount) { const unit = (info.units ?? []).findIndex(([label]) => label.toLowerCase() === name); if (unit >= 0) bounds({ values: [amount], unit }); }
    if (info.input === "date" && day && Number(day[2] ?? 1) <= 12 && Number(day[3] ?? 1) <= 31) bounds({ values: [`${day[1]}-${day[2] ?? "01"}-${day[3] ?? "01"}`] });
    if (info.input === "choice" && lower.length > 1) for (const [value, label] of info.choices!) if (label.toLowerCase().startsWith(lower)) parts.push(filled(fields, field, { op: "is", values: [value] }));
  }
  const named = plain.filter(({ label }) => label.toLowerCase().split(" ").some((_, i, words) => words.slice(i).join(" ").startsWith(lower)));
  for (const field of all) if (opsOf(fields[field]).includes("is")) parts.push(...(known[field] ?? []).map(({ value }) => filled(fields, field, { op: "is", values: [value] })));
  parts.push(...all.filter(field => fields[field].input === "text" && opsOf(fields[field]).includes("contains")).map(field => filled(fields, field, { op: "contains", values: [text] })));
  return [...named, ...parts].filter((part, i, list) => list.findIndex(other => other.key === part.key) === i);
}
