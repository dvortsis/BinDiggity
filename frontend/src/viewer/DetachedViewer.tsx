import { useEffect, useRef, useState } from "react";
import type { ApiClient } from "../api";
import type { DecimalId, FileRowDto } from "../contracts";
import { MediaViewerDialog } from "../components/MediaViewerDialog";
import { announceReconnected, STREAM_RESTART_MS } from "../components/connection";
import { ItemMenusProvider } from "../components/itemMenus";
import { useUndoNotice } from "../components/UndoToast";
import { fileName } from "../components/FileDetails";
import { openChannel, type ViewerState } from "./handoff";

const WAIT_FOR_STATE_MS = 4_000;

/** A viewer in its own browser window. It receives its files from the main window and never stores them. */
export function DetachedViewer({ id, client, onExpired }: { id: string; client: ApiClient; onExpired: () => void }) {
  const [state, setState] = useState<ViewerState | null>(null);
  const [missing, setMissing] = useState(false);
  const [status, setStatus] = useState("");
  const [title, setTitle] = useState("");
  const [restarts, setRestarts] = useState(0);
  const channel = useRef<ReturnType<typeof openChannel> | null>(null);
  const { toast, onUndoNotice } = useUndoNotice();
  useEffect(() => {
    if (!id) { setMissing(true); return; }
    const timer = window.setTimeout(() => setMissing(true), WAIT_FOR_STATE_MS);
    const active = openChannel(message => {
      if (message.id !== id) return;
      if (message.type === "state") {
        window.clearTimeout(timer); setMissing(false);
        setState(previous => previous ?? message.state);
        active.send({ id, type: "adopted" });
      }
      if (message.type === "returned") window.close();
    });
    channel.current = active;
    active.send({ id, type: "ready" });
    return () => { window.clearTimeout(timer); channel.current = null; active.close(); };
  }, [id]);
  useEffect(() => {
    if (typeof EventSource === "undefined") return;
    const events = new EventSource("/api/v1/events", { withCredentials: true });
    let restart: number | undefined;
    events.addEventListener("open", () => { if (restarts > 0) announceReconnected(); });
    events.addEventListener("revoked", onExpired);
    events.addEventListener("error", () => {
      if (events.readyState !== EventSource.CLOSED) return;
      // A session that ended while the stream was down gives no event.
      const again = () => { restart ??= window.setTimeout(() => setRestarts(n => n + 1), STREAM_RESTART_MS); };
      void client.getAuthStatus().then(status => { if (!status.authenticated) onExpired(); else again(); }).catch(again);
    });
    events.addEventListener("connection_updated", event => {
      if ((JSON.parse((event as MessageEvent<string>).data) as { regained?: boolean }).regained) announceReconnected();
    });
    return () => { window.clearTimeout(restart); events.close(); };
  }, [client, onExpired, restarts]);
  useEffect(() => { if (title) document.title = title + " · BinDiggity"; }, [title]);

  if (!state) return <main className="auth-gate panel"><h1>BinDiggity</h1>
    <p role={missing ? "alert" : "status"}>{missing ? "This viewer has nothing to show. Open the file again from the main window." : "Opening the viewer."}</p>
    {missing && <button type="button" onClick={() => window.close()}>Close window</button>}</main>;
  const send = (message: Parameters<ReturnType<typeof openChannel>["send"]>[0]) => channel.current?.send(message);
  const checkSession = async () => {
    try { if (!(await client.getAuthStatus()).authenticated) onExpired(); } catch { /* A connection failure is shown by the player. */ }
  };
  const actions = { client, onUndoNotice, onStatus: setStatus, onRefresh: () => send({ id, type: "refresh" }), onUnavailable: () => {},
    onProtect: (file: FileRowDto) => send({ id, type: "protect", file }), onViewJob: (jobId: DecimalId) => send({ id, type: "job", jobId }) };
  return <ItemMenusProvider services={actions}>
    <MediaViewerDialog {...actions} file={state.sequence[state.index]} resume={state}
      standalone={{
        onReturn: next => {
          send({ id, type: "return", state: next });
          window.setTimeout(() => setStatus("The main window is not open. Keep watching here, or sign in again there."), 1500);
        },
        onState: next => { setTitle(fileName(next.sequence[next.index])); send({ id, type: "position", state: next }); },
      }}
      onSessionCheck={checkSession}
      onClose={() => { send({ id, type: "closed" }); window.close(); }} />
    <p className="viewer-status" role="status">{status}</p>
    {toast}
  </ItemMenusProvider>;
}
