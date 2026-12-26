import { useCallback, useEffect, useRef, useState } from "react";
import type { MenuAction } from "./contextMenu";
import { RefreshIcon } from "./Icons";

/** Reads something again, in place. It throws when that failed and nothing on the page says so. */
type Reader = () => Promise<unknown> | void;
const readers = { list: new Set<Reader>(), resource: new Set<Reader>() };

/**
 * Makes a part of the page follow the Refresh button, the R key and the right-click menu, for as long as it is shown.
 * Lists of files are read alone, because a crawl leaves few connections for them.
 */
export function useRefreshable(kind: keyof typeof readers, read: Reader, active = true) {
  const latest = useRef(read);
  latest.current = read;
  useEffect(() => {
    if (!active) return;
    const mine: Reader = () => latest.current();
    readers[kind].add(mine);
    return () => { readers[kind].delete(mine); };
  }, [kind, active]);
}

export interface ViewRefresh { refresh: () => void; busy: boolean }

/** Refreshes what is on screen. `lists` leaves out everything but the lists of files and their counts. */
export function useViewRefresh(lists: boolean, onStatus: (message: string) => void): ViewRefresh {
  const [busy, setBusy] = useState(false);
  const running = useRef(false);
  const latest = useRef({ lists, onStatus });
  latest.current = { lists, onStatus };
  const refresh = useCallback(async () => {
    if (running.current) return;
    running.current = true;
    setBusy(true);
    const { lists } = latest.current;
    const reads = [...readers.list, ...(lists ? [] : readers.resource)];
    const done = await Promise.allSettled(reads.map(async read => read()));
    running.current = false;
    setBusy(false);
    latest.current.onStatus(done.some(({ status }) => status === "rejected") ? "Could not refresh everything. Try again." : "Refreshed.");
  }, []);
  return { refresh: useCallback(() => void refresh(), [refresh]), busy };
}

/** The same line in every menu that has it. */
export const refreshEntry = ({ refresh, busy }: ViewRefresh, singleChar: boolean): MenuAction =>
  ({ label: "Refresh", icon: RefreshIcon, hint: singleChar ? "R" : undefined, disabled: busy, run: refresh });
