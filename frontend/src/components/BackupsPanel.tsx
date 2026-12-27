import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { type ApiClient, isHandedOver } from "../api";
import { useBackground } from "./backgroundWork";
import type { AutomationSwitchDto, BackupPolicyDto, BackupReceiptDto, BackupsResponse, BackupKindStatusDto, WorkKind } from "../contracts";
import { ConfirmButton } from "./ConfirmButton";
import { useOperation } from "./FileDetails";
import { formatBytes, formatUtc } from "./format";
import { inventoryResponse, ReadStatus, useResource } from "./WorkspacePanels";
import { off } from "./tip";

const REFRESH_MS = 15_000;
const MAX_KEEP = 100;

const isFull = (receipt: BackupReceiptDto) => receipt.tier === "tier_b";
const kindName = (receipt: BackupReceiptDto) => isFull(receipt) ? "Full catalog backup" : "Settings backup";

function problemText(name: string, status: BackupKindStatusDto): string {
  const at = formatUtc(status.problem_at_utc ?? NaN);
  const { problem } = status;
  if (problem === null) return "";
  if (problem === "jobs_running") return `${name} is due and starts when no crawl or download is running.`;
  if (problem === "failed") return `${name} failed on ${at}. It is tried again every hour.`;
  return `${name} skipped on ${at}: needs ${formatBytes(problem.low_space.needed_bytes)} free.`;
}

function Keep({ policy, disabled, onSave }: { policy: BackupPolicyDto; disabled: boolean; onSave: (policy: BackupPolicyDto) => void }) {
  const [settings, setSettings] = useState(String(policy.keep_settings));
  const [full, setFull] = useState(String(policy.keep_full));
  const errorId = useId();
  const valid = [settings, full].every(text => /^\d+$/.test(text) && Number(text) >= 1 && Number(text) <= MAX_KEEP);
  const changed = Number(settings) !== policy.keep_settings || Number(full) !== policy.keep_full;
  const field = (label: string, value: string, change: (value: string) => void) => <label>{label}
    <input type="number" min={1} max={MAX_KEEP} step={1} value={value} disabled={disabled}
      aria-invalid={!valid || undefined} aria-describedby={valid ? undefined : errorId} onChange={e => change(e.target.value)} /></label>;
  return <form className="setting-more" onSubmit={e => {
    e.preventDefault();
    if (valid) onSave({ keep_settings: Number(settings), keep_full: Number(full) });
  }}>
    <div className="field-row">
      {field("Settings backups to keep", settings, setSettings)}
      {field("Full backups to keep", full, setFull)}
      {changed && <button disabled={disabled || !valid} {...off(!valid && `Enter whole numbers from 1 through ${MAX_KEEP} first`)}>Save</button>}
    </div>
    {!valid && <p id={errorId} role="alert">Enter whole numbers from 1 through {MAX_KEEP}.</p>}
  </form>;
}

const RUNS = "This backup is being made now";

function BackupRow({ receipt, rootPath, busy, onRestore, onDelete }: {
  receipt: BackupReceiptDto; rootPath?: string; busy: boolean; onRestore: () => Promise<void>; onDelete: () => Promise<void>;
}) {
  const name = kindName(receipt);
  const when = formatUtc(receipt.created_at_utc);
  const path = [rootPath, "backups", receipt.rel_path].filter(Boolean).join(rootPath?.includes("\\") ? "\\" : "/");
  const facts: [string, ReactNode][] = [["File", path], ["BLAKE3 digest", receipt.blake3_hex], ["Catalog version", receipt.schema_version]];
  return <li className="inventory-row">
    <div className="grow"><strong>{name}</strong>
      <small>{when} · {formatBytes(receipt.byte_size)} · {receipt.origin === "auto" ? "Automatic" : "Kept until you delete it"}</small>
      {!receipt.file_present && <small role="note">The file is missing or was changed. It cannot be restored.</small>}
      <details><summary aria-label={`Details of the ${name.toLowerCase()} from ${when}`}>Details</summary>
        <dl className="backup-facts">{facts.map(([label, value]) => <div key={label}><dt>{label}</dt><dd>{value}</dd></div>)}</dl>
        {isFull(receipt) && receipt.file_present && <><p>To go back to this backup, stop BinDiggity and run it once with:</p>
          <code>{`bindiggity-app --restore-tier-b "${path}" --blake3 ${receipt.blake3_hex}`}</code></>}
      </details>
    </div>
    <span className="row-actions">
      {!isFull(receipt) && receipt.file_present && <ConfirmButton variant="default" label="Restore" ariaLabel={`Restore settings from ${when}`} target={`restore-${receipt.receipt_id}`}
        description={`Restore the settings from ${when}? Rules, searches, bookmarks and settings with the same name are replaced. Newer ones stay.`}
        disabled={busy} onConfirm={onRestore} />}
      <ConfirmButton variant="quiet" label="Delete" ariaLabel={`Delete ${name.toLowerCase()} from ${when}`} target={`delete-${receipt.receipt_id}`}
        description={`Delete the ${name.toLowerCase()} from ${when}? This cannot be undone.`} disabled={busy} onConfirm={onDelete} />
    </span>
  </li>;
}

/** Automatic and manual backups, how many to keep, and restoring settings. */
export function BackupsPanel({ client, switches, pendingSwitch, onSwitch, rootPath, onRestored, onChanged }: {
  client: ApiClient; switches: AutomationSwitchDto[]; pendingSwitch: string | null;
  onSwitch: (key: string, enabled: boolean) => void; rootPath?: string; onRestored: () => void;
  /** After a backup was added or removed, so that sizes can be read again. */
  onChanged: () => void;
}) {
  const backups = useResource<BackupsResponse>(() => inventoryResponse(client.listBackups(), "receipts"));
  const op = useOperation();
  const [message, setMessage] = useState("");
  const [text, setText] = useState("");
  const ids = useId();
  const { data, refresh, setData } = backups;
  useEffect(() => {
    const timer = window.setInterval(() => { if (!document.hidden) void refresh(); }, REFRESH_MS);
    return () => window.clearInterval(timer);
  }, [refresh]);

  const { works } = useBackground();
  const ofBackups = works.filter(work => work.kind === "back_up_settings" || work.kind === "back_up_catalog");
  const ended = ofBackups.filter(work => work.state !== "running").length;
  const seen = useRef(ended);
  useEffect(() => {
    if (ended > seen.current) { void refresh(); onChanged(); }
    seen.current = ended;
  }, [ended, refresh, onChanged]);
  const goesOn = (kind: WorkKind) => ofBackups.some(work => work.kind === kind && work.state === "running");

  const on = (key: string) => switches.some(s => s.switch_key === key && s.enabled);
  const act = (work: () => Promise<string>) => op.run(async () => {
    setMessage("");
    setMessage(await work());
  });
  const create = (tier: BackupReceiptDto["tier"]) => act(async () => {
    const answer = await client.createBackup(tier);
    await refresh();
    // It goes on by itself, and its row above the footer says how it ends.
    if (isHandedOver(answer)) return "";
    onChanged();
    const { receipt } = answer;
    return `${kindName(receipt)} created, ${formatBytes(receipt.byte_size)}.`;
  });
  const restore = (work: () => Promise<{ restored_rows: number }>) => act(async () => {
    const { restored_rows } = await work();
    setText("");
    await refresh();
    onRestored();
    return `Settings restored: ${restored_rows.toLocaleString()} ${restored_rows === 1 ? "entry" : "entries"}.`;
  });
  const setting = (key: string, label: string, detail: string, more?: ReactNode) => <li className="setting">
    <input id={ids + key} type="checkbox" checked={on(key)} aria-describedby={`${ids}${key}-detail`}
      disabled={pendingSwitch !== null || !switches.some(s => s.switch_key === key)} onChange={e => onSwitch(key, e.target.checked)} />
    <label htmlFor={ids + key}>{label}</label><small id={`${ids}${key}-detail`}>{detail}</small>{more}</li>;

  const last = (tier: BackupReceiptDto["tier"]) => {
    const newest = data?.receipts.find(r => r.tier === tier);
    return newest ? formatUtc(newest.created_at_utc) : "Never";
  };
  const problems = data ? [
    on("auto_backup") && problemText("Daily settings backup", data.status.settings),
    on("auto_backup_full") && problemText("Weekly full backup", data.status.full),
  ].filter(Boolean) : [];
  const waiting = !on("optional_automation") && (on("auto_backup") || on("auto_backup_full"));
  const running = data?.running;

  return <section className="panel" aria-labelledby={ids + "title"}>
    <h2 id={ids + "title"}>Backups</h2>
    <ReadStatus {...backups} loading={!data && !backups.error} retry={refresh} />
    {data && <>
      <ul className="member-list" aria-label="Automatic backups">
        {setting("auto_backup", "Back up settings every day", "Rules, saved searches, newsgroups and settings. Usually less than 1 MB each.")}
        {setting("auto_backup_full", "Back up the full catalog every week",
          `Everything, about ${formatBytes(data.full_backup_bytes)} now, on the same disk. Starts when no crawl or download is running.`)}
        {setting("auto_backup_cleanup", "Delete old automatic backups", "Backups made by hand are never deleted.",
          on("auto_backup_cleanup") && <Keep key={JSON.stringify(data.policy)} policy={data.policy} disabled={op.busy}
            onSave={policy => void act(async () => { setData(await client.saveBackupPolicy(policy)); return "Saved."; })} />)}
      </ul>
      {waiting && <p role="note">No automatic backup is made now, because automatic work is off. Turn it on under Settings, Automation.</p>}
      <div className="form-actions backup-actions">
        <button type="button" className="primary-btn" disabled={op.busy || goesOn("back_up_settings")} {...off(goesOn("back_up_settings") && RUNS)} onClick={() => create("tier_a")}>Back up settings now</button>
        <button type="button" disabled={op.busy || !!running || goesOn("back_up_catalog")} {...off((!!running || goesOn("back_up_catalog")) && RUNS)} onClick={() => create("tier_b")}>Back up full catalog now</button>
      </div>
      <dl className="stat-grid" aria-label="Last backups"><div className="stat-row"><dt>Last settings backup</dt><dd>{last("tier_a")}</dd></div>
        <div className="stat-row"><dt>Last full backup</dt><dd>{last("tier_b")}</dd></div></dl>
      {running && <p role="status">Backing up the full catalog since {formatUtc(running.started_at_utc)}. You can keep working.</p>}
      {problems.map(text => <p key={text as string} role="note">{text}</p>)}
    </>}
    <p role="status">{message}</p>
    {op.error && <p role="alert">{op.error}</p>}
    {data && (data.receipts.length === 0 ? <p className="empty-note">No backups yet.</p> :
      <ul className="member-list" aria-label="Backups">{data.receipts.map(r => <BackupRow key={r.receipt_id} receipt={r} rootPath={rootPath} busy={op.busy}
        onRestore={() => restore(() => client.restoreBackup(r.receipt_id))}
        onDelete={() => act(async () => { setData(await client.deleteBackup(r.receipt_id)); onChanged(); return `${kindName(r)} deleted.`; })} />)}</ul>)}
    <details className="panel-footer"><summary>Restore settings from a file</summary>
      <div className="form-grid">
        <label className="stacked-label">Settings backup file (.json)
          <input type="file" accept=".json,application/json" disabled={op.busy} onChange={e => {
            const file = e.target.files?.[0];
            if (file) void act(async () => { setText(await file.text()); return `${file.name} is ready to restore.`; });
          }} /></label>
        <label className="stacked-label field-wide">Or paste its text
          <textarea rows={5} value={text} disabled={op.busy} onChange={e => setText(e.target.value)} /></label>
      </div>
      <div className="form-actions"><ConfirmButton variant="default" label="Restore from file" target={text}
        description="Restore these settings? Rules, searches, bookmarks and settings with the same name are replaced. Newer ones stay."
        disabled={op.busy || !text.trim()} why={!text.trim() && "Choose a file or paste its text first"} onReview={() => {
          try { JSON.parse(text); setMessage(""); return true; }
          catch { setMessage("This is not a settings backup, because it is not valid JSON."); return false; }
        }} onConfirm={() => restore(() => client.restoreTierA(text))} /></div>
    </details>
  </section>;
}
