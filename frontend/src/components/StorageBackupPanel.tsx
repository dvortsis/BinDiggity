import { formatBytes, formatUtc, plural } from "./format";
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
import { Skeleton } from "./Skeleton";

function isDiagnostics(value: unknown): value is StorageDiagnosticsDto {
  const v = value as Partial<StorageDiagnosticsDto> | null;
  return !!v && typeof v.volume_total_bytes === "number" && typeof v.catalog_db_bytes === "number";
}

function isPlan(value: unknown): value is PrunePlanDto {
  return !!value && typeof (value as PrunePlanDto).eligible_files === "number";
}

const count = (n: number | null | undefined) => n?.toLocaleString() ?? "Unknown";
const FORECAST_ARTICLES = 1_000_000;

function FactTable({ label, rows }: { label: string; rows: [string, string][] }) {
  return <table className="data-table fact-table" aria-label={label}><tbody>
    {rows.map(([name, value]) => <tr key={name}><th scope="row">{name}</th><td>{value}</td></tr>)}</tbody></table>;
}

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

  const summary: [string, string][] = diag ? [
    ["Free on this disk", `${formatBytes(diag.volume_free_bytes)} of ${formatBytes(diag.volume_total_bytes)}`],
    ["Catalog", formatBytes(diag.catalog_db_bytes + diag.catalog_wal_bytes)],
    ["Downloads", formatBytes(diag.downloads_bytes)],
    ["Cache", formatBytes(diag.cache_dir_bytes)],
    ["Backups", formatBytes(diag.backups_bytes)],
    ["Posts in the catalog", count(diag.article_count)],
    ["Files in the catalog", count(diag.file_count)],
    [`Space for ${FORECAST_ARTICLES.toLocaleString()} more posts`, Number.isFinite(diag.estimated_bytes_per_article) ? "About " + formatBytes(diag.estimated_bytes_per_article * FORECAST_ARTICLES) : "Unknown"],
  ] : [];
  const rows: [string, string][] = diag ? [
    ["Catalog file", formatBytes(diag.catalog_db_bytes)],
    ["Free inside the catalog", formatBytes(diag.sqlite_freelist_count * diag.sqlite_page_size)],
    ["Catalog WAL", formatBytes(diag.catalog_wal_bytes)],
    ["Catalog SHM", formatBytes(diag.catalog_shm_bytes)],
    ["SQLite allocated", formatBytes(diag.dbstat_allocated_bytes)],
    ["SQLite pages", `${count(diag.sqlite_page_count)} of ${count(diag.sqlite_page_size)} B`],
    ["Free SQLite pages", count(diag.sqlite_freelist_count)],
    ["Media memory cache", formatBytes(diag.media_memory_cache_bytes)],
    ["Staging", formatBytes(diag.staging_bytes)],
    ["Scratch", formatBytes(diag.scratch_bytes)],
    ["Logs", formatBytes(diag.logs_bytes)],
    ["Per article", formatBytes(diag.estimated_bytes_per_article)],
    ["Folder ID", diag.root_uuid],
  ] : [];

  return (
    <div className="settings-stack">
      <p className="status-banner section-message" aria-live="polite">{message}</p>

      <section className="panel" aria-labelledby="storage-diag-heading">
        <div className="panel-heading">
          <h2 id="storage-diag-heading">Space used</h2>
          <button type="button" className="icon-button" aria-label="Refresh sizes" title="Refresh" onClick={() => void diagnostics.refresh()}><RefreshIcon size={16} /></button>
          <button type="button" title="Tidies the database and checks it for damage" disabled={busy} onClick={() => void run(async () => {
            const res = await client.runMaintenance();
            return `The catalog is ${res.integrity_ok ? "in order" : "damaged. Restore a backup"}. ${formatBytes(res.freed_bytes)} freed.`;
          }, "The check failed")}>Check the catalog now</button>
        </div>
        {diagnostics.error && <p role="alert">{diagnostics.error} {diag && "Showing last successful reading."}</p>}
        {diag && (
          <>
            <p className="panel-lead">Data folder: <span className="path">{diag.root_path}</span></p>
            <FactTable label="Space used" rows={summary} />
            <details className="panel-footer"><summary>Technical details</summary><FactTable label="Technical details" rows={rows} /></details>
          </>
        )}
        {!diag && !diagnostics.error && <Skeleton label="Reading sizes." rows={3} />}
      </section>

      <div className="section-columns"><div className="panel-column">
      <RetentionPanel client={client} groups={groups} reusable={worthCompacting ? freeInside : 0} />

      <section className="panel" aria-labelledby="prune-heading">
        <h2 id="prune-heading">Remove old posts now</h2>
        <p className="panel-lead">Removes posts from the catalog once. Downloads stay, and so do protected, bookmarked and downloaded files.</p>
        <div className="field-row">
          <label>
            Older than (days){" "}
            <input type="number" min={0} max={36500} step={1} aria-invalid={!daysValid}
              aria-describedby={daysValid ? undefined : "prune-days-error"} disabled={busy} value={olderThanDays}
              onChange={(e) => { setOlderThanDays(e.target.value); setPlan(null); }} />
          </label>
          {!daysValid && <small id="prune-days-error">Enter a whole number from 0 through 36,500 days.</small>}
          <label>Newsgroup <select value={groupId} disabled={busy} onChange={e => { setGroupId(e.target.value); setPlan(null); }}>
            <option value="">All newsgroups</option>{groups.map(g => <option key={g.group_id} value={g.group_id}>{g.group_name}</option>)}
          </select></label>
          <button type="button" disabled={busy || !daysValid} onClick={() => void run(async () => {
            const criteria: PruneCriteria = {
              older_than_utc: cutoff,
              group_id: groupId || null,
            };
            const result = await client.planPrune(criteria);
            if (!isPlan(result)) throw new Error("The server sent an answer that could not be read.");
            setPlan({ criteria, result, revision: catalogRevision });
            setOutcome(null);
            return "";
          }, "The posts could not be counted")}>Count old posts</button>
        </div>
        {plan && plan.revision === catalogRevision && (
          <div>
            <dl className="stat-grid" aria-label="Posts to remove">
              <dt>Posted before</dt><dd>{formatUtc(plan.criteria.older_than_utc!)}</dd>
              <dt>Newsgroup</dt><dd>{plan.criteria.group_id ? groups.find(g => g.group_id === plan.criteria.group_id)?.group_name ?? "One newsgroup" : "All newsgroups"}</dd>
              <dt>Files to remove</dt><dd>{count(plan.result.eligible_files)}</dd>
              <dt>Posts to remove</dt><dd>{count(plan.result.eligible_articles)}</dd>
              <dt>Files kept because they are protected</dt><dd>{count(plan.result.skipped_protected_files)}</dd>
            </dl>
            {plan.result.eligible_files === 0 && plan.result.eligible_articles === 0 ? <p>Nothing is old enough to remove.</p> :
            <ConfirmButton label="Remove old posts" confirmLabel="Remove old posts"
              target={JSON.stringify([plan.criteria, plan.revision])}
              description={`Remove ${plural(plan.result.eligible_files, "file")} and ${plural(plan.result.eligible_articles, "post")} from the catalog? This cannot be undone.`}
              disabled={busy} onConfirm={() => run(async () => {
                const res = await client.executePrune(plan.criteria);
                setOutcome(res);
                onCatalogChanged();
                setPlan(null);
                return "";
              }, "The old posts could not be removed")} />}
          </div>
        )}
        {outcome && (
          <p className="status-banner">
            Removed {plural(outcome.deleted_files, "file")} and {plural(outcome.deleted_articles, "post")} from the catalog.
          </p>
        )}
      </section>

      <CompactPanel client={client} freeSpace={freeInside}
        onFinished={() => void diagnostics.refresh()} />
      </div><div className="panel-column">
      <BackupsPanel client={client} switches={switches.data?.switches ?? []} pendingSwitch={pendingSwitch} onSwitch={onSwitch}
        rootPath={diag?.root_path} onChanged={() => void diagnostics.refresh()} onRestored={() => {
          setPlan(null);
          onCatalogChanged();
          void switches.refresh();
        }} /></div></div>
    </div>
  );
}
