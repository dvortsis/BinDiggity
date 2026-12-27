import { useEffect, useState } from "react";
import type { ApiClient } from "../api";
import type { AttributeKey, NewsgroupDto } from "../contracts";
import { senderName } from "./format";
import { FIELDS, MATCHES, newCondition, newGroup, opLabel, PALETTE, valuesOf, valueText, type Condition, type Match, type RuleNode } from "./ruleModel";

const PAUSE_MS = 200;
/** What is common in newsgroups, with what it is. */
const EXTENSIONS: readonly (readonly [string, string])[] = [["jpg", "Photo"], ["jpeg", "Photo"], ["png", "Photo"], ["gif", "Photo"], ["webp", "Photo"], ["bmp", "Photo"], ["tif", "Photo"],
  ["mp4", "Video"], ["mkv", "Video"], ["avi", "Video"], ["wmv", "Video"], ["mov", "Video"], ["mpg", "Video"], ["webm", "Video"], ["ts", "Video"],
  ["rar", "Archive"], ["zip", "Archive"], ["7z", "Archive"], ["par2", "Repair data"], ["nzb", "List of posts"], ["sfv", "Checksums"], ["nfo", "Text"], ["txt", "Text"],
  ["pdf", "Document"], ["epub", "Book"], ["mp3", "Sound"], ["flac", "Sound"], ["m4a", "Sound"], ["exe", "Program"], ["iso", "Disc image"]];

/** Senders with the text in their name or address, read while it is typed. The ones from before stay meanwhile. */
export function useSenders(client: Pick<ApiClient, "findSenders">, text: string) {
  const [found, setFound] = useState<{ text: string; senders: readonly string[] }>({ text: "", senders: [] });
  useEffect(() => {
    if (!text || typeof client.findSenders !== "function") return;
    const stop = new AbortController();
    const done = (senders: readonly string[]) => { if (!stop.signal.aborted) setFound({ text, senders }); };
    const timer = window.setTimeout(() => void client.findSenders(text, null, stop.signal).then(senders => done(Array.isArray(senders) ? senders : []), () => done([])), PAUSE_MS);
    return () => { window.clearTimeout(timer); stop.abort(); };
  }, [client, text]);
  return text ? { senders: found.senders, waiting: found.text !== text } : { senders: [], waiting: false };
}

const groupsLike = (groups: readonly NewsgroupDto[], text: string, most: number) => {
  const words = text.toLowerCase().split(/\s+/);
  return groups.filter(({ group_name }) => words.every(word => group_name.toLowerCase().includes(word))).slice(0, most).map(group => group.group_name);
};
const MOST = 8;

/** Values that fit what is typed, for the fields that have a known list of them. */
export function useValues(client: Pick<ApiClient, "findSenders">, groups: readonly NewsgroupDto[], condition: Condition): { values: { value: string; label: string; detail?: string }[]; waiting: boolean } {
  const { field, draft } = condition, text = draft.trim().toLowerCase();
  const { senders, waiting } = useSenders(client, field === "sender" ? text : "");
  const chosen = new Set(condition.values);
  const all = field === "sender" ? senders.map(value => { const label = senderName(value); return { value, label, ...(label !== value.trim() && { detail: value }) }; })
    : field === "group_name" ? groupsLike(groups, text, groups.length).map(value => ({ value, label: value }))
    : field === "extension" ? EXTENSIONS.filter(([value]) => value.startsWith(text.replace(/^\./, ""))).map(([value, detail]) => ({ value, label: value, detail }))
    : (FIELDS[field].choices ?? []).filter(([value]) => value.startsWith(text)).map(([value, label]) => ({ value, label }));
  return { values: all.filter(({ value }) => !chosen.has(value)).slice(0, MOST), waiting };
}

/** Something that can be added to a rule. */
export interface Part { key: string; label: string; detail?: string; field?: AttributeKey; match?: Match; make: () => RuleNode }
export const fieldPart = (field: AttributeKey): Part => ({ key: field, label: FIELDS[field].label, field, detail: FIELDS[field].hint, make: () => newCondition(field) });
export const groupPart = (match: Match): Part => ({ key: match, label: MATCHES[match].label, match, detail: MATCHES[match].help, make: () => newGroup(match) });
export const GROUP_PARTS = (["all", "any", "none"] as const).map(groupPart);
const FIELD_PARTS = PALETTE.flatMap(section => section.fields.map(fieldPart));

function filled(field: AttributeKey, patch: Partial<Condition>): Part {
  const make = () => newCondition(field, patch), sample = make();
  const value = valuesOf(sample).map(text => field === "sender" && sample.op === "is" ? `“${senderName(text)}”` : valueText(sample, text)).join(" or ");
  return { key: field + sample.op + value, field, label: `${FIELDS[field].label} ${opLabel(field, sample.op)} ${value}`, make };
}

/** The parts that a few typed words can stand for, the most likely ones first: "jpg", "500 MB", "2024", a newsgroup, a sender. */
export function partsFor(typed: string, groups: readonly NewsgroupDto[], senders: readonly string[]): Part[] {
  const text = typed.trim(), lower = text.toLowerCase();
  if (!text) return [...FIELD_PARTS, ...GROUP_PARTS];
  const parts: Part[] = [];
  const size = /^([<>]?)=?\s*(\d+(?:\.\d+)?)\s*(kb|mb|gb)$/.exec(lower);
  if (size) {
    const unit = FIELDS.size_bytes.units!.findIndex(([label]) => label.toLowerCase() === size[3]);
    const both = (["at_least", "at_most"] as const).map(op => filled("size_bytes", { op, values: [size[2]], unit }));
    parts.push(...(size[1] === "<" ? both.reverse() : both));
  }
  const day = /^((?:19|20)\d\d)(?:-(\d\d))?(?:-(\d\d))?$/.exec(text);
  if (day && Number(day[2] ?? 1) <= 12 && Number(day[3] ?? 1) <= 31) {
    const [, year, month = "01", date = "01"] = day;
    parts.push(...(["at_least", "less"] as const).map(op => filled("post_date_utc", { op, values: [`${year}-${month}-${date}`] })));
  }
  const extension = lower.replace(/^\./, "");
  if (EXTENSIONS.some(([known]) => known === extension) || /^\.[a-z0-9]{1,8}$/.test(lower)) parts.push(filled("extension", { op: "is", values: [extension] }));
  for (const field of ["content_type", "completeness"] as const) {
    for (const [value, label] of FIELDS[field].choices!) if (lower.length > 1 && label.toLowerCase().startsWith(lower)) parts.push(filled(field, { op: "is", values: [value] }));
  }
  const named = [...FIELD_PARTS, ...GROUP_PARTS].filter(({ label }) => label.toLowerCase().split(" ").some((_, i, words) => words.slice(i).join(" ").startsWith(lower)));
  if (lower.length > 1) parts.push(...groupsLike(groups, lower, 3).map(name => filled("group_name", { op: "is", values: [name] })));
  parts.push(...senders.slice(0, 3).map(sender => filled("sender", { op: "is", values: [sender] })));
  parts.push(...(["subject", "filename", "sender"] as const).map(field => filled(field, { op: "contains", values: [text] })));
  return [...named, ...parts];
}
