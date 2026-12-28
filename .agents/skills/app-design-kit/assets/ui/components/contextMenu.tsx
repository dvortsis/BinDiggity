import { Fragment, useEffect, useId, useLayoutEffect, useRef, useState, type ComponentType, type KeyboardEvent, type MouseEvent as ReactMouseEvent, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { errorText } from "./errors";
import { CheckIcon, ChevronRightIcon } from "./Icons";
import { Modal, restoreFocus } from "./interaction";
import { linkEntries, selectionEntry, textField, textFieldEntries } from "./editMenu";
import { rowEntries } from "./rowEntries";
import { off } from "./tip";

export interface Question {
  title: string;
  text: ReactNode;
  /** What the button that goes ahead says. */
  action: string;
  danger?: boolean;
  run: () => void | Promise<unknown>;
}
export interface MenuAction {
  label: string;
  icon?: ComponentType<{ size?: number }>;
  /** A key or a word at the end of the line. */
  hint?: string;
  danger?: boolean;
  disabled?: boolean;
  /** Why it is off. */
  why?: string | false;
  /** Present for an entry that is on or off. */
  checked?: boolean;
  /** Asks this first, and runs the question's action in place of `run`. */
  confirm?: Question;
  run?: () => void | Promise<unknown>;
}
export interface Submenu { label: string; icon?: MenuAction["icon"]; entries: MenuEntries }
export type MenuEntry = MenuAction | Submenu | "separator";
/** Entries that do not apply can be left as false or null. Separators that are left over are dropped. */
export type MenuEntries = readonly (MenuEntry | false | null | undefined)[];

interface Request { x: number; y: number; label: string; entries: MenuEntry[]; container: Element; focus: HTMLElement | null }
interface Host { open: (request: Request) => void; ask: (question: Question) => void }
let host: Host | null = null;
/** Entries for a click where nothing has a menu of its own, by the component that adds them. */
const pageEntries = new Map<symbol, { last: boolean; entries: (target: Element) => MenuEntries }>();

/** Drops what does not apply, submenus without entries, and separators at an end or in a row. */
export function tidy(entries: MenuEntries): MenuEntry[] {
  const kept: MenuEntry[] = [];
  for (const entry of entries) {
    if (!entry) continue;
    if (entry === "separator") { if (kept.length && kept.at(-1) !== "separator") kept.push(entry); }
    else if ("entries" in entry) { const inner = tidy(entry.entries); if (inner.length) kept.push({ ...entry, entries: inner }); }
    else kept.push(entry);
  }
  if (kept.at(-1) === "separator") kept.pop();
  return kept;
}

/** The dialog or pop-up around an element. Outside an open dialog nothing can be clicked, so its menu is drawn inside. */
function layerOf(target: Element): Element {
  const popover = window.CSS?.supports?.("selector(:popover-open)") ? ":popover-open, " : "";
  return target.closest(popover + "dialog[open]") ?? document.fullscreenElement ?? document.body;
}

function show(event: MouseEvent, entries: MenuEntries, label: string) {
  const target = event.target instanceof Element ? event.target : document.body;
  const menu = tidy([selectionEntry(target), "separator", ...entries]);
  if (!menu.length) return;
  const at = target.getBoundingClientRect();
  // The menu key can send a click without a position.
  const placed = event.clientX > 0 || event.clientY > 0;
  host?.open({ x: placed ? event.clientX : at.left + 12, y: placed ? event.clientY : at.top + Math.min(at.height, 32),
    label, entries: menu, container: layerOf(target), focus: document.activeElement instanceof HTMLElement ? document.activeElement : null });
}

/**
 * Opens a menu for a right-click, a long press or the menu key. Use it as `onContextMenu`.
 * The innermost element wins, and a text field always gets the menu for text.
 */
export function openMenu(event: ReactMouseEvent, entries: MenuEntries | (() => MenuEntries), label: string) {
  if (!host || event.defaultPrevented || textField(event.target)) return;
  event.preventDefault();
  show(event.nativeEvent, typeof entries === "function" ? entries() : entries, label);
}

/** Opens the menu of the row or card around a button, just below that button. */
export function openMenuBelow(event: ReactMouseEvent<HTMLElement>) {
  const at = event.currentTarget.getBoundingClientRect();
  event.currentTarget.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: Math.max(1, at.left), clientY: at.bottom + 4 }));
}

/** Asks before something that is hard to take back. */
export function ask(question: Question) { host?.ask(question); }

/**
 * Adds entries to the menus of the page itself, for as long as the component is shown. `target` is what was clicked:
 * return only what fits that place. The frame around the page puts its entries `last`.
 */
export function usePageMenu(entries: (target: Element) => MenuEntries, last = false) {
  const latest = useRef(entries);
  latest.current = entries;
  useEffect(() => {
    const key = Symbol();
    pageEntries.set(key, { last, entries: target => latest.current(target) });
    return () => { pageEntries.delete(key); };
  }, [last]);
}

/** Draws the menus and replaces the browser's own menu everywhere. Mount it once for the whole window. */
export function ContextMenuHost() {
  const [request, setRequest] = useState<(Request & { key: number }) | null>(null);
  const [question, setQuestion] = useState<Question | null>(null);
  const [failure, setFailure] = useState("");
  const serial = useRef(0);
  useEffect(() => {
    const mine: Host = {
      open: next => { setFailure(""); setRequest({ ...next, key: ++serial.current }); },
      ask: setQuestion,
    };
    host = mine;
    const suppress = (event: MouseEvent) => {
      if (event.defaultPrevented) return;
      event.preventDefault();
      const target = event.target instanceof Element ? event.target : document.body;
      if (target.closest("[data-context-menu]")) return;
      const field = textField(target);
      if (field) { show(event, textFieldEntries(field), "Text"); return; }
      const own = tidy([...linkEntries(target), "separator", ...rowEntries(target)]);
      // A row has a menu of its own, and a dialog covers the page. Entries for the page would not fit either of them.
      const page = own.length || layerOf(target) !== document.body ? [] : [...pageEntries.values()].sort((a, b) => Number(a.last) - Number(b.last))
        .flatMap(({ entries }) => ["separator" as const, ...entries(target)]);
      show(event, [...own, ...page], "Page");
    };
    document.addEventListener("contextmenu", suppress);
    return () => { document.removeEventListener("contextmenu", suppress); if (host === mine) host = null; };
  }, []);
  useEffect(() => {
    if (!failure) return;
    const timer = window.setTimeout(() => setFailure(""), 10_000);
    return () => window.clearTimeout(timer);
  }, [failure]);
  function choose(entry: MenuAction) {
    const focus = request?.focus;
    setRequest(null);
    restoreFocus(focus);
    if (entry.confirm) { setQuestion(entry.confirm); return; }
    void Promise.resolve().then(() => entry.run?.()).catch(err => setFailure(errorText(err, "That did not work. Try again.")));
  }
  return <>
    {request && createPortal(<OpenMenu key={request.key} request={request} onChoose={choose} onClose={refocus => {
      setRequest(null);
      if (refocus) restoreFocus(request.focus);
    }} />, request.container)}
    {question && <QuestionDialog question={question} onClose={() => setQuestion(null)} />}
    {failure && <div className="undo-toast" role="alert"><span>{failure}</span><button type="button" onClick={() => setFailure("")}>Dismiss</button></div>}
  </>;
}

function QuestionDialog({ question, onClose }: { question: Question; onClose: () => void }) {
  const id = useId();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  async function go() {
    setBusy(true); setError("");
    try { await question.run(); onClose(); }
    catch (err) { setError(errorText(err, "That did not work. Try again.")); setBusy(false); }
  }
  return <Modal className="app-dialog" aria-labelledby={id} onDismiss={() => { if (!busy) onClose(); }}>
    <h2 id={id}>{question.title}</h2><p>{question.text}</p>
    {error && <p role="alert">{error}</p>}
    <div className="dialog-actions"><button type="button" autoFocus disabled={busy} onClick={onClose}>Cancel</button>
      <button type="button" className={question.danger ? "danger-btn" : "primary-btn"} disabled={busy} onClick={go}>{question.action}</button></div>
  </Modal>;
}

function OpenMenu({ request, onChoose, onClose }: { request: Request; onChoose: (entry: MenuAction) => void; onClose: (refocus: boolean) => void }) {
  const root = useRef<HTMLDivElement>(null);
  const close = useRef(onClose);
  close.current = onClose;
  useEffect(() => {
    const outside = (event: Event) => { if (!(event.target instanceof Node && root.current?.contains(event.target))) close.current(false); };
    const leave = () => close.current(false);
    // A menu that takes the place of this one gets the focus before this one is gone.
    const elsewhere = (event: Event) => { if (!(event.target instanceof Element && event.target.closest("[data-context-menu]"))) outside(event); };
    // The menu stays until the press has been handled: a dialog that sees it open does not take the press for its own.
    let closing: number | undefined;
    const press = (event: Event) => { window.clearTimeout(closing); closing = window.setTimeout(outside, 0, event); };
    document.addEventListener("pointerdown", press, true);
    document.addEventListener("wheel", outside, { capture: true, passive: true });
    // Another page or a dialog takes the focus, and so does everything that is reached without the pointer.
    document.addEventListener("focusin", elsewhere);
    window.addEventListener("popstate", leave);
    window.addEventListener("resize", leave);
    window.addEventListener("blur", leave);
    return () => {
      window.clearTimeout(closing);
      document.removeEventListener("pointerdown", press, true);
      document.removeEventListener("wheel", outside, true);
      document.removeEventListener("focusin", elsewhere);
      window.removeEventListener("popstate", leave);
      window.removeEventListener("resize", leave);
      window.removeEventListener("blur", leave);
    };
  }, []);
  return <div ref={root} data-context-menu>
    <MenuList label={request.label} entries={request.entries} at={{ left: request.x, right: request.x, top: request.y }} focusFirst
      onChoose={onChoose} onClose={() => onClose(true)} onLeave={() => onClose(true)} />
  </div>;
}

const MARGIN = 6;
/** Starts at the right of `at` where there is room, and otherwise at its left. */
function place(menu: HTMLElement, at: { left: number; right: number; top: number }) {
  const { width, height } = menu.getBoundingClientRect();
  const fitsRight = at.right + width + MARGIN <= window.innerWidth;
  const left = fitsRight ? at.right : at.left - width;
  menu.style.left = Math.max(MARGIN, Math.min(left, window.innerWidth - width - MARGIN)) + "px";
  menu.style.top = Math.max(MARGIN, Math.min(at.top, window.innerHeight - height - MARGIN)) + "px";
}

const HOVER_DELAY_MS = 140;

function MenuList({ label, entries, at, focusFirst, onChoose, onClose, onLeave }: {
  label: string; entries: MenuEntries; at: { left: number; right: number; top: number };
  /** Off for a submenu that opened under the pointer. */
  focusFirst: boolean;
  onChoose: (entry: MenuAction) => void;
  /** Closes this level only. */
  onClose: () => void;
  /** Closes every level. */
  onLeave: () => void;
}) {
  const list = useRef<HTMLDivElement>(null);
  const [submenu, setSubmenu] = useState<{ index: number; at: typeof at; focus: boolean } | null>(null);
  const hover = useRef<number | undefined>(undefined);
  const pointed = useRef(-1);
  const typed = useRef({ text: "", at: 0 });
  useLayoutEffect(() => {
    const menu = list.current!;
    menu.showPopover?.();
    place(menu, at);
    if (focusFirst) menu.focus();
    return () => window.clearTimeout(hover.current);
    // A menu keeps the place where it opened.
  }, []);
  const items = () => Array.from(list.current!.querySelectorAll<HTMLElement>(":scope > [role^='menuitem']"));
  function openSubmenu(index: number, focus: boolean) {
    const rect = items().find(item => item.dataset.index === String(index))!.getBoundingClientRect();
    setSubmenu({ index, focus, at: { left: rect.left + 2, right: rect.right - 2, top: rect.top - 6 } });
  }
  function keydown(event: KeyboardEvent) {
    if (event.ctrlKey || event.altKey || event.metaKey) return;
    pointed.current = -1;
    const all = items();
    const current = all.indexOf(document.activeElement as HTMLElement);
    const entry = current < 0 ? undefined : entries[Number(all[current].dataset.index)];
    const nested = entry && entry !== "separator" && "entries" in entry;
    if (event.key === "ArrowDown") all[(current + 1) % all.length]?.focus();
    else if (event.key === "ArrowUp") all[current <= 0 ? all.length - 1 : current - 1]?.focus();
    else if (event.key === "Home") all[0]?.focus();
    else if (event.key === "End") all.at(-1)?.focus();
    else if (event.key === "ArrowRight") { if (nested) openSubmenu(Number(all[current].dataset.index), true); }
    else if (event.key === "ArrowLeft") { if (list.current!.parentElement?.closest("[role='menu']")) onClose(); }
    else if (event.key === "Escape") onClose();
    else if (event.key === "Tab") onLeave();
    else if (event.key === "Enter" || event.key === " ") { if (current >= 0) all[current].click(); }
    else if (event.key.length === 1) {
      // Typing goes to the entry that starts with it. The same letter again goes to the next one.
      const now = Date.now();
      const text = now - typed.current.at < 700 ? typed.current.text + event.key.toLowerCase() : event.key.toLowerCase();
      typed.current = { text, at: now };
      const word = [...text].every(c => c === text[0]) ? text[0] : text;
      const from = current + (word.length === 1 ? 1 : 0);
      [...all.slice(from), ...all.slice(0, from)].find(item => item.dataset.label!.toLowerCase().startsWith(word))?.focus();
    }
    // Everything typed here stays here, also when the menu is drawn inside a dialog.
    event.preventDefault(); event.stopPropagation();
  }
  return <div ref={list} role="menu" aria-label={label} tabIndex={-1} popover="manual" className="panel context-menu" onKeyDown={keydown}>
    {entries.map((entry, index) => {
      if (!entry) return null;
      if (entry === "separator") return <div key={index} role="separator" />;
      const Icon = entry.icon;
      const nested = "entries" in entry;
      const open = submenu?.index === index;
      return <Fragment key={index}><button type="button" data-index={index} data-label={entry.label} tabIndex={-1}
        role={!nested && entry.checked !== undefined ? "menuitemcheckbox" : "menuitem"} aria-checked={nested ? undefined : entry.checked}
        aria-haspopup={nested ? "menu" : undefined} aria-expanded={nested ? open : undefined}
        aria-disabled={!nested && entry.disabled || undefined} {...off(!nested && entry.disabled && entry.why)} data-danger={!nested && entry.danger || undefined}
        onClick={() => {
          if (nested) openSubmenu(index, true);
          else if (!entry.disabled) onChoose(entry);
        }}
        // Not on enter: a menu that opens under a resting pointer must not follow it.
        onPointerMove={event => {
          if (event.pointerType === "touch" || pointed.current === index) return;
          pointed.current = index;
          event.currentTarget.focus({ preventScroll: true });
          window.clearTimeout(hover.current);
          if (open) return;
          hover.current = window.setTimeout(() => nested ? openSubmenu(index, false) : setSubmenu(null), HOVER_DELAY_MS);
        }}>
        <span className="context-icon">{!nested && entry.checked ? <CheckIcon size={16} /> : Icon && <Icon size={16} />}</span>
        <span className="context-label">{entry.label}{!nested && entry.confirm && "…"}</span>
        {nested ? <ChevronRightIcon size={14} /> : entry.hint && <kbd>{entry.hint}</kbd>}
      </button>
      {open && nested && <MenuList label={entry.label} entries={entry.entries} at={submenu.at} focusFirst={submenu.focus}
        onChoose={onChoose} onLeave={onLeave} onClose={() => {
          setSubmenu(null);
          items().find(other => other.dataset.index === String(index))?.focus();
        }} />}</Fragment>;
    })}
  </div>;
}

