// jsdom 31 added matchMedia over a fixed 1024px screen, which would put every
// test in the compact-rail layout. The suites assume the wide desktop layout
// and stub matchMedia themselves when they exercise another width.
Object.defineProperty(window, "matchMedia", { configurable: true, writable: true, value: undefined });

// Node 26 has a localStorage of its own, which is undefined without a file to keep it in and hides
// the one of jsdom.
for (const name of ["localStorage", "sessionStorage"] as const) {
  if (globalThis[name]) continue;
  const entries = new Map<string, string>();
  const storage: Storage = {
    get length() { return entries.size; },
    clear: () => entries.clear(),
    getItem: key => entries.get(String(key)) ?? null,
    key: index => [...entries.keys()][index] ?? null,
    removeItem: key => void entries.delete(String(key)),
    setItem: (key, value) => void entries.set(String(key), String(value)),
  };
  for (const target of new Set<object>([globalThis, window])) Object.defineProperty(target, name, { configurable: true, value: storage });
}
