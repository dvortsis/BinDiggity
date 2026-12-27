import { useEffect, useId, useLayoutEffect, useMemo, useReducer, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { ApiError, type ApiClient, type PolicyRequest } from "../api";
import { buildDefaultQueryAst, type CategoryPolicyPlanDto, type FileRowDto, type MemberExpr, type NewsgroupDto, type PolicyRuleDto } from "../contracts";
import { contentTypes } from "./BrowseQueryControls";
import { ConfirmButton } from "./ConfirmButton";
import { fileName, useOperation } from "./FileDetails";
import { formatBytes, plural, senderName } from "./format";
import { BanIcon, CloseIcon, EyeOffIcon, PlusIcon, RedoIcon, ShieldIcon, UndoIcon } from "./Icons";
import { editableTarget, ignoreKey, MODAL_SELECTOR } from "./interaction";
import { useRuleDrag, type Dragged } from "./ruleDrag";
import { Canvas, moveEntries, nameOf, partIcon, type FlowActions } from "./RuleFlow";
import { AXES, copyOf, emptyDraft, find, insert, move, newGroup, PALETTE, payloadOf, readConditions, remove, rootOf, RuleError, slotOf, stepSlot, takesExceptions, toExpr, unwrap, update, wordsOf, wrap,
  type Axis, type Exception, type Group, type RuleDraft, type RuleNode, type Slot, type Words } from "./ruleModel";
import { fieldPart, GROUP_PARTS, type Part } from "./ruleParts";
import { RulePicker, TargetName, type PickKind } from "./RulePicker";
import { off } from "./tip";
import { Working } from "./Working";

export const ACTIONS: Record<Axis, { label: string; help: string }> = {
  hide: { label: "Hide", help: "Keeps matching files out of every list." },
  block: { label: "Block", help: "Hides matching files and stops them from being fetched or downloaded." },
  protect: { label: "Protect", help: "Keeps matching files when old posts are cleaned up or downloads are deleted." },
};
const ACTION_ICONS = { hide: EyeOffIcon, block: BanIcon, protect: ShieldIcon };

/** A rule that is being made or changed. It outlives the page, so that a look at another one loses nothing. */
export interface RuleWork {
  key: number;
  /** The stored rule, or null for a new one. */
  rule: Pick<PolicyRuleDto, "rule_id" | "rule_revision"> | null;
  /** How it is stored, or how the new one began. */
  saved: RuleDraft;
  draft: RuleDraft;
}
let works = 0;
export const newWork = (saved: RuleDraft = emptyDraft(), rule: RuleWork["rule"] = null, draft = saved): RuleWork => ({ key: ++works, rule, saved, draft });

/** The rule as it would be stored, or as far as it goes. Names and the order of clicks make no difference. */
const essence = (draft: RuleDraft) => JSON.stringify(draft, (key, value: unknown) => key === "id" && typeof value === "number" ? undefined : key === "name" ? undefined : value);
export const isChanged = ({ saved, draft }: RuleWork) => essence(saved) !== essence(draft);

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
const SAMPLES = 5;
/** Counts the files that fit, once the reader pauses. The answer for older conditions goes away with them. */
function useCount(client: ApiClient, expr: string | null) {
  const [found, setFound] = useState<{ expr: string; plan?: CategoryPolicyPlanDto; failed?: boolean } | null>(null);
  useEffect(() => {
    if (!expr) return;
    const stop = new AbortController();
    const done = (answer: { plan?: CategoryPolicyPlanDto; failed?: boolean }) => { if (!stop.signal.aborted) setFound({ expr, ...answer }); };
    const timer = window.setTimeout(() => void client.planCategoryPolicy({ action: "hide", predicates: [JSON.parse(expr) as MemberExpr] }, stop.signal)
      .then(plan => done({ plan }), () => done({ failed: true })), PAUSE_MS);
    return () => { window.clearTimeout(timer); stop.abort(); };
  }, [client, expr]);
  return found?.expr === expr ? found : null;
}

/** Some of the files, on demand. */
function Samples({ client, expr }: { client: ApiClient; expr: string }) {
  const [files, setFiles] = useState<FileRowDto[] | null>(null);
  const op = useOperation();
  useEffect(() => setFiles(null), [expr]);
  const read = () => op.run(async () => {
    const pages = await Promise.all(contentTypes.map(type => client.queryCatalog({ ast: { ...buildDefaultQueryAst(type), member_selector: JSON.parse(expr) as MemberExpr, page_size: SAMPLES } })));
    // One of each type first, because a rule can be about several.
    const lists = pages.map(page => page.items.flatMap(item => "file_id" in item ? [item as FileRowDto] : []));
    setFiles(Array.from({ length: SAMPLES }, (_, i) => lists.flatMap(list => list.slice(i, i + 1))).flat().slice(0, SAMPLES));
  });
  return <>{!files && <button type="button" className="link-button" disabled={op.busy} onClick={read}>Show some of them</button>}
    {op.error && <p role="alert">{op.error}</p>}
    {files && (files.length ? <ul className="rule-samples" aria-label="Some of the files">{files.map(file => <li key={file.file_id}><span>{fileName(file)}</span>
      <small>{[file.normalized_sender && senderName(file.normalized_sender), file.known_bytes != null && formatBytes(Number(file.known_bytes))].filter(Boolean).join(" · ")}</small></li>)}</ul>
      : <p className="muted">None of them is in your lists. They may be hidden already.</p>)}</>;
}

export function Sentence({ words }: { words: Words }) {
  return <>{words.map(({ text, part }, i) => part ? <b key={i}>{text}</b> : <span key={i}>{text}</span>)}</>;
}

// ---- The builder ----

function Step({ kind, title, children }: { kind: "when" | "then" | "except"; title: ReactNode; children: ReactNode }) {
  const id = useId();
  return <li className="rule-step" data-step={kind}><section aria-labelledby={id}><h3 id={id}>{title}</h3>{children}</section></li>;
}

function Palette({ actions }: { actions: Pick<FlowActions, "add" | "begin"> }) {
  const button = (part: Part) => { const Icon = partIcon(part);
    return <li key={part.key}><button type="button" className="rule-block" title={part.detail} onPointerDown={event => actions.begin(event, { label: part.label, make: part.make })} onClick={() => actions.add(part)}>
      <Icon size={16} />{part.label}</button></li>; };
  return <aside className="rule-palette" aria-label="Parts"><p className="muted">Drag a part into the rule, or click it to add it at the end.</p>
    {PALETTE.map(({ title, fields, more }) => { const list = <ul>{fields.map(field => button(fieldPart(field)))}</ul>;
      return more ? <details key={title}><summary>{title}</summary>{list}</details> : <section key={title}><h4>{title}</h4>{list}</section>; })}
    <section><h4>Groups</h4><ul>{GROUP_PARTS.map(button)}</ul></section></aside>;
}

/** The conditions as they are stored, for a rule that is copied or written by hand. */
function Json({ text, onUse }: { text: string | null; onUse: (expr: MemberExpr) => void }) {
  const [typed, setTyped] = useState<string | null>(null);
  const [error, setError] = useState("");
  const id = useId();
  return <details className="rule-json"><summary>Conditions as JSON</summary>
    <label className="visually-hidden" htmlFor={id}>Conditions as JSON</label>
    <textarea id={id} rows={5} spellCheck={false} value={typed ?? text ?? ""} aria-invalid={!!error || undefined} aria-describedby={error ? id + "error" : undefined} onChange={event => { setTyped(event.target.value); setError(""); }} />
    {error && <p role="alert" id={id + "error"}>{error}</p>}
    {typed !== null && <div className="row-inline"><button type="button" onClick={() => {
      const expr = readConditions(typed);
      if (expr) { onUse(expr); setTyped(null); } else setError("These are not conditions that BinDiggity knows. Compare them with those of another rule.");
    }}>Use these conditions</button><button type="button" className="quiet-btn" onClick={() => { setTyped(null); setError(""); }}>Undo changes</button></div>}</details>;
}

export function RuleBuilder({ client, groups, work, onDraft, onSaved, onClose }: {
  client: ApiClient; groups: readonly NewsgroupDto[]; work: RuleWork;
  onDraft: (draft: RuleDraft) => void;
  onSaved: (rule: PolicyRuleDto, draft: RuleDraft) => Promise<void>;
  onClose: () => void;
}) {
  const { rule, saved } = work;
  const [{ past, now: draft, future }, dispatch] = useReducer(history, work.draft, (now): History => ({ past: [], now, future: [] }));
  const { target, axis, exceptions } = draft;
  const root = target.kind === "conditions" ? target.root : null;
  /** The one file or set, for a rule without conditions. */
  const one = target.kind === "conditions" ? null : { kind: target.kind === "other" ? target.target_kind : target.kind, id: target.id, name: "name" in target ? target.name : undefined };
  const [problem, setProblem] = useState<{ id: number; message: string } | null>(null);
  const [said, setSaid] = useState("");
  const [adding, setAdding] = useState(false);
  const [deletes, setDeletes] = useState(false);
  const op = useOperation();
  const id = useId();
  const frame = useRef<HTMLElement>(null), canvas = useRef<HTMLDivElement>(null);
  const focus = useRef<{ id: number; on: "value" | "grip" } | "canvas" | null>(null);
  const report = useRef(onDraft);
  report.current = onDraft;
  useEffect(() => report.current(draft), [draft]);
  useEffect(() => { frame.current?.querySelector<HTMLElement>("h2")?.focus(); }, []);
  // After every change the focus goes along with the part that it was about.
  useLayoutEffect(() => {
    const wanted = focus.current;
    focus.current = null;
    if (!wanted) return;
    const part = wanted !== "canvas" && canvas.current?.querySelector<HTMLElement>(`[data-node="${wanted.id}"]`);
    const place = part ? (wanted.on === "grip" ? [".rule-grip"] : VALUE).map(what => part.querySelector<HTMLElement>(what)).find(Boolean)
      : [...canvas.current?.querySelectorAll<HTMLElement>(".rule-add input") ?? []].at(-1) ?? canvas.current?.querySelector<HTMLElement>("input, button");
    place?.focus({ preventScroll: true });
    (part || place)?.scrollIntoView?.({ block: "nearest" });
  }, [draft, problem]);
  useEffect(() => {
    if (axis !== "block") return;
    let current = true;
    void Promise.resolve(client.listAutomationSwitches()).then(({ switches }) => { if (current) setDeletes(switches.some(s => s.switch_key === "auto_delete_on_block" && s.enabled)); }).catch(() => {});
    return () => { current = false; };
  }, [client, axis]);

  function change(to: (draft: RuleDraft) => RuleDraft, key?: string) { setProblem(null); dispatch({ do: "change", to, key }); }
  function travel(where: "undo" | "redo") { setProblem(null); setSaid(where === "undo" ? "Undone" : "Done again"); dispatch({ do: where }); }
  const changeRoot = (to: (root: Group) => Group | null, key?: string) => change(old => {
    if (old.target.kind !== "conditions") return old;
    const next = to(old.target.root);
    return next && next !== old.target.root ? { ...old, target: { kind: "conditions", root: next } } : old;
  }, key);
  const pick = (next: RuleDraft["target"]) => { focus.current = "canvas"; change(old => ({ ...old, target: next })); };

  function place(node: RuleNode, name: string, to?: Slot) {
    focus.current = { id: node.id, on: "value" };
    setSaid(`Added ${name}`);
    changeRoot(old => insert(old, node, to ?? { group: old.id, index: old.children.length }));
  }
  function moved(node: number, to: Slot | null) {
    if (!root) return;
    const next = to && move(root, node, to);
    if (!next) return;
    focus.current = { id: node, on: "grip" };
    const at = slotOf(next, node)!, around = find(next, at.group) as Group;
    setSaid(`Moved to place ${at.index + 1} of ${around.children.length}${around.id === next.id ? "" : ` in the ${nameOf(around)}`}`);
    changeRoot(() => next);
  }
  function drop(item: Dragged, to: Slot) { if ("id" in item) moved(item.id, to); else place(item.make(), item.label, to); }
  const { held, over, begin, ghost } = useRuleDrag(canvas, drop);
  function removeNode(node: number) {
    if (!root) return;
    const at = slotOf(root, node), found = find(root, node);
    if (!at || !found) return;
    const beside = (find(root, at.group) as Group).children, next = beside[at.index + 1] ?? beside[at.index - 1];
    focus.current = next ? { id: next.id, on: "grip" } : at.group === root.id ? "canvas" : { id: at.group, on: "grip" };
    setSaid(`Removed ${nameOf(found)}. Undo brings it back.`);
    changeRoot(old => remove(old, node));
  }
  const actions: FlowActions = {
    client, groups, held, over, problem, begin, remove: removeNode,
    change: (node, to, key) => changeRoot(old => update(old, node, to), key),
    add: (part, to) => place(part.make(), part.label, to),
    step: (node, by) => { if (root) moved(node, stepSlot(root, node, by)); },
    menu: node => {
      const found = root && find(root, node);
      if (!root || !found) return [];
      const again = (to: (root: Group) => Group) => { focus.current = { id: node, on: "grip" }; changeRoot(to); };
      return [...moveEntries(!!stepSlot(root, node, -1), !!stepSlot(root, node, 1), by => moved(node, stepSlot(root, node, by))), "separator",
        { label: "Put in a group", run: () => again(old => wrap(old, node, "any")) },
        found.kind === "group" && { label: "Take the group apart", disabled: !found.children.length, why: !found.children.length && "It is empty", run: () => { focus.current = "canvas"; changeRoot(old => unwrap(old, node)); } },
        { label: "Duplicate", run: () => { const at = slotOf(root, node)!; place(copyOf(found), nameOf(found), { ...at, index: at.index + 1 }); } }, "separator",
        { label: "Remove", icon: CloseIcon, run: () => removeNode(node) }];
    },
  };

  /** The conditions, as far as they are complete. */
  const expr = useMemo(() => { if (!root) return null; try { return JSON.stringify(toExpr(root)); } catch { return null; } }, [root]);
  const count = useCount(client, expr);
  const number = count?.plan?.affected_files, copies = count?.plan?.local_copies_count;
  const changed = isChanged({ ...work, draft });
  const danger = axis === "block" && draft.enabled && deletes && !(copies === 0);

  function complain(err: RuleError) {
    // The outermost group stands for the whole canvas.
    focus.current = !err.id || err.id === root?.id ? "canvas" : { id: err.id, on: "value" };
    setProblem({ id: err.id, message: err.message });
  }
  function check(): PolicyRequest | null {
    try { return payloadOf(draft); }
    catch (err) { if (!(err instanceof RuleError)) throw err; complain(err); return null; }
  }
  const save = (payload: PolicyRequest) => op.run(async () => {
    let answer;
    try { answer = rule ? await client.updatePolicy(rule.rule_id, { ...payload, rule_revision: rule.rule_revision }) : await client.createPolicy(payload); }
    catch (err) {
      if (err instanceof ApiError && err.status === 409) throw new Error("This rule was changed elsewhere since you opened it. Cancel, and open it again to see how it is now.");
      if (err instanceof ApiError && err.status === 404) throw new Error("This rule was deleted elsewhere since you opened it.");
      throw err;
    }
    await onSaved(answer.rule, draft);
  }, "Saving");
  const saveLabel = rule ? "Save rule" : "Create rule";
  const nothing = !!rule && !changed;

  // On the page and not on the builder, because the part that had the focus can be gone.
  const go = useRef(travel);
  go.current = travel;
  useEffect(() => {
    const keys = (event: KeyboardEvent) => {
      // A text field takes back its own typing.
      if (ignoreKey(event, true) || editableTarget(event.target) || !event.ctrlKey || event.altKey || document.querySelector(MODAL_SELECTOR)) return;
      const key = event.key.toLowerCase();
      const wanted = key === "z" ? event.shiftKey ? "redo" : "undo" : key === "y" ? "redo" : null;
      if (!wanted) return;
      event.preventDefault(); go.current(wanted);
    };
    document.addEventListener("keydown", keys);
    return () => document.removeEventListener("keydown", keys);
  }, []);

  // The server does not describe what is hidden or blocked already.
  const oneName = one && one.id !== null && <TargetName client={client} kind={one.kind} id={one.id} known={one.name} lookup={!rule || axis === "protect"} />;
  const single = (kind: PickKind, label: string) => <button type="button" className="link-button" onClick={() => pick({ kind, id: null })}>{label}</button>;
  return <section className="panel rule-builder" ref={frame} aria-labelledby={id} data-axis={axis}>
    <div className="panel-heading"><h2 id={id} tabIndex={-1}>{rule ? "Edit rule" : "New rule"}</h2>
      {rule && changed && <button type="button" className="quiet-btn" title="Goes back to the rule as it was saved" onClick={() => { setSaid("Back to the saved rule"); change(() => saved); }}>Undo changes</button>}
      <button type="button" className="icon-button" aria-label="Undo" title={"Undo\nCtrl+Z"} disabled={!past.length} {...off(!past.length && "Nothing to undo")} onClick={() => travel("undo")}><UndoIcon size={16} /></button>
      <button type="button" className="icon-button" aria-label="Redo" title={"Redo\nCtrl+Y"} disabled={!future.length} {...off(!future.length && "Nothing to redo")} onClick={() => travel("redo")}><RedoIcon size={16} /></button></div>
    <p role="status" className="visually-hidden">{said}</p>
    <fieldset disabled={op.busy} className="rule-bench" data-single={!root || undefined}><legend className="visually-hidden">Rule</legend>
      {root && <Palette actions={actions} />}
      <ol className="rule-flow">
        <Step kind="when" title="When a file fits">
          <div ref={canvas} className="rule-canvas">{root ? <>
            <Canvas root={root} actions={actions} />
            {!root.children.length && <p className="muted rule-single">Or make a rule for {single("logical_file", "one file")} or {single("real_set", "one set")}.</p>}</>
            : one && one.id === null ? <><RulePicker key={one.kind} client={client} kind={one.kind as PickKind} onPick={(id, name) => pick({ kind: one.kind as PickKind, id, name })} />
              {problem && <p className="rule-problem" role="alert">{problem.message}</p>}
              <button type="button" className="link-button" onClick={() => pick({ kind: "conditions", root: newGroup("all") })}>Use conditions instead</button></>
            : <div className="rule-part"><strong className="rule-picked">{oneName}</strong>
              <span className="rule-tools"><button type="button" onClick={() => pick(one!.kind === "real_set" || one!.kind === "logical_file" ? { kind: one!.kind, id: null } : { kind: "conditions", root: newGroup("all") })}>Choose another</button></span></div>}</div>
        </Step>
        <Step kind="then" title="Then">
          <div className="rule-actions" role="radiogroup" aria-label="Action">{AXES.map(one => { const Icon = ACTION_ICONS[one];
            return <label key={one} className="rule-action" data-axis={one}><input type="radio" name={id + "axis"} value={one} checked={axis === one} onChange={() => change(old => ({ ...old, axis: one }))} />
              <span><strong><Icon size={16} />{ACTIONS[one].label}</strong><small>{ACTIONS[one].help}</small></span></label>; })}</div>
        </Step>
        {takesExceptions(draft) && <Step kind="except" title="Except">
          {exceptions.length > 0 && <ul className="rule-exceptions">{exceptions.map(entry => <li key={entry.target_kind + entry.target_id} className="rule-part"><span className="rule-picked"><TargetName client={client} kind={entry.target_kind} id={entry.target_id} known={entry.name} /></span>
            <span className="rule-tools"><button type="button" className="icon-button" aria-label={`Remove exception ${entry.name ?? entry.target_id}`} title="Remove" onClick={() => change(old => ({ ...old, exceptions: old.exceptions.filter(other => other !== entry) }))}><CloseIcon size={16} /></button></span></li>)}</ul>}
          {adding ? <div className="rule-exception-form"><RulePicker client={client} kind="logical_file" onPick={(target_id, name) => {
            const added: Exception = { target_kind: "logical_file", target_id, name };
            change(old => old.exceptions.some(one => one.target_kind === added.target_kind && one.target_id === target_id) ? old : { ...old, exceptions: [...old.exceptions, added] });
            setAdding(false);
          }} /><button type="button" className="quiet-btn" onClick={() => setAdding(false)}>Cancel</button></div>
            : <button type="button" className="quiet-btn rule-except-add" onClick={() => setAdding(true)}><PlusIcon size={16} />{exceptions.length ? "Leave out another file" : "Leave out a file"}</button>}
        </Step>}
      </ol>
    </fieldset>
    <div className="rule-outcome">
      <p className="rule-preview">{ACTIONS[axis].label} {root ? root.children.length ? <>files whose <Sentence words={wordsOf(root)} /></> : <span className="muted">nothing yet</span>
        : one?.id == null ? <span className="muted">nothing yet</span> : <b>{oneName}</b>}
        {takesExceptions(draft) && exceptions.length > 0 && `, with ${plural(exceptions.length, "exception")}`}</p>
      {expr && <div className="rule-count" aria-live="polite">{!count ? <Working key={expr}>Counting the files that fit…</Working>
        : typeof number !== "number" ? <span className="muted">The files could not be counted. You can save the rule anyway.</span>
        : <><span>{number ? <><strong>{number.toLocaleString()}</strong> {number === 1 ? "file fits" : "files fit"} now{copies ? `, ${copies.toLocaleString()} of them downloaded` : ""}.</> : "No file fits now. The rule also covers files that arrive later."}</span>
          {number > 0 && <Samples client={client} expr={expr} />}</>}</div>}
      {root && <Json text={expr} onUse={expr => { setSaid("The conditions were replaced"); changeRoot(() => rootOf(expr)); }} />}
      {danger && <p className="badge-warning rule-warning" role="note">The downloads of these files are deleted from disk, because “Delete downloads of blocked files” is on under Settings, Automation.</p>}
      <div className="form-actions">
        {danger ? <ConfirmButton label={saveLabel} target={`${rule?.rule_id ?? "new"} ${expr ?? ""}`} variant="danger" busy={op.busy} disabled={nothing} why={nothing && "Nothing is changed"}
          confirmLabel={saveLabel + " and delete downloads"} onReview={() => !!check()}
          description={copies ? `Delete ${plural(copies, "downloaded copy", "downloaded copies")}${count?.plan?.local_copies_bytes ? ` (${formatBytes(count.plan.local_copies_bytes)})` : ""} from disk? They cannot be brought back.` : "Delete the downloaded copies of these files from disk? They cannot be brought back."}
          onConfirm={() => { const payload = check(); if (payload) return save(payload); }} />
          : <button type="button" className="primary-btn" disabled={op.busy || nothing} {...off(nothing && "Nothing is changed")} onClick={() => { const payload = check(); if (payload) void save(payload); }}>{saveLabel}</button>}
        <button type="button" disabled={op.busy} onClick={onClose}>Cancel</button>
        <label className="check-row"><input type="checkbox" disabled={op.busy} checked={draft.enabled} onChange={e => { const enabled = e.target.checked; change(old => ({ ...old, enabled })); }} /> {rule ? "Turned on" : "Turn on right away"}</label>
        {op.pending && <span className="muted">{op.pending}</span>}</div>
      {op.error && <p role="alert">{op.error}</p>}
    </div>
    {ghost && createPortal(ghost, document.body)}
  </section>;
}
