import { createContext, useEffect, useRef, useState } from "react";
import type { DurableJobDto } from "../contracts";
import { headersRead } from "./crawlProgress";

/** What the sparkline shows. */
export const SPEED_SPAN_MS = 120_000;
/** Headers are stored in large pieces, so a speed is the average of this long. */
const WINDOW_MS = 10_000;
/** Less than this says nothing about the speed. */
const SHORTEST_MS = 2_000;
const STEP_MS = 3_000;
/** The server writes the progress about once a second. Without news for this long, a crawl stands still. */
const STILL_MS = 4_000;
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
export function trackCrawls(track: SpeedTrack, jobs: readonly DurableJobDto[], now: number): SpeedTrack {
  const running = new Map<string, number>();
  let more = 0;
  for (const job of jobs) {
    const before = track.running.get(job.job_id);
    if (job.kind !== "header_crawl" || (job.state !== "running" && before === undefined)) continue;
    const read = headersRead(job);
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
  const first = samples.findIndex(sample => sample.at > now - SPEED_SPAN_MS - WINDOW_MS);
  return { running, samples: samples.slice(Math.max(0, first - 1)) };
}

export interface CrawlSpeed {
  /** Headers a second now. Null until it is measured. */
  now: number | null;
  /** The speeds before, with their place between 0, the start of the span, and 1, now. */
  points: readonly { x: number; rate: number }[];
}
export const NO_SPEED: CrawlSpeed = { now: null, points: [] };

export function crawlSpeed({ samples }: SpeedTrack): CrawlSpeed {
  const first = samples[0], last = samples.at(-1);
  if (!first || !last || last.at - first.at < SHORTEST_MS) return NO_SPEED;
  const readAt = (at: number) => {
    const next = samples.findIndex(sample => sample.at >= at);
    if (next <= 0) return samples[Math.max(0, next)].read;
    const a = samples[next - 1], b = samples[next];
    return a.read + (b.read - a.read) * (at - a.at) / (b.at - a.at);
  };
  const rateAt = (at: number) => {
    const from = Math.max(first.at, at - WINDOW_MS);
    return (readAt(at) - readAt(from)) / (at - from) * 1000;
  };
  const start = Math.max(first.at + SHORTEST_MS, last.at - SPEED_SPAN_MS);
  const times: number[] = [];
  // Fixed moments, so that the line moves on without changing its shape.
  for (let at = Math.ceil(start / STEP_MS) * STEP_MS; at < last.at; at += STEP_MS) times.push(at);
  times.push(last.at);
  const points = times.map(at => ({ x: 1 - (last.at - at) / SPEED_SPAN_MS, rate: rateAt(at) }));
  return { now: points.at(-1)!.rate, points };
}

/** The speed of all running crawls together, measured from the jobs as they come in. */
export function useCrawlSpeed(jobs: readonly DurableJobDto[] | null): CrawlSpeed {
  const track = useRef(NO_TRACK);
  const [speed, setSpeed] = useState(NO_SPEED);
  useEffect(() => {
    if (!jobs) return;
    const next = trackCrawls(track.current, jobs, performance.now());
    if (next === track.current) return;
    track.current = next;
    setSpeed(crawlSpeed(next));
  }, [jobs]);
  return speed;
}

/** The speed that the top bar measures. A page that shows it too goes on from there, instead of measuring from the start. */
export const CrawlSpeedContext = createContext<CrawlSpeed>(NO_SPEED);

/** Three digits are enough. More of them would only flicker. */
export const headersPerSecond = (rate: number) => Math.round(rate).toLocaleString(undefined, { maximumSignificantDigits: 3 });
export const speedText = (rate: number) => `${headersPerSecond(rate)} headers/s`;
