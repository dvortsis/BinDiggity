import { useMemo, useRef, useState, type MouseEvent } from "react";
import { errorText, isHandedOver, type ApiClient } from "../api";
import type { DecimalId, DurableJobDto, PartialDownloadDto } from "../contracts";
import type { BrowseGroup, NzbIntake } from "./NzbIntake";
import { NzbArchivesView } from "./WorkflowViews";
import { DownloadsFolder, NOT_OPENED, SavedFileActions, useDownloadLocation } from "./SavedFiles";
import { SectionTabs, ReadStatus, useResource } from "./WorkspacePanels";
import { downloadStatus, relativeAge, useOperation } from "./FileDetails";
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
import { DownloadIcon, FolderIcon, ListIcon, PlayIcon, RefreshIcon, TrashIcon } from "./Icons";
import { Skeleton } from "./Skeleton";

/** Unused parts are removed two weeks after they last grew. */
const CLEARED_PARTS = "Takes it off this list. The parts stay on the disk for two weeks, so downloading it again goes on from there.";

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

/** Which rows of a list are ticked. With Shift, all from the last one ticked to this one. */
function useSelection(ids: readonly DecimalId[]) {
  const [chosen, setChosen] = useState<ReadonlySet<DecimalId>>(new Set());
  const anchor = useRef<DecimalId | null>(null);
  function select(id: DecimalId, range: boolean) {
    const next = new Set(chosen);
    const from = anchor.current === null ? -1 : ids.indexOf(anchor.current), to = ids.indexOf(id);
    if (range && from >= 0) for (const other of ids.slice(Math.min(from, to), Math.max(from, to) + 1)) next.add(other);
    else if (!next.delete(id)) next.add(id);
    anchor.current = id;
    setChosen(next);
  }
  return { chosen, setChosen, select };
}

/** Downloads that stopped half way. One, several or all of them can go on, leave the list, or be deleted. */
function InterruptedDownloads({ partials, jobs, client, refresh, onStatus }: {
  partials: readonly PartialDownloadDto[]; jobs: readonly DurableJobDto[]; client: ApiClient; refresh: () => void; onStatus: (text: string) => void;
}) {
  const op = useOperation();
  const working = new Set(jobs.filter(job => activeJob(job) && job.kind === "file_download").map(job => downloadTarget(job).fileId));
  const idle = partials.filter(part => !working.has(part.file_id));
  const { chosen, setChosen, select } = useSelection(idle.map(part => part.file_id));
  const selected = idle.filter(part => chosen.has(part.file_id)), all = idle.length > 0 && selected.length === idle.length;
  const bytes = (list: readonly PartialDownloadDto[]) => formatBytes(list.reduce((sum, part) => sum + part.bytes_done, 0));

  const resume = (list: readonly PartialDownloadDto[]) => op.run(async () => {
    if (list.length === 1) onStatus(downloadStatus(await client.enqueueDownload(list[0].file_id, list[0].dest_rel_path), `Queued ${list[0].dest_rel_path}.`));
    else {
      let queued = 0, failed = "";
      for (const part of list) await client.enqueueDownload(part.file_id, part.dest_rel_path).then(() => { queued += 1; }, err => { failed ||= errorText(err, "Could not resume the download."); });
      onStatus(`Queued ${plural(queued, "download")}.${failed && ` ${plural(list.length - queued, "download")} could not be resumed: ${failed}`}`);
    }
    setChosen(new Set()); refresh();
  }, "Resuming");
  const clear = (list: readonly PartialDownloadDto[]) => op.run(async () => {
    const { cleared } = await client.clearPartialDownloads(list.map(part => part.file_id));
    onStatus(cleared ? `Cleared ${plural(list.length, "interrupted download")} from the list. No file was deleted.` : "Nothing to clear.");
    setChosen(new Set()); refresh();
  }, "Clearing");
  const remove = (list: readonly PartialDownloadDto[]) => ask({
    title: `Delete ${list.length === 1 ? "this unfinished file" : plural(list.length, "unfinished file")}?`, action: `Delete ${plural(list.length, "file")}`, danger: true,
    text: <>{list.length === 1 && <><strong>{list[0].dest_rel_path}</strong>. </>}The {bytes(list)} already downloaded are deleted from the disk. Downloading {list.length === 1 ? "it" : "them"} again starts from the beginning.</>,
    run: async () => {
      const answer = await client.deleteDownloads({ partial_file_ids: list.map(part => part.file_id) });
      onStatus(isHandedOver(answer) ? "Deleting the files in the background." : answer.partials ? workResult({ kind: "delete_downloads", label: "", state: "done", result: { ...answer }, error: null }) : "Nothing was deleted. The download is running again.");
      setChosen(new Set()); refresh();
    } });
  const buttons = (list: readonly PartialDownloadDto[], every: string) => <>
    <button type="button" disabled={op.busy} onClick={() => resume(list)}><PlayIcon size={16} />Resume{every}</button>
    <button type="button" title={CLEARED_PARTS} disabled={op.busy} onClick={() => clear(list)}><ListIcon size={16} />Clear{every || " from list"}</button>
    <button type="button" title="Deletes the unfinished files from the disk" disabled={op.busy} onClick={() => remove(list)}><TrashIcon size={16} />Delete{every}…</button></>;

  return <section aria-label="Interrupted downloads"><h3>Interrupted downloads</h3>
    {op.error && <p role="alert">{op.error}</p>}{op.pending && <p className="muted" role="status">{op.pending}</p>}
    {idle.length > 0 && <div className="copy-selection">
      <SelectAll label="Select all interrupted downloads" checked={all} some={selected.length > 0} disabled={false} onChange={() => setChosen(all ? new Set() : new Set(idle.map(part => part.file_id)))} />
      <div className="toolbar-row queue-selection" role="toolbar" aria-label={selected.length ? "Selected interrupted downloads" : "All interrupted downloads"}>
        {selected.length ? <><strong>{selected.length.toLocaleString()} selected</strong>{buttons(selected, "")}<button type="button" className="quiet-btn" onClick={() => setChosen(new Set())}>Deselect all</button></>
          : <><span className="muted">{plural(idle.length, "file")}, {bytes(idle)}</span>{buttons(idle, " all")}</>}
      </div></div>}
    <ul className="copy-list local-copies">{partials.map((part, i) => {
      const running = working.has(part.file_id), name = part.dest_rel_path, ticked = !running && chosen.has(part.file_id);
      return <li key={`${part.file_id}:${i}`} className="copy-row" data-selected={ticked || undefined} onContextMenu={running ? undefined : e => openMenu(e, () => rowEntries(e.currentTarget), name)}>
        <input type="checkbox" aria-label={`Select ${name}`} data-menu-label={ticked ? "Deselect" : "Select"} disabled={running} title={running ? "It is being downloaded. See Queue." : undefined} checked={ticked} onChange={() => {}} onClick={e => select(part.file_id, e.shiftKey)} />
        <span className="job-kind-icon" aria-hidden="true"><DownloadIcon /></span>
        <div className="job-identity"><strong title={name}>{name}</strong>
          <small title={formatUtc(part.updated_at_utc)}>{relativeAge(part.updated_at_utc)}</small></div>
        <span className="state-pill" data-state={running ? "running" : "paused"}>{running ? "In progress" : "Interrupted"}</span>
        <span className="copy-size">{formatBytes(part.bytes_done)} of {part.byte_size === null ? "unknown" : formatBytes(part.byte_size)}</span>
        {!running && <div className="job-actions">
          <button type="button" aria-label={`Resume download ${name}`} disabled={op.busy} onClick={() => resume([part])}><PlayIcon size={16} />Resume</button>
          <button type="button" className="quiet-btn" title={CLEARED_PARTS} aria-label={`Clear ${name} from the list`} data-menu-label="Clear from list" disabled={op.busy} onClick={() => clear([part])}>Clear</button>
          <button type="button" className="quiet-btn" aria-label={`Delete the unfinished download ${name}`} data-menu-label="Delete…" disabled={op.busy} onClick={() => remove([part])}>Delete…</button>
        </div>}
      </li>;
    })}</ul></section>;
}

/** The files in the downloads folder. Several of them can be deleted at once. */
function LocalCopies({ copies, client, refresh, onStatus, onCatalogChanged }: {
  copies: readonly LocalCopy[]; client: ApiClient; refresh: () => void; onStatus: (text: string) => void; onCatalogChanged: () => void;
}) {
  const { chosen, setChosen, select } = useSelection(copies.map(copy => copy.local_copy_id));
  const selected = copies.filter(copy => chosen.has(copy.local_copy_id)), all = selected.length === copies.length;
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
      {Boolean(downloads?.partials?.length) && <InterruptedDownloads partials={downloads!.partials!} jobs={[...(jobs ?? []), ...downloads!.jobs]} {...{ client, refresh, onStatus }} />}
      {downloads && <LocalCopies copies={downloads.local_copies} {...{ client, refresh, onStatus, onCatalogChanged }} />}</section>}
    {tab === "NZB" && <NzbArchivesView client={client} jobs={downloads?.jobs ?? jobs ?? []} intake={nzbIntake} selectedFileIds={selectedFileIds} onTransfersChanged={refresh} onBrowseGroup={onBrowseGroup} />}
    {tab === "Cache" && <Cache client={client} refresh={refresh} />}
    {tab === "Presets" && <PresetsPanel client={client} />}
    {tab === "History" && <HistoryPanel client={client} />}
  </SectionTabs>;
}
