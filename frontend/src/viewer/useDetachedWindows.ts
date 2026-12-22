import { useCallback, useEffect, useRef } from "react";
import type { DecimalId, FileRowDto } from "../contracts";
import { canDetach, HANDOFF_LEASE_MS, newViewerId, openChannel, viewerUrl, type ViewerState } from "./handoff";

interface Handlers {
  onAdopted: () => void;
  onReturned: (state: ViewerState) => void;
  onProtect: (file: FileRowDto) => void;
  onViewJob: (id: DecimalId) => void;
  onRefresh: () => void;
}

/** The main window's side of separate viewer windows. Resolves to false when a window never took over. */
export function useDetachedWindows(handlers: Handlers) {
  const latest = useRef(handlers);
  latest.current = handlers;
  const channel = useRef<ReturnType<typeof openChannel> | null>(null);
  // Kept so that reloading a separate window can continue. It lives in memory only.
  const windows = useRef(new Map<string, { state: ViewerState; adopted?: () => void }>());
  useEffect(() => {
    if (!canDetach()) return;
    const known = windows.current;
    const active = openChannel(message => {
      const entry = known.get(message.id);
      if (!entry) return;
      switch (message.type) {
        case "ready": active.send({ id: message.id, type: "state", state: entry.state }); break;
        case "adopted": entry.adopted?.(); entry.adopted = undefined; break;
        case "position": entry.state = message.state; break;
        case "return":
          known.delete(message.id);
          latest.current.onReturned(message.state);
          active.send({ id: message.id, type: "returned" });
          break;
        case "closed": known.delete(message.id); break;
        case "protect": latest.current.onProtect(message.file); window.focus(); break;
        case "job": latest.current.onViewJob(message.jobId); window.focus(); break;
        case "refresh": latest.current.onRefresh(); break;
      }
    });
    channel.current = active;
    return () => { channel.current = null; active.close(); };
  }, []);
  return useCallback((state: ViewerState) => new Promise<boolean>(resolve => {
    const id = newViewerId();
    const child = channel.current && window.open(viewerUrl(id), "_blank", "popup,width=1100,height=760");
    if (!child) { resolve(false); return; }
    const lease = window.setTimeout(() => { windows.current.delete(id); child.close(); resolve(false); }, HANDOFF_LEASE_MS);
    windows.current.set(id, { state, adopted: () => { window.clearTimeout(lease); resolve(true); latest.current.onAdopted(); } });
  }), []);
}
