import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode } from "react";
import type { ApiClient } from "../api";
import type { DecimalId, FileRowDto } from "../contracts";
import { MediaPlayer } from "../viewer/MediaPlayer";
import { holdPane, type PlaybackPosition } from "../viewer/handoff";
import { FileTypeIcon, PhotoThumbnail, fileName, stopWhenGone } from "./FileDetails";
import { PlayIcon } from "./Icons";
import { ResizeHandle } from "./ResizeHandle";
import { parseSize, useStored } from "./stored";
import { VideoStill } from "./VideoStill";

/** The longest side of the largest stored thumbnail, in pixels of the screen. */
const LARGEST_THUMBNAIL = 512;
/** Moving through the list passes many files. The whole photo is read for one that stays. */
const DWELL_MS = 350;
const MIN_HEIGHT = 120;
/** Leaves room for the title above the preview and the first line below it. */
const PANE_REST = 200;

/** The photo itself over its thumbnail, once the preview is larger than any thumbnail is sharp. */
function SharpPhoto({ client, file }: { client: ApiClient; file: FileRowDto }) {
  const [shown, setShown] = useState<DecimalId | null>(null);
  const [loaded, setLoaded] = useState(false);
  useEffect(() => {
    setLoaded(false);
    const timer = window.setTimeout(() => setShown(file.file_id), DWELL_MS);
    return () => window.clearTimeout(timer);
  }, [file.file_id]);
  return shown === file.file_id && <img ref={stopWhenGone} className="sharp-photo" src={client.mediaUrl(file.file_id)} alt="" data-loaded={loaded || undefined}
    onLoad={() => setLoaded(true)} onError={() => setShown(null)} />;
}

/** A photo as large as the preview: its thumbnail first, then the photo itself when that is sharper. */
export function PanePhoto({ client, file, size }: { client: ApiClient; file: FileRowDto; size: PreviewSize }) {
  const large = Math.max(size.width, size.height) * (window.devicePixelRatio || 1) > LARGEST_THUMBNAIL;
  return <><PhotoThumbnail client={client} file={file} width={size.width} />{large && <SharpPhoto client={client} file={file} />}</>;
}

/** The size of the preview on the screen, in CSS pixels. */
export interface PreviewSize { width: number; height: number }

/**
 * The area at the top of the preview pane, with the bar below it that changes its height. The height is
 * remembered for files and sets together. What it shows carries `data-preview`, or is a video.
 */
export function PreviewFrame({ children }: { children: (size: PreviewSize) => ReactNode }) {
  const root = useRef<HTMLDivElement>(null);
  // Null follows the width of the pane.
  const [height, setHeight] = useStored("bindiggity.previewHeight", parseSize);
  const [size, setSize] = useState<PreviewSize>({ width: 360, height: 225 });
  const shown = () => root.current?.querySelector<HTMLElement>("video, [data-preview]") ?? null;
  useLayoutEffect(() => {
    if (!root.current || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => {
      const element = shown();
      if (element?.clientWidth) setSize({ width: element.clientWidth, height: element.clientHeight });
    });
    observer.observe(root.current);
    return () => observer.disconnect();
  }, []);
  return <div className="pane-preview" ref={root} data-sized={height !== null || undefined}
    style={height === null ? undefined : { "--preview-height": height + "px" } as CSSProperties}>
    {children(size)}
    <ResizeHandle className="preview-handle" label="Height of the preview" orientation="horizontal" onResize={setHeight}
      measure={() => shown()?.offsetHeight ?? 0} limits={() => [MIN_HEIGHT, Math.max(MIN_HEIGHT, window.innerHeight - PANE_REST)]} />
  </div>;
}

interface FilePreviewProps {
  client: ApiClient; file: FileRowDto; showIcons: boolean;
  /** Opens the large viewer. */
  onOpen: () => void;
  onSessionCheck?: () => void;
}

/** The preview of one file, with the bar that sizes it. */
export function FilePreview(props: FilePreviewProps) {
  return <PreviewFrame>{size => <FileStage {...props} size={size} />}</PreviewFrame>;
}

/** One file as large as the preview. A photo opens in the viewer, and a video plays in place. */
export function FileStage({ client, file, showIcons, onOpen, onSessionCheck, size }: FilePreviewProps & { size: PreviewSize }) {
  const [playing, setPlaying] = useState<DecimalId | null>(null);
  const position = useRef<(() => PlaybackPosition | undefined) | null>(null);
  const name = fileName(file);
  const video = file.content_type === "videos";
  const plays = video && playing === file.file_id;
  useEffect(() => plays ? holdPane({ fileId: file.file_id, position: () => position.current?.(), stop: () => setPlaying(null) }) : undefined, [plays, file.file_id]);
  const icon = <span className="inspector-tile">{!showIcons ? name : video ? <PlayIcon /> : <FileTypeIcon file={file} showIcons />}</span>;
  return plays
    ? <MediaPlayer client={client} file={file} autoPlay details={false} position={position} onSessionCheck={() => onSessionCheck?.()} />
    : <button type="button" className="inspector-photo" data-preview="" data-medium={file.content_type} aria-label={(video ? "Play " : "Preview ") + name}
      title={video ? "Play here" : "Open in the viewer"} onClick={() => video ? setPlaying(file.file_id) : onOpen()}>
      {file.content_type === "photos" ? <PanePhoto client={client} file={file} size={size} /> :
        video ? <VideoStill client={client} file={file} width={size.width}>{icon}</VideoStill> : icon}</button>;
}
