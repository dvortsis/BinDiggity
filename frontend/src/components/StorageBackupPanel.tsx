import { useCallback, useEffect, useState } from "react";
import { type ApiClient, arrayField, errorText } from "../api";
import type {
  BackupReceiptDto,
  BackupTier,
  PruneCriteria,
  PruneOutcomeDto,
  PrunePlanDto,
  StorageDiagnosticsDto,
} from "../contracts";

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
  return new Date(secs * 1000).toLocaleString();
}

function isDiagnostics(value: unknown): value is StorageDiagnosticsDto {
  const v = value as Partial<StorageDiagnosticsDto> | null;
  return !!v && typeof v.volume_total_bytes === "number" && typeof v.catalog_db_bytes === "number";
}

function isPlan(value: unknown): value is PrunePlanDto {
  return !!value && typeof (value as PrunePlanDto).eligible_files === "number";
}

const FORECAST_ARTICLES = 1_000_000;

/** Storage diagnostics, reference-safe pruning, DB maintenance, and Tier A/B backups. */
export function StorageBackupPanel({ client }: { client: ApiClient }) {
  const [diag, setDiag] = useState<StorageDiagnosticsDto | null>(null);
  const [receipts, setReceipts] = useState<BackupReceiptDto[]>([]);
  const [olderThanDays, setOlderThanDays] = useState("90");
  const [plan, setPlan] = useState<{ criteria: PruneCriteria; result: PrunePlanDto } | null>(null);
  const [outcome, setOutcome] = useState<PruneOutcomeDto | null>(null);
  const [restoreJson, setRestoreJson] = useState("");
  const [restoreArmed, setRestoreArmed] = useState(false);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");

  const reload = useCallback(async () => {
    const [d, b] = await Promise.allSettled([client.getStorageDiagnostics(), client.listBackups()]);
    if (d.status === "fulfilled" && isDiagnostics(d.value)) setDiag(d.value);
    if (b.status === "fulfilled") setReceipts(arrayField<BackupReceiptDto>(b.value, "receipts"));
  }, [client]);

  useEffect(() => {
    void reload();
  }, [reload]);

  const run = async (action: () => Promise<string>, failure: string) => {
    setBusy(true);
    try {
      setMessage(await action());
      await reload();
    } catch (err) {
      setMessage(`Error: ${errorText(err, failure)}`);
    } finally {
      setBusy(false);
    }
  };

  const days = Number(olderThanDays);
  const daysValid = olderThanDays.trim() !== "" && Number.isInteger(days) && days >= 0;

  const rows: [string, string][] = diag ? [
    ["Volume free / total", `${formatBytes(diag.volume_free_bytes)} / ${formatBytes(diag.volume_total_bytes)}`],
    ["Catalog DB", formatBytes(diag.catalog_db_bytes)],
    ["Catalog WAL", formatBytes(diag.catalog_wal_bytes)],
    ["Catalog SHM", formatBytes(diag.catalog_shm_bytes)],
    ["SQLite allocated (dbstat)", formatBytes(diag.dbstat_allocated_bytes)],
    ["SQLite pages (free)", `${diag.sqlite_page_count.toLocaleString()} × ${diag.sqlite_page_size} B (${diag.sqlite_freelist_count.toLocaleString()} free)`],
    ["Downloads", formatBytes(diag.downloads_bytes)],
    ["Cache directory", formatBytes(diag.cache_dir_bytes)],
    ["Media memory cache", formatBytes(diag.media_memory_cache_bytes)],
    ["Staging", formatBytes(diag.staging_bytes)],
    ["Backups", formatBytes(diag.backups_bytes)],
    ["Scratch", formatBytes(diag.scratch_bytes)],
    ["Logs", formatBytes(diag.logs_bytes)],
    ["Articles / files", `${diag.article_count.toLocaleString()} / ${diag.file_count.toLocaleString()}`],
    ["Bytes per article", formatBytes(diag.estimated_bytes_per_article)],
    [`Forecast per ${FORECAST_ARTICLES.toLocaleString()} articles`, formatBytes(diag.estimated_bytes_per_article * FORECAST_ARTICLES)],
  ] : [];

  return (
    <div className="section-columns">
      <p className="status-banner section-message" aria-live="polite">{message}</p>

      <section className="panel" aria-labelledby="storage-diag-heading">
        <div className="row-inline">
          <h2 id="storage-diag-heading" className="grow">Storage Diagnostics</h2>
          <button type="button" onClick={() => void reload()}>Refresh Diagnostics</button>
        </div>
        {diag ? (
          <>
            <p className="status-banner">Root {diag.root_path} · {diag.root_uuid}</p>
            <table className="data-table" aria-label="Storage diagnostics">
              <tbody>
                {rows.map(([label, value]) => (
                  <tr key={label}><th scope="row">{label}</th><td>{value}</td></tr>
                ))}
              </tbody>
            </table>
          </>
        ) : (
          <p className="status-banner">Diagnostics unavailable.</p>
        )}
        <button type="button" disabled={busy} onClick={() => void run(async () => {
          const res = await client.runMaintenance();
          return `Maintenance complete${typeof res.freed_bytes === "number" ? ` (freed ${formatBytes(res.freed_bytes)})` : ""}`;
        }, "Maintenance failed")}>Run DB Maintenance</button>
      </section>

      <section className="panel" aria-labelledby="prune-heading">
        <h2 id="prune-heading">Reference-safe Prune Planner</h2>
        <p className="status-banner">Protected, bookmarked, and locally copied files are never pruned.</p>
        <div className="row-inline">
          <label>
            Older than (days){" "}
            <input aria-label="Prune older than days" type="number" min={0} value={olderThanDays}
              onChange={(e) => { setOlderThanDays(e.target.value); setPlan(null); }} />
          </label>
          <button type="button" disabled={busy || !daysValid} onClick={() => void run(async () => {
            const criteria: PruneCriteria = {
              older_than_utc: Math.floor(Date.now() / 1000) - days * 86_400,
              group_id: null,
            };
            const result = await client.planPrune(criteria);
            if (!isPlan(result)) throw new Error("Malformed prune plan");
            setPlan({ criteria, result });
            setOutcome(null);
            return `Prune plan: ${result.eligible_files} file(s) eligible`;
          }, "Prune planning failed")}>Plan Prune</button>
        </div>
        {plan && (
          <div className="confirm-box">
            <dl className="stat-grid" aria-label="Prune plan">
              <dt>Eligible files</dt><dd>{plan.result.eligible_files}</dd>
              <dt>Eligible articles</dt><dd>{plan.result.eligible_articles}</dd>
              <dt>Affected ranges</dt><dd>{plan.result.affected_ranges}</dd>
              <dt>Skipped (protected)</dt><dd>{plan.result.skipped_protected_files}</dd>
            </dl>
            <button type="button" className="danger-btn" disabled={busy} onClick={() => void run(async () => {
              const res = await client.executePrune(plan.criteria);
              setOutcome(res);
              setPlan(null);
              return `Pruned ${res.deleted_files ?? 0} file(s)`;
            }, "Prune failed")}>Execute Confirmed Prune</button>
          </div>
        )}
        {outcome && (
          <p className="status-banner">
            Deleted {outcome.deleted_files} file(s), {outcome.deleted_articles} article(s), {outcome.pruned_ranges} range(s).
          </p>
        )}
      </section>

      <section className="panel" aria-labelledby="backups-heading">
        <h2 id="backups-heading">Backups</h2>
        <div className="row-inline">
          {(["tier_a", "tier_b"] as BackupTier[]).map((tier) => (
            <button key={tier} type="button" disabled={busy} onClick={() => void run(async () => {
              const res = await client.createBackup(tier);
              return res.receipt ? `Backup receipt ${res.receipt.receipt_id} (${res.receipt.rel_path})` : "Backup created";
            }, "Backup failed")}>
              {tier === "tier_a" ? "Create Tier A Backup (JSON)" : "Create Tier B Backup (SQLite)"}
            </button>
          ))}
        </div>
        <h3>Backup Receipts</h3>
        {receipts.length === 0 ? <p className="status-banner">No backup receipts.</p> : (
          <table className="data-table" aria-label="Backup receipts">
            <thead><tr><th>#</th><th>Tier</th><th>Path</th><th>Size</th><th>BLAKE3</th><th>Schema</th><th>Created</th></tr></thead>
            <tbody>
              {receipts.map((r) => (
                <tr key={r.receipt_id}>
                  <td>{r.receipt_id}</td>
                  <td>{r.tier === "tier_a" ? "Tier A" : "Tier B"}</td>
                  <td>{r.rel_path}</td>
                  <td>{formatBytes(r.byte_size)}</td>
                  <td><code title={r.blake3_hex}>{r.blake3_hex.slice(0, 12)}…</code></td>
                  <td>v{r.schema_version}</td>
                  <td>{formatUtc(r.created_at_utc)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
        <h3>Restore Tier A</h3>
        <textarea aria-label="Tier A bundle JSON" rows={5} value={restoreJson}
          onChange={(e) => { setRestoreJson(e.target.value); setRestoreArmed(false); }}
          placeholder='{"schema_version": 4, ...}' />
        <div className="row-inline">
          {!restoreArmed ? (
            <button type="button" disabled={busy || !restoreJson.trim()} onClick={() => {
              try {
                JSON.parse(restoreJson);
                setRestoreArmed(true);
                setMessage("Restoring replaces user state (saved searches, bookmarks, policies). Confirm to continue.");
              } catch {
                setMessage("Error: Tier A bundle is not valid JSON");
              }
            }}>Restore Tier A</button>
          ) : (
            <>
              <button type="button" className="danger-btn" disabled={busy} onClick={() => void run(async () => {
                setRestoreArmed(false);
                const res = await client.restoreTierA(restoreJson);
                setRestoreJson("");
                return `Restored ${res.restored_rows ?? 0} row(s) from Tier A bundle`;
              }, "Restore failed")}>Confirm Restore Tier A</button>
              <button type="button" onClick={() => setRestoreArmed(false)}>Cancel Restore</button>
            </>
          )}
        </div>
      </section>
    </div>
  );
}
