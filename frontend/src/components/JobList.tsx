import { useEffect, useRef, useState, type ReactNode } from "react";
import type { ApiClient } from "../api";
import type { DecimalId, DurableJobDto, NzbDocument } from "../contracts";
import { ConfirmButton } from "./ConfirmButton";
import { openMenu, type MenuAction } from "./contextMenu";
import { crawlScope, foundText, isRecrawl } from "./crawlProgress";
import { copyText } from "./editMenu";
import { relativeAge, useOperation } from "./FileDetails";
import { formatBytes, formatUtc } from "./format";
import { AlertIcon, ChevronDownIcon, ChevronUpIcon, DownloadIcon, GroupsIcon, LayersIcon, PauseIcon, PlayIcon, PreviewIcon, QueueIcon, RefreshIcon } from "./Icons";
import { useItemMenus } from "./itemMenus";
import { readNzbFile, SupplementalNzb } from "./NzbExchange";
import { PillSelect } from "./PillSelect";
import { PRIORITIES } from "./PresetDownloads";
import { RepairPanel } from "./RepairPanel";
import { rowEntries } from "./rowEntries";
import { SavedFileActions } from "./SavedFiles";
import { activeJob } from "./useTransfers";
import { Skeleton } from "./Skeleton";

export type LocalCopy = Awaited<ReturnType<ApiClient["listDownloads"]>>["local_copies"][number];

const KIND_LABELS: Record<string, string> = {
  header_crawl: "Crawl", file_retrieve: "File retrieval",
  file_download: "Download", grouping_refresh: "Set rebuild",
};
/** What the Queue lists: downloads. Crawls and set rebuilds belong to the newsgroups. */
export const isDownloadJob = (job: DurableJobDto) => job.kind === "file_download" || job.kind === "file_retrieve";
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
export function downloadTarget(job: DurableJobDto): { fileId: DecimalId | null; path: string | null; repair: boolean } {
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
  if (job.kind === "header_crawl" && job.failure_class === "source_absent") return "This provider does not have the newsgroup, or none of the posts asked for.";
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
export function useOpenFile(client: ApiClient) {
  const { openFile } = useItemMenus();
  return (id: DecimalId | null | undefined): MenuAction | null => openFile && id ? { label: "Open in the viewer", icon: PreviewIcon,
    run: async () => openFile("viewer", await client.getFile(id)) } : null;
}

interface RowProps {
  client: ApiClient;
  refresh: () => void;
  status: (text: string) => void;
  reconcile: (job: DurableJobDto) => void;
  /** The provider that a crawl reads from. */
  providerOf?: (job: DurableJobDto) => string | undefined;
  /** The list belongs to one newsgroup, so its name says nothing here. */
  ofOneGroup?: boolean;
}

function JobRow({ job, copy, client, refresh, status, reconcile, focus, providerOf, ofOneGroup }: RowProps & {
  job: DurableJobDto; copy?: LocalCopy; focus: boolean;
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
  const reads = crawlScope(job);
  const provider = job.kind === "header_crawl" ? providerOf?.(job) : undefined;
  const title = ofOneGroup && reads || jobTitle(job);
  const kind = target?.repair ? "PAR2 repair" : jobLabel(job);
  const about = [title !== kind && !reads && kind, reads !== title && reads, provider].filter(Boolean).join(" · ");
  const finished = job.state === "succeeded" || job.state === "cancelled";
  const found = foundText([job], finished);
  return <li ref={row} tabIndex={-1} className="job-row" data-state={job.state} data-focused={focus || undefined} onContextMenu={e => openMenu(e, () => [
    openFile(target?.fileId), "separator", ...rowEntries(e.currentTarget),
    hasFailure && { label: "Copy the error message", run: () => copyText(job.last_error ?? jobFailureText(job)) }], title)}>
    <span className="job-kind-icon" aria-hidden="true"><Icon size={18} /></span>
    <div className="job-identity"><strong title={title}>{title}</strong>
      <small title={formatUtc(job.updated_at_utc)}>{about && about + " · "}{relativeAge(job.updated_at_utc)}{job.attempts > 1 && ` · Attempt ${job.attempts} of ${job.max_attempts}`}</small></div>
    <span className="state-pill" data-state={job.state}>{jobStateLabel(job.state)}</span>
    <div className="job-progress">{!finished && (measured ? <><progress value={job.progress_done} max={total!}
      aria-label={`Progress for job ${id}`} /><span>{Math.round(job.progress_done / total! * 100)}% · {amount(job.progress_done)} of {amount(total!)}{job.kind === "header_crawl" && " headers"}</span></>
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
      {(activeJob(job) || job.state === "paused") && <ConfirmButton variant="quiet" ariaLabel={`Cancel job ${id}`} label="Cancel" confirmLabel="Cancel job" busyLabel="Cancelling…" target={id}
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
        {provider && <div className="stat-row"><dt>Provider</dt><dd>{provider}</dd></div>}
        {reads && <div className="stat-row"><dt>Reads</dt><dd>{reads}</dd></div>}
        {reads && job.progress_done > 0 && <div className="stat-row"><dt>Headers read</dt><dd>{job.progress_done.toLocaleString()}{total ? ` of ${total.toLocaleString()}` : ""}</dd></div>}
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
export function RowToggle({ label, title = "Details", open, onToggle }: { label: string; title?: string; open: boolean; onToggle: () => void }) {
  return <button type="button" className="icon-button row-toggle" title={title} aria-label={label} aria-expanded={open} onClick={onToggle}>
    {open ? <ChevronUpIcon size={18} /> : <ChevronDownIcon size={18} />}</button>;
}

const JOB_FILTER_STATES = [
  { state: "running", label: "Running" }, { state: "queued", label: "Queued" }, { state: "paused", label: "Paused" },
  { state: "failed", label: "Failed" }, { state: "succeeded", label: "Completed" }, { state: "cancelled", label: "Cancelled" },
] as const;
const PAGE_SIZE = 50;

const open = (job: DurableJobDto) => activeJob(job) || job.state === "paused";

/** What still runs or waits comes first. It keeps its place although each step of its progress updates it, so that no row moves away under the pointer. */
function inOrder(jobs: readonly DurableJobDto[], newestFirst: boolean) {
  const way = newestFirst ? -1 : 1;
  // IDs are decimal strings and may exceed Number.MAX_SAFE_INTEGER.
  const byId = (a: DurableJobDto, b: DurableJobDto) => a.job_id.length - b.job_id.length || (a.job_id < b.job_id ? -1 : a.job_id > b.job_id ? 1 : 0);
  return [...jobs].sort((a, b) => Number(open(b)) - Number(open(a)) || way * ((open(a) ? 0 : a.updated_at_utc - b.updated_at_utc) || byId(a, b)));
}

/** Jobs with their progress, errors and controls, to filter by state and to page through. */
export function JobList({ label, jobs, error, stale, busy, focusJob = null, copyOf, empty, ...row }: RowProps & {
  label: string; jobs: readonly DurableJobDto[] | null; error: string; stale: boolean; busy: boolean; focusJob?: DecimalId | null;
  /** The file that a finished download left on the disk. */
  copyOf?: (job: DurableJobDto) => LocalCopy | undefined;
  /** What to say while there is no job at all. */
  empty: ReactNode;
}) {
  const [stateFilter, setStateFilter] = useState<"all" | DurableJobDto["state"]>("all");
  const [newestFirst, setNewestFirst] = useState(true);
  const [page, setPage] = useState(0);
  const shown = inOrder((jobs ?? []).filter(job => stateFilter === "all" || job.state === stateFilter), newestFirst);
  const pageCount = Math.max(1, Math.ceil(shown.length / PAGE_SIZE));
  const currentPage = Math.min(page, pageCount - 1);
  const visibleJobs = shown.slice(currentPage * PAGE_SIZE, (currentPage + 1) * PAGE_SIZE);
  const focusedIndex = shown.findIndex(job => job.job_id === focusJob);
  const openedFocus = useRef<DecimalId | null>(null);
  useEffect(() => {
    if (!focusJob) {
      openedFocus.current = null;
    } else if (openedFocus.current !== focusJob && focusedIndex >= 0) {
      openedFocus.current = focusJob;
      setPage(Math.floor(focusedIndex / PAGE_SIZE));
    }
  }, [focusJob, focusedIndex]);
  function selectState(state: typeof stateFilter) {
    setStateFilter(state);
    setPage(0);
  }
  return <section className="panel" aria-label={label}>
    <div className="queue-filters"><div className="segmented-control" role="group" aria-label="Job state filter">
      {([{ state: "all", label: "All" }, ...JOB_FILTER_STATES] as const).map(({ state, label }) => {
        const total = state === "all" ? jobs?.length : jobs?.filter(job => job.state === state).length;
        return <button type="button" key={state} data-state={state} aria-pressed={stateFilter === state} onClick={() => selectState(state)}>
          {label}{total !== undefined && <span className="tab-count" data-zero={!total || undefined}>{total}</span>}</button>;
      })}</div>
    <div className="toolbar-end">
      <PillSelect label="Job sort order" text="Sort" value={newestFirst ? "newest" : "oldest"}
        onChange={value => { setNewestFirst(value === "newest"); setPage(0); }}><option value="newest">Newest first</option><option value="oldest">Oldest first</option></PillSelect>
      <button type="button" className="icon-button" title="Refresh" aria-label="Refresh" disabled={busy} onClick={row.refresh}><RefreshIcon size={16} /></button></div></div>
    {error && <p role="alert">{error}{stale && " The list below is the last one that loaded."}</p>}
    {!jobs && !error && <Skeleton label="Loading…" />}
    {jobs && shown.length === 0 && (jobs.length > 0
      ? <div className="empty-note"><p>None of them is in this state.</p>
        <button type="button" onClick={() => selectState("all")}>Show all</button></div>
      : <p className="empty-note">{empty}</p>)}
    <ul className="job-list">{visibleJobs.map(job => <JobRow key={job.job_id} {...row} job={job} copy={copyOf?.(job)} focus={job.job_id === focusJob} />)}</ul>
    {shown.length > PAGE_SIZE && <nav className="pager" aria-label={`${label} pages`}>
      <button type="button" disabled={currentPage === 0} onClick={() => setPage(currentPage - 1)}>Previous page</button>
      <span role="status">Page {currentPage + 1} of {pageCount}</span>
      <button type="button" disabled={currentPage + 1 >= pageCount} onClick={() => setPage(currentPage + 1)}>Next page</button>
    </nav>}
  </section>;
}

/** The newest jobs of one newsgroup, in short. */
export function RecentJobs({ jobs, most, focusJob = null, ...row }: RowProps & { jobs: readonly DurableJobDto[]; most: number; focusJob?: DecimalId | null }) {
  return <ul className="job-list">{inOrder(jobs, true).slice(0, most).map(job => <JobRow key={job.job_id} {...row} job={job} focus={job.job_id === focusJob} />)}</ul>;
}
