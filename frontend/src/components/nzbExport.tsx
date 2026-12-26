import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { errorText, type ApiClient } from "../api";
import type { DecimalId, NzbExportDto } from "../contracts";
import { plural } from "./format";
import { TrayRow } from "./backgroundWork";
import { exportWarnings, saveNzb } from "./NzbExchange";

/** What to export. The files of a set or a selection of sets are read from the server first. */
export type ExportFiles = readonly DecimalId[] | ((signal: AbortSignal) => Promise<readonly DecimalId[]>);
export type StartExport = (files: ExportFiles, name?: string) => void;

type ExportState = { name: string | undefined; ids: readonly DecimalId[] | null } & (
  | { phase: "running" }
  | { phase: "failed"; error: string }
  | { phase: "incomplete" | "saved"; result: NzbExportDto });

/** One export at a time, which goes on while the person does something else. `NzbExportTray` shows it. */
export function useNzbExport(client: ApiClient, onStatus: (message: string) => void) {
  const [state, setState] = useState<ExportState | null>(null);
  const running = useRef<AbortController | null>(null);
  const status = useRef(onStatus);
  status.current = onStatus;
  const stop = useCallback(() => { running.current?.abort(); running.current = null; setState(null); }, []);
  // Whoever signs out or goes on to another server leaves the export behind.
  useEffect(() => stop, [client, stop]);

  const run = useCallback(async (files: ExportFiles, name: string | undefined, allowIncomplete: boolean) => {
    running.current?.abort();
    const mine = running.current = new AbortController();
    const current = () => running.current === mine;
    let ids = typeof files === "function" ? null : files;
    setState({ phase: "running", name, ids });
    try {
      if (typeof files === "function") {
        ids = await files(mine.signal);
        if (!current()) return;
        if (!ids.length) throw new Error("There are no files to export.");
        setState({ phase: "running", name, ids });
      }
      const result = await client.exportNzb([...ids!], allowIncomplete, mine.signal);
      if (!current()) return;
      if (result.xml === null) { setState({ phase: "incomplete", name, ids, result }); return; }
      saveNzb(result.xml, name);
      status.current(`Exported ${plural(result.file_count, "file")} to NZB.`);
      setState({ phase: "saved", name, ids, result });
    } catch (err) {
      if (current()) setState({ phase: "failed", name, ids, error: errorText(err, "The NZB could not be made.") });
    }
  }, [client]);
  const start = useCallback<StartExport>((files, name) => void run(files, name, false), [run]);
  const exportAnyway = useCallback(() => { if (state?.ids) void run(state.ids, state.name, true); }, [run, state]);
  return useMemo(() => ({ state, start, stop, exportAnyway }), [state, start, stop, exportAnyway]);
}

/** The export that runs or ended last, in a row of its own below the page. It covers nothing and stays on every page. */
export function NzbExportTray({ state, stop, exportAnyway }: Omit<ReturnType<typeof useNzbExport>, "start">) {
  if (!state) return null;
  const files = state.ids ? plural(state.ids.length, "file") : "the selected files";
  const warnings = "result" in state ? exportWarnings(state.result.report) : [];
  const xml = "result" in state ? state.result.xml : null;
  const { phase } = state;
  return <TrayRow label="NZB export" phase={phase === "incomplete" ? "question" : phase === "saved" ? "done" : phase}
    title={phase === "running" ? `Making an NZB of ${files}…` : phase === "failed" ? "The NZB was not made." : phase === "incomplete" ? "Export an incomplete NZB?" : `Exported ${plural(state.result.file_count, "file")} to NZB.`}
    note={warnings.length > 0 && warnings.map(text => <span key={text}>{text}</span>)}
    actions={<>
      {phase === "incomplete" && <button type="button" className="primary-btn" onClick={exportAnyway}>Export anyway</button>}
      {xml !== null && <button type="button" onClick={() => saveNzb(xml, state.name)}>Save again</button>}
      <button type="button" onClick={stop}>{phase === "running" || phase === "incomplete" ? "Cancel" : "Dismiss"}</button>
    </>}>
    {phase === "running" ? "You can go on with other things." : phase === "failed" ? state.error : phase === "saved" && state.result.report?.includes_password ? "Includes the archive password." : null}
  </TrayRow>;
}
