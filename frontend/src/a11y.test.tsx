import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { App } from "./App";
import { THEMES, contrastRatio } from "./themes";
(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

if (typeof window.localStorage?.getItem !== "function") {
  const store = new Map<string, string>();
  Object.defineProperty(window, "localStorage", {
    configurable: true,
    value: {
      getItem: (k: string) => store.get(k) ?? null,
      setItem: (k: string, v: string) => {
        store.set(k, String(v));
      },
      removeItem: (k: string) => {
        store.delete(k);
      },
      clear: () => {
        store.clear();
      },
      key: (i: number) => Array.from(store.keys())[i] ?? null,
      get length() {
        return store.size;
      },
    } satisfies Storage,
  });
}


const pairs = [
  ["text", "bg"], ["text", "surface"], ["text", "surfaceAlt"],
  ["muted", "bg"], ["accentText", "accent"], ["danger", "surface"],
] as const;

describe("PRD-011 theme contrast", () => {
  it("ships 15 light and 15 dark palettes with distinct IDs", () => {
    expect(THEMES).toHaveLength(30);
    expect(new Set(THEMES.map(theme => theme.id)).size).toBe(30);
    for (const scheme of ["light", "dark"]) {
      expect(THEMES.filter(theme => theme.scheme === scheme)).toHaveLength(15);
    }
  });

  it.each(THEMES)("$id meets AA for every required text pair", ({ tokens }) => {
    for (const [fg, bg] of pairs) {
      expect(contrastRatio(tokens[fg], tokens[bg]), fg + " on " + bg).toBeGreaterThanOrEqual(4.5);
    }
  });
});

let root: Root;
let host: HTMLDivElement;

async function mount() {
  const responses: Record<string, unknown> = {
    "/api/v1/auth/status": { authenticated: true, mode: "loopback" },
    "/api/v1/query": {
      meta: { semantic_version: 1, catalog_revision: 1, policy_generation: 1 },
      total_distinct: 1, next_cursor: null, hierarchy: [],
      items: [{ file_id: "1", content_type: "photos", display_filename: "sample.jpg",
        known_bytes: 128, completeness: "unknown", availability: "unknown" }],
    },
    "/api/v1/groups": { groups: [] }, "/api/v1/providers": { providers: [] },
    "/api/v1/jobs": { jobs: [] }, "/api/v1/downloads": { jobs: [], local_copies: [] },
  };
  vi.stubGlobal("fetch", async (url: string) => Response.json(responses[url] ?? {}));
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  await act(async () => root.render(<App />));
}

afterEach(() => {
  if (host?.isConnected) {
    act(() => root.unmount());
    host.remove();
  }
  vi.unstubAllGlobals();
});

type Control = HTMLButtonElement | HTMLInputElement | HTMLSelectElement | HTMLTextAreaElement;

function auditControls(scope: Element) {
  const controls = scope.querySelectorAll<Control>("button,input,select,textarea");
  expect(controls.length).toBeGreaterThan(0);
  for (const el of controls) {
    const names = [
      el.getAttribute("aria-label"), el.title,
      ...(el.getAttribute("aria-labelledby") ?? "").split(/\s+/).map(id => document.getElementById(id)?.textContent),
      ...Array.from(el.labels ?? [], label => {
        const copy = label.cloneNode(true) as Element;
        copy.querySelectorAll("input,select,textarea,button").forEach(node => node.remove());
        return copy.textContent;
      }),
      el.tagName === "BUTTON" ? el.textContent : "",
    ];
    expect(names.some(name => name?.trim()), el.outerHTML).toBe(true);
  }
}

const sections = ["Browse", "Saved & Scopes", "NZB & Archives", "Policies", "Storage & Backups", "Settings & Activity"];

describe("PRD-011 / AID-037 workspace accessibility", () => {
  it("links the skip control to the results and exposes workspace landmarks", async () => {
    await mount();
    const main = host.querySelector("main")!;
    expect(main).toBeTruthy();
    const skip = host.querySelector("a.skip-link");
    expect(skip?.getAttribute("href")).toBe("#" + main.id);
    expect(skip?.textContent?.trim()).toBeTruthy();
    expect(host.querySelector("header")).toBeTruthy();
    expect(host.querySelector('nav[aria-label="Workspace sections"]')).toBeTruthy();
  });

  it.each(sections)("names the controls in %s", async section => {
    await mount();
    const nav = host.querySelector('nav[aria-label="Workspace sections"]')!;
    const button = [...nav.querySelectorAll("button")].find(el => el.textContent === section)!;
    await act(async () => button.click());
    expect(button.getAttribute("aria-current")).toBe("page");
    const view = section === "Browse" ? host.querySelector(".browse-view")
      : host.querySelector('[role="region"][aria-label="' + section + '"]');
    expect(view?.closest("[hidden]")).toBeNull();
    auditControls(view!);
    auditControls(nav);
    auditControls(host.querySelector("header")!);
  });

  it.each([
    ["ArrowRight", "Photos", "Videos"], ["ArrowRight", "Videos", "Archives"],
    ["ArrowRight", "Archives", "Unidentified"], ["ArrowLeft", "Unidentified", "Archives"],
    ["Home", "Archives", "Photos"], ["End", "Videos", "Unidentified"],
  ])("%s from %s focuses and selects %s", async (key, from, to) => {
    await mount();
    const list = host.querySelector('[role="tablist"]')!;
    const tabs = [...list.querySelectorAll<HTMLButtonElement>('[role="tab"]')];
    expect(tabs.map(tab => tab.textContent)).toEqual(["Photos", "Videos", "Archives", "Unidentified"]);
    const start = tabs.find(tab => tab.textContent === from)!;
    await act(async () => start.click());
    start.focus();
    await act(async () => {
      start.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
    });
    const selected = tabs.find(tab => tab.textContent === to)!;
    expect(document.activeElement).toBe(selected);
    expect(tabs.filter(tab => tab.getAttribute("aria-selected") === "true")).toEqual([selected]);
    expect(tabs.filter(tab => tab.tabIndex === 0)).toEqual([selected]);
    const panel = host.querySelector('[role="tabpanel"]')!;
    expect(selected.getAttribute("aria-controls")).toBe(panel.id);
    expect(panel.getAttribute("aria-labelledby")).toBe(selected.id);
  });

  it("opens a named modal preview with named controls", async () => {
    // jsdom lacks the native dialog methods used on mount and unmount.
    const proto = HTMLDialogElement.prototype;
    const needsShim = typeof proto.showModal !== "function";
    if (needsShim) {
      proto.showModal = function () { this.open = true; };
      proto.close = function () { this.open = false; };
    }
    try {
      await mount();
      const preview = [...host.querySelectorAll("button")].find(el => el.textContent === "Preview")!;
      await act(async () => preview.click());
      const dialog = host.querySelector('dialog[open][role="dialog"][aria-modal="true"]')!;
      const title = document.getElementById(dialog.getAttribute("aria-labelledby")!);
      expect(title?.textContent).toBe("sample.jpg");
      auditControls(dialog);
      await act(async () => dialog.querySelector("button")!.click());
    } finally {
      if (host?.querySelector("dialog")) act(() => root.render(null));
      if (needsShim) {
        Reflect.deleteProperty(proto, "showModal");
        Reflect.deleteProperty(proto, "close");
      }
    }
  });
});

describe("authentication and configuration accessibility", () => {
  it.each(["docker", "loopback"] as const)("labels the %s gate and announces empty submissions", async mode => {
    vi.stubGlobal("fetch", async () => Response.json({ authenticated: false, mode }));
    host = document.createElement("div");
    document.body.append(host);
    root = createRoot(host);
    await act(async () => root.render(<App />));
    const main = host.querySelector("main")!;
    expect(main.querySelector("h1")?.textContent).toBe("schmoozeNET");
    auditControls(main);
    const field = main.querySelector("input")!;
    expect(field.labels?.[0].textContent).toBe(mode === "docker" ? "Admin Password" : "Bootstrap Nonce");
    expect(field.type).toBe("password");
    await act(async () => main.querySelector("form button")!.dispatchEvent(new MouseEvent("click", { bubbles: true })));
    expect(main.querySelector('[role="alert"]')?.textContent).toContain("Enter your");
  });

  it("names the provider and follow forms and their fields", async () => {
    await mount();
    const settings = [...host.querySelectorAll("nav button")].find(el => el.textContent === "Settings & Activity") as HTMLButtonElement;
    await act(async () => settings.click());
    const panel = host.querySelector('[aria-labelledby="provider-heading"]')!;
    expect(panel.querySelector("h2")?.textContent).toBe("Providers & Newsgroups");
    expect([...panel.querySelectorAll("form")].map(form =>
      document.getElementById(form.getAttribute("aria-labelledby")!)?.textContent
    )).toEqual(["Add Provider", "Follow Newsgroup & Queue Crawl"]);
    auditControls(panel);
  });
});
