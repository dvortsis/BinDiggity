import { useEffect, useRef, useState, type CSSProperties, type RefObject } from "react";
import { ArrowDownIcon, ArrowUpIcon } from "./Icons";

/** Shown once the page is this many screens long. */
const LONG_PAGE = 1.75;
/** Farther than this many screens the page jumps, because the rows on the way would only flicker past. */
const SMOOTH_SCREENS = 3;
/** A long list measures its last rows after they are drawn, which moves the end of the page. */
const SETTLE_FRAMES = 12;
/** The room that the arrows take at the side of the page. */
const SIDE_ROOM = 72;

/** How far the arrows move up, so that they don't cover the bar of the selected files. That bar stands in the middle. */
function liftOver(page: HTMLElement): number {
  const bar = page.querySelector(".bulk-bar")?.getBoundingClientRect();
  if (!bar?.height || bar.width <= page.clientWidth - 2 * SIDE_ROOM) return 0;
  return Math.max(0, Math.round(page.getBoundingClientRect().bottom - bar.top) + 8);
}

/** Two arrows over the lower right corner of a long page: to its top and to its bottom. */
export function JumpButtons({ scroller, watch }: { scroller: RefObject<HTMLElement | null>; watch: string }) {
  const [{ up, down, lift }, setShown] = useState({ up: false, down: false, lift: 0 });
  const frame = useRef(0);
  useEffect(() => {
    const page = scroller.current;
    if (!page) return;
    const read = () => {
      const long = page.clientHeight > 0 && page.scrollHeight > page.clientHeight * LONG_PAGE;
      const up = long && page.scrollTop > page.clientHeight / 2;
      const down = long && page.scrollHeight - page.scrollTop - page.clientHeight > page.clientHeight / 2;
      const lift = up || down ? liftOver(page) : 0;
      setShown(old => old.up === up && old.down === down && old.lift === lift ? old : { up, down, lift });
    };
    read();
    page.addEventListener("scroll", read, { passive: true });
    window.addEventListener("resize", read);
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(read);
    for (const child of page.children) observer?.observe(child);
    return () => { page.removeEventListener("scroll", read); window.removeEventListener("resize", read); observer?.disconnect(); };
  }, [scroller, watch]);
  useEffect(() => () => cancelAnimationFrame(frame.current), [watch]);
  function jump(toEnd: boolean) {
    const page = scroller.current!;
    cancelAnimationFrame(frame.current);
    const target = () => toEnd ? page.scrollHeight - page.clientHeight : 0;
    // The arrow that was used goes away. The keyboard continues in the page.
    page.focus({ preventScroll: true });
    const near = Math.abs(target() - page.scrollTop) <= SMOOTH_SCREENS * page.clientHeight;
    if (near && !window.matchMedia?.("(prefers-reduced-motion: reduce)").matches && page.scrollTo) {
      page.scrollTo({ top: target(), behavior: "smooth" });
      return;
    }
    page.scrollTop = target();
    let frames = SETTLE_FRAMES;
    const settle = () => {
      if (target() - page.scrollTop > 1) page.scrollTop = target();
      if (--frames > 0) frame.current = requestAnimationFrame(settle);
    };
    if (toEnd) frame.current = requestAnimationFrame(settle);
  }
  if (!up && !down) return null;
  return <div className="jump-buttons" role="group" aria-label="Jump" style={lift ? { "--jump-lift": lift + "px" } as CSSProperties : undefined}>
    {up && <button type="button" className="icon-button" aria-label="Go to the top" title="Go to the top" onClick={() => jump(false)}><ArrowUpIcon /></button>}
    {down && <button type="button" className="icon-button" aria-label="Go to the bottom" title="Go to the bottom" onClick={() => jump(true)}><ArrowDownIcon /></button>}
  </div>;
}
