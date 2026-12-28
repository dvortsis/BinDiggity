import { useId, useLayoutEffect, useRef, type ComponentType, type ReactNode } from "react";
import { ChevronDownIcon, ChevronUpIcon } from "./Icons";
import { Skeleton } from "./Skeleton";
import { off } from "./tip";

export type Mark = "none" | "some" | "all";

/** A check box for several things at once, which can also be half on. */
export function MarkBox({ mark, label, title = label, disabled, why, onChange }: {
  mark: Mark; label: string; title?: string; disabled?: boolean;
  /** Why it is off. */
  why?: string | false; onChange: (on: boolean) => void;
}) {
  const input = useRef<HTMLInputElement>(null);
  useLayoutEffect(() => { if (input.current) input.current.indeterminate = mark === "some"; }, [mark]);
  return <input type="checkbox" ref={input} aria-label={label} title={title} disabled={disabled} {...off(why)} checked={mark === "all"} onChange={e => onChange(e.target.checked)} />;
}

/** An icon in the top bar that opens a menu. `count` says how many of its choices apply. */
export function IconMenu({ label, title = label, icon, count = 0, active, className = "", children }: {
  label: string; title?: string; icon: ReactNode; count?: number; active?: boolean; className?: string; children: ReactNode;
}) {
  const id = useId();
  return <>
    <button type="button" className="icon-button" popoverTarget={id} aria-label={label} title={label} data-active={active || count > 0 || undefined}>
      {icon}{count > 0 && <span className="icon-count" aria-hidden="true">{count}</span>}</button>
    <section popover="auto" id={id} className={"panel browse-popover icon-menu " + className} aria-label={title}><h3>{title}</h3>{children}</section>
  </>;
}

/** Choices of an icon menu, of which one applies. Choosing one closes the menu. */
export function MenuChoices<T extends string>({ label, value, choices, onChange }: {
  label: string; value: T; choices: readonly { id: T; label: string; icon?: ComponentType<{ size?: number }>; count?: string | null }[]; onChange: (value: T) => void;
}) {
  return <div className="menu-choices" role="group" aria-label={label}>{choices.map(({ id, label, icon: Icon, count }) =>
    <button type="button" key={id} aria-label={label} aria-pressed={id === value} onClick={event => {
      event.currentTarget.closest<HTMLElement>("[popover]")?.hidePopover?.();
      onChange(id);
    }}>{Icon && <Icon size={18} />}{label}{count && <span className="item-count">{count}</span>}</button>)}</div>;
}

/** Opens and closes the details of a row. */
export function RowToggle({ label, title = "Details", open, onToggle }: { label: string; title?: string; open: boolean; onToggle: () => void }) {
  return <button type="button" className="icon-button row-toggle" title={title} aria-label={label} aria-expanded={open} onClick={onToggle}>
    {open ? <ChevronUpIcon size={18} /> : <ChevronDownIcon size={18} />}</button>;
}

/** What stands in place of a list that is not there yet, or above one that could not be read again. */
export function ReadStatus({ error, retry, loading, stale = false, pending }: {
  error: string; retry: () => void; loading: boolean;
  /** The last good answer is still shown. */
  stale?: boolean; pending?: boolean;
}) {
  if (error) return <div role="alert">{error}{stale && " Showing what was read before."}
    {" "}<button type="button" onClick={retry} disabled={pending ?? loading}>Retry</button></div>;
  return loading ? <Skeleton label="Loading." /> : null;
}
