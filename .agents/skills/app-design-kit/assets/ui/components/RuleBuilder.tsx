import { useEffect, useId, useLayoutEffect, useReducer, useRef, useState, type ComponentType, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { ConfirmButton } from "./ConfirmButton";
import { errorText } from "./errors";
import { plural } from "./format";
import { CloseIcon, PlusIcon, RedoIcon, UndoIcon } from "./Icons";
import { editableTarget, MODAL_SELECTOR } from "./interaction";
import { useRuleDrag, type Dragged } from "./ruleDrag";
import { Canvas, moveEntries, partIcon, type FlowActions } from "./RuleFlow";
import { checkRule, copyOf, find, insert, isChanged, move, nameOf, remove, RuleError, slotOf, stepSlot, unwrap, update, wordsOf, wrap,
  type Group, type RuleDraft, type RuleException, type RuleFields, type RuleNode, type RuleWork, type Slot, type Words } from "./ruleModel";
import { fieldPart, GROUP_PARTS, useFound, type Part, type RulePalette } from "./ruleParts";
import { SuggestField } from "./SuggestField";
import { off } from "./tip";
import { Working } from "./Working";

const MAC = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform);
const KEYS = MAC ? { undo: "⌘Z", redo: "⇧⌘Z" } : { undo: "Ctrl+Z", redo: "Ctrl+Y" };

export interface RuleAction {
  id: string; label: string; help: string; icon: ComponentType<{ size?: number }>;
  /** What saving destroys, if anything. Then the button asks first. `count` is how many fit now, when that is known. */
  danger?: (count: number | null) => { warning: string; question: string; confirmLabel: string } | null;
}
export interface RuleMatches { count: number; samples?: readonly RuleException[] }

// ---- Undo ----

interface History { past: readonly RuleDraft[]; now: RuleDraft; future: readonly RuleDraft[]; /** What the last change was about, while it can still go on. */ key?: string }
type Step = { do: "change"; to: (draft: RuleDraft) => RuleDraft; key?: string } | { do: "undo" } | { do: "redo" };
const MOST_STEPS = 200;
function history(state: History, step: Step): History {
  const { past, now, future } = state;
  if (step.do === "undo") return past.length ? { past: past.slice(0, -1), now: past.at(-1)!, future: [now, ...future] } : state;
  if (step.do === "redo") return future.length ? { past: [...past, now], now: future[0], future: future.slice(1) } : state;
  const next = step.to(now);
  if (next === now) return state;
  return { past: step.key && step.key === state.key ? past : [...past, now].slice(-MOST_STEPS), now: next, future: [], key: step.key };
}

// ---- What the rule covers ----

/** What is filled in next in a new part. */
const VALUE = [".rule-typed input, .rule-choices button, .rule-number input, input[type^=date], .rule-add input", "select"];
const PAUSE_MS = 600;
/** Counts what fits, once the reader pauses. The answer for older conditions goes away with them. */
function useMatches(root: Group, ready: boolean, count: ((root: Group, signal: AbortSignal) => Promise<RuleMatches>) | undefined) {
  const [found, setFound] = useState<{ root: Group; answer: RuleMatches | null } | null>(null);
  const read = useRef(count);
  read.current = count;
  useEffect(() => {
    if (!ready || !read.current) return;
    const stop = new AbortController();
    const done = (answer: RuleMatches | null) => { if (!stop.signal.aborted) setFound({ root, answer }); };
    const timer = window.setTimeout(() => void read.current!(root, stop.signal).then(done, () => done(null)), PAUSE_MS);
    return () => { window.clearTimeout(timer); stop.abort(); };
  }, [root, ready]);
  return found?.root === root ? found : null;
}

export function Sentence({ words }: { words: Words }) {
  return <>{words.map(({ text, part }, i) => part ? <b key={i}>{text}</b> : <span key={i}>{text}</span>)}</>;
}

// ---- The builder ----

function Step({ title, children }: { title: string; children: ReactNode }) {
  const id = useId();
  return <li className="rule-step"><section aria-labelledby={id}><h3 id={id}>{title}</h3>{children}</section></li>;
}

function Palette({ fields, palette, actions }: { fields: RuleFields; palette: RulePalette; actions: Pick<FlowActions, "add" | "begin"> }) {
  const button = (part: Part) => { const Icon = partIcon(fields, part);
    return <li key={part.key}><button type="button" className="rule-block" title={part.detail} onPointerDown={event => actions.begin(event, { label: part.label, make: part.make })} onClick={() => actions.add(part)}>
      <Icon size={16} />{part.label}</button></li>; };
  return <aside className="rule-palette" aria-label="Parts"><p className="muted">Drag a part into the rule, or click it to add it at the end.</p>
    {palette.map(({ title, fields: names, more }) => { const list = <ul>{names.map(name => button(fieldPart(fields, name)))}</ul>;
      return more ? <details key={title}><summary>{title}</summary>{list}</details> : <section key={title}><h4>{title}</h4>{list}</section>; })}
    <section><h4>Groups</h4><ul>{GROUP_PARTS.map(button)}</ul></section></aside>;
}

function AddException({ noun, search, onPick, onCancel }: { noun: string; search: (typed: string, signal: AbortSignal) => Promise<readonly RuleException[]>; onPick: (entry: RuleException) => void; onCancel: () => void }) {
  const [text, setText] = useState("");
  const typed = text.trim(), { found, waiting } = useFound<readonly RuleException[]>(typed, typed ? signal => search(typed, signal) : null, []);
  return <div className="rule-exception-form"><SuggestField autoFocus label={`Name of the ${noun}`} placeholder="Type a part of its name" value={text} onChange={setText} waiting={waiting} empty={`No ${noun} has this name.`}
    suggestions={found.map(entry => ({ key: entry.id, label: entry.name, detail: entry.about, choose: () => onPick(entry) }))} />
    <button type="button" className="quiet-btn" onClick={onCancel}>Cancel</button></div>;
}

export interface RuleBuilderProps {
  /** What a rule can look at, by key. */
  fields: RuleFields;
  /** The order of the parts at the side. */
  palette: RulePalette;
  actions: readonly RuleAction[];
  /** What rules are about: `["item", "items"]`. */
  noun: readonly [one: string, many: string];
  /** For the empty field: "500 MB, 2024, a name". */
  example: string;
  work: RuleWork;
  /** How many fit now. It runs after a pause, and stops when the rule changes. */
  count?: (root: Group, signal: AbortSignal) => Promise<RuleMatches>;
  /** Finds single things that the rule leaves out. Without it, the step "Except" is not shown. */
  search?: (typed: string, signal: AbortSignal) => Promise<readonly RuleException[]>;
  /** Hears every change. Keep it above the page, so that the rule is still there when the reader comes back. */
  onDraft?: (draft: RuleDraft) => void;
  /** A rejected promise shows its message, and the rule stays open. */
  onSave: (draft: RuleDraft) => void | Promise<void>;
  onClose: () => void;
}

/** A rule put together from parts: when something fits, what then happens, and what is left out. Give it `key={work.key}`. */
export function RuleBuilder({ fields, palette, actions: choices, noun: [one, many], example, work, count, search, onDraft, onSave, onClose }: RuleBuilderProps) {
  const { saved } = work, stored = work.id !== null;
  const [{ past, now: draft, future }, dispatch] = useReducer(history, work.draft, (now): History => ({ past: [], now, future: [] }));
  const { root, exceptions } = draft, action = choices.find(({ id }) => id === draft.action) ?? choices[0];
  const [problem, setProblem] = useState<{ id: number; message: string } | null>(null);
  const [said, setSaid] = useState("");
  const [adding, setAdding] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const [samples, setSamples] = useState(false);
  const id = useId();
  const frame = useRef<HTMLElement>(null), canvas = useRef<HTMLDivElement>(null);
  const focus = useRef<{ id: number; on: "value" | "grip" } | "canvas" | null>(null);
  const report = useRef(onDraft);
  report.current = onDraft;
  useEffect(() => report.current?.(draft), [draft]);
  useEffect(() => { frame.current?.querySelector<HTMLElement>("h2")?.focus(); }, []);
  // After every change the focus goes along with the part that it was about.
  useLayoutEffect(() => {
    const wanted = focus.current;
    focus.current = null;
    if (!wanted) return;
    const part = wanted !== "canvas" && canvas.current?.querySelector<HTMLElement>(`[data-node="${wanted.id}"]`);
    const place = part ? (wanted.on === "grip" ? [".rule-grip"] : VALUE).map(what => part.querySelector<HTMLElement>(what)).find(Boolean)
      : [...canvas.current?.querySelectorAll<HTMLElement>(".rule-add input") ?? []].at(-1);
    place?.focus({ preventScroll: true });
    (part || place)?.scrollIntoView({ block: "nearest" });
  }, [draft, problem]);

  function change(to: (draft: RuleDraft) => RuleDraft, key?: string) { setProblem(null); setError(""); dispatch({ do: "change", to, key }); }
  function travel(where: "undo" | "redo") { setProblem(null); setSaid(where === "undo" ? "Undone" : "Done again"); dispatch({ do: where }); }
  const changeRoot = (to: (root: Group) => Group, key?: string) => change(old => { const next = to(old.root); return next === old.root ? old : { ...old, root: next }; }, key);

  function place(node: RuleNode, name: string, to?: Slot) {
    focus.current = { id: node.id, on: "value" };
    setSaid(`Added ${name}`);
    changeRoot(old => insert(old, node, to ?? { group: old.id, index: old.children.length }));
  }
  function moved(node: number, to: Slot | null) {
    const next = to && move(root, node, to);
    if (!next) return;
    focus.current = { id: node, on: "grip" };
    const at = slotOf(next, node)!, around = find(next, at.group) as Group;
    setSaid(`Moved to place ${at.index + 1} of ${around.children.length}${around.id === next.id ? "" : ` in the ${nameOf(fields, around)}`}`);
    changeRoot(() => next);
  }
  const { held, over, begin, ghost } = useRuleDrag(canvas, (item: Dragged, to: Slot) => { if ("id" in item) moved(item.id, to); else place(item.make(), item.label, to); });
  function removeNode(node: number) {
    const at = slotOf(root, node), found = find(root, node);
    if (!at || !found) return;
    const beside = (find(root, at.group) as Group).children, next = beside[at.index + 1] ?? beside[at.index - 1];
    focus.current = next ? { id: next.id, on: "grip" } : at.group === root.id ? "canvas" : { id: at.group, on: "grip" };
    setSaid(`Removed ${nameOf(fields, found)}. Undo brings it back.`);
    changeRoot(old => remove(old, node));
  }
  const flow: FlowActions = {
    fields, palette, example, held, over, problem, begin, remove: removeNode,
    change: (node, to, key) => changeRoot(old => update(old, node, to), key),
    add: (part, to) => place(part.make(), part.label, to),
    step: (node, by) => moved(node, stepSlot(root, node, by)),
    menu: node => {
      const found = find(root, node);
      if (!found) return [];
      const again = (to: (root: Group) => Group) => { focus.current = { id: node, on: "grip" }; changeRoot(to); };
      return [...moveEntries(!!stepSlot(root, node, -1), !!stepSlot(root, node, 1), by => moved(node, stepSlot(root, node, by))), "separator",
        { label: "Put in a group", run: () => again(old => wrap(old, node)) },
        found.kind === "group" && { label: "Take the group apart", disabled: !found.children.length, why: !found.children.length && "It is empty", run: () => { focus.current = "canvas"; changeRoot(old => unwrap(old, node)); } },
        { label: "Duplicate", run: () => { const at = slotOf(root, node)!; place(copyOf(found), nameOf(fields, found), { ...at, index: at.index + 1 }); } }, "separator",
        { label: "Remove", icon: CloseIcon, run: () => removeNode(node) }];
    },
  };

  /** What is still missing, and where. It is only shown after a try to save. */
  const missing = (() => { try { checkRule(fields, root); return null; } catch (err) { if (err instanceof RuleError) return err; throw err; } })();
  const matches = useMatches(root, !missing, count), number = matches?.answer?.count ?? null;
  const danger = draft.enabled && action.danger?.(number) || null;
  const changed = isChanged({ ...work, draft }), nothing = stored && !changed;
  const saveLabel = stored ? "Save rule" : "Create rule";
  function check() {
    if (!missing) return true;
    // The outermost group stands for the whole canvas.
    focus.current = missing.id === root.id ? "canvas" : { id: missing.id, on: "value" };
    setProblem({ id: missing.id, message: missing.message });
    return false;
  }
  async function save() {
    if (saving || !check()) return;
    setSaving(true); setError("");
    try { await onSave(draft); } catch (err) { setError(errorText(err, "The rule could not be saved. Try again.")); } finally { setSaving(false); }
  }

  // On the page and not on the builder, because the part that had the focus can be gone.
  const go = useRef(travel);
  go.current = travel;
  useEffect(() => {
    const keys = (event: KeyboardEvent) => {
      // A text field takes back its own typing.
      if (event.defaultPrevented || event.isComposing || editableTarget(event.target) || event.altKey || !(MAC ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey) || document.querySelector(MODAL_SELECTOR)) return;
      const key = event.key.toLowerCase();
      const wanted = key === "z" ? event.shiftKey ? "redo" : "undo" : key === "y" && !MAC ? "redo" : null;
      if (!wanted) return;
      event.preventDefault(); go.current(wanted);
    };
    document.addEventListener("keydown", keys);
    return () => document.removeEventListener("keydown", keys);
  }, []);

  return <section className="panel rule-builder" ref={frame} aria-labelledby={id}>
    <div className="panel-heading"><h2 id={id} tabIndex={-1}>{stored ? "Edit rule" : "New rule"}</h2>
      {stored && changed && <button type="button" className="quiet-btn" title="Goes back to the rule as it was saved" onClick={() => { setSaid("Back to the saved rule"); change(() => saved); }}>Undo changes</button>}
      <button type="button" className="icon-button" aria-label="Undo" title={"Undo\n" + KEYS.undo} disabled={!past.length} {...off(!past.length && "Nothing to undo")} onClick={() => travel("undo")}><UndoIcon size={16} /></button>
      <button type="button" className="icon-button" aria-label="Redo" title={"Redo\n" + KEYS.redo} disabled={!future.length} {...off(!future.length && "Nothing to redo")} onClick={() => travel("redo")}><RedoIcon size={16} /></button></div>
    <p role="status" className="visually-hidden">{said}</p>
    <fieldset disabled={saving} className="rule-bench"><legend className="visually-hidden">Rule</legend>
      <Palette {...{ fields, palette }} actions={flow} />
      <ol className="rule-flow">
        <Step title={`When ${/^[aeiou]/i.test(one) ? "an" : "a"} ${one} fits`}><div ref={canvas} className="rule-canvas"><Canvas root={root} actions={flow} /></div></Step>
        <Step title="Then"><div className="rule-actions" role="radiogroup" aria-label="Action">{choices.map(({ id: value, label, help, icon: Icon }) =>
          <label key={value} className="rule-action"><input type="radio" name={id + "action"} value={value} checked={action.id === value} onChange={() => change(old => ({ ...old, action: value }))} />
            <span><strong><Icon size={16} />{label}</strong><small>{help}</small></span></label>)}</div></Step>
        {search && <Step title="Except">
          {exceptions.length > 0 && <ul className="rule-exceptions">{exceptions.map(entry => <li key={entry.id} className="rule-part"><span className="rule-picked">{entry.name}</span>
            <span className="rule-tools"><button type="button" className="icon-button" aria-label={`Remove the exception ${entry.name}`} title="Remove" onClick={() => change(old => ({ ...old, exceptions: old.exceptions.filter(other => other.id !== entry.id) }))}><CloseIcon size={16} /></button></span></li>)}</ul>}
          {adding ? <AddException noun={one} search={search} onCancel={() => setAdding(false)} onPick={entry => {
            change(old => old.exceptions.some(other => other.id === entry.id) ? old : { ...old, exceptions: [...old.exceptions, entry] });
            setAdding(false);
          }} /> : <button type="button" className="quiet-btn rule-except-add" onClick={() => setAdding(true)}><PlusIcon size={16} />{exceptions.length ? `Leave out another ${one}` : `Leave out one ${one}`}</button>}
        </Step>}
      </ol>
    </fieldset>
    <div className="rule-outcome">
      <p className="rule-preview">{action.label} {root.children.length ? <>{many} whose <Sentence words={wordsOf(fields, root)} /></> : <span className="muted">nothing yet</span>}{exceptions.length > 0 && `, with ${plural(exceptions.length, "exception")}`}</p>
      {count && !missing && <div className="rule-count" aria-live="polite">{!matches ? <Working>Counting what fits…</Working>
        : !matches.answer || number === null ? <span className="muted">The {many} could not be counted. You can save the rule anyway.</span>
        : <><span>{number ? <><strong>{number.toLocaleString()}</strong> {number === 1 ? `${one} fits` : `${many} fit`} now.</> : `No ${one} fits now. The rule also covers ${many} that arrive later.`}</span>
          {!!matches.answer.samples?.length && (samples ? <ul className="rule-samples" aria-label="Some of them">{matches.answer.samples.map(sample => <li key={sample.id}><span>{sample.name}</span>{sample.about && <small>{sample.about}</small>}</li>)}</ul>
            : <button type="button" className="link-button" onClick={() => setSamples(true)}>Show some of them</button>)}</>}</div>}
      {danger && <p className="badge-warning rule-warning" role="note">{danger.warning}</p>}
      <div className="form-actions">
        {danger ? <ConfirmButton label={saveLabel} target={`${work.key} ${asKey(root)}`} variant="danger" busy={saving} disabled={nothing} why={nothing && "Nothing is changed"}
          confirmLabel={danger.confirmLabel} onReview={check} description={danger.question} onConfirm={save} />
          : <button type="button" className="primary-btn" disabled={saving || nothing} {...off(nothing && "Nothing is changed")} onClick={() => void save()}>{saveLabel}</button>}
        <button type="button" disabled={saving} onClick={onClose}>Cancel</button>
        <label className="check-row"><input type="checkbox" disabled={saving} checked={draft.enabled} onChange={e => { const enabled = e.target.checked; change(old => ({ ...old, enabled })); }} /> {stored ? "Turned on" : "Turn on right away"}</label>
        {saving && <span className="muted">Saving…</span>}</div>
      {error && <p role="alert">{error}</p>}
    </div>
    {ghost && createPortal(ghost, document.body)}
  </section>;
}
/** Another rule is another question, so an open question closes when the rule changes. */
const asKey = (root: Group) => JSON.stringify(root);
