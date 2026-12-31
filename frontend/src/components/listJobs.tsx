import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { arrayField, type ApiClient } from "../api";
import type { DecimalId, ListJobDto, ListJobsDto, ThreadPathSegment, WhenAnotherStarts } from "../contracts";
import { plural, shortCount, TYPE_NAMES } from "./format";
import { GROUP_LABELS, groupValueLabel } from "./grouping";
import { BanIcon, ClockIcon, CloseIcon, PauseIcon, QueueIcon, RefreshIcon, ZapIcon } from "./Icons";
import { useOperation } from "./FileDetails";
import { ProgressBar } from "./ProgressBar";
import { durationText } from "./queueFigures";
import { DEFAULT_SORT, sortLabel } from "./SortEditor";

/** Without live updates, jobs that have not ended are read this often. */
const ASK_EVERY_MS = 2000;

export const isActive = (job: ListJobDto) => job.state === "waiting" || job.state === "running" || job.state === "paused";

/** The jobs as the server last told of them. Only what shows a job draws anew when it goes on, not the whole page. */
export class ListJobStore {
  private now: ListJobsDto | null = null;
  private listeners = new Set<() => void>();
  /** The jobs of lists that are on the page now, or were until their list was complete. */
  private onPage = new Map<DecimalId, number>();
  private seen = new Set<DecimalId>();
  /** Hears of each list that became ready while the user was elsewhere. */
  onReady: (job: ListJobDto) => void = () => {};

  subscribe = (listener: () => void) => { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; };
  get = () => this.now;
  find = (id: DecimalId | undefined) => id === undefined ? undefined : this.now?.jobs.find(job => job.id === id);
  /** Of these jobs the one that a page has the most to say about. */
  main(ids: readonly DecimalId[]) {
    const found = ids.flatMap(id => this.find(id) ?? []);
    for (const state of ["running", "paused", "waiting", "cancelled"]) { const job = found.find(job => job.state === state); if (job) return job; }
    return found[0];
  }
  active = () => this.now?.jobs.reduce((sum, job) => sum + (isActive(job) ? 1 : 0), 0) ?? 0;

  put(next: ListJobsDto) {
    const before = this.now, known = new Map(before?.jobs.map(job => [job.id, job]));
    // A job that did not change stays the same object, so that its row is not drawn again.
    const jobs = next.jobs.map(job => { const old = known.get(job.id); return old && JSON.stringify(old) === JSON.stringify(job) ? old : job; });
    this.now = { ...next, jobs };
    if (before) for (const job of jobs) {
      const old = known.get(job.id);
      if (job.state === "done" && (!old || isActive(old)) && !this.onPage.has(job.id) && !this.seen.has(job.id)) this.onReady(job);
    }
    for (const listener of this.listeners) listener();
  }

  /** The page shows the list of this job until the returned function is called. */
  show(id: DecimalId) {
    this.onPage.set(id, (this.onPage.get(id) ?? 0) + 1);
    return () => { const left = this.onPage.get(id)! - 1; if (left) this.onPage.set(id, left); else this.onPage.delete(id); };
  }
  markSeen(id: DecimalId) { this.seen.add(id); }
}

/** Nothing is being read for this list at the moment. Its `ListJobNote` says why. */
export const isHeld = (job: ListJobDto | undefined) => job?.state === "waiting" || job?.state === "paused" || job?.state === "cancelled";

interface ListJobs {
  store: ListJobStore;
  run: (id: DecimalId) => Promise<void>;
  cancel: (id: DecimalId) => Promise<void>;
  /** Without an id, every job that has ended. */
  clear: (id?: DecimalId) => Promise<void>;
  setWhenAnotherStarts: (choice: WhenAnotherStarts) => Promise<void>;
  refresh: () => Promise<void>;
  /** The name of a newsgroup by its number. */
  groupName: (id: DecimalId) => string | undefined;
  /** Opens the Jobs screen. */
  onShowAll?: () => void;
}
const nothing = async () => {};
const Jobs = createContext<ListJobs>({ store: new ListJobStore(), run: nothing, cancel: nothing, clear: nothing, setWhenAnotherStarts: nothing, refresh: nothing, groupName: () => undefined });
export const ListJobsProvider = Jobs.Provider;
export const useListJobs = () => useContext(Jobs);
/** All jobs, for what shows how they go on. */
export function useJobList(): ListJobsDto | null { const { store } = useListJobs(); return useSyncExternalStore(store.subscribe, store.get); }
/** The job with this id, while the server still knows it. */
export function useListJob(id: DecimalId | undefined) { const { store } = useListJobs(); return useSyncExternalStore(store.subscribe, () => store.find(id)); }

export function useMainJob(ids: readonly DecimalId[]) { const { store } = useListJobs(); return useSyncExternalStore(store.subscribe, () => store.main(ids)); }

/** The jobs of the server, for the whole app. Live updates go to `store.put`. */
export function useListJobStore(client: ApiClient, enabled: boolean, live: boolean) {
  const [store] = useState(() => new ListJobStore());
  const change = useCallback(async (request: Promise<ListJobsDto>) => {
    const next = await request;
    store.put({ jobs: arrayField<ListJobDto>(next, "jobs"), when_another_starts: next.when_another_starts });
  }, [store]);
  const refresh = useCallback(async () => { if (typeof client.getListJobs === "function") await change(client.getListJobs()); }, [client, change]);
  const active = useSyncExternalStore(store.subscribe, store.active);
  useEffect(() => { if (enabled) refresh().catch(() => { /* The next report or read shows them. */ }); }, [enabled, refresh]);
  useEffect(() => {
    if (!enabled || live || !active) return;
    const timer = window.setInterval(() => void refresh().catch(() => {}), ASK_EVERY_MS);
    return () => window.clearInterval(timer);
  }, [enabled, live, active, refresh]);
  return useMemo(() => ({ store, active, refresh,
    run: (id: DecimalId) => change(client.runListJobNow(id)), cancel: (id: DecimalId) => change(client.cancelListJob(id)),
    clear: (id?: DecimalId) => change(client.clearListJobs(id)), setWhenAnotherStarts: (choice: WhenAnotherStarts) => change(client.setWhenAnotherListStarts(choice)),
  }), [store, active, refresh, change, client]);
}

const keyLabel = (key: string) => ({ ...GROUP_LABELS, set_status: "Set status" } as Record<string, string>)[key] ?? key;
const inWords = (parts: readonly string[]) => parts.map((part, at) => at ? "then " + part.toLowerCase() : part.toLowerCase()).join(", ");

/** What a job makes: "Photos, grouped by sender, then date". */
export function jobTitle({ about }: Pick<ListJobDto, "about">): string {
  const type = about.content_type ? TYPE_NAMES[about.content_type] : "All file types";
  const levels = inWords((about.levels ?? []).map(level => keyLabel(level.key)));
  if (about.view === "files") {
    if (about.phrase) return type + ", searching for “" + about.phrase + "”";
    if (about.filtered) return type + ", matching files";
  }
  switch (about.view) {
    case "sets": return `${type} in sets`;
    case "grouped": return `${type}, grouped by ${levels}`;
    // One level is made at a time. Those inside a branch are made when the user opens it.
    case "threaded": {
      const next = about.levels?.[about.path?.length ?? 0];
      return next ? `${type}, threaded by ${inWords([keyLabel(next.key)])}` : type;
    }
    case "counts": return `${type}, counted by ${inWords((about.dimensions ?? []).map(keyLabel))}`;
    default: return `${type}, sorted by ${inWords((about.sort?.length ? about.sort : [DEFAULT_SORT]).map(sortLabel))}`;
  }
}

const partName = ({ key, value, set_id }: ThreadPathSegment) => groupValueLabel(key, value, value ?? (set_id ? "Set " + set_id : "Unknown"));
/** The branch that a job makes: "alt.binaries.test › Alice". Null for a whole list. */
export const jobBranch = ({ about }: Pick<ListJobDto, "about">) => about.path?.length ? about.path.map(partName).join(" › ") : null;
/** What a job makes, where nothing else tells one branch from another. */
export const jobName = (job: Pick<ListJobDto, "about">) => { const branch = jobBranch(job); return jobTitle(job) + (branch ? " in " + branch : ""); };

/** Which files it is about: "alt.binaries.test · “harbour” · with filters". */
export function jobScope({ about }: Pick<ListJobDto, "about">, groupName: (id: DecimalId) => string | undefined): string {
  const { scope, phrase, within, filtered } = about;
  const place = scope.scope === "followed_groups" ? "All your groups" : scope.scope === "group" ? groupName(scope.value) ?? "One newsgroup"
    : scope.scope === "set" ? "One set" : "Several newsgroups";
  const branch = jobBranch({ about });
  return [about.path?.[0]?.key !== "group_name" && place, branch, phrase && `“${phrase}”`, within.length > 0 && "one part of the list", filtered && "with filters"].filter(Boolean).join(" · ");
}

/** Percent of the files that are read. The total can hold files that are left out, so only the end is 100. */
export const jobPercent = ({ done, total }: Pick<ListJobDto, "done" | "total">) => total ? Math.min(99, Math.floor(done / total * 100)) : null;
export const leftText = ({ secs_left }: Pick<ListJobDto, "secs_left">) => secs_left === null ? null : `about ${durationText(secs_left)} left`;
export function readText({ done, total }: Pick<ListJobDto, "done" | "total">) {
  return total ? `${shortCount(Math.min(done, total))} of ${shortCount(total)} files read` : `${plural(done, "file")} read so far`;
}
/** How far a job is, in a few words. */
const shortProgress = (job: ListJobDto) => typeof job.preparing === "number" ? `Preparing the catalog, ${job.preparing}%` : job.arranging ? "almost done" : [jobPercent(job) !== null && jobPercent(job) + "%", leftText(job)].filter(Boolean).join(", ");

/** The bar and the words under it, for a job that has not ended. */
export function JobProgress({ job, label }: { job: ListJobDto; label: string }) {
  const percent = jobPercent(job), state = job.state === "running" ? "active" : job.state === "paused" ? "paused" : "waiting";
  if (job.state === "waiting") return <><ProgressBar value={0} state="waiting" label={label} /><span className="progress-line"><span>Not started yet</span></span></>;
  if (typeof job.preparing === "number") return <><ProgressBar value={job.preparing} state={state} label={label} />
    <span className="progress-line"><span title="Lists are read from an index that the app makes once, also while no list waits for it. After that they open faster.">{job.state === "paused" && "Paused · "}{job.preparing}% · Preparing the catalog for fast lists</span></span></>;
  return <><ProgressBar value={job.arranging || percent === null ? undefined : percent} state={state} label={label} />
    <span className="progress-line">{job.arranging ? <span>All files read. Putting them in order…</span>
      : <><span>{job.state === "paused" && "Paused · "}{percent !== null && percent + "% · "}{readText(job)}</span>{job.state === "running" && leftText(job) && <span>{leftText(job)}</span>}</>}</span></>;
}

type ListsOnPage = Record<string, DecimalId | undefined>;
/** Tells the store which lists are on the page, by their names, each with its job until it is complete. */
export function useJobsOnPage(lists: ListsOnPage) {
  const { store } = useListJobs();
  const last = useRef<ListsOnPage>({});
  // An empty text stands for a list without a job.
  const now = JSON.stringify(lists, (_, value) => value === undefined ? "" : value);
  useEffect(() => {
    const lists = JSON.parse(now) as ListsOnPage;
    // The user sees a list that has become complete, so nothing has to say that it is ready.
    for (const [list, id] of Object.entries(last.current)) if (id && lists[list] === "") store.markSeen(id);
    last.current = lists;
    const leave = Object.values(lists).filter(id => id !== undefined && id !== "").map(id => store.show(id!));
    return () => { for (const one of leave) one(); };
  }, [store, now]);
}
export const useJobOnPage = (list: string, id: DecimalId | undefined) => useJobsOnPage({ [list]: id });

/**
 * What the job of the list on this page does: how far it is, or what it waits for. `onAgain` opens the list again after its
 * job was cancelled.
 */
export function ListJobNote({ id, onAgain, cancelled }: { id: DecimalId | undefined; cancelled?: boolean; onAgain: () => void }) {
  const jobs = useJobList(), job = useListJob(id);
  const { run, cancel, onShowAll } = useListJobs();
  const op = useOperation();
  const all = onShowAll && <button type="button" className="quiet-btn" onClick={onShowAll}><QueueIcon size={16} />All jobs</button>;
  const note = (icon: ReactNode, text: ReactNode, actions: ReactNode) => <section className="list-job-note" aria-label="This list" data-state={cancelled ? "cancelled" : job?.state}>
    <span className="job-kind-icon" aria-hidden="true">{icon}</span><div className="job-progress">{text}</div>
    <div className="job-actions">{actions}{all}</div>{op.error && <p role="alert">{op.error}</p>}</section>;
  const branch = job && jobBranch(job);
  if (cancelled || job?.state === "cancelled") return note(<BanIcon size={18} />, <><strong role="status">{branch ? `“${branch}” was cancelled` : "This list was cancelled"}</strong><span>Only its newest files are here.</span></>,
    <button type="button" className="primary-btn" onClick={onAgain}><RefreshIcon size={16} />Start again</button>);
  if (!job || job.state === "done" || job.state === "failed") return null;
  const stop = <button type="button" disabled={op.busy} onClick={() => void op.run(() => cancel(job.id))}><CloseIcon size={16} />Cancel</button>;
  if (job.state === "running") return note(<ClockIcon size={18} />, <>{branch && <strong>{branch}</strong>}<JobProgress job={job} label={branch ? `Progress of ${branch}` : "Progress of this list"} /></>, stop);
  const ahead = jobs?.jobs.filter(isActive) ?? [], first = ahead.find(other => other.state === "running" && other.id !== job.id), place = ahead.indexOf(job);
  return note(job.state === "paused" ? <PauseIcon size={18} /> : <ClockIcon size={18} />, <><strong role="status">{branch && `${branch}: `}{first ? `${branch ? "waiting" : "Waiting"} for “${jobName(first)}”` : `${branch ? "waiting" : "Waiting"} for its turn`}</strong>
    <span>{[first && shortProgress(first), place > 1 && `${plural(place - 1, "other list", "other lists")} before this one`,
      job.state === "paused" && jobPercent(job) !== null && `${jobPercent(job)}% of this one is done`].filter(Boolean).join(" · ")}</span></>,
    <><button type="button" className="primary-btn" title="The other list goes on after this one" disabled={op.busy} onClick={() => void op.run(() => run(job.id))}><ZapIcon size={16} />Make this one now</button>{stop}</>);
}

const CHOICES: Record<WhenAnotherStarts, string> = {
  finish: "Finish the first one, then make the new one", queue: "Make the new one, then finish the first one", cancel: "Make the new one, and cancel the first one",
};
/** What happens to a list that is being made when another one is opened. Shown on the Jobs screen and in Settings. */
export function WhenAnotherStartsSetting() {
  const now = useJobList(), { setWhenAnotherStarts, refresh } = useListJobs();
  const op = useOperation();
  useEffect(() => { if (!now) void refresh().catch(() => {}); }, [now, refresh]);
  return <div className="setting-row"><div><label htmlFor="when-another-starts">When you open another long list</label>
    <p id="when-another-starts-help">One list is made at a time. Going to another screen never stops it.</p>{op.error && <p role="alert">{op.error}</p>}</div>
    <select id="when-another-starts" aria-describedby="when-another-starts-help" disabled={!now || op.busy} value={now?.when_another_starts ?? "finish"}
      onChange={e => { const choice = e.target.value as WhenAnotherStarts; void op.run(() => setWhenAnotherStarts(choice)); }}>
      {Object.entries(CHOICES).map(([value, text]) => <option key={value} value={value}>{text}</option>)}</select></div>;
}
