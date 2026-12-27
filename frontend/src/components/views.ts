import { useState } from "react";
import type { ApiClient } from "../api";
import type { ContentType, Presentation } from "../contracts";
import { useSyncedPreference, type SyncedPreference } from "./stored";

export const VIEW_LABELS: Record<Presentation, string> = { grid: "Grid", gallery: "Gallery", details: "List (Details)", threaded: "Threaded" };
export type DefaultViews = Record<ContentType, Presentation>;
/** An archive or an NZB file has no picture to show, so its facts say more than a tile. */
export const DEFAULT_VIEWS: DefaultViews = { photos: "grid", videos: "grid", archives: "details", nzb: "details", unidentified: "grid" };

const isView = (value: unknown): value is Presentation => typeof value === "string" && Object.hasOwn(VIEW_LABELS, value);
/** The one view that every kind of file had before each got its own. */
const OLD_KEY = "bindiggity.presentation";
export function readViews(value: unknown): DefaultViews {
  const saved = (value && typeof value === "object" ? value : {}) as Record<string, unknown>;
  let old: string | null = null;
  if (!value) try { old = localStorage.getItem(OLD_KEY); } catch { /* Storage may be disabled. */ }
  const pick = (type: ContentType) => isView(saved[type]) ? saved[type] : isView(old) && type !== "archives" && type !== "nzb" ? old : DEFAULT_VIEWS[type];
  return { photos: pick("photos"), videos: pick("videos"), archives: pick("archives"), nzb: pick("nzb"), unidentified: pick("unidentified") };
}

const PREFERENCE: SyncedPreference<DefaultViews> = { server: "default_views", local: "bindiggity.defaultViews", read: readViews,
  failed: "Could not save the view." };

/** The view of each kind of file. A saved search opens in its own view, which changes no default. */
export function useViews(client: ApiClient, autoLoad: boolean, type: ContentType, onStatus: (message: string) => void) {
  const [views, saveViews] = useSyncedPreference(client, autoLoad, PREFERENCE, onStatus);
  const [borrowed, setBorrowed] = useState<{ type: ContentType; view: Presentation } | null>(null);
  return { views, saveViews, presentation: borrowed?.type === type ? borrowed.view : views[type],
    choose: (view: Presentation) => { setBorrowed(null); if (view !== views[type]) saveViews({ ...views, [type]: view }); },
    /** Without a view, the kind of file is shown in its default again. */
    borrow: (type: ContentType, view?: Presentation) => setBorrowed(view ? { type, view } : null) };
}
