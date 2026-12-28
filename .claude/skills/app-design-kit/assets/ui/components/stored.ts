import { useEffect, useRef, useState } from "react";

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

