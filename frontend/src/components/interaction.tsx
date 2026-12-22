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

export function openPopover() {
  return window.CSS?.supports("selector(:popover-open)") ? document.querySelector(":popover-open") : null;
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

// Mount a dialog only while open. Native modality supplies focus containment and inertness.
export function Modal({ onDismiss, onKeyDown, ...props }: DialogHTMLAttributes<HTMLDialogElement> & { onDismiss: () => void }) {
  const ref = useRef<HTMLDialogElement>(null);
  useLayoutEffect(() => {
    const dialog = ref.current!;
    const invoker = document.activeElement;
    dialog.showModal();
    return () => {
      dialog.close();
      restoreFocus(invoker instanceof HTMLElement ? invoker : null);
    };
  }, []);
  useLayoutEffect(() => {
    // Browser hosts can deliver Escape to the document while native media controls own focus.
    const dismiss = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || ignoreKey(event) || event.ctrlKey || event.altKey || event.shiftKey || openPopover()) return;
      const dialogs = document.querySelectorAll("dialog[open]");
      if (dialogs[dialogs.length - 1] !== ref.current || (event.target instanceof Node && ref.current?.contains(event.target))) return;
      event.preventDefault(); onDismiss();
    };
    document.addEventListener("keydown", dismiss);
    return () => document.removeEventListener("keydown", dismiss);
  }, [onDismiss]);
  return <dialog {...props} ref={ref} role="dialog" aria-modal="true" onKeyDown={event => {
    onKeyDown?.(event);
    if (event.key === "Escape" && !ignoreKey(event.nativeEvent) && !openPopover()) {
      event.preventDefault(); onDismiss();
    }
  }} onCancel={event => {
    event.preventDefault();
    onDismiss();
  }} />;
}
