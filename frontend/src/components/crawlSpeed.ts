import { createContext, useEffect, useRef, useState } from "react";
import type { DurableJobDto } from "../contracts";
import { headersRead } from "./crawlProgress";

/** What the sparkline shows. */
export const SPEED_SPAN_MS = 120_000;
/** The line has a point for each of these steps, and moves on by one step at a time. */
const STEP_MS = 2_000;
/** How long a change of the speed takes to show for the most part. Shorter ones are only the size of the pieces that are stored. */
const SMOOTH_MS = 8_000;
/** Read before the span, so that its first points are smooth too. */
const LEAD_MS = 10_000;
/** Less than this says nothing about the speed. */
const SHORTEST_MS = 2_000;
/** The server writes the progress about once a second. Without news for this long, the time is noted. */
const STILL_MS = 4_000;
/** Headers are stored in large pieces. A pause that is this much longer than those before it is a real one. */
const LONG_PAUSE = 2.5, SHORTEST_PAUSE_MS = 5_000, LONGEST_PAUSE_MS = 20_000;
/** One crawl often follows another. After a longer break the measurement begins again. */
const BREAK_MS = 10_000;

interface Sample { at: number; read: number }
export interface SpeedTrack {
  /** Headers read by each running crawl, by job. */
  running: ReadonlyMap<string, number>;
  /** Headers read by all crawls together since the measurement began, oldest first. */
  samples: readonly Sample[];
}
export const NO_TRACK: SpeedTrack = { running: new Map(), samples: [] };

/** Takes in the latest list of jobs. Returns the same track when it tells nothing new. */
export function trackCrawls(track: SpeedTrack, jobs: readonly DurableJobDto[], now: number, readBy = headersRead): SpeedTrack {
  const running = new Map<string, number>();
  let more = 0;
  for (const job of jobs) {
    const before = track.running.get(job.job_id);
    if (job.kind !== "header_crawl" || (job.state !== "running" && before === undefined)) continue;
    const read = readBy(job);
    // A crawl that is seen for the first time may have read these headers before a break.
    more += Math.max(0, read - (before ?? read));
    if (job.state === "running") running.set(job.job_id, read);
  }
  const last = track.samples.at(-1);
  if (!running.size && !track.running.size) return track;
  if (!last || (!track.running.size && now - last.at > BREAK_MS)) return { running, samples: [{ at: now, read: 0 }] };
  const sameCrawls = running.size === track.running.size && [...running.keys()].every(id => track.running.has(id));
  if (!more && now - last.at < STILL_MS) return sameCrawls ? track : { running, samples: track.samples };
  const samples = [...track.samples, { at: now, read: last.read + more }];
  // One sample from before the span is kept, to measure from.
  const first = samples.findIndex(sample => sample.at > now - SPEED_SPAN_MS - LEAD_MS);
  return { running, samples: samples.slice(Math.max(0, first - 1)) };
}

export interface CrawlSpeed {
  /** Headers a second now. Null until it is measured. */
  now: number | null;
  /** The speeds before, with their place between 0, the start of the span, and 1, now. */
  points: readonly { x: number; rate: number }[];
}
export const NO_SPEED: CrawlSpeed = { now: null, points: [] };

/** When headers arrived, and how long a pause between them is still an ordinary one. */
function arrivals(samples: readonly Sample[]) {
  const at = samples.filter((sample, i) => !i || sample.read > samples[i - 1].read);
  const gaps = at.slice(1).map((sample, i) => sample.at - at[i].at).sort((a, b) => a - b);
  const usual = gaps[gaps.length >> 1] ?? 0;
  return { at, usual, longest: Math.max(SHORTEST_PAUSE_MS, Math.min(LONGEST_PAUSE_MS, usual * LONG_PAUSE)) };
}

/**
 * The speed at fixed moments, so that the line moves on without changing its shape. Each point leans on the ones before it,
 * which evens out the large pieces. A real pause is not evened out: the speed is zero at once, and starts anew after it.
 */
export function crawlSpeed({ samples }: SpeedTrack): CrawlSpeed {
  const first = samples[0], last = samples.at(-1);
  if (!first || !last || last.at - first.at < SHORTEST_MS) return NO_SPEED;
  const { at: known, usual, longest } = arrivals(samples);
  /** The headers read up to a moment, or null while it stood still. */
  const readAt = (at: number): { read: number; still: boolean } => {
    const next = known.findIndex(sample => sample.at >= at);
    if (next === 0) return { read: known[0].read, still: false };
    const before = known.at(next < 0 ? -1 : next - 1)!;
    if (next < 0) {
      // Nothing arrived since then. A short time without news is no slowdown yet.
      const pause = last.at - before.at;
      return { read: before.read, still: pause > longest };
    }
    const after = known[next], pause = after.at - before.at;
    const from = pause > longest ? after.at - Math.max(usual, STEP_MS) : before.at;
    return at < from ? { read: before.read, still: true } : { read: before.read + (after.read - before.read) * (at - from) / (after.at - from), still: false };
  };
  const end = Math.floor(last.at / STEP_MS) * STEP_MS;
  const points: { x: number; rate: number }[] = [];
  const share = 1 - Math.exp(-STEP_MS / SMOOTH_MS);
  let rate: number | null = null;
  for (let at = Math.ceil(first.at / STEP_MS) * STEP_MS; at <= end; at += STEP_MS) {
    const from = Math.max(first.at, at - STEP_MS);
    if (at <= from) continue;
    const now = readAt(at);
    if (now.still) rate = 0;
    else if (at <= known.at(-1)!.at) {
      const measured = (now.read - readAt(from).read) / (at - from) * 1000;
      rate = rate ? rate + (measured - rate) * share : measured;
    }
    if (rate !== null && at >= end - SPEED_SPAN_MS) points.push({ x: 1 - (end - at) / SPEED_SPAN_MS, rate });
  }
  return { now: points.at(-1)?.rate ?? null, points };
}

/** The speed of all running crawls together, measured from the jobs as they come in. */
export function useCrawlSpeed(jobs: readonly DurableJobDto[] | null): CrawlSpeed {
  const track = useRef(NO_TRACK);
  const shown = useRef(-1);
  const [speed, setSpeed] = useState(NO_SPEED);
  useEffect(() => {
    if (!jobs) return;
    const next = trackCrawls(track.current, jobs, performance.now());
    if (next === track.current) return;
    track.current = next;
    // One step at a time, however often the list of jobs is read.
    const step = Math.floor((next.samples.at(-1)?.at ?? 0) / STEP_MS);
    if (step === shown.current) return;
    shown.current = step;
    setSpeed(crawlSpeed(next));
  }, [jobs]);
  return speed;
}

/** The speed that the top bar measures. A page that shows it too goes on from there, instead of measuring from the start. */
export const CrawlSpeedContext = createContext<CrawlSpeed>(NO_SPEED);

/** Three digits are enough. More of them would only flicker. */
export const headersPerSecond = (rate: number) => Math.round(rate).toLocaleString(undefined, { maximumSignificantDigits: 3 });
export const speedText = (rate: number) => `${headersPerSecond(rate)} headers/s`;
