import { useEffect, useId, useRef, useState } from "react";
import { errorText, type ApiClient } from "../api";
import type { FileRowDto } from "../contracts";
import { FileTypeIcon, PhotoThumbnail, fileName, relativeAge } from "./FileDetails";
import { fileSize } from "./FileEvidence";
import { formatBytes, plural, TYPE_NAMES } from "./format";
import { CloseIcon, DownloadIcon, ExternalIcon, GalleryIcon, GridIcon, PlayIcon } from "./Icons";
import { VideoStill } from "./VideoStill";

export interface QuickPreviewDialogProps {
  client: ApiClient;
  title: string;
  subtitle?: string;
  totalCount?: number;
  showFileTypeIcons: boolean;
  load: (signal: AbortSignal) => Promise<{ files: FileRowDto[]; has_more: boolean }>;
  onOpenFile: (file: FileRowDto, sequence: FileRowDto[]) => void;
  onOpenGrid?: () => void;
  onOpenGallery?: () => void;
  onOpenNewTab?: () => void;
  onDownload?: () => void;
  onClose: () => void;
}

export function QuickPreviewDialog({
  client, title, subtitle, totalCount, showFileTypeIcons, load,
  onOpenFile, onOpenGrid, onOpenGallery, onOpenNewTab, onDownload, onClose,
}: QuickPreviewDialogProps) {
  const headingId = useId();
  const dialogRef = useRef<HTMLDialogElement>(null);
  const pressedOutside = useRef(false);
  const loadRef = useRef(load);
  loadRef.current = load;

  const [state, setState] = useState<{ loading: boolean; files: FileRowDto[]; hasMore: boolean; error: string | null }>({
    loading: true, files: [], hasMore: false, error: null,
  });

  useEffect(() => {
    const dialog = dialogRef.current;
    if (dialog && !dialog.open) {
      if (typeof dialog.showModal === "function") dialog.showModal();
      else dialog.setAttribute("open", "");
    }
    return () => {
      if (dialog?.open) {
        if (typeof dialog.close === "function") dialog.close();
        else dialog.removeAttribute("open");
      }
    };
  }, []);

  useEffect(() => {
    const controller = new AbortController();
    setState({ loading: true, files: [], hasMore: false, error: null });
    loadRef.current(controller.signal).then(
      ({ files, has_more }) => {
        if (!controller.signal.aborted) setState({ loading: false, files, hasMore: has_more, error: null });
      },
      err => {
        if (!controller.signal.aborted) setState({ loading: false, files: [], hasMore: false, error: errorText(err, "Could not load preview.") });
      },
    );
    return () => controller.abort();
  }, []);

  const outside = (e: React.PointerEvent<HTMLDialogElement>) => {
    const r = e.currentTarget.getBoundingClientRect();
    return e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom;
  };

  const summary = state.loading
    ? "Loading quick preview…"
    : state.error
      ? null
      : !state.files.length
        ? "No matching files found."
        : totalCount !== undefined && totalCount > state.files.length
          ? `Showing ${state.files.length.toLocaleString()} of ${totalCount.toLocaleString()} newest files`
          : state.hasMore
            ? `Showing ${state.files.length.toLocaleString()} newest files · more available`
            : `Showing ${plural(state.files.length, "file")}`;

  return (
    <dialog
      ref={dialogRef}
      className="app-dialog quick-preview-dialog"
      aria-labelledby={headingId}
      {...({ closedby: "any" } as Record<string, string>)}
      onClose={() => { if (dialogRef.current) dialogRef.current.returnValue = ""; onClose(); }}
      onPointerDown={e => {
        if (!("closedBy" in HTMLDialogElement.prototype)) pressedOutside.current = outside(e);
      }}
      onPointerUp={e => {
        if (!("closedBy" in HTMLDialogElement.prototype) && pressedOutside.current && outside(e)) {
          dialogRef.current?.close();
        }
        pressedOutside.current = false;
      }}
    >
      <header className="quick-preview-head">
        <div className="quick-preview-title">
          <h1 id={headingId}>{title}</h1>
          {subtitle && <p className="muted">{subtitle}</p>}
        </div>
        <button type="button" className="icon-button" aria-label="Close quick preview" autoFocus onClick={() => dialogRef.current?.close()}>
          <CloseIcon size={18} />
        </button>
      </header>

      <div className="quick-preview-body">
        {state.error && <p role="alert">{state.error}</p>}
        {state.loading && (
          <div className="quick-preview-grid" role="status" aria-label="Loading preview tiles">
            {Array.from({ length: 6 }, (_, i) => <div key={i} className="quick-preview-tile skeleton-card" aria-hidden="true" />)}
          </div>
        )}
        {!state.loading && !state.error && state.files.length === 0 && (
          <p className="muted">No files available to preview in this group.</p>
        )}
        {!state.loading && !state.error && state.files.length > 0 && (
          <div className="quick-preview-grid">
            {state.files.map(file => {
              const name = fileName(file);
              const size = fileSize(file) ?? (file.known_bytes !== null ? formatBytes(file.known_bytes) : null);
              const age = file.post_date_utc !== null ? relativeAge(file.post_date_utc) : null;
              const ext = file.extension?.replace(/^\./, "").toUpperCase() || TYPE_NAMES[file.content_type];
              return (
                <button
                  key={file.file_id}
                  type="button"
                  className="quick-preview-tile"
                  onClick={() => { onOpenFile(file, state.files); dialogRef.current?.close(); }}
                  title={`Open ${name} in viewer`}
                >
                  <div className="quick-preview-media">
                    {file.content_type === "photos" ? (
                      <PhotoThumbnail client={client} file={file} width={220} />
                    ) : file.content_type === "videos" ? (
                      <VideoStill client={client} file={file} width={220}>
                        <div className="file-cover" data-medium="videos" aria-hidden="true">
                          <span className="play-glyph"><PlayIcon /></span>
                          <b>{ext}</b>
                        </div>
                      </VideoStill>
                    ) : (
                      <div className="file-cover" data-medium={file.content_type} aria-hidden="true">
                        <FileTypeIcon file={file} showIcons={showFileTypeIcons} />
                        <b>{ext}</b>
                      </div>
                    )}
                  </div>
                  <div className="quick-preview-meta">
                    <span className="quick-preview-name">{name}</span>
                    <small className="muted">{[size, age].filter(Boolean).join(" · ") || ext}</small>
                  </div>
                </button>
              );
            })}
          </div>
        )}
      </div>

      <footer className="quick-preview-foot">
        <span className="muted quick-preview-summary" role="status">{summary}</span>
        <div className="row-inline">
          {onOpenGrid && (
            <button type="button" onClick={() => { onOpenGrid(); dialogRef.current?.close(); }}>
              <GridIcon size={16} />Open in grid view
            </button>
          )}
          {onOpenGallery && (
            <button type="button" onClick={() => { onOpenGallery(); dialogRef.current?.close(); }}>
              <GalleryIcon size={16} />Open in gallery view
            </button>
          )}
          {onOpenNewTab && (
            <button type="button" onClick={() => { onOpenNewTab(); dialogRef.current?.close(); }}>
              <ExternalIcon size={16} />Open in new tab
            </button>
          )}
          {onDownload && (
            <button type="button" onClick={() => { onDownload(); dialogRef.current?.close(); }}>
              <DownloadIcon size={16} />Download
            </button>
          )}
          <button type="button" className="primary-btn" onClick={() => dialogRef.current?.close()}>Close</button>
        </div>
      </footer>
    </dialog>
  );
}
