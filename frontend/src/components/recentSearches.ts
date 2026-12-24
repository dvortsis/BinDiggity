const KEY = "bindiggity.recentSearches";
const LIMIT = 8;

/** The latest searches of this browser, newest first. */
export function recentSearches(): string[] {
  try {
    const stored: unknown = JSON.parse(localStorage.getItem(KEY) ?? "[]");
    return Array.isArray(stored) ? stored.filter((text): text is string => typeof text === "string" && !!text.trim()).slice(0, LIMIT) : [];
  } catch { return []; }
}

export function rememberSearch(text: string) {
  const search = text.trim();
  if (!search) return;
  const others = recentSearches().filter(old => old.toLowerCase() !== search.toLowerCase());
  try { localStorage.setItem(KEY, JSON.stringify([search, ...others].slice(0, LIMIT))); } catch { /* Storage may be disabled. */ }
}

export function clearRecentSearches() {
  try { localStorage.removeItem(KEY); } catch { /* Storage may be disabled. */ }
}
