import { createContext, useEffect, useRef, useState } from "react";
import type { DurableJobDto, GroupScheduleDto } from "../contracts";
import type { SourceReach } from "./CrawlRefresh";
import { isRecrawl } from "./crawlProgress";
import { NO_TRACK, trackCrawls, type SpeedTrack } from "./crawlSpeed";
import { crawlOf } from "./groupCrawlState";

/** Headers a second of the crawls of each numbering, which is one newsgroup at one account. */
export type CrawlPace = ReadonlyMap<string, number>;

/** A shorter measurement would jump from one estimate to the next. */
const MEASURED_MS = 10_000;
/** The estimates are worked out again this often. */
const STEP_MS = 5_000;

const paceKey = (job: DurableJobDto) => crawlOf(job).epoch_id ?? "job " + job.job_id;

/** The speed over all that is known, up to two minutes. It is steadier than the speed of this moment. */
export function averagePace({ samples }: SpeedTrack): number | null {
  const first = samples[0], last = samples.at(-1);
  return first && last && last.at - first.at >= MEASURED_MS ? (last.read - first.read) / (last.at - first.at) * 1000 : null;
}

/** Measures each newsgroup on its own. One that pauses between two crawls keeps its last speed. */
export function useCrawlPace(jobs: readonly DurableJobDto[] | null): CrawlPace {
  const tracks = useRef(new Map<string, SpeedTrack>());
  const step = useRef(-1);
  const [pace, setPace] = useState<CrawlPace>(new Map());
  useEffect(() => {
    if (!jobs) return;
    const now = performance.now();
    const crawls = new Map<string, DurableJobDto[]>([...tracks.current.keys()].map(key => [key, []]));
    for (const job of jobs) {
      if (job.kind !== "header_crawl") continue;
      const key = paceKey(job), own = crawls.get(key);
      if (own) own.push(job); else if (job.state === "running") crawls.set(key, [job]);
    }
    // Counted like the total of the crawl, so with the headers that the provider lacks.
    for (const [key, own] of crawls) tracks.current.set(key, trackCrawls(tracks.current.get(key) ?? NO_TRACK, own, now, job => job.progress_done));
    const at = Math.floor(now / STEP_MS);
    if (at === step.current) return;
    step.current = at;
    setPace(before => {
      const next = new Map(before);
      for (const [key, track] of tracks.current) { const rate = averagePace(track); if (rate !== null) next.set(key, rate); }
      return next.size === before.size && [...next].every(([key, rate]) => before.get(key) === rate) ? before : next;
    });
  }, [jobs]);
  return pace;
}
export const CrawlPaceContext = createContext<CrawlPace>(new Map());

/** Seconds, `measuring` until the speed is known, or null when nothing is on its way to the end. */
export type TimeLeft = number | "measuring" | null;

const seconds = (left: number, rate: number | undefined): TimeLeft => left <= 0 ? 0 : rate ? left / rate : rate === 0 ? null : "measuring";

/** Until the crawls that go on now are over. Those of several accounts run side by side, so the longest one counts. */
export function crawlLeft(jobs: readonly DurableJobDto[], pace: CrawlPace): TimeLeft {
  const running = jobs.filter(job => job.kind === "header_crawl" && job.state === "running");
  if (!running.length) return null;
  const each = running.map(job => job.progress_total ? seconds(job.progress_total - job.progress_done, pace.get(paceKey(job))) : "measuring" as const);
  if (each.includes("measuring")) return "measuring";
  return each.includes(null) ? null : Math.max(...each as number[]);
}

/** Until one account has read the whole newsgroup, at the speed of its crawl. `total` stands in until a crawl has counted. */
export function reachLeft(reach: SourceReach, plan: GroupScheduleDto, jobs: readonly DurableJobDto[], pace: CrawlPace, active: boolean, total: number | null): TimeLeft {
  if (reach.state === "all" || reach.state === "limit" || !active) return null;
  const epoch = plan.sources.find(source => source.endpoint_id === reach.endpoint_id)?.epoch_id;
  if (!epoch || !(plan.started || plan.effective.read_older)) return null;
  const running = jobs.filter(job => job.kind === "header_crawl" && job.state === "running" && !isRecrawl(job) && crawlOf(job).epoch_id === epoch);
  const articles = reach.articles ?? (running.length ? total : null);
  if (articles === null || (!running.length && !pace.has(epoch))) return null;
  // What is covered is written down when a crawl ends, so what this one has read comes on top.
  return seconds(articles - reach.covered - running.reduce((sum, job) => sum + job.progress_done, 0), pace.get(epoch));
}

/** The whole newsgroup is read as soon as one account has read it. */
export function newsgroupLeft(each: readonly TimeLeft[]): TimeLeft {
  const known = each.filter(left => typeof left === "number");
  return known.length ? Math.min(...known) : each.includes("measuring") ? "measuring" : null;
}

const HOUR = 3_600, DAY = 24 * HOUR;
/** A time in the few letters that a column has, and with as much detail as an estimate deserves. */
export function shortDuration(seconds: number): string {
  const minutes = Math.round(seconds / 60);
  if (minutes < 1) return "1 min";
  if (minutes < 60) return `${minutes} min`;
  if (seconds < 10 * HOUR) return `${Math.floor(minutes / 60)} h${minutes % 60 ? ` ${minutes % 60} min` : ""}`;
  const hours = Math.round(seconds / HOUR);
  if (hours < 48) return `${hours} h`;
  if (seconds < 10 * DAY) return `${Math.floor(hours / 24)} d${hours % 24 ? ` ${hours % 24} h` : ""}`;
  const days = Math.round(seconds / DAY);
  if (days < 60) return `${days} days`;
  return days < 730 ? `${Math.round(days / 30.4)} months` : "years";
}
