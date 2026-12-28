import { useEffect, useId, useLayoutEffect, useRef, useState, type ComponentType, type ReactNode, type RefObject } from "react";
import { ignoreKey } from "./interaction";

/** The typed words in bold, wherever the name has them. */
export function marked(name: string, words: readonly string[]): ReactNode {
  const lower = name.toLowerCase();
  const bold = new Array<boolean>(name.length).fill(false);
  for (const word of words) {
    for (let at = lower.indexOf(word); at >= 0; at = lower.indexOf(word, at + 1)) bold.fill(true, at, at + word.length);
  }
  const parts: ReactNode[] = [];
  for (let from = 0; from < name.length;) {
    let to = from + 1;
    while (to < name.length && bold[to] === bold[from]) to++;
    parts.push(bold[from] ? <b key={from}>{name.slice(from, to)}</b> : name.slice(from, to));
    from = to;
  }
  return parts;
}

/** Keeps a list of suggestions in the top layer, right below its field or above it, so that no panel covers or cuts it. */
export function useBelow(input: RefObject<HTMLElement | null>, popup: RefObject<HTMLElement | null>, open: boolean) {
  useLayoutEffect(() => {
    const list = popup.current;
    if (!open || !list) return;
    list.showPopover?.();
    const place = () => {
      const at = input.current!.getBoundingClientRect();
      const width = Math.min(Math.max(at.width, 420), window.innerWidth - 16);
      const below = window.innerHeight - at.bottom - 12, above = at.top - 12;
      const up = below < 200 && above > below;
      list.style.width = width + "px";
      list.style.left = Math.max(8, Math.min(at.left, window.innerWidth - width - 8)) + "px";
      list.style.maxHeight = Math.max(80, up ? above : below) + "px";
      list.style.top = up ? "auto" : at.bottom + 4 + "px";
      list.style.bottom = up ? window.innerHeight - at.top + 4 + "px" : "auto";
    };
    place();
    window.addEventListener("resize", place);
    document.addEventListener("scroll", place, true);
    return () => {
      window.removeEventListener("resize", place);
      document.removeEventListener("scroll", place, true);
    };
  }, [open, input, popup]);
}

export interface Suggestion { key: string; label: string; detail?: string; icon?: ComponentType<{ size?: number }>; choose: () => void }

/**
 * A text field that names what fits while it is typed. The arrow keys go through the list and Enter takes one.
 * Without a choice, Enter is for the text as it was typed.
 */
export function SuggestField({ label, value, onChange, suggestions, waiting = false, empty, placeholder, invalid, describedBy, onEnter, onEmptyBackspace, onLeave, fieldId, autoFocus }: {
  label: string; value: string; onChange: (text: string) => void;
  suggestions: readonly Suggestion[];
  /** More of them are being read. */
  waiting?: boolean;
  /** Shown in place of the list when nothing fits. Without it there is no list then. */
  empty?: ReactNode;
  placeholder?: string; invalid?: boolean; describedBy?: string; fieldId?: string; autoFocus?: boolean;
  onEnter?: () => void; onEmptyBackspace?: () => void; onLeave?: () => void;
}) {
  const id = useId();
  const input = useRef<HTMLInputElement>(null);
  const popup = useRef<HTMLDivElement>(null);
  const [wanted, setWanted] = useState(false);
  const [active, setActive] = useState(-1);
  const open = wanted && (suggestions.length > 0 || (!!empty && !!value.trim() && !waiting));
  const at = Math.min(active, suggestions.length - 1);
  useBelow(input, popup, open);
  useEffect(() => { if (open && at >= 0) document.getElementById(`${id}-${at}`)?.scrollIntoView?.({ block: "nearest" }); }, [open, at, id]);
  function close() { setWanted(false); setActive(-1); }
  function take(suggestion: Suggestion) { close(); suggestion.choose(); }
  return <>
    <input ref={input} id={fieldId} autoFocus={autoFocus} type="text" value={value} placeholder={placeholder} aria-label={label} autoComplete="off" autoCapitalize="none" spellCheck={false}
      role="combobox" aria-autocomplete="list" aria-expanded={open && suggestions.length > 0} aria-controls={open && suggestions.length ? id + "-list" : undefined}
      aria-activedescendant={open && at >= 0 ? `${id}-${at}` : undefined} aria-invalid={invalid || undefined} aria-describedby={describedBy}
      onFocus={() => setWanted(true)} onClick={() => setWanted(true)} onBlur={() => { close(); onLeave?.(); }}
      onChange={event => { onChange(event.target.value); setWanted(true); setActive(-1); }}
      onKeyDown={event => {
        const arrow = event.key === "ArrowDown" || event.key === "ArrowUp";
        if (ignoreKey(event.nativeEvent, arrow) || event.ctrlKey || event.altKey || event.shiftKey) return;
        if (arrow) {
          event.preventDefault();
          if (!open) setWanted(true);
          // One place more than there are suggestions: the reader's own text.
          else if (suggestions.length) setActive((at + 1 + (event.key === "ArrowDown" ? 1 : suggestions.length)) % (suggestions.length + 1) - 1);
        } else if (event.key === "Enter") {
          event.preventDefault();
          if (open && at >= 0) take(suggestions[at]); else onEnter?.();
        } else if (event.key === "Escape" && open) { event.preventDefault(); event.stopPropagation(); close(); }
        else if (event.key === "Backspace" && !value) onEmptyBackspace?.();
      }} />
    <span role="status" className="visually-hidden">{open && (suggestions.length === 1 ? "1 suggestion" : `${suggestions.length || "No"} suggestions`)}</span>
    {open && <div ref={popup} popover="manual" className="panel suggestions" onMouseDown={event => event.preventDefault()}>
      {suggestions.length ? <ul role="listbox" id={id + "-list"} aria-label={"Suggestions for " + label} aria-busy={waiting || undefined}>{suggestions.map((suggestion, i) => { const Icon = suggestion.icon;
        return <li key={suggestion.key} role="option" id={`${id}-${i}`} aria-selected={i === at} onClick={() => take(suggestion)}>
          <span className="suggestion-name">{Icon && <Icon size={16} />}{marked(suggestion.label, value.trim() ? value.trim().toLowerCase().split(/\s+/) : [])}</span>{suggestion.detail && <small>{suggestion.detail}</small>}</li>; })}</ul>
        : <p>{empty}</p>}
    </div>}
  </>;
}
