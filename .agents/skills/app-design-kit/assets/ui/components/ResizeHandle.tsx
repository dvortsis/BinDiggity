import { useLayoutEffect, useRef, useState } from "react";
import { ignoreKey } from "./interaction";

const STEP = 16;
const LARGE_STEP = 64;

export interface ResizeHandleProps {
  /** What it changes, for example "Width of the details panel". */
  label: string;
  /** "vertical" is an upright bar that changes a width; "horizontal" is a level one that changes a height. */
  orientation: "vertical" | "horizontal";
  /** 1 when moving right or down makes it larger, and -1 when that makes it smaller. */
  direction?: 1 | -1;
  /** The size on the screen now, in CSS pixels. */
  measure: (handle: HTMLElement) => number;
  limits: (handle: HTMLElement) => readonly [min: number, max: number];
  /** Null returns to the automatic size. */
  onResize: (size: number | null) => void;
  className?: string;
}

/** A bar between two areas that is dragged, or moved with the arrow keys. A double click restores the automatic size. */
export function ResizeHandle({ label, orientation, direction = 1, measure, limits, onResize, className = "" }: ResizeHandleProps) {
  const root = useRef<HTMLDivElement>(null);
  const drag = useRef<{ at: number; size: number } | null>(null);
  const [range, setRange] = useState({ now: 0, min: 0, max: 0 });
  useLayoutEffect(() => {
    const read = () => {
      if (!root.current) return;
      const [min, max] = limits(root.current).map(Math.round);
      const now = Math.round(measure(root.current));
      setRange(old => old.now === now && old.min === min && old.max === max ? old : { now, min, max });
    };
    read();
    window.addEventListener("resize", read);
    return () => window.removeEventListener("resize", read);
  });
  const position = (event: { clientX: number; clientY: number }) => orientation === "vertical" ? event.clientX : event.clientY;
  function resize(size: number) {
    const [min, max] = limits(root.current!);
    onResize(Math.round(Math.max(min, Math.min(max, size))));
  }
  return <div ref={root} role="separator" tabIndex={0} className={"resize-handle " + className} aria-label={label} aria-orientation={orientation}
    aria-valuenow={range.now} aria-valuemin={range.min} aria-valuemax={range.max} aria-valuetext={range.now + " pixels"}
    title="Drag to change the size. Double-click for the automatic size."
    onPointerDown={event => {
      if (event.button !== 0) return;
      event.currentTarget.setPointerCapture?.(event.pointerId);
      drag.current = { at: position(event), size: measure(event.currentTarget) };
      event.currentTarget.dataset.dragging = "true";
    }}
    onPointerMove={event => {
      if (drag.current) resize(drag.current.size + direction * (position(event) - drag.current.at));
    }}
    onLostPointerCapture={event => { drag.current = null; delete event.currentTarget.dataset.dragging; }}
    onPointerUp={event => { drag.current = null; delete event.currentTarget.dataset.dragging; }}
    onDoubleClick={() => onResize(null)}
    onKeyDown={event => {
      if (ignoreKey(event.nativeEvent, true) || event.ctrlKey || event.altKey) return;
      const [less, more] = orientation === "vertical" ? ["ArrowLeft", "ArrowRight"] : ["ArrowUp", "ArrowDown"];
      const step = event.shiftKey ? LARGE_STEP : STEP;
      const [min, max] = limits(event.currentTarget);
      if (event.key === less || event.key === more) resize(measure(event.currentTarget) + (event.key === more ? step : -step) * direction);
      else if (event.key === "Home") resize(min);
      else if (event.key === "End") resize(max);
      else if (event.key === "Enter") onResize(null);
      else return;
      event.preventDefault();
    }} />;
}
