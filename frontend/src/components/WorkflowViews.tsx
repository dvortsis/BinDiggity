import { useCallback, useEffect, useState } from "react";
import { type ApiClient, arrayField, errorText } from "../api";
import type {
  ArchiveEntryDto,
  BookmarkDto,
  DecimalId,
  NzbPreviewDto,
  Presentation,
  QueryAst,
  SavedSearchDto,
  VirtualScopeDto,
} from "../contracts";
import { formatBytes } from "./StorageBackupPanel";

const PRESENTATION_IDS: readonly Presentation[] = ["grid", "details", "threaded", "gallery"];

function parseStoredQuery(json: string): QueryAst | null {
  try {
    const parsed = JSON.parse(json) as QueryAst;
    return parsed && typeof parsed === "object" && typeof parsed.content_type === "string" ? parsed : null;
  } catch {
    return null;
  }
}

function readFileText(file: File): Promise<string> {
  if (typeof file.text === "function") return file.text();
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result ?? ""));
    reader.onerror = () => reject(reader.error ?? new Error("Could not read file"));
    reader.readAsText(file);
  });
}

function asPresentation(value: string): Presentation {
  return (PRESENTATION_IDS as readonly string[]).includes(value) ? (value as Presentation) : "grid";
}

export interface SavedScopesViewProps {
  client: ApiClient;
  currentAst: QueryAst;
  presentation: Presentation;
  onOpenQuery: (ast: QueryAst, presentation: Presentation) => void;
  onJumpBookmark: (bookmark: BookmarkDto) => void;
}

/** Saved searches, bookmarks ("saved for later"), and virtual scopes with review tracking. */
export function SavedScopesView({ client, currentAst, presentation, onOpenQuery, onJumpBookmark }: SavedScopesViewProps) {
  const [searches, setSearches] = useState<SavedSearchDto[]>([]);
  const [bookmarks, setBookmarks] = useState<BookmarkDto[]>([]);
  const [scopes, setScopes] = useState<VirtualScopeDto[]>([]);
  const [searchName, setSearchName] = useState("");
  const [scopeName, setScopeName] = useState("");
  const [message, setMessage] = useState("");

  const reload = useCallback(async () => {
    const [s, b, v] = await Promise.allSettled([
      client.listSavedSearches(),
      client.listBookmarks(),
      client.listVirtualScopes(),
    ]);
    if (s.status === "fulfilled") setSearches(arrayField<SavedSearchDto>(s.value, "searches"));
    if (b.status === "fulfilled") setBookmarks(arrayField<BookmarkDto>(b.value, "bookmarks"));
    if (v.status === "fulfilled") setScopes(arrayField<VirtualScopeDto>(v.value, "scopes"));
  }, [client]);

  useEffect(() => {
    void reload();
  }, [reload]);

  const run = async (action: () => Promise<unknown>, success: string, failure: string) => {
    try {
      await action();
      setMessage(success);
      await reload();
    } catch (err) {
      setMessage(`Error: ${errorText(err, failure)}`);
    }
  };

  const openStored = (json: string, storedPresentation: string) => {
    const ast = parseStoredQuery(json);
    if (!ast) {
      setMessage("Error: stored query is not a valid QueryAst");
      return;
    }
    onOpenQuery(ast, asPresentation(storedPresentation));
  };

  return (
    <div className="section-columns">
      <p className="status-banner section-message" aria-live="polite">{message}</p>

      <section className="panel" aria-labelledby="saved-searches-heading">
        <h2 id="saved-searches-heading">Saved Searches</h2>
        <form className="row-inline" onSubmit={(e) => {
          e.preventDefault();
          const name = searchName.trim();
          if (!name) return;
          void run(() => client.createSavedSearch(name, currentAst, presentation), `Saved search "${name}"`, "Save search failed")
            .then(() => setSearchName(""));
        }}>
          <input aria-label="Saved search name" type="text" value={searchName}
            onChange={(e) => setSearchName(e.target.value)} placeholder="Name for current query..." />
          <button type="submit" className="primary-btn" disabled={!searchName.trim()}>Save Current Search</button>
        </form>
        {searches.length === 0 ? <p className="status-banner">No saved searches.</p> : (
          <ul className="member-list">
            {searches.map((s) => (
              <li key={s.search_id} className="row-inline">
                <span className="grow">{s.name} <small className="status-banner">({s.presentation})</small></span>
                <button type="button" aria-label={`Load saved search ${s.name}`}
                  onClick={() => openStored(s.query_ast_json, s.presentation)}>Load</button>
                <button type="button" className="danger-btn" aria-label={`Delete saved search ${s.name}`}
                  onClick={() => void run(() => client.deleteSavedSearch(s.search_id), `Deleted "${s.name}"`, "Delete failed")}>
                  Delete
                </button>
              </li>
            ))}
          </ul>
        )}
      </section>

      <section className="panel" aria-labelledby="bookmarks-heading">
        <h2 id="bookmarks-heading">Bookmarks / Saved for Later</h2>
        {bookmarks.length === 0 ? (
          <p className="status-banner">No bookmarks. Use Bookmark on a file or set card.</p>
        ) : (
          <ul className="member-list">
            {bookmarks.map((b) => (
              <li key={b.bookmark_id} className="row-inline">
                <span className="grow">
                  <span className="badge">{b.target_kind}</span> {b.label}
                  {b.note ? <small className="status-banner"> — {b.note}</small> : null}
                </span>
                <button type="button" aria-label={`Jump to bookmark ${b.label}`} onClick={() => onJumpBookmark(b)}>
                  Jump
                </button>
                <button type="button" className="danger-btn" aria-label={`Delete bookmark ${b.label}`}
                  onClick={() => void run(() => client.deleteBookmark(b.bookmark_id), `Removed bookmark "${b.label}"`, "Delete failed")}>
                  Delete
                </button>
              </li>
            ))}
          </ul>
        )}
      </section>

      <section className="panel" aria-labelledby="virtual-scopes-heading">
        <h2 id="virtual-scopes-heading">Virtual Scopes</h2>
        <form className="row-inline" onSubmit={(e) => {
          e.preventDefault();
          const name = scopeName.trim();
          if (!name) return;
          void run(() => client.createVirtualScope(name, currentAst), `Created scope "${name}"`, "Create scope failed")
            .then(() => setScopeName(""));
        }}>
          <input aria-label="Virtual scope name" type="text" value={scopeName}
            onChange={(e) => setScopeName(e.target.value)} placeholder="Scope name..." />
          <button type="submit" className="primary-btn" disabled={!scopeName.trim()}>Create Scope from Current Query</button>
        </form>
        {scopes.length === 0 ? <p className="status-banner">No virtual scopes.</p> : (
          <ul className="member-list">
            {scopes.map((v) => (
              <li key={v.scope_id} className="row-inline">
                <span className="grow">
                  {v.name}{" "}
                  {v.new_since_reviewed_count > 0 && (
                    <span className="badge badge-accent" aria-label={`${v.new_since_reviewed_count} new since reviewed`}>
                      {v.new_since_reviewed_count} new
                    </span>
                  )}
                </span>
                <button type="button" aria-label={`Open virtual scope ${v.name}`}
                  onClick={() => openStored(v.query_ast_json, presentation)}>Open</button>
                <button type="button" disabled={v.new_since_reviewed_count === 0}
                  onClick={() => void run(() => client.markVirtualScopeReviewed(v.scope_id), `Marked "${v.name}" reviewed`, "Mark reviewed failed")}>
                  Mark Reviewed
                </button>
              </li>
            ))}
          </ul>
        )}
      </section>
    </div>
  );
}

export function ArchiveEntriesTable({ entries }: { entries: ArchiveEntryDto[] }) {
  if (entries.length === 0) return <p className="status-banner">No archive members recorded.</p>;
  return (
    <table className="data-table" aria-label="Archive members">
      <thead>
        <tr><th>Member</th><th>Format</th><th>Size</th><th>Packed</th><th>Encrypted</th></tr>
      </thead>
      <tbody>
        {entries.map((e) => (
          <tr key={e.entry_id}>
            <td>{e.member_path}</td>
            <td>{e.format}</td>
            <td>{e.uncompressed_bytes === null ? "Unknown" : formatBytes(e.uncompressed_bytes)}</td>
            <td>{e.compressed_bytes === null ? "Unknown" : formatBytes(e.compressed_bytes)}</td>
            <td>{e.encrypted ? "Yes" : "No"}</td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

/** Lists recorded archive members, asking the sandboxed worker to inspect when none are known yet. */
export async function loadArchiveEntries(client: ApiClient, fileId: DecimalId, forceInspect = false): Promise<ArchiveEntryDto[]> {
  if (!forceInspect) {
    const listed = arrayField<ArchiveEntryDto>(await client.listArchiveEntries(fileId), "entries");
    if (listed.length > 0) return listed;
  }
  return arrayField<ArchiveEntryDto>(await client.inspectArchive(fileId), "entries");
}

export interface NzbArchivesViewProps {
  client: ApiClient;
  selectedFileIds: DecimalId[];
  onCatalogChanged: () => void;
}

/** NZB intake (preview/import), export, supplemental attach, and archive member inspection. */
export function NzbArchivesView({ client, selectedFileIds, onCatalogChanged }: NzbArchivesViewProps) {
  const [xml, setXml] = useState("");
  const [groupName, setGroupName] = useState("");
  const [preview, setPreview] = useState<NzbPreviewDto | null>(null);
  const [exportedXml, setExportedXml] = useState<string | null>(null);
  const [jobId, setJobId] = useState("");
  const [archiveFileId, setArchiveFileId] = useState("");
  const [entries, setEntries] = useState<ArchiveEntryDto[] | null>(null);
  const [message, setMessage] = useState("");

  const guard = async (action: () => Promise<void>, failure: string) => {
    try {
      await action();
    } catch (err) {
      setMessage(`Error: ${errorText(err, failure)}`);
    }
  };

  const hasXml = xml.trim().length > 0;

  return (
    <div className="section-columns">
      <p className="status-banner section-message" aria-live="polite">{message}</p>

      <section className="panel" aria-labelledby="nzb-intake-heading">
        <h2 id="nzb-intake-heading">NZB Intake</h2>
        <label className="stacked-label">
          NZB file
          <input aria-label="NZB file" type="file" accept=".nzb" onChange={(e) => {
            const file = e.target.files?.[0];
            if (!file) return;
            void guard(async () => {
              setXml(await readFileText(file));
              setPreview(null);
              setMessage(`Loaded ${file.name}`);
            }, "Could not read NZB file");
          }} />
        </label>
        <label className="stacked-label">
          NZB XML
          <textarea aria-label="NZB XML" rows={8} value={xml}
            onChange={(e) => { setXml(e.target.value); setPreview(null); }} placeholder="<nzb>...</nzb>" />
        </label>
        <div className="row-inline">
          <input aria-label="Target group (optional)" type="text" value={groupName}
            onChange={(e) => setGroupName(e.target.value)} placeholder="Target group (optional)" />
          <button type="button" disabled={!hasXml} onClick={() => void guard(async () => {
            const res = await client.previewNzb(xml);
            setPreview(res);
            setMessage(`Previewed ${res.file_count} file(s)`);
          }, "NZB preview failed")}>Preview NZB</button>
          <button type="button" className="primary-btn" disabled={!hasXml} onClick={() => void guard(async () => {
            const res = await client.importNzb(xml, groupName.trim() || undefined);
            setMessage(`Imported ${res.imported_files ?? 0} file(s), ${res.imported_articles ?? 0} article(s)`);
            onCatalogChanged();
          }, "NZB import failed")}>Import NZB</button>
        </div>
        {preview && (
          <div className="nzb-preview">
            <dl className="stat-grid">
              <dt>Files</dt><dd>{preview.file_count}</dd>
              <dt>Segments</dt><dd>{preview.total_segments}</dd>
              <dt>Declared size</dt><dd>{formatBytes(preview.total_declared_bytes)}</dd>
              <dt>Unknown-size files</dt><dd>{preview.unknown_size_files}</dd>
              <dt>Already-known articles</dt><dd>{preview.existing_article_overlaps}</dd>
            </dl>
            <table className="data-table" aria-label="NZB preview files">
              <thead><tr><th>File</th><th>Type</th><th>Groups</th><th>Segments</th><th>Size</th></tr></thead>
              <tbody>
                {(preview.files ?? []).map((f, idx) => (
                  <tr key={`${idx}:${f.subject}`}>
                    <td>{f.filename ?? f.subject}</td>
                    <td>{f.content_type}</td>
                    <td>{f.groups.join(", ")}</td>
                    <td>{f.segment_count}</td>
                    <td>{f.declared_bytes === null ? "Unknown" : formatBytes(f.declared_bytes)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </section>

      <section className="panel" aria-labelledby="nzb-export-heading">
        <h2 id="nzb-export-heading">Export &amp; Supplemental NZB</h2>
        <p className="status-banner">Selected files in Browse: {selectedFileIds.length}</p>
        <button type="button" disabled={selectedFileIds.length === 0} onClick={() => void guard(async () => {
          const res = await client.exportNzb(selectedFileIds);
          setExportedXml(typeof res.xml === "string" ? res.xml : "");
          setMessage(`Exported ${res.file_count ?? selectedFileIds.length} file(s) to NZB`);
        }, "NZB export failed")}>Export Selected NZB</button>
        {exportedXml !== null && (
          <>
            <textarea aria-label="Exported NZB" rows={6} readOnly value={exportedXml} />
            <a className="link-btn" download="schmoozenet-export.nzb"
              href={`data:application/x-nzb;charset=utf-8,${encodeURIComponent(exportedXml)}`}>Save .nzb file</a>
          </>
        )}
        <h3>Attach to download job</h3>
        <div className="row-inline">
          <input aria-label="Supplemental job ID" type="text" inputMode="numeric" value={jobId}
            onChange={(e) => setJobId(e.target.value)} placeholder="Job ID" />
          <button type="button" disabled={!hasXml || !/^\d+$/.test(jobId.trim())} onClick={() => void guard(async () => {
            const res = await client.supplementalNzb(jobId.trim(), xml);
            setMessage(`Attached supplemental NZB to job ${jobId.trim()} (+${res.added_segments ?? 0} segments)`);
          }, "Supplemental NZB failed")}>Attach Supplemental NZB</button>
        </div>
      </section>

      <section className="panel" aria-labelledby="archive-inspector-heading">
        <h2 id="archive-inspector-heading">Archive Member Inspector</h2>
        <div className="row-inline">
          <input aria-label="Archive file ID" type="text" inputMode="numeric" value={archiveFileId}
            onChange={(e) => setArchiveFileId(e.target.value)} placeholder="File ID" />
          {([false, true] as const).map((force) => (
            <button key={String(force)} type="button" disabled={!/^\d+$/.test(archiveFileId.trim())}
              onClick={() => void guard(async () => {
                const list = await loadArchiveEntries(client, archiveFileId.trim(), force);
                setEntries(list);
                setMessage(`Archive ${archiveFileId.trim()}: ${list.length} member(s)`);
              }, "Archive inspection failed")}>
              {force ? "Re-inspect Archive" : "List Members"}
            </button>
          ))}
        </div>
        {entries && <ArchiveEntriesTable entries={entries} />}
      </section>
    </div>
  );
}
