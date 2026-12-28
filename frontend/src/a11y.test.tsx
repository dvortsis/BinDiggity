import { about, noBackups, nothingToCompact, playbackSettings, thumbnailSettings, workSchedule } from "./test-fixtures";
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
  ["muted", "bg"], ["muted", "surface"], ["accentText", "accent"], ["danger", "surface"],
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
    "/api/v1/about": about,
    "/api/v1/query": {
      meta: { semantic_version: 1, catalog_revision: 1, policy_generation: 1 },
      total_distinct: 1, next_cursor: null, hierarchy: [],
      items: [{ file_id: "1", content_type: "photos", display_filename: "sample.jpg",
        known_bytes: 128, completeness: "unknown", availability: "unknown" }],
    },
    "/api/v1/groups": { groups: [] }, "/api/v1/groups/directory": { items: [], total: 0, last_synced_utc: null }, "/api/v1/providers": { providers: [{endpoint_id: "5", name: "News", role: "primary"}] },
    "/api/v1/policies": { rules: [], exceptions: [] }, "/api/v1/files/hidden": {files: []},
    "/api/v1/saved-searches": {searches: []}, "/api/v1/bookmarks": {bookmarks: []},
    "/api/v1/virtual-scopes": {scopes: []}, "/api/v1/providers/stats": {providers: []},
    "/api/v1/automation/switches": {switches: [{switch_key: "pause_all", enabled: false}]},
    "/api/v1/storage/retention": {rules: [{group_id: "7", group_name: "alt.photos", keep_days: 21, last_run_utc: 1797963200,
      last_removed_files: 3, last_kept_files: 1, last_error: null}], hold: "protect_rule"},
    "/api/v1/automation/schedule": workSchedule, "/api/v1/settings/playback": playbackSettings,
    "/api/v1/settings/thumbnails": thumbnailSettings,
    "/api/v1/settings/profile": {profile_name: "balanced", effective_limits: {
      max_connections_per_provider: 4, prefetch_window: 2, batch_size: 100, max_concurrent_downloads: 1,
    }},
    "/api/v1/backups": noBackups, "/api/v1/storage/compact": nothingToCompact, "/api/v1/decision-evidence": {events: []},
    "/api/v1/provider-usage": { connections: {}, providers: [{ endpoint_id: "5", name: "News", role: "primary", allowance_bytes: 1e9,
      reset_at_utc: null, reset_timezone: null, allow_optional: false, observed_bytes: 5, reserved_bytes: 0, period_started_at_utc: null,
      reported_remaining_bytes: null, reported_at_utc: null, exhausted: false, optional_work_allowed: true }] },
    "/api/v1/bandwidth": { policy: { bytes_per_sec: null, until_utc: null, then_bytes_per_sec: null }, effective_bytes_per_sec: null },
    "/api/v1/watches": { watches: [{ watch_id: 1, name: "New photos", enabled: true, new_items: 1, backlog: 0, dropped_items: 0,
      seed_state: "complete", evaluated_at_utc: 1, last_error: null }] },
    "/api/v1/review-items": { next_before: null, items: [{ item_id: 1, watch_id: 1, watch_name: "New photos", file_id: "1",
      display_filename: "sample.jpg", reason: "new_file", state: "new", known_bytes: 128, post_date_utc: 1 }] },
    "/api/v1/destination-presets": { tokens: ["group"], presets: [{ preset_id: 1, name: "By group", path_template: "{group}", collision: "rename", priority: 1 }] },
    "/api/v1/download-history": { enabled: true, since_utc: 1, entries: 2, max_entries: 100 },
    "/api/v1/jobs": { jobs: [] }, "/api/v1/downloads": { jobs: [], local_copies: [] },
  };
  vi.stubGlobal("fetch", async (url: string) => Response.json(responses[url.split("?")[0]] ?? {}));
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
  window.localStorage.clear();
  vi.restoreAllMocks();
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

const sections = ["Home", "Discover", "Saved views", "Groups", "Queue", "Downloads", "Rules", "Settings"];
const librarySections = ["Photos", "Videos", "Archives", "NZB"];
const pageTitles: Record<string, string> = { Rules: "Rules & review" };
const subtabs: Record<string, string[]> = {
  Downloads: ["Local copies", "NZB", "Cache", "Presets", "History"],
  Rules: ["Rules", "Hidden files", "Decision history"],
  Settings: ["Appearance", "Browsing", "Providers", "Automation", "Storage", "Shortcuts"],
};

function landmarks() {
  expect(host.querySelector("a.skip-link")?.getAttribute("href")).toBe("#main-results");
  const mains = [...host.querySelectorAll("main")];
  expect(mains.map(main => main.id)).toEqual(["main-results"]);
  expect(mains[0].closest("[hidden],[inert]")).toBeNull();
  expect(host.querySelector("main .page-header h1")).toBeTruthy();
  expect(host.querySelector("footer [role=status][aria-live=polite]")).toBeTruthy();
  const nav = host.querySelector('nav[aria-label="Workspace sections"]')!;
  expect([...nav.querySelectorAll("button[aria-keyshortcuts]")].map(b => b.getAttribute("aria-label"))).toEqual(sections);
  for (const library of librarySections) expect(nav.querySelector(`button[aria-label="${library}"]`)).toBeTruthy();
  return nav;
}

async function sectionPage(label: string) {
  const nav = landmarks();
  const item = nav.querySelector<HTMLButtonElement>(`button[aria-label="${label}"]`)!;
  await act(async () => item.click());
  expect([...nav.querySelectorAll('[aria-current="page"]')]).toEqual([item]);
  expect(host.querySelector("main .page-header h1")?.textContent).toBe(pageTitles[label] ?? label);
  return host.querySelector("main")!;
}

describe("PRD-011 / AID-037 workspace accessibility", () => {
  // Jobs has no shortcut of its own.
  it.each([...sections, "Jobs"])("names the controls in %s and its tabs", async section => {
    await mount();
    const main = await sectionPage(section);
    auditControls(host);
    if (subtabs[section]) {
      const tabs = [...main.querySelectorAll<HTMLButtonElement>('[role="tab"]')];
      expect(tabs.map(tab => tab.textContent)).toEqual(subtabs[section]);
      for (const tab of tabs) {
        await act(async () => tab.click());
        expect(tab.getAttribute("aria-selected")).toBe("true");
        expect(main.querySelector('[role="tabpanel"]')?.getAttribute("aria-labelledby")).toBe(tab.id);
        auditControls(host);
        expect(host.textContent).not.toContain("schmoozeNET");
      }
    }
    expect(host.textContent).not.toContain("schmoozeNET");
  });

  it("names the controls of the rule builder with a part of every kind", async () => {
    await mount();
    const main = await sectionPage("Rules");
    const press = (name: string) => act(async () => [...main.querySelectorAll("button")].find(b => b.textContent!.trim() === name)!.click());
    await press("New rule");
    auditControls(host);
    for (const block of main.querySelectorAll<HTMLButtonElement>(".rule-block")) await act(async () => block.click());
    expect(main.querySelectorAll(".rule-part, .rule-group")).toHaveLength(main.querySelectorAll(".rule-block").length);
    await press("Leave out a file");
    auditControls(host);
  });

  it("opens About from the navigation and names its controls", async () => {
    await mount();
    const main = await sectionPage("About");
    auditControls(main);
    expect(main.textContent).toContain("1.2.3");
  });

  it.each(librarySections)("names the controls in the %s library and labels its results region", async section => {
    await mount();
    const main = await sectionPage(section);
    auditControls(host);
    expect(main.querySelector('[role="tablist"]')).toBeNull();
    expect(main.querySelector(`[role="region"][aria-label="${section} results"]`)).toBeTruthy();
  });

  it("keeps the persistent shell and brand across all five skins", async () => {
    await mount();
    const main = await sectionPage("Settings");
    const selector = "nav, nav button, header, header button, header select, main, footer";
    const original = [...host.querySelectorAll(selector)];
    const headerNames = () => [...host.querySelectorAll("header button, header select")].map(el =>
      el.getAttribute("aria-label") ?? el.closest("label")?.firstChild?.textContent?.trim() ?? el.textContent?.trim());
    const names = headerNames();
    for (const skin of ["modern", "retro-90s", "minimalistic", "retro-futuristic", "futuristic"]) {
      const card = main.querySelector(`button [data-skin="${skin}"]`)!.closest("button")!;
      await act(async () => card.click());
      expect(document.documentElement.dataset.skin).toBe(skin);
      expect(card.getAttribute("aria-pressed")).toBe("true");
      expect(headerNames()).toEqual(names);
      const current = [...host.querySelectorAll(selector)];
      expect(current).toHaveLength(original.length);
      current.forEach((node, index) => expect(node).toBe(original[index]));
      landmarks();
      expect(host.querySelector('header.top-bar .brand[role="img"]')?.getAttribute("aria-label")).toBe("BinDiggity");
      expect([...host.querySelectorAll("nav img,header img")].map(img => img.getAttribute("src")))
        .toEqual(["/branding/logos/horizontal.webp", "/branding/logos/retro-horizontal.webp", "/branding/logos/wordmark.webp", "/branding/favicons/favicon-192.png", "/branding/mascot/rail-mascot.webp"]);
    }
  });

  it.each([
    ["ArrowRight", "Photos", "Videos"], ["ArrowRight", "Videos", "Archives"],
    ["ArrowRight", "Archives", "NZB"], ["ArrowRight", "NZB", "Unidentified"], ["ArrowLeft", "Unidentified", "NZB"],
    ["Home", "Archives", "Photos"], ["End", "Videos", "Unidentified"],
  ])("%s from %s focuses and selects %s", async (key, from, to) => {
    await mount();
    const list = host.querySelector('[role="tablist"]')!;
    const tabs = [...list.querySelectorAll<HTMLButtonElement>('[role="tab"]')];
    expect(tabs.map(tab => tab.textContent)).toEqual(["Photos", "Videos", "Archives", "NZB", "Unidentified"]);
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
      const preview = host.querySelector<HTMLButtonElement>("button.file-title[aria-label^='Preview ']")!;
      // jsdom lets React autofocus a child before showModal opens its dialog.
      const focus = HTMLElement.prototype.focus;
      vi.spyOn(HTMLElement.prototype, "focus").mockImplementation(function (this: HTMLElement, options) {
        if (!this.closest("dialog:not([open])")) focus.call(this, options);
      });
      act(() => preview.focus());
      await act(async () => preview.click());
      const dialog = host.querySelector('dialog[open][role="dialog"][aria-modal="true"]')!;
      const title = document.getElementById(dialog.getAttribute("aria-labelledby")!);
      expect(title?.textContent).toBe("sample.jpg");
      auditControls(dialog);
      await act(async () => dialog.querySelector<HTMLButtonElement>('button[aria-label="Close"]')!.click());
      expect(host.querySelector("dialog")).toBeNull();
      expect(document.activeElement).toBe(preview);
      await act(async () => preview.click());
      await act(async () => document.dispatchEvent(new KeyboardEvent("keydown", {key: "Escape"})));
      expect(host.querySelector("dialog")).toBeNull();
      expect(document.activeElement).toBe(preview);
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
    expect(main.querySelector("h1")?.textContent).toBe("BinDiggity");
    expect(main.textContent).not.toContain("schmoozeNET");
    auditControls(main);
    const field = main.querySelector("input")!;
    expect(field.labels?.[0].textContent).toBe(mode === "docker" ? "Admin password" : "Unlock code");
    expect(field.type).toBe("password");
    await act(async () => main.querySelector("form button")!.dispatchEvent(new MouseEvent("click", { bubbles: true })));
    expect(main.querySelector('[role="alert"]')?.textContent).toContain("Enter your");
  });

  it("names the provider and follow forms and their fields", async () => {
    await mount();
    const main = await sectionPage("Settings");
    await act(async () => [...main.querySelectorAll("button")].find(el => el.textContent === "Providers")!.click());
    // The form opens on request once a provider exists.
    expect(main.querySelector("form.provider-form")).toBeNull();
    await act(async () => [...main.querySelectorAll("button")].find(el => el.textContent === "Add provider")!.click());
    const form = main.querySelector("form.provider-form")!;
    expect(document.getElementById(form.getAttribute("aria-labelledby")!)?.textContent).toBe("Add provider");
    auditControls(form);
    await sectionPage("Groups");
    await act(async () => [...main.querySelectorAll<HTMLButtonElement>('[role="tab"]')].find(el => el.textContent === "Find groups")!.click());
    auditControls(main.querySelector('form[aria-label="Add and follow a group"]')!);
  });
});
