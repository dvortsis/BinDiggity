import type { MenuAction, MenuEntries, Submenu } from "./contextMenu";
import { copyText } from "./editMenu";

const ROW = "li, tbody tr, [role='treeitem'], article";

const spoken = (element: Element) => {
  const copy = element.cloneNode(true) as Element;
  // A count beside a name is no part of it.
  copy.querySelectorAll(".visually-hidden, [aria-hidden='true'], .item-count").forEach(part => part.remove());
  return copy.textContent?.trim() ?? "";
};

/** The glyph of a button, for its line in the menu. */
function glyph(button: Element): MenuAction["icon"] {
  const path = button.querySelector("svg path")?.getAttribute("d");
  return path ? ({ size = 16 }) => <svg aria-hidden="true" width={size} height={size} viewBox="0 0 20 20" fill="none" stroke="currentColor"
    strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round"><path d={path} /></svg> : undefined;
}

function choose(select: HTMLSelectElement, value: string) {
  // React listens for the event, and reads the value that the prototype's setter leaves.
  Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value")!.set!.call(select, value);
  select.dispatchEvent(new Event("change", { bubbles: true }));
}

/**
 * The buttons, checkboxes and drop-downs of the row at this place, as menu entries. The menu presses the real control,
 * so that both always do the same, ask the same question and are switched off together. `copy` takes the place of
 * "Copy name", where the row knows better what its name is.
 */
export function rowEntries(target: Element, copy?: MenuEntries): MenuEntries {
  const row = target.closest(ROW);
  if (!row) return [];
  const controls = [...row.querySelectorAll<HTMLElement>("button, input[type='checkbox'], select")].filter(control =>
    control.closest(ROW) === row && !control.closest("[popover], form, .confirm-box, .job-details") && control.ariaHasPopup !== "menu" && !control.closest("details:not([open])") &&
    control.checkVisibility?.() !== false);
  const seen = new Set<string>();
  const entries = controls.flatMap((control): (MenuAction | Submenu)[] => {
    const input = control instanceof HTMLInputElement ? control : null;
    const label = control.dataset.menuLabel ?? ((input ? input.labels?.[0] && spoken(input.labels[0]) : control instanceof HTMLSelectElement ? "" : spoken(control)) ||
      control.title || control.getAttribute("aria-label"));
    if (!label || seen.has(label)) return [];
    seen.add(label);
    if (control instanceof HTMLSelectElement) return control.disabled ? [] : [{ label, entries: [...control.options].filter(option => !option.disabled).map(option =>
      ({ label: option.text, checked: option.selected, run: () => choose(control, option.value) })) }];
    const { disabled } = control as HTMLButtonElement;
    return [{ label, icon: glyph(control), disabled, checked: input?.checked, danger: "danger" in control.dataset || undefined, run: () => control.click() }];
  });
  const named = row.querySelector("strong, .thread-toggle, .link-button");
  const name = named && spoken(named);
  return [...entries, "separator", ...(copy ?? [!!name && { label: "Copy name", run: () => copyText(name) }]), "separator"];
}
