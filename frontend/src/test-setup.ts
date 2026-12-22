// jsdom 31 added matchMedia over a fixed 1024px screen, which would put every
// test in the compact-rail layout. The suites assume the wide desktop layout
// and stub matchMedia themselves when they exercise another width.
Object.defineProperty(window, "matchMedia", { configurable: true, writable: true, value: undefined });
