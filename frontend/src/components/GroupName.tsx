import { createContext, useContext, useLayoutEffect, useRef, useState } from "react";
import { fitGroupName } from "./groupNames";
import { tip, type TipLine } from "./tip";

/** The names of all newsgroups that can stand near each other, so that no two of them look the same once they are shortened. */
export const GroupNamesContext = createContext<readonly string[]>([]);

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
 * The name of a newsgroup on one line. It loses the ends of its first parts when space gets tight, and its tooltip
 * always holds the full name. Screen readers, a copy and a search in the page get the full name too.
 */
export function GroupName({ name, more = [], among }: {
  name: string;
  /** Lines below the full name in the tooltip. */
  more?: readonly TipLine[];
  /** The names beside it, where they are not those of the followed newsgroups. */
  among?: readonly string[];
}) {
  const followed = useContext(GroupNamesContext);
  const known = among ?? followed;
  const box = useRef<HTMLSpanElement>(null), full = useRef<HTMLSpanElement>(null);
  const [short, setShort] = useState(name);
  useLayoutEffect(() => {
    const fit = () => {
      const fits = box.current && full.current && measure(box.current, full.current, name);
      setShort(fits ? fitGroupName(name, known, fits) : name);
    };
    fit();
    return watch(box.current!, fit);
  }, [name, known]);
  const cut = short !== name;
  return <span className="group-text" ref={box} title={tip(name, ...more)} data-cut={cut || undefined}>
    <span ref={full}>{name}</span>{cut && <span aria-hidden="true">{short}</span>}</span>;
}

/** A text that can be the name of a newsgroup, such as the value of a list that is grouped by something. */
export function ValueName({ children: text }: { children: string }) {
  return useContext(GroupNamesContext).includes(text) ? <GroupName name={text} /> : text;
}
