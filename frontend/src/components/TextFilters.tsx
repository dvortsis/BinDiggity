import { useId, useLayoutEffect, useRef, useState } from "react";
import type { MemberExpr } from "../contracts";
import { FilterSyntaxError, MAX_FILTER_LENGTH, parseFilter, readFilter, textFields, type TextField, type TextFilter } from "./filterSyntax";
import { InfoIcon } from "./Icons";
import { off } from "./tip";

const FIELD_LABELS: Record<TextField, string> = { filename: "Filename", sender: "Sender", extension: "Extension", subject: "Subject" };
const KINDS = [{ id: "include", exclude: false, label: "Contains" }, { id: "exclude", exclude: true, label: "Does not contain" }] as const;
type Kind = typeof KINDS[number]["id"];
interface Draft {
  field: TextField;
  text: string;
  error?: string;
  /** The applied filter that this text replaces. */
  editing?: MemberExpr;
}
export type TextFilterDrafts = Record<Kind, Draft>;
const EMPTY: TextFilterDrafts = { include: { field: "filename", text: "" }, exclude: { field: "filename", text: "" } };

/** A text filter in words, such as “Subject does not contain party”. Null for any other condition. */
export function describeTextFilter(expr: MemberExpr): string | null {
  const filter = readFilter(expr);
  return filter && `${FIELD_LABELS[filter.field]} ${filter.exclude ? "does not contain" : "contains"} ${filter.text}`;
}

/** What is typed but not applied. It outlives the menu, which moves when the menu bar collapses. */
export function useTextFilterDrafts() {
  const [drafts, setDrafts] = useState(EMPTY);
  return { drafts, setDrafts,
    edit: ({ exclude, field, text }: TextFilter, editing: MemberExpr) =>
      setDrafts(old => ({ ...old, [exclude ? "exclude" : "include"]: { field, text, editing } })) };
}

const SYNTAX: readonly (readonly [example: string, meaning: string])[] = [
  ["beach day", "Both words, in any order"],
  ["\"beach day\"", "Exactly this text"],
  ["beach OR lake", "Either word. | does the same."],
  ["beach NOT party", "Without party. -party does the same."],
  ["(beach OR lake) 2024", "Brackets keep words together"],
  ["img_*.jpg", "* is any number of characters"],
  ["day0?", "? is one character"],
  ["beach sender:alice", "Looks in another field. Also subject:, filename: and extension:"],
];

function SyntaxHelp() {
  const id = useId();
  const tip = useRef<HTMLDivElement>(null);
  // A click keeps it open, for reading while typing. Escape or a click elsewhere closes it.
  const pinned = useRef(false);
  const show = () => { if (!tip.current?.matches(":popover-open")) tip.current?.showPopover?.(); };
  return <span className="syntax-help" onPointerEnter={event => { if (event.pointerType === "mouse") show(); }}
    onPointerLeave={event => { if (event.pointerType === "mouse" && !pinned.current) tip.current?.hidePopover?.(); }}>
    <button type="button" className="icon-button" aria-label="How to write a filter" aria-describedby={id}
      onClick={() => { pinned.current = true; show(); }}><InfoIcon size={18} /></button>
    <div popover="auto" role="tooltip" id={id} ref={tip} className="panel syntax-tip"
      onToggle={event => { if (event.newState === "closed") pinned.current = false; }}>
      <h3>How to write a filter</h3>
      <dl>{SYNTAX.map(([example, meaning]) => <div key={example}><dt><code>{example}</code></dt><dd>{meaning}</dd></div>)}</dl>
      <p>Write AND, OR and NOT in capitals. Large and small letters are the same otherwise. A word is also found inside longer words.</p>
      <p>Put quotation marks around brackets, *, ? or a dash at the start when they are part of the text: <code>"(1/3)"</code></p>
    </div>
  </span>;
}

/** Two boxes that look alike: one for what the text must contain, one for what it must not. */
export function TextFilters({ drafts, setDrafts, onApply }: Pick<ReturnType<typeof useTextFilterDrafts>, "drafts" | "setDrafts"> & {
  /** `replaced` is the filter that was being changed. */
  onApply: (expr: MemberExpr, replaced?: MemberExpr) => void;
}) {
  const id = useId();
  return <div className="text-filters">
    <div className="text-filters-head"><h4 id={id}>Text</h4><SyntaxHelp /></div>
    {KINDS.map(({ id: kind, exclude, label }) => {
      const draft = drafts[kind];
      const change = (patch: Partial<Draft>) => setDrafts(old => ({ ...old, [kind]: { ...old[kind], error: undefined, ...patch } }));
      const reset = () => setDrafts(old => ({ ...old, [kind]: { field: old[kind].field, text: "" } }));
      const errorId = `${id}-${kind}-error`;
      return <form className="filter-text" key={kind} aria-label={exclude ? "Exclude files" : "Include files"} onSubmit={event => {
        event.preventDefault();
        if (!draft.text.trim()) return;
        try {
          onApply(parseFilter({ exclude, field: draft.field, text: draft.text }), draft.editing);
          reset();
        } catch (error) {
          if (!(error instanceof FilterSyntaxError)) throw error;
          change({ error: error.message });
        }
      }}>
        <label>Look in <select aria-label={exclude ? "Exclude filter field" : "Filter field"} value={draft.field} onChange={e => change({ field: e.target.value as TextField })}>
          {textFields.map(field => <option value={field} key={field}>{FIELD_LABELS[field]}</option>)}</select></label>
        <label>{label} <FilterBox value={draft.text} errorId={draft.error && errorId} onChange={text => change({ text })} /></label>
        <div className="filter-text-actions">
          {draft.editing && <button type="button" className="quiet-btn" onClick={reset}>Cancel</button>}
          <button type="submit" aria-label={draft.editing ? `Update${exclude ? " exclusion" : ""}` : undefined} disabled={!draft.text.trim()} {...off(!draft.text.trim() && "Enter a text first")}>{draft.editing ? "Update" : exclude ? "Exclude" : "Include"}</button></div>
        {draft.error && <p role="alert" id={errorId}>{draft.error}</p>}
      </form>;
    })}
  </div>;
}

/** A text box that grows with its text. Enter applies the filter, and Shift+Enter starts a new line. */
function FilterBox({ value, errorId, onChange }: { value: string; errorId?: string; onChange: (value: string) => void }) {
  const box = useRef<HTMLTextAreaElement>(null);
  useLayoutEffect(() => {
    const element = box.current!;
    // A height that the reader dragged is given up once the text is gone.
    if (!value) element.style.removeProperty("height");
  }, [value]);
  return <textarea ref={box} rows={1} maxLength={MAX_FILTER_LENGTH} spellCheck={false} autoComplete="off" autoCapitalize="off" value={value}
    aria-invalid={!!errorId || undefined} aria-describedby={errorId} onChange={e => onChange(e.target.value)}
    onKeyDown={event => {
      if (event.key !== "Enter" || event.shiftKey || event.nativeEvent.isComposing) return;
      event.preventDefault();
      event.currentTarget.form?.requestSubmit();
    }} />;
}
