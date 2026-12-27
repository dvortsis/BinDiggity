import { formatBytes, formatUtc, plural } from "./format";
import { useEffect, useRef, useState } from "react";
import { type ApiClient, errorText, isHandedOver } from "../api";
import { useBackground, useOldPostCount, workResult } from "./backgroundWork";
import { BackupsPanel } from "./BackupsPanel";
import { CompactPanel } from "./CompactPanel";
import { ConfirmButton } from "./ConfirmButton";
import { RefreshIcon } from "./Icons";
import { RetentionPanel, Kept } from "./RetentionPanel";
import type {
  AutomationSwitchDto,
  NewsgroupDto,
  PruneCriteria,
  WorkKind,
  StorageDiagnosticsDto,
} from "../contracts";

import { useResource } from "./WorkspacePanels";
import { Skeleton } from "./Skeleton";
import { off } from "./tip";

function isDiagnostics(value: unknown): value is StorageDiagnosticsDto {
  const v = value as Partial<StorageDiagnosticsDto> | null;
  return !!v && typeof v.volume_total_bytes === "number" && typeof v.catalog_db_bytes === "number";
}

const count = (n: number | null | undefined) => n?.toLocaleString() ?? "Unknown";
const FORECAST_ARTICLES = 1_000_000;
const MEASURE_AGAIN_MS = 1500;
/** A smaller write-ahead log says nothing. */
const NOTABLE_WAL = 1_000_000;

function FactTable({ label, rows }: { label: string; rows: [string, string][] }) {
  return <table className="data-table fact-table" aria-label={label}><tbody>
    {rows.map(([name, value]) => <tr key={name}><th scope="row">{name}</th><td>{value}</td></tr>)}</tbody></table>;
}

/** Storage diagnostics, reference-safe pruning, DB maintenance, and backups. */
export function StorageBackupPanel({ client, groups, onCatalogChanged, switches, pendingSwitch, onSwitch }: {
  client: ApiClient; groups: NewsgroupDto[]; onCatalogChanged: () => void;
  switches: ReturnType<typeof useResource<{ switches: AutomationSwitchDto[] }>>;
  pendingSwitch: string | null; onSwitch: (key: string, enabled: boolean) => void;
}) {
  const read = async (follow: boolean) => {
    const result = await client.getStorageDiagnostics(follow);
    if (!isDiagnostics(result)) throw new Error("Diagnostics unavailable.");
    return result;
  };
  const diagnostics = useResource(() => read(false));
  const diag = diagnostics.data;
  const { setData: setSizes } = diagnostics;
  // Folders and the catalog take longer to measure. Their sizes follow.
  useEffect(() => {
    if (!diag?.measuring) return;
    let left = false;
    const timer = window.setTimeout(() => void read(true).then(sizes => { if (!left) setSizes(sizes); }, () => { if (!left) setSizes({ ...diag, measuring: false }); }), MEASURE_AGAIN_MS);
    return () => { left = true; window.clearTimeout(timer); };
  }, [diag, client, setSizes]);
  const freeInside = diag ? diag.sqlite_freelist_count * diag.sqlite_page_size : null;
  const worthCompacting = freeInside !== null && freeInside > 2 ** 30 && freeInside >= diag!.catalog_db_bytes / 5;
  const { works, oldPosts } = useBackground();
  const own = useOldPostCount(client);
  /** The count outlives this page where the application keeps it. */
  const { count: counted, start, clear } = oldPosts ?? own;
  const plan = counted?.result ? { criteria: counted.criteria, result: counted.result } : null;
  const counting = !!counted && !counted.result && !counted.error;
  const [olderThanDays, setOlderThanDays] = useState(String(counted?.days ?? 90));
  const [groupId, setGroupId] = useState(counted?.criteria.group_id ?? "");
  const [asked, setAsked] = useState<ReadonlySet<WorkKind>>(new Set());
  const [messages, setMessages] = useState<Partial<Record<WorkKind, string>>>({});
  /** Asked for here, or already under way when the page was opened. */
  const goesOn = (kind: WorkKind) => asked.has(kind) || works.some(work => work.kind === kind && work.state === "running");
  const removing = goesOn("prune");

  /** Work that takes longer than a moment goes on by itself, and its row above the footer says how it ends. */
  const run = async (kind: WorkKind, action: () => ReturnType<ApiClient["runMaintenance"]> | ReturnType<ApiClient["executePrune"]>, failure: string) => {
    const say = (text: string) => setMessages(old => ({ ...old, [kind]: text }));
    setAsked(old => new Set(old).add(kind));
    say("");
    try {
      const answer = await action();
      if (isHandedOver(answer)) return;
      say(workResult({ kind, label: "", state: "done", result: { ...answer }, error: null }));
      if (kind === "prune") onCatalogChanged();
      await diagnostics.refresh();
    } catch (err) {
      say(`Error: ${errorText(err, failure)}`);
    } finally {
      setAsked(old => { const next = new Set(old); next.delete(kind); return next; });
    }
  };
  const ended = works.filter(work => (work.kind === "prune" || work.kind === "check_catalog") && work.state !== "running").length;
  const seen = useRef(ended);
  const { refresh: readSizes } = diagnostics;
  useEffect(() => {
    if (ended > seen.current) void readSizes();
    seen.current = ended;
  }, [ended, readSizes]);

  const days = Number(olderThanDays);
  const cutoff = Math.floor(Date.now() / 1000) - days * 86_400;
  const removedFrom = !plan?.criteria.group_id ? "all newsgroups" : groups.find(g => g.group_id === plan.criteria.group_id)?.group_name ?? "one newsgroup";
  const daysValid = olderThanDays.trim() !== "" && Number.isInteger(days) && days >= 0 && days <= 36_500 &&
    Number.isSafeInteger(cutoff) && Number.isFinite(new Date(cutoff * 1000).getTime());

  /** A figure that takes longer to find out. */
  const later = (value: number | undefined, text: (value: number) => string) => value !== undefined ? text(value) : diag?.measuring ? "Measuring…" : "Unknown";
  const summary: [string, string][] = diag ? [
    ["Free on this disk", `${formatBytes(diag.volume_free_bytes)} of ${formatBytes(diag.volume_total_bytes)}`],
    ["Catalog", formatBytes(diag.catalog_db_bytes)],
    // On top of the size that the parts below on backups and on compacting name.
    ...(diag.catalog_wal_bytes >= NOTABLE_WAL ? [["Recent changes, not in the catalog file yet", formatBytes(diag.catalog_wal_bytes)] as [string, string]] : []),
    ["Downloads", later(diag.downloads_bytes, formatBytes)],
    ["Cache", later(diag.cache_dir_bytes, formatBytes)],
    ["Backups", later(diag.backups_bytes, formatBytes)],
    ["Posts in the catalog", later(diag.article_count, count)],
    ["Files in the catalog", later(diag.file_count, count)],
    [`Space for ${FORECAST_ARTICLES.toLocaleString()} more posts`, later(diag.estimated_bytes_per_article, each => "About " + formatBytes(each * FORECAST_ARTICLES))],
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
    ["Staging", later(diag.staging_bytes, formatBytes)],
    ["Scratch", later(diag.scratch_bytes, formatBytes)],
    ["Logs", later(diag.logs_bytes, formatBytes)],
    ["Per article", later(diag.estimated_bytes_per_article, formatBytes)],
    ["Folder ID", diag.root_uuid],
  ] : [];

  return (
    <div className="settings-stack">
      <section className="panel" aria-labelledby="storage-diag-heading">
        <div className="panel-heading">
          <h2 id="storage-diag-heading">Space used</h2>
          <button type="button" className="icon-button" aria-label="Refresh sizes" title="Refresh" onClick={() => void diagnostics.refresh()}><RefreshIcon size={16} /></button>
          <button type="button" title="Tidies the database and checks it for damage" disabled={goesOn("check_catalog")} {...off(goesOn("check_catalog") && "The check is running")}
            onClick={() => void run("check_catalog", () => client.runMaintenance(), "The check failed")}>{goesOn("check_catalog") ? "Checking the catalog…" : "Check the catalog now"}</button>
        </div>
        <p className="status-banner section-message" aria-live="polite">{messages.check_catalog}</p>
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
        <Kept kinds={["Your saved copies", "Downloaded", "Protected", "Bookmarked"]} />
        <div className="field-row">
          <label>Newsgroup <select value={groupId} onChange={e => { setGroupId(e.target.value); clear(); }}>
            <option value="">All newsgroups</option>{groups.map(g => <option key={g.group_id} value={g.group_id}>{g.group_name}</option>)}
          </select></label>
          <label>
            Older than (days){" "}
            <input type="number" min={0} max={36500} step={1} aria-invalid={!daysValid}
              aria-describedby={daysValid ? undefined : "prune-days-error"} value={olderThanDays}
              onChange={(e) => { setOlderThanDays(e.target.value); clear(); }} />
          </label>
          <button type="button" disabled={counting || !daysValid} {...off(counting ? "They are being counted" : !daysValid && "Enter a whole number of days first")} onClick={() => {
            setMessages(old => ({ ...old, prune: "" }));
            start({ older_than_utc: cutoff, group_id: groupId || null }, days);
          }}>Count old posts</button>
          {!daysValid && <small id="prune-days-error">Enter a whole number from 0 through 36,500 days.</small>}
        </div>
        <p className="status-banner section-message" aria-live="polite">{messages.prune}</p>
        {counting && <p role="status">Counting the old posts… You can leave this page meanwhile. <button type="button" className="quiet-btn" onClick={clear}>Cancel</button></p>}
        {counted?.error && <p role="alert">{counted.error}</p>}
        {plan && (
          <div>
            <dl className="stat-grid" aria-label="Posts to remove">
              <dt>Posted before</dt><dd>{formatUtc(plan.criteria.older_than_utc!)}</dd>
              <dt>Newsgroup</dt><dd>{plan.criteria.group_id ? removedFrom : "All newsgroups"}</dd>
              <dt>Files to remove</dt><dd>{count(plan.result.eligible_files)}</dd>
              <dt>Posts to remove</dt><dd>{count(plan.result.eligible_articles)}</dd>
              <dt>Files kept because they are protected</dt><dd>{count(plan.result.skipped_protected_files)}</dd>
            </dl>
            {plan.result.eligible_files === 0 && plan.result.eligible_articles === 0 ? <p>Nothing is old enough to remove.</p> :
            <ConfirmButton label="Remove old posts" confirmLabel="Remove old posts"
              target={JSON.stringify(plan.criteria)}
              description={`Remove ${plural(plan.result.eligible_files, "file")} and ${plural(plan.result.eligible_articles, "post")} posted before ${formatUtc(plan.criteria.older_than_utc!)} in ${removedFrom} from the catalog? This cannot be undone.`}
              disabled={removing} onConfirm={async () => { await run("prune", () => client.executePrune(plan.criteria), "The old posts could not be removed"); clear(); }} />}
          </div>
        )}
      </section>

      <CompactPanel client={client} freeSpace={freeInside}
        onFinished={() => void diagnostics.refresh()} />
      </div><div className="panel-column">
      <BackupsPanel client={client} switches={switches.data?.switches ?? []} pendingSwitch={pendingSwitch} onSwitch={onSwitch}
        rootPath={diag?.root_path} onChanged={() => void diagnostics.refresh()} onRestored={() => {
          clear();
          onCatalogChanged();
          void switches.refresh();
        }} /></div></div>
    </div>
  );
}
