import { useEffect, useRef, useState } from "react";
import { errorText, type ApiClient } from "../api";
import type { DecimalId, DurableJobDto, NzbDocument } from "../contracts";
import { readNzbFile, SupplementalNzb } from "./NzbExchange";
import type { BrowseGroup, NzbIntake } from "./NzbIntake";
import { RepairPanel } from "./RepairPanel";
import { NzbArchivesView } from "./WorkflowViews";
import { SectionTabs, ReadStatus, useResource } from "./WorkspacePanels";
import { downloadStatus, useOperation } from "./FileDetails";
import { ConfirmButton } from "./ConfirmButton";
import { formatBytes, formatUtc } from "./StorageBackupPanel";
import { activeJob, type TransfersInventory, type TransferTab } from "./useTransfers";
import { HistoryPanel } from "./FileEvidence";
import { PresetsPanel, PRIORITIES } from "./PresetDownloads";
import { AlertIcon, DownloadIcon, FolderIcon, GroupsIcon, LayersIcon, PauseIcon, PlayIcon, QueueIcon, RefreshIcon } from "./Icons";

const KIND_LABELS: Record<string, string> = {
  header_crawl: "Header crawl", file_retrieve: "File retrieval",
  file_download: "File download", grouping_refresh: "Grouping refresh",
};
const KIND_ICONS = { header_crawl: GroupsIcon, file_retrieve: DownloadIcon, file_download: DownloadIcon, grouping_refresh: LayersIcon };
export function jobLabel(job: DurableJobDto) { return KIND_LABELS[job.kind] ?? job.kind.replaceAll("_", " "); }

/** What a download job works on, as far as its payload says. */
function downloadTarget(job: DurableJobDto): { fileId: DecimalId | null; path: string | null; repair: boolean } {
  try {
    const payload = JSON.parse(job.payload_json) as { file_id?: unknown; dest_rel_path?: unknown; repair?: unknown };
    return {
      fileId: typeof payload.file_id === "string" ? payload.file_id : null,
      path: typeof payload.dest_rel_path === "string" ? payload.dest_rel_path : null,
      repair: payload.repair === true,
    };
  } catch {
    return { fileId: null, path: null, repair: false };
  }
}

/** Jobs that failed in an older version stored the technical text instead of a sentence. */
const TECHNICAL_ERROR = /^(internal persistence error|invalid query AST|authentication or authorization denied|unsafe filesystem path|external file conflict)/;

/** What happened to a failed job, in words for the user. */
export function jobFailureText(job: DurableJobDto) {
  if (job.last_error && !TECHNICAL_ERROR.test(job.last_error)) return job.last_error;
  switch (job.failure_class) {
    case "transient_remote": return "The provider was temporarily unavailable.";
    case "user_or_config_action": return "Check the job settings and provider configuration.";
    case "source_absent": return "The requested content was unavailable from the source.";
    case "integrity_or_security": return "The job stopped because an integrity or security check failed.";
    case "resource_pressure": return "The job had insufficient resources to continue.";
    case "unsupported_or_ambiguous": return "The job could not interpret or process the supplied content.";
    case "internal_persistence": return "The application could not read or save the job data.";
    default: return "The job encountered a problem.";
  }
}

function JobRow({ job, client, refresh, status, reconcile, focus }: {
  job: DurableJobDto; client: ApiClient; refresh: () => void; status: (s: string) => void;
  reconcile: (job: DurableJobDto) => void; focus: boolean;
}) {
  const row = useRef<HTMLLIElement>(null);
  useEffect(() => { if (focus) row.current?.focus(); }, [focus]);
  const [nzb, setNzb] = useState<NzbDocument>("");
  const op = useOperation();
  const id = job.job_id;
  const total = job.progress_total;
  const measured = total !== null && Number.isFinite(total) && total > 0 && Number.isFinite(job.progress_done) && job.progress_done >= 0 && job.progress_done <= total;
  const isDownload = job.kind === "file_download";
  const target = isDownload ? downloadTarget(job) : null;
  // Downloads count bytes. A finished one without a known size reports a single step.
  const amount = (n: number) => isDownload && total! > 1 ? formatBytes(n) : n.toLocaleString();
  const Icon = KIND_ICONS[job.kind] ?? QueueIcon;
  const canRetry = (job.state === "failed" || job.state === "cancelled") && typeof client.retryJob === "function";
  const hasFailure = Boolean(job.failure_class || job.last_error);
  function transition(action: "pauseJob" | "resumeJob" | "cancelJob" | "retryJob") {
    return op.run(async () => {
      try {
        const res = await client[action](id);
        reconcile(res.job);
        status(`Job ${id} · ${res.job.state}${res.changed ? "" : " (unchanged)"}`);
      } finally { refresh(); }
    });
  }
  return <li ref={row} tabIndex={-1} className="job-row" data-state={job.state} data-focused={focus || undefined}>
    <span className="job-kind-icon" aria-hidden="true"><Icon /></span>
    <div className="job-identity"><strong>{target?.repair ? "PAR2 repair" : jobLabel(job)} · #{id}</strong>
      {target?.path && <small>{target.path}</small>}
      <small>Updated {formatUtc(job.updated_at_utc)} · Attempt {job.attempts} of {job.max_attempts}</small></div>
    <span className="state-pill" data-state={job.state}>{job.state === "succeeded" ? "Completed" : job.state}</span>
    <div className="job-progress">{measured ? <><progress value={job.progress_done} max={total!}
      aria-label={`Progress for job ${id}`} /><span>{Math.round(job.progress_done / total! * 100)}% · {amount(job.progress_done)} / {amount(total!)}</span></>
      : <span className="muted">{job.state === "running" ? "Progress not reported" : "-"}</span>}</div>
    <div className="job-actions">
      {job.kind === "file_download" && job.state === "queued" && typeof client.setJobPriority === "function" &&
        <select aria-label={`Priority of job ${id}`} title="Priority" disabled={op.busy} value={job.priority ?? 0} onChange={e => {
          const priority = Number(e.target.value);
          void op.run(async () => {
            try { reconcile((await client.setJobPriority(id, priority)).job); status(`Changed the priority of job ${id}.`); }
            finally { refresh(); }
          });
        }}>{PRIORITIES.map(([value, label]) => <option key={value} value={value}>{label} priority</option>)}</select>}
      {activeJob(job) && <button aria-label={`Pause job ${id}`} disabled={op.busy} onClick={() => transition("pauseJob")}><PauseIcon size={16} />Pause</button>}
      {job.state === "paused" && <button aria-label={`Resume job ${id}`} disabled={op.busy} onClick={() => transition("resumeJob")}><PlayIcon size={16} />Resume</button>}
      {(activeJob(job) || job.state === "paused") && <ConfirmButton ariaLabel={`Cancel job ${id}`} label="Cancel" confirmLabel="Cancel Job" target={id + job.state}
        description={`Cancel ${job.state} ${job.kind} job #${id}? A cancelled job cannot resume.`}
        disabled={op.busy} onConfirm={() => transition("cancelJob")} />}
      {canRetry && <button type="button" aria-label={`Retry job ${id}`} disabled={op.busy}
        onClick={() => transition("retryJob")}><RefreshIcon size={16} />Retry</button>}
    </div>
    {hasFailure && <p className="job-error" role="note"><AlertIcon size={16} /> {jobFailureText(job)}</p>}
    <details className="job-details"><summary aria-label={`Job details for ${jobLabel(job)} #${id}`}>Job Details</summary>
      <p>Attempts {job.attempts} / {job.max_attempts}</p>
      <p>Created {formatUtc(job.created_at_utc)} · Updated {formatUtc(job.updated_at_utc)}</p>
      {hasFailure && <div><strong>Technical details</strong><dl>
        {job.failure_class && <><dt>Failure class</dt><dd><code>{job.failure_class}</code></dd></>}
        {job.last_error && job.last_error !== jobFailureText(job) && <><dt>Last error</dt><dd><code>{job.last_error}</code></dd></>}
      </dl></div>}
      {job.kind === "file_download" && <>
        {target?.fileId && !target.repair && (job.state === "failed" || job.state === "cancelled") &&
          <RepairPanel client={client} fileId={target.fileId} onQueued={jobs => {
            status(jobs[0] ? `Queued repair as job ${jobs[0].job_id}.` : "Repair finished."); refresh();
          }} />}
        <label>Supplemental NZB file for job {id}<input type="file" accept=".nzb" disabled={op.busy} onChange={e => {
          const file = e.target.files?.[0];
          if (file) void op.run(async () => setNzb(await readNzbFile(file)));
        }} /></label>
        {typeof nzb === "string" ? <label>Supplemental NZB for job {id}<textarea disabled={op.busy} value={nzb} onChange={e => setNzb(e.target.value)} /></label>
          : <p>{formatBytes(nzb.size)} NZB file loaded.</p>}
        <SupplementalNzb client={client} jobId={id} nzb={nzb} disabled={op.busy}
          onAttached={text => { status(text); setNzb(""); refresh(); }} />
      </>}
    </details>{op.error && <p role="alert">{op.error}</p>}</li>;
}

const CACHES = [["payload", "Files in memory"], ["thumbnail", "Thumbnails in memory"], ["thumbnail_disk", "Thumbnails on disk"]] as const;

function Cache({ client, refresh }: { client: ApiClient; refresh: () => void }) {
  const stats = useResource(() => client.getCacheStats());
  return <section className="panel"><div className="panel-heading"><h2>Cache</h2>
    <button type="button" disabled={stats.pending} onClick={stats.refresh}><RefreshIcon size={16} />Refresh cache statistics</button></div>
    <p className="panel-lead">Recently loaded files and thumbnails, kept so that they open faster. Thumbnails on disk stay after a restart.</p>
    <ReadStatus {...stats} loading={!stats.data && !stats.error} retry={stats.refresh} />
    {stats.data && <div className="table-scroll"><table className="data-table" aria-label="Cache statistics"><thead><tr>
      {["Category", "Entries", "Used", "Limit"].map(label => <th key={label} scope="col">{label}</th>)}
    </tr></thead>
      <tbody>{CACHES.map(([key, label]) => <tr key={key}><th scope="row">{label}</th>
        <td>{stats.data![`${key}_entries`]?.toLocaleString()}</td><td>{formatBytes(stats.data![`${key}_bytes`])}</td><td>{formatBytes(stats.data![`${key}_budget_bytes`])}</td></tr>)}</tbody></table></div>}
    <div className="form-actions panel-footer"><ConfirmButton label="Purge Cache" target="payload and thumbnail cache" description="Purge cached payloads and thumbnails? Offline items may need to be fetched again."
      onConfirm={async () => { const res = await client.purgeCache(); stats.setData(res.stats); refresh(); }} /></div></section>;
}

const STATE_TILES = [
  { state: "running", label: "Running" }, { state: "queued", label: "Queued" }, { state: "paused", label: "Paused" },
  { state: "failed", label: "Failed" }, { state: "succeeded", label: "Completed" },
] as const;

const JOB_FILTER_STATES = [...STATE_TILES, { state: "cancelled", label: "Cancelled" }] as const;
const PAGE_SIZE = 50;

function oldestFirst(a: DurableJobDto, b: DurableJobDto) {
  // IDs are decimal strings and may exceed Number.MAX_SAFE_INTEGER.
  return a.updated_at_utc - b.updated_at_utc || a.job_id.length - b.job_id.length ||
    (a.job_id < b.job_id ? -1 : a.job_id > b.job_id ? 1 : 0);
}

export function TransfersView({ client, mode, tab, setTab, inventory, nzbIntake, downloadFilter, setDownloadFilter, selectedFileIds, onCatalogChanged, onStatus, onBrowseGroup, focusJob }: {
  focusJob: DecimalId | null; mode: "queue" | "downloads";
  client: ApiClient; tab: TransferTab; setTab: (v: TransferTab) => void; inventory: TransfersInventory; nzbIntake: NzbIntake; onBrowseGroup: BrowseGroup;
  downloadFilter: boolean; setDownloadFilter: (value: boolean) => void; selectedFileIds: DecimalId[]; onCatalogChanged: () => void; onStatus: (value: string) => void;
}) {
  const { jobs, downloads, jobsError, downloadsError, jobsStale, downloadsStale, refresh, busy } = inventory;
  const [stateFilter, setStateFilter] = useState<"all" | DurableJobDto["state"]>("all");
  const [newestFirst, setNewestFirst] = useState(true);
  const [page, setPage] = useState(0);
  const baseJobs = downloadFilter ? downloads?.jobs : jobs;
  const shown = (baseJobs ?? []).filter(job => stateFilter === "all" || job.state === stateFilter)
    .sort((a, b) => newestFirst ? oldestFirst(b, a) : oldestFirst(a, b));
  const pageCount = Math.max(1, Math.ceil(shown.length / PAGE_SIZE));
  const currentPage = Math.min(page, pageCount - 1);
  const visibleJobs = shown.slice(currentPage * PAGE_SIZE, (currentPage + 1) * PAGE_SIZE);
  const focusedIndex = shown.findIndex(job => job.job_id === focusJob);
  const openedFocus = useRef<DecimalId | null>(null);
  useEffect(() => {
    if (!focusJob || mode !== "queue") {
      openedFocus.current = null;
    } else if (openedFocus.current !== focusJob && focusedIndex >= 0) {
      openedFocus.current = focusJob;
      setPage(Math.floor(focusedIndex / PAGE_SIZE));
    }
  }, [focusJob, focusedIndex, mode]);

  function selectState(state: typeof stateFilter) {
    setStateFilter(state);
    setPage(0);
  }
  function selectInventory(downloadsOnly: boolean) {
    setDownloadFilter(downloadsOnly);
    setPage(0);
  }
  const refreshButton = <button type="button" disabled={busy} onClick={refresh}><RefreshIcon size={16} />Refresh</button>;

  if (mode === "queue") return <div className="workspace-section queue-page">
    <dl className="stat-tiles" aria-label="Queue summary">{STATE_TILES.map(tile => <div key={tile.state} data-state={tile.state}>
      <dt>{tile.label}</dt><dd>{baseJobs ? baseJobs.filter(job => job.state === tile.state).length : "-"}</dd></div>)}</dl>
    <section className="panel"><div className="panel-heading"><h2>Jobs</h2>
      <div className="segmented-control" role="group" aria-label="Job filter">
        <button type="button" aria-pressed={!downloadFilter} onClick={() => selectInventory(false)}>All jobs</button>
        <button type="button" aria-pressed={downloadFilter} onClick={() => selectInventory(true)}>Download jobs</button></div>
      {refreshButton}</div>
      <div className="queue-filters"><div className="segmented-control" role="group" aria-label="Job state filter">
        <button type="button" aria-pressed={stateFilter === "all"} onClick={() => selectState("all")}>All{baseJobs ? ` (${baseJobs.length})` : ""}</button>
        {JOB_FILTER_STATES.map(tile => <button type="button" key={tile.state} aria-pressed={stateFilter === tile.state}
          onClick={() => selectState(tile.state)}>{tile.label}{baseJobs ? ` (${baseJobs.filter(job => job.state === tile.state).length})` : ""}</button>)}
      </div>
      <div className="segmented-control" role="group" aria-label="Job sort order">
        <button type="button" aria-pressed={newestFirst} onClick={() => { setNewestFirst(true); setPage(0); }}>Newest first</button>
        <button type="button" aria-pressed={!newestFirst} onClick={() => { setNewestFirst(false); setPage(0); }}>Oldest first</button>
      </div></div>
      {jobsError && <p role="alert">Job inventory: {jobsError}{jobsStale && " Showing the last successful job reading."}</p>}
      {downloadFilter && downloadsError && <p role="alert">Download jobs: {downloadsError}{downloadsStale && " Showing the last successful download reading."}</p>}
      {!baseJobs && !(downloadFilter ? downloadsError : jobsError) && <p role="status">Loading jobs.</p>}
      {baseJobs && shown.length === 0 && (baseJobs.length > 0 || (downloadFilter && Boolean(jobs?.length))
        ? <div className="empty-note"><p>No jobs match the selected filters.</p>
          <button type="button" onClick={() => { selectState("all"); selectInventory(false); }}>Clear filters</button></div>
        : <p className="empty-note">No jobs in this queue.</p>)}
      {shown.length > 0 && <div className="job-columns" aria-hidden="true"><span /><span>Job</span><span>Status</span><span>Progress</span><span>Actions</span></div>}
      <ul className="job-list">{visibleJobs.map(job => <JobRow key={job.job_id} client={client} job={job} focus={job.job_id === focusJob}
        reconcile={inventory.reconcileJob} refresh={refresh} status={onStatus} />)}</ul>
      {shown.length > PAGE_SIZE && <nav className="pager" aria-label="Queue pages">
        <button type="button" disabled={currentPage === 0} onClick={() => setPage(currentPage - 1)}>Previous page</button>
        <span role="status">Page {currentPage + 1} of {pageCount}</span>
        <button type="button" disabled={currentPage + 1 >= pageCount} onClick={() => setPage(currentPage + 1)}>Next page</button>
      </nav>}
    </section></div>;
  return <SectionTabs label="Downloads" value={tab} tabs={["Local copies", "NZB", "Cache", "Presets", "History"] as const} change={setTab}>
    {tab === "Local copies" && <section className="panel"><div className="panel-heading"><h2>Local copies</h2>{refreshButton}</div>
      {!downloads && !downloadsError && <p role="status">Loading local copies.</p>}
      {downloadsError && <p role="alert">{downloadsError} {downloadsStale ? "Showing the last successful local copy reading." : "Local copy inventory unavailable."}</p>}
      {downloads?.local_copies.length === 0 && <p className="empty-note">No managed local copies.</p>}
      {Boolean(downloads?.partials?.length) && <section aria-label="Interrupted downloads"><h3>Interrupted downloads</h3>
        <ul className="copy-list">{downloads!.partials!.map((part, i) => {
          const running = [...(jobs ?? []), ...downloads!.jobs].some(job => activeJob(job) && job.kind === "file_download" && downloadTarget(job).fileId === part.file_id);
          return <li key={`${part.file_id}:${i}`} className="copy-row">
            <span className="job-kind-icon" aria-hidden="true"><DownloadIcon /></span>
            <div className="job-identity"><strong>{part.dest_rel_path}</strong>
              <small>File #{part.file_id} · Updated {formatUtc(part.updated_at_utc)}</small></div>
            <span className="state-pill" data-state={running ? "running" : "paused"}>{running ? "In progress" : "Interrupted"}</span>
            <span className="copy-size">{formatBytes(part.bytes_done)} of {part.byte_size === null ? "unknown" : formatBytes(part.byte_size)}</span>
            {!running && <div className="job-actions">
              <button type="button" aria-label={`Resume download ${part.dest_rel_path}`} onClick={() => {
                client.enqueueDownload(part.file_id, part.dest_rel_path)
                  .then(receipt => { onStatus(downloadStatus(receipt, `Queued ${part.dest_rel_path}.`)); refresh(); }, err => onStatus(errorText(err, "Could not resume the download.")));
              }}><PlayIcon size={16} />Resume</button>
              <ConfirmButton ariaLabel={`Discard partial download ${part.dest_rel_path}`} label="Discard" confirmLabel="Discard Parts" target={part.file_id}
                description={`Delete the ${formatBytes(part.bytes_done)} already downloaded for ${part.dest_rel_path}?`}
                onConfirm={async () => { await client.discardPartialDownload(part.file_id); onStatus("Partial download discarded."); refresh(); }} />
            </div>}
          </li>;
        })}</ul></section>}
      <ul className="copy-list">{downloads?.local_copies.map(copy => <li key={copy.local_copy_id} className="copy-row">
        <span className="job-kind-icon" aria-hidden="true"><FolderIcon /></span>
        <div className="job-identity"><strong>{copy.managed_rel_path}</strong><small>Copy #{copy.local_copy_id} · File #{copy.file_id} · Verified {formatUtc(copy.verified_at_utc)}</small></div>
        <span className="state-pill" data-state={copy.state === "verified" ? "succeeded" : copy.state}>{copy.state}</span>
        <span className="copy-size">{formatBytes(copy.byte_size)}</span>
        <div className="job-actions"><ConfirmButton ariaLabel={`Delete local copy ${copy.managed_rel_path}`} label="Delete Local Copy" target={copy.local_copy_id}
          description={`Delete copy #${copy.local_copy_id} at ${copy.managed_rel_path} (${formatBytes(copy.byte_size)})?`}
          onConfirm={async () => { const r = await client.deleteLocalCopy(copy.local_copy_id); onStatus(r.deleted ? "Local copy deleted." : "Local copy was not deleted."); refresh(); }} />
          <ConfirmButton ariaLabel={`Purge metadata for ${copy.managed_rel_path}`} label="Purge Metadata" target={copy.file_id} description={`Purge catalog metadata for file #${copy.file_id} (${copy.managed_rel_path})?`}
            onConfirm={async () => { await client.purgeFileMetadata(copy.file_id); onStatus(`Purged metadata for ${copy.managed_rel_path}.`); refresh(); onCatalogChanged(); }} /></div>
        <details className="job-details"><summary>BLAKE3 digest</summary><code>{copy.blake3_hex}</code></details>
      </li>)}</ul></section>}
    {tab === "NZB" && <NzbArchivesView client={client} intake={nzbIntake} selectedFileIds={selectedFileIds} onTransfersChanged={refresh} onBrowseGroup={onBrowseGroup} />}
    {tab === "Cache" && <Cache client={client} refresh={refresh} />}
    {tab === "Presets" && <PresetsPanel client={client} />}
    {tab === "History" && <HistoryPanel client={client} />}
  </SectionTabs>;
}
