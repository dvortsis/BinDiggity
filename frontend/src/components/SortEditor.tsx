import { useLayoutEffect, useRef } from "react";
import type { AttributeKey, MediaAttribute, SortKey } from "../contracts";
import { MarkBox } from "./groupSelection";
import { ChevronDownIcon, ChevronUpIcon, CloseIcon, PlusIcon } from "./Icons";
import { isMediaAttribute, MEDIA_LABELS } from "./mediaFields";
import { off } from "./tip";

interface SortWords { label: string; asc: string; desc: string }
/** Every attribute the catalog can order by, with the wording of its two directions. Media attributes follow below. */
const SORT_FIELDS: Record<Exclude<AttributeKey, MediaAttribute>, SortWords> = {
  post_date_utc: { label: "Date", asc: "Oldest", desc: "Newest" },
  filename: { label: "Filename", asc: "A–Z", desc: "Z–A" },
  size_bytes: { label: "Size", asc: "Smallest", desc: "Largest" },
  sender: { label: "Sender", asc: "A–Z", desc: "Z–A" },
  subject: { label: "Subject", asc: "A–Z", desc: "Z–A" },
  extension: { label: "Extension", asc: "A–Z", desc: "Z–A" },
  group_name: { label: "Group", asc: "A–Z", desc: "Z–A" },
  completeness: { label: "Completeness", asc: "A–Z", desc: "Z–A" },
  availability: { label: "Availability", asc: "A–Z", desc: "Z–A" },
  set_tag: { label: "Set tag", asc: "A–Z", desc: "Z–A" },
  content_type: { label: "File type", asc: "A–Z", desc: "Z–A" },
};
const FIELDS = Object.keys(SORT_FIELDS) as AttributeKey[];
function wordsFor(field: AttributeKey): SortWords {
  if (!isMediaAttribute(field)) return SORT_FIELDS[field] ?? { label: field, asc: "Ascending", desc: "Descending" };
  return { label: MEDIA_LABELS[field], ...(field.endsWith("_codec") ? { asc: "A–Z", desc: "Z–A" } : { asc: "Lowest", desc: "Highest" }) };
}
export const MAX_SORT_KEYS = 5;
export const DEFAULT_SORT: SortKey = { field: "post_date_utc", direction: "desc", null_ordering: "unknown_last" };

export const sortLabel = (key: SortKey) => wordsFor(key.field).label;
const describeKey = (key: SortKey) => `${sortLabel(key)}, ${wordsFor(key.field)[key.direction].toLowerCase()}`;

/** Text for the toolbar button. Later keys are counted, so the button keeps its width. */
export function sortSummary(keys: readonly SortKey[]) {
  const [first = DEFAULT_SORT, ...rest] = keys;
  return describeKey(first) + (rest.length ? ` +${rest.length}` : "");
}
export function sortDescription(keys: readonly SortKey[]) {
  return "Sort by " + (keys.length ? keys : [DEFAULT_SORT])
    .map(key => `${sortLabel(key)}, ${key.direction === "asc" ? "ascending" : "descending"}`).join(", then ");
}

export function SortEditor({ keys, mediaFields = [], onChange }: {
  keys: readonly SortKey[]; mediaFields?: readonly MediaAttribute[]; onChange: (keys: SortKey[]) => void;
}) {
  const list = useRef<HTMLOListElement>(null);
  const focusAfter = useRef<{ index: number; control: string } | null>(null);
  useLayoutEffect(() => {
    const next = focusAfter.current;
    if (!next) return;
    focusAfter.current = null;
    const row = list.current?.children[next.index];
    // A move to either end disables the button that was used, so fall back to the row's field.
    (row?.querySelector<HTMLElement>(`[data-control="${next.control}"]:not(:disabled)`) ?? row?.querySelector("select"))?.focus();
  }, [keys]);
  const rows = keys.length ? keys : [DEFAULT_SORT];
  const available: AttributeKey[] = [...FIELDS, ...mediaFields];
  const unused = available.filter(field => !rows.some(key => key.field === field));
  const first = rows.filter(key => key.null_ordering === "unknown_first").length;
  const unknown = first === rows.length ? "all" : first ? "some" : "none";
  const update = (index: number, patch: Partial<SortKey>) => onChange(rows.map((key, i) => i === index ? { ...key, ...patch } : key));
  function move(from: number, to: number, control: string) {
    const next = [...rows];
    next.splice(to, 0, next.splice(from, 1)[0]);
    focusAfter.current = { index: to, control };
    onChange(next);
  }
  return <div className="sort-editor">
    <ol ref={list} aria-label="Sort order">{rows.map((key, index) => {
      const name = sortLabel(key);
      const words = wordsFor(key.field);
      return <li key={key.field}>
        <span className="sort-position">{index ? "Then by" : "Sort by"}</span>
        <select aria-label={index ? `Sort key ${index + 1}` : "Sort"} value={key.field}
          onChange={e => update(index, { field: e.target.value as AttributeKey })}>
          {[key.field, ...unused].sort((a, b) => available.indexOf(a) - available.indexOf(b)).map(field =>
            <option key={field} value={field}>{wordsFor(field).label}</option>)}</select>
        <select aria-label={`${name} direction`} value={key.direction}
          onChange={e => update(index, { direction: e.target.value as SortKey["direction"] })}>
          <option value="asc">{words.asc}</option><option value="desc">{words.desc}</option></select>
        {rows.length > 1 && <span className="sort-actions">
          <button type="button" className="icon-button" data-control="up" aria-label={`Move ${name} up`} disabled={!index} {...off(!index && "Already at the top")}
            onClick={() => move(index, index - 1, "up")}><ChevronUpIcon size={16} /></button>
          <button type="button" className="icon-button" data-control="down" aria-label={`Move ${name} down`} disabled={index === rows.length - 1} {...off(index === rows.length - 1 && "Already at the bottom")}
            onClick={() => move(index, index + 1, "down")}><ChevronDownIcon size={16} /></button>
          <button type="button" className="icon-button" aria-label={`Remove ${name} from sort`}
            onClick={() => { focusAfter.current = { index: Math.max(0, index - 1), control: "field" }; onChange(rows.filter((_, i) => i !== index)); }}>
            <CloseIcon size={16} /></button>
        </span>}
      </li>;
    })}</ol>
    <div className="sort-foot"><button type="button" className="quiet-btn" disabled={rows.length >= MAX_SORT_KEYS || !unused.length}
      {...off(rows.length >= MAX_SORT_KEYS ? `At most ${MAX_SORT_KEYS} fields` : !unused.length && "Every field is used already")}
      onClick={() => {
        focusAfter.current = { index: rows.length, control: "field" };
        onChange([...rows, { field: unused[0], direction: "asc", null_ordering: unknown === "all" ? "unknown_first" : "unknown_last" }]);
      }}><PlusIcon size={16} />Add another</button>
      <label className="check-row"><MarkBox mark={unknown} label="Unknown values first" title="Files without a value go to the top instead of the end."
        onChange={first => onChange(rows.map(key => ({ ...key, null_ordering: first ? "unknown_first" : "unknown_last" })))} />Unknown values first</label></div>
  </div>;
}
