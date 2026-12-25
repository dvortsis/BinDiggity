import type { ApiClient } from "../api";
import { useSyncedPreference, type SyncedPreference } from "./stored";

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

export function readClickActions(value: unknown): ClickActions {
  const saved = (value && typeof value === "object" ? value : {}) as Record<string, unknown>;
  const pick = <T extends string>(options: Record<T, string>, key: keyof ClickActions) =>
    typeof saved[key] === "string" && Object.hasOwn(options, saved[key]) ? saved[key] as T : DEFAULT_CLICKS[key] as T;
  return { file: pick(FILE_CLICKS, "file"), file_double: pick(FILE_CLICKS, "file_double"), set: pick(SET_CLICKS, "set"), set_double: pick(SET_CLICKS, "set_double") };
}

const PREFERENCE: SyncedPreference<ClickActions> = { server: "click_actions", local: "bindiggity.clickActions", read: readClickActions,
  failed: "Could not save what a click does." };

/** The remembered choice. The one saved on the server is used in every browser. */
export function useClickActions(client: ApiClient, autoLoad: boolean, onStatus: (message: string) => void) {
  const [clicks, saveClicks] = useSyncedPreference(client, autoLoad, PREFERENCE, onStatus);
  return { clicks, saveClicks };
}
