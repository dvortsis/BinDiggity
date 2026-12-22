import { useRef, useState } from "react";
import type { ApiClient } from "../api";
import type { DecimalId, NzbDocument, NzbExportDto, NzbExportReportDto, SupplementalProposalDto } from "../contracts";
import { useOperation } from "./FileDetails";
import { formatBytes } from "./StorageBackupPanel";

/** Above this, an NZB is sent and saved as a file instead of being shown as text. */
const MAX_SHOWN_XML = 1024 * 1024;

function count(n: number, noun: string) {
  return `${n.toLocaleString()} ${noun}${n === 1 ? "" : "s"}`;
}

function readText(file: File): Promise<string> {
  if (typeof file.text === "function") return file.text();
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result ?? ""));
    reader.onerror = () => reject(reader.error ?? new Error("Could not read file"));
    reader.readAsText(file);
  });
}

/** Text for a small UTF-8 file. A large or differently encoded one is kept as it is. */
export async function readNzbFile(file: File): Promise<NzbDocument> {
  if (file.size > MAX_SHOWN_XML) return file;
  const text = await readText(file);
  return text.includes("\uFFFD") ? file : text;
}

export function saveNzb(xml: string, name = "bindiggity-export") {
  const link = document.createElement("a");
  link.download = `${name}.nzb`;
  if (xml.length <= MAX_SHOWN_XML) {
    link.href = `data:application/x-nzb;charset=utf-8,${encodeURIComponent(xml)}`;
    link.click();
    return;
  }
  const url = URL.createObjectURL(new Blob([xml], { type: "application/x-nzb" }));
  link.href = url;
  link.click();
  window.setTimeout(() => URL.revokeObjectURL(url), 60_000);
}

export function exportWarnings(report: NzbExportReportDto | undefined): string[] {
  if (!report) return [];
  const warnings: string[] = [];
  if (report.incomplete_files.length) {
    warnings.push(`${count(report.incomplete_files.length, "file")} ${report.incomplete_files.length === 1 ? "is" : "are"} incomplete: ${count(report.missing_parts, "part")} missing.`);
  }
  if (report.empty_files.length) warnings.push(`${count(report.empty_files.length, "file")} without any known article will be left out.`);
  if (report.unavailable_files) warnings.push(`${count(report.unavailable_files, "file")} could not be found on your servers.`);
  if (report.unconfirmed_availability) warnings.push(`Availability of ${count(report.unconfirmed_availability, "file")} has not been checked.`);
  if (report.unnamed_files) warnings.push(`${count(report.unnamed_files, "file")} without a known filename.`);
  if (report.without_groups) warnings.push(`${count(report.without_groups, "file")} without a known newsgroup.`);
  return warnings;
}

/** The result of an export: its warnings, and the NZB or the choice to export it incomplete. */
export function NzbExportResult({ result, busy, onAllow, onDismiss }: {
  result: NzbExportDto; busy: boolean; onAllow: () => void; onDismiss?: () => void;
}) {
  const warnings = exportWarnings(result.report);
  const { xml } = result;
  return <div className="nzb-export">
    {xml !== null && result.report?.includes_password && <p>Includes the archive password.</p>}
    {warnings.length > 0 && <ul className="export-warnings" role="status">{warnings.map(text => <li key={text}>{text}</li>)}</ul>}
    {xml !== null && (xml.length <= MAX_SHOWN_XML
      ? <label className="stacked-label">Exported NZB<textarea aria-label="Exported NZB" rows={6} readOnly value={xml} /></label>
      : <p>{formatBytes(xml.length)} NZB ready to save.</p>)}
    <div className="row-inline">
      {xml === null ? <button type="button" disabled={busy} onClick={onAllow}>Export Incomplete NZB</button>
        : <button type="button" className="primary-btn" onClick={() => saveNzb(xml)}>Save .nzb file</button>}
      {onDismiss && <button type="button" onClick={onDismiss}>Dismiss</button>}
    </div>
  </div>;
}

function Proposal({ proposal }: { proposal: SupplementalProposalDto }) {
  const added = proposal.matches.reduce((n, m) => n + m.new_parts.length, 0);
  const alternatives = proposal.matches.reduce((n, m) => n + m.alternative_parts.length, 0);
  const bytes = proposal.matches.reduce((n, m) => n + m.new_declared_bytes, 0);
  if (!proposal.matches.length) return <p>No file in this NZB belongs to the download.</p>;
  return <div role="status">
    <p>Adds {count(added, "missing part")}{bytes > 0 && ` (${formatBytes(bytes)})`} and {count(alternatives, "alternative article")}.
      {" "}Missing parts: {proposal.missing_parts_before.toLocaleString()} before, {proposal.missing_parts_after.toLocaleString()} after.</p>
    {proposal.needs_confirmation && <p>This matches by filename and poster only, so the content may differ. Verified parts are never replaced.</p>}
    {proposal.unmatched_files > 0 && <p className="muted">{count(proposal.unmatched_files, "other file")} in this NZB will be ignored.</p>}
  </div>;
}

/** Reviews a supplemental NZB against one download job, then attaches it. */
export function SupplementalNzb({ client, jobId, nzb, disabled, onAttached }: {
  client: ApiClient; jobId: DecimalId; nzb: NzbDocument; disabled?: boolean; onAttached: (message: string) => void;
}) {
  const op = useOperation();
  const [review, setReview] = useState<{ nzb: NzbDocument; jobId: DecimalId; proposal: SupplementalProposalDto } | null>(null);
  const latest = useRef({ nzb, jobId });
  latest.current = { nzb, jobId };
  // A review of another document or job says nothing about this one.
  const proposal = review && review.nzb === nzb && review.jobId === jobId ? review.proposal : null;
  const empty = typeof nzb === "string" && !nzb.trim();
  return <div className="supplemental-nzb">
    <button type="button" disabled={disabled || op.busy || empty} onClick={() => op.run(async () => {
      const found = await client.previewSupplementalNzb(jobId, nzb);
      if (latest.current.nzb === nzb && latest.current.jobId === jobId) setReview({ nzb, jobId, proposal: found });
    })}>Review Supplemental NZB</button>
    {proposal && <Proposal proposal={proposal} />}
    {proposal && proposal.matches.length > 0 && <button type="button" className="primary-btn" disabled={disabled || op.busy}
      onClick={() => op.run(async () => {
        const res = await client.supplementalNzb(jobId, nzb, proposal.needs_confirmation);
        setReview(null);
        onAttached(`Job ${jobId}: added ${count(res.added_segments, "part")} and ${count(res.added_alternatives ?? 0, "alternative article")}. Retry the job to use them.`);
      })}>Attach Supplemental NZB</button>}
    {op.error && <p role="alert">{op.error}</p>}
  </div>;
}
