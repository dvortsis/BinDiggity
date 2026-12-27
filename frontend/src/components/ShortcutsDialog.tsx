import { useSyncExternalStore } from "react";
import { CloseIcon } from "./Icons";
import { Modal } from "./interaction";

const key = "bindiggity.singleCharShortcuts";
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
export function useSingleCharacterShortcuts() {
  return useSyncExternalStore(subscribe, enabled, () => true);
}
const groups = {
  Everywhere: [["Ctrl+K", "Search or run a command"], ["/", "Search the catalog"], ["Alt+1 to Alt+8", "Open Home, Discover, Groups, Saved views, Queue, Downloads, Rules or Settings, in this order"], ["[", "Show or hide the navigation"], ["r", "Refresh what the page shows"], ["Menu key or Shift+F10", "Open the right-click menu of what has the focus"], ["?", "Open this list"]],
  "Discover": [["j / k", "Next or previous result"], ["Arrow keys", "Move between results"], ["Space / x", "Select or clear the result"], ["Home / End", "First or last result on the page"], ["Enter", "Do the same as a click, as chosen in Settings, Browsing"], ["Ctrl+click", "Select one more result"], ["Shift+click", "Select every result up to this one"], ["Ctrl+A", "Select all results on the page"], ["i", "Show or hide the details panel"], ["t", "Collapse the menu bar into the top bar, or show it again"], ["Escape", "Close the panel on top, clear the selection, or go back from an opened group"]],
  Tabs: [["Left / Right", "Previous or next tab"], ["Home / End", "First or last tab"]],
  Player: [["Left / Right", "Previous or next file, and stop the slideshow"], ["f", "Enter or leave full screen"], ["d", "Dock the player beside the results, or expand it"], ["Escape", "Leave full screen, or close the player"]],
};
export function ShortcutReference() {
  const checked = useSingleCharacterShortcuts();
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
export function ShortcutsDialog({ onClose }: { onClose: () => void }) {
  return <Modal className="command-palette shortcuts-dialog" aria-labelledby="shortcuts-title" onDismiss={onClose}>
    <div className="dialog-heading"><h2 id="shortcuts-title">Keyboard shortcuts</h2>
      <button type="button" className="icon-button" aria-label="Close" title="Close" autoFocus onClick={onClose}><CloseIcon size={18} /></button></div>
    <ShortcutReference />
  </Modal>;
}
