import { useEffect, useId, useRef, useState } from "react";
import { Modal, ignoreKey } from "./interaction";

export interface PaletteCommand {
  label: string;
  keywords?: string;
  disabled?: boolean;
  run: () => void;
}
export interface CommandPaletteProps {
  commands: readonly PaletteCommand[];
  searchMode?: boolean;
  onSearch: (literal: string) => void;
  onClose: () => void;
}

export function CommandPalette({ commands, searchMode = false, onSearch, onClose }: CommandPaletteProps) {
  const [text, setText] = useState("");
  const [index, setIndex] = useState(0);
  const id = useId();
  const input = useRef<HTMLInputElement>(null);
  const options = commands.filter(command => !searchMode &&
    (command.label + " " + (command.keywords ?? "")).toLowerCase().includes(text.trim().toLowerCase()));
  if (text.trim()) options.push({ label: `Search Browse for “${text}”`, run: () => onSearch(text) });
  const active = Math.min(index, options.length - 1);
  function activate(command?: PaletteCommand) {
    if (!command || command.disabled) return;
    onClose();
    command.run();
  }
  useEffect(() => {
    input.current?.focus();
  }, []);
  useEffect(() => {
    document.getElementById(id + "-" + active)?.scrollIntoView?.({ block: "nearest" });
  }, [active, id]);
  return <Modal className="command-palette" aria-labelledby={id + "-title"} onDismiss={onClose}>
    <h2 id={id + "-title"}>{searchMode ? "Search Browse" : "Search or run a command"}</h2>
    <input ref={input} role="combobox" autoComplete="off" aria-label={searchMode ? "Literal search phrase" : "Search commands or catalog"}
      aria-expanded="true" aria-autocomplete="list" aria-controls={id}
      aria-activedescendant={active >= 0 ? id + "-" + active : undefined}
      value={text} onChange={e => { setText(e.target.value); setIndex(0); }} onKeyDown={e => {
        if (ignoreKey(e.nativeEvent, e.key === "ArrowDown" || e.key === "ArrowUp") || e.ctrlKey || e.altKey || e.shiftKey) return;
        if (e.key === "Enter") { e.preventDefault(); activate(options[active]); }
        if (options.length && (e.key === "ArrowDown" || e.key === "ArrowUp")) {
          e.preventDefault(); setIndex((active + (e.key === "ArrowDown" ? 1 : -1) + options.length) % options.length);
        }
      }} />
    <ul role="listbox" id={id} aria-label="Commands">
      {options.map((command, i) => <li role="option" id={id + "-" + i} key={command.label}
        aria-selected={i === active} aria-disabled={command.disabled} onMouseDown={e => e.preventDefault()}
        onClick={() => activate(command)}>{command.label}</li>)}
    </ul>
    <button type="button" onClick={onClose}>Close</button>
  </Modal>;
}
