import { useId, useState } from "react";
import type { ApiClient } from "../api";
import type { FileRowDto, MemberExpr, PolicyExceptionDto, PolicyRuleDto } from "../contracts";
import { ConfirmButton } from "./ConfirmButton";
import { RefreshIcon } from "./Icons";
import { fileName, useOperation } from "./FileDetails";
import { isMemberExpr, normalizePredicateText } from "./queryValidation";
import { formatUtc } from "./StorageBackupPanel";
import { humanizeKey } from "./ThemesSettings";
import type { UndoNotice } from "./UndoToast";
import { inventoryResponse, ReadStatus, SectionTabs, useResource } from "./WorkspacePanels";
import { validTargetId } from "./WorkflowViews";

const tabs = ["Rules", "Hidden files", "Decision evidence"] as const;
const axes = ["hide", "block", "protect", "auto_delete"] as const;
const targets = { content_type: "Content Type", extension: "Extension", sender: "Sender", group: "Group", subject: "Subject",
  completeness: "Completeness", size: "Size (min/max MB)", logical_file: "Logical File", real_set: "Real Set", predicate: "Custom Predicate JSON" };
const choices = { content_type: ["photos", "videos", "archives", "unidentified"],
  completeness: ["structurally_complete", "known_incomplete", "unknown"] };
const exceptions = ["logical_file", "membership", "real_set", "source_observation"] as const;
type Target = keyof typeof targets;

function describe(expr: MemberExpr): string {
  if (expr.node === "not") return "NOT (" + describe(expr.value) + ")";
  if (expr.node !== "leaf") {
    if (!expr.value.length) return expr.node === "and" ? "always true" : "always false";
    return expr.node.toUpperCase() + " (" + expr.value.map(describe).join(", ") + ")";
  }
  const p = expr.value;
  const field = p.field === "sender" ? "normalized sender" : p.field.replaceAll("_", " ");
  switch (p.op) {
    case "contains": return field + " contains “" + p.value + "” (case-sensitive)";
    case "eq": return p.field === "group_name" ? field + " is exactly “" + p.value + "” (case-sensitive)" :
      humanizeKey(p.field) + " = " + JSON.stringify(p.value);
    case "none_in_collection": return field + " has no entry equal to “" + p.value + "” (case-sensitive)";
    case "gte_i64":
    case "lte_i64": return (p.field === "size_bytes" ? "Size" : field) + (p.op === "gte_i64" ? " >= " : " <= ") +
      (p.field === "size_bytes" ? p.value / 1_000_000 + " MB" : p.value);
    default: return field + " " + p.op.replaceAll("_", " ");
  }
}

function compile(target: Target, input: string, file: FileRowDto | null, maximum: string) {
  if (target === "real_set" || target === "logical_file") {
    const id = input.trim();
    if (!validTargetId(id)) throw new Error("Enter a decimal target ID between 1 and 9223372036854775807.");
    return { target_kind: target, target_id: id, predicate_json: null,
      summary: target === "real_set" ? "set " + id : file?.file_id === id ? "file " + fileName(file) + " (" + id + ")" : "file " + id };
  }
  let expression: MemberExpr;
  if (target === "predicate") {
    if (new TextEncoder().encode(input).length > 65536) throw new Error("The predicate exceeds 64 KiB.");
    let raw: unknown;
    try { raw = JSON.parse(input); } catch { throw new Error("Enter valid MemberExpr JSON."); }
    if (!isMemberExpr(raw)) throw new Error("Invalid MemberExpr node, operator, field or value.");
    expression = raw;
  } else if (target === "size") {
    const bounds: MemberExpr[] = [];
    for (const [op, raw] of [["gte_i64", input], ["lte_i64", maximum]] as const) {
      if (!raw.trim()) continue;
      const bytes = Math.round(Number(raw) * 1_000_000);
      if (!Number.isSafeInteger(bytes) || bytes < 0) throw new Error("Enter a valid nonnegative size in MB.");
      bounds.push({ node: "leaf", value: { op, field: "size_bytes", value: bytes } });
    }
    if (!bounds.length) throw new Error("Enter a minimum or maximum size.");
    if (bounds.length === 2 && Number(input) > Number(maximum)) throw new Error("Minimum size exceeds maximum size.");
    expression = bounds.length === 1 ? bounds[0] : { node: "and", value: bounds };
  } else {
    const value = normalizePredicateText(target, input.trim());
    if (!value) throw new Error("Enter a value for " + targets[target] + ".");
    expression = { node: "leaf", value: { op: target === "sender" || target === "subject" ? "contains" : "eq",
      field: target === "group" ? "group_name" : target, value } };
  }
  const predicate_json = JSON.stringify(expression);
  if (new TextEncoder().encode(predicate_json).length > 65536) throw new Error("The compiled predicate exceeds 64 KiB.");
  return { target_kind: "predicate", target_id: null, predicate_json, summary: "files whose " + describe(expression) };
}

type PolicyChange = { deleted: number } | { rule: PolicyRuleDto } | { exception: PolicyExceptionDto };
type Reconcile = (result: PolicyChange) => Promise<void>;
function RuleAuthor({ client, initialFile, changed }: { client: ApiClient; initialFile: FileRowDto | null; changed: Reconcile }) {
  const [axis, setAxis] = useState<typeof axes[number]>(initialFile ? "protect" : "hide");
  const [target, setTarget] = useState<Target>(initialFile ? "logical_file" : "sender");
  const [input, setInput] = useState(initialFile?.file_id ?? "");
  const [maximum, setMaximum] = useState("");
  const [enabled, setEnabled] = useState(true);
  const [receipt, setReceipt] = useState("");
  const op = useOperation();
  let draft, validation;
  try { draft = compile(target, input, initialFile, maximum); }
  catch (err) { validation = (err as Error).message; }
  const validationId = useId();
  const criteriaProps = { "aria-invalid": Boolean(validation), "aria-describedby": validation ? validationId : undefined };
  const payload = draft && { axis, target_kind: draft.target_kind, target_id: draft.target_id, predicate_json: draft.predicate_json, enabled };
  return <section className="panel rule-author"><h2>Create a rule</h2>
    <fieldset disabled={op.busy}><legend className="visually-hidden">Rule criteria</legend>
    <label>Action<select value={axis} onChange={e => setAxis(e.target.value as typeof axes[number])}>
      {axes.map(a => <option key={a} value={a}>{humanizeKey(a)}</option>)}</select></label>
    <label>Target<select value={target} onChange={e => { const next = e.target.value as Target; setTarget(next); setMaximum("");
      setInput(next === "content_type" || next === "completeness" ? choices[next][0] : ""); }}>
      {Object.entries(targets).map(([id, label]) => <option key={id} value={id}>{label}</option>)}</select></label>
    {target === "predicate" ? <details open><summary>Custom predicate editor</summary><label>MemberExpr JSON (64 KiB maximum)
      <textarea rows={5} {...criteriaProps} value={input} onChange={e => setInput(e.target.value)} /></label></details> :
      target === "size" ? <><label>Minimum MB<input type="number" min="0" step="any" {...criteriaProps} value={input} onChange={e => setInput(e.target.value)} /></label>
        <label>Maximum MB<input type="number" min="0" step="any" {...criteriaProps} value={maximum} onChange={e => setMaximum(e.target.value)} /></label></> :
      target === "content_type" || target === "completeness" ? <label>{targets[target]}<select {...criteriaProps} value={input} onChange={e => setInput(e.target.value)}>
        {choices[target].map(value => <option key={value} value={value}>{humanizeKey(value)}</option>)}</select></label> :
      <label>{target === "sender" ? "Sender substring" : target === "group" ? "Exact group name" :
        target === "extension" ? "Extension" : target === "subject" ? "Subject substring" : "Target ID"}
        <input {...criteriaProps} value={input} inputMode={target === "real_set" || target === "logical_file" ? "numeric" : "text"} onChange={e => setInput(e.target.value)} /></label>}
    <label className="check-row"><input type="checkbox" checked={enabled} onChange={e => setEnabled(e.target.checked)} /> Enabled when created</label></fieldset>
    <h3>Rule Preview</h3><p id={validationId} aria-live="polite">{draft ? humanizeKey(axis) + " " + draft.summary + ". This rule will be " +
      (enabled ? "enabled" : "disabled") + " when created." : validation}</p>
    {payload && <details><summary>Advanced · Compiled JSON</summary><pre>{JSON.stringify(payload, null, 2)}</pre>
      {payload.predicate_json && <pre>{payload.predicate_json}</pre>}</details>}
    <button className="primary-btn" disabled={!payload || op.busy} onClick={() => payload && op.run(async () => {
      const { rule } = await client.createPolicy(payload); setReceipt("Created rule " + numericId(rule.rule_id) + ".");
      await changed({ rule });
    })}>Create Rule</button><p role="status">{receipt}</p>{op.error && <p role="alert">{op.error}</p>}
  </section>;
}

function numericId(id: number) { return Number.isSafeInteger(id) ? String(id) : "unsupported ID precision"; }
function RuleCard({ client, rule, entries, changed }: {
  client: ApiClient; rule: PolicyRuleDto; entries: PolicyExceptionDto[]; changed: Reconcile;
}) {
  const [kind, setKind] = useState<string>("logical_file");
  const [id, setId] = useState("");
  const op = useOperation();
  const exceptionErrorId = useId();
  const invalidId = id !== "" && !validTargetId(id);
  const editable = axes.some(a => a === rule.axis) && Number.isSafeInteger(rule.rule_id) &&
    (rule.target_id === null || Number.isSafeInteger(rule.target_id));
  let summary = rule.predicate_json;
  if (summary) {
    try { const expression: unknown = JSON.parse(summary); if (isMemberExpr(expression)) summary = describe(expression); }
    catch { /* Preserve the recorded predicate text. */ }
  }
  return <li className="rule-card"><div className="rule-head"><div className="grow row-inline"><strong>Rule {numericId(rule.rule_id)}</strong>
    <span className="badge">{rule.axis === "auto_delete" ? rule.axis : humanizeKey(rule.axis)}</span>
    <small className="muted">{rule.enabled ? "Enabled" : "Disabled"}{!editable && " · Read-only"} · Revision {rule.rule_revision}</small></div>
    {editable && <div className="row-actions"><button aria-label={`${rule.enabled ? "Disable" : "Enable"} rule ${rule.rule_id}`} disabled={op.busy} onClick={() => op.run(async () => {
      await changed(await client.togglePolicy(rule.rule_id, !rule.enabled));
    })}>{rule.enabled ? "Disable" : "Enable"}</button>
    <ConfirmButton ariaLabel={`Delete rule ${rule.rule_id}`} label="Delete Rule" target={String(rule.rule_id)} disabled={op.busy}
      description={`Delete ${rule.axis} rule ${rule.rule_id}?`} onConfirm={async () => {
        await client.deletePolicy(rule.rule_id); await changed({ deleted: rule.rule_id });
      }} /></div>}</div>
    <p>{rule.target_kind === "predicate" ? "Files whose" : humanizeKey(rule.target_kind)} {rule.target_id !== null && numericId(rule.target_id)} {summary}</p>
    {rule.predicate_json && <details><summary>Recorded predicate JSON</summary><code>{rule.predicate_json}</code></details>}
    <details open={entries.length > 0 || undefined}><summary>Exceptions{entries.length > 0 && ` (${entries.length})`}</summary>{!Number.isSafeInteger(rule.rule_id) ? <p>Cannot identify exceptions at this precision.</p> :
      entries.length ? <ul>{entries.map((e, index) => <li key={index}>{humanizeKey(e.target_kind)} {numericId(e.target_id)}</li>)}</ul> : <p className="muted">No exceptions.</p>}
    {editable && <div className="field-row"><label>Exception target<select value={kind} onChange={e => setKind(e.target.value)}>
      {exceptions.map(k => <option key={k} value={k}>{humanizeKey(k)}</option>)}</select></label>
      <label>Exception target ID<input inputMode="numeric" aria-invalid={invalidId} aria-describedby={invalidId ? exceptionErrorId : undefined} value={id} onChange={e => setId(e.target.value)} /></label>
      {invalidId && <small id={exceptionErrorId}>Enter a decimal target ID between 1 and 9223372036854775807.</small>}
      <ConfirmButton ariaLabel={`Add exception to rule ${rule.rule_id}`} label="Add Exception" disabled={op.busy || !validTargetId(id)} target={JSON.stringify([rule.rule_id, kind, id])}
        description={`Except ${humanizeKey(kind)} ${id.trim()} from rule ${rule.rule_id}?`}
        onConfirm={async () => { await changed(await client.addPolicyException(rule.rule_id, kind, id.trim())); setId(""); }} variant="default" /></div>}</details>
    {op.error && <p role="alert">{op.error}</p>}
  </li>;
}
function Rules({ client, initialFile, onChanged }: { client: ApiClient; initialFile: FileRowDto | null; onChanged: () => void }) {
  const policies = useResource(() => inventoryResponse(client.listPolicies(), "rules", "exceptions"));
  async function changed(result: PolicyChange) {
    policies.setData(current => {
      if (!current) return current;
      if ("deleted" in result) return { rules: current.rules.filter(rule => rule.rule_id !== result.deleted),
        exceptions: current.exceptions.filter(entry => entry.rule_id !== result.deleted) };
      if ("exception" in result) return { ...current, exceptions: [...current.exceptions, result.exception] };
      const updated = result.rule;
      const rules = current.rules.some(r => r.rule_id === updated.rule_id)
        ? current.rules.map(r => r.rule_id === updated.rule_id ? updated : r) : [...current.rules, updated];
      return { ...current, rules };
    });
    onChanged(); await policies.refresh();
  }
  return <div className="section-columns"><RuleAuthor {...{ client, initialFile, changed }} />
    <section className="panel panel-main"><h2>Policy rules</h2><ReadStatus {...policies} loading={!policies.data && !policies.error} retry={policies.refresh} />
      {policies.data?.rules.length === 0 && <p className="empty-note">No policy rules.</p>}
      <ul className="member-list">{policies.data?.rules.map((rule, i) => <RuleCard key={Number.isSafeInteger(rule.rule_id) ? rule.rule_id : "unsafe-" + i}
        {...{ client, rule, changed }} entries={policies.data?.exceptions.filter(e => e.rule_id === rule.rule_id) ?? []} />)}</ul></section></div>;
}
function Evidence({ client }: { client: ApiClient }) {
  const events = useResource(() => inventoryResponse(client.listDecisionEvidence(), "events"));
  return <section className="panel"><div className="panel-heading"><h2>Decision evidence</h2><button onClick={events.refresh}><RefreshIcon size={16} />Refresh</button></div>
    <ReadStatus {...events} loading={!events.data && !events.error} retry={events.refresh} />
    {!events.error && events.data?.events.length === 0 && <p className="empty-note">No recorded decisions.</p>}
    <ul className="member-list">{events.data?.events.slice().sort((a,b) => b.recorded_at_utc - a.recorded_at_utc || b.event_id - a.event_id).map(ev =>
      <li key={ev.event_id}><strong>{ev.trigger}</strong> <small className="muted">{formatUtc(ev.recorded_at_utc)} · Policy version {ev.policy_version}
        {ev.scope_id && " · Scope " + ev.scope_id}</small><p>{ev.reason}</p></li>)}</ul></section>;
}
export function RulesReviewView({ client, initialFile, onChanged, hidden, onUndoNotice }: {
  client: ApiClient; initialFile: FileRowDto | null; onChanged: () => void;
  hidden: Omit<ReturnType<typeof useResource<{ files: FileRowDto[] }>>, "pending" | "stale"> & { pending?: boolean; stale?: boolean };
  onUndoNotice: (notice: UndoNotice) => void;
}) {
  const [tab, setTab] = useState<typeof tabs[number]>("Rules");
  const op = useOperation();
  return <SectionTabs label="Rules & review" tabs={tabs} value={tab} change={next => {
    setTab(next); if (next === "Hidden files") void hidden.refresh();
  }}>
    {tab === "Rules" && <Rules {...{ client, initialFile, onChanged }} />}
    {tab === "Decision evidence" && <Evidence client={client} />}
    {tab === "Hidden files" && <section className="panel"><h2>Hidden files</h2><ReadStatus {...hidden} loading={!hidden.data && !hidden.error} retry={hidden.refresh} />
      {hidden.data?.files.length === 0 && <p className="empty-note">No personally hidden files.</p>}
      <ul className="member-list">{hidden.data?.files.map(f => <li className="inventory-row" key={f.file_id}><strong className="grow">{fileName(f)}</strong>
        <div className="row-actions"><button aria-label={`Unhide ${f.display_filename ?? f.normalized_subject ?? f.file_id}`} disabled={op.busy} onClick={() => op.run(async () => {
          await client.unhideFile(f.file_id); onChanged();
          onUndoNotice({ message: "Unhidden " + fileName(f), onUndo: async () => { await client.hideFile(f.file_id); onChanged(); } });
        })}>Unhide</button></div></li>)}</ul>{op.error && <p role="alert">{op.error}</p>}</section>}
  </SectionTabs>;
}
