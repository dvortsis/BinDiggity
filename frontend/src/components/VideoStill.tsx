import { useEffect, useRef, useState, type ReactNode } from "react";
import type { ApiClient, VideoStillData } from "../api";
import type { DecimalId, FileRowDto } from "../contracts";
import { thumbnailEdge } from "./FileDetails";
import { PlayIcon } from "./Icons";
import { loadInView, takeTurns } from "./inView";
import { useReconnected } from "./connection";
import { formatDuration } from "./mediaFields";

/** The server makes two at a time. More requests would only hold the browser's few connections. */
const loadInTurn = takeTurns(2);

/** A picture from the video over its placeholder, which stays when there is none. */
export function VideoStill({ client, file, width, children }: { client: ApiClient; file: FileRowDto; width: number; children: ReactNode }) {
  const tile = useRef<HTMLSpanElement>(null);
  const [still, setStill] = useState<VideoStillData & { fileId: DecimalId } | null>(null);
  const edge = thumbnailEdge(width);
  const [attempt, setAttempt] = useState(0);
  useReconnected(() => { if (still?.fileId !== file.file_id) setAttempt(n => n + 1); });
  useEffect(() => {
    if (!tile.current || typeof IntersectionObserver === "undefined") return;
    return loadInView(tile.current, 300, (signal, done) => {
      loadInTurn(() => client.getVideoStill(file.file_id, edge, signal), signal).then(next => {
        if (signal.aborted) { URL.revokeObjectURL(next.url); return; }
        done();
        setStill({ ...next, fileId: file.file_id });
      }, () => { /* The placeholder stays. */ });
    });
  }, [client, file.file_id, edge, attempt]);
  useEffect(() => () => { if (still) URL.revokeObjectURL(still.url); }, [still]);
  return <span ref={tile} className="media-tile" data-medium="videos" aria-hidden="true">
    {children}
    {still?.fileId === file.file_id && <><img className="photo-thumbnail" src={still.url} alt="" onLoad={e => { e.currentTarget.dataset.loaded = "true"; }} onError={() => setStill(null)} />
      <span className="badge tile-badge tile-play"><PlayIcon size={12} /></span>
      {still.durationMs !== null && <span className="badge tile-badge tile-length">{formatDuration(still.durationMs)}</span>}</>}
  </span>;
}
