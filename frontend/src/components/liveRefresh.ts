import { useCallback, useEffect, useRef } from "react";
import { useRefreshable } from "./viewRefresh";

/** The catalog reports a change every few seconds during a crawl. */
const MIN_SPACING_MS = 2000;
const FIRST_REPEAT_MS = 3000;
const MAX_REPEATS = 6;

/**
 * Runs `read` after each `request`, one at a time, for at most a tenth of the time, and not while the
 * window is hidden or `active` is false. `read` returns false when the server's answer is not up to
 * date yet or could not be used. It is then repeated a few times, further apart each time. "soon" means
 * that the server is still making the answer, so `read` is repeated until it is there. The page's Refresh
 * calls `now`, whose promise ends with the next read and passes on its failure.
 */
export function useLiveRefresh(read: () => Promise<boolean | "soon">, active: boolean): { request: () => void; now: () => Promise<void> } {
  const state = useRef({ mounted: true, wanted: false, busy: false, hurry: false, notBefore: 0, repeats: 0, timer: undefined as number | undefined,
    waiting: [] as { resolve: () => void; reject: (reason: unknown) => void }[] });
  const latest = useRef({ read, active });
  latest.current = { read, active };
  const schedule = useCallback(() => {
    const s = state.current;
    window.clearTimeout(s.timer);
    if (!s.mounted || !s.wanted || s.busy || !latest.current.active || document.hidden) return;
    s.timer = window.setTimeout(async () => {
      s.wanted = s.hurry = false;
      s.busy = true;
      const started = performance.now();
      const waiting = s.waiting.splice(0);
      const settled = await latest.current.read().then(result => { for (const { resolve } of waiting) resolve(); return result; },
        (reason: unknown) => { for (const { reject } of waiting) reject(reason); return false; });
      const cost = performance.now() - started;
      s.busy = false;
      let spacing = Math.max(MIN_SPACING_MS, cost * 10);
      if (settled === "soon") {
        spacing = Math.max(MIN_SPACING_MS, cost);
        s.wanted = true;
      } else if (!settled && !s.wanted && s.repeats < MAX_REPEATS) {
        spacing = Math.max(spacing, FIRST_REPEAT_MS * 2 ** s.repeats++);
        s.wanted = true;
      }
      s.notBefore = s.hurry ? 0 : performance.now() + spacing;
      schedule();
    }, Math.max(0, s.notBefore - performance.now()));
  }, []);
  const request = useCallback(() => {
    state.current.wanted = true;
    state.current.repeats = 0;
    schedule();
  }, [schedule]);
  const now = useCallback(() => {
    state.current.notBefore = 0; state.current.hurry = true;
    const done = new Promise<void>((resolve, reject) => { state.current.waiting.push({ resolve, reject }); });
    // Most callers do not wait, and the list itself tells what went wrong.
    done.catch(() => {});
    request();
    return done;
  }, [request]);
  useRefreshable("list", now, active);
  /** Nobody waits for a read that may not come. */
  const release = useCallback(() => { for (const { resolve } of state.current.waiting.splice(0)) resolve(); }, []);
  useEffect(() => { if (active) schedule(); else release(); }, [schedule, release, active]);
  useEffect(() => {
    const s = state.current;
    s.mounted = true;
    document.addEventListener("visibilitychange", schedule);
    return () => { s.mounted = false; window.clearTimeout(s.timer); release(); document.removeEventListener("visibilitychange", schedule); };
  }, [schedule, release]);
  return { request, now };
}
