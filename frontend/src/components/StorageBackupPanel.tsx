import { useState } from "react";
import { type ApiClient, errorText } from "../api";
import { BackupsPanel } from "./BackupsPanel";
import { CompactPanel } from "./CompactPanel";
import { ConfirmButton } from "./ConfirmButton";
import { RefreshIcon } from "./Icons";
import { RetentionPanel } from "./RetentionPanel";
import type {
  AutomationSwitchDto,
  NewsgroupDto,
  PruneCriteria,
  PruneOutcomeDto,
  PrunePlanDto,
  StorageDiagnosticsDto,
} from "../contracts";

import { useResource } from "./WorkspacePanels";

const UNITS = ["B", "KB", "MB", "GB", "TB"];

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "Unknown";
  let value = bytes;
  let unit = 0;
  while (value >= 1000 && unit < UNITS.length - 1) {
    value /= 1000;
    unit++;
  }
  return `${value.toLocaleString(undefined, { maximumFractionDigits: unit === 0 ? 0 : 2 })} ${UNITS[unit]}`;
}

export function formatUtc(secs: number): string {
  return Number.isFinite(secs) ? new Date(secs * 1000).toLocaleString() : "Unknown";
}

function isDiagnostics(value: unknown): value is StorageDiagnosticsDto {
  const v = value as Partial<StorageDiagnosticsDto> | null;
  return !!v && typeof v.volume_total_bytes === "number" && typeof v.catalog_db_bytes === "number";
}

function isPlan(value: unknown): value is PrunePlanDto {
  return !!value && typeof (value as PrunePlanDto).eligible_files === "number";
}

const FORECAST_ARTICLES = 1_000_000;

/** Storage diagnostics, reference-safe pruning, DB maintenance, and backups. */
export function StorageBackupPanel({ client, groups, catalogRevision, onCatalogChanged, switches, pendingSwitch, onSwitch }: {
  client: ApiClient; groups: NewsgroupDto[]; catalogRevision?: number; onCatalogChanged: () => void;
  switches: ReturnType<typeof useResource<{ switches: AutomationSwitchDto[] }>>;
  pendingSwitch: string | null; onSwitch: (key: string, enabled: boolean) => void;
}) {
  const diagnostics = useResource(async () => {
    const result = await client.getStorageDiagnostics();
    if (!isDiagnostics(result)) throw new Error("Diagnostics unavailable.");
    return result;
  });
  const diag = diagnostics.data;
  const freeInside = diag ? diag.sqlite_freelist_count * diag.sqlite_page_size : null;
  const worthCompacting = freeInside !== null && freeInside > 2 ** 30 && freeInside >= diag!.catalog_db_bytes / 5;
  const [olderThanDays, setOlderThanDays] = useState("90");
  const [groupId, setGroupId] = useState("");
  const [plan, setPlan] = useState<{ criteria: PruneCriteria; result: PrunePlanDto; revision?: number } | null>(null);
  const [outcome, setOutcome] = useState<PruneOutcomeDto | null>(null);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");

  const run = async (action: () => Promise<string>, failure: string) => {
    setBusy(true);
    try {
      setMessage(await action());
      await diagnostics.refresh();
    } catch (err) {
      setMessage(`Error: ${errorText(err, failure)}`);
    } finally {
      setBusy(false);
    }
  };

  const days = Number(olderThanDays);
  const cutoff = Math.floor(Date.now() / 1000) - days * 86_400;
  const daysValid = olderThanDays.trim() !== "" && Number.isInteger(days) && days >= 0 && days <= 36_500 &&
    Number.isSafeInteger(cutoff) && Number.isFinite(new Date(cutoff * 1000).getTime());

  const rows: [string, string][] = diag ? [
    ["Volume free / total", `${formatBytes(diag.volume_free_bytes)} / ${formatBytes(diag.volume_total_bytes)}`],
    ["Catalog DB", formatBytes(diag.catalog_db_bytes)],
    ["Free space inside the catalog, reused by new posts", formatBytes(diag.sqlite_freelist_count * diag.sqlite_page_size)],
    ["Catalog WAL", formatBytes(diag.catalog_wal_bytes)],
    ["Catalog SHM", formatBytes(diag.catalog_shm_bytes)],
    ["SQLite allocated (dbstat)", formatBytes(diag.dbstat_allocated_bytes)],
    ["SQLite pages (free)", `${(diag.sqlite_page_count?.toLocaleString() ?? "Unknown")} × ${diag.sqlite_page_size ?? "Unknown"} B (${(diag.sqlite_freelist_count?.toLocaleString() ?? "Unknown")} free)`],
    ["Downloads", formatBytes(diag.downloads_bytes)],
    ["Cache directory", formatBytes(diag.cache_dir_bytes)],
    ["Media memory cache", formatBytes(diag.media_memory_cache_bytes)],
    ["Staging", formatBytes(diag.staging_bytes)],
    ["Backups", formatBytes(diag.backups_bytes)],
    ["Scratch", formatBytes(diag.scratch_bytes)],
    ["Logs", formatBytes(diag.logs_bytes)],
    ["Articles / files", `${(diag.article_count?.toLocaleString() ?? "Unknown")} / ${(diag.file_count?.toLocaleString() ?? "Unknown")}`],
    ["Bytes per article", formatBytes(diag.estimated_bytes_per_article)],
    [`Forecast per ${FORECAST_ARTICLES.toLocaleString()} articles`, Number.isFinite(diag.estimated_bytes_per_article) ? formatBytes(diag.estimated_bytes_per_article * FORECAST_ARTICLES) : "Unknown"],
  ] : [];

  return (
    <div className="settings-stack">
      <p className="status-banner section-message" aria-live="polite">{message}</p>

      <section className="panel" aria-labelledby="storage-diag-heading">
        <div className="panel-heading">
          <h2 id="storage-diag-heading">Storage Diagnostics</h2>
          <button type="button" onClick={() => void diagnostics.refresh()}><RefreshIcon size={16} />Refresh Diagnostics</button>
          <button type="button" disabled={busy} onClick={() => void run(async () => {
            const res = await client.runMaintenance();
            return `Maintenance freed ${formatBytes(res.freed_bytes)}. Integrity check ${res.integrity_ok ? "passed" : "failed"}.`;
          }, "Maintenance failed")}>Run DB Maintenance</button>
        </div>
        {diagnostics.error && <p role="alert">{diagnostics.error} {diag && "Showing last successful reading."}</p>}
        {diag && (
          <>
            <p className="status-banner">Data folder {diag.root_path} · {diag.root_uuid}</p>
            <table className="data-table fact-table" aria-label="Storage diagnostics">
              <tbody>
                {rows.map(([label, value]) => (
                  <tr key={label}><th scope="row">{label}</th><td>{value}</td></tr>
                ))}
              </tbody>
            </table>
          </>
        )}
        {!diag && !diagnostics.error && <p role="status">Loading diagnostics…</p>}
      </section>

      <RetentionPanel client={client} groups={groups} reusable={worthCompacting ? freeInside : 0} />

      <section className="panel" aria-labelledby="prune-heading">
        <h2 id="prune-heading">Prune Old Catalog Entries</h2>
        <p className="status-banner">Removes catalog entries, not downloads. Protected, bookmarked, and locally copied files are never pruned.</p>
        <div className="field-row">
          <label>
            Older than (days){" "}
            <input aria-label="Prune older than days" type="number" min={0} max={36500} step={1} aria-invalid={!daysValid}
              aria-describedby={daysValid ? undefined : "prune-days-error"} disabled={busy} value={olderThanDays}
              onChange={(e) => { setOlderThanDays(e.target.value); setPlan(null); }} />
          </label>
          {!daysValid && <small id="prune-days-error">Enter a whole number from 0 through 36,500 days.</small>}
          <label>Group <select value={groupId} disabled={busy} onChange={e => { setGroupId(e.target.value); setPlan(null); }}>
            <option value="">All groups</option>{groups.map(g => <option key={g.group_id} value={g.group_id}>{g.group_name}</option>)}
          </select></label>
          <button type="button" disabled={busy || !daysValid} onClick={() => void run(async () => {
            const criteria: PruneCriteria = {
              older_than_utc: cutoff,
              group_id: groupId || null,
            };
            const result = await client.planPrune(criteria);
            if (!isPlan(result)) throw new Error("Malformed prune plan");
            setPlan({ criteria, result, revision: catalogRevision });
            setOutcome(null);
            return `Prune plan: ${result.eligible_files} file(s) eligible`;
          }, "Prune planning failed")}>Plan Prune</button>
        </div>
        {plan && plan.revision === catalogRevision && (
          <div>
            <dl className="stat-grid" aria-label="Prune plan">
              <dt>Older than</dt><dd>{formatUtc(plan.criteria.older_than_utc!)}</dd>
              <dt>Group</dt><dd>{plan.criteria.group_id ?? "All groups"}</dd>
              <dt>Eligible files</dt><dd>{plan.result.eligible_files}</dd>
              <dt>Eligible articles</dt><dd>{plan.result.eligible_articles}</dd>
              <dt>Affected ranges</dt><dd>{plan.result.affected_ranges}</dd>
              <dt>Skipped (protected)</dt><dd>{plan.result.skipped_protected_files}</dd>
            </dl>
            <ConfirmButton label="Execute Prune" confirmLabel="Execute Prune"
              target={JSON.stringify([plan.criteria, plan.revision])}
              description={`Execute prune for ${plan.result.eligible_files} eligible file(s), ${plan.result.eligible_articles} article(s), ${plan.result.affected_ranges} range(s) (${plan.result.skipped_protected_files} protected skipped)?`}
              disabled={busy} onConfirm={() => run(async () => {
                const res = await client.executePrune(plan.criteria);
                setOutcome(res);
                onCatalogChanged();
                setPlan(null);
                return `Pruned ${res.deleted_files ?? 0} file(s)`;
              }, "Prune failed")} />
          </div>
        )}
        {outcome && (
          <p className="status-banner">
            Deleted {outcome.deleted_files} file(s), {outcome.deleted_articles} article(s), {outcome.pruned_ranges} range(s).
          </p>
        )}
      </section>

      <CompactPanel client={client} freeSpace={freeInside}
        onFinished={() => void diagnostics.refresh()} />

      <BackupsPanel client={client} switches={switches.data?.switches ?? []} pendingSwitch={pendingSwitch} onSwitch={onSwitch}
        rootPath={diag?.root_path} onChanged={() => void diagnostics.refresh()} onRestored={() => {
          setPlan(null);
          onCatalogChanged();
          void switches.refresh();
        }} />
    </div>
  );
}
