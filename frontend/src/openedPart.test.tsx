import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { App } from "./App";
import { ApiClient } from "./api";
import { buildDefaultQueryAst, type FileRowDto, type GroupedListOptions, type GroupHeadingDto, type MemberExpr, type QueryAst } from "./contracts";
import { clearBrowseFilters, type BrowseQuery } from "./components/BrowseQueryControls";
import { headingPart, openedPath, openedQuery, partsAround } from "./components/openedPart";

vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
// jsdom hides a pop-up that is not open, and cannot open one.
HTMLElement.prototype.showPopover ??= function (this: HTMLElement) { this.removeAttribute("popover"); };
const meta = { semantic_version: 1, catalog_revision: 1, policy_generation: 1 };
const isSender = (value: string): MemberExpr => ({ node: "leaf", value: { op: "eq", field: "sender", value } });
const atLeast = (value: number): MemberExpr => ({ node: "leaf", value: { op: "gte_i64", field: "size_bytes", value } });
const heading = (key: GroupHeadingDto["key"], path: string[], at: number, extra: Partial<GroupHeadingDto> = {}): GroupHeadingDto => ({ key, path, at, value: path.at(-1)!, label: path.at(-1)!,
  set_id: null, single: false, file_count: 2, latest_post_date_utc: null, total_known_bytes: 0, unknown_size_count: 0, closed: false, continued: false,
  predicate: key === "sender" ? isSender(path.at(-1)!) : null, ...extra });
const browse = (extra: Partial<QueryAst> = {}): BrowseQuery => ({ ast: { ...buildDefaultQueryAst("photos"), ...extra }, phrase: "", branch: null });
const from = (query: BrowseQuery) => ({ query, view: "details" as const, section: "discover" as const });

it("keeps the filters of the list, and never widens one that the part shares", () => {
  const query = browse({ member_selector: atLeast(5) });
  const opened = openedQuery(query, { title: "1 to 10", steps: [{ key: "size_bucket", value: "1", set_id: null, label: "1 to 10", predicate: atLeast(1) }] }, from(query));
  expect(opened.ast.member_selector).toEqual({ node: "and", value: [atLeast(5), atLeast(1)] });
  // Clearing the filters leaves the part itself.
  expect(clearBrowseFilters(opened).ast.member_selector).toEqual(atLeast(1));
  expect(clearBrowseFilters(opened).opened?.title).toBe("1 to 10");
});

it("limits the list to a group that no filter can name, and stacks pages", () => {
  const headings = [heading("sender", ["anna"], 0), heading("subject_pattern", ["anna", "walk"], 0), heading("subject_pattern", ["anna", "hut"], 2), heading("sender", ["bert"], 4), heading("subject_pattern", ["bert", "sea"], 4)];
  const { part, siblings } = headingPart(headings[2], headings)!;
  expect(siblings.map(other => other.title)).toEqual(["walk", "hut"]);
  expect(partsAround(3, headings).map(other => other.title)).toEqual(["hut", "anna"]);
  expect(headingPart({ ...headings[0], single: true }, headings)).toBeNull();
  const query = browse(), first = openedQuery(query, part, from(query));
  expect(first.ast.member_selector).toEqual(isSender("anna"));
  expect(first.within).toEqual([{ key: "subject_pattern", value: "hut", set_id: null, label: "hut" }]);
  expect(first.opened?.around).toEqual(["anna"]);
  const second = openedQuery(first, { title: "big", expr: atLeast(9) }, from(first));
  expect(openedPath(second).map(page => page.title)).toEqual(["hut", "big"]);
  expect(clearBrowseFilters(second)).toMatchObject({ within: first.within, ast: { member_selector: { node: "and", value: [isSender("anna"), atLeast(9)] } } });
});

it("opens the type of file that a branch stands for, and a set as its own scope", () => {
  const query = browse({ projection: "sets", set_gate: { node: "set_tag_eq", value: "x" } });
  const videos = openedQuery(query, { title: "Videos", mixed: true, steps: [{ key: "content_type", value: "videos", set_id: null, label: "Videos", predicate: null }] }, { ...from(query), view: "threaded" });
  expect(videos).toMatchObject({ within: [], ast: { content_type: "videos", member_selector: null, set_gate: null, projection: "files" }, opened: { mixed: false } });
  expect(clearBrowseFilters(openedQuery(query, { title: "Trip", set: "7" }, from(query))).ast.scope).toEqual({ scope: "set", value: "7" });
});

let root: Root | null = null, host: HTMLElement;
afterEach(() => { act(() => root?.unmount()); root = null; host?.remove(); localStorage.clear(); vi.restoreAllMocks(); });
const pause = (ms = 0) => act(async () => { await new Promise(done => setTimeout(done, ms)); });

it("shows a group on its own page, goes on to the next one, and comes back to the list as it was", async () => {
  const file = (id: string, normalized_sender: string): FileRowDto => ({ file_id: id, content_type: "photos", display_filename: id + ".jpg", extension: "jpg", normalized_sender,
    normalized_subject: id, post_date_utc: 1_700_000_000, known_bytes: 10, completeness: "structurally_complete", availability: "available" });
  const files = [file("1", "anna"), file("2", "anna"), file("3", "bert")];
  const client = new ApiClient();
  vi.spyOn(client, "getAuthStatus").mockResolvedValue({ mode: "loopback", authenticated: true, csrf_token: "t" } as never);
  vi.stubGlobal("fetch", async () => Response.json({}));
  const grouped = vi.spyOn(client, "queryGrouped").mockImplementation(async (_payload: unknown, _options: GroupedListOptions) => ({ meta, items: files, hierarchy: [], next_cursor: null, total_distinct: 3, total_groups: 2,
    headings: [heading("sender", ["anna"], 0), heading("sender", ["bert"], 2, { file_count: 1 })] }) as never);
  const plain = vi.spyOn(client, "queryCatalog").mockImplementation(async ({ ast }) => {
    const wanted = JSON.stringify(ast.member_selector), items = files.filter(one => !ast.member_selector || wanted.includes(one.normalized_sender!));
    return { meta, items, hierarchy: [], next_cursor: null, total_distinct: items.length } as never;
  });
  vi.spyOn(client, "queryFacets").mockImplementation(async ({ member_selector }) => ({ meta, pending: false, facets: [{ dimension: "content_type",
    buckets: [{ value: "photos", file_count: member_selector ? 2 : 3 }] }] }) as never);
  host = document.body.appendChild(document.createElement("div")); root = createRoot(host);
  await act(async () => root!.render(<App client={client} />));
  await pause();
  const button = (name: string) => [...document.querySelectorAll<HTMLElement>("button")].find(one => one.getAttribute("aria-label") === name)!;
  const title = () => document.querySelector("h1")!.textContent;
  const rows = () => [...document.querySelectorAll<HTMLElement>("[data-result]")].map(row => row.dataset.result);
  const view = () => document.querySelector(".view-toggles [aria-pressed='true']")!.getAttribute("aria-label");
  const open = async (label: string, entry: string) => {
    await act(async () => button("More actions for group " + label).click());
    await act(async () => [...document.querySelectorAll<HTMLElement>("[role='menuitem']")].find(one => one.dataset.label === entry)!.click());
    await pause();
  };
  await act(async () => button("Details view").click());
  const select = document.querySelector<HTMLSelectElement>("select[aria-label='Group by']")!;
  await act(async () => { select.value = "sender"; select.dispatchEvent(new Event("change", { bubbles: true })); });
  await pause();
  expect(grouped).toHaveBeenCalled();
  await act(async () => document.querySelector<HTMLElement>("[data-result='2'] input[type='checkbox']")!.click());

  const railCounts = () => [...document.querySelectorAll(".rail-count")].map(count => count.textContent);
  const countsBefore = railCounts();
  expect(countsBefore).toContain("3");
  await open("anna", "Open in gallery view");
  expect([title(), view(), rows()]).toEqual(["anna", "Gallery view", ["1", "2"]]);
  expect(plain.mock.calls.at(-1)![0].ast.member_selector).toEqual(isSender("anna"));
  // The title names the sender, so the cards and the filters do not.
  expect(document.querySelector(".card-origin")).toBeNull();
  expect(document.querySelector("[aria-label^='Sender']")).toBeNull();
  // The left bar reflects the filtered counts for the opened part.
  expect(railCounts()).toEqual(["2", "0", "0", "0"]);
  expect(document.querySelector(".filter-chips")).toBeNull();
  expect(document.querySelector(".bulk-bar")).toBeNull();
  expect(document.activeElement).toBe(document.querySelector("h1"));
  await act(async () => button("Next group: bert").click());
  await pause();
  expect([title(), view(), rows()]).toEqual(["bert", "Gallery view", ["3"]]);
  expect((button("Next group") as HTMLButtonElement).disabled).toBe(true);

  await act(async () => { document.activeElement!.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })); });
  await pause(60);
  expect([title(), view(), rows()]).toEqual(["Discover", "Details view", ["1", "2", "3"]]);
  expect(document.querySelector(".bulk-count")?.textContent).toBe("1 selected");
  expect(document.activeElement?.getAttribute("aria-label")).toBe("Close group bert");

  // The browser's own Back button does the same.
  await open("anna", "Open in grid view");
  expect([title(), view()]).toEqual(["anna", "Grid view"]);
  await act(async () => { window.history.back(); await new Promise(done => setTimeout(done, 60)); });
  expect([title(), view()]).toEqual(["Discover", "Details view"]);
});
