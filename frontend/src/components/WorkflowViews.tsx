import { useRef, useState } from "react";
import { type ApiClient, arrayField, errorText } from "../api";
import type {
  ArchiveEntryDto,
  DecimalId,
  NzbDocument,
  NzbExportDto,
  NzbPreviewDto,
} from "../contracts";
import { NzbExportResult, readNzbFile, SupplementalNzb } from "./NzbExchange";
import { formatBytes, formatUtc } from "./StorageBackupPanel";

export function validTargetId(value: string) {
  const digits = value.trim().replace(/^0+/, "");
  return /^[1-9]\d{0,18}$/.test(digits) && BigInt(digits) <= 9223372036854775807n;
}

export function ArchiveEntriesTable({ entries }: { entries: ArchiveEntryDto[] }) {
  if (entries.length === 0) return <p className="status-banner">No archive members recorded.</p>;
  return (
    <table className="data-table" aria-label="Archive members">
      <thead>
        <tr><th scope="col">Member</th><th scope="col">Format</th><th scope="col">Size</th><th scope="col">Packed</th><th scope="col">Encrypted</th></tr>
      </thead>
      <tbody>
        {entries.map((e) => (
          <tr key={e.entry_id}>
            <td>{e.member_path}<details><summary>Member details</summary>
              <small>Entry {e.entry_id} · File {e.file_id} · Observed {formatUtc(e.observed_at_utc)}</small>
            </details></td>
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

/** A huge NZB would otherwise add a table row for each of its files. */
const MAX_PREVIEW_ROWS = 500;

export interface NzbArchivesViewProps {
  client: ApiClient;
  selectedFileIds: DecimalId[];
  onCatalogChanged: () => void;
  onTransfersChanged?: () => void;
}

/** NZB intake (preview/import), export, supplemental attach, and archive member inspection. */
export function NzbArchivesView({ client, selectedFileIds, onCatalogChanged, onTransfersChanged }: NzbArchivesViewProps) {
  const [nzb, setNzb] = useState<NzbDocument>("");
  const [groupName, setGroupName] = useState("");
  const [preview, setPreview] = useState<NzbPreviewDto | null>(null);
  const [exported, setExported] = useState<NzbExportDto | null>(null);
  const [jobId, setJobId] = useState("");
  const [archiveFileId, setArchiveFileId] = useState("");
  const [entries, setEntries] = useState<ArchiveEntryDto[] | null>(null);
  const [message, setMessage] = useState("");

  const xmlRevision = useRef(0);
  const archiveRevision = useRef(0);
  const [writing, setWriting] = useState(false);
  const writeLock = useRef(false);
  const [previewPending, setPreviewPending] = useState(false);
  const [inspectPending, setInspectPending] = useState(false);
  const [exportPending, setExportPending] = useState(false);
  const selection = selectedFileIds.join(",");
  const selectionRef = useRef(selection);
  selectionRef.current = selection;
  const feedbackRevision = useRef(0);
  type Report = (message: string) => void;
  const guard = async (action: (report: Report) => Promise<void>, failure: string, current = () => true) => {
    const revision = ++feedbackRevision.current;
    const report: Report = text => {
      if (current() && revision === feedbackRevision.current) setMessage(text);
    };
    try {
      await action(report);
    } catch (err) {
      report(`Error: ${errorText(err, failure)}`);
    }
  };

  async function write(action: (report: Report) => Promise<void>, failure: string) {
    if (writeLock.current) return;
    writeLock.current = true; setWriting(true);
    try { await guard(action, failure); }
    finally { writeLock.current = false; setWriting(false); }
  }
  const hasXml = typeof nzb !== "string" || nzb.trim().length > 0;
  function exportSelected(allowIncomplete: boolean) {
    setExportPending(true);
    void guard(async report => {
      const res = await client.exportNzb(selectedFileIds, allowIncomplete);
      if (selectionRef.current !== selection) return;
      setExported(res);
      report(res.xml === null ? "Some parts are missing. Review the warnings before exporting." : `Exported ${res.file_count} file(s) to NZB`);
    }, "NZB export failed", () => selectionRef.current === selection).finally(() => setExportPending(false));
  }

  return (
    <div className="section-columns">
      <p className="status-banner section-message" aria-live="polite">{message}</p>

      <section className="panel" aria-labelledby="nzb-intake-heading">
        <h2 id="nzb-intake-heading">NZB Intake</h2>
        <label className="stacked-label">
          NZB file
          <input aria-label="NZB file" type="file" disabled={writing} accept=".nzb" onChange={(e) => {
            const file = e.target.files?.[0];
            if (!file) return;
            const revision = ++xmlRevision.current;
            setNzb(""); setPreview(null);
            void guard(async report => {
              const loaded = await readNzbFile(file);
              if (revision !== xmlRevision.current) return;
              setNzb(loaded);
              report(`Loaded ${file.name}`);
            }, "Could not read NZB file", () => revision === xmlRevision.current);
          }} />
        </label>
        {typeof nzb === "string" ? <label className="stacked-label">
          NZB XML
          <textarea aria-label="NZB XML" rows={8} disabled={writing} value={nzb}
            onChange={(e) => { xmlRevision.current++; setNzb(e.target.value); setPreview(null); }} placeholder="<nzb>...</nzb>" />
        </label> : <p className="row-inline">{formatBytes(nzb.size)} NZB file loaded.
          <button type="button" disabled={writing} onClick={() => { xmlRevision.current++; setNzb(""); setPreview(null); }}>Clear</button></p>}
        <div className="field-row">
          <label>Target group (optional)<input disabled={writing} aria-label="Target group (optional)" type="text" value={groupName}
            onChange={(e) => setGroupName(e.target.value)} placeholder="alt.binaries.example" /></label></div>
        <div className="form-actions">
          <button type="button" disabled={!hasXml || previewPending || writing} onClick={() => {
            const revision = ++xmlRevision.current;
            setPreviewPending(true);
            void guard(async report => {
            const res = await client.previewNzb(nzb);
            if (revision !== xmlRevision.current) return;
            setPreview(res);
            report(`Previewed ${res.file_count} file(s)`);
          }, "NZB preview failed", () => revision === xmlRevision.current).finally(() => setPreviewPending(false));
          }}>Preview NZB</button>
          <button type="button" className="primary-btn" disabled={!hasXml || writing} onClick={() => void write(async report => {
            const res = await client.importNzb(nzb, groupName.trim() || undefined);
            report(`Imported ${res.imported_files ?? 0} file(s), ${res.imported_articles ?? 0} article(s)${res.skipped_duplicates ? `, skipped ${res.skipped_duplicates} already in the catalog` : ""}`);
            onCatalogChanged();
            onTransfersChanged?.();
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
              <dt>Files already in the catalog</dt><dd>{preview.existing_files ?? 0}</dd>
            </dl>
            <div className="table-scroll"><table className="data-table" aria-label="NZB preview files">
              <thead><tr><th scope="col">File</th><th scope="col">Type</th><th scope="col">Groups</th><th scope="col">Segments</th><th scope="col">Size</th><th scope="col">Notes</th></tr></thead>
              <tbody>
                {(preview.files ?? []).slice(0, MAX_PREVIEW_ROWS).map((f, idx) => (
                  <tr key={`${idx}:${f.subject}`}>
                    <td>{f.filename ?? f.subject}{f.filename && f.filename !== f.subject && <small className="stacked-label">{f.subject}</small>}</td>
                    <td>{f.content_type}</td>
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
          </div>
        )}
      </section>

      <section className="panel" aria-labelledby="nzb-export-heading">
        <h2 id="nzb-export-heading">Export &amp; Supplemental NZB</h2>
        <p className="status-banner">Selected files in Browse: {selectedFileIds.length}</p>
        <button type="button" disabled={selectedFileIds.length === 0 || exportPending} onClick={() => exportSelected(false)}>Export Selected NZB</button>
        {exported && <NzbExportResult result={exported} busy={exportPending} onAllow={() => exportSelected(true)} />}
        <h3>Attach to download job</h3>
        <p className="status-banner">Adds missing parts from the NZB on this page to a download.</p>
        <div className="field-row">
          <label>Supplemental job ID<input disabled={writing} aria-invalid={!!jobId && !validTargetId(jobId)}
            aria-describedby={jobId && !validTargetId(jobId) ? "job-id-error" : undefined} aria-label="Supplemental job ID" type="text" inputMode="numeric" value={jobId}
            onChange={(e) => setJobId(e.target.value)} placeholder="Job ID" /></label>
          {jobId && !validTargetId(jobId) && <small id="job-id-error">Enter a job ID from 1 through 9223372036854775807.</small>}
        </div>
        <SupplementalNzb client={client} jobId={jobId.trim()} nzb={nzb} disabled={writing || !validTargetId(jobId)}
          onAttached={text => { feedbackRevision.current++; setMessage(text); onTransfersChanged?.(); }} />
      </section>

      <details className="panel"><summary>Advanced archive lookup</summary>
        <h2>Archive Member Inspector</h2>
        <div className="field-row">
          <label>Archive file ID<input aria-invalid={!!archiveFileId && !validTargetId(archiveFileId)}
            aria-describedby={archiveFileId && !validTargetId(archiveFileId) ? "archive-id-error" : undefined} aria-label="Archive file ID" type="text" inputMode="numeric" value={archiveFileId}
            onChange={e => { archiveRevision.current++; setArchiveFileId(e.target.value); setEntries(null); }} placeholder="File ID" /></label>
          {archiveFileId && !validTargetId(archiveFileId) && <small id="archive-id-error">Enter a file ID from 1 through 9223372036854775807.</small>}
          {([false, true] as const).map((force) => (
            <button key={String(force)} type="button" disabled={inspectPending || !validTargetId(archiveFileId)}
              onClick={() => {
                const revision = ++archiveRevision.current;
                setInspectPending(true);
                void guard(async report => {
                const list = await loadArchiveEntries(client, archiveFileId.trim(), force);
                if (revision !== archiveRevision.current) return;
                setEntries(list);
                report(`Archive ${archiveFileId.trim()}: ${list.length} member(s)`);
              }, "Archive inspection failed", () => revision === archiveRevision.current).finally(() => setInspectPending(false));
              }}>
              {force ? "Re-inspect Archive" : "List Members"}
            </button>
          ))}
        </div>
        {entries && <ArchiveEntriesTable entries={entries} />}
      </details>
    </div>
  );
}
