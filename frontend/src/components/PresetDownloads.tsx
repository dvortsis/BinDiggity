import { useEffect, useState } from "react";
import { ApiError, isHandedOver, type ApiClient } from "../api";
import type { DecimalId, DurableJobDto, PlannedDownloadDto, PresetDto, PresetPayload } from "../contracts";
import { ConfirmButton } from "./ConfirmButton";
import { useOperation } from "./FileDetails";
import { Modal } from "./interaction";
import { inventoryResponse, ReadStatus, useResource } from "./WorkspacePanels";
import { off } from "./tip";

export const PRIORITIES = [[1, "High"], [0, "Normal"], [-1, "Low"]] as const;
/** The server plans at most this many files at once. */
const MAX_FILES = 1000;
const PLAN_STATES = { ready: ["Ready", "success"], renamed: ["Renamed", "neutral"], conflict: ["Left out", "warning"], rejected: ["Left out", "warning"] };

/** Shows every destination before anything is queued. */
export function PresetDownloadDialog({ client, fileIds, onClose, onQueued, onManage }: {
  client: ApiClient; fileIds: readonly DecimalId[]; onClose: () => void;
  /** Without jobs when the server still adds them to the queue. */
  onQueued: (jobs: DurableJobDto[] | null) => void; onManage?: () => void;
}) {
  const presets = useResource(() => inventoryResponse(client.listPresets(), "presets"));
  const [choice, setChoice] = useState<number>();
  const [plan, setPlan] = useState<{ preset: number; items: PlannedDownloadDto[] } | null>(null);
  const [notice, setNotice] = useState("");
  const [attempt, retry] = useState(0);
  const [planError, setPlanError] = useState("");
  const op = useOperation();
  const presetId = choice ?? presets.data?.presets[0]?.preset_id;
  const key = JSON.stringify(fileIds);
  const tooMany = fileIds.length > MAX_FILES;
  useEffect(() => {
    if (presetId === undefined || tooMany) return;
    let current = true;
    setPlan(null); setPlanError("");
    client.previewPreset(presetId, JSON.parse(key)).then(result => { if (current) setPlan({ preset: presetId, items: result.items }); },
      err => { if (current) setPlanError(err instanceof Error ? err.message : "Could not plan the destinations."); });
    return () => { current = false; };
  }, [client, presetId, key, tooMany, attempt]);
  const ready = plan?.items.filter(i => i.state === "ready" || i.state === "renamed") ?? [];
  const leftOut = (plan?.items.length ?? 0) - ready.length;
  return <Modal className="app-dialog" aria-label="Download with a preset" onDismiss={() => { if (!op.busy) onClose(); }}>
    <h2>Download with a preset</h2>
    <ReadStatus {...presets} retry={presets.refresh} loading={!presets.data && !presets.error} />
    {presets.data?.presets.length === 0 && <p>No presets yet.{onManage && <> <button type="button" onClick={onManage}>Create a preset</button></>}</p>}
    {!!presets.data?.presets.length && <label>Preset <select disabled={op.busy} value={presetId} onChange={e => { setNotice(""); setChoice(Number(e.target.value)); }}>
      {presets.data.presets.map(p => <option key={p.preset_id} value={p.preset_id}>{p.name}</option>)}</select></label>}
    {tooMany && <p role="alert">Choose at most {MAX_FILES.toLocaleString()} files at once.</p>}
    {notice && <p role="alert">{notice}</p>}
    {planError ? <p role="alert">{planError} <button type="button" onClick={() => retry(n => n + 1)}>Retry</button></p> :
      presetId !== undefined && !tooMany && !plan && <p role="status">Working out where the files go…</p>}
    {plan && <><p>{ready.length.toLocaleString()} {ready.length === 1 ? "file" : "files"} will be queued.{leftOut > 0 && ` ${leftOut.toLocaleString()} left out.`}</p>
      <div className="table-scroll preset-plan" tabIndex={0} role="region" aria-label="Planned destinations"><table className="data-table"><thead><tr>
        <th scope="col">Destination</th><th scope="col">Result</th></tr></thead>
        <tbody>{plan.items.map(i => <tr key={i.file_id}><td>{i.dest_rel_path}{i.reason && <p className="muted">{i.reason}</p>}</td>
          <td><span className={"badge tone-" + PLAN_STATES[i.state][1]}>{PLAN_STATES[i.state][0]}</span></td></tr>)}</tbody></table></div></>}
    <div className="dialog-actions"><button type="button" disabled={op.busy} onClick={onClose}>Cancel</button>
      <button type="button" className="primary-btn" disabled={op.busy || !ready.length || !plan || plan.preset !== presetId}
      {...off(presets.data?.presets.length === 0 && "Create a preset first", tooMany && "Too many files are selected", !!plan && !ready.length && "No file can be downloaded with this preset")}
      onClick={() => op.run(async () => {
        try {
          const receipt = await client.downloadWithPreset(plan!.preset, ready.map(({ file_id, dest_rel_path }) => ({ file_id, dest_rel_path })));
          onQueued(isHandedOver(receipt) ? null : receipt.jobs ?? []);
          onClose();
        } catch (err) {
          if (!(err instanceof ApiError) || err.code !== "preset_plan_changed") throw err;
          setNotice(err.message);
          retry(n => n + 1);
        }
      })}>Download</button></div>
    {op.error && <p role="alert">{op.error}</p>}
  </Modal>;
}

const EMPTY: PresetPayload = { name: "", path_template: "", collision: "reject", priority: 0 };

function PresetForm({ initial, tokens, save, cancel }: {
  initial: PresetPayload; tokens: string[]; save: (preset: PresetPayload) => Promise<void>; cancel?: () => void;
}) {
  const [draft, setDraft] = useState(initial);
  const op = useOperation();
  const change = (patch: Partial<PresetPayload>) => setDraft(old => ({ ...old, ...patch }));
  return <form className="provider-fields" onSubmit={e => {
    e.preventDefault();
    void op.run(async () => { await save({ ...draft, name: draft.name.trim(), path_template: draft.path_template.trim() }); if (!cancel) setDraft(EMPTY); });
  }}><fieldset className="provider-fields" disabled={op.busy}>
    <label>Preset name<input required value={draft.name} onChange={e => change({ name: e.target.value })} /></label>
    <div className="field wide"><label>Folders<input value={draft.path_template} placeholder="{group}/{year}-{month}" onChange={e => change({ path_template: e.target.value })} /></label>
    <div className="row-inline token-row" role="group" aria-label="Insert a folder token">{tokens.map(token =>
      <button type="button" key={token} onClick={() => change({ path_template: draft.path_template + `{${token}}` })}>{`{${token}}`}</button>)}</div>
    <small className="muted">Folders are made inside your download folder. Leave this empty to use that folder itself.</small></div>
    <label>If the name is taken<select value={draft.collision} onChange={e => change({ collision: e.target.value as PresetPayload["collision"] })}>
      <option value="reject">Leave the file out</option><option value="rename">Add a number to the name</option></select></label>
    <label>Priority<select value={draft.priority} onChange={e => change({ priority: Number(e.target.value) })}>
      {PRIORITIES.map(([value, label]) => <option key={value} value={value}>{label}</option>)}</select></label>
    <div className="form-actions"><button type="submit" className="primary-btn" disabled={!draft.name.trim()} {...off(!draft.name.trim() && "Enter a name first")}>Save preset</button>
      {cancel && <button type="button" onClick={cancel}>Cancel</button>}</div>
  </fieldset>{op.error && <p role="alert">{op.error}</p>}</form>;
}

export function PresetsPanel({ client }: { client: ApiClient }) {
  const presets = useResource(() => inventoryResponse(client.listPresets(), "presets"));
  const [editing, setEditing] = useState<PresetDto | null>(null);
  const tokens = presets.data?.tokens ?? [];
  return <section className="panel"><h2>Download presets</h2>
    <p className="panel-lead">A preset sorts downloads into folders, and sets what happens to taken names and how soon they start.</p>
    <ReadStatus {...presets} retry={presets.refresh} loading={!presets.data && !presets.error} />
    {presets.data?.presets.length === 0 && <p className="empty-note">No presets yet.</p>}
    <ul className="member-list">{presets.data?.presets.map(p => <li key={p.preset_id} className="inventory-row">
      <div className="grow"><strong>{p.name}</strong><p className="muted">{p.path_template || "Downloads folder"} · {p.collision === "rename" ? "Adds a number to taken names" : "Leaves out files with taken names"}
        {" "}· {PRIORITIES.find(([value]) => value === p.priority)?.[1] ?? p.priority} priority</p></div>
      <div className="row-actions"><button type="button" aria-label={`Edit preset ${p.name}`} onClick={() => setEditing(p)}>Edit</button>
      <ConfirmButton variant="quiet" label="Delete" ariaLabel={`Delete preset ${p.name}`} confirmLabel="Delete preset" target={String(p.preset_id)}
        description={`Delete preset "${p.name}"? Files are not affected.`} onConfirm={async () => {
          await client.deletePreset(p.preset_id);
          if (editing?.preset_id === p.preset_id) setEditing(null);
          await presets.refresh();
        }} /></div></li>)}</ul>
    <h3>{editing ? "Edit preset" : "New preset"}</h3>
    {editing ? <PresetForm key={editing.preset_id} tokens={tokens} cancel={() => setEditing(null)}
      initial={{ name: editing.name, path_template: editing.path_template, collision: editing.collision, priority: editing.priority }}
      save={async preset => { await client.updatePreset(editing.preset_id, preset); setEditing(null); await presets.refresh(); }} /> :
      <PresetForm key="new" tokens={tokens} initial={EMPTY} save={async preset => { await client.createPreset(preset); await presets.refresh(); }} />}
  </section>;
}
