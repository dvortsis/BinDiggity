import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { errorText } from "../api";
import { openPopover, restoreFocus, MODAL_SELECTOR } from "./interaction";
import { off } from "./tip";

export interface ConfirmButtonProps {
  label: string;
  ariaLabel?: string;
  confirmLabel?: string;
  /** What the button says until the action has ended. */
  busyLabel?: string;
  target: string;
  description?: ReactNode;
  onReview?: () => boolean;
  onConfirm: () => void | Promise<void>;
  disabled?: boolean;
  /** Why it is off, when that is not only because something runs. */
  why?: string | false | null;
  busy?: boolean;
  /** "quiet" is for actions repeated on every row. The question itself still looks dangerous. */
  variant?: "danger" | "default" | "quiet";
}

export function ConfirmButton(props: ConfirmButtonProps) {
  return <Confirmation key={props.target} {...props} />;
}

function Confirmation({
  label, ariaLabel, confirmLabel = label, busyLabel, target, description, onReview, onConfirm,
  disabled, why, busy, variant = "danger",
}: ConfirmButtonProps) {
  const [armed, setArmed] = useState(false);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  const inFlight = useRef(false);
  const triggerBtn = useRef<HTMLButtonElement>(null);
  const cancelBtn = useRef<HTMLButtonElement>(null);
  const returnToTrigger = useRef(false);
  const id = useId();

  function cancel() {
    returnToTrigger.current = true;
    setArmed(false);
  }

  useEffect(() => {
    if (armed) {
      cancelBtn.current?.focus();
    } else if (returnToTrigger.current) {
      returnToTrigger.current = false;
      restoreFocus(triggerBtn.current);
    }
  }, [armed]);

  useEffect(() => {
    if (!armed) return;
    const escape = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || pending || inFlight.current) return;
      const modal = document.querySelector(MODAL_SELECTOR);
      const popover = openPopover();
      if ((modal && !modal.contains(cancelBtn.current)) ||
        (popover && !popover.contains(cancelBtn.current))) return;
      event.preventDefault();
      event.stopImmediatePropagation();
      cancel();
    };
    const superseded = () => setArmed(false);
    document.addEventListener("keydown", escape, true);
    document.addEventListener("bindiggity:confirm", superseded);
    return () => {
      document.removeEventListener("keydown", escape, true);
      document.removeEventListener("bindiggity:confirm", superseded);
    };
  }, [armed, pending]);

  function review() {
    if (inFlight.current || disabled || busy) return;
    setError("");
    if (onReview && !onReview()) return;
    document.dispatchEvent(new Event("bindiggity:confirm"));
    setArmed(true);
  }

  async function confirm() {
    if (inFlight.current || disabled || busy) return;
    inFlight.current = true;
    setError("");
    setPending(true);
    try {
      await onConfirm();
      setArmed(false);
    } catch (err) {
      setError(errorText(err, "Action failed. Try again."));
    } finally {
      inFlight.current = false;
      setPending(false);
    }
  }

  return <span className={armed ? "confirm-box row-inline" : "confirm-inline"}>
    {armed ? <>
      <span id={id}>{description ?? target}</span>
      <button key="confirm" type="button" className={variant === "default" ? "confirm-default-btn" : "danger-btn"}
        aria-describedby={id} disabled={disabled || busy || pending} {...off(!busy && !pending && why)} onClick={confirm}>{pending && busyLabel ? <span role="status">{busyLabel}</span> : <><span className="visually-hidden">Confirm </span>{confirmLabel}</>}</button>
      <button key="cancel" type="button" ref={cancelBtn} disabled={pending || busy} onClick={cancel}>Cancel</button>
    </> : <button key="trigger" type="button" ref={triggerBtn} className={variant === "danger" ? "danger-btn" : variant === "quiet" ? "quiet-btn" : "confirm-default-btn"}
      aria-label={ariaLabel} disabled={disabled || busy || pending} {...off(!busy && !pending && why)} onClick={review}>{label}</button>}
    {error && <span role="alert">{error}</span>}
  </span>;
}
