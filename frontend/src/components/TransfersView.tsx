import { useEffect, useRef, useState } from "react";
import { errorText, type ApiClient } from "../api";
import type { DecimalId, DurableJobDto, NzbDocument } from "../contracts";
import { PillSelect } from "./PillSelect";
import { readNzbFile, SupplementalNzb } from "./NzbExchange";
import type { BrowseGroup, NzbIntake } from "./NzbIntake";
import { RepairPanel } from "./RepairPanel";
import { NzbArchivesView } from "./WorkflowViews";
import { DownloadsFolder, NOT_OPENED, SavedFileActions, useDownloadLocation } from "./SavedFiles";
import { SectionTabs, ReadStatus, useResource } from "./WorkspacePanels";
import { downloadStatus, relativeAge, useOperation } from "./FileDetails";
import { ConfirmButton } from "./ConfirmButton";
import { openMenu, type MenuAction } from "./contextMenu";
import { copyText } from "./editMenu";
import { useItemMenus } from "./itemMenus";
import { rowEntries } from "./rowEntries";
import { foundText, isRecrawl } from "./crawlProgress";
import { formatBytes, formatUtc } from "./format";
import { activeJob, type TransfersInventory, type TransferTab } from "./useTransfers";
import { HistoryPanel } from "./FileEvidence";
import { PresetsPanel, PRIORITIES } from "./PresetDownloads";
import { AlertIcon, ChevronDownIcon, ChevronUpIcon, DownloadIcon, FolderIcon, GroupsIcon, LayersIcon, PauseIcon, PlayIcon, PreviewIcon, QueueIcon, RefreshIcon } from "./Icons";

const KIND_LABELS: Record<string, string> = {
  header_crawl: "Crawl", file_retrieve: "File retrieval",
  file_download: "Download", grouping_refresh: "Set rebuild",
};
const KIND_ICONS = { header_crawl: GroupsIcon, file_retrieve: DownloadIcon, file_download: DownloadIcon, grouping_refresh: LayersIcon };
export function jobLabel(job: DurableJobDto) { return isRecrawl(job) ? "Recrawl" : KIND_LABELS[job.kind] ?? job.kind.replaceAll("_", " "); }

/** What a job works on: the file, the newsgroup, or else the kind of job. */
export function jobTitle(job: DurableJobDto): string {
  try {
    const payload = JSON.parse(job.payload_json) as { dest_rel_path?: unknown; group_name?: unknown };
    const title = payload.dest_rel_path ?? payload.group_name;
    if (typeof title === "string" && title) return title;
  } catch { /* The label is enough. */ }
  return jobLabel(job);
}
export const jobStateLabel = (state: string) => state === "succeeded" ? "Completed" : state.charAt(0).toUpperCase() + state.slice(1);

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

/** Opens the file of a job or a downloaded copy, for its menu. */
function useOpenFile(client: ApiClient) {
  const { openFile } = useItemMenus();
  return (id: DecimalId | null | undefined): MenuAction | null => openFile && id ? { label: "Open in the viewer", icon: PreviewIcon,
    run: async () => openFile("viewer", await client.getFile(id)) } : null;
}

function JobRow({ job, copy, client, refresh, status, reconcile, focus }: {
  job: DurableJobDto; copy?: LocalCopy; client: ApiClient; refresh: () => void; status: (s: string) => void;
  reconcile: (job: DurableJobDto) => void; focus: boolean;
}) {
  const row = useRef<HTMLLIElement>(null);
  const openFile = useOpenFile(client);
  useEffect(() => { if (focus) row.current?.focus(); }, [focus]);
  const [nzb, setNzb] = useState<NzbDocument>("");
  const [open, setOpen] = useState(false);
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
        status(`${jobTitle(res.job)}: ${jobStateLabel(res.job.state).toLowerCase()}${res.changed ? "" : " (unchanged)"}`);
      } finally { refresh(); }
    });
  }
  const title = jobTitle(job);
  const kind = target?.repair ? "PAR2 repair" : jobLabel(job);
  const finished = job.state === "succeeded" || job.state === "cancelled";
  const found = foundText([job], finished);
  return <li ref={row} tabIndex={-1} className="job-row" data-state={job.state} data-focused={focus || undefined} onContextMenu={e => openMenu(e, () => [
    openFile(target?.fileId), "separator", ...rowEntries(e.currentTarget),
    hasFailure && { label: "Copy the error message", run: () => copyText(job.last_error ?? jobFailureText(job)) }], title)}>
    <span className="job-kind-icon" aria-hidden="true"><Icon size={18} /></span>
    <div className="job-identity"><strong title={title}>{title}</strong>
      <small title={formatUtc(job.updated_at_utc)}>{title !== kind && kind + " · "}{relativeAge(job.updated_at_utc)}{job.attempts > 1 && ` · Attempt ${job.attempts} of ${job.max_attempts}`}</small></div>
    <span className="state-pill" data-state={job.state}>{jobStateLabel(job.state)}</span>
    <div className="job-progress">{!finished && (measured ? <><progress value={job.progress_done} max={total!}
      aria-label={`Progress for job ${id}`} /><span>{Math.round(job.progress_done / total! * 100)}% · {amount(job.progress_done)} of {amount(total!)}</span></>
      : job.state === "running" && <span className="muted">Starting…</span>)}{found && <span>{found}</span>}</div>
    <div className="job-actions">
      {copy && <SavedFileActions client={client} copy={copy} name={title} />}
      {job.kind === "file_download" && job.state === "queued" && typeof client.setJobPriority === "function" &&
        <select aria-label={`Priority of job ${id}`} title="Priority" disabled={op.busy} value={job.priority ?? 0} onChange={e => {
          const priority = Number(e.target.value);
          void op.run(async () => {
            try { reconcile((await client.setJobPriority(id, priority)).job); status(`Changed the priority of ${title}.`); }
            finally { refresh(); }
          });
        }}>{PRIORITIES.map(([value, label]) => <option key={value} value={value}>{label} priority</option>)}</select>}
      {activeJob(job) && <button type="button" aria-label={`Pause job ${id}`} disabled={op.busy} onClick={() => transition("pauseJob")}><PauseIcon size={16} />Pause</button>}
      {job.state === "paused" && <button type="button" aria-label={`Resume job ${id}`} disabled={op.busy} onClick={() => transition("resumeJob")}><PlayIcon size={16} />Resume</button>}
      {(activeJob(job) || job.state === "paused") && <ConfirmButton variant="quiet" ariaLabel={`Cancel job ${id}`} label="Cancel" confirmLabel="Cancel job" target={id + job.state}
        description={`Cancel ${title}? A cancelled job can’t resume.`}
        disabled={op.busy} onConfirm={() => transition("cancelJob")} />}
      {canRetry && <button type="button" aria-label={`Retry job ${id}`} disabled={op.busy}
        onClick={() => transition("retryJob")}><RefreshIcon size={16} />Retry</button>}
      <RowToggle title="Job details" label={`Job details for ${title}`} open={open} onToggle={() => setOpen(!open)} />
    </div>
    {hasFailure && <p className="job-error" role="note"><AlertIcon size={16} /> {jobFailureText(job)}</p>}
    {open && <div className="job-details">
      <dl className="stat-grid">
        <div className="stat-row"><dt>Job</dt><dd>{kind} #{id}</dd></div>
        <div className="stat-row"><dt>Created</dt><dd>{formatUtc(job.created_at_utc)}</dd></div>
        <div className="stat-row"><dt>Updated</dt><dd>{formatUtc(job.updated_at_utc)}</dd></div>
        <div className="stat-row"><dt>Attempts</dt><dd>{job.attempts} of {job.max_attempts}</dd></div>
        {hasFailure && job.failure_class && <div className="stat-row"><dt>Failure class</dt><dd><code>{job.failure_class}</code></dd></div>}
        {hasFailure && job.last_error && job.last_error !== jobFailureText(job) && <div className="stat-row"><dt>Technical message</dt><dd><code>{job.last_error}</code></dd></div>}
      </dl>
      {job.kind === "file_download" && job.state !== "succeeded" && <>
        {target?.fileId && !target.repair && (job.state === "failed" || job.state === "cancelled") &&
          <RepairPanel client={client} fileId={target.fileId} onQueued={jobs => {
            status(jobs[0] ? "Queued the repair." : "Repair finished."); refresh();
          }} />}
        <section className="job-supplement" aria-label="Add missing parts"><h3>Add missing parts from another NZB</h3>
        <p className="muted">Another NZB of the same post can hold articles that this download is missing.</p>
        <label className="field">NZB file<input type="file" accept=".nzb" aria-label={`Supplemental NZB file for job ${id}`} disabled={op.busy} onChange={e => {
          const file = e.target.files?.[0];
          if (file) void op.run(async () => setNzb(await readNzbFile(file)));
        }} /></label>
        <SupplementalNzb client={client} jobId={id} nzb={nzb} disabled={op.busy}
          onAttached={text => { status(text); setNzb(""); refresh(); }} /></section>
      </>}
    </div>}{op.error && <p role="alert">{op.error}</p>}</li>;
}

/** Opens the details below a row. */
function RowToggle({ label, title = "Details", open, onToggle }: { label: string; title?: string; open: boolean; onToggle: () => void }) {
  return <button type="button" className="icon-button row-toggle" title={title} aria-label={label} aria-expanded={open} onClick={onToggle}>
    {open ? <ChevronUpIcon size={18} /> : <ChevronDownIcon size={18} />}</button>;
}

type LocalCopy = Awaited<ReturnType<ApiClient["listDownloads"]>>["local_copies"][number];

function CopyRow({ copy, client, refresh, onStatus, onCatalogChanged }: {
  copy: LocalCopy; client: ApiClient; refresh: () => void; onStatus: (text: string) => void; onCatalogChanged: () => void;
}) {
  const [open, setOpen] = useState(false);
  const path = copy.managed_rel_path;
  const openFile = useOpenFile(client);
  const location = useDownloadLocation();
  const onDisk = copy.state === "finalized" || copy.state === "verified";
  return <li className="copy-row" onContextMenu={e => openMenu(e, () => [openFile(copy.file_id), "separator", ...rowEntries(e.currentTarget)], path)}>
    <span className="job-kind-icon" aria-hidden="true"><FolderIcon size={18} /></span>
    <div className="job-identity"><strong title={path}>{path}</strong><small title={formatUtc(copy.verified_at_utc)}>Checked {relativeAge(copy.verified_at_utc)}</small></div>
    {onDisk ? <span /> : <span className="state-pill" data-state={copy.state}>{jobStateLabel(copy.state)}</span>}
    <span className="copy-size">{formatBytes(copy.byte_size)}</span>
    <div className="job-actions">{onDisk && <SavedFileActions client={client} copy={copy} name={path} />}<ConfirmButton variant="quiet" ariaLabel={`Delete local copy ${path}`} label="Delete" confirmLabel="Delete file" target={copy.local_copy_id}
      description={`Delete ${path} (${formatBytes(copy.byte_size)}) from disk? You can download it again.`}
      onConfirm={async () => { const r = await client.deleteLocalCopy(copy.local_copy_id); onStatus(r.deleted ? `Deleted ${path}.` : `${path} was not deleted.`); refresh(); }} />
      <RowToggle label={`Details of ${path}`} open={open} onToggle={() => setOpen(!open)} /></div>
    {open && <div className="job-details">{location?.opens_files && !copy.openable && <p className="muted">{NOT_OPENED}</p>}<dl className="stat-grid">
        <div className="stat-row"><dt>Checked</dt><dd>{formatUtc(copy.verified_at_utc)}</dd></div>
        <div className="stat-row"><dt>Checksum (BLAKE3)</dt><dd><code>{copy.blake3_hex}</code></dd></div>
        <div className="stat-row"><dt>Copy and file number</dt><dd>{copy.local_copy_id}, {copy.file_id}</dd></div>
      </dl>
      <div className="form-actions"><ConfirmButton ariaLabel={`Remove ${path} from the catalog`} label="Remove from catalog" confirmLabel="Remove" target={copy.file_id} description={`Remove ${path} from the catalog? The file on disk stays.`}
        onConfirm={async () => { await client.purgeFileMetadata(copy.file_id); onStatus(`Removed ${path} from the catalog.`); refresh(); onCatalogChanged(); }} /></div></div>}
  </li>;
}

const CACHES = [["payload", "Files in memory"], ["thumbnail", "Thumbnails in memory"], ["thumbnail_disk", "Thumbnails on disk"]] as const;

function Cache({ client, refresh }: { client: ApiClient; refresh: () => void }) {
  const stats = useResource(() => client.getCacheStats());
  return <section className="panel"><div className="panel-heading"><h2>Cache</h2>
    <button type="button" className="icon-button" title="Refresh" aria-label="Refresh cache statistics" disabled={stats.pending} onClick={stats.refresh}><RefreshIcon size={16} /></button></div>
    <p className="panel-lead">Recently loaded files and thumbnails, kept so that they open faster. Thumbnails on disk stay after a restart.</p>
    <ReadStatus {...stats} loading={!stats.data && !stats.error} retry={stats.refresh} />
    {stats.data && <div className="table-scroll"><table className="data-table" aria-label="Cache statistics"><thead><tr>
      {["Category", "Entries", "Used", "Limit"].map(label => <th key={label} scope="col">{label}</th>)}
    </tr></thead>
      <tbody>{CACHES.map(([key, label]) => <tr key={key}><th scope="row">{label}</th>
        <td>{stats.data![`${key}_entries`]?.toLocaleString()}</td><td>{formatBytes(stats.data![`${key}_bytes`])}</td><td>{formatBytes(stats.data![`${key}_budget_bytes`])}</td></tr>)}</tbody></table></div>}
    <div className="form-actions panel-footer"><ConfirmButton label="Empty cache" target="payload and thumbnail cache" description="Empty the cache? Files and thumbnails are loaded again when you open them."
      onConfirm={async () => { const res = await client.purgeCache(); stats.setData(res.stats); refresh(); }} /></div></section>;
}

const JOB_FILTER_STATES = [
  { state: "running", label: "Running" }, { state: "queued", label: "Queued" }, { state: "paused", label: "Paused" },
  { state: "failed", label: "Failed" }, { state: "succeeded", label: "Completed" }, { state: "cancelled", label: "Cancelled" },
] as const;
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

  /** The file that a finished download left on the disk. */
  function savedBy(job: DurableJobDto) {
    if (job.kind !== "file_download" || job.state !== "succeeded") return undefined;
    const { fileId, path } = downloadTarget(job);
    return downloads?.local_copies.find(copy => copy.file_id === fileId && copy.state === "finalized" && copy.managed_rel_path === `downloads/${path}`);
  }
  function selectState(state: typeof stateFilter) {
    setStateFilter(state);
    setPage(0);
  }
  function selectInventory(downloadsOnly: boolean) {
    setDownloadFilter(downloadsOnly);
    setPage(0);
  }
  const refreshButton = <button type="button" className="icon-button" title="Refresh" aria-label="Refresh" disabled={busy} onClick={refresh}><RefreshIcon size={16} /></button>;

  if (mode === "queue") return <div className="workspace-section queue-page">
    <section className="panel" aria-label="Jobs">
      <div className="queue-filters"><div className="segmented-control" role="group" aria-label="Job state filter">
        {([{ state: "all", label: "All" }, ...JOB_FILTER_STATES] as const).map(({ state, label }) => {
          const total = state === "all" ? baseJobs?.length : baseJobs?.filter(job => job.state === state).length;
          return <button type="button" key={state} data-state={state} aria-pressed={stateFilter === state} onClick={() => selectState(state)}>
            {label}{total !== undefined && <span className="tab-count" data-zero={!total || undefined}>{total}</span>}</button>;
        })}</div>
      <div className="toolbar-end">
        <PillSelect label="Job filter" text="Show" value={downloadFilter ? "downloads" : "all"}
          onChange={value => selectInventory(value === "downloads")}><option value="all">All jobs</option><option value="downloads">Downloads only</option></PillSelect>
        <PillSelect label="Job sort order" text="Sort" value={newestFirst ? "newest" : "oldest"}
          onChange={value => { setNewestFirst(value === "newest"); setPage(0); }}><option value="newest">Newest first</option><option value="oldest">Oldest first</option></PillSelect>
        {refreshButton}</div></div>
      {jobsError && <p role="alert">{jobsError}{jobsStale && " The list below is the last one that loaded."}</p>}
      {downloadFilter && downloadsError && <p role="alert">{downloadsError}{downloadsStale && " The list below is the last one that loaded."}</p>}
      {!baseJobs && !(downloadFilter ? downloadsError : jobsError) && <p role="status">Loading jobs…</p>}
      {baseJobs && shown.length === 0 && (baseJobs.length > 0 || (downloadFilter && Boolean(jobs?.length))
        ? <div className="empty-note"><p>No jobs match these filters.</p>
          <button type="button" onClick={() => { selectState("all"); selectInventory(false); }}>Clear filters</button></div>
        : <p className="empty-note">Nothing here yet. Crawls and downloads show up in this list.</p>)}
      <ul className="job-list">{visibleJobs.map(job => <JobRow key={job.job_id} client={client} job={job} copy={savedBy(job)} focus={job.job_id === focusJob}
        reconcile={inventory.reconcileJob} refresh={refresh} status={onStatus} />)}</ul>
      {shown.length > PAGE_SIZE && <nav className="pager" aria-label="Queue pages">
        <button type="button" disabled={currentPage === 0} onClick={() => setPage(currentPage - 1)}>Previous page</button>
        <span role="status">Page {currentPage + 1} of {pageCount}</span>
        <button type="button" disabled={currentPage + 1 >= pageCount} onClick={() => setPage(currentPage + 1)}>Next page</button>
      </nav>}
    </section></div>;
  return <SectionTabs label="Downloads" value={tab} tabs={["Local copies", "NZB", "Cache", "Presets", "History"] as const} change={setTab}>
    {tab === "Local copies" && <section className="panel"><div className="panel-heading"><h2>Local copies</h2>{refreshButton}</div>
      <DownloadsFolder client={client} />
      {!downloads && !downloadsError && <p role="status">Loading local copies…</p>}
      {downloadsError && <p role="alert">{downloadsError} {downloadsStale ? "The list below is the last one that loaded." : ""}</p>}
      {downloads?.local_copies.length === 0 && <p className="empty-note">Nothing downloaded yet. Files you download are listed here.</p>}
      {Boolean(downloads?.partials?.length) && <section aria-label="Interrupted downloads"><h3>Interrupted downloads</h3>
        <ul className="copy-list">{downloads!.partials!.map((part, i) => {
          const running = [...(jobs ?? []), ...downloads!.jobs].some(job => activeJob(job) && job.kind === "file_download" && downloadTarget(job).fileId === part.file_id);
          return <li key={`${part.file_id}:${i}`} className="copy-row">
            <span className="job-kind-icon" aria-hidden="true"><DownloadIcon /></span>
            <div className="job-identity"><strong>{part.dest_rel_path}</strong>
              <small title={formatUtc(part.updated_at_utc)}>{relativeAge(part.updated_at_utc)}</small></div>
            <span className="state-pill" data-state={running ? "running" : "paused"}>{running ? "In progress" : "Interrupted"}</span>
            <span className="copy-size">{formatBytes(part.bytes_done)} of {part.byte_size === null ? "unknown" : formatBytes(part.byte_size)}</span>
            {!running && <div className="job-actions">
              <button type="button" aria-label={`Resume download ${part.dest_rel_path}`} onClick={() => {
                client.enqueueDownload(part.file_id, part.dest_rel_path)
                  .then(receipt => { onStatus(downloadStatus(receipt, `Queued ${part.dest_rel_path}.`)); refresh(); }, err => onStatus(errorText(err, "Could not resume the download.")));
              }}><PlayIcon size={16} />Resume</button>
              <ConfirmButton variant="quiet" ariaLabel={`Discard partial download ${part.dest_rel_path}`} label="Discard" confirmLabel="Discard" target={part.file_id}
                description={`Delete the ${formatBytes(part.bytes_done)} already downloaded for ${part.dest_rel_path}?`}
                onConfirm={async () => { await client.discardPartialDownload(part.file_id); onStatus("Partial download discarded."); refresh(); }} />
            </div>}
          </li>;
        })}</ul></section>}
      <ul className="copy-list">{downloads?.local_copies.map(copy => <CopyRow key={copy.local_copy_id} {...{ copy, client, refresh, onStatus, onCatalogChanged }} />)}</ul></section>}
    {tab === "NZB" && <NzbArchivesView client={client} jobs={downloads?.jobs ?? jobs ?? []} intake={nzbIntake} selectedFileIds={selectedFileIds} onTransfersChanged={refresh} onBrowseGroup={onBrowseGroup} />}
    {tab === "Cache" && <Cache client={client} refresh={refresh} />}
    {tab === "Presets" && <PresetsPanel client={client} />}
    {tab === "History" && <HistoryPanel client={client} />}
  </SectionTabs>;
}
