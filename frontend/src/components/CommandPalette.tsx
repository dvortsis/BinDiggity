import { useEffect, useId, useRef, useState, type ComponentType } from "react";
import { CloseIcon, SearchIcon } from "./Icons";
import { Modal, ignoreKey } from "./interaction";

export interface PaletteCommand {
  label: string;
  keywords?: string;
  /** What kind of command this is, shown at the end of its row. */
  kind: string;
  icon?: ComponentType<{ size?: number }>;
  shortcut?: string;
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
  const wanted = text.trim().toLowerCase();
  const options = commands.filter(command =>
    [command.label, command.kind, command.keywords].join(" ").toLowerCase().includes(wanted));
  // "Futuristic" means that skin before "Retro-Futuristic".
  if (wanted) options.sort((a, b) => Number(b.label.toLowerCase().startsWith(wanted)) - Number(a.label.toLowerCase().startsWith(wanted)));
  if (text.trim()) options.push({ label: `Find files named “${text.trim()}”`, kind: "Search", icon: SearchIcon, run: () => onSearch(text) });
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
  return <Modal className="command-palette" aria-labelledby={id + "-title"} keepTyped={false} onDismiss={onClose}>
    <h2 id={id + "-title"} className="visually-hidden">{searchMode ? "Search files" : "Search or run a command"}</h2>
    <div className="palette-input"><SearchIcon size={18} /><input placeholder={searchMode ? "Words from a file name or subject" : "Go to a page, change a setting or find files"} ref={input} role="combobox" autoComplete="off" aria-label={searchMode ? "Search phrase" : "Search commands or files"}
      aria-expanded="true" aria-autocomplete="list" aria-controls={id}
      aria-activedescendant={active >= 0 ? id + "-" + active : undefined}
      value={text} onChange={e => { setText(e.target.value); setIndex(0); }} onKeyDown={e => {
        if (ignoreKey(e.nativeEvent, e.key === "ArrowDown" || e.key === "ArrowUp") || e.ctrlKey || e.altKey || e.shiftKey) return;
        if (e.key === "Enter") { e.preventDefault(); activate(options[active]); }
        if (options.length && (e.key === "ArrowDown" || e.key === "ArrowUp")) {
          e.preventDefault(); setIndex((active + (e.key === "ArrowDown" ? 1 : -1) + options.length) % options.length);
        }
      }} /><button type="button" className="icon-button" aria-label="Close" title="Close" onClick={onClose}><CloseIcon size={18} /></button></div>
    <ul role="listbox" id={id} aria-label="Commands">
      {options.map((command, i) => <li role="option" id={id + "-" + i} key={command.label}
        aria-selected={i === active} aria-disabled={command.disabled} onMouseDown={e => e.preventDefault()}
        onClick={() => activate(command)}>{command.icon ? <command.icon size={18} /> : <span />}<span className="grow">{command.label}</span>
        <small aria-hidden="true">{command.shortcut ? <kbd>{command.shortcut}</kbd> : command.kind}</small></li>)}
    </ul>
    {searchMode && !text.trim() && <p className="palette-hint">Type what to look for, then press Enter.</p>}
  </Modal>;
}
