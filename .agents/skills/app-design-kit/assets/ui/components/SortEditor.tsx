import { useLayoutEffect, useRef } from "react";
import { ChevronDownIcon, ChevronUpIcon, CloseIcon, PlusIcon } from "./Icons";
import { off } from "./tip";

/** A field to sort by, with the wording of its two directions, such as "Oldest" and "Newest". */
export interface SortField { id: string; label: string; asc: string; desc: string }
export interface SortKey { field: string; direction: "asc" | "desc" }

const MOST_KEYS = 5;
const fieldOf = (fields: readonly SortField[], key: SortKey) => fields.find(field => field.id === key.field) ?? fields[0];

/** Text for the toolbar button. Later keys are counted, so that the button keeps its width. */
export function sortSummary(fields: readonly SortField[], keys: readonly SortKey[]) {
  const [first, ...rest] = keys;
  if (!first) return "None";
  const field = fieldOf(fields, first);
  return `${field.label}, ${field[first.direction].toLowerCase()}${rest.length ? ` +${rest.length}` : ""}`;
}

/** One row for each key, in the order in which they apply. There is always at least one. */
export function SortEditor({ fields, keys, onChange }: { fields: readonly SortField[]; keys: readonly SortKey[]; onChange: (keys: SortKey[]) => void }) {
  const list = useRef<HTMLOListElement>(null);
  const focusAfter = useRef<{ index: number; control: string } | null>(null);
  useLayoutEffect(() => {
    const next = focusAfter.current;
    if (!next) return;
    focusAfter.current = null;
    const row = list.current?.children[next.index];
    // A move to either end disables the button that was used, so the field of the row takes the focus.
    (row?.querySelector<HTMLElement>(`[data-control="${next.control}"]:not(:disabled)`) ?? row?.querySelector("select"))?.focus();
  }, [keys]);
  const unused = fields.filter(field => !keys.some(key => key.field === field.id));
  const update = (index: number, patch: Partial<SortKey>) => onChange(keys.map((key, i) => i === index ? { ...key, ...patch } : key));
  function move(from: number, to: number, control: string) {
    const next = [...keys];
    next.splice(to, 0, next.splice(from, 1)[0]);
    focusAfter.current = { index: to, control };
    onChange(next);
  }
  return <div className="sort-editor">
    <ol ref={list} aria-label="Sort order">{keys.map((key, index) => {
      const field = fieldOf(fields, key), name = field.label, last = index === keys.length - 1;
      return <li key={key.field}>
        <span className="sort-position">{index ? "Then by" : "Sort by"}</span>
        <select aria-label={index ? `Sort key ${index + 1}` : "Sort"} value={key.field} onChange={e => update(index, { field: e.target.value })}>
          {fields.filter(option => option === field || unused.includes(option)).map(option => <option key={option.id} value={option.id}>{option.label}</option>)}</select>
        <select aria-label={`${name} direction`} value={key.direction} onChange={e => update(index, { direction: e.target.value as SortKey["direction"] })}>
          <option value="asc">{field.asc}</option><option value="desc">{field.desc}</option></select>
        {keys.length > 1 && <span className="sort-actions">
          <button type="button" className="icon-button" data-control="up" aria-label={`Move ${name} up`} title="Move up" disabled={!index} {...off(!index && "Already at the top")}
            onClick={() => move(index, index - 1, "up")}><ChevronUpIcon size={16} /></button>
          <button type="button" className="icon-button" data-control="down" aria-label={`Move ${name} down`} title="Move down" disabled={last} {...off(last && "Already at the bottom")}
            onClick={() => move(index, index + 1, "down")}><ChevronDownIcon size={16} /></button>
          <button type="button" className="icon-button" aria-label={`Remove ${name} from sort`} title="Remove"
            onClick={() => { focusAfter.current = { index: Math.max(0, index - 1), control: "field" }; onChange(keys.filter((_, i) => i !== index)); }}><CloseIcon size={16} /></button>
        </span>}
      </li>;
    })}</ol>
    <div className="sort-foot"><button type="button" className="quiet-btn" disabled={keys.length >= MOST_KEYS || !unused.length}
      {...off(keys.length >= MOST_KEYS ? `At most ${MOST_KEYS} fields` : !unused.length && "Every field is used already")}
      onClick={() => { focusAfter.current = { index: keys.length, control: "field" }; onChange([...keys, { field: unused[0].id, direction: "asc" }]); }}><PlusIcon size={16} />Add another</button></div>
  </div>;
}
