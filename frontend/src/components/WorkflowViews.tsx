import { useRef, useState } from "react";
import { type ApiClient, arrayField, errorText } from "../api";
import type {
  ArchiveEntryDto,
  DecimalId,
  NzbExportDto,
} from "../contracts";
import { ArchivePasswords } from "./ArchivePasswords";
import { NzbExportResult, SupplementalNzb } from "./NzbExchange";
import { type BrowseGroup, type NzbIntake, NzbIntakePanel, useReadEntries } from "./NzbIntake";
import { formatBytes, formatUtc } from "./StorageBackupPanel";

export function validTargetId(value: string) {
  const digits = value.trim().replace(/^0+/, "");
  return /^[1-9]\d{0,18}$/.test(digits) && BigInt(digits) <= 9223372036854775807n;
}

/** `onEncrypted` leads from an encrypted member to the passwords below the table. */
export function ArchiveEntriesTable({ entries, onEncrypted }: { entries: ArchiveEntryDto[]; onEncrypted?: () => void }) {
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
            <td>{!e.encrypted ? "No" : onEncrypted ? <button type="button" className="link-btn" aria-label={`${e.member_path} is encrypted. Go to the password`} onClick={onEncrypted}>Yes</button> : "Yes"}</td>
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
  intake: NzbIntake;
  selectedFileIds: DecimalId[];
  onTransfersChanged?: () => void;
  onBrowseGroup: BrowseGroup;
}

/** NZB intake (preview/import), export, supplemental attach, and archive member inspection. */
export function NzbArchivesView({ client, intake, selectedFileIds, onTransfersChanged, onBrowseGroup }: NzbArchivesViewProps) {
  const attachable = useReadEntries(intake);
  const [exported, setExported] = useState<NzbExportDto | null>(null);
  const [jobId, setJobId] = useState("");
  const [archiveFileId, setArchiveFileId] = useState("");
  const [entries, setEntries] = useState<ArchiveEntryDto[] | null>(null);
  const [message, setMessage] = useState("");

  const archiveRevision = useRef(0);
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

      <NzbIntakePanel intake={intake} onBrowse={onBrowseGroup} />

      <section className="panel" aria-labelledby="nzb-export-heading">
        <h2 id="nzb-export-heading">Export &amp; Supplemental NZB</h2>
        <p className="status-banner">Selected files in Browse: {selectedFileIds.length}</p>
        <button type="button" disabled={selectedFileIds.length === 0 || exportPending} onClick={() => exportSelected(false)}>Export Selected NZB</button>
        {exported && <NzbExportResult result={exported} busy={exportPending} onAllow={() => exportSelected(true)} />}
        <h3>Attach to download job</h3>
        <p className="status-banner">Adds missing parts from an NZB in the list to a download.</p>
        <div className="field-row">
          {attachable.read.length > 1 && <label>NZB to attach<select value={attachable.entry?.id} onChange={e => attachable.choose(Number(e.target.value))}>
            {attachable.read.map(entry => <option key={entry.id} value={entry.id}>{entry.name}</option>)}</select></label>}
          <label>Supplemental job ID<input aria-invalid={!!jobId && !validTargetId(jobId)}
            aria-describedby={jobId && !validTargetId(jobId) ? "job-id-error" : undefined} aria-label="Supplemental job ID" type="text" inputMode="numeric" value={jobId}
            onChange={(e) => setJobId(e.target.value)} placeholder="Job ID" /></label>
          {jobId && !validTargetId(jobId) && <small id="job-id-error">Enter a job ID from 1 through 9223372036854775807.</small>}
        </div>
        <SupplementalNzb client={client} jobId={jobId.trim()} nzb={attachable.entry?.nzb ?? ""} disabled={!validTargetId(jobId)}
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
        {entries && <ArchivePasswords client={client} fileId={archiveFileId.trim()} encrypted={entries.some(e => e.encrypted)} />}
      </details>
    </div>
  );
}
