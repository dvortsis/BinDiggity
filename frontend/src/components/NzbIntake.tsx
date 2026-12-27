import { useCallback, useRef, useState } from "react";
import { type ApiClient, errorText } from "../api";
import type { ContentType, DecimalId, NzbDocument, NzbNewsgroup, NzbPreviewDto } from "../contracts";
import { UploadIcon } from "./Icons";
import { readNzbFile } from "./NzbExchange";
import { formatBytes, typeWords } from "./format";
import { off } from "./tip";

/** The most files one drop or one choice adds. */
export const MAX_NZB_FILES_AT_ONCE = 20;
/** The server's limit for one document (`MAX_NZB_BYTES`). Checked here to avoid a pointless upload. */
const MAX_NZB_BYTES = 192 * 1024 * 1024;
/** A huge NZB would otherwise add a table row for each of its files. */
const MAX_PREVIEW_ROWS = 500;

export interface NzbEntry {
  id: number;
  name: string;
  size: number;
  modified: number;
  state: "reading" | "ready" | "importing" | "imported";
  nzb: NzbDocument | null;
  preview: NzbPreviewDto | null;
  /** Why the last step failed. */
  error: string;
  /** What the import did. */
  result: string;
  /** Where to find the imported files. */
  newsgroup?: NzbNewsgroup | null;
}

function count(n: number, noun: string) {
  return `${n.toLocaleString()} ${noun}${n === 1 ? "" : "s"}`;
}

function nameSome(names: string[]) {
  return names.slice(0, 3).join(", ") + (names.length > 3 ? ` and ${names.length - 3} more` : "");
}

/** Whether an entry can be imported now. A failed import can be tried again. */
export function importable(entry: NzbEntry) {
  return entry.state === "ready" && entry.preview !== null;
}

export type NzbIntake = ReturnType<typeof useNzbIntake>;

/** The NZB files waiting to be imported. It belongs to the workspace, so the list survives a visit to another section. */
export function useNzbIntake(client: ApiClient, { onStatus, onImported }: {
  onStatus: (message: string) => void; onImported: () => void;
}) {
  const [entries, setEntries] = useState<NzbEntry[]>([]);
  const [note, setNote] = useState("");
  const [importing, setImporting] = useState(false);
  const importLock = useRef(false);
  const listed = useRef<NzbEntry[]>([]);
  const nextId = useRef(0);
  const reads = useRef(Promise.resolve());
  const handlers = useRef({ onStatus, onImported });
  handlers.current = { onStatus, onImported };

  const update = useCallback((change: (list: NzbEntry[]) => NzbEntry[]) => {
    listed.current = change(listed.current);
    setEntries(listed.current);
  }, []);
  const patch = useCallback((id: number, change: Partial<NzbEntry>) => {
    update(list => list.map(entry => entry.id === id ? { ...entry, ...change } : entry));
  }, [update]);

  /** Reads and previews one document. They run one at a time, because a large one takes the server seconds. */
  const read = useCallback((id: number, load: () => Promise<NzbDocument>, name?: string) => {
    reads.current = reads.current.then(async () => {
      if (!listed.current.some(entry => entry.id === id)) return;
      try {
        const nzb = await load();
        patch(id, { nzb });
        patch(id, { preview: await client.previewNzb(nzb, name), state: "ready" });
      } catch (err) {
        patch(id, { state: "ready", error: errorText(err, "This file could not be read.").replace(/^Malformed NZB: /, "This is not a valid NZB file: ") });
      }
    });
  }, [client, patch]);

  const append = useCallback((entry: Pick<NzbEntry, "name" | "size" | "modified">) => {
    const id = ++nextId.current;
    update(list => [...list, { ...entry, id, state: "reading", nzb: null, preview: null, error: "", result: "" }]);
    return id;
  }, [update]);

  const addFiles = useCallback((files: readonly File[]) => {
    const nzbs = files.filter(file => /\.nzb$/i.test(file.name));
    const others = files.filter(file => !nzbs.includes(file)).map(file => file.name);
    const fresh = nzbs.filter(file => !listed.current.some(entry =>
      entry.name === file.name && entry.size === file.size && entry.modified === file.lastModified));
    const taken = fresh.slice(0, MAX_NZB_FILES_AT_ONCE);
    const notes: string[] = [];
    if (others.length) notes.push(`${count(others.length, "file")} ${others.length === 1 ? "is not an NZB file" : "are not NZB files"}: ${nameSome(others)}.`);
    if (nzbs.length > fresh.length) notes.push(`${count(nzbs.length - fresh.length, "file")} already in the list.`);
    if (fresh.length > taken.length) notes.push(`Added the first ${taken.length} of ${fresh.length} NZB files. Add the others afterwards.`);
    setNote(notes.join(" "));
    for (const file of taken) {
      const id = append({ name: file.name, size: file.size, modified: file.lastModified });
      if (file.size > MAX_NZB_BYTES) patch(id, { state: "ready", error: `Too large. An NZB file can have up to ${formatBytes(MAX_NZB_BYTES)}.` });
      else read(id, () => readNzbFile(file), file.name);
    }
  }, [append, patch, read]);

  const addText = useCallback((xml: string) => {
    setNote("");
    read(append({ name: "Pasted NZB", size: new Blob([xml]).size, modified: Date.now() }), () => Promise.resolve(xml));
  }, [append, read]);

  const remove = useCallback((ids: readonly number[]) => {
    setNote("");
    update(list => list.filter(entry => !ids.includes(entry.id) || entry.state === "importing"));
  }, [update]);

  /** Imports each file with its own request, so that a bad one never holds back the others. */
  const importEntries = useCallback(async (ids: readonly number[], groupName: string) => {
    if (importLock.current) return;
    importLock.current = true;
    setImporting(true);
    setNote("");
    let imported = 0, failed = 0;
    for (const id of ids) {
      const entry = listed.current.find(e => e.id === id);
      if (!entry || !importable(entry) || entry.nzb === null) continue;
      patch(id, { state: "importing", error: "" });
      try {
        const res = await client.importNzb(entry.nzb, groupName.trim() || undefined, entry.name);
        imported++;
        patch(id, { state: "imported", result: `Imported ${count(res.imported_files ?? 0, "file")}, ${count(res.imported_articles ?? 0, "article")}.`
          + (res.skipped_duplicates ? ` ${res.skipped_duplicates.toLocaleString()} already in the catalog.` : "") + (res.stored_passwords ? " Saved the archive password." : "")
          + (res.newsgroup && !res.newsgroup.followed ? ` Listed under ${res.newsgroup.group_name}, which you don’t follow.` : ""), newsgroup: res.newsgroup });
      } catch (err) {
        failed++;
        patch(id, { state: "ready", error: errorText(err, "The import failed.") });
      }
    }
    importLock.current = false;
    setImporting(false);
    if (imported) handlers.current.onImported();
    if (imported || failed) {
      handlers.current.onStatus([imported && `Imported ${count(imported, "NZB file")}.`, failed && `${count(failed, "NZB file")} could not be imported.`]
        .filter(Boolean).join(" "));
    }
  }, [client, patch]);

  return { entries, note, importing, addFiles, addText, remove, importEntries };
}

function contents(preview: NzbPreviewDto) {
  const size = preview.unknown_size_files >= preview.file_count ? "size unknown"
    : (preview.unknown_size_files ? "at least " : "") + formatBytes(preview.total_declared_bytes);
  const known = preview.existing_files ?? 0;
  return `${count(preview.file_count, "file")}, ${size}` + (known ? `. ${known.toLocaleString()} already in the catalog` : "") + (preview.has_password ? ". Includes the archive password." : "");
}

function PreviewDetails({ entry, preview }: { entry: NzbEntry; preview: NzbPreviewDto }) {
  const [open, setOpen] = useState(false);
  return <details className="nzb-details" onToggle={e => setOpen(e.currentTarget.open)}>
    <summary aria-label={`Contents of ${entry.name}`}>Contents</summary>
    {open && <div className="nzb-preview">
      <dl className="stat-grid">
        <dt>Files</dt><dd>{preview.file_count.toLocaleString()}</dd>
        <dt>Articles</dt><dd>{preview.total_segments.toLocaleString()}</dd>
        <dt>Size</dt><dd>{formatBytes(preview.total_declared_bytes)}</dd>
        <dt>Files of unknown size</dt><dd>{preview.unknown_size_files.toLocaleString()}</dd>
        <dt>Files already in the catalog</dt><dd>{(preview.existing_files ?? 0).toLocaleString()}</dd>
        <dt>Articles already in the catalog</dt><dd>{preview.existing_article_overlaps.toLocaleString()}</dd>
        <dt>Size of the NZB itself</dt><dd>{formatBytes(entry.size)}</dd>
      </dl>
      <div className="table-scroll"><table className="data-table" aria-label={`Files in ${entry.name}`}>
        <thead><tr><th scope="col">File</th><th scope="col">Type</th><th scope="col">Groups</th><th scope="col">Articles</th><th scope="col">Size</th><th scope="col">Notes</th></tr></thead>
        <tbody>
          {preview.files.slice(0, MAX_PREVIEW_ROWS).map((f, idx) => (
            <tr key={`${idx}:${f.subject}`}>
              <td>{f.filename ?? f.subject}{f.filename && f.filename !== f.subject && <small className="stacked-label">{f.subject}</small>}</td>
              <td>{typeWords(f.content_type)}</td>
              <td>{f.groups.join(", ")}</td>
              <td>{f.segment_count}</td>
              <td>{f.declared_bytes === null ? "Unknown" : formatBytes(f.declared_bytes)}</td>
              <td>{[
                f.missing_segment_count ? `${f.missing_segment_count} missing` : "",
                f.duplicate_segment_count ? `${f.duplicate_segment_count} duplicates ignored` : "",
                f.download_active ? "Downloading now" : f.existing_file_id ? "Already in catalog" : "",
              ].filter(Boolean).join(", ")}</td>
            </tr>
          ))}
        </tbody>
      </table></div>
      {preview.files.length > MAX_PREVIEW_ROWS && <p>And {(preview.files.length - MAX_PREVIEW_ROWS).toLocaleString()} more files.</p>}
    </div>}
  </details>;
}

/** The type that most files have, so that Browse opens on a tab that shows them. */
function mainType({ files }: NzbPreviewDto): ContentType {
  const counts = new Map<ContentType, number>();
  for (const { content_type } of files) counts.set(content_type, (counts.get(content_type) ?? 0) + 1);
  return [...counts].sort((a, b) => b[1] - a[1])[0]?.[0] ?? "unidentified";
}

export type BrowseGroup = (group: DecimalId, type: ContentType) => void;

function EntryRow({ entry, showImport, busy, onImport, onRemove, onBrowse }: {
  entry: NzbEntry; showImport: boolean; busy: boolean; onImport: () => void; onRemove: () => void; onBrowse: BrowseGroup;
}) {
  const { newsgroup, preview } = entry;
  return <li className="inventory-row">
    <div className="grow">
      <strong className="nzb-name">{entry.name}</strong>
      {entry.preview && <small>{contents(entry.preview)}</small>}
      {entry.state === "reading" && <small>Reading {formatBytes(entry.size)}…</small>}
      {entry.state === "importing" && <small>Importing…</small>}
      {entry.result && <small>{entry.result}</small>}
      {newsgroup && preview && <button type="button" className="link-button" aria-label={`Browse ${newsgroup.group_name} for ${entry.name}`}
        onClick={() => onBrowse(newsgroup.group_id, mainType(preview))}>Browse {newsgroup.group_name}</button>}
      {entry.error && <small className="nzb-error">{entry.error}</small>}
    </div>
    {entry.state === "imported" && <span className="state-pill" data-state="succeeded">Imported</span>}
    {entry.error && <span className="state-pill" data-state="failed">{entry.preview ? "Not imported" : "Can’t read"}</span>}
    <div className="row-actions">
      {showImport && importable(entry) && <button type="button" aria-label={`Import ${entry.name}`} disabled={busy} onClick={onImport}>Import</button>}
      <button type="button" aria-label={`Remove ${entry.name}`} disabled={entry.state === "importing"} onClick={onRemove}>Remove</button>
    </div>
    {entry.preview && <PreviewDetails entry={entry} preview={entry.preview} />}
  </li>;
}

/** Chooses, previews and imports NZB files. Nothing is imported until the person asks for it. */
export function NzbIntakePanel({ intake, onBrowse }: { intake: NzbIntake; onBrowse: BrowseGroup }) {
  const { entries, note, importing } = intake;
  const [groupName, setGroupName] = useState("");
  const [pasted, setPasted] = useState("");
  const heading = useRef<HTMLHeadingElement>(null);
  const ready = entries.filter(importable);
  const reading = entries.filter(entry => entry.state === "reading").length;
  const unreadable = entries.filter(entry => entry.error && !entry.preview).length;
  function remove(ids: number[]) {
    intake.remove(ids);
    // The button that had the focus is gone with its row.
    heading.current?.focus();
  }
  return <section className="panel" aria-labelledby="nzb-intake-heading">
    <h2 id="nzb-intake-heading" ref={heading} tabIndex={-1}>Import NZB files</h2>
    <label className="nzb-picker">
      <UploadIcon />
      <span>Choose NZB files or drop them here</span>
      <input className="visually-hidden" type="file" multiple accept=".nzb" onChange={e => {
        intake.addFiles([...e.target.files ?? []]);
        // Lets the same file be chosen again after it was removed from the list.
        e.target.value = "";
      }} />
    </label>
    <p role="status" className="nzb-note">{note}</p>
    <p role="status" className="visually-hidden">{entries.length > 0 && (reading ? `Reading ${count(reading, "NZB file")}.`
      : [`${count(ready.length, "NZB file")} ready to import.`, unreadable && `${count(unreadable, "file")} can’t be read.`].filter(Boolean).join(" "))}</p>
    {entries.length > 0 && <>
      <ul className="member-list" aria-label="NZB files">{entries.map(entry => <EntryRow key={entry.id} entry={entry} busy={importing} onBrowse={onBrowse}
        showImport={ready.length > 1} onImport={() => void intake.importEntries([entry.id], groupName)} onRemove={() => remove([entry.id])} />)}</ul>
      <div className="field-row">
        <label>Only this newsgroup (optional)<input type="text" disabled={importing} value={groupName} aria-describedby="nzb-group-help"
          onChange={e => setGroupName(e.target.value)} placeholder="alt.binaries.example" /></label>
        <small id="nzb-group-help">Leaves out NZB files with posts from other newsgroups.</small>
      </div>
      <div className="form-actions">
        <button type="button" className="primary-btn" disabled={!ready.length || reading > 0 || importing} {...off(!ready.length && !reading && !importing && "Nothing in the list can be imported")}
          onClick={() => void intake.importEntries(ready.map(entry => entry.id), groupName)}>
          {ready.length > 1 ? `Import all ${ready.length} NZB files` : "Import NZB"}</button>
        {entries.length > 1 && <button type="button" disabled={importing} onClick={() => remove(entries.map(entry => entry.id))}>Clear list</button>}
      </div>
    </>}
    <details className="nzb-paste"><summary>Paste NZB text instead</summary>
      <label className="stacked-label">NZB XML<textarea rows={6} value={pasted} onChange={e => setPasted(e.target.value)} placeholder="<nzb>...</nzb>" /></label>
      <button type="button" disabled={!pasted.trim()} {...off(!pasted.trim() && "Paste the text of an NZB first")} onClick={() => { intake.addText(pasted); setPasted(""); }}>Add to the list</button>
    </details>
  </section>;
}

/** Entries whose document was read, so that it can also be attached to a download. */
export function useReadEntries(intake: NzbIntake) {
  const read = intake.entries.filter(entry => entry.preview && entry.nzb !== null);
  const [chosen, setChosen] = useState<number | null>(null);
  const entry = read.find(e => e.id === chosen) ?? read[0] ?? null;
  return { read, entry, choose: setChosen };
}
