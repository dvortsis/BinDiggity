import { useEffect, useRef, useState, type RefObject } from "react";
import type { ApiClient } from "../api";
import type { FileRowDto, NewsgroupDto, PolicyExceptionDto, PolicyRuleDto } from "../contracts";
import { ConfirmButton } from "./ConfirmButton";
import { LockIcon, PlusIcon, RefreshIcon } from "./Icons";
import { fileName, useOperation } from "./FileDetails";
import { formatBytes, formatUtc, plural, senderName } from "./format";
import { ACTIONS, isChanged, newWork, RuleBuilder, Sentence, type RuleWork } from "./RuleBuilder";
import { asText, AXES, draftOf, readConditions, readRule, rootOf, wordsOf, type RuleDraft, type RuleStart } from "./ruleModel";
import { numericId, TargetName } from "./RulePicker";
import { switchLabel } from "./ThemesSettings";
import type { UndoNotice } from "./UndoToast";
import { inventoryResponse, ReadStatus, SectionTabs, useResource } from "./WorkspacePanels";
import { off } from "./tip";

const tabs = ["Rules", "Hidden files", "Decision history"] as const;
/** What the server does by itself, or did once, with rules that cannot be made here. */
const VERBS: Record<string, string> = { group_exclude: "Exclude", auto_delete: "Delete the download of" };
const AUTO_DELETE = "Has no effect by itself. To delete downloads of blocked files, use the switch under Settings, Automation.";
const sentenceCase = (key: string) => key.charAt(0).toUpperCase() + key.slice(1).replaceAll("_", " ");
const verbOf = (axis: string) => { const known = AXES.find(a => a === axis); return known ? ACTIONS[known].label : VERBS[axis] ?? `${sentenceCase(axis)}:`; };

type PolicyChange = { deleted: number } | { rule: PolicyRuleDto; exceptions?: PolicyExceptionDto[] };
type Reconcile = (result: PolicyChange) => Promise<void>;
function RuleCard({ client, rule, entries, changed, name, onEdit, fresh }: {
  /** The name of the one file it is about, when that is known already. */
  name?: string; client: ApiClient; rule: PolicyRuleDto; entries: PolicyExceptionDto[]; changed: Reconcile;
  onEdit: (draft: RuleDraft) => void;
  /** It was saved a moment ago. */ fresh?: boolean;
}) {
  const op = useOperation();
  const card = useRef<HTMLLIElement>(null);
  useEffect(() => { if (fresh) card.current?.scrollIntoView?.({ block: "nearest" }); }, [fresh]);
  const axis = AXES.find(a => a === rule.axis);
  // A rule of an axis that is not known here cannot be changed. One that deletes downloads does nothing by itself, so it can only be cleared away.
  const known = Number.isSafeInteger(rule.rule_id) && (rule.target_id === null || Number.isSafeInteger(rule.target_id));
  const editable = known && !!axis;
  const draft = editable ? readRule(rule, entries) : null;
  const expr = readConditions(rule.predicate_json), words = expr && wordsOf(rootOf(expr));
  return <li ref={card} className="rule-card" data-off={!rule.enabled || undefined} data-axis={axis} data-fresh={fresh || undefined}><div className="rule-head">
    <div className="grow"><h3>{verbOf(rule.axis)} {words ? <>files whose <Sentence words={words} /></> : rule.predicate_json ?? <TargetName client={client} kind={rule.target_kind} id={rule.target_id} known={name} lookup={!rule.enabled || (rule.axis !== "hide" && rule.axis !== "block")} />}</h3>
      <small className="muted">{!editable && <><LockIcon size={14} /> Read-only · </>}{[rule.enabled ? "On" : "Off", entries.length > 0 && plural(entries.length, "exception")].filter(Boolean).join(" · ")}
        {rule.axis === "auto_delete" && <> · {AUTO_DELETE}</>}</small></div>
    {known && (editable || rule.axis === "auto_delete") && <div className="row-actions">{editable && <><button aria-label={`Edit rule ${rule.rule_id}`} disabled={op.busy || !draft} {...off(!draft && "This version cannot show its conditions")} onClick={() => onEdit(draft!)}>Edit</button>
      <button aria-label={`Turn ${rule.enabled ? "off" : "on"} rule ${rule.rule_id}`} disabled={op.busy} onClick={() => op.run(async () => {
        await changed(await client.togglePolicy(rule.rule_id, !rule.enabled));
      })}>{rule.enabled ? "Turn off" : "Turn on"}</button></>}
    <ConfirmButton variant="quiet" ariaLabel={`Delete rule ${rule.rule_id}`} label="Delete" target={String(rule.rule_id)} disabled={op.busy}
      description="Delete this rule and its exceptions?" onConfirm={async () => {
        await client.deletePolicy(rule.rule_id); await changed({ deleted: rule.rule_id });
      }} /></div>}</div>
    <details><summary>Exceptions and details</summary>
      {entries.length ? <ul>{entries.map((e, index) => <li key={index}>Except <TargetName client={client} kind={e.target_kind} id={e.target_id} /></li>)}</ul> : <p className="muted">No exceptions.</p>}
      <dl className="rule-facts"><div><dt>Rule ID</dt><dd>{numericId(rule.rule_id)}</dd></div>{rule.rule_revision > 1 && <div><dt>Changed</dt><dd>{plural(rule.rule_revision - 1, "time")}</dd></div>}
        {rule.predicate_json && <div><dt>Conditions as JSON</dt><dd><code>{rule.predicate_json}</code></dd></div>}</dl>
    </details>
    {op.error && <p role="alert">{op.error}</p>}
  </li>;
}
/** Hiding or protecting a file by hand makes a rule of its own, so there can be many. Each looks up its file's name. */
const SINGLE_PAGE = 50;
function Rules({ client, start, started, desk, groups, hiddenFiles, onChanged, onUndoNotice, onReturn }: { started: RefObject<RuleStart | null>; onReturn?: () => void; hiddenFiles: readonly FileRowDto[]; client: ApiClient; start: RuleStart | null; desk: RefObject<RuleWork | null>;
  groups: readonly NewsgroupDto[]; onChanged: () => void; onUndoNotice: (notice: UndoNotice) => void }) {
  const policies = useResource(() => inventoryResponse(client.listPolicies(), "rules", "exceptions"));
  const newRule = useRef<HTMLButtonElement>(null);
  const [work, setWork] = useState<RuleWork | null>(() => start && start !== started.current ? newWork(draftOf(start, start.file && fileName(start.file))) : desk.current);
  const [receipt, setReceipt] = useState<{ text: string; id?: number } | null>(null);
  function show(next: RuleWork | null) { desk.current = next; setWork(next); }
  /** Offers the way back to a rule that nobody has saved. */
  function leave(left: RuleWork | null, message: string) {
    if (left && isChanged(left)) onUndoNotice({ message, undoLabel: "Go back to it", onUndo: () => { show(left); onReturn?.(); } });
  }
  const begun = useRef(false);
  useEffect(() => {
    if (begun.current) return;
    begun.current = true;
    started.current = start;
    const left = desk.current;
    if (start && left?.key !== work?.key) leave(left, "The rule that you had not saved was put aside");
    desk.current = work;
  });
  async function changed(result: PolicyChange) {
    policies.setData(current => {
      if (!current) return current;
      if ("deleted" in result) return { rules: current.rules.filter(rule => rule.rule_id !== result.deleted),
        exceptions: current.exceptions.filter(entry => entry.rule_id !== result.deleted) };
      const { rule: updated, exceptions } = result;
      const rules = current.rules.some(r => r.rule_id === updated.rule_id)
        ? current.rules.map(r => r.rule_id === updated.rule_id ? updated : r) : [...current.rules, updated];
      return { rules, exceptions: exceptions ? [...current.exceptions.filter(entry => entry.rule_id !== updated.rule_id), ...exceptions] : current.exceptions };
    });
    onChanged(); await policies.refresh();
  }
  const [opened, setOpened] = useState<boolean | null>(null);
  const [shown, setShown] = useState(SINGLE_PAGE);
  if (work) return <RuleBuilder key={work.key} {...{ client, groups, work }} onDraft={draft => { if (desk.current?.key === work.key || !desk.current) desk.current = { ...work, draft }; }}
    onClose={() => { const left = desk.current; show(null); leave(left, work.rule ? "Your changes to the rule were not saved" : "The new rule was not saved"); window.setTimeout(() => newRule.current?.focus(), 0); }}
    onSaved={async (rule, draft) => {
      const { target } = draft;
      setReceipt({ id: rule.rule_id, text: `${work.rule ? "Rule saved" : "Rule created"}: ${ACTIONS[draft.axis].label} ${target.kind === "conditions" ? "files whose " + asText(wordsOf(target.root)) : "name" in target && target.name || "the files that you chose"}.` });
      if (target.kind === "logical_file") setOpened(true);
      show(null);
      await changed({ rule, exceptions: draft.exceptions.map(entry => ({ rule_id: rule.rule_id, target_kind: entry.target_kind, target_id: Number(entry.target_id) }) as PolicyExceptionDto) });
    }} />;
  const hiddenNames = new Map(hiddenFiles.map(file => [String(file.file_id), fileName(file)]));
  const rules = policies.data?.rules ?? [];
  const single = rules.filter(rule => rule.target_kind === "logical_file").reverse();
  const conditional = rules.filter(rule => rule.target_kind !== "logical_file");
  const showSingle = opened ?? single.length <= 10;
  const card = (rule: PolicyRuleDto, i: number) => <RuleCard key={Number.isSafeInteger(rule.rule_id) ? rule.rule_id : "unsafe-" + i}
    {...{ client, rule, changed }} fresh={receipt?.id === rule.rule_id} name={rule.target_kind === "logical_file" ? hiddenNames.get(String(rule.target_id)) : undefined} entries={policies.data?.exceptions.filter(e => e.rule_id === rule.rule_id) ?? []}
    onEdit={draft => {
      const { target } = draft, name = hiddenNames.get(String(rule.target_id));
      setReceipt(null); show(newWork(target.kind === "logical_file" && name ? { ...draft, target: { ...target, name } } : draft, rule));
    }} />;
  return <section className="panel"><div className="panel-heading"><h2>Your rules</h2>
      <button type="button" ref={newRule} className="primary-btn" onClick={() => { setReceipt(null); show(newWork()); }}><PlusIcon size={16} /> New rule</button></div>
    <p className="panel-lead">A rule hides, blocks or protects files as they arrive. You put it together from parts.</p>
    <p role="status" className="rule-receipt">{receipt?.text}</p>
    <ReadStatus {...policies} loading={!policies.data && !policies.error} retry={policies.refresh} />
    {policies.data?.rules.length === 0 && <p className="empty-note">No rules yet.</p>}
    {conditional.length > 0 && <ul className="member-list">{conditional.map(card)}</ul>}
    {single.length > 0 && <details className="single-file-rules" open={showSingle} onToggle={e => setOpened(e.currentTarget.open)}>
      <summary>{plural(single.length, "rule")} for single files</summary>
      {showSingle && <><ul className="member-list">{single.slice(0, shown).map(card)}</ul>
        {single.length > shown && <button type="button" onClick={() => setShown(shown + SINGLE_PAGE)}>Show more</button>}</>}</details>}</section>;
}
/** What each recorded change was about. */
const DECISIONS: Record<string, string> = { set_switch: "Automation switch", set_profile: "Resource profile", set_bandwidth: "Bandwidth", set_provider_allowance: "Data allowance",
  reset_provider_usage: "Data usage reset", set_download_history: "Download history", tune_connections: "Number of connections" };
const sentence = (text: string) => { const t = text.trim(); return t && t[0].toUpperCase() + t.slice(1) + (/[.!?]$/.test(t) ? "" : "."); };
function Evidence({ client }: { client: ApiClient }) {
  const events = useResource(() => inventoryResponse(client.listDecisionEvidence(), "events"));
  return <section className="panel"><div className="panel-heading"><h2>Decision history</h2>
      <button className="icon-button" aria-label="Refresh decisions" title="Refresh" onClick={events.refresh}><RefreshIcon size={16} /></button></div>
    <p className="panel-lead">Changes to settings that affect what BinDiggity does by itself, made by you or by the app.</p>
    <ReadStatus {...events} loading={!events.data && !events.error} retry={events.refresh} />
    {!events.error && events.data?.events.length === 0 && <p className="empty-note">Nothing recorded yet.</p>}
    <ul className="member-list decision-list">{events.data?.events.slice().sort((a,b) => b.recorded_at_utc - a.recorded_at_utc || b.event_id - a.event_id).map(ev =>
      <li key={ev.event_id}><time dateTime={new Date(ev.recorded_at_utc * 1000).toISOString()}>{formatUtc(ev.recorded_at_utc)}</time>
        <strong>{DECISIONS[ev.trigger] ?? sentence(ev.trigger.replaceAll("_", " ")).replace(/\.$/, "")}{ev.trigger === "set_switch" && ev.scope_id ? `: ${switchLabel(ev.scope_id)}` : ""}</strong>
        <span>{sentence(ev.reason)}</span></li>)}</ul></section>;
}
export function RulesReviewView({ client, start = null, desk, onReturn, groups = [], onChanged, hidden, onUndoNotice }: {
  client: ApiClient;
  /** What another page wants a rule for. */ start?: RuleStart | null;
  /** Keeps the rule that is being made while another page is shown. */ desk?: RefObject<RuleWork | null>;
  /** Comes back to this page, for a rule that is taken up again later. */ onReturn?: () => void;
  groups?: readonly NewsgroupDto[]; onChanged: () => void;
  hidden: Omit<ReturnType<typeof useResource<{ files: FileRowDto[] }>>, "pending" | "stale"> & { pending?: boolean; stale?: boolean };
  onUndoNotice: (notice: UndoNotice) => void;
}) {
  const [tab, setTab] = useState<typeof tabs[number]>("Rules");
  const own = useRef<RuleWork | null>(null);
  // Coming back from another tab goes on with the same rule.
  const started = useRef<RuleStart | null>(null);
  const op = useOperation();
  return <SectionTabs label="Rules & review" tabs={tabs} value={tab} change={next => {
    setTab(next); if (next === "Hidden files") void hidden.refresh();
  }}>
    {tab === "Rules" && <Rules {...{ client, start, started, groups, onChanged, onUndoNotice, onReturn }} desk={desk ?? own} hiddenFiles={hidden.data?.files ?? []} />}
    {tab === "Decision history" && <Evidence client={client} />}
    {tab === "Hidden files" && <section className="panel"><h2>Hidden files</h2><p className="panel-lead">Files that you or one of your rules hide from every list.</p><ReadStatus {...hidden} loading={!hidden.data && !hidden.error} retry={hidden.refresh} />
      {hidden.data?.files.length === 0 && <p className="empty-note">You have not hidden any files.</p>}
      <ul className="member-list">{hidden.data?.files.map(f => <li className="inventory-row" key={f.file_id}><strong className="grow">{fileName(f)}</strong><small className="muted">{[f.normalized_sender && senderName(f.normalized_sender), f.known_bytes != null && formatBytes(Number(f.known_bytes))].filter(Boolean).join(" · ")}</small>
        <div className="row-actions"><button aria-label={`Unhide ${f.display_filename ?? f.normalized_subject ?? f.file_id}`} disabled={op.busy} onClick={() => op.run(async () => {
          await client.unhideFile(f.file_id); onChanged();
          onUndoNotice({ message: fileName(f) + " is shown again", onUndo: async () => { await client.hideFile(f.file_id); onChanged(); } });
        })}>Show again</button></div></li>)}</ul>{op.error && <p role="alert">{op.error}</p>}</section>}
  </SectionTabs>;
}
