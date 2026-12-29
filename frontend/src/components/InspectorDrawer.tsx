import { useDeferredValue, useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { ApiError, errorText, isHandedOver, type ApiClient } from "../api";
import type { ContentType, DecimalId, FileRowDto, FileSetDto, SetMemberDto, SetRowDto, VolumeGap } from "../contracts";
import { editableTarget, ignoreKey, openPopover } from "./interaction";
import { ArchivePasswords } from "./ArchivePasswords";
import { ConfirmButton } from "./ConfirmButton";
import { openMenu } from "./contextMenu";
import { useItemMenus } from "./itemMenus";
import { SectionTabs, useResource, ReadStatus } from "./WorkspacePanels";
import { exportWarnings, saveNzb } from "./NzbExchange";
import { formatUtc, plural, senderName, totalSize, typeWords } from "./format";
import { ArchiveMembers, FileActions, FileMetadata, FileProblems, FileTypeIcon, PhotoThumbnail, downloadStatus, QUEUING, fileName, relativeAge, useOperation, type FileActionHandlers } from "./FileDetails";
import { FilePreview, FileStage, PreviewFrame } from "./PanePreview";
import { DuplicateEvidence, fileSize, MediaFacts, useFileStatuses } from "./FileEvidence";
import { AlertIcon, CalendarIcon, ChevronDownIcon, ChevronLeftIcon, ChevronRightIcon, CheckCircleIcon, CloseIcon, DatabaseIcon, PreviewIcon,
  FileIcon, GroupsIcon, ImageIcon, LayersIcon, QueueIcon, ShieldIcon, TagIcon, UserIcon, PlayIcon, BookmarkIcon, FolderIcon } from "./Icons";
import { Skeleton } from "./Skeleton";
import { ProgressBar } from "./ProgressBar";
import { GroupName } from "./GroupName";
import { off } from "./tip";

const UNCHANGED = "Nothing was changed yet";

/** The least width of a picture in the filmstrip, in CSS pixels. A wider pane shows more of them. */
const FILMSTRIP_PHOTO = 72;
/** Enough files to begin with. The others of a large set are read after them, in larger parts. */
const FIRST_MEMBERS = 500, MORE_MEMBERS = 10_000;

type InspectorSet = Pick<SetRowDto, "set_id" | "content_type"> & Partial<SetRowDto>;
export type InspectorItem = FileRowDto | InspectorSet;
export interface InspectorDrawerProps extends FileActionHandlers {
  open: boolean;
  item: InspectorItem | null;
  contentType: ContentType;
  showFileTypeIcons?: boolean;
  onClose: () => void;
  onViewer: (file: FileRowDto, sequence?: readonly FileRowDto[], setId?: DecimalId) => void;
  onBrowseSet: (setId: DecimalId) => void;
  /** `file` is the one to begin with. */
  onInspectSet: (setId: DecimalId, file?: DecimalId) => void;
  /** The file that a set begins with in the pane. */
  setStart?: { set: DecimalId; file: DecimalId } | null;
  onTransfers: (id: DecimalId) => void;
  /** Opens a set rebuild in the list of crawls. */
  onViewCrawl: (id: DecimalId) => void;
  onOpenQueue: () => void;
  /** Asks whether the session is still valid, after a video did not load. */
  onSessionCheck?: () => void;
  groupName?: string;
}

export function InspectorDrawer(props: InspectorDrawerProps) {
  return props.open ? <Drawer {...props} /> : null;
}
function Drawer(props: InspectorDrawerProps) {
  const { item } = props;
  const menus = useItemMenus();
  const root = useRef<HTMLElement>(null);
  // The pane opens first. What it holds follows a moment later.
  const filled = useDeferredValue(true, false);
  useLayoutEffect(() => {
    const invoker = document.activeElement;
    root.current?.focus();
    return () => {
      queueMicrotask(() => {
        if (document.activeElement !== document.body && document.activeElement !== invoker) return;
        if (invoker instanceof HTMLElement && invoker !== document.body && invoker.isConnected && !invoker.closest("[inert], [hidden]")) {
          invoker.focus();
          if (document.activeElement === invoker) return;
        }
        document.querySelector<HTMLElement>("#main-results")?.focus();
      });
    };
  }, []);
  return <aside ref={root} tabIndex={-1} className="inspector-drawer" aria-label="Details and Set inspector" onContextMenu={e => {
    const own = { shown: true, extra: [{ label: "Close the preview pane", icon: CloseIcon, hint: "Esc", run: props.onClose }] };
    if (!item) openMenu(e, own.extra, "Preview pane");
    else if ("file_id" in item) menus.file(e, item, own);
    else menus.set(e, item, own);
  }} onKeyDown={e => {
    if (e.key === "Escape" && !e.defaultPrevented && !e.currentTarget.contains(openPopover())) { e.preventDefault(); props.onClose(); }
  }}>
    <header className="drawer-header"><span className="drawer-icon" aria-hidden="true">{!item ? <FileIcon /> : "file_id" in item ?
        <FileTypeIcon file={item} showIcons={props.showFileTypeIcons !== false} /> : <LayersIcon />}</span>
      <h2 className="grow">{!item ? "Details" : "file_id" in item ? fileName(item) : item.title ?? "Set " + item.set_id}</h2>
      <button type="button" className="icon-button" title="Close (Esc)" onClick={props.onClose}><CloseIcon /><span className="visually-hidden">Close details</span></button></header>
    {!item ? <p className="empty-note">Select a file or a set to see its details here.</p> : !filled ? <Skeleton label="Loading details…" rows={6} /> : "file_id" in item ?
      <section key={"file-" + item.file_id} aria-label="File details">
        <FilePreview client={props.client} file={item} showIcons={props.showFileTypeIcons !== false}
          onOpen={() => props.onViewer(item)} onSessionCheck={props.onSessionCheck} />
        <div className="inspector-summary"><FileProblems file={item} />{item.extension && <span>{item.extension.toUpperCase()}</span>}
          {item.post_date_utc !== null && <span>{relativeAge(item.post_date_utc)}</span>}
          <FileSize client={props.client} file={item} /></div>
        <SetsOfFile key={"sets-" + item.file_id} client={props.client} file={item} onInspectSet={props.onInspectSet} />
        <FileActions {...props} file={item}><button type="button" onClick={() => props.onViewer(item)}><PreviewIcon size={16} />Open viewer</button></FileActions>
        <h3 className="drawer-subheading">Details</h3>
        <FileMetadata client={props.client} file={item} />
        <MediaFacts key={"media-" + item.file_id} client={props.client} fileId={item.file_id} contentType={item.content_type} />
        <DuplicateEvidence key={"copies-" + item.file_id} client={props.client} fileId={item.file_id} onOpen={props.onViewer} />
        {item.content_type === "archives" && <ArchiveMembers client={props.client} fileId={item.file_id} />}
      </section> : <SetInspector key={item.set_id} {...props} set={item} />}
    {filled && (!item || "set_id" in item) && <Grouping key={props.contentType} {...props} />}
  </aside>;
}

/** The sets that a file belongs to. Each opens at this file, to go on from there. */
function SetsOfFile({ client, file, onInspectSet }: Pick<InspectorDrawerProps, "client" | "onInspectSet"> & { file: FileRowDto }) {
  const [sets, setSets] = useState<FileSetDto[]>([]);
  useEffect(() => {
    if (typeof client.listFileSets !== "function") return;
    let current = true;
    // Moving through a list passes many files. The preview is useful without this.
    const timer = window.setTimeout(() => client.listFileSets(file.file_id).then(({ sets }) => { if (current) setSets(sets.filter(set => set.files > 1)); }).catch(() => {}), 150);
    return () => { current = false; window.clearTimeout(timer); };
  }, [client, file.file_id]);
  return <>{sets.map(set => <button type="button" className="set-of-file" key={set.set_id} onClick={() => onInspectSet(set.set_id, file.file_id)}
    title="Step through all files of this set here"><LayersIcon size={18} /><span className="grow"><strong>{set.title ?? "Set " + set.set_id}</strong>
      <small>{set.position.toLocaleString()} of {plural(set.files, "file")}</small></span><ChevronRightIcon size={18} /></button>)}</>;
}

function FileSize({ client, file }: { client: ApiClient; file: FileRowDto }) {
  const statuses = useFileStatuses(client, file.known_bytes === null ? [file.file_id] : []);
  const size = fileSize(file, statuses.get(file.file_id));
  return size && <span title={file.known_bytes === null ? "By the size of its posts" : undefined}>{size}</span>;
}

function Grouping({ client, contentType, onStatus, onRefresh, onViewCrawl }: InspectorDrawerProps) {
  const { run, busy, error } = useOperation();
  const [job, setJob] = useState<DecimalId | null>(null);
  return <section className="drawer-card" aria-busy={busy}><h3>Sets of {typeWords(contentType)}</h3><p className="muted">New files join their sets by themselves. Rebuild the sets if files that belong together are apart.</p><div className="row-inline">
    <button type="button" disabled={busy} onClick={() => run(async () => {
      const r = await client.refreshGrouping(contentType);
      onStatus(`Sets rebuilt: ${r.sets_created} new, ${r.sets_updated} changed, ${r.sets_removed} removed.`);
      onRefresh();
    })}>Rebuild now</button>
    <button type="button" disabled={busy} onClick={() => run(async () => {
      const r = await client.enqueueJob({ kind: "grouping_refresh", payload: { content_type: contentType } });
      setJob(r.job_id); onStatus("Rebuilding sets in the background."); onRefresh();
    })}>Rebuild in the background</button>
    {job && <button type="button" onClick={() => onViewCrawl(job)}>Show in Groups</button>}
    {error && <p role="alert">{error}</p>}
  </div></section>;
}

function SetNotes({client, id, title}: {client: ApiClient; id: DecimalId; title: string}) {
  const notes = useResource(() => client.listBookmarks());
  const [draft,setDraft] = useState<string | null>(null);
  const op = useOperation();
  const bookmark = notes.data?.bookmarks.find(b => b.target_kind === "set" && b.target_id === id);
  const text = draft ?? bookmark?.note ?? "";
  return <><ReadStatus {...notes} loading={!notes.data} retry={notes.refresh}/>
    {notes.data && !bookmark?.note && <p>No saved notes for this set.</p>}
    <form onSubmit={e => { e.preventDefault(); void op.run(async () => {
      await client.createBookmark({ target_kind:"set", target_id:id, label:bookmark?.label ?? title, note:text.trim() });
      await notes.refresh(); setDraft(null);
    }); }}><label>Bookmark note<textarea disabled={op.busy} value={text} onChange={e => setDraft(e.target.value)}/></label>
      <button disabled={op.busy || !notes.data || draft === null} {...off(!!notes.data && draft === null && UNCHANGED)}>Save note</button></form>{op.error && <p role="alert">{op.error}</p>}</>;
}

function SetInspector({ set, setStart, client, onRefresh, onStatus, onClose, onViewer, onBrowseSet, onInspectSet, onTransfers, onOpenQueue, groupName, showFileTypeIcons, onSessionCheck }:
  InspectorDrawerProps & { set: InspectorSet }) {
  const menus = useItemMenus();
  const id = set.set_id;
  const confirmed = set.user_confirmed;
  const [membershipLocked, setMembershipLocked] = useState(set.membership_locked);
  const [sequenceLocked, setSequenceLocked] = useState(set.sequence_locked);
  useEffect(() => setMembershipLocked(set.membership_locked), [set.membership_locked]);
  useEffect(() => setSequenceLocked(set.sequence_locked), [set.sequence_locked]);
  const [members, setMembers] = useState<SetMemberDto[] | null>(null);
  const [gaps, setGaps] = useState<VolumeGap[]>([]);
  const [draft, setDraft] = useState<SetMemberDto[] | null>(null);
  const [split, setSplit] = useState<DecimalId[]>([]);
  const [splitTitle, setSplitTitle] = useState("");
  const [titleDraft, setTitle] = useState<string | null>(null);
  const [tagDraft, setTag] = useState<string | null>(null);
  const titleDirty = titleDraft !== null && titleDraft !== (set.title ?? "");
  const tagDirty = tagDraft !== null && tagDraft !== (set.set_tag ?? "");
  const title = titleDraft ?? set.title ?? "";
  const tag = tagDraft ?? set.set_tag ?? "";
  const [fetchError, setFetchError] = useState("");
  const [version, setVersion] = useState(0);
  const [tab,setTab] = useState<"Details"|"Sequence"|"Files"|"Notes">("Details");
  /** Whether every file of the set was read. */
  const [complete, setComplete] = useState(false);
  const [shown, setShown] = useState<DecimalId | null>(setStart?.set === id ? setStart.file : null);
  useEffect(() => { if (setStart?.set === id) setShown(setStart.file); }, [setStart, id]);
  const [handMade, setHandMade] = useState(false);
  const [stageWidth, setStageWidth] = useState(0);
  const [incompleteExport, setIncompleteExport] = useState<string | null>(null);
  const [queuedJob,setQueuedJob] = useState<DecimalId | null>(null);
  const mounted = useRef(false);
  const { run, busy, error } = useOperation();
  const name = set.title ?? "Set " + id;
  useEffect(() => {
    mounted.current = true;
    let current = true;
    setMembers(null); setGaps([]); setDraft(null); setSplit([]); setFetchError("");
    setComplete(false);
    const load = async () => {
      let all: SetMemberDto[] = [];
      for (let limit = FIRST_MEMBERS; current; limit = MORE_MEMBERS) {
        const { members, volume_gaps } = await client.listSetMembers(id, set.content_type, { offset: all.length, limit });
        if (!current) return;
        if (volume_gaps?.has_gaps) setGaps(previous => [...previous, ...volume_gaps.gaps]);
        const known = new Set(all.map(m => m.membership_id));
        all = [...all, ...members.filter(m => !known.has(m.membership_id))];
        setMembers(all);
        if (members.length < limit) break;
      }
      if (!current) return;
      setComplete(true);
      if (!all.length || typeof client.listFileSets !== "function") return;
      // Without the answer, only the button that takes the set apart is missing.
      client.listFileSets(all[0].file_id).then(({ sets }) => { if (current) setHandMade(sets.some(s => s.set_id === id && s.hand_made)); }).catch(() => {});
    };
    load().catch(err => { if (current) setFetchError(errorText(err, "Could not load the files of this set.")); });
    return () => { current = false; mounted.current = false; };
  }, [client, id, set.content_type, version]);
  function edit(action: () => Promise<void>) {
    return run(async () => {
      try { await action(); }
      catch (err) {
        if (err instanceof ApiError && err.status === 409) setVersion(n => n + 1);
        throw err;
      }
    });
  }
  function refreshMembers() { setVersion(n => n + 1); onRefresh(); }
  function updateLocks(patch: { membership_locked: boolean; sequence_locked?: boolean }, message: string) {
    return edit(async () => {
      await client.lockSet(id, patch);
      setMembershipLocked(patch.membership_locked);
      if (patch.sequence_locked !== undefined) setSequenceLocked(patch.sequence_locked);
      onStatus(message + " for " + name);
      onRefresh();
    });
  }
  const ordered = draft ?? members ?? [];
  const position = Math.max(0, ordered.findIndex(m => m.file_id === shown));
  const current: SetMemberDto | undefined = ordered[position];
  const total = Math.max(ordered.length, complete ? 0 : set.eligible_count ?? 0);
  const inStrip = Math.max(5, Math.min(15, Math.floor(stageWidth / (FILMSTRIP_PHOTO + 6))));
  const stripStart = Math.max(0, Math.min(position - Math.floor(inStrip / 2), ordered.length - inStrip));
  const stepped = useRef(false);
  const step = (to: number) => { if (ordered[to] && to !== position) { stepped.current = true; setShown(ordered[to].file_id); } };
  const root = useRef<HTMLElement>(null);
  const stepKey = useRef<(event: KeyboardEvent) => void>(() => {});
  stepKey.current = event => {
    const to = { ArrowLeft: position - 1, ArrowRight: position + 1, Home: 0, End: ordered.length - 1 }[event.key];
    const target = event.target as Element;
    if (to === undefined || !ordered.length || ignoreKey(event, true) || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey ||
      editableTarget(target) || target.closest("[role='tablist'], [popover], [role='separator'], video, .media-player")) return;
    event.preventDefault();
    step(to);
  };
  useLayoutEffect(() => {
    if (!stepped.current) return;
    stepped.current = false;
    // The picture and the filmstrip change with each step. The keys must work on when what had the focus is gone.
    if (document.activeElement === document.body) root.current?.closest<HTMLElement>("aside")?.focus({ preventScroll: true });
  }, [current?.file_id]);
  useEffect(() => {
    // The pane has the focus when it opens, so the keys work there at once.
    const pane = root.current?.closest<HTMLElement>("aside");
    const listener = (event: KeyboardEvent) => stepKey.current(event);
    pane?.addEventListener("keydown", listener);
    return () => pane?.removeEventListener("keydown", listener);
  }, []);
  useLayoutEffect(() => {
    if (!root.current || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => setStageWidth(root.current?.clientWidth ?? 0));
    observer.observe(root.current);
    return () => observer.disconnect();
  }, []);
  /** The menu of a file in the set, with what only applies there. */
  const fileMenu = (e: React.MouseEvent, m: SetMemberDto) => menus.file(e, m, { sequence: ordered, setId: id, extra: [
    { label: "Take out of this set", icon: CloseIcon, run: () => edit(async () => { await client.rejectSetMember(id, m.file_id); onStatus(`Took ${fileName(m)} out of ${name}.`); refreshMembers(); }) },
  ] });
  const size = complete && members ? totalSize({
    total_known_bytes: members.reduce((sum, m) => sum + (m.known_bytes ?? 0), 0),
    estimated_bytes: members.reduce((sum, m) => sum + (m.known_bytes === null ? m.posted_bytes ?? 0 : 0), 0),
    unknown_size_count: members.filter(m => m.known_bytes === null && !m.posted_bytes).length,
  }) : null;
  const senders = [...new Set(ordered.map(m => m.normalized_sender).filter(sender => sender !== null))];
  const whole = ordered.filter(m => m.completeness === "structurally_complete").length;
  const ordinals = (members ?? []).map(m => m.ordinal).sort((a, b) => a - b);
  const contiguous = ordinals.length > 0 && ordinals.every((value, i) => value === ordinals[0] + i);
  const newest = ordered.reduce<number | null>((max, m) => m.post_date_utc !== null && (max === null || m.post_date_utc > max) ? m.post_date_utc : max, null);
  const menuId = useId();
  const menuTrigger = useRef<HTMLButtonElement>(null);
  function move(index: number, delta: number) {
    const copy = ordered.slice();
    [copy[index], copy[index + delta]] = [copy[index + delta], copy[index]];
    setDraft(copy);
  }
  return <section ref={root} aria-label="Set inspector" aria-busy={busy}>
    {current && <><PreviewFrame>{size => <div className="set-stage" data-preview="" onContextMenu={e => fileMenu(e, current)}>
      <FileStage key={current.file_id} client={client} file={current} showIcons={showFileTypeIcons !== false} size={size} onOpen={() => onViewer(current, ordered, id)} onSessionCheck={onSessionCheck} />
      {ordered.length > 1 && <><span className="slide-position" role="status">{(position + 1).toLocaleString()} of {total.toLocaleString()}</span>
      <button type="button" className="slide-prev" aria-label="Previous file of the set" title="Previous (←)" aria-disabled={!position} {...off(!position && "This is the first file")} onClick={() => step(position - 1)}><ChevronLeftIcon /></button>
      <button type="button" className="slide-next" aria-label="Next file of the set" title="Next (→)" aria-disabled={position === ordered.length - 1} {...off(position === ordered.length - 1 && "This is the last file")} onClick={() => step(position + 1)}><ChevronRightIcon /></button></>}</div>}</PreviewFrame>
      {ordered.length > 1 && <div className="set-filmstrip" role="group" aria-label="Files of the set" style={{ gridTemplateColumns: `repeat(${inStrip}, minmax(0, 1fr))` }}>{ordered.slice(stripStart, stripStart + inStrip).map(m =>
        <button type="button" key={m.membership_id} onContextMenu={e => fileMenu(e, m)} aria-label={"Show " + fileName(m)} title={fileName(m)} aria-pressed={m === current} onClick={() => setShown(m.file_id)}>
          {m.content_type === "photos" ? <PhotoThumbnail file={m} client={client} width={FILMSTRIP_PHOTO} /> :
            <span className="strip-tile">{m.content_type === "videos" ? <PlayIcon /> : <FileTypeIcon file={m} showIcons={showFileTypeIcons !== false} />}<small>{m.ordinal}</small></span>}</button>)}</div>}
      <p className="stage-caption"><button type="button" className="link-button" title="Open in the viewer" onClick={() => onViewer(current, ordered, id)}>{fileName(current)}</button>
        <span className="muted">{[fileSize(current), current.post_date_utc !== null && relativeAge(current.post_date_utc)].filter(Boolean).join(" · ")}</span></p></>}
    {!current && members !== null && <div className="set-stage set-stage-empty" aria-hidden="true">
      {set.content_type === "videos" ? <PlayIcon /> : set.content_type === "photos" ? <ImageIcon /> : <FolderIcon />}</div>}
    <div className="set-retrieval"><div className="split-button"><ConfirmButton label={"Download set" + (size ? " · " + size : "")}
      confirmLabel="Download" disabled={busy || !complete || !members?.length} why={!!complete && !members?.length && "This set has no files"} target={JSON.stringify(members?.map(m => m.file_id))}
      variant="default" description={`Download ${plural(members?.length ?? 0, "file")} from ${name}?`}
      onConfirm={async () => {
        if (!members?.length) return;
        const manifest = await client.createSelection("download_entire_set", [...new Set(members.map(m => m.file_id))]);
        if (!mounted.current) return;
        const receipt = await client.enqueueManifestDownload(manifest.manifest_id);
        if (!mounted.current) return;
        if (isHandedOver(receipt)) { onStatus(QUEUING); return; }
        setQueuedJob(receipt.jobs[0]?.job_id ?? null); onStatus(downloadStatus(receipt, `Queued ${receipt.jobs.length} jobs for ${name}.`)); if (receipt.jobs.length || !receipt.already_downloaded?.length) onRefresh();
      }}/>
      <button type="button" ref={menuTrigger} className="split-toggle" popoverTarget={menuId} aria-label="More download options"><ChevronDownIcon size={16} /></button>
      <div id={menuId} popover="auto" className="panel browse-popover menu-popover" aria-label="Set download options">
        <button type="button" disabled={busy || !complete || !members?.length} {...off(!!complete && !members?.length && "This set has no files")} onClick={() => run(async () => {
          const ids = [...new Set(members!.map(m => m.file_id))];
          const r = await client.exportNzb(ids, incompleteExport === name);
          if (r.xml === null) {
            setIncompleteExport(name);
            onStatus(`${exportWarnings(r.report).join(" ")} Export again to save the incomplete NZB.`);
            return;
          }
          setIncompleteExport(null);
          saveNzb(r.xml, name);
          document.getElementById(menuId)?.hidePopover?.();
          menuTrigger.current?.focus();
          onStatus(`Exported ${r.file_count} files from ${name} to NZB.${r.report?.includes_password ? " Includes the archive password." : ""}`);
        })}><FileIcon size={16} />{incompleteExport === name ? "Export incomplete set as NZB" : "Export set as NZB"}</button>
        <button type="button" onClick={() => onBrowseSet(id)}><FolderIcon size={16} />Show as files</button>
      </div></div>
      <button className="queue-button" onClick={() => queuedJob ? onTransfers(queuedJob) : onOpenQueue()}><QueueIcon size={16} />{queuedJob ? "Show in Downloads" : "Downloads"}</button></div>
    <SectionTabs label="Set information" value={tab} tabs={["Details","Sequence","Files","Notes"] as const} change={setTab}
      labels={{ Sequence: "Order", Files: members ? `Files (${total.toLocaleString()})` : "Files" }}>
    {tab === "Details" && <><div className="row-inline">
      {confirmed && <span className="badge">Confirmed</span>}
      {membershipLocked && <span className="badge">Files locked</span>}
      {sequenceLocked && <span className="badge">Order locked</span>}
    </div><dl className="set-facts">
      <div><dt><UserIcon size={18} />Sender</dt><dd>{senders.map(senderName).join(", ") || "Unknown"}</dd></div>
      {groupName && <div><dt><GroupsIcon size={18} />Group</dt><dd><GroupName name={groupName} /></dd></div>}
      <div><dt><CalendarIcon size={18} />Age</dt><dd>{newest === null ? "Unknown" : <>{relativeAge(newest)} <span className="muted">({formatUtc(newest)})</span></>}</dd></div>
      <div><dt><FileIcon size={18} />Files</dt><dd>{members ? total.toLocaleString() : "—"}</dd></div>
      <div><dt><DatabaseIcon size={18} />Total size</dt><dd>{size ?? "Unknown"}</dd></div>
      <div><dt><ShieldIcon size={18} />Completeness</dt><dd>{members && complete ? <span className={"badge status-badge tone-" + (members.length && whole === members.length ? "success" : "warning")}>
        {members.length && whole === members.length ? <CheckCircleIcon size={16} /> : <AlertIcon size={16} />}
        {whole} of {members.length} complete</span> : "—"}</dd></div>
      <div><dt><TagIcon size={18} />Tag</dt><dd>{set.set_tag ?? "None"}</dd></div>
      <div><dt><LayersIcon size={18} />Set ID</dt><dd>{id}</dd></div></dl>
    {complete && members && members.length > 0 && <div className="integrity-cards">
      <div className="integrity-card" data-ok={contiguous}><LayersIcon />
        <div><strong>{contiguous ? "No numbers missing" : "Some numbers are missing"}: {ordinals[0]}–{ordinals[ordinals.length - 1]}</strong>
          <span>{contiguous ? "The files follow each other without a gap." : `${ordinals.length} files for ${ordinals[ordinals.length - 1] - ordinals[0] + 1} positions.`}</span></div>
        {contiguous ? <CheckCircleIcon /> : <AlertIcon />}</div>
      <div className="integrity-card" data-ok={whole === members.length}><ShieldIcon />
        <div><strong>{whole === members.length ? "All files complete" : "Not all files are complete"}</strong>
          <span className="integrity-summary">{whole} of {members.length} files have every part</span></div>
        {whole === members.length ? <CheckCircleIcon /> : <AlertIcon />}</div>
    </div>}
    {set.content_type === "archives" && members?.[0] && <ArchivePasswords client={client} fileId={members[0].file_id} />}
    {set.matching_count != null && <p className="muted">{set.matching_count} of {set.eligible_count} files match your filters</p>}
    {set.eligible_count != null && set.eligible_count > 0 && <ProgressBar value={set.matching_count} max={set.eligible_count} state="done" label="Share of files that match your filters" />}
    <div className="row-inline"><button type="button" onClick={() => onBrowseSet(id)}><FolderIcon size={16} />Show as files</button>
      <button type="button" disabled={busy} onClick={() => run(async () => {
        const existing = (await client.listBookmarks()).bookmarks.some(b => b.target_kind === "set" && b.target_id === id);
        if (!existing) await client.createBookmark({ target_kind: "set", target_id: id, label: name });
        onStatus("Bookmarked " + name);
      })}><BookmarkIcon size={16} />Bookmark</button>
      {handMade && <ConfirmButton label="Take the set apart" variant="default" confirmLabel="Take apart" target={id} disabled={busy}
        description={`Take ${name} apart? Its files stay in the catalog.`} onConfirm={() => run(async () => {
          await client.dissolveSet(id);
          onStatus(`${name} was taken apart.`); onClose(); onRefresh();
        })} />}</div>
    </>}
    {tab === "Notes" && <SetNotes client={client} id={id} title={name}/>}
    {gaps.length > 0 && <div role="status">
      <span className="badge badge-warning status-badge">Possible missing volumes</span>
      {gaps.map((gap, i) => <p key={i} className="path"><bdi>{gap.base_name}</bdi> — missing parts {gap.missing_parts.join(", ")}
        {gap.missing_count > gap.missing_parts.length && ` and ${gap.missing_count - gap.missing_parts.length} more`}</p>)}
      <small>Each page of files is checked separately.</small>
    </div>}
    {fetchError ? <><p role="alert">{fetchError}</p><button onClick={() => setVersion(n => n + 1)}>Try again</button></> :
      members === null ? <Skeleton label="Loading files…" /> : !members.length ? <p>This set has no files to show.</p> :
      <>{(tab === "Files" || tab === "Sequence") && <ol className="member-list">{ordered.map(m => <li key={m.membership_id} onContextMenu={e => fileMenu(e, m)}>
          {tab === "Sequence" && <>{m.ordinal} · </>}<button type="button" aria-label={"View " + fileName(m)}
            onClick={() => onViewer(m, ordered, id)}>{fileName(m)}</button> · {[fileSize(m) ?? "Size unknown", m.availability === "available" ? null : m.availability.replaceAll("_", " ")].filter(Boolean).join(" · ")}
      </li>)}</ol>}
      {tab === "Sequence" && complete && <details><summary>Edit this set</summary><fieldset disabled={busy}><legend className="visually-hidden">Edit this set</legend>
        <ol className="member-list">{ordered.map((m, i) => <li className="row-inline" key={m.membership_id}>
          <label><input type="checkbox" checked={split.includes(m.file_id)} onChange={e =>
            setSplit(e.target.checked ? [...split, m.file_id] : split.filter(fid => fid !== m.file_id))} /> {fileName(m)}</label>
          <button type="button" disabled={!i} {...off(!i && "Already at the top")} aria-label={`Move ${fileName(m)} up`} onClick={() => move(i, -1)}>Up</button>
          <button type="button" disabled={i === ordered.length - 1} {...off(i === ordered.length - 1 && "Already at the bottom")} aria-label={`Move ${fileName(m)} down`} onClick={() => move(i, 1)}>Down</button>
          <ConfirmButton ariaLabel={`Remove ${fileName(m)} from the set`} label="Remove" variant="quiet" confirmLabel="Remove" target={JSON.stringify([id, m.file_id])}
            description={`Remove ${fileName(m)} from ${name}? The file stays in the catalog.`}
            onConfirm={() => edit(async () => { await client.rejectSetMember(id, m.file_id); refreshMembers(); })} />
        </li>)}</ol>
        <button type="button" disabled={!draft} {...off(!draft && "The order was not changed")} onClick={() => setDraft(null)}>Undo changes</button>
        <button type="button" disabled={!draft} {...off(!draft && "The order was not changed")} onClick={() => edit(async () => {
          await client.reorderSetMembers(id, ordered.map(m => m.file_id)); onStatus("Saved order for " + name); refreshMembers();
        })}>Save order</button>
        <label>Name of the new set (optional) <input value={splitTitle} onChange={e => setSplitTitle(e.target.value)} /></label>
        <ConfirmButton variant="default" label="Move ticked files to a new set" confirmLabel="Split set" target={JSON.stringify([id, split, splitTitle])}
          disabled={!split.length} why={!split.length && "Tick files in the list first"} description={`Move ${plural(split.length, "file")} from ${name} to ${splitTitle.trim() || "a new set"}?`}
          onConfirm={() => edit(async () => {
            const r = await client.splitSet(id, split, splitTitle.trim() || undefined);
            onStatus("Created the new set."); refreshMembers(); if (mounted.current) onInspectSet(r.set_id);
          })} />
      </fieldset></details>}</>}
    {tab === "Details" && <details><summary>Name, tag and locks</summary><fieldset disabled={busy}>
      <legend className="visually-hidden">Name, tag and locks</legend>
      <label>Name <input value={title} onChange={e => setTitle(e.target.value)} /></label>
      <label>Tag <input value={tag} onChange={e => setTag(e.target.value)} /></label>
      <button type="button" disabled={!titleDirty && !tagDirty} {...off(!titleDirty && !tagDirty && UNCHANGED)} onClick={() => edit(async () => {
        await client.lockSet(id, { ...(titleDirty && { title: title.trim() || null }),
          ...(tagDirty && { set_tag: tag.trim() || null }) });
        setTitle(null); setTag(null);
        onStatus("Updated properties for " + name); onRefresh();
      })}>Save</button>
      {(membershipLocked === undefined || sequenceLocked === undefined) && <p>It is not known whether this set is locked.</p>}
      <p>Locked files or order stay as they are when sets are rebuilt. Locking the order also locks the files.</p>
      <button type="button" onClick={() => updateLocks(membershipLocked ? { membership_locked: false, sequence_locked: false } : { membership_locked: true }, membershipLocked ? "Unlocked the files" : "Locked the files")}>
        {membershipLocked ? "Unlock files" : "Lock files"}</button>
      <button type="button" onClick={() => updateLocks({ membership_locked: true, sequence_locked: !sequenceLocked }, sequenceLocked ? "Unlocked the order" : "Locked the order")}>
        {sequenceLocked ? "Unlock order" : "Lock order"}</button>
    </fieldset></details>}</SectionTabs>
    {error && <p role="alert">{error}</p>}
  </section>;
}
