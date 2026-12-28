import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { errorText } from "./errors";
import { restoreFocus } from "./interaction";

export interface UndoNotice {
  message: string;
  undoLabel?: string;
  onUndo: () => void | Promise<void>;
}

// Mount the host at the session boundary so that an action can close the view it came from and still offer Undo.
export function useUndoNotice() {
  const [notice, setNotice] = useState<(UndoNotice & { key: number }) | null>(null);
  const serial = useRef(0);
  const onUndoNotice = useCallback((next: UndoNotice) => {
    setNotice({ ...next, key: ++serial.current });
  }, []);
  const toast = notice && <UndoToast key={notice.key} message={notice.message} undoLabel={notice.undoLabel}
    onUndo={notice.onUndo} onDismiss={() => setNotice(current => current === notice ? null : current)} />;
  return { onUndoNotice, toast };
}

// Key each notice by its occurrence so a replacement starts a fresh countdown.
export function UndoToast({ message, undoLabel = "Undo", onUndo, onDismiss, duration = 8000 }:
  UndoNotice & { onDismiss: () => void; duration?: number }) {
  const toast = useRef<HTMLDivElement>(null);
  const previousFocus = useRef<HTMLElement | null>(null);
  const remaining = useRef(duration);
  const dismiss = useRef(onDismiss);
  dismiss.current = onDismiss;
  const [hover, setHover] = useState(false);
  const [focus, setFocus] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const paused = hover || focus || busy || !!error;

  useLayoutEffect(() => {
    const active = document.activeElement;
    if (active instanceof HTMLElement && active !== document.body && !toast.current?.contains(active)) {
      previousFocus.current = active;
    }
  }, []);

  useEffect(() => {
    if (paused) return;
    const started = Date.now();
    const timer = window.setTimeout(() => dismiss.current(), remaining.current);
    return () => {
      window.clearTimeout(timer);
      remaining.current = Math.max(0, remaining.current - (Date.now() - started));
    };
  }, [paused]);

  function dismissAfterAction(hadFocus: boolean) {
    const active = document.activeElement;
    // Disabling Undo while it runs can move focus to the body.
    if (hadFocus && toast.current && (toast.current.contains(active) || active === document.body)) {
      restoreFocus(previousFocus.current);
    }
    onDismiss();
  }

  async function undo() {
    if (busy) return;
    const hadFocus = toast.current?.contains(document.activeElement) ?? false;
    setBusy(true);
    try {
      await onUndo();
      dismissAfterAction(hadFocus);
    } catch (err) {
      setError(errorText(err, "Undo failed. Try again."));
    } finally {
      setBusy(false);
    }
  }

  return <div ref={toast} className="undo-toast" role="status" tabIndex={0}
    onMouseEnter={() => setHover(true)} onMouseLeave={() => setHover(false)}
    onFocus={() => setFocus(true)} onBlur={e => setFocus(e.currentTarget.contains(e.relatedTarget))}>
    <span>{message}</span><button type="button" disabled={busy} onClick={undo}>{undoLabel}</button>
    <button type="button" disabled={busy}
      onClick={() => dismissAfterAction(toast.current?.contains(document.activeElement) ?? false)}>Dismiss</button>
    {error && <span role="alert">{error}</span>}
  </div>;
}
