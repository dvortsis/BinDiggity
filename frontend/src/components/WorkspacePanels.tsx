import { useCallback, useEffect, useId, useRef, useState, type ReactNode, type SetStateAction } from "react";
import { errorText } from "../api";
import { ignoreKey } from "./interaction";
import { Skeleton } from "./Skeleton";
import { useRefreshable } from "./viewRefresh";

// Check collection envelopes before treating a successful transport response as inventory.
export async function inventoryResponse<T>(request: Promise<T>, ...keys: (keyof T)[]): Promise<T> {
  const value = await request;
  for (const key of keys) {
    if (!Array.isArray(value?.[key])) throw new Error("Invalid inventory response for " + String(key) + ".");
  }
  return value;
}

// A failed refresh preserves the last confirmed value. Older reads never replace newer ones.
export function useResource<T>(read: () => Promise<T>, enabled = true) {
  const currentRead = useRef(read);
  currentRead.current = read;
  /** Every read has a number. Answers up to `shown` are too old. */
  const newest = useRef(0);
  const shown = useRef(0);
  const reading = useRef(0);
  const visits = useRef(0);
  const queued = useRef<Promise<void> | null>(null);
  const lastEnd = useRef<Promise<void>>(Promise.resolve());
  const [data, setRead] = useState<T | null>(null);
  const [error, setError] = useState("");
  const [pending, setPending] = useState(false);
  const readNow = useCallback(async () => {
    const version = ++newest.current;
    reading.current++;
    setPending(true);
    try {
      const result = await currentRead.current();
      // An answer counts even when a later read is under way. If each of them had to wait for the
      // next one, a slow answer would never be shown.
      if (version > shown.current) {
        shown.current = version;
        setRead(result);
        setError("");
      }
    } catch (err) {
      if (newest.current === version) setError(errorText(err, "Could not load this inventory."));
    } finally {
      reading.current--;
      if (newest.current === version) setPending(false);
    }
  }, []);
  /** Reads again. No more than two reads are under way, because the browser has few connections: those who ask meanwhile share the one after them. */
  const refresh = useCallback(() => {
    if (queued.current) return queued.current;
    if (reading.current < 2) return lastEnd.current = readNow();
    const visit = visits.current;
    return queued.current = lastEnd.current.then(() => {
      queued.current = null;
      // Whoever left does not need it any more.
      return visits.current === visit ? lastEnd.current = readNow() : undefined;
    });
  }, [readNow]);
  useRefreshable("resource", refresh, enabled);
  /** Drops the answers of all reads that are under way. */
  const outdate = useCallback(() => { shown.current = ++newest.current; }, []);
  useEffect(() => {
    if (enabled) void refresh();
    else setPending(false);
    return () => { visits.current++; outdate(); };
  }, [enabled, refresh, outdate]);
  /** Shows what a change answered. A reading that began before the change is older, and is dropped. */
  const setData = useCallback((value: SetStateAction<T | null>) => {
    outdate();
    setPending(false);
    setRead(value);
  }, [outdate]);
  return { data, error, pending, stale: data !== null && Boolean(error), refresh, setData };
}

export function ReadStatus({ error, retry, loading, stale = false, pending }: {
  error: string; retry: () => void; loading: boolean; stale?: boolean; pending?: boolean;
}) {
  // Legacy callers use loading to mean that no snapshot exists. A resource
  // supplies pending separately, including during retries with retained data.
  if (error) return <div role="alert">{error} {stale ? "Showing the last successful reading." : "No reading is available."}
    {" "}<button type="button" onClick={retry} disabled={pending ?? loading}>Retry</button></div>;
  return loading ? <Skeleton label="Loading." /> : null;
}

export function SectionTabs<T extends string>({ label, tabs, value, change, children, labels, icons, vertical = false }: {
  label: string; tabs: readonly T[]; value: T; change: (value: T) => void; children: ReactNode;
  labels?: Partial<Record<T, ReactNode>>; icons?: Partial<Record<T, ReactNode>>; vertical?: boolean;
}) {
  const id = useId();
  return <div className="workspace-section" data-orientation={vertical ? "vertical" : undefined}>
    <div className="tablist section-tabs" role="tablist" aria-label={label} aria-orientation={vertical ? "vertical" : undefined}>
      {tabs.map((tab, i) => <button type="button" key={tab} id={id + i} role="tab" aria-selected={tab === value}
        tabIndex={tab === value ? 0 : -1} aria-controls={id + "-panel"} onClick={() => change(tab)}
        onKeyDown={e => {
          if (ignoreKey(e.nativeEvent) || e.ctrlKey || e.shiftKey || e.altKey) return;
          const keys: Record<string, number> = vertical ? { ArrowUp: i - 1, ArrowDown: i + 1, Home: 0, End: tabs.length - 1 }
            : { ArrowLeft: i - 1, ArrowRight: i + 1, Home: 0, End: tabs.length - 1 };
          const index = keys[e.key] as number | undefined;
          if (index === undefined) return;
          e.preventDefault();
          const next = (index + tabs.length) % tabs.length;
          change(tabs[next]); document.getElementById(id + next)?.focus();
        }}>{icons?.[tab]}{labels?.[tab] ?? tab}</button>)}
    </div>
    <div tabIndex={0} role="tabpanel" id={id + "-panel"} aria-labelledby={id + tabs.indexOf(value)}>{children}</div>
  </div>;
}
