import { useCallback, useEffect, useRef, useState } from "react";
import { ApiError, type ApiClient } from "../api";
import type { DecimalId, DownloadQueueDto, DurableJobDto, QueueHold } from "../contracts";
import { formatBytes } from "./format";
import type { CrawlSpeed } from "./crawlSpeed";

export type Section = "running" | "queued" | "paused" | "failed" | "finished" | "cancelled";
export const SECTIONS: readonly { section: Section; label: string }[] = [
  { section: "running", label: "Downloading" }, { section: "queued", label: "Up next" }, { section: "paused", label: "Paused" },
  { section: "failed", label: "Failed" }, { section: "finished", label: "Finished" }, { section: "cancelled", label: "Cancelled" },
];
export const sectionOf = ({ state }: DurableJobDto): Section => state === "succeeded" ? "finished" : state as Section;

// IDs are decimal strings and may exceed Number.MAX_SAFE_INTEGER.
const byId = (a: DurableJobDto, b: DurableJobDto) => a.job_id.length - b.job_id.length || (a.job_id < b.job_id ? -1 : a.job_id > b.job_id ? 1 : 0);
/** The order in which the server starts downloads. */
const byTurn = (a: DurableJobDto, b: DurableJobDto) =>
  (b.priority ?? 0) - (a.priority ?? 0) || (a.queue_rank ?? Number(a.job_id)) - (b.queue_rank ?? Number(b.job_id)) || byId(a, b);

export type Sections = Record<Section, DurableJobDto[]>;
/** What is open stands in the order in which it is downloaded. What has ended begins with the latest. */
export function inSections(jobs: readonly DurableJobDto[]): Sections {
  const all: Sections = { running: [], queued: [], paused: [], failed: [], finished: [], cancelled: [] };
  for (const job of jobs) all[sectionOf(job)]?.push(job);
  for (const section of ["running", "queued", "paused"] as const) all[section].sort(byTurn);
  for (const section of ["failed", "finished", "cancelled"] as const) all[section].sort((a, b) => b.updated_at_utc - a.updated_at_utc || byId(b, a));
  return all;
}

export interface Amount { done: number; total: number | null }
/** How far a download is. The list of jobs comes less often than the figures of the running ones. */
export function amountOf(job: DurableJobDto, queue: DownloadQueueDto | null): Amount {
  const figures = queue?.jobs[job.job_id];
  const live = figures && "bytes_done" in figures ? figures : undefined;
  const total = live?.bytes_total ?? job.progress_total;
  const done = Math.max(0, job.state === "running" && live ? live.bytes_done : job.progress_done);
  return { done, total: total && total > 0 ? Math.max(total, done) : null };
}

export interface Left { files: number; bytes: number; estimated: boolean; unknown: number }
/** What is still to come. The size of a file is only an estimate until its first part is there. */
export function leftToDownload({ running, queued }: Sections, queue: DownloadQueueDto | null): Left {
  const left: Left = { files: running.length + queued.length, bytes: 0, estimated: false, unknown: 0 };
  for (const job of [...running, ...queued]) {
    const { done, total } = amountOf(job, queue);
    if (total === null) left.unknown++;
    else left.bytes += total - done;
    if (!done) left.estimated = true;
  }
  return left;
}
export const leftText = ({ bytes, estimated, unknown }: Left) =>
  bytes > 0 ? (unknown ? "at least " : estimated ? "~" : "") + formatBytes(bytes) : unknown ? "Size unknown" : formatBytes(0);

/** Seconds until this many bytes are there. Null when that cannot be said. */
export const secondsFor = (bytes: number, rate: number | null | undefined) => rate && rate > 0 ? bytes / rate : null;
/** A time with as much detail as an estimate deserves. */
export function durationText(seconds: number): string {
  if (seconds < 60) return `${Math.max(1, Math.round(seconds))} s`;
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) return `${minutes} min`;
  if (minutes < 24 * 60) return `${Math.floor(minutes / 60)} h${minutes % 60 ? ` ${minutes % 60} min` : ""}`;
  const hours = Math.round(minutes / 60);
  return hours < 24 * 14 ? `${Math.floor(hours / 24)} d${hours % 24 ? ` ${hours % 24} h` : ""}` : "more than 2 weeks";
}
export const rateText = (rate: number) => formatBytes(rate) + "/s";

/** The speed of all running downloads, and how long the rest takes. Empty while there is nothing to say. */
export function paceText(jobs: readonly DurableJobDto[], queue: DownloadQueueDto | null): string {
  const sections = queue ? inSections(jobs) : null;
  if (!queue?.bytes_per_sec || !sections?.running.length) return "";
  const left = leftToDownload(sections, queue), seconds = left.unknown ? null : secondsFor(left.bytes, queue.bytes_per_sec);
  return rateText(queue.bytes_per_sec) + (seconds !== null ? ` · ${durationText(seconds)} left` : "");
}

/** The speeds before, for the small line. */
export const speedPoints = ({ history }: DownloadQueueDto): CrawlSpeed["points"] =>
  history.map((rate, index) => ({ x: history.length > 1 ? index / (history.length - 1) : 1, rate }));

/** Why nothing is downloaded, and what helps. */
export function holdText(hold: QueueHold, until: number | null): string {
  switch (hold) {
    case "offline": return "Offline mode is on. Turn it off in the bottom bar to download.";
    case "pause_all": return "“Pause all” is on. Turn it off in the bottom bar to download.";
    case "paused": return until ? `The queue is paused until ${new Date(until * 1000).toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" })}. Then it goes on by itself.` : "The queue is paused.";
    case "quiet_hours": return "Quiet hours hold the queue. It goes on by itself when they end.";
    case "catalog": return "Downloads wait while the catalog is being compacted. They go on by themselves.";
    case "no_provider": return "No provider is turned on for downloads. Check your providers in Settings.";
    case "unreachable": return "No provider can be reached. Downloads go on by themselves once one answers.";
  }
}

/** Where a waiting download goes when it moves up or down by one. Null at the end of the list. */
export function neighbour(queued: readonly DurableJobDto[], id: DecimalId, way: "up" | "down"): "last" | { before: DecimalId } | null {
  const at = queued.findIndex(job => job.job_id === id);
  if (at < 0 || (way === "up" ? at === 0 : at === queued.length - 1)) return null;
  const next = queued[way === "up" ? at - 1 : at + 2];
  return next ? { before: next.job_id } : "last";
}

/** How often the figures are read: on the queue's own page, elsewhere, and there while nothing runs. */
const HERE_MS = 1000, ELSEWHERE_MS = 2500, IDLE_MS = 3000;

export interface QueueFigures {
  queue: DownloadQueueDto | null;
  /** Shows the answer to a changed setting at once. */
  setQueue: (queue: DownloadQueueDto) => void;
  refresh: () => void;
}
export const NO_FIGURES: QueueFigures = { queue: null, setQueue: () => {}, refresh: () => {} };

/** Follows the speed and the settings of the queue, on its page and wherever a download runs. */
export function useDownloadQueue(client: ApiClient, running: boolean, here: boolean): QueueFigures {
  const [queue, setQueue] = useState<DownloadQueueDto | null>(null);
  const read = useRef(() => {});
  /** A changed setting makes an answer that is still under way too old. */
  const changes = useRef(0);
  useEffect(() => {
    if (!(running || here) || typeof client.getDownloadQueue !== "function") { setQueue(null); return; }
    let alive = true, timer = 0;
    async function look() {
      window.clearTimeout(timer);
      if (document.hidden) return;
      const version = changes.current;
      try {
        const answer = await client.getDownloadQueue();
        if (alive && version === changes.current && Array.isArray(answer.history)) setQueue(answer);
      } catch (err) {
        if (!alive || (err instanceof ApiError && err.status === 401)) return;
        setQueue(null);
      }
      window.clearTimeout(timer);
      if (alive) timer = window.setTimeout(look, !running ? IDLE_MS : here ? HERE_MS : ELSEWHERE_MS);
    }
    read.current = () => void look();
    const visible = () => { if (!document.hidden) void look(); };
    document.addEventListener("visibilitychange", visible);
    void look();
    return () => {
      alive = false;
      read.current = () => {};
      window.clearTimeout(timer);
      document.removeEventListener("visibilitychange", visible);
    };
  }, [client, running, here]);
  const change = useCallback((next: DownloadQueueDto) => { changes.current++; setQueue(next); }, []);
  const refresh = useCallback(() => read.current(), []);
  return { queue, setQueue: change, refresh };
}
