import { useId, useState, type InputHTMLAttributes } from "react";
import type { ApiClient } from "../api";
import { buildDefaultQueryAst, type ContentType, type FileRowDto, type MemberExpr, type NewsgroupDto, type PolicyExceptionDto, type PolicyRuleDto } from "../contracts";
import { ConfirmButton } from "./ConfirmButton";
import { RefreshIcon } from "./Icons";
import { fileName, useOperation } from "./FileDetails";
import { isMemberExpr, normalizePredicateText } from "./queryValidation";
import { formatBytes, formatUtc, plural, senderName } from "./format";
import { humanizeKey, switchLabel } from "./ThemesSettings";
import type { UndoNotice } from "./UndoToast";
import { inventoryResponse, ReadStatus, SectionTabs, useResource } from "./WorkspacePanels";
import { validTargetId } from "./WorkflowViews";

const CONTENT_TYPES: readonly ContentType[] = ["photos", "videos", "archives", "unidentified"];
const tabs = ["Rules", "Hidden files", "Decision history"] as const;
const axes = ["hide", "block", "protect", "auto_delete"] as const;
type Axis = typeof axes[number];
const actions: Record<Axis, { label: string; verb: string; help: string }> = {
  hide: { label: "Hide", verb: "Hide", help: "Keeps matching files out of every list." },
  block: { label: "Block", verb: "Block", help: "Hides matching files and stops them from being fetched or downloaded." },
  protect: { label: "Protect", verb: "Protect", help: "Keeps matching files when old posts are cleaned up or downloads are deleted." },
  auto_delete: { label: "Delete downloads", verb: "Delete the download of", help: "Has no effect by itself. To delete downloads of blocked files, use the switch under Settings, Automation." },
};
const actionOf = (axis: string) => axes.find(a => a === axis);
const targets = { sender: "Files from a sender", subject: "Files with words in the subject", group: "Files in a newsgroup", extension: "Files with an extension",
  content_type: "Files of a type", size: "Files of a size", completeness: "Files by completeness", logical_file: "One file", real_set: "One set, by ID",
  predicate: "Custom conditions (JSON)" };
const choices = { content_type: { photos: "Photos", videos: "Videos", archives: "Archives", unidentified: "Unidentified" },
  completeness: { structurally_complete: "Complete", known_incomplete: "Incomplete", unknown: "Unknown" } };
const exceptions = { logical_file: "One file", real_set: "One set, by ID", membership: "One file in one set, by ID", source_observation: "One post, by ID" } as const;
type Target = keyof typeof targets;
const FIELD_NAMES: Record<string, string> = { group_name: "newsgroup", content_type: "type", size_bytes: "size", post_date_utc: "date", filename: "file name", set_tag: "set tag" };
const INVALID_ID = "Enter an ID, which is a whole number.";

/** A condition in words, to follow "files whose". */
function describe(expr: MemberExpr): string {
  if (expr.node === "not") return "not (" + describe(expr.value) + ")";
  if (expr.node !== "leaf") {
    if (!expr.value.length) return expr.node === "and" ? "anything matches" : "nothing matches";
    return expr.value.map(e => e.node === "and" || e.node === "or" ? "(" + describe(e) + ")" : describe(e)).join(" " + expr.node + " ");
  }
  const p = expr.value;
  const field = FIELD_NAMES[p.field] ?? p.field.replaceAll("_", " ");
  const amount = (value: number) => p.field === "size_bytes" ? value / 1_000_000 + " MB" : p.field === "post_date_utc" ? formatUtc(value) : String(value);
  switch (p.op) {
    case "contains": return `${field} contains “${p.value}”`;
    case "matches": return `${field} matches “${p.value}”`;
    case "eq": {
      const known: Record<string, string> | undefined = p.field === "content_type" || p.field === "completeness" ? choices[p.field] : undefined;
      return `${field} is ${known?.[p.value]?.toLowerCase() ?? `“${p.value}”`}`;
    }
    case "none_in_collection": return `${field} is not “${p.value}”`;
    case "gte_i64": return `${field} is at least ${amount(p.value)}`;
    case "lte_i64": return `${field} is at most ${amount(p.value)}`;
    case "is_unknown": return field + " is unknown";
    case "is_not_applicable": return field + " does not apply";
    case "has_conflict": return field + " is in conflict";
  }
}

function compile(target: Target, input: string, file: FileRowDto | null, maximum: string) {
  if (target === "logical_file") {
    if (!file) throw new Error("Find a file and choose it.");
    return { target_kind: target, target_id: file.file_id, predicate_json: null, summary: fileName(file) };
  }
  if (target === "real_set") {
    const id = input.trim();
    if (!validTargetId(id)) throw new Error(INVALID_ID);
    return { target_kind: target, target_id: id, predicate_json: null, summary: "the files of set " + id };
  }
  let expression: MemberExpr;
  if (target === "predicate") {
    if (new TextEncoder().encode(input).length > 65536) throw new Error("The conditions are longer than 64 KiB.");
    let raw: unknown;
    try { raw = JSON.parse(input); } catch { throw new Error("Enter the conditions as valid JSON."); }
    if (!isMemberExpr(raw)) throw new Error("The JSON has an unknown node, operator, field or value.");
    expression = raw;
  } else if (target === "size") {
    const bounds: MemberExpr[] = [];
    for (const [op, raw] of [["gte_i64", input], ["lte_i64", maximum]] as const) {
      if (!raw.trim()) continue;
      const bytes = Math.round(Number(raw) * 1_000_000);
      if (!Number.isSafeInteger(bytes) || bytes < 0) throw new Error("Enter a size of 0 MB or more.");
      bounds.push({ node: "leaf", value: { op, field: "size_bytes", value: bytes } });
    }
    if (!bounds.length) throw new Error("Enter a smallest or a largest size.");
    if (bounds.length === 2 && Number(input) > Number(maximum)) throw new Error("The smallest size is above the largest.");
    expression = bounds.length === 1 ? bounds[0] : { node: "and", value: bounds };
  } else {
    const value = normalizePredicateText(target, input.trim());
    if (!value) throw new Error({ sender: "Enter part of the sender's name or address.", subject: "Enter words from the subject.",
      group: "Enter the newsgroup's full name.", extension: "Enter an extension, such as jpg." }[target as string] ?? "Choose a value.");
    expression = { node: "leaf", value: { op: target === "sender" || target === "subject" ? "contains" : "eq",
      field: target === "group" ? "group_name" : target, value: target === "extension" ? value.replace(/^\./, "") : value } };
  }
  const predicate_json = JSON.stringify(expression);
  if (new TextEncoder().encode(predicate_json).length > 65536) throw new Error("The conditions are longer than 64 KiB.");
  return { target_kind: "predicate", target_id: null, predicate_json, summary: "files whose " + describe(expression) };
}

/** Finds one file by name, so that nobody has to know its number. A number is looked up as an ID too. */
function FilePicker({ client, file, onPick }: { client: ApiClient; file: FileRowDto | null; onPick: (file: FileRowDto | null) => void }) {
  const [text, setText] = useState("");
  const [found, setFound] = useState<FileRowDto[] | null>(null);
  const op = useOperation();
  const find = () => op.run(async () => {
    const phrase = text.trim();
    const [byId, ...pages] = await Promise.all([validTargetId(phrase) ? client.getFile(phrase).catch(() => null) : null,
      ...CONTENT_TYPES.map(type => client.queryCatalog({ ast: { ...buildDefaultQueryAst(type), page_size: 8 }, search_phrase: phrase }))]);
    const rows = pages.flatMap(page => page.items.flatMap(item => "file_id" in item ? [item as FileRowDto] : []));
    setFound([...(byId ? [byId] : []), ...rows.filter(row => row.file_id !== byId?.file_id)].slice(0, 8));
  });
  if (file) return <div className="file-choice"><span><strong>{fileName(file)}</strong></span>
    <button type="button" onClick={() => onPick(null)}>Choose another</button></div>;
  return <div className="file-picker"><div className="field-row"><label>File name<input type="search" value={text} disabled={op.busy}
    onChange={e => { setText(e.target.value); setFound(null); }}
    onKeyDown={e => { if (e.key === "Enter") { e.preventDefault(); if (text.trim()) void find(); } }} /></label>
    <button type="button" disabled={op.busy || !text.trim()} onClick={find}>Find</button></div>
    {op.error && <p role="alert">{op.error}</p>}
    <div role="status">{found?.length === 0 && <p className="muted">No file in your groups has this name.</p>}</div>
    {!!found?.length && <ul className="pick-list" aria-label="Files found">{found.map(row => <li key={row.file_id}>
      <button type="button" className="quiet-btn" onClick={() => onPick(row)}><span>{fileName(row)}</span>
        <small>{[row.normalized_sender && senderName(row.normalized_sender), row.known_bytes != null && formatBytes(Number(row.known_bytes))].filter(Boolean).join(" · ")}</small></button></li>)}</ul>}
  </div>;
}

/** The name of what a rule or exception points at. Only files have a name to look up. */
function TargetName({ client, kind, id, known: name, lookup = true }: { client: ApiClient; kind: string; id: number | null; known?: string;
  /** Off for blocked and hidden files, which the server does not describe. */ lookup?: boolean }) {
  const known = id !== null && Number.isSafeInteger(id);
  const file = useResource(() => client.getFile(String(id)), kind === "logical_file" && known && !name && lookup);
  const label = { logical_file: "file", real_set: "the files of set", membership: "set entry", source_observation: "post" }[kind] ?? humanizeKey(kind);
  return <>{name ? name : file.data ? fileName(file.data) : `${label} ${id === null ? "" : numericId(id)}`.trim()}</>;
}

type PolicyChange = { deleted: number } | { rule: PolicyRuleDto } | { exception: PolicyExceptionDto };
type Reconcile = (result: PolicyChange) => Promise<void>;
function RuleAuthor({ client, initialFile, groups, changed }: { client: ApiClient; initialFile: FileRowDto | null; groups: readonly NewsgroupDto[]; changed: Reconcile }) {
  const [axis, setAxis] = useState<Axis>(initialFile ? "protect" : "hide");
  const [target, setTarget] = useState<Target>(initialFile ? "logical_file" : "sender");
  const [file, setFile] = useState(initialFile);
  const [input, setInput] = useState("");
  const [maximum, setMaximum] = useState("");
  const [enabled, setEnabled] = useState(true);
  const [attempted, setAttempted] = useState(false);
  const [receipt, setReceipt] = useState("");
  const op = useOperation();
  let draft: ReturnType<typeof compile> | undefined, validation = "";
  try { draft = compile(target, input, file, maximum); }
  catch (err) { validation = (err as Error).message; }
  const id = useId();
  // An untouched form is not wrong yet.
  const problem = (attempted || input || maximum) ? validation : "";
  const criteriaProps = { "aria-invalid": Boolean(problem), "aria-describedby": problem ? id + "problem" : undefined };
  const payload = draft && { axis, target_kind: draft.target_kind, target_id: draft.target_id, predicate_json: draft.predicate_json, enabled };
  const text = (label: string, props: InputHTMLAttributes<HTMLInputElement> = {}) => <label>{label}
    <input {...criteriaProps} {...props} value={input} onChange={e => setInput(e.target.value)} /></label>;
  return <section className="panel rule-author" aria-labelledby={id + "title"}><h2 id={id + "title"}>New rule</h2>
    <form noValidate onSubmit={e => {
      e.preventDefault();
      setAttempted(true); setReceipt("");
      if (!payload || !draft) return;
      const said = `${actions[axis].verb} ${draft.summary}`;
      void op.run(async () => {
        const { rule } = await client.createPolicy(payload);
        setReceipt(`Rule created: ${said}.`); setInput(""); setMaximum(""); setFile(null); setAttempted(false);
        await changed({ rule });
      });
    }}><fieldset disabled={op.busy}><legend className="visually-hidden">Rule</legend>
    <div className="field"><label>Action<select value={axis} aria-describedby={id + "action"} onChange={e => setAxis(e.target.value as Axis)}>
      {axes.filter(a => a !== "auto_delete").map(a => <option key={a} value={a}>{actions[a].label}</option>)}</select></label>
      <small id={id + "action"}>{actions[axis].help}</small></div>
    <label>Applies to<select value={target} onChange={e => { const next = e.target.value as Target; setTarget(next); setMaximum(""); setAttempted(false);
      setInput(next === "content_type" || next === "completeness" ? Object.keys(choices[next])[0] : ""); }}>
      {Object.entries(targets).map(([key, label]) => <option key={key} value={key}>{label}</option>)}</select></label>
    {target === "logical_file" && <FilePicker client={client} file={file} onPick={setFile} />}
    {target === "real_set" && text("Set ID", { inputMode: "numeric" })}
    {target === "sender" && text("Sender contains")}
    {target === "subject" && text("Subject contains")}
    {target === "extension" && text("Extension", { placeholder: "jpg" })}
    {target === "group" && <>{text("Newsgroup", { list: id + "groups", placeholder: "alt.binaries.example" })}
      <datalist id={id + "groups"}>{groups.map(g => <option key={g.group_id} value={g.group_name} />)}</datalist></>}
    {target === "size" && <div className="field-pair">{text("Smallest (MB)", { type: "number", min: 0, step: "any" })}
      <label>Largest (MB)<input type="number" min="0" step="any" {...criteriaProps} value={maximum} onChange={e => setMaximum(e.target.value)} /></label></div>}
    {(target === "content_type" || target === "completeness") && <label>{target === "completeness" ? "Completeness" : "Type"}
      <select value={input} onChange={e => setInput(e.target.value)}>
        {Object.entries(choices[target]).map(([value, label]) => <option key={value} value={value}>{label}</option>)}</select></label>}
    {target === "predicate" && <div className="field"><label>Conditions as JSON
      <textarea rows={6} spellCheck={false} {...criteriaProps} value={input} onChange={e => setInput(e.target.value)} /></label>
      <small>The same form as an existing rule shows under “Conditions as JSON”.</small></div>}
    {problem && <p id={id + "problem"} role="alert">{problem}</p>}
    <label className="check-row"><input type="checkbox" checked={enabled} onChange={e => setEnabled(e.target.checked)} /> Turn on right away</label></fieldset>
    {draft && <p className="rule-preview" aria-live="polite">{actions[axis].verb} <strong>{draft.summary}</strong></p>}
    <div className="form-actions"><button className="primary-btn" disabled={op.busy}>Create rule</button></div></form>
    <p role="status">{receipt}</p>{op.error && <p role="alert">{op.error}</p>}
  </section>;
}

function numericId(id: number) { return Number.isSafeInteger(id) ? String(id) : "with an unsupported ID"; }
function RuleCard({ client, rule, entries, changed, name }: {
  /** The name of the one file it is about, when that is known already. */
  name?: string; client: ApiClient; rule: PolicyRuleDto; entries: PolicyExceptionDto[]; changed: Reconcile;
}) {
  const [kind, setKind] = useState<keyof typeof exceptions>("logical_file");
  const [id, setId] = useState("");
  const [file, setFile] = useState<FileRowDto | null>(null);
  const op = useOperation();
  const errorId = useId();
  const targetId = kind === "logical_file" ? file?.file_id ?? "" : id.trim();
  const invalidId = kind !== "logical_file" && id !== "" && !validTargetId(id);
  const axis = actionOf(rule.axis);
  const editable = !!axis && Number.isSafeInteger(rule.rule_id) && (rule.target_id === null || Number.isSafeInteger(rule.target_id));
  let conditions: string | null = null;
  if (rule.predicate_json) {
    conditions = rule.predicate_json;
    try { const expression: unknown = JSON.parse(rule.predicate_json); if (isMemberExpr(expression)) conditions = "files whose " + describe(expression); }
    catch { /* Shows the text as it was stored. */ }
  }
  return <li className="rule-card" data-off={!rule.enabled || undefined}><div className="rule-head">
    <div className="grow"><h3>{axis ? actions[axis].verb : humanizeKey(rule.axis)} {conditions ?? <TargetName client={client} kind={rule.target_kind} id={rule.target_id} known={name} lookup={!rule.enabled || (rule.axis !== "hide" && rule.axis !== "block")} />}</h3>
      <small className="muted">{[rule.enabled ? "On" : "Off", !editable && "Read-only", entries.length > 0 && plural(entries.length, "exception")].filter(Boolean).join(" · ")}
        {axis === "auto_delete" && <> · {actions.auto_delete.help}</>}</small></div>
    {editable && <div className="row-actions"><button aria-label={`Turn ${rule.enabled ? "off" : "on"} rule ${rule.rule_id}`} disabled={op.busy} onClick={() => op.run(async () => {
      await changed(await client.togglePolicy(rule.rule_id, !rule.enabled));
    })}>{rule.enabled ? "Turn off" : "Turn on"}</button>
    <ConfirmButton variant="quiet" ariaLabel={`Delete rule ${rule.rule_id}`} label="Delete" target={String(rule.rule_id)} disabled={op.busy}
      description="Delete this rule and its exceptions?" onConfirm={async () => {
        await client.deletePolicy(rule.rule_id); await changed({ deleted: rule.rule_id });
      }} /></div>}</div>
    <details><summary>Exceptions and details</summary>
      {entries.length ? <ul>{entries.map((e, index) => <li key={index}>Except <TargetName client={client} kind={e.target_kind} id={e.target_id} /></li>)}</ul> : <p className="muted">No exceptions.</p>}
      {editable && <div className="exception-form"><label>Add an exception for<select value={kind} disabled={op.busy} onChange={e => { setKind(e.target.value as typeof kind); setId(""); }}>
        {Object.entries(exceptions).map(([key, label]) => <option key={key} value={key}>{label}</option>)}</select></label>
        {kind === "logical_file" ? <FilePicker client={client} file={file} onPick={setFile} /> :
          <label>ID<input inputMode="numeric" aria-invalid={invalidId} aria-describedby={invalidId ? errorId : undefined} value={id} disabled={op.busy} onChange={e => setId(e.target.value)} /></label>}
        {invalidId && <small id={errorId} role="alert">{INVALID_ID}</small>}
        <button type="button" aria-label={`Add exception to rule ${rule.rule_id}`} disabled={op.busy || !validTargetId(targetId)} onClick={() => op.run(async () => {
          await changed(await client.addPolicyException(rule.rule_id, kind, targetId)); setId(""); setFile(null);
        })}>Add exception</button></div>}
      <dl className="rule-facts"><div><dt>Rule ID</dt><dd>{numericId(rule.rule_id)}</dd></div>{rule.rule_revision > 1 && <div><dt>Changed</dt><dd>{plural(rule.rule_revision - 1, "time")}</dd></div>}
        {rule.predicate_json && <div><dt>Conditions as JSON</dt><dd><code>{rule.predicate_json}</code></dd></div>}</dl>
    </details>
    {op.error && <p role="alert">{op.error}</p>}
  </li>;
}
/** Hiding or protecting a file by hand makes a rule of its own, so there can be many. Each looks up its file's name. */
const SINGLE_PAGE = 50;
function Rules({ client, initialFile, groups, hiddenFiles, onChanged }: { hiddenFiles: readonly FileRowDto[]; client: ApiClient; initialFile: FileRowDto | null; groups: readonly NewsgroupDto[]; onChanged: () => void }) {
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
  const [opened, setOpened] = useState<boolean | null>(null);
  const [shown, setShown] = useState(SINGLE_PAGE);
  const hiddenNames = new Map(hiddenFiles.map(file => [String(file.file_id), fileName(file)]));
  const rules = policies.data?.rules ?? [];
  const single = rules.filter(rule => rule.target_kind === "logical_file").reverse();
  const conditional = rules.filter(rule => rule.target_kind !== "logical_file");
  const showSingle = opened ?? single.length <= 10;
  const card = (rule: PolicyRuleDto, i: number) => <RuleCard key={Number.isSafeInteger(rule.rule_id) ? rule.rule_id : "unsafe-" + i}
    {...{ client, rule, changed }} name={rule.target_kind === "logical_file" ? hiddenNames.get(String(rule.target_id)) : undefined} entries={policies.data?.exceptions.filter(e => e.rule_id === rule.rule_id) ?? []} />;
  return <div className="section-columns"><RuleAuthor {...{ client, initialFile, groups, changed }} />
    <section className="panel panel-main"><h2>Your rules</h2><ReadStatus {...policies} loading={!policies.data && !policies.error} retry={policies.refresh} />
      {policies.data?.rules.length === 0 && <p className="empty-note">No rules yet. A rule hides, blocks or protects files as they arrive.</p>}
      {conditional.length > 0 && <ul className="member-list">{conditional.map(card)}</ul>}
      {single.length > 0 && <details className="single-file-rules" open={showSingle} onToggle={e => setOpened(e.currentTarget.open)}>
        <summary>{plural(single.length, "rule")} for one file each</summary>
        {showSingle && <><ul className="member-list">{single.slice(0, shown).map(card)}</ul>
          {single.length > shown && <button type="button" onClick={() => setShown(shown + SINGLE_PAGE)}>Show more</button>}</>}</details>}</section></div>;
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
export function RulesReviewView({ client, initialFile, groups = [], onChanged, hidden, onUndoNotice }: {
  client: ApiClient; initialFile: FileRowDto | null; groups?: readonly NewsgroupDto[]; onChanged: () => void;
  hidden: Omit<ReturnType<typeof useResource<{ files: FileRowDto[] }>>, "pending" | "stale"> & { pending?: boolean; stale?: boolean };
  onUndoNotice: (notice: UndoNotice) => void;
}) {
  const [tab, setTab] = useState<typeof tabs[number]>("Rules");
  const op = useOperation();
  return <SectionTabs label="Rules & review" tabs={tabs} value={tab} change={next => {
    setTab(next); if (next === "Hidden files") void hidden.refresh();
  }}>
    {tab === "Rules" && <Rules {...{ client, initialFile, groups, onChanged }} hiddenFiles={hidden.data?.files ?? []} />}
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
