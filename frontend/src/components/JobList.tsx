import { useEffect, useRef, useState, type ReactNode } from "react";
import type { ApiClient } from "../api";
import type { DecimalId, DurableJobDto } from "../contracts";
import { ConfirmButton } from "./ConfirmButton";
import { openMenu, type MenuAction } from "./contextMenu";
import { crawlFinds, crawlScope, isRecrawl } from "./crawlProgress";
import { copyText } from "./editMenu";
import { relativeAge, useOperation } from "./FileDetails";
import { formatUtc, shortCount } from "./format";
import { tip, off } from "./tip";
import { AlertIcon, ChevronDownIcon, ChevronUpIcon, DownloadIcon, GroupsIcon, LayersIcon, PauseIcon, PlayIcon, PreviewIcon, QueueIcon, RefreshIcon } from "./Icons";
import { useItemMenus } from "./itemMenus";
import { PillSelect } from "./PillSelect";
import { rowEntries } from "./rowEntries";
import { activeJob } from "./useTransfers";
import { Skeleton } from "./Skeleton";
import { ProgressBar, progressOf } from "./ProgressBar";
import { GroupName } from "./GroupName";
import { FindCounts } from "./CrawlStatus";

export type LocalCopy = Awaited<ReturnType<ApiClient["listDownloads"]>>["local_copies"][number];

const KIND_LABELS: Record<string, string> = {
  header_crawl: "Crawl", file_retrieve: "File retrieval",
  file_download: "Download", grouping_refresh: "Set rebuild",
};
/** What the Queue lists (`DownloadQueue.tsx`): downloads. Crawls and set rebuilds belong to the newsgroups. */
export const isDownloadJob = (job: DurableJobDto) => job.kind === "file_download" || job.kind === "file_retrieve";
const KIND_ICONS = { header_crawl: GroupsIcon, file_retrieve: DownloadIcon, file_download: DownloadIcon, grouping_refresh: LayersIcon };
export function jobLabel(job: DurableJobDto) { return isRecrawl(job) ? "Recrawl" : KIND_LABELS[job.kind] ?? job.kind.replaceAll("_", " "); }

/** What a job works on: the file, the newsgroup, or else the kind of job. */
export function jobTitle(job: DurableJobDto): string {
  try {
    const payload = JSON.parse(job.payload_json) as { dest_rel_path?: unknown; group_name?: unknown; file_id?: unknown };
    const title = payload.dest_rel_path ?? payload.group_name;
    if (typeof title === "string" && title) return title;
    // Without a name, a number tells one from the others.
    if (isDownloadJob(job) && typeof payload.file_id === "string") return `${jobLabel(job)} of file ${payload.file_id}`;
  } catch { /* The label is enough. */ }
  return isDownloadJob(job) ? `${jobLabel(job)} #${job.job_id}` : jobLabel(job);
}
export const jobStateLabel = (state: string) => state === "succeeded" ? "Completed" : state.charAt(0).toUpperCase() + state.slice(1);

/** Only a state that is news or needs attention has a colored pill. Most jobs just ended well. */
export function JobState({ state }: { state: DurableJobDto["state"] }) {
  return state === "succeeded" ? <span className="job-state muted">{jobStateLabel(state)}</span>
    : <span className="state-pill" data-state={state}>{jobStateLabel(state)}</span>;
}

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
const TECHNICAL_ERROR = /^(internal persistence error|invalid query AST|invalid download (payload|destination)|authentication or authorization denied|unsafe filesystem path|external file conflict)/i;

/** What happened to a failed job, in words for the user. */
export function jobFailureText(job: DurableJobDto) {
  if (job.kind === "header_crawl" && job.failure_class === "source_absent") return "This provider does not have the newsgroup, or none of the posts asked for.";
  if (job.last_error && !TECHNICAL_ERROR.test(job.last_error)) return job.last_error;
  if (/^invalid download/i.test(job.last_error ?? "")) return "The record of this download can't be read. Add the file to the queue again.";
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

/** Why a crawl does not go on, in words. Empty for any that runs or has ended. */
export function waitText(job: DurableJobDto): string {
  if (job.kind !== "header_crawl") return "";
  if (job.state === "paused") return "No automatic crawl of this newsgroup starts until you resume or cancel it";
  if (job.state !== "queued" || !job.waits) return "";
  switch (job.waits.for) {
    case "provider": return "Waiting for the provider to answer, then goes on by itself";
    case "crawl": return `Waiting for crawl #${job.waits.job_id} of the same newsgroup`;
    case "turn": return "Waiting for its turn";
    case "paused": return "Waiting, because all work is paused";
    case "offline": return "Waiting, because offline mode is on";
    case "quiet_hours": return "Waiting for the end of the quiet hours";
  }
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

function JobRow({ job, client, refresh, status, reconcile, focus, providerOf, ofOneGroup }: RowProps & {
  job: DurableJobDto; focus: boolean;
}) {
  const row = useRef<HTMLLIElement>(null);
  useEffect(() => { if (focus) row.current?.focus(); }, [focus]);
  const [open, setOpen] = useState(false);
  const op = useOperation();
  const id = job.job_id;
  const total = job.progress_total;
  const measured = total !== null && Number.isFinite(total) && total > 0 && Number.isFinite(job.progress_done) && job.progress_done >= 0 && job.progress_done <= total;
  const Icon = KIND_ICONS[job.kind] ?? QueueIcon;
  const canRetry = (job.state === "failed" || job.state === "cancelled") && typeof client.retryJob === "function";
  const again = job.state === "failed" ? "Retry" : "Run again";
  const hasFailure = Boolean(job.failure_class || job.last_error);
  function transition(action: "pauseJob" | "resumeJob" | "cancelJob" | "retryJob") {
    return op.run(async () => {
      try {
        const res = await client[action](id);
        reconcile(res.job);
        status(`${jobTitle(res.job)}: ${jobStateLabel(res.job.state).toLowerCase()}${res.changed ? "" : " (unchanged)"}`);
      } finally { refresh(); }
    }, { pauseJob: "Pausing", resumeJob: "Resuming", cancelJob: "Cancelling", retryJob: "Starting again" }[action]);
  }
  const wait = waitText(job);
  const reads = crawlScope(job);
  const provider = job.kind === "header_crawl" ? providerOf?.(job) : undefined;
  const title = ofOneGroup && reads || jobTitle(job);
  const newsgroup = job.kind === "header_crawl" && title === jobTitle(job);
  const kind = jobLabel(job);
  const about = [title !== kind && !reads && kind, reads !== title && reads, provider].filter(Boolean).join(" · ");
  const finished = job.state === "succeeded" || job.state === "cancelled";
  const { finds, nothingFound } = crawlFinds([job], finished);
  return <li ref={row} tabIndex={-1} className="job-row" data-state={job.state} data-focused={focus || undefined} onContextMenu={e => openMenu(e, () => [...rowEntries(e.currentTarget),
    hasFailure && { label: "Copy the error message", run: () => copyText(job.last_error ?? jobFailureText(job)) }], title)}>
    <span className="job-kind-icon" aria-hidden="true"><Icon size={18} /></span>
    <div className="job-identity"><strong title={newsgroup ? undefined : title}>{newsgroup ? <GroupName name={title} /> : title}</strong>
      <small title={tip(`${kind} #${id}`, reads && ["Reads", reads], provider && ["Provider", provider], ["Last news", formatUtc(job.updated_at_utc)], job.attempts > 1 && ["Attempt", `${job.attempts} of ${job.max_attempts}`])}>{about && <><span>{about}</span>{" · "}</>}{relativeAge(job.updated_at_utc)}{job.attempts > 1 && !wait && ` · Attempt ${job.attempts} of ${job.max_attempts}`}</small></div>
    <JobState state={job.state} />
    <div className="job-progress">{!finished && (measured ? <><ProgressBar value={job.progress_done} max={total!} state={progressOf(job.state)}
      label={`Progress for job ${id}`} /><span title={tip([job.kind === "header_crawl" ? "Headers read" : "Done", job.progress_done], ["In all", total!], ["Left", total! - job.progress_done])}>{Math.floor(job.progress_done / total! * 100)}% · {shortCount(job.progress_done)} of {shortCount(total!)}{job.kind === "header_crawl" && " headers"}</span></>
      : job.state === "running" && <span className="muted">Starting…</span>)}{finds.length > 0 ? <span className="find-counts"><span className="visually-hidden">Found: </span><FindCounts finds={finds} /></span> : nothingFound && <span className="muted">{nothingFound}</span>}
      {op.pending ? <span role="status">{op.pending}</span> : wait ? <span className="muted" title={job.state === "paused" ? wait : undefined}>{job.state === "paused"
          ? <><span aria-hidden="true">Automatic crawls of it wait too</span><span className="visually-hidden">{wait}</span></> : wait}</span>
        : job.kind === "header_crawl" && job.state === "succeeded" && total === 0 && <span className="muted">Everything was on record already</span>}</div>
    <div className="job-actions">
      {activeJob(job) && <button type="button" aria-label={`Pause job ${id}`} title={job.kind === "header_crawl" ? "Pause this crawl. Resume goes on where it stopped." : undefined} disabled={op.busy} onClick={() => transition("pauseJob")}><PauseIcon size={16} />Pause</button>}
      {job.state === "paused" && <button type="button" aria-label={`Resume job ${id}`} disabled={op.busy} onClick={() => transition("resumeJob")}><PlayIcon size={16} />Resume</button>}
      {(activeJob(job) || job.state === "paused") && <ConfirmButton variant="quiet" ariaLabel={`Cancel job ${id}`} label="Cancel" confirmLabel="Cancel job" busyLabel="Cancelling…" target={id}
        description={`Cancel ${title}? A cancelled job can’t resume.`}
        disabled={op.busy} onConfirm={() => transition("cancelJob")} />}
      {canRetry && <button type="button" aria-label={`${again} job ${id}`} disabled={op.busy}
        onClick={() => transition("retryJob")}><RefreshIcon size={16} />{again}</button>}
      <RowToggle title="Job details" label={`Job details for ${title}`} open={open} onToggle={() => setOpen(!open)} />
    </div>
    {hasFailure && <p className="job-error" role="note"><AlertIcon size={16} /> {jobFailureText(job)}</p>}
    {open && <div className="job-details">
      <dl className="stat-grid">
        <div className="stat-row"><dt>Job</dt><dd>{kind} #{id}</dd></div>
        {provider && <div className="stat-row"><dt>Provider</dt><dd>{provider}</dd></div>}
        {reads && <div className="stat-row"><dt>Reads</dt><dd>{reads}</dd></div>}
        {wait && <div className="stat-row"><dt>Waiting</dt><dd>{wait}</dd></div>}
        {reads && job.progress_done > 0 && <div className="stat-row"><dt>Headers read</dt><dd>{job.progress_done.toLocaleString()}{total ? ` of ${total.toLocaleString()}` : ""}</dd></div>}
        <div className="stat-row"><dt>Created</dt><dd>{formatUtc(job.created_at_utc)}</dd></div>
        <div className="stat-row"><dt>Updated</dt><dd>{formatUtc(job.updated_at_utc)}</dd></div>
        <div className="stat-row"><dt>Attempts</dt><dd>{job.attempts} of {job.max_attempts}</dd></div>
        {hasFailure && job.failure_class && <div className="stat-row"><dt>Failure class</dt><dd><code>{job.failure_class}</code></dd></div>}
        {hasFailure && job.last_error && job.last_error !== jobFailureText(job) && <div className="stat-row"><dt>Technical message</dt><dd><code>{job.last_error}</code></dd></div>}
      </dl>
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
export function JobList({ label, jobs, error, stale, busy, focusJob = null, empty, ...row }: RowProps & {
  label: string; jobs: readonly DurableJobDto[] | null; error: string; stale: boolean; busy: boolean; focusJob?: DecimalId | null;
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
    <ul className="job-list">{visibleJobs.map(job => <JobRow key={job.job_id} {...row} job={job} focus={job.job_id === focusJob} />)}</ul>
    {shown.length > PAGE_SIZE && <nav className="pager" aria-label={`${label} pages`}>
      <button type="button" disabled={currentPage === 0} {...off(currentPage === 0 && "This is the first page")} onClick={() => setPage(currentPage - 1)}>Previous page</button>
      <span role="status">Page {currentPage + 1} of {pageCount}</span>
      <button type="button" disabled={currentPage + 1 >= pageCount} {...off(currentPage + 1 >= pageCount && "This is the last page")} onClick={() => setPage(currentPage + 1)}>Next page</button>
    </nav>}
  </section>;
}

/** The newest jobs of one newsgroup, in short. */
export function RecentJobs({ jobs, most, focusJob = null, ...row }: RowProps & { jobs: readonly DurableJobDto[]; most: number; focusJob?: DecimalId | null }) {
  return <ul className="job-list">{inOrder(jobs, true).slice(0, most).map(job => <JobRow key={job.job_id} {...row} job={job} focus={job.job_id === focusJob} />)}</ul>;
}
