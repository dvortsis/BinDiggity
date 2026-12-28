import { createContext, useContext, useLayoutEffect, useRef, useState } from "react";
import { fitPath } from "./pathNames";
import { tip, type TipLine } from "./tip";

/** All names that can stand near each other, so that no two of them look the same once they are shortened. */
export const PathNamesContext = createContext<readonly string[]>([]);

let pen: CanvasRenderingContext2D | null | undefined;
const fitted = new WeakMap<Element, () => void>();
let watcher: ResizeObserver | null = null;
function watch(element: Element, fit: () => void) {
  if (typeof ResizeObserver === "undefined") return () => {};
  watcher ??= new ResizeObserver(entries => { for (const entry of entries) fitted.get(entry.target)?.(); });
  fitted.set(element, fit);
  watcher.observe(element);
  return () => { fitted.delete(element); watcher!.unobserve(element); };
}

/** Whether a text fits into the element, which holds the full name at its natural width. */
function measure(box: HTMLElement, full: HTMLElement, name: string): ((text: string) => boolean) | null {
  const space = box.getBoundingClientRect().width, needed = full.scrollWidth;
  if (!space || needed <= Math.ceil(space) + 1) return null;
  pen ??= document.createElement("canvas").getContext("2d");
  if (!pen) return null;
  const style = getComputedStyle(full);
  pen.font = `${style.fontStyle} ${style.fontWeight} ${style.fontSize} ${style.fontFamily}`;
  // Corrects for letter spacing and rounding.
  const scale = needed / (pen.measureText(name).width || needed);
  return text => pen!.measureText(text).width * scale <= space;
}

/**
 * A name of several parts, such as "com.example.reports", on one line. It loses the ends of its first parts when space gets tight, and its tooltip
 * always holds the full name. Screen readers, a copy and a search in the page get the full name too.
 */
export function PathName({ name, more = [], among }: {
  name: string;
  /** Lines below the full name in the tooltip. */
  more?: readonly TipLine[];
  /** The names beside it, where they are not those of the context. */
  among?: readonly string[];
}) {
  const nearby = useContext(PathNamesContext);
  const known = among ?? nearby;
  const box = useRef<HTMLSpanElement>(null), full = useRef<HTMLSpanElement>(null);
  const [short, setShort] = useState(name);
  useLayoutEffect(() => {
    const fit = () => {
      const fits = box.current && full.current && measure(box.current, full.current, name);
      setShort(fits ? fitPath(name, known, fits) : name);
    };
    fit();
    return watch(box.current!, fit);
  }, [name, known]);
  const cut = short !== name;
  return <span className="path-text" ref={box} title={tip(name, ...more)} data-cut={cut || undefined}>
    <span ref={full}>{name}</span>{cut && <span aria-hidden="true">{short}</span>}</span>;
}

/** A text that can be such a name or something else, for example the value of a grouped list. */
export function ValueName({ children: text }: { children: string }) {
  return useContext(PathNamesContext).includes(text) ? <PathName name={text} /> : text;
}
