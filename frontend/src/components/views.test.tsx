import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ApiClient } from "../api";
import { App } from "../App";
import { PillSelect } from "./PillSelect";
import { DEFAULT_VIEWS, readViews } from "./views";

let host: HTMLDivElement, root: Root;
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true); localStorage.clear();
  host = document.body.appendChild(document.createElement("div")); root = createRoot(host);
});
afterEach(() => { act(() => root.unmount()); host.remove(); vi.unstubAllGlobals(); localStorage.clear(); });
const labelled = <T extends HTMLElement>(name: string) => host.querySelector<T>(`[aria-label="${name}"]`)!;

it("starts with archives in the list view, and keeps the view used before for the rest", () => {
  expect(readViews(null)).toEqual(DEFAULT_VIEWS);
  expect(DEFAULT_VIEWS.archives).toBe("details");
  localStorage.setItem("bindiggity.presentation", "gallery");
  expect(readViews(null)).toEqual({ photos: "gallery", videos: "gallery", archives: "details", nzb: "details", unidentified: "gallery" });
  expect(readViews({ photos: "threaded", videos: "sideways" })).toEqual({ ...DEFAULT_VIEWS, photos: "threaded" });
});

it("remembers the view of each file type, from the menu bar and from Settings", async () => {
  const saved: Record<string, unknown>[] = [];
  const meta = { semantic_version: 1, catalog_revision: 1, policy_generation: 1 };
  const responses: Record<string, unknown> = {
    "/api/v1/auth/status": { mode: "loopback", authenticated: true, csrf_token: "t" }, "/api/v1/query": { meta, total_distinct: 0, next_cursor: null, hierarchy: [], items: [] },
    "/api/v1/groups": { groups: [] }, "/api/v1/providers": { providers: [] }, "/api/v1/jobs": { jobs: [] }, "/api/v1/downloads": { jobs: [], local_copies: [] },
    "/api/v1/automation/switches": { switches: [] }, "/api/v1/files/hidden": { files: [] }, "/api/v1/watches": { watches: [] }, "/api/v1/settings/ui-preferences": { default_views: { videos: "gallery" } },
  };
  vi.stubGlobal("fetch", async (url: string, init?: RequestInit) => {
    if (init?.body && url.endsWith("ui-preferences")) saved.push(JSON.parse(String(init.body)));
    return Response.json(responses[url.split("?")[0]] ?? {});
  });
  await act(async () => root.render(<App client={new ApiClient()} />));
  await act(async () => { await new Promise(done => setTimeout(done, 0)); });
  const view = () => host.querySelector('.view-toggles [aria-pressed="true"]')?.getAttribute("aria-label");
  const tab = (type: string) => act(async () => host.querySelector<HTMLButtonElement>("#tab-" + type)!.click());
  expect(view()).toBe("Grid view");
  await tab("videos"); expect(view()).toBe("Gallery view");
  await tab("archives"); expect(view()).toBe("Details view");
  await act(async () => labelled("Threaded view").click());
  await tab("photos"); expect(view()).toBe("Grid view");
  await tab("archives"); expect(view()).toBe("Threaded view");
  expect(saved.at(-1)).toEqual({ default_views: { photos: "grid", videos: "gallery", archives: "threaded", nzb: "details", unidentified: "grid" } });

  await act(async () => [...host.querySelectorAll<HTMLButtonElement>("nav button")].find(b => b.getAttribute("aria-label") === "Settings")!.click());
  await act(async () => [...host.querySelectorAll<HTMLButtonElement>("[role=tab]")].find(b => b.textContent === "Browsing")!.click());
  await act(async () => [...host.querySelectorAll("button")].find(b => b.textContent === "Reset views")!.click());
  expect(saved.at(-1)).toEqual({ default_views: DEFAULT_VIEWS });
});

it("draws the label and the choice of a drop-down, and leaves the real one to take every click", async () => {
  const change = vi.fn();
  const pill = (value: string, choices: string[]) => <PillSelect label="Job filter" text="Show" value={value} onChange={change}>{choices.map(name => <option key={name} value={name[0]}>{name}</option>)}</PillSelect>;
  await act(async () => root.render(pill("b", ["all jobs", "big ones"])));
  const select = labelled<HTMLSelectElement>("Job filter");
  expect([...host.querySelectorAll('[aria-hidden="true"]')].map(el => el.textContent).filter(Boolean)).toEqual(["Show", "big ones"]);
  // A label around it would take the clicks beside the text, and older browsers then only focus the drop-down.
  expect(select.closest("label")).toBeNull();
  await act(async () => root.render(pill("b", ["all jobs", "best ones"])));
  expect(host.querySelector(".pill-value")!.textContent).toBe("best ones");
  await act(async () => { select.value = "a"; select.dispatchEvent(new Event("change", { bubbles: true })); });
  expect(change).toHaveBeenCalledWith("a");
});
