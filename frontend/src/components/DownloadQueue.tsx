import { QueueAutoClear } from "./UsenetSettings";
import { useEffect, useMemo, useRef, useState, type DragEvent, type MouseEvent, type ReactNode } from "react";
import { isHandedOver, type ApiClient } from "../api";
import type { DecimalId, DurableJobDto, JobState, NzbDocument, QueueAction, QueuePlace } from "../contracts";
import { workResult } from "./backgroundWork";
import { ask, openMenu, openMenuBelow, type MenuEntries } from "./contextMenu";
import { SpeedLine } from "./CrawlStatus";
import { amountOf, durationText, holdText, inSections, leftText, leftToDownload, neighbour, NO_FIGURES, rateText, secondsFor, SECTIONS, speedPoints,
  type QueueFigures, type Section } from "./queueFigures";
import { copyText } from "./editMenu";
import { relativeAge, useOperation } from "./FileDetails";
import { formatBytes, formatUtc, plural } from "./format";
import { AlertIcon, ArrowDownIcon, ArrowUpIcon, CheckIcon, ChevronDownIcon, CloseIcon, ClockIcon, DownloadIcon, GaugeIcon, ListIcon, MoreIcon, PauseIcon, PlayIcon, RefreshIcon, TrashIcon, ZapIcon } from "./Icons";
import { downloadTarget, jobFailureText, jobTitle, RowToggle, useOpenFile, type LocalCopy } from "./JobList";
import { readNzbFile, SupplementalNzb } from "./NzbExchange";
import { PillSelect } from "./PillSelect";
import { PRIORITIES } from "./PresetDownloads";
import { RepairPanel } from "./RepairPanel";
import { rowEntries } from "./rowEntries";
import { SavedFileActions } from "./SavedFiles";
import { Skeleton } from "./Skeleton";
import { tip, off } from "./tip";
import { ProgressBar, progressOf } from "./ProgressBar";

const PAGE_SIZE = 50;
/** As many as the server accepts. */
const AT_ONCE = [1, 2, 3, 4, 5, 6, 8, 10, 12, 16];
const LIMITS_MB = [1, 2, 5, 10, 25, 50, 100, 250];
const PAUSES: readonly [number, string][] = [[15, "For 15 minutes"], [30, "For 30 minutes"], [60, "For 1 hour"], [180, "For 3 hours"], [480, "For 8 hours"]];
const EVERY: readonly JobState[] = ["running", "queued", "paused", "succeeded", "failed", "cancelled"];
const isOpen = ({ state }: DurableJobDto) => state === "running" || state === "queued" || state === "paused";
/** The name of the file, without the folder that it is saved in. */
const fileName = (job: DurableJobDto) => jobTitle(job).split("/").at(-1)!;
const canRetry = ({ state }: DurableJobDto) => state === "failed" || state === "cancelled";

/** What the rows and the bars above them can do. Every one of them loads the list again. */
interface Commands {
  change: (jobs: readonly DurableJobDto[], action: QueueAction) => Promise<void>;
  /** Asks first when something that was already fetched would be thrown away. */
  cancel: (jobs: readonly DurableJobDto[]) => Promise<void>;
  move: (ids: readonly DecimalId[], to: QueuePlace) => Promise<void>;
  start: (job: DurableJobDto) => Promise<void>;
  /** Takes them off the list. Nothing on the disk is deleted. Asks first when some of them have to be stopped for it. */
  clear: (jobs: readonly DurableJobDto[]) => Promise<void>;
  /** Deletes what they left on the disk, and takes them off the list. Always asks first. */
  remove: (jobs: readonly DurableJobDto[]) => void;
  prioritize: (job: DurableJobDto, priority: number) => Promise<void>;
}

function Fact({ label, title, children }: { label: string; title?: string; children: ReactNode }) {
  return <div title={title}><dt>{label}</dt><dd>{children}</dd></div>;
}

/** The speed, what is left, and the controls of the whole queue. */
function QueueStatus({ client, sections, figures, status, clearEntries }: {
  /** Null while there is nothing in the list. */
  clearEntries: (() => MenuEntries) | null;
  client: ApiClient; sections: ReturnType<typeof inSections>; figures: QueueFigures; status: (text: string) => void;
}) {
  const { queue, setQueue, refresh } = figures;
  const op = useOperation();
  const { running, queued, paused } = sections;
  const left = leftToDownload(sections, queue);
  const rate = queue?.bytes_per_sec ?? null;
  const seconds = left.unknown || queue?.hold ? null : secondsFor(left.bytes, rate);
  const peak = Math.max(0, ...queue?.history ?? []);
  const waiting = running.length + queued.length > 0;
  const speed = queue?.paused ? "Paused" : rate !== null ? rateText(rate) : running.length ? "Starting…" : queue?.hold && waiting ? "Waiting" : "Idle";
  const pause = (minutes?: number) => op.run(async () => {
    setQueue(await client.pauseDownloadQueue(minutes));
    status(minutes ? `Paused the queue for ${durationText(minutes * 60)}.` : "Paused the queue.");
  }, "Pausing the queue");
  const limit = queue?.speed_limit ?? null;
  const limits = [...new Set([...LIMITS_MB.map(mb => mb * 1_000_000), ...limit ? [limit] : []])].sort((a, b) => a - b);
  const places = [...new Set([...AT_ONCE, ...queue ? [queue.at_once] : []])].sort((a, b) => a - b);
  return <section className="panel queue-status" aria-label="Download status" data-running={running.length > 0 || undefined}>
    <div className="queue-figures">
      <div className="queue-speed"><strong>{speed}</strong>
        {queue && peak > 0 && <span title={`Speed in the last 2 minutes, up to ${rateText(peak)}`}><SpeedLine points={speedPoints(queue)} /></span>}</div>
      <dl>
        <Fact label="Time left">{seconds !== null && waiting ? durationText(seconds) : "–"}</Fact>
        <Fact label="Left to download" title={left.estimated && !left.unknown ? "Files that have not started count with the size that their posts state." : undefined}>
          {waiting ? <>{leftText(left)} <small>in {plural(left.files, "file")}</small></> : "Nothing"}</Fact>
        <Fact label="This session" title="Downloaded since BinDiggity was started">{queue ? formatBytes(queue.session_bytes) : "–"}</Fact>
        <Fact label="Connections" title="In use now, for downloads and for everything else">{queue ? <>{queue.connections.active} <small>of {queue.connections.limit}</small></> : "–"}</Fact>
      </dl>
    </div>
    <div className="toolbar-row queue-controls">
      {queue?.paused ? <button type="button" className="primary-btn" disabled={op.busy} onClick={() => op.run(async () => {
        setQueue(await client.resumeDownloadQueue()); status("The queue goes on.");
      })}><PlayIcon size={16} />Resume queue</button>
        : <span className="split-button" onContextMenu={e => openMenu(e, [
          { label: "Until I resume it", icon: PauseIcon, run: () => pause() }, "separator",
          ...PAUSES.map(([minutes, label]) => ({ label, icon: ClockIcon, run: () => pause(minutes) }))], "Pause the queue")}>
          <button type="button" disabled={!queue || op.busy} onClick={() => pause()}><PauseIcon size={16} />Pause queue</button>
          <button type="button" className="icon-button" disabled={!queue || op.busy} aria-label="Pause the queue for a time" title="Pause for a time" aria-haspopup="menu" onClick={openMenuBelow}><ChevronDownIcon size={16} /></button></span>}
      <span className="queue-clear" onContextMenu={e => clearEntries && openMenu(e, clearEntries, "Clear or delete all downloads")}>
        <button type="button" aria-haspopup="menu" disabled={!clearEntries} {...off(!clearEntries && "Nothing is in the list")} onClick={openMenuBelow}>Clear or delete all<ChevronDownIcon size={16} /></button></span>
      <PillSelect label="Downloads at once" text="Downloads at once" icon={<DownloadIcon size={16} />} value={queue?.at_once ?? 1} disabled={!queue || op.busy}
        onChange={value => op.run(async () => { setQueue(await client.setDownloadsAtOnce(Number(value))); status(`Up to ${plural(Number(value), "download")} at once.`); })}>
        {places.map(count => <option key={count} value={count}>{count}</option>)}</PillSelect>
      <PillSelect label="Speed limit for downloads, crawls and previews together" text="Speed limit" icon={<GaugeIcon size={16} />} active={limit !== null} value={limit ?? ""} disabled={!queue || op.busy}
        onChange={value => op.run(async () => {
          const bytes_per_sec = value ? Number(value) : null;
          await client.setBandwidth({ bytes_per_sec, until_utc: null, then_bytes_per_sec: null });
          status(bytes_per_sec ? `Limited to ${rateText(bytes_per_sec)}. Crawls and previews count too.` : "No speed limit.");
          if (queue) setQueue({ ...queue, speed_limit: bytes_per_sec });
          refresh();
        })}><option value="">None</option>{limits.map(bytes => <option key={bytes} value={bytes}>{rateText(bytes)}</option>)}</PillSelect>
    </div>
    {queue?.hold && (waiting || paused.length > 0 || queue.hold === "paused") &&
      <p className="queue-hold" role="status"><AlertIcon size={16} />{holdText(queue.hold, queue.paused_until_utc)}</p>}
    {op.pending && <p role="status" className="muted">{op.pending}</p>}
    {op.error && <p role="alert">{op.error}</p>}
  </section>;
}

function DownloadRow({ job, place, copy, client, figures: { queue }, commands, queued, selected, onSelect, refresh, status, focus, drag }: {
  job: DurableJobDto; client: ApiClient; copy?: LocalCopy; figures: QueueFigures; commands: Commands;
  /** Its number in the line of those that wait. */
  place: number | null;
  /** All that wait, in order. */
  queued: readonly DurableJobDto[];
  selected: boolean; onSelect: (event: MouseEvent) => void;
  refresh: () => void; status: (text: string) => void; focus: boolean;
  drag: { over: "before" | "after" | null; dragged: boolean; handlers: object } | null;
}) {
  const row = useRef<HTMLLIElement>(null);
  const openFile = useOpenFile(client);
  const [nzb, setNzb] = useState<NzbDocument>("");
  const [open, setOpen] = useState(false);
  const op = useOperation();
  useEffect(() => { if (focus) row.current?.focus(); }, [focus]);
  const { job_id: id, state } = job, title = jobTitle(job), target = downloadTarget(job);
  const slash = title.lastIndexOf("/"), folder = slash > 0 && title.slice(0, slash);
  const figures = queue?.jobs[id];
  const live = state === "running" && figures && "bytes_done" in figures ? figures : undefined;
  const until = state === "queued" ? figures?.propagation_wait_until_utc ?? job.propagation_wait_until_utc : null;
  const { done, total } = amountOf(job, queue);
  const run = (action: () => Promise<void>, doing?: string) => () => void op.run(action, doing);
  const failed = state === "failed", ended = state === "succeeded" || state === "cancelled";
  // After a crash, a job that waits again still knows what stopped it. That is no news any more.
  const waitsForProvider = !until && state === "queued" && job.failure_class === "transient_remote";
  // What was cancelled did not fail.
  const again = failed ? "Retry" : "Download again";
  const percent = total ? Math.floor(done / total * 100) : null;
  const seconds = total === null ? null : secondsFor(total - done, live?.bytes_per_sec);
  const about = [until && `Waiting for propagation until ${formatUtc(until)}`, folder, target.repair && "PAR2 repair", state === "succeeded" && total && formatBytes(total), ended || failed ? relativeAge(job.updated_at_utc) : null,
    waitsForProvider && "Waiting for the provider, then tried again by itself", (job.priority ?? 0) !== 0 && isOpen(job) && (job.priority! > 0 ? "High priority" : "Low priority"),
    live && live.parts_total > 0 && `Part ${live.parts_done.toLocaleString()} of ${live.parts_total.toLocaleString()}`,
    live && live.parts_missing > 0 && `${live.parts_missing.toLocaleString()} missing`].filter(Boolean).join(" · ");
  const up = neighbour(queued, id, "up"), down = neighbour(queued, id, "down");
  const entries = (): MenuEntries => [openFile(target.fileId), "separator", ...rowEntries(row.current!),
    isOpen(job) && { label: "Move", icon: ArrowUpIcon, entries: [
      { label: "To the top", icon: ArrowUpIcon, run: () => op.run(() => commands.move([id], "first"), "Moving to the top") },
      up && { label: "Up", run: () => op.run(() => commands.move([id], up), "Moving up") },
      down && { label: "Down", run: () => op.run(() => commands.move([id], down), "Moving down") },
      { label: "To the bottom", icon: ArrowDownIcon, run: () => op.run(() => commands.move([id], "last"), "Moving to the bottom") }] },
    isOpen(job) && { label: "Priority", entries: PRIORITIES.map(([value, label]) => ({ label, checked: (job.priority ?? 0) === value, run: () => commands.prioritize(job, value) })) },
    failed && { label: "Copy the error message", run: () => copyText(job.last_error ?? jobFailureText(job)) }, "separator",
    { label: "Clear from list", icon: ListIcon, run: () => commands.clear([job]) },
    { label: "Delete…", icon: TrashIcon, danger: true, run: () => commands.remove([job]) }];
  return <li ref={row} tabIndex={-1} className="job-row download-row" data-state={state} data-focused={focus || undefined} data-selected={selected || undefined}
    data-over={drag?.over ?? undefined} data-dragged={drag?.dragged || undefined} draggable={drag ? true : undefined} {...drag?.handlers}
    onContextMenu={e => openMenu(e, entries, title)}>
    <input type="checkbox" aria-label={`Select ${title}`} data-menu-label={selected ? "Deselect" : "Select"} checked={selected} onChange={() => {}} onClick={onSelect} />
    <span className="job-kind-icon" aria-hidden="true">{place ?? <StateIcon state={state} />}</span>
    <div className="job-identity"><strong title={title}>{title.slice(slash + 1)}</strong>{about && <small title={tip(about, ["Last news", formatUtc(job.updated_at_utc)])}><span>{about}</span></small>}</div>
    <div className="job-progress">{ended ? null
      : done > 0 && total ? <><ProgressBar value={done} max={total} state={state === "queued" && queue?.hold ? "stopped" : progressOf(state)} label={`Progress of ${title}`} />
        <span className="progress-line"><span>{percent}% · {formatBytes(done)} of {formatBytes(total)}</span>
          {live && <span>{live.bytes_per_sec === null ? "" : rateText(live.bytes_per_sec)}{seconds !== null && ` · ${durationText(seconds)} left`}</span>}</span></>
      : state === "running" ? <span>Starting…</span> : <span>{total ? `~${formatBytes(total)}` : "Size unknown"}</span>}</div>
    <div className="job-actions">
      {copy && <SavedFileActions client={client} copy={copy} name={title} />}
      {(state === "queued" || state === "paused") && job.kind === "file_download" && <button type="button" className="icon-button" title="Download now" aria-label={`Download ${title} now`}
        disabled={op.busy} onClick={run(() => commands.start(job), "Starting")}><ZapIcon size={16} /></button>}
      {(state === "running" || state === "queued") && <button type="button" className="icon-button" title="Pause" aria-label={`Pause ${title}`} disabled={op.busy} onClick={run(() => commands.change([job], "pause"), "Pausing")}><PauseIcon size={16} /></button>}
      {state === "paused" && <button type="button" className="icon-button" title="Resume" aria-label={`Resume ${title}`} disabled={op.busy} onClick={run(() => commands.change([job], "resume"), "Resuming")}><PlayIcon size={16} /></button>}
      {canRetry(job) && <button type="button" aria-label={`${again} ${title}`} disabled={op.busy} onClick={run(() => commands.change([job], "retry"), "Queueing again")}><RefreshIcon size={16} />{again}</button>}
      {isOpen(job) && <button type="button" className="icon-button" title="Cancel" aria-label={`Cancel ${title}`} disabled={op.busy} onClick={run(() => commands.cancel([job]))}><CloseIcon size={16} /></button>}
      <button type="button" className="icon-button" title="More actions" aria-label={`More actions for ${title}`} aria-haspopup="menu" onClick={openMenuBelow}><MoreIcon size={16} /></button>
      <RowToggle title="Details" label={`Job details for ${title}`} open={open} onToggle={() => setOpen(!open)} />
    </div>
    {failed && <p className="job-error" role="note"><AlertIcon size={16} /> {jobFailureText(job)}</p>}
    {open && <div className="job-details">
      <dl className="stat-grid">
        <div className="stat-row"><dt>Job</dt><dd>{target.repair ? "PAR2 repair" : "Download"} #{id}</dd></div>
        {target.path && <div className="stat-row"><dt>Saved as</dt><dd>{target.path}</dd></div>}
        <div className="stat-row"><dt>Added</dt><dd>{formatUtc(job.created_at_utc)}</dd></div>
        <div className="stat-row"><dt>Updated</dt><dd>{formatUtc(job.updated_at_utc)}</dd></div>
        {live && live.parts_total > 0 && <div className="stat-row"><dt>Parts</dt><dd>{live.parts_done.toLocaleString()} of {live.parts_total.toLocaleString()}{live.parts_missing > 0 && `, ${live.parts_missing.toLocaleString()} missing`}</dd></div>}
        <div className="stat-row"><dt>Attempts</dt><dd>{job.attempts} of {job.max_attempts}</dd></div>
        {failed && job.failure_class && <div className="stat-row"><dt>Failure class</dt><dd><code>{job.failure_class}</code></dd></div>}
        {(failed || waitsForProvider) && job.last_error && job.last_error !== jobFailureText(job) && <div className="stat-row"><dt>Technical message</dt><dd><code>{job.last_error}</code></dd></div>}
      </dl>
      {job.kind === "file_download" && state !== "succeeded" && <>
        {target.fileId && !target.repair && canRetry(job) && <RepairPanel client={client} fileId={target.fileId} onQueued={jobs => {
          status(jobs[0] ? "Queued the repair." : "Repair finished."); refresh();
        }} />}
        <section className="job-supplement" aria-label="Add missing parts"><h3>Add missing parts from another NZB</h3>
          <p className="muted">Another NZB of the same post can hold articles that this download is missing.</p>
          <label className="field">NZB file<input type="file" accept=".nzb" aria-label={`Supplemental NZB file for ${title}`} disabled={op.busy} onChange={e => {
            const file = e.target.files?.[0];
            if (file) void op.run(async () => setNzb(await readNzbFile(file)));
          }} /></label>
          <SupplementalNzb client={client} jobId={id} nzb={nzb} disabled={op.busy} onAttached={text => { status(text); setNzb(""); refresh(); }} /></section>
      </>}
    </div>}
    {op.pending && <p role="status" className="muted">{op.pending}</p>}
    {op.error && <p role="alert">{op.error}</p>}</li>;
}

function StateIcon({ state }: { state: JobState }) {
  const Icon = state === "running" ? ArrowDownIcon : state === "paused" ? PauseIcon : state === "failed" ? AlertIcon : state === "succeeded" ? CheckIcon : CloseIcon;
  return <Icon size={18} />;
}

/** The checkbox for all rows. It shows when only some of them are selected. */
export function SelectAll({ label = "Select all downloads in the list", checked, some, disabled, why, onChange }: { label?: string; checked: boolean; some: boolean; disabled: boolean; why?: string | false; onChange: () => void }) {
  const box = useRef<HTMLInputElement>(null);
  useEffect(() => { if (box.current) box.current.indeterminate = some && !checked; }, [some, checked]);
  return <input ref={box} type="checkbox" aria-label={label} title="Select all" checked={checked} disabled={disabled} {...off(why)} onChange={onChange} />;
}

/** The queue: what is being downloaded, what comes next, and what has ended, with everything that can be done about it. */
export function DownloadQueue({ client, jobs, error, stale, figures = NO_FIGURES, focusJob = null, copyOf, refresh, status }: {
  client: ApiClient; jobs: readonly DurableJobDto[] | null; error: string; stale: boolean; figures?: QueueFigures; focusJob?: DecimalId | null;
  /** The file that a finished download left on the disk. */
  copyOf: (job: DurableJobDto) => LocalCopy | undefined;
  refresh: () => void; status: (text: string) => void;
}) {
  const [filter, setFilter] = useState<Section | "all">("all");
  const [search, setSearch] = useState("");
  const [page, setPage] = useState(0);
  const [chosen, setChosen] = useState<ReadonlySet<DecimalId>>(new Set());
  const [dragged, setDragged] = useState<readonly DecimalId[]>([]);
  const [over, setOver] = useState<{ id: DecimalId; side: "before" | "after" } | null>(null);
  const anchor = useRef<DecimalId | null>(null);
  const op = useOperation();
  const sections = useMemo(() => inSections(jobs ?? []), [jobs]);
  const words = search.trim().toLowerCase();
  const shown = SECTIONS.filter(({ section }) => filter === "all" || filter === section)
    .flatMap(({ section }) => sections[section].filter(job => !words || jobTitle(job).toLowerCase().includes(words)).map(job => ({ section, job })));
  const pageCount = Math.max(1, Math.ceil(shown.length / PAGE_SIZE));
  const currentPage = Math.min(page, pageCount - 1);
  const visible = shown.slice(currentPage * PAGE_SIZE, (currentPage + 1) * PAGE_SIZE);
  // Only what can be seen in the list is changed, whatever was selected before.
  const selected = shown.filter(({ job }) => chosen.has(job.job_id)).map(({ job }) => job);
  const places = useMemo(() => new Map(sections.queued.map((job, index) => [job.job_id, index + 1])), [sections]);

  const focused = focusJob === null ? -1 : shown.findIndex(({ job }) => job.job_id === focusJob);
  const openedFocus = useRef<DecimalId | null>(null);
  useEffect(() => {
    if (!focusJob) openedFocus.current = null;
    else if (openedFocus.current !== focusJob) {
      if (focused >= 0) { openedFocus.current = focusJob; setPage(Math.floor(focused / PAGE_SIZE)); }
      else { setFilter("all"); setSearch(""); }
    }
  }, [focusJob, focused]);

  const fetchedBy = (list: readonly DurableJobDto[]) => list.reduce((sum, job) => sum + amountOf(job, figures.queue).done, 0);
  const commands: Commands = {
    async change(list, action) {
      const { changed } = await client.changeDownloads(list.map(job => job.job_id), action);
      const did = { pause: "Paused", resume: "Resumed", cancel: "Cancelled", retry: "Queued again:" }[action];
      status(changed === 1 && list.length === 1 ? `${did} ${fileName(list[0])}.` : changed ? `${did} ${plural(changed, "download")}.` : "Nothing to change.");
      refresh(); figures.refresh();
    },
    async cancel(list) {
      const fetched = fetchedBy(list);
      if (!fetched && list.length === 1) return commands.change(list, "cancel");
      ask({ title: `Stop and delete ${list.length === 1 ? "this download" : plural(list.length, "download")}?`, action: "Stop and delete", danger: true,
        text: <>{list.length === 1 && <><strong>{fileName(list[0])}</strong>. </>}{fetched ? `The ${formatBytes(fetched)} that are already here are deleted. Pause instead to keep them.` : "Nothing of them has been fetched yet."}</>,
        run: () => commands.change(list, "cancel") });
    },
    async move(ids, to) { await client.moveDownloads(ids, to); refresh(); },
    async start(job) {
      await client.startDownloadNow(job.job_id);
      status(figures.queue?.hold ? `${fileName(job)} comes first once the queue goes on.` : `Downloading ${fileName(job)} now.`);
      refresh(); figures.refresh();
    },
    async clear(list) {
      const open = list.filter(isOpen), fetched = fetchedBy(open);
      const go = async () => {
        const { cleared } = await client.clearDownloads(EVERY, list.map(job => job.job_id));
        status(cleared ? `Cleared ${plural(cleared, "download")} from the list. The files stay.` : "Nothing to clear.");
        refresh(); figures.refresh();
      };
      if (!open.length) return go();
      ask({ title: `Clear ${list.length === 1 ? "this download" : plural(list.length, "download")} from the list?`, action: "Clear from list",
        text: <>{list.length === 1 ? <><strong>{fileName(list[0])}</strong> has not finished and is stopped.</> : open.length === list.length ? `None of them has finished. They are stopped.`
          : `${open.length.toLocaleString()} of them ${open.length === 1 ? "has not finished and is" : "have not finished and are"} stopped.`}
          {" "}{fetched > 0 ? `No file is deleted. The ${formatBytes(fetched)} that are already here stay under Downloads, in “Interrupted downloads”.` : "No file is deleted."}</>, run: go });
    },
    remove(list) {
      const open = list.filter(isOpen), one = list.length === 1;
      const copies = list.map(copyOf).filter(copy => copy !== undefined), saved = copies.reduce((sum, copy) => sum + copy.byte_size, 0);
      const fetched = fetchedBy(list.filter(job => job.state !== "succeeded" && job.state !== "cancelled"));
      const files = copies.length > 0 && (one ? `The saved file (${formatBytes(saved)}) is deleted from the disk.` : `${plural(copies.length, "saved file")} (${formatBytes(saved)}) ${copies.length === 1 ? "is" : "are"} deleted from the disk.`);
      const parts = open.length > 0 && (one ? "It has not finished and is stopped." : `${open.length.toLocaleString()} ${open.length === 1 ? "has not finished and is" : "have not finished and are"} stopped.`);
      ask({ title: `Delete ${one ? "this download" : plural(list.length, "download")}?`, action: copies.length ? `Delete ${plural(copies.length, "file")}` : "Delete", danger: true,
        text: <>{one && <><strong>{fileName(list[0])}</strong>. </>}{[files, parts, fetched > 0 && `The ${formatBytes(fetched)} of unfinished files are deleted too.`,
          !files && !fetched && "Nothing of this is on the disk.", `${one ? "It leaves" : "All of them leave"} the list.`].filter(Boolean).join(" ")}</>,
        run: async () => {
          const answer = await client.deleteDownloads({ job_ids: list.map(job => job.job_id) });
          status(isHandedOver(answer) ? "Deleting the downloads in the background." : workResult({ kind: "delete_downloads", label: "", state: "done", result: { ...answer }, error: null }));
          refresh(); figures.refresh();
        } });
    },
    async prioritize(job, priority) {
      await client.setJobPriority(job.job_id, priority);
      status(`Changed the priority of ${fileName(job)}.`);
      refresh();
    },
  };
  const run = (action: () => Promise<void>, doing?: string) => () => void op.run(action, doing);

  function select(id: DecimalId, range: boolean) {
    const next = new Set(chosen), ids = shown.map(({ job }) => job.job_id);
    const from = anchor.current === null ? -1 : ids.indexOf(anchor.current), to = ids.indexOf(id);
    if (range && from >= 0) for (const other of ids.slice(Math.min(from, to), Math.max(from, to) + 1)) next.add(other);
    else if (!next.delete(id)) next.add(id);
    anchor.current = id;
    setChosen(next);
  }
  function drop(event: DragEvent) {
    event.preventDefault();
    const ids = dragged, target = over;
    setDragged([]); setOver(null);
    if (!target || !ids.length) return;
    const line = sections.queued.map(job => job.job_id);
    let at = line.indexOf(target.id) + (target.side === "after" ? 1 : 0);
    while (ids.includes(line[at])) at++;
    void op.run(() => commands.move(ids, at < line.length ? { before: line[at] } : "last"), "Moving");
  }
  /** Only those that wait have a place to change. */
  const dragOf = (job: DurableJobDto) => job.state !== "queued" ? null : {
    over: over?.id === job.job_id && !dragged.includes(job.job_id) ? over.side : null, dragged: dragged.includes(job.job_id),
    handlers: {
      onDragStart(event: DragEvent) {
        const ids = chosen.has(job.job_id) ? selected.filter(other => other.state === "queued").map(other => other.job_id) : [job.job_id];
        event.dataTransfer.effectAllowed = "move";
        event.dataTransfer.setData("text/plain", jobTitle(job));
        setDragged(ids);
      },
      onDragEnd() { setDragged([]); setOver(null); },
      onDragOver(event: DragEvent) {
        if (!dragged.length) return;
        event.preventDefault();
        const at = event.currentTarget.getBoundingClientRect(), side = event.clientY < at.top + at.height / 2 ? "before" : "after";
        if (over?.id !== job.job_id || over.side !== side) setOver({ id: job.job_id, side });
      },
      onDrop: drop,
    },
  };

  const having = (test: (job: DurableJobDto) => boolean) => selected.filter(test);
  const toPause = having(job => job.state === "running" || job.state === "queued"), toResume = having(job => job.state === "paused"), toRetry = having(canRetry), open = having(isOpen);
  const clearAll = (section: Section) => <button type="button" title="Takes them off this list. The files stay." disabled={op.busy} onClick={run(() => commands.clear(sections[section]), "Clearing")}>Clear from list</button>;
  const heads: Partial<Record<Section, ReactNode>> = {
    paused: <button type="button" disabled={op.busy} onClick={run(() => commands.change(sections.paused, "resume"), "Resuming")}>Resume all</button>,
    failed: <><button type="button" disabled={op.busy} onClick={run(() => commands.change(sections.failed, "retry"), "Queueing again")}>Retry all</button>{clearAll("failed")}</>,
    finished: <>{clearAll("finished")}<button type="button" title="Deletes the files from the disk" disabled={op.busy} onClick={() => commands.remove(sections.finished)}>Delete files…</button></>,
    cancelled: clearAll("cancelled"),
  };
  const everything = jobs ?? [], ended = everything.filter(job => !isOpen(job)), count = everything.length.toLocaleString();
  const clearing = (list: readonly DurableJobDto[]) => () => op.run(() => commands.clear(list), "Clearing");
  const listEntries = (): MenuEntries => [
    ended.length > 0 && ended.length < everything.length && { label: `Clear the ${ended.length.toLocaleString()} that have ended from the list`, icon: CheckIcon, run: clearing(ended) },
    { label: `Clear all ${count} from the list`, icon: ListIcon, run: clearing(everything) }, "separator",
    { label: `Delete all ${count}…`, icon: TrashIcon, danger: true, run: () => commands.remove(everything) }];
  return <>
    <QueueAutoClear queue="downloads" />
    <QueueStatus client={client} sections={sections} figures={figures} status={status} clearEntries={everything.length ? listEntries : null} />
    <section className="panel" aria-label="Downloads in the queue">
      <div className="queue-filters">
        <SelectAll checked={shown.length > 0 && selected.length === shown.length} some={selected.length > 0} disabled={!shown.length} why={!shown.length && "Nothing is listed"}
          onChange={() => setChosen(selected.length === shown.length ? new Set() : new Set(shown.map(({ job }) => job.job_id)))} />
        {selected.length ? <div className="toolbar-row queue-selection" role="toolbar" aria-label="Selected downloads">
          <strong>{selected.length.toLocaleString()} selected</strong>
          {toResume.length > 0 && <button type="button" disabled={op.busy} onClick={run(() => commands.change(toResume, "resume"), "Resuming")}><PlayIcon size={16} />Resume</button>}
          {toPause.length > 0 && <button type="button" disabled={op.busy} onClick={run(() => commands.change(toPause, "pause"), "Pausing")}><PauseIcon size={16} />Pause</button>}
          {toRetry.length > 0 && <button type="button" disabled={op.busy} onClick={run(() => commands.change(toRetry, "retry"), "Queueing again")}><RefreshIcon size={16} />Retry</button>}
          {open.length > 0 && <><button type="button" disabled={op.busy} onClick={run(() => commands.move(open.map(job => job.job_id), "first"), "Moving to the top")}><ArrowUpIcon size={16} />To the top</button>
            <button type="button" disabled={op.busy} onClick={run(() => commands.move(open.map(job => job.job_id), "last"), "Moving to the bottom")}><ArrowDownIcon size={16} />To the bottom</button></>}
          <button type="button" title="Takes them off this list. The files stay." disabled={op.busy} onClick={run(() => commands.clear(selected), "Clearing")}><ListIcon size={16} />Clear from list</button>
          <button type="button" title="Deletes the files from the disk" disabled={op.busy} onClick={() => commands.remove(selected)}><TrashIcon size={16} />Delete…</button>
          <button type="button" className="quiet-btn" onClick={() => setChosen(new Set())}>Deselect all</button>
        </div> : <>
          <div className="segmented-control" role="group" aria-label="Show downloads">
            {([{ section: "all", label: "All" }, ...SECTIONS] as const).map(({ section, label }) => {
              const total = section === "all" ? jobs?.length : jobs ? sections[section].length : undefined;
              return <button type="button" key={section} data-state={section} aria-pressed={filter === section}
                onClick={e => { setFilter(section); setPage(0); e.currentTarget.scrollIntoView?.({ block: "nearest", inline: "center" }); }}>
                {label}{total !== undefined && <span className="tab-count" data-zero={!total || undefined}>{total.toLocaleString()}</span>}</button>;
            })}</div>
          <label className="group-search"><span className="visually-hidden">Search the queue</span>
            <input type="search" placeholder="Search the queue" value={search} onChange={e => { setSearch(e.target.value); setPage(0); }} /></label></>}
      </div>
      {op.pending && <p role="status" className="muted">{op.pending}</p>}
    {op.error && <p role="alert">{op.error}</p>}
      {error && <p role="alert">{error}{stale && " The list below is the last one that loaded."}</p>}
      {!jobs && !error && <Skeleton label="Loading…" />}
      {jobs && shown.length === 0 && (jobs.length > 0
        ? <div className="empty-note"><p>{words ? "No download matches." : "No download is in this state."}</p>
          <button type="button" onClick={() => { setFilter("all"); setSearch(""); }}>Show all</button></div>
        : <p className="empty-note">No downloads yet. Files you download show up here with their progress.</p>)}
      <ul className="job-list download-list">{visible.flatMap(({ section, job }, index) => [
        section !== visible[index - 1]?.section && <li key={section} className="download-section" data-section={section}>
          <h2>{SECTIONS.find(other => other.section === section)!.label} <span className="tab-count">{sections[section].length.toLocaleString()}</span></h2>
          {!words && sections[section].length > 1 && heads[section] && <div className="row-inline">{heads[section]}</div>}</li>,
        <DownloadRow key={job.job_id} {...{ job, client, figures, commands, refresh, status }} place={places.get(job.job_id) ?? null} copy={copyOf(job)} queued={sections.queued}
          selected={chosen.has(job.job_id)} onSelect={event => select(job.job_id, event.shiftKey)} focus={job.job_id === focusJob} drag={dragOf(job)} />])}</ul>
      {shown.length > PAGE_SIZE && <nav className="pager" aria-label="Pages of the queue">
        <button type="button" disabled={currentPage === 0} {...off(currentPage === 0 && "This is the first page")} onClick={() => setPage(currentPage - 1)}>Previous page</button>
        <span role="status">Page {currentPage + 1} of {pageCount}</span>
        <button type="button" disabled={currentPage + 1 >= pageCount} {...off(currentPage + 1 >= pageCount && "This is the last page")} onClick={() => setPage(currentPage + 1)}>Next page</button>
      </nav>}
    </section>
  </>;
}
