import { useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { ChevronDownIcon } from "./Icons";

/**
 * A drop-down that sits in a row of buttons. The label is spoken. It is shown when `text` is given, and always in an icon menu.
 *
 * What the reader sees is drawn beside the real drop-down, which lies invisibly over the whole button. A `<label>` around
 * it would not do: before Chromium 159, a click on the label only focuses a drop-down that the page styles.
 */
export function PillSelect({ label, text, icon, active, value, disabled, onChange, children }: {
  label: string; text?: string; icon?: ReactNode; active?: boolean; value?: string | number; disabled?: boolean;
  onChange: (value: string) => void; children: ReactNode;
}) {
  const select = useRef<HTMLSelectElement>(null);
  const [shown, setShown] = useState("");
  // The name of the choice can change with the choices, so it is read after every render.
  useLayoutEffect(() => setShown(select.current?.selectedOptions[0]?.text ?? ""));
  return <span className="pill pill-select" data-active={active || undefined}>{icon}
    <span className="pill-label" data-spoken={!text || undefined} aria-hidden="true">{text ?? label}</span>
    <span className="pill-value" aria-hidden="true">{shown}</span><ChevronDownIcon size={16} />
    <select ref={select} aria-label={label} title={shown} value={value} disabled={disabled} onChange={e => onChange(e.target.value)}>{children}</select></span>;
}
