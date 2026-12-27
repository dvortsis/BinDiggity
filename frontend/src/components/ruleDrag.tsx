import { useEffect, useRef, useState, type PointerEvent as ReactPointerEvent, type RefObject } from "react";
import type { RuleNode, Slot } from "./ruleModel";

/** A part of the rule that moves, or a new one from the palette. */
export type Dragged = { label: string } & ({ id: number } | { make: () => RuleNode });

/** A press only becomes a drag after this many pixels, so that a click stays a click. */
const START = 5;
/** So close to the edge of a group, the place beside the group is meant and not one inside it. */
const EDGE = 8;
/** The page scrolls while a part is held this close to its top or bottom. */
const SCROLL_ZONE = 56, SCROLL_STEP = 12;

const middle = (element: Element) => { const { top, height } = element.getBoundingClientRect(); return top + height / 2; };

/** The gap between two parts that is closest to the pointer, in the innermost group below it. */
function slotAt(canvas: HTMLElement, x: number, y: number, id?: number): Slot | null {
  const box = canvas.getBoundingClientRect();
  if (x < box.left || x > box.right || y < box.top - EDGE || y > box.bottom + EDGE) return null;
  const own = id === undefined ? null : canvas.querySelector(`[data-node="${id}"]`);
  let group = document.elementFromPoint(x, y)?.closest<HTMLElement>("[data-group]") ?? null;
  if (!group || !canvas.contains(group)) group = canvas.querySelector<HTMLElement>("[data-group]");
  for (let outer = group?.parentElement?.closest<HTMLElement>("[data-group]"); group && outer; outer = group.parentElement?.closest<HTMLElement>("[data-group]")) {
    const { top, bottom } = group.getBoundingClientRect();
    if (!own?.contains(group) && y > top + EDGE && y < bottom - EDGE) break;
    group = outer;
  }
  const slots = [...group?.querySelectorAll<HTMLElement>("[data-slot]") ?? []].filter(slot => slot.closest("[data-group]") === group);
  if (!slots.length) return null;
  const index = slots.reduce((best, slot, i) => Math.abs(middle(slot) - y) < Math.abs(middle(slots[best]) - y) ? i : best, 0);
  return { group: Number(group!.dataset.group), index };
}

/**
 * Moves parts with the mouse, a finger or a pen. It uses pointer events and not the drag and drop of the browser, which
 * touch screens do not have. Everything that it does can also be done with the keyboard and the menu of a part.
 */
export function useRuleDrag(canvas: RefObject<HTMLElement | null>, onDrop: (item: Dragged, to: Slot) => void) {
  const [held, setHeld] = useState<Dragged | null>(null);
  const [over, setOver] = useState<Slot | null>(null);
  const ghost = useRef<HTMLDivElement>(null);
  const place = useRef({ x: 0, y: 0 });
  const drop = useRef(onDrop);
  drop.current = onDrop;
  const stop = useRef<(() => void) | null>(null);
  useEffect(() => () => stop.current?.(), []);
  const follow = () => { if (ghost.current) ghost.current.style.translate = `${place.current.x + 12}px ${place.current.y + 8}px`; };

  function begin(event: ReactPointerEvent<HTMLElement>, item: Dragged) {
    if (event.button !== 0 || !event.isPrimary || stop.current) return;
    const from = { x: event.clientX, y: event.clientY }, pointer = event.pointerId, id = "id" in item ? item.id : undefined;
    let moving = false, frame = 0, slot: Slot | null = null;
    const look = () => {
      const next = canvas.current && slotAt(canvas.current, place.current.x, place.current.y, id);
      if (next?.group === slot?.group && next?.index === slot?.index) return;
      slot = next;
      setOver(next);
    };
    const scroll = () => {
      const page = canvas.current?.closest("main"), { y } = place.current;
      if (page) {
        const { top, bottom } = page.getBoundingClientRect(), before = page.scrollTop;
        page.scrollTop += y < top + SCROLL_ZONE ? -SCROLL_STEP : y > bottom - SCROLL_ZONE ? SCROLL_STEP : 0;
        if (page.scrollTop !== before) look();
      }
      frame = requestAnimationFrame(scroll);
    };
    const move = (event: PointerEvent) => {
      if (event.pointerId !== pointer) return;
      place.current = { x: event.clientX, y: event.clientY };
      if (!moving) {
        if (Math.hypot(event.clientX - from.x, event.clientY - from.y) < START) return;
        moving = true;
        document.documentElement.dataset.dragging = "";
        setHeld(item);
        frame = requestAnimationFrame(scroll);
      }
      follow(); look();
    };
    const end = () => {
      stop.current = null;
      cancelAnimationFrame(frame);
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", cancel);
      window.removeEventListener("keydown", key, true);
      delete document.documentElement.dataset.dragging;
      setHeld(null); setOver(null);
    };
    const up = (event: PointerEvent) => {
      if (event.pointerId !== pointer) return;
      const to = moving ? slot : null;
      if (moving) {
        // The click that follows would add the part of the palette a second time.
        const swallow = (click: MouseEvent) => { click.preventDefault(); click.stopPropagation(); };
        window.addEventListener("click", swallow, { capture: true, once: true });
        window.setTimeout(() => window.removeEventListener("click", swallow, true), 0);
      }
      end();
      if (to) drop.current(item, to);
    };
    const cancel = (event: PointerEvent) => { if (event.pointerId === pointer) end(); };
    const key = (event: KeyboardEvent) => { if (event.key === "Escape" && moving) { event.preventDefault(); event.stopPropagation(); end(); } };
    stop.current = end;
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", cancel);
    window.addEventListener("keydown", key, true);
  }
  return { held, over, begin, ghost: held && <div className="rule-ghost" ref={element => { ghost.current = element; follow(); }} aria-hidden="true">{held.label}</div> };
}
