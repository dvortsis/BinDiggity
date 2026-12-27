import { useEffect } from "react";
import { tipLines } from "./tip";

/** Long enough to pass over a button without a tooltip, and at once from one to the next. */
const DELAY_MS = 400, AGAIN_MS = 60, WARM_MS = 500;
/** Time to move the pointer from the element to its tooltip. */
const LEAVE_MS = 140;
const GAP = 8, EDGE = 8;
/** A wider element shows its tooltip at the pointer instead of its middle. */
const WIDE = 320;
/** Controls that are off, also those in a group that is off. */
const OFF = ":is(button, input, select, textarea):disabled, [aria-disabled='true']";
/** Everything with something to say. */
const TIPPED = `:is([title], ${OFF})`;
/** What is left when a control names no reason of its own. */
const BUSY = "Something is still loading or being saved";
const MOVES = new Set(["Tab", "ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight", "Home", "End"]);

const cutOff = (element: Element) => {
  if (!element.clientWidth || (element.scrollWidth <= element.clientWidth + 1 && element.scrollHeight <= element.clientHeight + 3)) return false;
  return getComputedStyle(element).overflow !== "visible";
};
/** What the tooltip of an element says: its title, and why it is off when it is. */
const says = (element: Element, title: string | null) =>
  [title, element.matches(OFF) && (element.getAttribute("data-why") ?? BUSY)].filter(Boolean).join("\n");
/** A tooltip that only repeats what can be read in full says nothing. */
function repeats(element: HTMLElement, text: string) {
  const said = (element instanceof HTMLSelectElement ? element.selectedOptions[0]?.text : element.innerText ?? element.textContent)?.trim();
  if (said !== text.trim()) return false;
  return ![element, ...element.querySelectorAll("*"), ...element.parentElement ? [element.parentElement] : []].some(cutOff);
}

function draw(text: string) {
  const box = document.createElement("div");
  box.className = "tooltip";
  box.id = "tooltip";
  box.setAttribute("role", "tooltip");
  box.setAttribute("popover", "manual");
  fill(box, text);
  return box;
}
function fill(box: HTMLElement, text: string) {
  box.replaceChildren(...tipLines(text).map(([label, value]) => {
    const line = document.createElement("span");
    if (value === undefined) line.textContent = label;
    else {
      line.className = "tooltip-row";
      const name = document.createElement("span"), figure = document.createElement("b");
      name.textContent = label;
      figure.textContent = value;
      line.append(name, " ", figure);
    }
    return line;
  }));
}

/**
 * Draws every `title` of the page as a tooltip in the style of the skin, and why a control is off (see `off`), for the pointer and for the keyboard. Escape closes it,
 * the pointer can rest on it, and it stays inside the window. Mount it once for the whole window.
 *
 * It works outside of React, because a tooltip that moves with the pointer must not draw the page again.
 */
export function Tooltips() {
  useEffect(() => {
    /** The element whose title is held here, so that the browser does not draw it too. */
    let held: { element: HTMLElement; title: string | null; described: boolean } | null = null;
    let box: HTMLElement | null = null;
    let timer = 0, leaving = 0, closedAt = -Infinity, movedAt = -Infinity, pointerX: number | null = null;
    // A new text of the same element, such as a count that grows, or a button that can be used again.
    const changes = new MutationObserver(() => {
      if (!held) return;
      const title = held.element.getAttribute("title");
      if (title !== "") {
        held.title = title;
        held.element.setAttribute("title", "");
      }
      const text = says(held.element, held.title);
      if (!text) release();
      else if (box) { fill(box, text); place(); }
    });
    const gone = () => { if (held && !held.element.isConnected) release(); };
    let watching = 0;

    function close() {
      window.clearTimeout(timer);
      window.clearInterval(watching);
      if (!box) return;
      box.remove();
      box = null;
      closedAt = performance.now();
      if (held?.described) { held.element.removeAttribute("aria-describedby"); held.described = false; }
    }
    function release() {
      window.clearTimeout(leaving);
      close();
      changes.disconnect();
      if (held) { if (held.title) held.element.setAttribute("title", held.title); else held.element.removeAttribute("title"); }
      held = null;
    }
    function place() {
      if (!box || !held) return;
      const at = held.element.getBoundingClientRect();
      const middle = at.width > WIDE && pointerX !== null ? pointerX : at.left + at.width / 2;
      const { offsetWidth: width, offsetHeight: height } = box;
      const below = at.bottom + GAP, above = at.top - GAP - height;
      const top = below + height <= window.innerHeight - EDGE ? below : above >= EDGE ? above : window.innerHeight - EDGE - height;
      box.style.left = Math.max(EDGE, Math.min(middle - width / 2, window.innerWidth - EDGE - width)) + "px";
      box.style.top = Math.max(EDGE, top) + "px";
    }
    function open() {
      if (!held?.element.isConnected) return;
      const text = says(held.element, held.title);
      if (!text || repeats(held.element, text)) return;
      box = draw(text);
      // Everything outside an open dialog is out of reach.
      (held.element.closest("dialog[open]") ?? document.fullscreenElement ?? document.body).append(box);
      box.showPopover?.();
      if (held.element.contains(document.activeElement) && !held.element.hasAttribute("aria-describedby")) {
        held.element.setAttribute("aria-describedby", box.id);
        held.described = true;
      }
      place();
      watching = window.setInterval(gone, 250);
    }
    function hold(element: HTMLElement, x: number | null) {
      window.clearTimeout(leaving);
      if (held?.element === element) return;
      release();
      const title = element.getAttribute("title");
      if (!says(element, title)) return;
      pointerX = x;
      held = { element, title, described: false };
      // Empty and not removed: a parent with a title would be next, and a title that the page takes away is noticed.
      element.setAttribute("title", "");
      changes.observe(element, { attributes: true, attributeFilter: ["title", "data-why", "disabled", "aria-disabled"] });
      timer = window.setTimeout(open, performance.now() - closedAt < WARM_MS ? AGAIN_MS : DELAY_MS);
    }
    function leave() {
      window.clearTimeout(leaving);
      if (held) leaving = window.setTimeout(release, box ? LEAVE_MS : 0);
    }

    const over = (event: PointerEvent) => {
      if (event.pointerType === "touch" || !(event.target instanceof Element)) return;
      if (box?.contains(event.target)) { window.clearTimeout(leaving); return; }
      if (held?.element.contains(event.target)) {
        const inner = event.target.closest<HTMLElement>(TIPPED);
        if (!inner || inner === held.element || !held.element.contains(inner)) { window.clearTimeout(leaving); return; }
      }
      const element = event.target.closest<HTMLElement>(TIPPED + ":not([title=''], iframe)");
      if (element) hold(element, event.clientX); else leave();
    };
    const focused = (event: FocusEvent) => {
      if (performance.now() - movedAt > 200 || !(event.target instanceof HTMLElement)) return;
      const element = event.target.closest<HTMLElement>(TIPPED) ?? event.target.querySelector<HTMLElement>("[title]");
      if (element && !element.matches("main")) hold(element, null); else release();
    };
    const key = (event: KeyboardEvent) => {
      if (MOVES.has(event.key)) movedAt = performance.now();
      if (event.key === "Escape" || event.key === "Enter" || event.key === " ") close();
    };
    const press = () => close();
    const outside = (event: PointerEvent) => { if (!event.relatedTarget) leave(); };
    const scrolled = (event: Event) => { if (event.target !== box) close(); };
    document.addEventListener("pointerover", over);
    document.addEventListener("pointerout", outside);
    document.addEventListener("pointerdown", press, true);
    document.addEventListener("focusin", focused);
    document.addEventListener("focusout", leave);
    document.addEventListener("keydown", key, true);
    document.addEventListener("scroll", scrolled, true);
    window.addEventListener("blur", release);
    return () => {
      release();
      document.removeEventListener("pointerover", over);
      document.removeEventListener("pointerout", outside);
      document.removeEventListener("pointerdown", press, true);
      document.removeEventListener("focusin", focused);
      document.removeEventListener("focusout", leave);
      document.removeEventListener("keydown", key, true);
      document.removeEventListener("scroll", scrolled, true);
      window.removeEventListener("blur", release);
    };
  }, []);
  return null;
}
