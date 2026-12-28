import { useEffect, useCallback, useLayoutEffect, useRef, useSyncExternalStore, type DialogHTMLAttributes, type MouseEvent } from "react";

export function editableTarget(target: EventTarget | null) {
  return target instanceof Element && !!target.closest(
    'input, textarea, select, [contenteditable]:not([contenteditable="false"]), [role="combobox"], video, audio',
  );
}

export function ignoreKey(event: KeyboardEvent, allowRepeat = false) {
  return event.defaultPrevented || event.isComposing || (!allowRepeat && event.repeat) || event.metaKey ||
    event.getModifierState("AltGraph") || (event.ctrlKey && event.altKey);
}

/** The open pop-up on top of the page: a menu, or the list of a drop-down that the page draws itself. */
export function openPopover() {
  const open = [":popover-open:not(.tooltip)", "select:open"].filter(selector => window.CSS?.supports(`selector(${selector})`));
  return open.length ? document.querySelector(open.join(",")) : null;
}

function tryFocus(target: HTMLElement | null | undefined) {
  if (!target?.isConnected || target.closest("[inert],[hidden]")) return false;
  target.focus();
  return document.activeElement === target;
}

export function restoreFocus(target: HTMLElement | null | undefined, fallback?: (() => void) | HTMLElement | null) {
  if (tryFocus(target)) return;
  if (typeof fallback === "function") {
    fallback();
    return;
  }
  if (!tryFocus(fallback)) tryFocus(document.querySelector<HTMLElement>("#main-results"));
}

export function useMediaQuery(condition: string) {
  const subscribe = useCallback((listener: () => void) => {
    const query = window.matchMedia?.(condition);
    query?.addEventListener("change", listener);
    return () => query?.removeEventListener("change", listener);
  }, [condition]);
  return useSyncExternalStore(subscribe, () => window.matchMedia?.(condition).matches ?? false, () => false);
}

const NOT_TYPED = new Set(["checkbox", "radio", "range", "button", "submit", "file", "color"]);

/** Matches dialogs that cover the page. A docked viewer leaves the page usable. */
export const MODAL_SELECTOR = "dialog[open]:not([data-docked])";

// Mount a dialog only while open. Native modality supplies focus containment and inertness.
// A docked dialog stays open beside the page. Switching modes keeps the same element, so its media keeps playing.
// A click beside a modal dialog closes it too. Text that was typed into it would be lost, so then it asks for attention
// and stays, unless the caller says that the text is worth nothing (`keepTyped`).
export function Modal({ onDismiss, onKeyDown, docked = false, keepTyped = true, ...props }: DialogHTMLAttributes<HTMLDialogElement> & {
  onDismiss: () => void; docked?: boolean; keepTyped?: boolean;
}) {
  const pressedBeside = useRef(false);
  const typed = useRef(new Set<Element>());
  const ref = useRef<HTMLDialogElement>(null);
  const focusAfterSwitch = useRef<Element | null>(null);
  useLayoutEffect(() => {
    const invoker = document.activeElement;
    return () => restoreFocus(invoker instanceof HTMLElement ? invoker : null);
  }, []);
  useLayoutEffect(() => {
    const dialog = ref.current!;
    if (docked) dialog.show(); else dialog.showModal();
    // Opening moves focus to the first control. A mode switch returns it to the control that was used.
    if (focusAfterSwitch.current instanceof HTMLElement) focusAfterSwitch.current.focus();
    return () => {
      focusAfterSwitch.current = dialog.contains(document.activeElement) ? document.activeElement : null;
      dialog.close();
    };
  }, [docked]);
  useLayoutEffect(() => {
    // Browser hosts can deliver Escape to the document while native media controls own focus.
    const dismiss = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || ignoreKey(event) || event.ctrlKey || event.altKey || event.shiftKey || openPopover()) return;
      if (docked || document.fullscreenElement) return;
      const dialogs = document.querySelectorAll(MODAL_SELECTOR);
      if (dialogs[dialogs.length - 1] !== ref.current || (event.target instanceof Node && ref.current?.contains(event.target))) return;
      event.preventDefault(); onDismiss();
    };
    document.addEventListener("keydown", dismiss);
    return () => document.removeEventListener("keydown", dismiss);
  }, [onDismiss, docked]);
  /** The backdrop belongs to the dialog element, and so does its padding. */
  function beside(event: MouseEvent<HTMLDialogElement>) {
    if (docked || event.target !== event.currentTarget || document.fullscreenElement) return false;
    const box = event.currentTarget.getBoundingClientRect();
    return event.clientX < box.left || event.clientX > box.right || event.clientY < box.top || event.clientY > box.bottom;
  }
  return <dialog {...props} ref={ref} role="dialog" aria-modal={docked ? undefined : "true"} data-docked={docked || undefined}
    onPointerDown={event => {
      // A press beside an open menu only closes that menu. A drag that ends outside, such as selecting text, is no click.
      pressedBeside.current = beside(event) && !openPopover();
    }}
    onInput={event => {
      const field = event.target;
      if (!(field instanceof HTMLTextAreaElement || (field instanceof HTMLInputElement && !NOT_TYPED.has(field.type)))) return;
      if (field.value.trim()) typed.current.add(field); else typed.current.delete(field);
    }}
    onClick={event => {
      const press = pressedBeside.current;
      pressedBeside.current = false;
      // The second click of a double click on an item lands beside the dialog that the first one opened.
      if (!press || event.detail > 1 || !beside(event)) return;
      const unsaved = keepTyped && [...typed.current].find((field): field is HTMLElement => field instanceof HTMLElement && field.isConnected);
      if (!unsaved) { onDismiss(); return; }
      unsaved.focus();
      event.currentTarget.animate?.([{ scale: "1" }, { scale: "1.015" }, { scale: "1" }], { duration: 200, easing: "ease-out" });
    }}
    onKeyDown={event => {
    onKeyDown?.(event);
    if (event.key === "Escape" && !ignoreKey(event.nativeEvent) && !openPopover() && !document.fullscreenElement) {
      event.preventDefault(); onDismiss();
    }
  }} onCancel={event => {
    event.preventDefault();
    onDismiss();
  }} />;
}

/** Buttons that open and close something. */
const OPENERS = "button:is([aria-expanded], [aria-haspopup], [popovertarget]), summary";
/**
 * Takes a double click on a button that opens something for one click, so that the second one does not close it again.
 * Mount it once for the whole window.
 */
export function useSingleOpening() {
  useEffect(() => {
    const click = (event: globalThis.MouseEvent) => {
      if (event.detail > 1 && event.target instanceof Element && event.target.closest(OPENERS)) { event.preventDefault(); event.stopPropagation(); }
    };
    document.addEventListener("click", click, true);
    return () => document.removeEventListener("click", click, true);
  }, []);
}
