import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ApiClient } from "../api";
import { buildDefaultQueryAst, type MemberExpr, type VirtualScopeDto } from "../contracts";
import type { BrowseQuery } from "./BrowseQueryControls";
import { SavedViewsPanel } from "./SavedViewsPanel";

const client = new ApiClient();
const sender: MemberExpr = { node: "leaf", value: { op: "eq", field: "sender", value: "ann" } };
const type: MemberExpr = { node: "leaf", value: { op: "eq", field: "extension", value: "jpg" } };
const query: BrowseQuery = { ast: { ...buildDefaultQueryAst("photos"), member_selector: sender }, phrase: " alps ", branch: type };
const scope: VirtualScopeDto = { scope_id: 4, name: "Alps", query_ast_json: JSON.stringify(query.ast), search_phrase: "alps",
  last_reviewed_revision: 1, new_since_reviewed_count: 10_001, counted_revision: 12, created_at_utc: 1, updated_at_utc: 1 };
const onLoad = vi.fn();
let host: HTMLDivElement;
let root: Root;
beforeEach(async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.spyOn(client, "listSavedSearches").mockResolvedValue({ searches: [] });
  vi.spyOn(client, "listBookmarks").mockResolvedValue({ bookmarks: [] });
  vi.spyOn(client, "listVirtualScopes").mockResolvedValue({ scopes: [scope, { ...scope, scope_id: 5, name: "Slow", new_since_reviewed_count: null }] });
  vi.spyOn(client, "listWatches").mockResolvedValue({ watches: [] });
  vi.spyOn(client, "listReviewItems").mockResolvedValue({ items: [], next_cursor: null } as never);
  host = document.body.appendChild(document.createElement("div")); root = createRoot(host);
});
afterEach(() => { act(() => root.unmount()); host.remove(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });
const show = (shown: BrowseQuery) => act(async () => root.render(<SavedViewsPanel client={client} query={shown} presentation="grid" onLoad={onLoad} onJump={() => {}} />));
const button = (name: string) => [...host.querySelectorAll("button")].find(b => b.textContent === name || b.getAttribute("aria-label") === name)!;
async function saveAs(kind: string) {
  const set = (field: HTMLInputElement | HTMLSelectElement, value: string) => {
    Object.getOwnPropertyDescriptor(Object.getPrototypeOf(field), "value")!.set!.call(field, value);
    field.dispatchEvent(new Event(field instanceof HTMLSelectElement ? "change" : "input", { bubbles: true }));
  };
  await act(async () => set(host.querySelector("input")!, "Mine"));
  await act(async () => set(host.querySelector("select")!, kind));
  await act(async () => button("Save").click());
}

it("keeps the search words and the chosen category of a search", async () => {
  const search = vi.spyOn(client, "createSavedSearch").mockResolvedValue({ search: {} as never });
  const collection = vi.spyOn(client, "createVirtualScope").mockResolvedValue({ scope });
  await show(query);
  await saveAs("search");
  const whole = { ...query.ast, member_selector: { node: "and", value: [sender, type] } };
  expect(search).toHaveBeenCalledWith("Mine", whole, "grid", null, " alps ");
  await saveAs("collection");
  expect(collection).toHaveBeenCalledWith("Mine", whole, " alps ");
});

it("opens a collection with its words, and marks only what was counted", async () => {
  const review = vi.spyOn(client, "markVirtualScopeReviewed").mockResolvedValue({ scope });
  await show(query);
  expect(host.textContent).toContain("More than 10,000 new since you last looked");
  expect(host.textContent).toContain("New files could not be counted");
  await act(async () => button("Open collection Alps").click());
  expect(onLoad.mock.lastCall?.[3]).toBe("alps");
  await act(async () => button("Mark Alps reviewed").click());
  expect(review).toHaveBeenCalledWith(4, 12);
});

it("refuses a collection of a group that no filter names", async () => {
  await show({ ...query, within: [{ key: "release_set", value: "Alps", set_id: "3", label: "Alps" }] as BrowseQuery["within"] });
  await act(async () => { const kind = host.querySelector("select")!; Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value")!.set!.call(kind, "collection"); kind.dispatchEvent(new Event("change", { bubbles: true })); });
  expect(host.textContent).toContain("A collection cannot look for it.");
  expect(button("Save").disabled).toBe(true);
});
