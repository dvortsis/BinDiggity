import { useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { applyAppearanceToDocument, loadAppearancePreferences, saveAppearancePreferences, type AppearancePreferences } from "../skins";

/** The appearance of the page. A change is drawn before the next frame and kept for the next visit. */
export function useAppearance() {
  const [appearance, setAppearance] = useState(loadAppearancePreferences);
  useLayoutEffect(() => { applyAppearanceToDocument(appearance); saveAppearancePreferences(appearance); }, [appearance]);
  return { appearance, onAppearanceChange: (patch: Partial<AppearancePreferences>) => setAppearance(old => ({ ...old, ...patch })) };
}

export interface ActivityEntry { id: number; text: string; at: Date }

/** What the page has said since it was opened, newest first. */
export function useActivityLog(message: string) {
  const [entries, setEntries] = useState<ActivityEntry[]>([]);
  const [unread, setUnread] = useState(0);
  const next = useRef(0);
  useEffect(() => {
    if (!message) return;
    setEntries(list => [{ id: ++next.current, text: message, at: new Date() }, ...list].slice(0, 30));
    setUnread(n => n + 1);
  }, [message]);
  return { entries, unread, markRead: () => setUnread(0) };
}

/** Tells the style sheet the size of the fixed bar and of its title, and whether the page was scrolled below it. */
export function usePageBar(main: RefObject<HTMLElement | null>, bar: RefObject<HTMLElement | null>) {
  useLayoutEffect(() => {
    const scroller = main.current!, element = bar.current!;
    const measure = () => {
      scroller.style.setProperty("--page-bar-height", element.offsetHeight + "px");
      scroller.style.setProperty("--page-title-height", (element.querySelector<HTMLElement>(".page-header")?.offsetHeight ?? 0) + "px");
      scroller.style.setProperty("--page-title-width", (element.querySelector<HTMLElement>("h1")?.offsetWidth ?? 0) + "px");
    };
    const scrolled = () => { scroller.toggleAttribute("data-scrolled", scroller.scrollTop > 0); };
    measure(); scrolled();
    scroller.addEventListener("scroll", scrolled, { passive: true });
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    const heading = element.querySelector("h1");
    if (heading) observer.observe(heading);
    return () => { scroller.removeEventListener("scroll", scrolled); observer.disconnect(); };
  }, [main, bar]);
}

const RETURN_FRAMES = 20;
/** Lists whose place is remembered, such as the one from before a filter. */
const PLACES = 20;

/** Remembers how far each of the last lists was scrolled, for when the reader comes back to it. */
export function useScrollPlace(main: RefObject<HTMLElement | null>, key: string, results: boolean) {
  const places = useRef(new Map<string, number>());
  useLayoutEffect(() => {
    const scroller = main.current!;
    const top = results && places.current.get(key) || 0;
    scroller.scrollTop = top;
    if (!results) return;
    const keep = (top: number) => {
      places.current.delete(key);
      places.current.set(key, top);
      for (const old of places.current.keys()) if (places.current.size > PLACES) places.current.delete(old);
    };
    keep(top);
    // A long list first guesses its height and measures it as it is drawn, so the place may not exist yet.
    let frames = top ? RETURN_FRAMES : 0, frame = 0;
    const settle = () => {
      if (Math.abs(scroller.scrollTop - top) > 1) scroller.scrollTop = top;
      frame = --frames > 0 ? requestAnimationFrame(settle) : 0;
    };
    if (frames) frame = requestAnimationFrame(settle);
    const remember = () => { if (!frame) keep(scroller.scrollTop); };
    const stop = () => { cancelAnimationFrame(frame); frame = 0; };
    const takeover = ["wheel", "pointerdown", "keydown"];
    scroller.addEventListener("scroll", remember, { passive: true });
    for (const type of takeover) scroller.addEventListener(type, stop, { passive: true });
    return () => {
      stop();
      scroller.removeEventListener("scroll", remember);
      for (const type of takeover) scroller.removeEventListener(type, stop);
    };
  }, [main, key, results]);
}
