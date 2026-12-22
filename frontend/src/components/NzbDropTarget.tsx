import { useEffect, useRef, useState } from "react";
import { UploadIcon } from "./Icons";
import { MODAL_SELECTOR } from "./interaction";

/** Browsers repeat `dragover` a few times a second. Silence means that the drag ended elsewhere. */
const DRAG_LOST_MS = 1500;

/**
 * Accepts files dropped anywhere in the window. It also stops the browser from leaving the app to open a dropped file.
 * This is a shortcut for the mouse: the file picker under Downloads, NZB is the way in for the keyboard.
 */
export function NzbDropTarget({ onFiles }: { onFiles: (files: File[]) => void }) {
  const [over, setOver] = useState(false);
  const handler = useRef(onFiles);
  handler.current = onFiles;
  useEffect(() => {
    let lost: number | undefined;
    // Browsers list a picture dragged from this page as a file too.
    let ownDrag = false;
    function hide() { window.clearTimeout(lost); setOver(false); }
    function carriesFiles(event: DragEvent) { return !ownDrag && !!event.dataTransfer?.types.includes("Files"); }
    function onDrag(event: DragEvent) {
      if (!carriesFiles(event)) return;
      event.preventDefault();
      if (document.querySelector(MODAL_SELECTOR)) {
        event.dataTransfer!.dropEffect = "none";
        hide();
        return;
      }
      event.dataTransfer!.dropEffect = "copy";
      setOver(true);
      window.clearTimeout(lost);
      lost = window.setTimeout(hide, DRAG_LOST_MS);
    }
    function onLeave(event: DragEvent) { if (event.relatedTarget === null) hide(); }
    function onDrop(event: DragEvent) {
      hide();
      if (!carriesFiles(event)) return;
      event.preventDefault();
      const files = [...event.dataTransfer!.files];
      if (files.length && !document.querySelector(MODAL_SELECTOR)) handler.current(files);
    }
    function onKey(event: KeyboardEvent) { if (event.key === "Escape") hide(); }
    const start = () => { ownDrag = true; };
    const end = () => { ownDrag = false; };
    const listeners = { dragenter: onDrag, dragover: onDrag, dragleave: onLeave, drop: onDrop, dragstart: start, dragend: end, keydown: onKey };
    for (const [type, listener] of Object.entries(listeners)) window.addEventListener(type, listener as EventListener);
    return () => {
      window.clearTimeout(lost);
      for (const [type, listener] of Object.entries(listeners)) window.removeEventListener(type, listener as EventListener);
    };
  }, []);
  return over ? <div className="nzb-drop" aria-hidden="true"><div>
    <p><UploadIcon size={32} /><strong>Drop NZB files to preview them</strong></p>
  </div></div> : null;
}
