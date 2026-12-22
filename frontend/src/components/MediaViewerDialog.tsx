import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { errorText } from "../api";
import type { DecimalId, FileRowDto, SetRowDto } from "../contracts";
import { ArchiveMembers, FileActions, FileMetadata, fileName, type FileActionHandlers } from "./FileDetails";
import { editableTarget, ignoreKey, Modal } from "./interaction";

export const SLIDESHOW_INTERVAL_MS = 4000;

export interface MediaViewerDialogProps extends FileActionHandlers {
  file: FileRowDto;
  sequence?: readonly FileRowDto[];
  setId?: DecimalId;
  sets?: readonly SetRowDto[];
  onClose: () => void;
  onSessionCheck: () => void;
}

export function MediaViewerDialog(props: MediaViewerDialogProps) {
  return <Viewer key={JSON.stringify([props.setId, props.file.file_id])} {...props} />;
}

function Viewer(props: MediaViewerDialogProps) {
  const [sequence, setSequence] = useState<readonly FileRowDto[]>(() =>
    props.sequence?.some(f => f.file_id === props.file.file_id) ? props.sequence : [props.file]);
  const [index, setIndex] = useState(() => sequence.findIndex(f => f.file_id === props.file.file_id));
  const [setId, setSetId] = useState(props.setId);
  const [playing, setPlaying] = useState(false);
  const [end, setEnd] = useState<"stop" | "next_set" | "loop">("stop");
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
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
  const setIndexInResults = props.sets?.findIndex(s => s.set_id === setId) ?? -1;
  const nextSet = setIndexInResults < 0 ? undefined : props.sets?.[setIndexInResults + 1];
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
  useEffect(() => {
    if (!playing || loading) return;
    const timer = window.setInterval(() => void advance.current(1, false), SLIDESHOW_INTERVAL_MS);
    return () => window.clearInterval(timer);
  }, [playing, loading]);

  return <Modal className="media-viewer" aria-labelledby="viewer-title" onDismiss={props.onClose}
    onKeyDown={e => {
      if (ignoreKey(e.nativeEvent, true) || editableTarget(e.target) || e.ctrlKey || e.altKey || e.shiftKey) return;
      if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
        e.preventDefault(); void step(e.key === "ArrowRight" ? 1 : -1, true);
      }
    }}>
    <header><h2 id="viewer-title">{fileName(file)}</h2><button type="button" autoFocus onClick={props.onClose}>Close</button></header>
    <div className="preview-nav row-inline">
      <button type="button" disabled={loading || (index === 0 && end !== "loop")} onClick={() => step(-1, true)}>Previous</button>
      <span aria-live="polite">{index + 1} of {sequence.length}</span>
      <button type="button" disabled={loading || (index === sequence.length - 1 && end !== "loop" && !(nextSet && end === "next_set"))}
        onClick={() => step(1, true)}>Next</button>
      <button type="button" onClick={() => playing ? stop() : setPlaying(true)}>{playing ? "Stop" : "Start Slideshow"}</button>
      <label>At end <select value={end} onChange={e => { stop(); setEnd(e.target.value as typeof end); }}>
        <option value="stop">Stop</option><option value="next_set">Next Set</option><option value="loop">Loop</option>
      </select></label>
    </div>
    {error && <p role="alert">{error}</p>}
    <section key={file.file_id} aria-label="Current media">
      <MediaStage file={file} url={props.client.mediaUrl(file.file_id)} onSessionCheck={props.onSessionCheck} />
      <FileActions {...props} file={file} viewer onUnavailable={id => {
        if (displayed.current === id) props.onClose();
        else if (displayed.current !== null) {
          const removed = currentSequence.current.findIndex(f => f.file_id === id);
          setSequence(prev => prev.filter(f => f.file_id !== id));
          if (removed >= 0) setIndex(prev => removed < prev ? prev - 1 : prev);
        }
        props.onUnavailable(id);
      }} />
      {file.content_type === "archives" && <ArchiveMembers client={props.client} fileId={file.file_id} />}
    </section>
  </Modal>;
}

function MediaStage({ file, url, onSessionCheck }: { file: FileRowDto; url: string; onSessionCheck: () => void }) {
  const [failed, setFailed] = useState(false);
  const mediaError = () => { setFailed(true); onSessionCheck(); };
  return <div className="media-stage">
    {failed ? <><p role="alert">Media unavailable.</p><button type="button" onClick={() => setFailed(false)}>Retry media</button></> :
      file.content_type === "photos" ? <img src={url} alt={fileName(file)} onError={mediaError} /> :
      file.content_type === "videos" ? <video src={url} aria-label={fileName(file)} controls onError={mediaError} /> : null}
    {failed || (file.content_type !== "photos" && file.content_type !== "videos") ? <FileMetadata file={file} /> :
      <details><summary>File metadata</summary><FileMetadata file={file} /></details>}
  </div>;
}
