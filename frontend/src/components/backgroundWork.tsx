import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { arrayField, errorText, type ApiClient } from "../api";
import type { DecimalId, PruneCriteria, PrunePlanDto, WorkDto, WorkKind } from "../contracts";
import { checkResult } from "./ContentChecks";
import { formatBytes, plural } from "./format";
import { off } from "./tip";

/** Live updates bring progress. Where they are cut off, running work is read this often. */
const ASK_EVERY_MS = 5000;

/** A row between the page and the footer for something that goes on while the page is used. */
export function TrayRow({ label, phase, title, children, done, total, note, actions }: {
  label: string; phase: "queued" | "running" | "done" | "failed" | "question"; title: ReactNode;
  children?: ReactNode; done?: number; total?: number | null;
  /** Progress in words. It changes too often to be read out each time. */
  note?: ReactNode; actions: ReactNode;
}) {
  const share = total ? Math.min(100, Math.floor((done ?? 0) / total * 100)) : null;
  return <section className="tray-row" aria-label={label} data-phase={phase}>
    <div className="tray-text"><div role={phase === "failed" ? "alert" : "status"}><p><strong>{title}</strong>{children && <> {children}</>}</p></div>
      {note && <p className="tray-note">{note}</p>}</div>
    <div className="row-inline">{actions}</div>
    {phase === "running" && (share === null ? <span className="tray-bar" aria-hidden="true" />
      : <span className="tray-bar" role="progressbar" aria-label={label} aria-valuemin={0} aria-valuemax={100} aria-valuenow={share} style={{ inlineSize: share + "%" }} />)}
  </section>;
}

export const WORK_LABELS: Record<WorkKind, string> = {
  count_delete: "Counting files", count_block: "Counting files", count_prune: "Counting old posts", count_group: "Counting files",
  delete_files: "Deleting files", delete_copies: "Deleting downloaded copies", delete_downloads: "Deleting downloads", delete_blocked_copies: "Deleting downloads of blocked files",
  remove_group: "Removing",
  identify_files: "Looking into files", build_selection: "Preparing large selection", queue_downloads: "Adding downloads to the queue", prune: "Removing old posts", check_catalog: "Checking the catalog",
  back_up_settings: "Backing up the settings", back_up_catalog: "Backing up the full catalog",
};

/** What some work does, and to what. A newsgroup is the thing itself, and anything else a place to take files from. */
export const workName = (kind: WorkKind, label: string) => WORK_LABELS[kind] + (!label ? "" : kind === "remove_group" ? ` ${label}` : ` from “${label}”`);

/** The server gives a long list by its length. */
const size = (value: unknown) => Array.isArray(value) ? value.length : typeof value === "number" ? value : 0;

/** What the end of some work says, and whether something went wrong. */
export function workResult({ kind, label, state, result, error }: Pick<WorkDto, "kind" | "label" | "state" | "result" | "error">): string {
  const of = label && ` from “${label}”`;
  if (state === "failed") return `${workName(kind, label)} did not work. ${error ?? "Try again."}`;
  const stopped = state === "stopped" ? "Stopped. " : "";
  const r = result ?? {}, n = (key: string) => size(r[key]);
  const outOf = (done: number, total: number, one: string, many = one + "s") => stopped && total > done
    ? `${done.toLocaleString()} of ${plural(total, one, many)}` : plural(done, one, many);
  const failed = n("failed_local_paths") > 0 && ` ${plural(n("failed_local_paths"), "downloaded copy", "downloaded copies")} could not be deleted.`;
  const parts: (string | false | 0)[] = [];
  switch (kind) {
    case "delete_files":
      parts.push(`Deleted ${outOf(n("deleted_files"), n("total_files"), "file")}${of}.`, failed); break;
    case "delete_copies":
      parts.push(`Deleted ${outOf(n("changed"), n("total_copies"), "downloaded copy", "downloaded copies")}.`, failed); break;
    case "delete_downloads": {
      const kept = n("failed_local_paths");
      if (n("partials")) parts.push(`Deleted ${plural(n("partials"), "unfinished file")}. `);
      parts.push(n("total_copies") > 0 && `Deleted ${outOf(n("changed"), n("total_copies"), "saved file")}.`,
        n("cleared") > n("changed") && ` ${n("total_copies") > 0 ? `${plural(n("cleared"), "download")} left the list` : `Deleted ${plural(n("cleared"), "download")}`}.`,
        kept > 0 && ` ${plural(kept, "file")} could not be deleted. ${kept === 1 ? "It is" : "They are"} protected, in use, or changed by another program.`); break;
    }
    case "delete_blocked_copies":
      parts.push(`Deleted the downloads of ${plural(n("deleted_copies"), "blocked file")}${of}.`, n("kept_copies") > 0 && ` Those of ${n("kept_copies").toLocaleString()} were kept.`); break;
    case "queue_downloads":
      parts.push(`Queued ${outOf(n("jobs"), n("total_files") - n("already_downloaded"), "download")}.`,
        n("already_downloaded") > 0 && ` ${n("already_downloaded") === 1 ? "1 file was" : `${n("already_downloaded").toLocaleString()} files were`} already downloaded.`,
        n("missing_files") > 0 && ` ${n("missing_files") === 1 ? "1 file is" : `${n("missing_files").toLocaleString()} files are`} no longer in the catalog.`); break;
    case "remove_group":
      parts.push(stopped ? `${label} is only partly removed. Remove it again to go on.` : failed ? `${label} is still here.` : `Removed ${label}.`, failed); break;
    case "prune":
      parts.push(`Removed ${plural(n("deleted_files"), "file")} and ${plural(n("deleted_articles"), "post")} from the catalog.`); break;
    case "build_selection":
      parts.push(`Prepared ${plural(n("total_files"), "file")} for action.`); break;
    case "identify_files": parts.push(checkResult(r)); break;
    case "check_catalog":
      parts.push(!stopped && `The catalog is ${r.integrity_ok ? "in order" : "damaged. Restore a backup"}. ${formatBytes(n("freed_bytes"))} freed.`); break;
    case "back_up_settings": case "back_up_catalog": {
      const { receipt } = r as { receipt?: { byte_size?: number } };
      parts.push(state === "stopped" ? "No backup was kept." : `${kind === "back_up_catalog" ? "Full catalog backup" : "Settings backup"} created${receipt?.byte_size ? `, ${formatBytes(receipt.byte_size)}` : ""}.`); break;
    }
    default: break;
  }
  return (stopped + parts.filter(Boolean).join("")).trim();
}

export const isBackup = (kind: WorkKind) => kind === "back_up_settings" || kind === "back_up_catalog";

export function QueueBadge({ position }: { position: WorkDto["queue_position"] }) {
  return <span className="badge status-badge state-queued">Queued{position ? ` (#${position})` : ""}</span>;
}

export function workProgress({ kind, state, queue_position, done, total }: WorkDto) {
  if (state === "queued") return queue_position ? `Waiting in queue (#${queue_position})` : "Waiting in queue";
  if (kind === "back_up_settings") return "";
  if (kind === "back_up_catalog") return total !== null ? `${formatBytes(done)} of ${formatBytes(total)} copied. You can keep working.` : done ? "Everything is copied. Checking the copy…" : "Starting…";
  if (total !== null) return `${done.toLocaleString()} of ${plural(total, kind === "delete_copies" || kind === "delete_blocked_copies" ? "copy" : "file", kind === "delete_copies" || kind === "delete_blocked_copies" ? "copies" : "files")}`;
  if (done) return plural(done, "file") + " so far";
  return kind === "check_catalog" ? "This can take several minutes with a large catalog." : "Looking for the files…";
}

/** Counts belong to the dialog that asked for them, so the list leaves them out. */
const isShown = (work: WorkDto) => !work.kind.startsWith("count_");
const isActive = (work: WorkDto) => work.state === "running" || work.state === "queued";

interface OldPosts { criteria: PruneCriteria; days: number; result?: PrunePlanDto; error?: string }
/** The count of old posts, which can take minutes. It goes on when its page is left. */
export function useOldPostCount(client: ApiClient) {
  const [count, setCount] = useState<OldPosts | null>(null);
  const running = useRef<AbortController | null>(null);
  const clear = useCallback(() => { running.current?.abort(); running.current = null; setCount(null); }, []);
  useEffect(() => clear, [client, clear]);
  const start = useCallback((criteria: PruneCriteria, days: number) => {
    running.current?.abort();
    const mine = running.current = new AbortController();
    setCount({ criteria, days });
    client.planPrune(criteria, mine.signal).then(result => {
      if (typeof result?.eligible_files !== "number") throw new Error("The server sent an answer that could not be read.");
      if (running.current === mine) setCount({ criteria, days, result });
    }).catch(err => { if (running.current === mine) setCount({ criteria, days, error: errorText(err, "The posts could not be counted.") }); });
  }, [client]);
  return useMemo(() => ({ count, start, clear }), [count, start, clear]);
}
/** Shows the count while its page is closed. */
export function OldPostRow({ count, clear, onOpen }: Omit<ReturnType<typeof useOldPostCount>, "start"> & { onOpen: () => void }) {
  if (!count) return null;
  const { result, error, days } = count;
  return <TrayRow label="Old posts" phase={error ? "failed" : result ? "question" : "running"}
    title={error ? "The old posts were not counted." : result ? `${plural(result.eligible_files, "file")} and ${plural(result.eligible_articles, "post")} are older than ${plural(days, "day")}.` : `Counting posts older than ${plural(days, "day")}…`}
    actions={<><button type="button" onClick={onOpen}>Open</button><button type="button" onClick={clear}>{result || error ? "Dismiss" : "Cancel"}</button></>}>
    {error ?? (result ? null : "Nothing is removed yet.")}</TrayRow>;
}

interface BackgroundWork { works: readonly WorkDto[]; oldPosts?: ReturnType<typeof useOldPostCount> }
const Works = createContext<BackgroundWork>({ works: [] });
export const BackgroundWorkProvider = Works.Provider;
export const useBackground = () => useContext(Works);

/** The long work of the server. `onEnd` hears of each piece that ends while this page is open. */
export function useBackgroundWork(client: ApiClient, enabled: boolean, onEnd: (work: WorkDto) => void) {
  const [works, setWorks] = useState<readonly WorkDto[]>([]);
  const ended = useRef(onEnd);
  ended.current = onEnd;
  const latest = useRef(new Map<DecimalId, WorkDto>());
  const find = useCallback((id: DecimalId) => latest.current.get(id), []);
  /** What was dismissed here. A late report does not bring it back. */
  const gone = useRef(new Set<DecimalId>());
  /** When each report came, so that a list that was read before it does not undo it. */
  const heard = useRef({ now: 0, of: new Map<DecimalId, number>() });
  const see = useCallback((work: WorkDto) => {
    const before = latest.current.get(work.id);
    // An event can overtake a poll or the response that started this work.
    if (before && (!isActive(before) || (before.state === "running" && work.state === "queued"))) return before;
    latest.current.set(work.id, work);
    if (before && !isActive(work)) ended.current(work);
    return work;
  }, []);
  const put = useCallback((work: WorkDto | undefined) => {
    if (!work?.id || !isShown(work) || gone.current.has(work.id)) return;
    if (see(work) !== work) return;
    heard.current.of.set(work.id, ++heard.current.now);
    setWorks(old => old.some(one => one.id === work.id) ? old.map(one => one.id === work.id ? work : one) : [...old, work]);
  }, [see]);
  const remove = useCallback((id: DecimalId | undefined) => {
    if (id === undefined) return;
    gone.current.add(id); latest.current.delete(id);
    setWorks(old => old.filter(one => one.id !== id));
  }, []);
  const refresh = useCallback(async () => {
    if (typeof client.listWork !== "function") return;
    const asked = heard.current.now;
    const all = arrayField<WorkDto>(await client.listWork(), "work").filter(work => isShown(work) && !gone.current.has(work.id));
    const newer = (work: WorkDto) => (heard.current.of.get(work.id) ?? 0) > asked;
    const reports = all.map(work => newer(work) ? latest.current.get(work.id) ?? work : see(work));
    setWorks(old => [...reports,
      ...old.filter(one => newer(one) && !all.some(work => work.id === one.id))]);
  }, [client, see]);
  const busy = works.some(isActive);
  const read = useCallback(() => void refresh().catch(() => { /* The next report or read shows it. */ }), [refresh]);
  useEffect(() => { if (enabled) read(); }, [enabled, read]);
  useEffect(() => {
    if (!enabled || !busy) return;
    const timer = window.setInterval(read, ASK_EVERY_MS);
    return () => window.clearInterval(timer);
  }, [enabled, busy, read]);
  const stop = useCallback(async (id: DecimalId) => put((await client.stopWork(id)).work), [client, put]);
  const dismiss = useCallback(async (id: DecimalId) => {
    remove(id);
    await client.dismissWork(id).catch(() => { /* Another window dismissed it. */ });
  }, [client, remove]);
  return useMemo(() => ({ works, find, put, remove, refresh, stop, dismiss }), [works, find, put, remove, refresh, stop, dismiss]);
}

/** Everything long that goes on or has ended, above the footer of every page. It covers nothing. */
export function WorkRows({ works, stop, dismiss, onStatus }: Pick<ReturnType<typeof useBackgroundWork>, "works" | "stop" | "dismiss"> & { onStatus: (text: string) => void }) {
  const ended = works.filter(work => !isActive(work));
  return <>{works.map(work => {
    const { id, kind, label, state, stopping } = work;
    if (!isActive(work)) return <TrayRow key={id} label={WORK_LABELS[kind]} phase={state === "failed" ? "failed" : "done"} title={workResult(work)} actions={<>
      {ended.length > 1 && work === ended[ended.length - 1] && <button type="button" onClick={() => ended.forEach(one => void dismiss(one.id))}>Dismiss all</button>}
      <button type="button" onClick={() => void dismiss(id)}>Dismiss</button></>} />;
    const queued = state === "queued";
    const name = workName(kind, label);
    return <TrayRow key={id} label={WORK_LABELS[kind]} phase={queued ? "queued" : "running"} done={work.done} total={work.total}
      note={!stopping && (queued ? <QueueBadge position={work.queue_position} /> : workProgress(work))}
      title={stopping ? `Stopping ${name}…` : queued ? <>{name}<span className="visually-hidden"> queued</span></> : name + "…"}
      actions={<button type="button" aria-label={`${queued ? "Cancel" : "Stop"}: ${name}`} disabled={stopping} {...off(stopping && "It is being stopped")} title={queued ? "Remove from queue before it starts" : kind === "check_catalog" ? undefined : isBackup(kind) ? "The unfinished copy is deleted" : "What is done until then stays done"}
        onClick={() => void stop(id).catch(err => onStatus(errorText(err, "Could not stop it.")))}>{queued ? "Cancel" : "Stop"}</button>} />;
  })}</>;
}

/** Holds the rows. More of them than fit scroll. */
export function Tray({ children }: { children: ReactNode }) {
  return <div className="tray">{children}</div>;
}
