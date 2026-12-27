import { useMemo, useRef, useState, type MouseEvent } from "react";
import { errorText, isHandedOver, type ApiClient } from "../api";
import type { DecimalId, DurableJobDto } from "../contracts";
import type { BrowseGroup, NzbIntake } from "./NzbIntake";
import { NzbArchivesView } from "./WorkflowViews";
import { DownloadsFolder, NOT_OPENED, SavedFileActions, useDownloadLocation } from "./SavedFiles";
import { SectionTabs, ReadStatus, useResource } from "./WorkspacePanels";
import { downloadStatus, relativeAge } from "./FileDetails";
import { ConfirmButton } from "./ConfirmButton";
import { workResult } from "./backgroundWork";
import { ask, openMenu } from "./contextMenu";
import { rowEntries } from "./rowEntries";
import { formatBytes, formatUtc, plural } from "./format";
import { DownloadQueue, SelectAll } from "./DownloadQueue";
import { downloadTarget, isDownloadJob, jobStateLabel, RowToggle, useOpenFile, type LocalCopy } from "./JobList";
import type { QueueFigures } from "./queueFigures";
import { activeJob, type TransfersInventory, type TransferTab } from "./useTransfers";
import { HistoryPanel } from "./FileEvidence";
import { PresetsPanel } from "./PresetDownloads";
import { DownloadIcon, FolderIcon, PlayIcon, RefreshIcon, TrashIcon } from "./Icons";
import { Skeleton } from "./Skeleton";

function CopyRow({ copy, client, refresh, onStatus, onCatalogChanged, selected, onSelect }: {
  selected: boolean; onSelect: (event: MouseEvent) => void;
  copy: LocalCopy; client: ApiClient; refresh: () => void; onStatus: (text: string) => void; onCatalogChanged: () => void;
}) {
  const [open, setOpen] = useState(false);
  const path = copy.managed_rel_path;
  const openFile = useOpenFile(client);
  const location = useDownloadLocation();
  const onDisk = copy.state === "finalized" || copy.state === "verified";
  return <li className="copy-row" data-selected={selected || undefined} onContextMenu={e => openMenu(e, () => [openFile(copy.file_id), "separator", ...rowEntries(e.currentTarget)], path)}>
    <input type="checkbox" aria-label={`Select ${path}`} data-menu-label={selected ? "Deselect" : "Select"} checked={selected} onChange={() => {}} onClick={onSelect} />
    <span className="job-kind-icon" aria-hidden="true"><FolderIcon size={18} /></span>
    <div className="job-identity"><strong title={path}>{path}</strong><small title={formatUtc(copy.verified_at_utc)}>Checked {relativeAge(copy.verified_at_utc)}</small></div>
    {onDisk ? <span /> : <span className="state-pill" data-state={copy.state}>{jobStateLabel(copy.state)}</span>}
    <span className="copy-size">{formatBytes(copy.byte_size)}</span>
    <div className="job-actions">{onDisk && <SavedFileActions client={client} copy={copy} name={path} />}<ConfirmButton variant="quiet" ariaLabel={`Delete local copy ${path}`} label="Delete" confirmLabel="Delete file" target={copy.local_copy_id}
      description={`Delete ${path} (${formatBytes(copy.byte_size)}) from disk? You can download it again.`}
      onConfirm={async () => { const r = await client.deleteLocalCopy(copy.local_copy_id); onStatus(r.deleted ? `Deleted ${path}.` : `${path} was not deleted.`); refresh(); }} />
      <RowToggle label={`Details of ${path}`} open={open} onToggle={() => setOpen(!open)} /></div>
    {open && <div className="job-details">{location?.opens_files && !copy.openable && <p className="muted">{NOT_OPENED}</p>}<dl className="stat-grid">
        <div className="stat-row"><dt>Checked</dt><dd>{formatUtc(copy.verified_at_utc)}</dd></div>
        <div className="stat-row"><dt>Checksum (BLAKE3)</dt><dd><code>{copy.blake3_hex}</code></dd></div>
        <div className="stat-row"><dt>Copy and file number</dt><dd>{copy.local_copy_id}, {copy.file_id}</dd></div>
      </dl>
      <div className="form-actions"><ConfirmButton ariaLabel={`Remove ${path} from the catalog`} label="Remove from catalog" confirmLabel="Remove" target={copy.file_id} description={`Remove ${path} from the catalog? The file on disk stays.`}
        onConfirm={async () => { await client.purgeFileMetadata(copy.file_id); onStatus(`Removed ${path} from the catalog.`); refresh(); onCatalogChanged(); }} /></div></div>}
  </li>;
}

/** The files in the downloads folder. Several of them can be deleted at once. */
function LocalCopies({ copies, client, refresh, onStatus, onCatalogChanged }: {
  copies: readonly LocalCopy[]; client: ApiClient; refresh: () => void; onStatus: (text: string) => void; onCatalogChanged: () => void;
}) {
  const [chosen, setChosen] = useState<ReadonlySet<DecimalId>>(new Set());
  const anchor = useRef<DecimalId | null>(null);
  const selected = copies.filter(copy => chosen.has(copy.local_copy_id)), all = selected.length === copies.length;
  function select(id: DecimalId, range: boolean) {
    const next = new Set(chosen), ids = copies.map(copy => copy.local_copy_id);
    const from = anchor.current === null ? -1 : ids.indexOf(anchor.current), to = ids.indexOf(id);
    if (range && from >= 0) for (const other of ids.slice(Math.min(from, to), Math.max(from, to) + 1)) next.add(other);
    else if (!next.delete(id)) next.add(id);
    anchor.current = id;
    setChosen(next);
  }
  const files = plural(selected.length, "file");
  if (!copies.length) return null;
  return <>
    <div className="copy-selection">
      <SelectAll label="Select all local copies" checked={all} some={selected.length > 0} disabled={false} onChange={() => setChosen(all ? new Set() : new Set(copies.map(copy => copy.local_copy_id)))} />
      {selected.length ? <div className="toolbar-row queue-selection" role="toolbar" aria-label="Selected local copies">
        <strong>{selected.length.toLocaleString()} selected</strong>
        <button type="button" onClick={() => ask({ title: `Delete ${files} from the disk?`, action: `Delete ${files}`, danger: true,
          text: `That frees ${formatBytes(selected.reduce((sum, copy) => sum + copy.byte_size, 0))}. The posts stay in the catalog, so you can download ${selected.length === 1 ? "it" : "them"} again.`,
          run: async () => {
            const answer = await client.deleteDownloads({ local_copy_ids: selected.map(copy => copy.local_copy_id) });
            onStatus(isHandedOver(answer) ? "Deleting the files in the background." : workResult({ kind: "delete_downloads", label: "", state: "done", result: { ...answer }, error: null }));
            setChosen(new Set()); refresh();
          } })}><TrashIcon size={16} />Delete files…</button>
        <button type="button" className="quiet-btn" onClick={() => setChosen(new Set())}>Deselect all</button>
      </div> : <span className="muted">{plural(copies.length, "file")}, {formatBytes(copies.reduce((sum, copy) => sum + copy.byte_size, 0))}</span>}
    </div>
    <ul className="copy-list local-copies">{copies.map(copy => <CopyRow key={copy.local_copy_id} {...{ copy, client, refresh, onStatus, onCatalogChanged }}
      selected={chosen.has(copy.local_copy_id)} onSelect={event => select(copy.local_copy_id, event.shiftKey)} />)}</ul></>;
}

const CACHES = [["payload", "Files in memory"], ["thumbnail", "Thumbnails in memory"], ["thumbnail_disk", "Thumbnails on disk"]] as const;

function Cache({ client, refresh }: { client: ApiClient; refresh: () => void }) {
  const stats = useResource(() => client.getCacheStats());
  return <section className="panel"><div className="panel-heading"><h2>Cache</h2>
    <button type="button" className="icon-button" title="Refresh" aria-label="Refresh cache statistics" disabled={stats.pending} onClick={stats.refresh}><RefreshIcon size={16} /></button></div>
    <p className="panel-lead">Recently loaded files and thumbnails, kept so that they open faster. Thumbnails on disk stay after a restart.</p>
    <ReadStatus {...stats} loading={!stats.data && !stats.error} retry={stats.refresh} />
    {stats.data && <div className="table-scroll"><table className="data-table" aria-label="Cache statistics"><thead><tr>
      {["Category", "Entries", "Used", "Limit"].map((label, column) => <th key={label} scope="col" className={column ? "numeric" : undefined}>{label}</th>)}
    </tr></thead>
      <tbody>{CACHES.map(([key, label]) => <tr key={key}><th scope="row">{label}</th>
        <td className="numeric">{stats.data![`${key}_entries`]?.toLocaleString()}</td><td className="numeric">{formatBytes(stats.data![`${key}_bytes`])}</td><td className="numeric">{formatBytes(stats.data![`${key}_budget_bytes`])}</td></tr>)}</tbody></table></div>}
    <div className="form-actions panel-footer"><ConfirmButton label="Empty cache" target="payload and thumbnail cache" description="Empty the cache? Files and thumbnails are loaded again when you open them."
      onConfirm={async () => { const res = await client.purgeCache(); stats.setData(res.stats); refresh(); }} /></div></section>;
}

export function TransfersView({ client, mode, tab, setTab, inventory, figures, nzbIntake, selectedFileIds, onCatalogChanged, onStatus, onBrowseGroup, focusJob }: {
  focusJob: DecimalId | null; mode: "queue" | "downloads";
  client: ApiClient; tab: TransferTab; setTab: (v: TransferTab) => void; inventory: TransfersInventory; figures?: QueueFigures; nzbIntake: NzbIntake; onBrowseGroup: BrowseGroup;
  selectedFileIds: DecimalId[]; onCatalogChanged: () => void; onStatus: (value: string) => void;
}) {
  const { jobs, downloads, jobsError, downloadsError, jobsStale, downloadsStale, refresh, busy } = inventory;
  const downloadJobs = useMemo(() => jobs && jobs.filter(isDownloadJob), [jobs]);
  /** The file that a finished download left on the disk. */
  function savedBy(job: DurableJobDto) {
    if (job.kind !== "file_download" || job.state !== "succeeded") return undefined;
    const { fileId, path } = downloadTarget(job);
    return downloads?.local_copies.find(copy => copy.file_id === fileId && copy.state === "finalized" && copy.managed_rel_path === `downloads/${path}`);
  }
  const refreshButton = <button type="button" className="icon-button" title="Refresh" aria-label="Refresh" disabled={busy} onClick={refresh}><RefreshIcon size={16} /></button>;

  if (mode === "queue") return <div className="workspace-section queue-page">
    <DownloadQueue client={client} jobs={downloadJobs} error={jobsError} stale={jobsStale} figures={figures} focusJob={focusJob} copyOf={savedBy} refresh={refresh} status={onStatus} />
  </div>;
  return <SectionTabs label="Downloads" value={tab} tabs={["Local copies", "NZB", "Cache", "Presets", "History"] as const} change={setTab}>
    {tab === "Local copies" && <section className="panel"><div className="panel-heading"><h2>Local copies</h2>{refreshButton}</div>
      <DownloadsFolder client={client} />
      {!downloads && !downloadsError && <Skeleton label="Loading local copies…" />}
      {downloadsError && <p role="alert">{downloadsError} {downloadsStale ? "The list below is the last one that loaded." : ""}</p>}
      {downloads?.local_copies.length === 0 && <p className="empty-note">Nothing downloaded yet. Files you download are listed here.</p>}
      {Boolean(downloads?.partials?.length) && <section aria-label="Interrupted downloads"><h3>Interrupted downloads</h3>
        <ul className="copy-list">{downloads!.partials!.map((part, i) => {
          const running = [...(jobs ?? []), ...downloads!.jobs].some(job => activeJob(job) && job.kind === "file_download" && downloadTarget(job).fileId === part.file_id);
          return <li key={`${part.file_id}:${i}`} className="copy-row">
            <span className="job-kind-icon" aria-hidden="true"><DownloadIcon /></span>
            <div className="job-identity"><strong>{part.dest_rel_path}</strong>
              <small title={formatUtc(part.updated_at_utc)}>{relativeAge(part.updated_at_utc)}</small></div>
            <span className="state-pill" data-state={running ? "running" : "paused"}>{running ? "In progress" : "Interrupted"}</span>
            <span className="copy-size">{formatBytes(part.bytes_done)} of {part.byte_size === null ? "unknown" : formatBytes(part.byte_size)}</span>
            {!running && <div className="job-actions">
              <button type="button" aria-label={`Resume download ${part.dest_rel_path}`} onClick={() => {
                client.enqueueDownload(part.file_id, part.dest_rel_path)
                  .then(receipt => { onStatus(downloadStatus(receipt, `Queued ${part.dest_rel_path}.`)); refresh(); }, err => onStatus(errorText(err, "Could not resume the download.")));
              }}><PlayIcon size={16} />Resume</button>
              <ConfirmButton variant="quiet" ariaLabel={`Delete the unfinished download ${part.dest_rel_path}`} label="Delete" confirmLabel="Delete unfinished file" target={part.file_id}
                description={`Delete the unfinished file of ${part.dest_rel_path}? The ${formatBytes(part.bytes_done)} already downloaded are lost.`}
                onConfirm={async () => { await client.discardPartialDownload(part.file_id); onStatus(`Deleted the unfinished file of ${part.dest_rel_path}.`); refresh(); }} />
            </div>}
          </li>;
        })}</ul></section>}
      {downloads && <LocalCopies copies={downloads.local_copies} {...{ client, refresh, onStatus, onCatalogChanged }} />}</section>}
    {tab === "NZB" && <NzbArchivesView client={client} jobs={downloads?.jobs ?? jobs ?? []} intake={nzbIntake} selectedFileIds={selectedFileIds} onTransfersChanged={refresh} onBrowseGroup={onBrowseGroup} />}
    {tab === "Cache" && <Cache client={client} refresh={refresh} />}
    {tab === "Presets" && <PresetsPanel client={client} />}
    {tab === "History" && <HistoryPanel client={client} />}
  </SectionTabs>;
}
