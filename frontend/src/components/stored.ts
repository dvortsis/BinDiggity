import { useCallback, useEffect, useRef, useState } from "react";
import { errorText, type ApiClient } from "../api";

/** A small preference of this browser. `parse` gets the stored text, or null, and gives the value to start with. */
export function useStored<T extends string | number | boolean | null>(key: string, parse: (stored: string | null) => T) {
  const [value, setValue] = useState<T>(() => {
    try { return parse(localStorage.getItem(key)); } catch { return parse(null); }
  });
  const saved = useRef(value);
  useEffect(() => {
    if (saved.current === value) return;
    saved.current = value;
    try {
      if (value === null) localStorage.removeItem(key);
      else localStorage.setItem(key, String(value));
    } catch { /* Storage may be disabled. */ }
  }, [key, value]);
  return [value, setValue] as const;
}

/** A stored size in pixels, or null for the automatic size. */
export function parseSize(stored: string | null): number | null {
  const size = Number(stored);
  return stored !== null && Number.isFinite(size) && size > 0 ? Math.round(size) : null;
}

/** A preference that the server keeps for every browser, and this browser for the next start. */
export interface SyncedPreference<T> {
  /** Its name in the preferences on the server. */
  server: string;
  /** Its name in the storage of this browser. */
  local: string;
  /** Makes a complete value of whatever was saved. Null means that nothing was. */
  read: (saved: unknown) => T;
  /** What to say when the server does not take it. */
  failed: string;
}

export function useSyncedPreference<T>(client: ApiClient, autoLoad: boolean, { server, local, read, failed }: SyncedPreference<T>, onStatus: (message: string) => void) {
  const [value, setValue] = useState<T>(() => {
    try { return read(JSON.parse(localStorage.getItem(local) ?? "null")); } catch { return read(null); }
  });
  const edits = useRef(0);
  const writes = useRef(Promise.resolve());
  const cache = useCallback((next: T) => {
    try { localStorage.setItem(local, JSON.stringify(next)); } catch { /* Storage may be disabled. */ }
  }, [local]);
  useEffect(() => {
    if (!autoLoad || typeof client.getUiPreferences !== "function") return;
    let current = true;
    void client.getUiPreferences().then(prefs => {
      if (!current || edits.current || !prefs[server]) return;
      const saved = read(prefs[server]);
      setValue(saved);
      cache(saved);
    }).catch(() => { /* The local preference is available offline. */ });
    return () => { current = false; };
  }, [client, autoLoad, server, read, cache]);
  const save = useCallback((next: T) => {
    const version = ++edits.current;
    setValue(next);
    cache(next);
    if (typeof client.saveUiPreferences !== "function") return;
    // The server replaces the whole document. Merge other keys and serialize rapid edits.
    writes.current = writes.current.then(async () => {
      if (edits.current !== version) return;
      const prefs = await client.getUiPreferences?.();
      if (edits.current === version) await client.saveUiPreferences({ ...prefs, [server]: next });
    }).catch(err => onStatus(errorText(err, failed)));
  }, [client, onStatus, server, failed, cache]);
  return [value, save] as const;
}
