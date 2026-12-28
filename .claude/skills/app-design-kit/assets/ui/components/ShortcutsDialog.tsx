import { useSyncExternalStore } from "react";
import { STORAGE_PREFIX } from "../skins";
import { CloseIcon } from "./Icons";
import { Modal } from "./interaction";

const key = `${STORAGE_PREFIX}.singleKeyShortcuts`;
let sessionPreference: boolean | undefined;
function enabled() {
  if (sessionPreference !== undefined) return sessionPreference;
  try { return localStorage.getItem(key) !== "false"; }
  catch { return true; }
}
function subscribe(update: () => void) {
  window.addEventListener(key, update);
  window.addEventListener("storage", update);
  return () => { window.removeEventListener(key, update); window.removeEventListener("storage", update); };
}
export function useSingleKeyShortcuts() {
  return useSyncExternalStore(subscribe, enabled, () => true);
}
/** Key and what it does, below a heading for each place where the keys work. */
export type ShortcutGroups = Record<string, readonly (readonly [keys: string, action: string])[]>;

export function ShortcutReference({ groups }: { groups: ShortcutGroups }) {
  const checked = useSingleKeyShortcuts();
  return <>
    <label className="check-row"><input type="checkbox" checked={checked} onChange={e => {
      const next = e.target.checked;
      try { localStorage.setItem(key, String(next)); sessionPreference = undefined; }
      catch { sessionPreference = next; }
      window.dispatchEvent(new Event(key));
    }} /> Shortcuts of a single key, such as j or x</label>
    <div className="shortcut-groups">{Object.entries(groups).map(([group, rows]) => <section key={group}>
      <h3>{group}</h3><table className="data-table" aria-label={group}><tbody>{rows.map(([binding, action]) =>
        <tr key={binding}><th scope="row"><kbd>{binding}</kbd></th><td>{action}</td></tr>)}</tbody></table>
    </section>)}</div>
    <p className="muted">Single keys are off while you type in a field. If the browser takes a shortcut for itself, press <kbd>Ctrl</kbd> <kbd>K</kbd> and pick the command.</p>
  </>;
}
export function ShortcutsDialog({ groups, onClose }: { groups: ShortcutGroups; onClose: () => void }) {
  return <Modal className="command-palette shortcuts-dialog" aria-labelledby="shortcuts-title" onDismiss={onClose}>
    <div className="dialog-heading"><h2 id="shortcuts-title">Keyboard shortcuts</h2>
      <button type="button" className="icon-button" aria-label="Close" title="Close" autoFocus onClick={onClose}><CloseIcon size={18} /></button></div>
    <ShortcutReference groups={groups} />
  </Modal>;
}
