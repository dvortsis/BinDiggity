import { useCallback, useEffect, useRef, useState } from "react";
import { errorText, type ApiClient } from "../api";

/**
 * "Unlimited" is this page size. The list reads batches of this many files as it is scrolled, so that
 * saved views and the query itself need no second setting. It is not offered as a page of its own.
 */
export const UNLIMITED = 400;
export const PAGE_SIZES = [25, 50, 100, 250, 500, 1000, 2500, 5000] as const;
export const DEFAULT_PAGE_SIZE = 100;
/** Views saved before the page size could be chosen all carry this size. */
const FIXED_PAGE_SIZE = 25;
const STORAGE_KEY = "bindiggity.filesPerPage";

function readPageSize(value: unknown): number | null {
  const size = Number(value);
  return size === UNLIMITED || (PAGE_SIZES as readonly number[]).includes(size) ? size : null;
}

/** The size a saved view opens with: its own, unless it was saved before there was a choice. */
export function savedViewPageSize(saved: number, preferred: number) {
  return saved === FIXED_PAGE_SIZE ? preferred : saved;
}

export function loadPageSize(): number {
  try { return readPageSize(localStorage.getItem(STORAGE_KEY)) ?? DEFAULT_PAGE_SIZE; }
  catch { return DEFAULT_PAGE_SIZE; }
}

function cachePageSize(size: number) {
  try { localStorage.setItem(STORAGE_KEY, String(size)); } catch { /* Storage may be disabled. */ }
}

/** The remembered page size. `onLoaded` gets the size saved on the server when it differs from this browser's. */
export function usePageSizePreference(client: ApiClient, autoLoad: boolean, onLoaded: (size: number) => void, onStatus: (message: string) => void) {
  const [pageSize, setPageSize] = useState(loadPageSize);
  const edits = useRef(0);
  const writes = useRef(Promise.resolve());
  const loaded = useRef(onLoaded);
  loaded.current = onLoaded;
  useEffect(() => {
    if (!autoLoad || typeof client.getUiPreferences !== "function") return;
    let current = true;
    void client.getUiPreferences().then(prefs => {
      const size = readPageSize(prefs.files_per_page);
      if (!current || edits.current || size === null || size === loadPageSize()) return;
      setPageSize(size);
      cachePageSize(size);
      loaded.current(size);
    }).catch(() => { /* The local preference is available offline. */ });
    return () => { current = false; };
  }, [client, autoLoad]);
  const savePageSize = useCallback((size: number) => {
    const version = ++edits.current;
    setPageSize(size);
    cachePageSize(size);
    if (typeof client.saveUiPreferences !== "function") return;
    // The server replaces the whole document. Merge other keys and serialize rapid edits.
    writes.current = writes.current.then(async () => {
      if (edits.current !== version) return;
      const prefs = await client.getUiPreferences?.();
      if (edits.current === version) await client.saveUiPreferences({ ...prefs, files_per_page: size });
    }).catch(err => onStatus(errorText(err, "Could not save the number of files per page.")));
  }, [client, onStatus]);
  return { pageSize, savePageSize };
}
