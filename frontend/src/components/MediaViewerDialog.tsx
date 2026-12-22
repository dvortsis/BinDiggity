import { useCallback, useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore } from "react";
import { errorText } from "../api";
import type { DecimalId, FileRowDto, SetRowDto } from "../contracts";
import { canDetach, type EndBehavior, type PlaybackPosition, type ViewerState } from "../viewer/handoff";
import { MediaPlayer } from "../viewer/MediaPlayer";
import { ArchiveMembers, FileActions, fileName, type FileActionHandlers } from "./FileDetails";
import { editableTarget, ignoreKey, Modal } from "./interaction";
import { useSingleCharacterShortcuts } from "./ShortcutsDialog";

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
function savedEnd(): EndBehavior {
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
      if (!members.length) { setError("The next set has no eligible members."); stop(); return; }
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
  const content = <div className="viewer-body" ref={body} data-fullscreen={fullscreen.active || undefined}>
    <header><h2 id="viewer-title">{fileName(file)}</h2>
      <button type="button" autoFocus onClick={props.onClose}>Close</button></header>
    <div className="preview-nav row-inline">
      <button type="button" disabled={loading || (index === 0 && end !== "loop")} onClick={() => step(-1, true)}>Previous</button>
      <span aria-live="polite">{index + 1} of {sequence.length}</span>
      <button type="button" disabled={loading || (index === sequence.length - 1 && end !== "loop" && !(nextSet && end === "next_set"))}
        onClick={() => step(1, true)}>Next</button>
      <button type="button" onClick={() => playing ? stop() : setPlaying(true)}>{playing ? "Stop" : "Start Slideshow"}</button>
      <label>At end <select value={end} onChange={e => {
        const next = e.target.value as EndBehavior;
        stop(); setEnd(next);
        try { localStorage.setItem(endKey, next); } catch { /* Storage may be disabled. */ }
      }}>
        <option value="stop">Stop</option><option value="next_set">Next Set</option><option value="loop">Loop</option>
      </select></label>
      <div className="viewer-window-actions row-inline">
      {fullscreen.supported && <button type="button" aria-pressed={fullscreen.active} aria-keyshortcuts="f" onClick={toggleFullscreen}>
        {fullscreen.active ? "Exit full screen" : "Full screen"}</button>}
      {props.onDockedChange && !fullscreen.active && <button type="button" aria-keyshortcuts="d" onClick={() => props.onDockedChange?.(!docked)}>{docked ? "Expand" : "Dock"}</button>}
      {props.onDetach && canDetach() && <button type="button" disabled={detaching} onClick={detach}>{detaching ? "Opening window…" : "Separate window"}</button>}
      {standalone && <button type="button" onClick={() => standalone.onReturn(state())}>Return to main window</button>}</div>
    </div>
    {error && <p role="alert">{error}</p>}
    <section key={file.file_id} aria-label="Current media">
      <MediaPlayer client={client} file={file} initial={initial?.id === file.file_id ? initial.at : undefined} autoPlay={playing}
        position={position} onSessionCheck={props.onSessionCheck} onEnded={() => { setInitial(null); if (playing) void step(1, false); }} />
      <FileActions {...props} file={file} viewer onUnavailable={id => {
        if (displayed.current === id) props.onClose();
        else if (displayed.current !== null) {
          const removed = currentSequence.current.findIndex(f => f.file_id === id);
          setSequence(prev => prev.filter(f => f.file_id !== id));
          if (removed >= 0) setIndex(prev => removed < prev ? prev - 1 : prev);
        }
        props.onUnavailable(id);
      }} />
      {file.content_type === "archives" && <ArchiveMembers client={client} fileId={file.file_id} />}
    </section>
  </div>;
  if (standalone) return <main className="media-viewer viewer-standalone" aria-labelledby="viewer-title" onKeyDown={keys}>{content}</main>;
  return <Modal className={"media-viewer" + (docked ? " viewer-docked" : "")} docked={docked} aria-labelledby="viewer-title"
    onDismiss={props.onClose} onKeyDown={keys}>{content}</Modal>;
}

const SCOPE_DELAY_MS = 400;
let scopeGeneration = 0;
const isMedia = (file: FileRowDto) => file.content_type === "photos" || file.content_type === "videos";
