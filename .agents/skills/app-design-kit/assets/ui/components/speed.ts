import { useEffect, useRef, useState } from "react";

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
/** Progress usually comes about once a second. Without news for this long, the time is noted. */
const STILL_MS = 4_000;
/** Work often arrives in large pieces. A pause that is this much longer than those before it is a real one. */
const LONG_PAUSE = 2.5, SHORTEST_PAUSE_MS = 5_000, LONGEST_PAUSE_MS = 20_000;

interface Sample { at: number; read: number }

export interface Speed {
  /** Units a second now. Null until it is measured. */
  now: number | null;
  /** The speeds before, with their place between 0, the start of the span, and 1, now. */
  points: readonly { x: number; rate: number }[];
}
export const NO_SPEED: Speed = { now: null, points: [] };

/** When work arrived, and how long a pause between them is still an ordinary one. */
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
export function speedOf(samples: readonly Sample[]): Speed {
  const first = samples[0], last = samples.at(-1);
  if (!first || !last || last.at - first.at < SHORTEST_MS) return NO_SPEED;
  const { at: known, usual, longest } = arrivals(samples);
  /** The amount done up to a moment, or null while it stood still. */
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

/**
 * The speed of some work, measured from a counter that only goes up, such as bytes or records done. Null stops the measurement.
 * Pass `now` when the page is told at which moment the counter was read.
 */
export function useSpeed(done: number | null, now = performance.now()): Speed {
  const samples = useRef<readonly Sample[]>([]);
  const shown = useRef(-1);
  const [speed, setSpeed] = useState(NO_SPEED);
  useEffect(() => {
    if (done === null) { samples.current = []; shown.current = -1; setSpeed(NO_SPEED); return; }
    const last = samples.current.at(-1);
    if (last && done < last.read) samples.current = [];
    else if (last && done === last.read && now - last.at < STILL_MS) return;
    const all = [...samples.current, { at: now, read: done }];
    // One sample from before the span is kept, to measure from.
    const first = all.findIndex(sample => sample.at > now - SPEED_SPAN_MS - LEAD_MS);
    samples.current = all.slice(Math.max(0, first - 1));
    // One step at a time, however often the counter is read.
    const step = Math.floor(now / STEP_MS);
    if (step === shown.current) return;
    shown.current = step;
    setSpeed(speedOf(samples.current));
  });
  return speed;
}

/** Three digits are enough. More of them would only flicker. */
export const steadyNumber = (rate: number) => Math.round(rate).toLocaleString(undefined, { maximumSignificantDigits: 3 });
