import { useEffect, useRef, useState } from "react";
import type { ApiClient } from "../api";
import type { ContentType, DecimalId, FileRowDto, FileStatusDto, MediaFactsDto } from "../contracts";
import { ConfirmButton } from "./ConfirmButton";
import { useOperation } from "./FileDetails";
import { mediaFactRows, mediaFieldsFor } from "./mediaFields";
import { formatBytes, formatUtc } from "./format";
import { inventoryResponse, ReadStatus, useResource } from "./WorkspacePanels";

/** The server checks at most this many files at once. */
const STATUS_BATCH = 500;
export type FileStatuses = ReadonlyMap<DecimalId, FileStatusDto>;
const NONE: FileStatuses = new Map();

/** Download and duplicate facts for the loaded page. The page stays usable without them. */
export function useFileStatuses(client: ApiClient, ids: readonly DecimalId[]): FileStatuses {
  const [statuses, setStatuses] = useState(NONE);
  const known = useRef<{ client: ApiClient; statuses: FileStatuses }>({ client, statuses: NONE });
  const key = ids.join(",");
  useEffect(() => {
    if (!key || typeof client.getFileStatuses !== "function") { setStatuses(NONE); return; }
    let current = true;
    const stop = new AbortController();
    // An unlimited page grows. Ask only about the files it did not have before.
    const before = known.current.client === client ? known.current.statuses : NONE;
    const all = key.split(",");
    const missing = all.filter(id => !before.has(id));
    const next = new Map<DecimalId, FileStatusDto>();
    for (const id of all) { const status = before.get(id); if (status) next.set(id, status); }
    void (async () => {
      for (let start = 0; start < missing.length; start += STATUS_BATCH) {
        const { files } = await inventoryResponse(client.getFileStatuses(missing.slice(start, start + STATUS_BATCH), stop.signal), "files");
        if (!current) return;
        for (const file of files) next.set(file.file_id, file);
      }
    })().catch(() => { /* The badges of the other files stay out. */ }).finally(() => {
      if (!current) return;
      known.current = { client, statuses: next };
      setStatuses(next);
    });
    return () => { current = false; stop.abort(); };
  }, [client, key]);
  return statuses;
}

/** A file's size, or about how large it is by its posts until it has been read. Null when nothing is known. */
export function fileSize(file: Pick<FileRowDto, "known_bytes" | "posted_bytes">, status?: FileStatusDto): string | null {
  if (file.known_bytes !== null) return formatBytes(file.known_bytes);
  const posted = file.posted_bytes ?? status?.posted_bytes;
  return posted ? "~" + formatBytes(posted) : null;
}

function statusLabels(status: FileStatusDto): [string, string, string][] {
  const labels: [string, string, string][] = [];
  if (status.queued) labels.push(["Queued", "neutral", "A download of this file is waiting or running"]);
  if (status.local_copy === "present") labels.push(["Downloaded", "success", "A local copy exists"]);
  if (status.local_copy === "modified") labels.push(["Copy changed", "warning", "The file at the saved path is no longer the downloaded one"]);
  if (status.local_copy === "missing") labels.push(["Copy missing", "warning", "This was downloaded, but the file is gone from disk"]);
  if (!status.local_copy && status.history.state === "completed")
    labels.push(["Downloaded before", "neutral", "Downloaded " + formatUtc(status.history.completed_at_utc)]);
  return labels;
}

export function StatusBadges({ status }: { status?: FileStatusDto }) {
  if (!status) return null;
  return <>{statusLabels(status).map(([label, tone, title]) =>
    <span key={label} className={"badge status-badge tone-" + tone} title={title}>{label}</span>)}</>;
}

export interface Collapsed<T> { rows: T[]; hidden: Map<T, { copies: T[]; reason: string }> }
/**
 * Folds files that are provably the same: one shared first article, or equal verified content.
 * This only changes what the loaded page shows. Names and checksums from strangers never count.
 */
export function collapseDuplicates<T>(rows: readonly T[], statusOf: (row: T) => FileStatusDto | undefined): Collapsed<T> {
  const shown: T[] = [];
  const hidden: Collapsed<T>["hidden"] = new Map();
  const first = new Map<string, T>();
  for (const row of rows) {
    const status = statusOf(row);
    const source = status?.source_key ? "source:" + status.source_key : null;
    const content = status?.content_key ? "content:" + status.content_key : null;
    const bySource = source ? first.get(source) : undefined;
    const original = bySource ?? (content ? first.get(content) : undefined);
    const kept = original ?? row;
    for (const key of [source, content]) if (key && !first.has(key)) first.set(key, kept);
    if (original === undefined) { shown.push(row); continue; }
    const reason = bySource ? "Same post" : "Same verified content";
    const entry = hidden.get(original);
    if (!entry) hidden.set(original, { copies: [row], reason });
    else { entry.copies.push(row); if (entry.reason !== reason) entry.reason = "Same post or same verified content"; }
  }
  return { rows: shown, hidden };
}

const KINDS = { same_source: "Same post", same_bytes: "Same verified content", possible_repost: "Possible repost" };
export function DuplicateEvidence({ client, fileId, onOpen }: { client: ApiClient; fileId: DecimalId; onOpen?: (file: FileRowDto) => void }) {
  const supported = typeof client.getDuplicates === "function";
  const report = useResource(() => inventoryResponse(client.getDuplicates(fileId), "matches"), supported);
  const op = useOperation();
  if (!supported) return null;
  const status = report.data?.status;
  return <section aria-label="Copies and duplicates"><h3 className="drawer-subheading">Copies and duplicates</h3>
    <ReadStatus {...report} retry={report.refresh} loading={!report.data && !report.error} />
    {status && <><div className="row-inline"><StatusBadges status={status} /></div>
      {!status.local_copy && status.history.state === "off" && <p className="muted">Download history is off, so earlier downloads are not known.</p>}
      {!status.local_copy && status.history.state === "no_record" &&
        <p className="muted">Not downloaded since {formatUtc(status.history.since_utc)}, when the history began.</p>}
      {report.data!.matches.length === 0 ? <p className="muted">No other copies found in the catalog.</p> :
        <ul className="member-list">{report.data!.matches.map(m => <li key={m.kind + m.file_id}>
          <span className={"badge tone-" + (m.kind === "possible_repost" ? "neutral" : "success")}>{KINDS[m.kind]}</span>{" "}
          {onOpen ? <button type="button" disabled={op.busy} onClick={() => op.run(async () => onOpen(await client.getFile(m.file_id)))}>{m.display_filename ?? "File " + m.file_id}</button> :
            m.display_filename ?? "File " + m.file_id}
          <p className="muted">{[m.reason, m.normalized_sender, m.known_bytes === null ? null : formatBytes(m.known_bytes),
            m.post_date_utc === null ? null : formatUtc(m.post_date_utc)].filter(Boolean).join(" · ")}</p></li>)}</ul>}
</>}
    {op.error && <p role="alert">{op.error}</p>}
  </section>;
}

export function MediaFacts({ client, fileId, contentType }: { client: ApiClient; fileId: DecimalId; contentType: ContentType }) {
  const supported = typeof client.getMediaFacts === "function" && mediaFieldsFor(contentType).length > 0;
  const [facts, setFacts] = useState<MediaFactsDto | null>();
  const [read, setRead] = useState(false);
  const op = useOperation();
  useEffect(() => {
    if (!supported) return;
    let current = true;
    client.getMediaFacts(fileId).then(r => { if (current) setFacts(r.facts ?? null); }, () => { if (current) setFacts(null); });
    return () => { current = false; };
  }, [client, fileId, supported]);
  if (!supported || facts === undefined) return null;
  return <section aria-label="Media properties"><h3 className="drawer-subheading">Media properties</h3>
    {facts ? <><dl className="stat-grid">{mediaFactRows(facts, contentType).map(([label, value]) =>
      <div className="stat-row" key={label}><dt>{label}</dt><dd>{value}</dd></div>)}</dl>
      <p className="muted">Read from the verified file on {formatUtc(facts.read_at_utc)}.</p></> :
      <p className="muted">{read ? "The file was read, but it states no media properties." : "Resolution, length and codecs are known after the file is read."}</p>}
    {!facts && !read && <button type="button" disabled={op.busy} onClick={() => op.run(async () => {
      setFacts((await client.probeMediaFacts(fileId)).facts ?? null); setRead(true);
    })}>{op.busy ? "Reading" : "Read from the file"}</button>}
    {op.error && <p role="alert">{op.error}</p>}
  </section>;
}

export function HistoryPanel({ client }: { client: ApiClient }) {
  const history = useResource(() => client.getDownloadHistory());
  const op = useOperation();
  const data = history.data;
  return <section className="panel"><h2>Download history</h2>
    <p className="muted">Remembers which files you downloaded, so that you can recognise them after the copy is gone. It stays on this device and is not part of backups.</p>
    <ReadStatus {...history} retry={history.refresh} loading={!data && !history.error} />
    {data && (data.enabled ? <><p><strong>On</strong> since {formatUtc(data.since_utc)}. {data.entries.toLocaleString()} of at most {data.max_entries.toLocaleString()} downloads remembered. The oldest are forgotten first.</p>
      <div className="row-inline"><ConfirmButton label="Clear history" target="clear" description="Clear the list of recorded downloads? Downloaded files are not affected."
        onConfirm={async () => history.setData(await client.clearDownloadHistory())} />
        <ConfirmButton label="Turn off" confirmLabel="Turn off and clear" target="off" description="Turn the history off and clear the list of recorded downloads?"
          onConfirm={async () => history.setData(await client.setDownloadHistory(false))} /></div></> :
      <><p><strong>Off.</strong> Nothing is recorded.</p><button type="button" disabled={op.busy}
        onClick={() => op.run(async () => history.setData(await client.setDownloadHistory(true)))}>Turn on history</button></>)}
    {op.error && <p role="alert">{op.error}</p>}
  </section>;
}
