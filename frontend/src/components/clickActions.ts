import { useCallback, useEffect, useRef, useState } from "react";
import { errorText, type ApiClient } from "../api";

export const FILE_CLICKS = {
  viewer: "Open it in the viewer, over the page",
  pane: "Show it in the preview pane",
  corner: "Open it in a small player in the corner",
  window: "Open it in a separate window",
  select: "Select it",
  download: "Download it",
} as const;
export const SET_CLICKS = {
  pane: "Show it in the preview pane",
  files: "Show its files in the list",
  viewer: "Open its files in the viewer",
  select: "Select it",
} as const;
export type FileClick = keyof typeof FILE_CLICKS;
export type SetClick = keyof typeof SET_CLICKS;
/** What a click and a double-click do. The first click of a double-click has done its work already. */
export interface ClickActions { file: FileClick; file_double: FileClick; set: SetClick; set_double: SetClick }
export const DEFAULT_CLICKS: ClickActions = { file: "viewer", file_double: "viewer", set: "pane", set_double: "files" };

const STORAGE_KEY = "bindiggity.clickActions";
export function readClickActions(value: unknown): ClickActions {
  const saved = (value && typeof value === "object" ? value : {}) as Record<string, unknown>;
  const pick = <T extends string>(options: Record<T, string>, key: keyof ClickActions) =>
    typeof saved[key] === "string" && Object.hasOwn(options, saved[key]) ? saved[key] as T : DEFAULT_CLICKS[key] as T;
  return { file: pick(FILE_CLICKS, "file"), file_double: pick(FILE_CLICKS, "file_double"), set: pick(SET_CLICKS, "set"), set_double: pick(SET_CLICKS, "set_double") };
}
function load() {
  try { return readClickActions(JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "null")); } catch { return DEFAULT_CLICKS; }
}
function cache(actions: ClickActions) {
  try { localStorage.setItem(STORAGE_KEY, JSON.stringify(actions)); } catch { /* Storage may be disabled. */ }
}

/** The remembered choice. The one saved on the server is used in every browser. */
export function useClickActions(client: ApiClient, autoLoad: boolean, onStatus: (message: string) => void) {
  const [clicks, setClicks] = useState(load);
  const edits = useRef(0);
  const writes = useRef(Promise.resolve());
  useEffect(() => {
    if (!autoLoad || typeof client.getUiPreferences !== "function") return;
    let current = true;
    void client.getUiPreferences().then(prefs => {
      if (!current || edits.current || !prefs.click_actions) return;
      const saved = readClickActions(prefs.click_actions);
      setClicks(saved);
      cache(saved);
    }).catch(() => { /* The local preference is available offline. */ });
    return () => { current = false; };
  }, [client, autoLoad]);
  const saveClicks = useCallback((next: ClickActions) => {
    const version = ++edits.current;
    setClicks(next);
    cache(next);
    if (typeof client.saveUiPreferences !== "function") return;
    // The server replaces the whole document. Merge other keys and serialize rapid edits.
    writes.current = writes.current.then(async () => {
      if (edits.current !== version) return;
      const prefs = await client.getUiPreferences?.();
      if (edits.current === version) await client.saveUiPreferences({ ...prefs, click_actions: next });
    }).catch(err => onStatus(errorText(err, "Could not save what a click does.")));
  }, [client, onStatus]);
  return { clicks, saveClicks };
}
