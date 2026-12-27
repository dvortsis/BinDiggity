import { useEffect, useRef, type CSSProperties } from "react";
import type { JobState } from "../contracts";

/** Only `active` moves. The others stand still, and each one looks different without its color. */
export type ProgressState = "active" | "waiting" | "paused" | "stopped" | "stalled" | "failed" | "done";

const JOB_STATES: Record<JobState, ProgressState> = {
  running: "active", queued: "waiting", paused: "paused", failed: "failed", cancelled: "stopped", succeeded: "done",
};
export const progressOf = (state: JobState): ProgressState => JOB_STATES[state] ?? "waiting";

let watcher: IntersectionObserver | null = null;
/** A bar that is scrolled out of view stands still, so that a long list costs nothing. */
function watch(bar: HTMLElement) {
  if (typeof IntersectionObserver === "undefined") return;
  watcher ??= new IntersectionObserver(entries => {
    for (const { target, isIntersecting } of entries) target.toggleAttribute("data-away", !isIntersecting);
  });
  watcher.observe(bar);
  return () => watcher!.unobserve(bar);
}

/** How far some work is. `value` is left out while nobody knows how much there is to do. */
export function ProgressBar({ value, max = 100, state = "active", label }: {
  value?: number; max?: number; state?: ProgressState; label: string;
}) {
  const bar = useRef<HTMLSpanElement>(null);
  const moving = state === "active";
  useEffect(() => { if (moving) return watch(bar.current!); }, [moving]);
  const share = value === undefined || !max ? 0 : Math.max(0, Math.min(1, value / max));
  return <span className="progress" ref={bar} data-state={state} style={{ "--done": share * 100 + "%" } as CSSProperties}>
    <progress value={value} max={max} aria-label={label} />{value !== undefined && <span className="progress-fill" data-empty={!share || undefined} aria-hidden="true" />}</span>;
}
