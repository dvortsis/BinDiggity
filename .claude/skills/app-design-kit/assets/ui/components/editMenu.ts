import type { MenuEntries, MenuEntry } from "./contextMenu";
import { ExternalIcon } from "./Icons";

type Field = HTMLInputElement | HTMLTextAreaElement | HTMLElement;
const TEXT_TYPES = ["text", "search", "password", "email", "url", "tel", "number"];

/** The text field at this place, if there is one. */
export function textField(target: EventTarget | null): Field | null {
  if (!(target instanceof Element)) return null;
  const field = target.closest<HTMLElement>('input, textarea, [contenteditable]:not([contenteditable="false"])');
  return field instanceof HTMLInputElement && !TEXT_TYPES.includes(field.type) ? null : field;
}

/** Copies text. A page that is served without encryption has no clipboard of its own, so it copies through a field. */
export async function copyText(text: string): Promise<void> {
  try { await navigator.clipboard.writeText(text); return; }
  catch { /* Not allowed here, or not there at all. */ }
  const active = document.activeElement;
  const field = document.createElement("textarea");
  field.value = text;
  field.style.cssText = "position:fixed;opacity:0";
  // Nothing outside an open dialog can have the focus.
  (active?.closest("dialog[open]") ?? document.body).append(field);
  field.focus();
  field.select();
  const copied = document.execCommand?.("copy");
  field.remove();
  if (active instanceof HTMLElement) active.focus();
  if (!copied) throw new Error("The browser did not allow copying.");
}

/** Cut, copy and paste, which the browser's own menu had. The commands keep the browser's undo history. */
export function textFieldEntries(field: Field): MenuEntries {
  const input = field instanceof HTMLInputElement || field instanceof HTMLTextAreaElement ? field : null;
  const secret = input?.type === "password";
  const locked = !!input && (input.readOnly || input.disabled);
  const text = input ? input.value : field.textContent ?? "";
  // A number field does not tell its selection.
  const known = input && input.selectionStart !== null;
  const picked = !input ? !!window.getSelection()?.toString() : known ? input.selectionStart !== input.selectionEnd : !!text;
  const command = (name: string, value?: string) => () => {
    field.focus();
    if (!document.execCommand(name, false, value)) throw new Error("The browser did not allow this. Use the keyboard for it.");
  };
  const locks = locked && "This text cannot be changed", nothing = !picked && "Select some text first", hidden = secret && "Passwords are not copied";
  return [
    { label: "Undo", hint: "Ctrl+Z", disabled: locked, why: locks, run: () => { field.focus(); document.execCommand("undo"); } }, "separator",
    { label: "Cut", hint: "Ctrl+X", disabled: locked || secret || !picked, why: locks || hidden || nothing, run: command("cut") },
    { label: "Copy", hint: "Ctrl+C", disabled: secret || !picked, why: hidden || nothing, run: command("copy") },
    { label: "Paste", hint: "Ctrl+V", disabled: locked, why: locks, run: async () => {
      let pasted: string;
      try { pasted = await navigator.clipboard.readText(); }
      catch { field.focus(); throw new Error("The browser does not let this page read the clipboard. Press Ctrl+V to paste."); }
      if (pasted) command("insertText", pasted)();
    } },
    { label: "Delete", disabled: locked || !picked, why: locks || nothing, run: command("delete") }, "separator",
    { label: "Select all", hint: "Ctrl+A", disabled: !text, why: !text && "There is no text", run: () => { field.focus(); if (input) input.select(); else document.execCommand("selectAll"); } },
  ];
}

/** Copies marked text, when the click was on that text. */
export function selectionEntry(target: Element): MenuEntry | null {
  const selection = window.getSelection();
  const text = selection?.toString().trim();
  if (!selection || !text || textField(target) || !selection.containsNode(target, true)) return null;
  return { label: "Copy the marked text", hint: "Ctrl+C", run: () => copyText(text) };
}

export function linkEntries(target: Element): MenuEntries {
  const link = target.closest<HTMLAnchorElement>("a[href]");
  if (!link || link.getAttribute("href")!.startsWith("#")) return [];
  return [
    { label: "Open link in a new tab", icon: ExternalIcon, run: () => { window.open(link.href, "_blank", "noopener"); } },
    { label: "Copy link address", run: () => copyText(link.href) },
  ];
}
