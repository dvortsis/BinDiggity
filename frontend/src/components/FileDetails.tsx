import { useEffect, useId, useRef, useState, type ReactNode, type RefObject } from "react";
import { type ApiClient, errorText } from "../api";
import type { ArchiveEntriesDto, ContentFactsDto, DecimalId, DownloadReceiptDto, FileRowDto } from "../contracts";
import { ArchivePasswords } from "./ArchivePasswords";
import { ArchiveEntriesTable, loadArchiveEntries } from "./WorkflowViews";
import { contentRows } from "./ContentChecks";
import { useReconnected } from "./connection";
import { ConfirmButton } from "./ConfirmButton";
import { formatBytes, formatUtc, plural } from "./format";
import { PresetDownloadDialog } from "./PresetDownloads";
import { AlertIcon, ArchiveIcon, BookmarkIcon, CheckCircleIcon, ChevronDownIcon, ChevronRightIcon, DownloadIcon, EyeOffIcon, FileIcon, FileTextIcon, ImageIcon, InfoIcon, ShieldIcon, VideoIcon, NzbIcon } from "./Icons";
import { loadInView } from "./inView";
import { subscribeThumbnail } from "./thumbnailStream";
import { loadPhoto } from "../turns";
import { SavedFileActions, useSavedCopy } from "./SavedFiles";
import type { UndoNotice } from "./UndoToast";

export function fileName(file: FileRowDto) {
  return file.display_filename ?? file.normalized_subject ?? file.file_id;
}

/** For many downloads, which the server queues by itself. The row above the footer says how it goes on. */
export const QUEUING = "The downloads are being added to the queue.";
/** What to report after asking for downloads. `queued` is the text for the jobs that were made. */
export function downloadStatus({ jobs, already_downloaded: already = [] }: DownloadReceiptDto, queued: string): string {
  if (!already.length) return queued;
  if (jobs.length) return `${queued} ${already.length === 1 ? "1 file was" : `${already.length.toLocaleString()} files were`} already downloaded.`;
  return already.length === 1 ? `Already downloaded: ${already[0].managed_rel_path}` : `All ${already.length.toLocaleString()} files are already downloaded.`;
}

/** Small signs without the mascot, which has its place in the frame and not in the results. */
const EXTENSION_ICONS: Record<string, typeof FileIcon> = { nfo: FileTextIcon, par2: ShieldIcon, sfv: CheckCircleIcon };
export function FileTypeIcon({ file, showIcons }: { file: FileRowDto; showIcons: boolean }) {
  if (!showIcons) return null;
  const extension = file.extension?.toLowerCase().replace(/^\./, "");
  const Icon = EXTENSION_ICONS[extension ?? ""] ?? { archives: ArchiveIcon, nzb: NzbIcon, photos: ImageIcon, videos: VideoIcon, unidentified: FileIcon }[file.content_type];
  return <Icon className="file-type-icon" />;
}

const UNITS: [Intl.RelativeTimeFormatUnit, number][] = [["year", 31536000], ["month", 2592000], ["week", 604800],
  ["day", 86400], ["hour", 3600], ["minute", 60]];
/** Posting age relative to now, e.g. "2 hours ago". */
export function relativeAge(utcSeconds: number, now = Date.now() / 1000): string {
  if (!Number.isFinite(utcSeconds)) return "Unknown date";
  const delta = utcSeconds - now;
  const format = new Intl.RelativeTimeFormat(undefined, { numeric: "auto" });
  for (const [unit, seconds] of UNITS) if (Math.abs(delta) >= seconds) return format.format(Math.round(delta / seconds), unit);
  return "just now";
}

const COMPLETENESS: Record<string, { label: string; tone: string }> = {
  structurally_complete: { label: "Complete", tone: "success" },
  known_incomplete: { label: "Incomplete", tone: "warning" },
  unknown: { label: "Not checked", tone: "neutral" },
};
/** Structural completeness from the catalog. It is not a trust or spam judgement. */
export function CompletenessBadge({ file }: { file: Pick<FileRowDto, "completeness"> }) {
  const entry = COMPLETENESS[file.completeness] ?? { label: file.completeness.replaceAll("_", " "), tone: "neutral" };
  const Icon = entry.tone === "success" ? CheckCircleIcon : entry.tone === "warning" ? AlertIcon : InfoIcon;
  return <span className={"badge status-badge tone-" + entry.tone} title="Whether every part of the file was posted"><Icon size={16} />{entry.label}</span>;
}

export function ArchiveToggle({ name, expanded, onToggle }: { name: string; expanded: boolean; onToggle: () => void }) {
  return <button type="button" className="icon-button archive-toggle"
    aria-label={`${expanded ? "Hide" : "Show"} archive parts for ${name}`} aria-expanded={expanded} onClick={onToggle}>
    {expanded ? <ChevronDownIcon size={16} /> : <ChevronRightIcon size={16} />}
  </button>;
}

/** What stands in the way of a file: missing parts, or a provider that no longer has it. Nothing for a good file. */
export function FileProblems({ file }: { file: Pick<FileRowDto, "completeness" | "availability" | "collapsed_archive"> }) {
  const gone = file.availability !== "available" && file.availability !== "unknown";
  const archive = file.collapsed_archive;
  return <>{archive && <span className="badge status-badge">{plural(archive.present_count, "part")}</span>}
    {file.completeness === "known_incomplete" && <CompletenessBadge file={file} />}
    {gone && <span className="badge badge-warning status-badge">{sentence(file.availability)}</span>}
    {archive && archive.missing_count > 0 && <span className="badge badge-warning status-badge" role="note"
      title={`Missing parts: ${archive.missing_parts.join(", ")}`}>Missing {plural(archive.missing_count, "part")}{archive.missing_parts.length > 0 &&
        <>: {archive.missing_parts.slice(0, 6).join(", ")}{archive.missing_parts.length > 6 ? "…" : ""}</>}</span>}
    {archive?.has_duplicates && <span className="badge badge-warning status-badge" role="note">Duplicate parts</span>}
    {archive?.unknown_completeness && <span className="badge status-badge tone-neutral" role="note">Completeness unknown</span>}</>;
}
const sentence = (value: string) => value.charAt(0).toUpperCase() + value.slice(1).replaceAll("_", " ");

/** The smaller of the two stored sizes that is sharp at `width` CSS pixels on this screen. */
export function thumbnailEdge(width: number, pixelRatio = window.devicePixelRatio || 1): 256 | 512 {
  return width * pixelRatio > 256 ? 512 : 256;
}

/** Tiles that scroll past faster than this ask for nothing. */
const SETTLE_MS = 100;
/** About one row of tiles, which is then there when it comes into view. */
const AHEAD_PX = 250;

/** Whether the picture of a tile may be asked for: in its turn, and only until the tile leaves the view. */
function usePhotoTurn(tile: RefObject<HTMLElement | null>, needed: string | null, settleMs: number) {
  const everywhere = typeof IntersectionObserver === "undefined";
  const [turn, setTurn] = useState<string | null>(null);
  const settle = useRef(settleMs);
  settle.current = settleMs;
  useEffect(() => {
    if (!needed || everywhere || !tile.current) return;
    return loadInView(tile.current, settle.current, signal => {
      loadPhoto(() => new Promise<void>(finished => {
        const timeout = window.setTimeout(() => { setTurn(null); finished(); }, 30000);
        signal.addEventListener("abort", () => { window.clearTimeout(timeout); setTurn(null); finished(); });
        setTurn(needed);
      }), signal).catch(() => { /* It left the view before its turn. */ });
    }, AHEAD_PX);
  }, [tile, needed, everywhere]);
  return everywhere || turn === needed;
}

/** For the `ref` of a picture. The browser would go on loading one that was taken off the page. */
export function stopWhenGone(img: HTMLImageElement | null) {
  // React lets go of the picture just before it takes it off.
  return () => queueMicrotask(() => { if (img && !img.isConnected && !img.complete) img.removeAttribute("src"); });
}

/** `width` is about how wide the picture is shown, in CSS pixels. */
export function PhotoThumbnail({ client, file, width }: { client: ApiClient; file: FileRowDto; width: number }) {
  if (typeof client.streamThumbnails !== "function" || typeof URL.createObjectURL !== "function")
    return <PhotoGet {...{ client, file, width }} />;
  return <StreamPhoto key={file.file_id} {...{ client, file, width }} />;
}

function StreamPhoto({ client, file, width }: { client: ApiClient; file: FileRowDto; width: number }) {
  const tile = useRef<HTMLSpanElement>(null);
  const edge = thumbnailEdge(width);
  const [image, setImage] = useState<string | null>(null);
  const [attempt, retry] = useState(0);
  useReconnected(() => { if (image === "unavailable") retry(n => n + 1); });
  useEffect(() => {
    const load = () => subscribeThumbnail(client, { file_id: file.file_id, edge },
      value => setImage(typeof value === "object" ? value?.url ?? null : value));
    setImage(null);
    if (typeof IntersectionObserver === "undefined") return load();
    return loadInView(tile.current!, 0, signal => {
      const unsubscribe = load();
      signal.addEventListener("abort", () => { unsubscribe(); setImage(null); });
    }, AHEAD_PX);
  }, [client, file.file_id, edge, attempt]);
  return <span ref={tile} className="media-tile">
    {image === "fallback" ? <PhotoGet {...{ client, file, width }} /> :
      image === "unavailable" ? <span className="thumbnail-placeholder"><ImageIcon />Thumbnail unavailable</span> :
      image && <img className="photo-thumbnail" src={image} alt={fileName(file)} data-loaded="true" onError={() => setImage("unavailable")} />}
    {image !== "fallback" && file.extension?.replace(/^\./, "").toLowerCase() === "gif" && <span className="badge tile-badge" aria-hidden="true">GIF</span>}
  </span>;
}

function PhotoGet({ client, file, width }: { client: ApiClient; file: FileRowDto; width: number }) {
  const [failed, setFailed] = useState<readonly string[]>([]);
  const [shown, setShown] = useState<{ id: DecimalId; url: string } | null>(null);
  const edge = thumbnailEdge(width);
  const wanted = client.thumbnailUrl(file.file_id, edge, false);
  // A list may have stored the smaller size already, which is better than nothing.
  const smaller = edge === 512 ? client.storedThumbnailUrl(file.file_id, 256, false) : wanted;
  const url = failed.includes(wanted) ? smaller : wanted;
  const unavailable = failed.includes(url);
  useReconnected(() => { if (unavailable) setFailed([]); });
  const displayed = shown?.id === file.file_id ? shown.url : null;
  const tile = useRef<HTMLSpanElement>(null);
  // A resize skips settling, but still needs a queue slot for the new source.
  const pending = displayed !== url && !unavailable ? url : null;
  const turn = usePhotoTurn(tile, pending, shown === null ? SETTLE_MS : 0);
  if (unavailable) return <span ref={tile} className="thumbnail-placeholder"><ImageIcon />Thumbnail unavailable</span>;
  // Without a source the browser gives up the request, which leaves its place to a tile in view.
  return <span ref={tile} className="media-tile">
    {displayed && <img key={displayed} ref={stopWhenGone} className="photo-thumbnail" src={displayed} alt={fileName(file)} data-loaded="true" />}
    {pending && (!displayed || turn) && <img key={pending} ref={stopWhenGone} className="photo-thumbnail"
      src={turn ? pending : undefined} alt={displayed ? "" : fileName(file)} style={displayed ? { position: "absolute", opacity: 0 } : undefined}
      onLoad={() => setShown({ id: file.file_id, url: pending })} onError={() => setFailed(urls => [...urls, pending])} />}
    {file.extension?.replace(/^\./, "").toLowerCase() === "gif" && <span className="badge tile-badge" aria-hidden="true">GIF</span>}
  </span>;
}

export function FileMetadata({ client, file }: { client: ApiClient; file: FileRowDto }) {
  // The list carries the subject folded for matching. The posted one is read for this file alone.
  const [read, setRead] = useState<{ id: DecimalId; subject?: string | null; bytes?: number | null } | null>(null);
  useEffect(() => {
    let current = true;
    client.getFile(file.file_id).then(row => {
      if (current) setRead({ id: file.file_id, subject: row.original_subject, bytes: row.posted_bytes });
    }).catch(() => { /* The folded subject stays. */ });
    return () => { current = false; };
  }, [client, file.file_id]);
  const [facts, setFacts] = useState<{ id: DecimalId; content: ContentFactsDto | null } | null>(null);
  useEffect(() => {
    if (typeof client.getFileContent !== "function") return;
    let current = true;
    client.getFileContent(file.file_id).then(({ content }) => { if (current) setFacts({ id: file.file_id, content }); }).catch(() => { /* The other details are enough. */ });
    return () => { current = false; };
  }, [client, file.file_id, file.display_filename]);
  const posted = read?.id === file.file_id ? read : null;
  const postedBytes = file.posted_bytes ?? posted?.bytes;
  // The name stands above, and what is as it should be is no news.
  const rows = [
    ["Sender", file.normalized_sender ?? "Unknown"],
    ["Size", file.known_bytes === null ? postedBytes ? `~${formatBytes(postedBytes)}, by the size of its posts` : null : `${formatBytes(file.known_bytes)} (${file.known_bytes.toLocaleString()} bytes)`],
    ["Posted", file.post_date_utc === null ? "Unknown" : formatUtc(file.post_date_utc)],
    ["Type", [sentence(file.content_type), file.extension?.replace(/^\./, "").toUpperCase()].filter(Boolean).join(" · ")],
    ...(file.completeness === "structurally_complete" ? [] : [["Completeness", COMPLETENESS[file.completeness]?.label ?? sentence(file.completeness)]]),
    ...(file.availability === "available" ? [] : [["Availability", sentence(file.availability)]]),
    ...contentRows(facts?.id === file.file_id ? facts.content : null),
  ];
  const technical = [["Subject", posted?.subject || file.normalized_subject], ["File ID", file.file_id]];
  const list = (facts: readonly (readonly (string | null)[])[]) => <dl className="stat-grid">{facts.map(([key, value]) =>
    <div className="stat-row" key={key}><dt>{key}</dt><dd>{value ?? "Unknown"}</dd></div>)}</dl>;
  return <>{list(rows)}<details className="file-technical"><summary>Technical details</summary>{list(technical)}</details></>;
}

export function useOperation() {
  const lock = useRef(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [pending, setPending] = useState("");
  /** `doing` is what to show meanwhile, such as "Pausing". */
  async function run(action: () => Promise<void>, doing?: string) {
    if (lock.current) return;
    lock.current = true;
    setBusy(true);
    setError("");
    const say = (text: string, after: number) => window.setTimeout(() => setPending(text), after);
    // Most actions are done before anyone could read it.
    const timers = doing ? [say(`${doing}…`, 150), say(`${doing}… The catalog is finishing another write first.`, 2500)] : [];
    try { await action(); }
    catch (err) { setError(errorText(err, "Operation failed. Try again.")); }
    finally { timers.forEach(window.clearTimeout); lock.current = false; setBusy(false); setPending(""); }
  }
  return { busy, error, pending, run };
}

export interface FileActionHandlers {
  client: ApiClient;
  onProtect: (file: FileRowDto) => void;
  onStatus: (message: string) => void;
  onRefresh: () => void;
  onViewJob: (jobId: DecimalId) => void;
  onUnavailable: (fileId: DecimalId) => void;
  onUndoNotice: (notice: UndoNotice) => void;
}

export function FileActions({ file, viewer = false, client, onProtect, onStatus, onRefresh, onViewJob, onUnavailable, onUndoNotice, children }:
  FileActionHandlers & { file: FileRowDto; viewer?: boolean; children?: ReactNode }) {
  const { run, busy, error } = useOperation();
  const id = file.file_id;
  const name = fileName(file);
  const [destination, setDestination] = useState("");
  const pathErrorId = useId();
  const destinationInput = useRef<HTMLInputElement>(null);
  const options = useRef<HTMLDetailsElement>(null);
  const [invalidPath, setInvalidPath] = useState(false);
  const [queuedJob, setQueuedJob] = useState<DecimalId | null>(null);
  const [finishedCopy, setFinishedCopy] = useState<string | null>(null);
  const [presetOpen, setPresetOpen] = useState(false);
  const saved = useSavedCopy(client, id, queuedJob ?? finishedCopy);
  const removed = () => { onUnavailable(id); onRefresh(); };
  return <div className="file-actions" aria-busy={busy}>
    <div className="primary-actions"><button type="button" className="primary-btn" aria-label={viewer ? "Download current media" : undefined} disabled={busy} onClick={() => run(async () => {
      const path = destination.trim();
      if (/^(?:[\\/]|[a-z]:)/i.test(path) || path.split(/[\\/]/).includes("..")) {
        setInvalidPath(true);
        if (options.current) options.current.open = true;
        destinationInput.current?.focus();
        return;
      }
      // The server takes the whole path, so the name of the file goes after the folder.
      const folder = path.split(/[\\/]/).filter(Boolean).join("/");
      const safeName = (file.display_filename ?? `file_${id}.bin`).replace(/[\\/:*?"<>|]/g, "_");
      const result = await client.enqueueDownload(id, folder ? `${folder}/${safeName}` : undefined);
      setQueuedJob(result.jobs[0]?.job_id ?? null);
      onStatus(downloadStatus(result, `Queued ${result.jobs.length} download job(s) for ${name}.`));
      // Nothing changed for a finished file, and a refresh would replace the status.
      const finished = result.already_downloaded?.[0]?.managed_rel_path ?? null;
      setFinishedCopy(finished);
      if (!finished) onRefresh();
    })}><DownloadIcon size={16} />Download</button>{children}
    {saved && <SavedFileActions client={client} copy={saved} name="the downloaded file" />}
    {queuedJob && <button type="button" onClick={() => onViewJob(queuedJob)}>Show in Downloads</button>}
      {finishedCopy && <p className="muted">Already downloaded: {finishedCopy}</p>}</div>
    <details ref={options} className="download-options"><summary>Download to another folder</summary><label>Folder inside your download folder
      <input ref={destinationInput} value={destination} aria-invalid={invalidPath || undefined}
        aria-describedby={invalidPath ? pathErrorId : undefined}
        onChange={e => { setDestination(e.target.value); setInvalidPath(false); }} /></label>
      {invalidPath && <p role="alert" id={pathErrorId}>Enter a folder inside your download folder, without a drive letter or “..”.</p>}
      <p className="muted">If you leave this empty, files with the same subject go into a folder with that name.</p>
      {typeof client.previewPreset === "function" && <button type="button" onClick={() => setPresetOpen(true)}>Use a preset…</button>}
    </details>
    <div className="secondary-actions"><button type="button" className="quiet-btn" disabled={busy} onClick={() => run(async () => {
      await client.createBookmark({ target_kind: "file", target_id: id, label: name }); onStatus("Bookmarked " + name);
    })}><BookmarkIcon size={16} />Bookmark</button>
    <button type="button" className="quiet-btn" disabled={busy} onClick={() => onProtect(file)}><ShieldIcon size={16} />Protect</button>
    <button type="button" className="quiet-btn" disabled={busy} onClick={() => run(async () => {
      await client.hideFile(id);
      onUndoNotice({ message: "Hidden " + name, onUndo: async () => {
        await client.unhideFile(id); onStatus("Restored " + name); onRefresh();
      } });
      removed();
    })}><EyeOffIcon size={16} />Hide</button>
    <ConfirmButton variant="quiet" label="Block" confirmLabel="Block file" target={id} disabled={busy}
      description={`Block ${name}? It can’t be downloaded until you turn off its rule in Rules.`}
      onConfirm={() => run(async () => { await client.blockFile(id); onStatus("Blocked " + name); removed(); })} />
    <ConfirmButton variant="quiet" label="Remove from catalog" confirmLabel="Remove" target={id} disabled={busy} description={`Remove ${name} from the catalog? A downloaded copy stays on disk.`}
      onConfirm={() => run(async () => { await client.purgeFileMetadata(id); onStatus("Removed from the catalog: " + name); removed(); })} /></div>
    {error && <p role="alert">{error}</p>}
    {presetOpen && <PresetDownloadDialog client={client} fileIds={[id]} onClose={() => setPresetOpen(false)} onQueued={jobs => {
      setQueuedJob(jobs?.[0]?.job_id ?? null); onStatus(jobs ? `Queued ${jobs.length} download job(s) for ${name}.` : QUEUING); onRefresh();
    }} />}
  </div>;
}

export function ArchiveMembers({ client, fileId }: { client: ApiClient; fileId: DecimalId }) {
  return <ArchiveInventory key={fileId} client={client} fileId={fileId} />;
}
function ArchiveInventory({ client, fileId }: { client: ApiClient; fileId: DecimalId }) {
  const [archive, setArchive] = useState<ArchiveEntriesDto | null>(null);
  const entries = archive?.entries ?? null;
  const { run, busy, error } = useOperation();
  const passwordsId = useId();
  return <><section className="archive-members" aria-label="Archive contents" aria-busy={busy}>
    <h3>Archive contents</h3>
    <button disabled={busy} type="button" onClick={() => run(async () => {
      setArchive(await loadArchiveEntries(client, fileId, entries !== null));
    })}>{entries === null ? "Show contents" : "Read again"}</button>
    {error && <p role="alert">{error}</p>}
    {archive?.has_dangerous_entries && <div role="alert" className="rule-warning tone-warning">
      <strong>Potentially dangerous files</strong>
      <ul>{archive.dangerous_entries?.map(path => <li key={path} className="path"><bdi>{path}</bdi></li>)}</ul>
    </div>}
    {entries && <div className="table-scroll"><ArchiveEntriesTable entries={entries} onEncrypted={() => document.getElementById(passwordsId)?.focus()} /></div>}
  </section>
  <ArchivePasswords id={passwordsId} client={client} fileId={fileId} encrypted={entries?.some(e => e.encrypted)} /></>;
}
