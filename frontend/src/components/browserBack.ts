import { useEffect, useRef } from "react";

const depthOf = (state: unknown) => {
  const depth = state && typeof state === "object" && "opened" in state ? state.opened : 0;
  return typeof depth === "number" ? depth : 0;
};

/**
 * Lets the Back button and the back gesture of the browser close the pages that are open on top of the first one. `depth` is
 * how many there are. `onBack` closes them down to a number, or returns false when it closed something else instead.
 */
export function useBrowserBack(depth: number, onBack: (depth: number) => boolean) {
  const latest = useRef({ depth, onBack });
  latest.current = { depth, onBack };
  /** The depth that the browser's history is at. */
  const reached = useRef(0);
  useEffect(() => {
    const from = reached.current;
    reached.current = depth;
    for (let next = from + 1; next <= depth; next++) window.history.pushState({ opened: next }, "");
    // The page was closed in another way, so its entry goes too.
    if (depth < from) window.history.go(depth - from);
  }, [depth]);
  useEffect(() => {
    function moved(event: PopStateEvent) {
      const { depth, onBack } = latest.current, to = depthOf(event.state);
      if (to === depth) return;
      // What was closed is not opened again by going forward.
      if (to > depth) { window.history.go(depth - to); return; }
      reached.current = to;
      if (!onBack(to)) { reached.current = depth; for (let next = to + 1; next <= depth; next++) window.history.pushState({ opened: next }, ""); }
    }
    window.addEventListener("popstate", moved);
    return () => window.removeEventListener("popstate", moved);
  }, []);
}
