import { useCallback, useEffect, useRef } from "react";

/** The catalog reports a change every few seconds during a crawl. */
const MIN_SPACING_MS = 2000;
const FIRST_REPEAT_MS = 3000;
const MAX_REPEATS = 6;

/**
 * Runs `read` after each `request`, one at a time, for at most a tenth of the time, and not while the
 * window is hidden or `active` is false. `read` returns false when the server's answer is not up to
 * date yet or could not be used. It is then repeated a few times, further apart each time. "soon" means
 * that the server is still making the answer, so `read` is repeated until it is there.
 */
export function useLiveRefresh(read: () => Promise<boolean | "soon">, active: boolean): { request: () => void; now: () => void } {
  const state = useRef({ mounted: true, wanted: false, busy: false, hurry: false, notBefore: 0, repeats: 0, timer: undefined as number | undefined });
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
      const settled = await latest.current.read().catch(() => false);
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
  const now = useCallback(() => { state.current.notBefore = 0; state.current.hurry = true; request(); }, [request]);
  useEffect(schedule, [schedule, active]);
  useEffect(() => {
    const s = state.current;
    s.mounted = true;
    document.addEventListener("visibilitychange", schedule);
    return () => { s.mounted = false; window.clearTimeout(s.timer); document.removeEventListener("visibilitychange", schedule); };
  }, [schedule]);
  return { request, now };
}
