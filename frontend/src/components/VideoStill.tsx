import { useEffect, useRef, useState, type ReactNode } from "react";
import type { ApiClient, VideoStillData } from "../api";
import type { DecimalId, FileRowDto } from "../contracts";
import { thumbnailEdge } from "./FileDetails";
import { PlayIcon } from "./Icons";
import { formatDuration } from "./mediaFields";

/** The server makes two at a time. More requests would only hold the browser's few connections. */
const PARALLEL = 2;
/** Tiles that scroll past quickly ask for nothing. */
const SETTLE_MS = 300;

const waiting: (() => void)[] = [];
let running = 0;

function startNext() {
  while (running < PARALLEL && waiting.length) { running++; waiting.shift()!(); }
}

/** Waits for a free place, then loads. Aborting gives the place, or the turn, to the next tile. */
export async function loadInTurn<T>(load: () => Promise<T>, signal: AbortSignal): Promise<T> {
  await new Promise<void>((resolve, reject) => {
    waiting.push(resolve);
    signal.addEventListener("abort", () => {
      const at = waiting.indexOf(resolve);
      if (at >= 0) { waiting.splice(at, 1); reject(signal.reason); }
    });
    startNext();
  });
  try {
    signal.throwIfAborted();
    return await load();
  } finally { running--; startNext(); }
}

/** A picture from the video over its placeholder, which stays when there is none. */
export function VideoStill({ client, file, width, children }: { client: ApiClient; file: FileRowDto; width: number; children: ReactNode }) {
  const tile = useRef<HTMLSpanElement>(null);
  const [still, setStill] = useState<VideoStillData & { fileId: DecimalId } | null>(null);
  const edge = thumbnailEdge(width);
  useEffect(() => {
    if (!tile.current || typeof IntersectionObserver === "undefined") return;
    let request: AbortController | null = null;
    let settle: number | undefined;
    const stop = () => { window.clearTimeout(settle); request?.abort(); request = null; };
    const observer = new IntersectionObserver(entries => {
      stop();
      if (!entries.at(-1)!.isIntersecting) return;
      settle = window.setTimeout(() => {
        const current = request = new AbortController();
        loadInTurn(() => client.getVideoStill(file.file_id, edge, current.signal), current.signal).then(next => {
          if (current.signal.aborted) { URL.revokeObjectURL(next.url); return; }
          observer.disconnect();
          setStill({ ...next, fileId: file.file_id });
        }, () => { /* The placeholder stays. */ });
      }, SETTLE_MS);
    });
    observer.observe(tile.current);
    return () => { stop(); observer.disconnect(); };
  }, [client, file.file_id, edge]);
  useEffect(() => () => { if (still) URL.revokeObjectURL(still.url); }, [still]);
  return <span ref={tile} className="media-tile" data-medium="videos" aria-hidden="true">
    {children}
    {still?.fileId === file.file_id && <><img className="photo-thumbnail" src={still.url} alt="" onLoad={e => { e.currentTarget.dataset.loaded = "true"; }} onError={() => setStill(null)} />
      <span className="badge tile-badge tile-play"><PlayIcon size={12} /></span>
      {still.durationMs !== null && <span className="badge tile-badge tile-length">{formatDuration(still.durationMs)}</span>}</>}
  </span>;
}
