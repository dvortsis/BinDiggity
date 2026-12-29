import { useRef, useState } from "react";
import { type ApiClient, arrayField, errorText } from "../api";
import type {
  ArchiveEntryDto,
  ArchiveEntriesDto,
  DecimalId,
  DurableJobDto,
  NzbExportDto,
} from "../contracts";
import { NzbExportResult, SupplementalNzb } from "./NzbExchange";
import { type BrowseGroup, type NzbIntake, NzbIntakePanel, useReadEntries } from "./NzbIntake";
import { formatBytes, plural } from "./format";
import { jobStateLabel, jobTitle } from "./JobList";
import { off } from "./tip";

export function validTargetId(value: string) {
  const digits = value.trim().replace(/^0+/, "");
  return /^[1-9]\d{0,18}$/.test(digits) && BigInt(digits) <= 9223372036854775807n;
}

/** `onEncrypted` leads from an encrypted member to the passwords below the table. */
export function ArchiveEntriesTable({ entries, onEncrypted }: { entries: ArchiveEntryDto[]; onEncrypted?: () => void }) {
  if (entries.length === 0) return <p className="status-banner">This archive lists no files.</p>;
  return (
    <table className="data-table" aria-label="Files in the archive">
      <thead>
        <tr><th scope="col">File</th><th scope="col">Format</th><th scope="col">Size</th><th scope="col">Packed</th><th scope="col">Encrypted</th></tr>
      </thead>
      <tbody>
        {entries.map((e) => (
          <tr key={e.entry_id}>
            <td>{e.member_path}</td>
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
export async function loadArchiveEntries(client: ApiClient, fileId: DecimalId, forceInspect = false): Promise<ArchiveEntriesDto> {
  if (!forceInspect) {
    const listed = await client.listArchiveEntries(fileId);
    if (arrayField(listed, "entries").length > 0) return listed;
  }
  const inspected = await client.inspectArchive(fileId);
  return { ...inspected, entries: arrayField<ArchiveEntryDto>(inspected, "entries") };
}

export interface NzbArchivesViewProps {
  client: ApiClient;
  jobs: readonly DurableJobDto[];
  intake: NzbIntake;
  selectedFileIds: DecimalId[];
  onTransfersChanged?: () => void;
  onBrowseGroup: BrowseGroup;
}

/** NZB import, export, and completing a download from another NZB. */
export function NzbArchivesView({ client, jobs, intake, selectedFileIds, onTransfersChanged, onBrowseGroup }: NzbArchivesViewProps) {
  const attachable = useReadEntries(intake);
  const [exported, setExported] = useState<NzbExportDto | null>(null);
  const [chosenJob, setJobId] = useState<DecimalId | null>(null);
  // A finished download has every part.
  const open = jobs.filter(job => job.kind === "file_download" && job.state !== "succeeded");
  const jobId = open.find(job => job.job_id === chosenJob)?.job_id ?? open[0]?.job_id ?? "";
  const [message, setMessage] = useState("");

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
      report(errorText(err, failure));
    }
  };

  function exportSelected(allowIncomplete: boolean) {
    setExportPending(true);
    void guard(async report => {
      const res = await client.exportNzb(selectedFileIds, allowIncomplete);
      if (selectionRef.current !== selection) return;
      setExported(res);
      report(res.xml === null ? "Some parts are missing. Read the warnings before you export." : `Exported ${plural(res.file_count, "file")}.`);
    }, "The NZB could not be made.", () => selectionRef.current === selection).finally(() => setExportPending(false));
  }

  return (
    <div className="section-columns">
      <p className={message ? "status-banner section-message" : "visually-hidden"} aria-live="polite">{message}</p>

      <NzbIntakePanel intake={intake} onBrowse={onBrowseGroup} />

      <div className="panel-column">
      <section className="panel" aria-labelledby="nzb-export-heading">
        <h2 id="nzb-export-heading">Export as NZB</h2>
        <p className="panel-lead">{selectedFileIds.length ? `${plural(selectedFileIds.length, "file")} selected in Discover.` : "Select files in Discover first. An NZB lists where their posts are."}</p>
        <button type="button" disabled={selectedFileIds.length === 0 || exportPending} {...off(!selectedFileIds.length && "Select files in Discover first")} onClick={() => exportSelected(false)}>Export selected files</button>
        {exported && <NzbExportResult result={exported} busy={exportPending} onAllow={() => exportSelected(true)} />}
      </section>
      <section className="panel" aria-labelledby="nzb-attach-heading">
        <h2 id="nzb-attach-heading">Complete a download</h2>
        <p className="panel-lead">Another NZB of the same post can hold articles that a download is missing.
          {!attachable.read.length && " Add that NZB to the list first."}{!open.length && " No download is waiting for missing parts."}</p>
        {attachable.read.length > 0 && open.length > 0 && <>
        <div className="field-row">
          {attachable.read.length > 1 && <label>NZB<select aria-label="NZB to attach" value={attachable.entry?.id} onChange={e => attachable.choose(Number(e.target.value))}>
            {attachable.read.map(entry => <option key={entry.id} value={entry.id}>{entry.name}</option>)}</select></label>}
          <label>Download<select value={jobId} onChange={e => setJobId(e.target.value)}>
            {open.map(job => <option key={job.job_id} value={job.job_id}>{jobTitle(job)} ({jobStateLabel(job.state).toLowerCase()})</option>)}</select></label>
        </div>
        <SupplementalNzb client={client} jobId={jobId} nzb={attachable.entry?.nzb ?? ""}
          onAttached={text => { feedbackRevision.current++; setMessage(text); onTransfersChanged?.(); }} /></>}
      </section></div>
    </div>
  );
}
