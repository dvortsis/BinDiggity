import { QueueAutoClear } from "./UsenetSettings";
import { useEffect, type ReactNode } from "react";
import { errorText, type ApiClient } from "../api";
import type { DecimalId, ListJobDto, WorkDto } from "../contracts";
import { QueueBadge, WORK_LABELS, isBackup, workName, workProgress, workResult, type useBackgroundWork } from "./backgroundWork";
import { ContentChecksPanel } from "./ContentChecks";
import { relativeAge, useOperation } from "./FileDetails";
import { formatUtc, plural } from "./format";
import { AlertIcon, ArchiveIcon, CheckIcon, CloseIcon, ExternalIcon, FileIcon, ImageIcon, LayersIcon, ListIcon, NzbIcon, PreviewIcon, RefreshIcon, SettingsIcon, VideoIcon, ZapIcon } from "./Icons";
import { isActive, JobProgress, jobScope, jobTitle, useJobList, useListJobs, WhenAnotherStartsSetting } from "./listJobs";
import { ProgressBar } from "./ProgressBar";
import { durationText } from "./queueFigures";
import { Skeleton } from "./Skeleton";
import { off, tip } from "./tip";

const TYPE_ICONS = { photos: ImageIcon, videos: VideoIcon, archives: ArchiveIcon, nzb: NzbIcon, unidentified: FileIcon } as const;
/** The states of downloads have the colors of the rows. */
const ROW_STATE = { waiting: "queued", running: "running", paused: "paused", done: "succeeded", cancelled: "cancelled", failed: "failed" } as const;

function JobRow({ job, first, onOpen, onOpenNewTab }: { job: ListJobDto; first: boolean; onOpen: (job: ListJobDto) => Promise<void>; onOpenNewTab?: (job: ListJobDto) => Promise<void> }) {
  const { run, cancel, clear, groupName } = useListJobs();
  const op = useOperation();
  const title = jobTitle(job), scope = jobScope(job, groupName), { state } = job;
  const Icon = job.about.content_type ? TYPE_ICONS[job.about.content_type] : LayersIcon;
  const act = (action: () => Promise<void>) => () => void op.run(action);
  const button = (label: string, Glyph: typeof CloseIcon, action: () => Promise<void>, hint = label) => <button type="button" className="icon-button" title={hint} aria-label={`${label}: ${title}`}
    disabled={op.busy} onClick={act(action)}><Glyph size={16} /></button>;
  const ended = !isActive(job), again = state === "cancelled" || state === "failed";
  return <li className="job-row download-row" data-state={ROW_STATE[state]}>
    <span className="job-kind-icon" aria-hidden="true"><Icon size={18} /></span>
    <div className="job-identity"><strong title={title}>{title}</strong>
      <small title={tip(scope, ["Opened", formatUtc(job.created_at_utc)], job.ended_at_utc !== null && ["Ended", formatUtc(job.ended_at_utc)])}><span>{scope}</span></small></div>
    <div className="job-progress">{!ended ? <JobProgress job={job} label={`Progress of ${title}`} />
      : <span>{state === "done" ? `Ready · took ${durationText(job.worked_secs)}` : state === "cancelled" ? "Cancelled" : "Not finished"}{job.ended_at_utc !== null && ` · ${relativeAge(job.ended_at_utc)}`}</span>}</div>
    <div className="job-actions">
      <button type="button" aria-label={`${again ? "Start again" : "Open"}: ${title}`} disabled={op.busy} onClick={act(() => onOpen(job))}>
        {again ? <><RefreshIcon size={16} />Start again</> : <><PreviewIcon size={16} />Open</>}</button>
      {onOpenNewTab && !again && button("Open in new tab", ExternalIcon, () => onOpenNewTab(job), "Open in new tab")}
      {!ended && !first && button("Make now", ZapIcon, () => run(job.id), "Make this one now. The one before goes on after it.")}
      {!ended ? button("Cancel", CloseIcon, () => cancel(job.id)) : button("Clear from list", CloseIcon, () => clear(job.id))}
    </div>
    {state === "failed" && <p className="job-error" role="note"><AlertIcon size={16} /> {job.error ? job.error.charAt(0).toUpperCase() + job.error.slice(1).replace(/\.?$/, ".") : "The list could not be made."}</p>}
    {op.error && <p role="alert" className="job-error">{op.error}</p>}</li>;
}

function WorkRow({ work, stop, dismiss }: { work: WorkDto; stop: (id: DecimalId) => Promise<void>; dismiss: (id: DecimalId) => Promise<void> }) {
  const op = useOperation();
  const { id, kind, label, state, queue_position, stopping, done, total } = work;
  const queued = state === "queued", running = state === "running", active = queued || running;
  const name = active ? workName(kind, label) : WORK_LABELS[kind];
  return <li className="job-row download-row" data-state={queued ? "queued" : running ? "running" : state === "failed" ? "failed" : state === "stopped" ? "cancelled" : "succeeded"}>
    <span className="job-kind-icon" aria-hidden="true">{active ? <SettingsIcon size={18} /> : state === "failed" ? <AlertIcon size={18} /> : <CheckIcon size={18} />}</span>
    <div className="job-identity"><strong title={name}>{name}</strong>{!queued && <small><span title={formatUtc(work.started_at_utc)}>Started {relativeAge(work.started_at_utc)}</span></small>}</div>
    <div className="job-progress">{queued ? stopping ? "Cancelling…" : <QueueBadge position={queue_position} /> : running ? <>
      <ProgressBar value={total ? done : undefined} max={total ?? 100} label={`Progress of ${name}`} />
      <span className="progress-line"><span>{stopping ? "Stopping…" : workProgress(work)}</span></span></> : <span>{workResult(work)}</span>}</div>
    <div className="job-actions">{active ? <button type="button" aria-label={`${queued ? "Cancel" : "Stop"}: ${name}`} disabled={stopping || op.busy} {...off(stopping && "It is being stopped")}
      title={queued ? "Remove from queue before it starts" : kind === "check_catalog" ? undefined : isBackup(kind) ? "The unfinished copy is deleted" : "What is done until then stays done"} onClick={() => void op.run(() => stop(id))}>{queued ? "Cancel" : "Stop"}</button>
      : <button type="button" className="icon-button" title="Clear from list" aria-label={`Clear from list: ${name}`} onClick={() => void dismiss(id)}><CloseIcon size={16} /></button>}</div>
    {op.error && <p role="alert" className="job-error">{op.error}</p>}</li>;
}

const Head = ({ title, count, children }: { title: string; count: number; children?: ReactNode }) =>
  <li className="download-section"><h2>{title} <span className="tab-count">{count.toLocaleString()}</span></h2>{children && <div className="row-inline">{children}</div>}</li>;

/** The long lists that are being made, wait or have ended, and the other long work of the app. */
export function JobsView({ work, client, onOpen, onOpenNewTab, onOpenFile, onSettings, onStatus }: {
  work: Pick<ReturnType<typeof useBackgroundWork>, "works" | "stop" | "dismiss">;
  client?: ApiClient;
  /** Shows a file that a check has recognised. */
  onOpenFile?: (id: DecimalId) => void;
  onSettings?: () => void;
  /** Shows the list of a job on its page. */
  onOpen: (job: ListJobDto) => Promise<void>;
  /** Opens the list of a job in a new tab. */
  onOpenNewTab?: (job: ListJobDto) => Promise<void>;
  onStatus: (text: string) => void;
}) {
  const now = useJobList(), { clear, refresh } = useListJobs();
  const op = useOperation();
  const { run } = op;
  useEffect(() => { void run(refresh); }, [refresh]);
  const active = now?.jobs.filter(isActive) ?? [], ended = now?.jobs.filter(job => !isActive(job)) ?? [];
  const { works, stop, dismiss } = work;
  return <div className="settings-stack jobs-page">
    <QueueAutoClear queue="jobs" />
    <section className="panel" aria-label="Lists">
      <div className="setting-rows"><WhenAnotherStartsSetting /></div>
      {op.error && <p role="alert">{op.error} {!now && <button type="button" onClick={() => void run(refresh)}>Retry</button>}</p>}
      {!now && !op.error && <Skeleton label="Loading…" />}
      {now && <ul className="job-list download-list work-list">
        {active.length > 0 && <Head title="Now" count={active.length} />}
        {active.map((job, at) => <JobRow key={job.id} job={job} first={!at && job.state === "running"} onOpen={onOpen} onOpenNewTab={onOpenNewTab} />)}
        {ended.length > 0 && <Head title="Ended" count={ended.length}><button type="button" title="The lists stay in memory for a while, so they open at once." disabled={op.busy}
          onClick={() => void run(async () => { await clear(); onStatus(`Cleared ${plural(ended.length, "job")} from the list.`); })}><ListIcon size={16} />Clear from list</button></Head>}
        {ended.map(job => <JobRow key={job.id} job={job} first={false} onOpen={onOpen} onOpenNewTab={onOpenNewTab} />)}</ul>}
      {now && !now.jobs.length && <p className="empty-note">No list is being made. Sorting, grouping or counting a large newsgroup shows up here while it runs, and you can go on with something else.</p>}
    </section>
    {client && typeof client.getContentChecks === "function" && <ContentChecksPanel client={client} onSettings={onSettings} onOpenFile={onOpenFile} />}
    {works.length > 0 && <section className="panel" aria-label="Other work"><ul className="job-list download-list work-list"><Head title="Other work" count={works.length} />
      {works.map(one => <WorkRow key={one.id} work={one} dismiss={dismiss} stop={id => stop(id).catch(err => { throw new Error(errorText(err, "Could not stop it.")); })} />)}</ul></section>}
  </div>;
}
