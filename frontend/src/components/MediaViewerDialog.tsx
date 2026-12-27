import { useCallback, useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore } from "react";
import { errorText } from "../api";
import type { DecimalId, FileRowDto, SetRowDto } from "../contracts";
import { canDetach, type EndBehavior, type PlaybackPosition, type ViewerState } from "../viewer/handoff";
import { MediaPlayer } from "../viewer/MediaPlayer";
import { PillSelect } from "./PillSelect";
import { ArchiveMembers, FileActions, fileName, type FileActionHandlers } from "./FileDetails";
import { ChevronLeftIcon, ChevronRightIcon, CloseIcon, DockIcon, ExternalIcon, MaximizeIcon, MinimizeIcon, SlideshowIcon } from "./Icons";
import { editableTarget, ignoreKey, Modal } from "./interaction";
import { useItemMenus } from "./itemMenus";
import { useSingleCharacterShortcuts } from "./ShortcutsDialog";
import { off } from "./tip";

const AT_FIRST = "This is the first file", AT_LAST = "This is the last file";

export const SLIDESHOW_INTERVAL_MS = 4000;

export interface MediaViewerDialogProps extends FileActionHandlers {
  file: FileRowDto;
  sequence?: readonly FileRowDto[];
  setId?: DecimalId;
  sets?: readonly SetRowDto[];
  /** Present when the viewer continues from another window. */
  resume?: ViewerState;
  docked?: boolean;
  onDockedChange?: (docked: boolean) => void;
  /** Absent where a separate window makes no sense, such as inside one. */
  onDetach?: (state: ViewerState) => Promise<boolean>;
  /** Set in a separate window: the viewer fills the page instead of opening over it. */
  standalone?: { onReturn: (state: ViewerState) => void; onState: (state: ViewerState) => void };
  onClose: () => void;
  onSessionCheck: () => void;
}

export function MediaViewerDialog(props: MediaViewerDialogProps) {
  return <Viewer key={JSON.stringify([props.setId, props.file.file_id])} {...props} />;
}

const endKey = "bindiggity.viewer.end";
export function savedEnd(): EndBehavior {
  try {
    const saved = localStorage.getItem(endKey);
    return saved === "next_set" || saved === "loop" ? saved : "stop";
  } catch { return "stop"; }
}

function useFullscreen(target: { current: HTMLElement | null }) {
  const active = useSyncExternalStore(listener => {
    document.addEventListener("fullscreenchange", listener);
    return () => document.removeEventListener("fullscreenchange", listener);
  }, () => !!target.current && document.fullscreenElement === target.current);
  const toggle = useCallback(async () => {
    if (document.fullscreenElement) await document.exitFullscreen();
    else await target.current?.requestFullscreen();
  }, [target]);
  return { active, toggle, supported: !!document.fullscreenEnabled };
}

function Viewer(props: MediaViewerDialogProps) {
  const { resume, standalone, docked = false } = props;
  const [sequence, setSequence] = useState<readonly FileRowDto[]>(() =>
    resume ? resume.sequence : props.sequence?.some(f => f.file_id === props.file.file_id) ? props.sequence : [props.file]);
  const [index, setIndex] = useState(() => resume ? resume.index : sequence.findIndex(f => f.file_id === props.file.file_id));
  const [setId, setSetId] = useState(resume ? resume.setId : props.setId);
  const [playing, setPlaying] = useState(false);
  const [end, setEnd] = useState<EndBehavior>(() => resume?.end ?? savedEnd());
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  const [detaching, setDetaching] = useState(false);
  const [initial, setInitial] = useState<{ id: DecimalId; at: PlaybackPosition } | null>(() =>
    resume?.position ? { id: resume.sequence[resume.index].file_id, at: resume.position } : null);
  const position = useRef<(() => PlaybackPosition | undefined) | null>(null);
  const body = useRef<HTMLDivElement>(null);
  const fullscreen = useFullscreen(body);
  const menus = useItemMenus();
  const singleChar = useSingleCharacterShortcuts();
  const generation = useRef(0);
  const fetching = useRef(false);
  const file = sequence[index];
  const displayed = useRef<DecimalId | null>(file.file_id);
  const currentSequence = useRef(sequence);
  useLayoutEffect(() => {
    displayed.current = file.file_id;
    currentSequence.current = sequence;
    return () => { displayed.current = null; };
  }, [file.file_id, sequence]);
  useLayoutEffect(() => () => { generation.current++; }, []);
  function stop() {
    generation.current++;
    setPlaying(false);
  }
  const sets = resume?.sets ?? props.sets;
  const setIndexInResults = sets?.findIndex(s => s.set_id === setId) ?? -1;
  const nextSet = setIndexInResults < 0 ? undefined : sets?.[setIndexInResults + 1];
  async function step(delta: 1 | -1, manual: boolean) {
    if (fetching.current) return;
    if (manual) setPlaying(false);
    setError("");
    const next = index + delta;
    if (next >= 0 && next < sequence.length) { setIndex(next); return; }
    if (end === "loop") { setIndex((next + sequence.length) % sequence.length); return; }
    if (delta < 0 || end !== "next_set" || !nextSet) { stop(); return; }
    const request = ++generation.current;
    fetching.current = true;
    setLoading(true);
    try {
      const { members } = await props.client.listSetMembers(nextSet.set_id, nextSet.content_type);
      if (generation.current !== request) return;
      if (!members.length) { setError("The next set has no files to show."); stop(); return; }
      setSetId(nextSet.set_id); setSequence(members); setIndex(0);
      props.onStatus(`Opened set ${nextSet.title ?? nextSet.set_id}.`);
    } catch (err) {
      if (generation.current === request) { setError(errorText(err, "Could not load the next set.")); stop(); }
    } finally {
      fetching.current = false;
      if (displayed.current !== null) setLoading(false);
    }
  }
  const advance = useRef(step);
  useLayoutEffect(() => { advance.current = step; });
  const video = file.content_type === "videos";
  useEffect(() => {
    // A video moves on when it ends, so the timer would only cut it short.
    if (!playing || loading || video) return;
    const timer = window.setInterval(() => void advance.current(1, false), SLIDESHOW_INTERVAL_MS);
    return () => window.clearInterval(timer);
  }, [playing, loading, video]);


  const state = (): ViewerState => ({ sequence, index, setId, end, position: position.current?.(),
    sets: sets?.map(set => ({ ...set })) });
  const report = useRef(() => {});
  useLayoutEffect(() => { report.current = () => standalone?.onState(state()); });
  useEffect(() => {
    if (!standalone) return;
    report.current();
    const timer = window.setInterval(() => report.current(), 2000);
    return () => window.clearInterval(timer);
  }, [!!standalone, file.file_id, end]);

  // Tell the server what is next and previous. It decides whether fetching early is allowed.
  const { client } = props;
  useEffect(() => {
    if (typeof client.declareViewerScope !== "function") return;
    const near = [sequence[index + 1], sequence[index + 2], sequence[index - 1]].filter(f => f && isMedia(f)).map(f => f.file_id);
    const timer = window.setTimeout(() => {
      void client.declareViewerScope({ generation: ++scopeGeneration, current: file.file_id, candidates: near }).catch(() => { /* Optional work. */ });
    }, SCOPE_DELAY_MS);
    return () => window.clearTimeout(timer);
  }, [client, sequence, index, file.file_id]);

  async function detach() {
    if (!props.onDetach || detaching) return;
    const current = state();
    const media = body.current?.querySelector("video");
    const wasPlaying = !!media && !media.paused;
    media?.pause();
    setDetaching(true); setError("");
    if (document.fullscreenElement) await document.exitFullscreen().catch(() => {});
    const moved = await props.onDetach(current);
    if (moved || displayed.current === null) return;
    setDetaching(false);
    setError("The separate window did not open. Allow pop-ups for this address, then try again.");
    if (wasPlaying) void media.play()?.catch(() => {});
  }
  function toggleFullscreen() { void fullscreen.toggle().catch(err => setError(errorText(err, "Full screen is not available."))); }

  const keys = (e: React.KeyboardEvent) => {
    if (ignoreKey(e.nativeEvent, true) || e.ctrlKey || e.altKey || e.shiftKey) return;
    // Arrow keys belong to a focused player or field. F and D have no meaning there except in text.
    const typing = e.target instanceof Element && e.target.closest('input:not([type="range"]), textarea, select');
    if (singleChar && !typing && !e.repeat && e.key === "f" && fullscreen.supported) { e.preventDefault(); toggleFullscreen(); return; }
    if (singleChar && !typing && !e.repeat && e.key === "d" && props.onDockedChange) { e.preventDefault(); props.onDockedChange(!docked); return; }
    if (editableTarget(e.target)) return;
    if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
      e.preventDefault(); void step(e.key === "ArrowRight" ? 1 : -1, true);
    }
  };
  const unavailable = (id: DecimalId) => {
    if (displayed.current === id) props.onClose();
    else if (displayed.current !== null) {
      const removed = currentSequence.current.findIndex(f => f.file_id === id);
      setSequence(prev => prev.filter(f => f.file_id !== id));
      if (removed >= 0) setIndex(prev => removed < prev ? prev - 1 : prev);
    }
    props.onUnavailable(id);
  };
  const atFirst = index === 0 && end !== "loop";
  const atLast = index === sequence.length - 1 && end !== "loop" && !(nextSet && end === "next_set");
  const fileMenu = (e: React.MouseEvent) => menus.file(e, file, { sequence, setId, opened: true, onUnavailable: unavailable, extra: [
    sequence.length > 1 && { label: "Next", hint: "→", icon: ChevronRightIcon, disabled: loading || atLast, why: atLast && AT_LAST, run: () => step(1, true) },
    sequence.length > 1 && { label: "Previous", hint: "←", icon: ChevronLeftIcon, disabled: loading || atFirst, why: atFirst && AT_FIRST, run: () => step(-1, true) },
    fullscreen.supported && { label: fullscreen.active ? "Exit full screen" : "Full screen", hint: "F", icon: fullscreen.active ? MinimizeIcon : MaximizeIcon, run: toggleFullscreen },
    !!props.onDockedChange && !fullscreen.active && { label: docked ? "Expand" : "Dock in the corner", hint: "D", icon: DockIcon, run: () => props.onDockedChange?.(!docked) },
    !!props.onDetach && canDetach() && { label: "Move to a separate window", icon: ExternalIcon, disabled: detaching, run: detach },
    { label: "Close", hint: "Esc", icon: CloseIcon, run: props.onClose },
  ] });
  const player = <MediaPlayer client={client} file={file} initial={initial?.id === file.file_id ? initial.at : undefined} autoPlay={playing}
        position={position} onSessionCheck={props.onSessionCheck} onEnded={() => { setInitial(null); if (playing) void step(1, false); }} />;
  const content = <div className="viewer-body" ref={body} data-fullscreen={fullscreen.active || undefined} onContextMenu={fileMenu}>
    <header><h2 id="viewer-title" title={fileName(file)}>{fileName(file)}</h2>
      {(sequence.length > 1 || nextSet) && <div className="viewer-nav">
        <button type="button" className="icon-button" title="Previous (←)" aria-label="Previous" disabled={loading || atFirst} {...off(atFirst && AT_FIRST)} onClick={() => step(-1, true)}><ChevronLeftIcon /></button>
        <span aria-live="polite">{index + 1} of {sequence.length}</span>
        <button type="button" className="icon-button" title="Next (→)" aria-label="Next" disabled={loading || atLast} {...off(atLast && AT_LAST)}
          onClick={() => step(1, true)}><ChevronRightIcon /></button>
        {isMedia(file) && <><button type="button" className="icon-button" title={playing ? "Stop slideshow" : "Start slideshow"} aria-label={playing ? "Stop slideshow" : "Start slideshow"}
          aria-pressed={playing} onClick={() => playing ? stop() : setPlaying(true)}><SlideshowIcon /><span className="wide-label">{playing ? "Stop slideshow" : "Slideshow"}</span></button>
        <PillSelect label="At end" text="At end" value={end} onChange={value => {
          const next = value as EndBehavior;
          stop(); setEnd(next);
          try { localStorage.setItem(endKey, next); } catch { /* Storage may be disabled. */ }
        }}>
          <option value="stop">Stop</option><option value="next_set">Next set</option><option value="loop">Start again</option>
        </PillSelect></>}
      </div>}
      <div className="viewer-window-actions">
        {fullscreen.supported && <button type="button" className="icon-button" aria-pressed={fullscreen.active} aria-keyshortcuts="f" onClick={toggleFullscreen}
          title={(fullscreen.active ? "Exit full screen" : "Full screen") + " (F)"} aria-label={fullscreen.active ? "Exit full screen" : "Full screen"}>
          {fullscreen.active ? <MinimizeIcon /> : <MaximizeIcon />}<span className="wide-label">{fullscreen.active ? "Exit full screen" : "Full screen"}</span></button>}
        {props.onDockedChange && !fullscreen.active && <button type="button" className="icon-button" aria-keyshortcuts="d" title={(docked ? "Expand" : "Dock in the corner") + " (D)"}
          aria-label={docked ? "Expand" : "Dock"} aria-pressed={docked} onClick={() => props.onDockedChange?.(!docked)}><DockIcon /><span className="wide-label">{docked ? "Expand" : "Dock"}</span></button>}
        {props.onDetach && canDetach() && <button type="button" className="icon-button" disabled={detaching} title={detaching ? "Opening window…" : "Open in a separate window"}
          aria-label={detaching ? "Opening window…" : "Separate window"} onClick={detach}><ExternalIcon /><span className="wide-label">Separate window</span></button>}
        {standalone && <button type="button" onClick={() => standalone.onReturn(state())}>Return to main window</button>}
        <button type="button" className="icon-button" title="Close (Esc)" aria-label="Close" autoFocus onClick={props.onClose}><CloseIcon /></button>
      </div></header>
    {error && <p role="alert">{error}</p>}
    <section key={file.file_id} aria-label="Current media">
      {isMedia(file) && player}
      <FileActions {...props} file={file} viewer onUnavailable={unavailable} />
      {file.content_type === "archives" && <ArchiveMembers client={client} fileId={file.file_id} />}
      {!isMedia(file) && player}
    </section>
  </div>;
  if (standalone) return <main className="media-viewer viewer-standalone" aria-labelledby="viewer-title" onKeyDown={keys}>{content}</main>;
  return <Modal className={"media-viewer" + (docked ? " viewer-docked" : "")} docked={docked} aria-labelledby="viewer-title"
    onDismiss={props.onClose} onKeyDown={keys}>{content}</Modal>;
}

const SCOPE_DELAY_MS = 400;
let scopeGeneration = 0;
const isMedia = (file: FileRowDto) => file.content_type === "photos" || file.content_type === "videos";
