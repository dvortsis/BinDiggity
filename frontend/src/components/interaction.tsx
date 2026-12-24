import { useCallback, useLayoutEffect, useRef, useSyncExternalStore, type DialogHTMLAttributes } from "react";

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
  const open = [":popover-open", "select:open"].filter(selector => window.CSS?.supports(`selector(${selector})`));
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

/** Matches dialogs that cover the page. A docked viewer leaves the page usable. */
export const MODAL_SELECTOR = "dialog[open]:not([data-docked])";

// Mount a dialog only while open. Native modality supplies focus containment and inertness.
// A docked dialog stays open beside the page. Switching modes keeps the same element, so its media keeps playing.
export function Modal({ onDismiss, onKeyDown, docked = false, ...props }: DialogHTMLAttributes<HTMLDialogElement> & {
  onDismiss: () => void; docked?: boolean;
}) {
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
  return <dialog {...props} ref={ref} role="dialog" aria-modal={docked ? undefined : "true"} data-docked={docked || undefined} onKeyDown={event => {
    onKeyDown?.(event);
    if (event.key === "Escape" && !ignoreKey(event.nativeEvent) && !openPopover() && !document.fullscreenElement) {
      event.preventDefault(); onDismiss();
    }
  }} onCancel={event => {
    event.preventDefault();
    onDismiss();
  }} />;
}
