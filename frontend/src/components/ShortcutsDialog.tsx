import { useSyncExternalStore } from "react";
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
  Workspace: [["Ctrl+K", "Search or run a command"], ["/", "Search the catalog"], ["Alt+1 to Alt+8", "Open Home, Discover, Groups, Saved views, Queue, Downloads, Rules or Settings"], ["[", "Toggle navigation"], ["?", "Open shortcuts"]],
  "Browse & Selection": [["j / k", "Next or previous result"], ["Arrow keys", "Move between results"], ["Space / x", "Toggle selection"], ["Enter", "Inspect set or preview file"], ["i", "Toggle Details"], ["Escape", "Dismiss a layer or clear selection"]],
  Tabs: [["Left / Right", "Previous or next tab"], ["Home / End", "First or last tab"]],
  "Media Viewer": [["Left / Right", "Previous or next file and stop slideshow"], ["f", "Enter or leave full screen"], ["d", "Dock the viewer beside results, or expand it"], ["Escape", "Leave full screen, or close viewer"]],
};
export function ShortcutReference() {
  const checked = useSingleCharacterShortcuts();
  return <>
    <label className="check-row"><input type="checkbox" checked={checked} onChange={e => {
      const next = e.target.checked;
      try { localStorage.setItem(key, String(next)); sessionPreference = undefined; }
      catch { sessionPreference = next; }
      window.dispatchEvent(new Event(key));
    }} /> Single-character shortcuts</label>
    <div className="shortcut-groups">{Object.entries(groups).map(([group, rows]) => <section key={group}>
      <h3>{group}</h3><table className="data-table" aria-label={group}><tbody>{rows.map(([binding, action]) =>
        <tr key={binding}><th scope="row"><kbd>{binding}</kbd></th><td>{action}</td></tr>)}</tbody></table>
    </section>)}</div>
    <p className="muted">If your browser reserves a shortcut, use the navigation buttons or Search or run a command.
      AltGr combinations remain available for text entry.</p>
  </>;
}
export function ShortcutsDialog({ onClose }: { onClose: () => void }) {
  return <Modal className="command-palette shortcuts-dialog" aria-labelledby="shortcuts-title" onDismiss={onClose}>
    <div className="dialog-heading"><h2 id="shortcuts-title">Keyboard shortcuts</h2>
      <button type="button" autoFocus onClick={onClose}>Close</button></div>
    <ShortcutReference />
  </Modal>;
}
