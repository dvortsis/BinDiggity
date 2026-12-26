import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ApiClient, ApiError } from "../api";
import { buildDefaultQueryAst, DEFAULT_THREAD_LEVELS, type FileRowDto, type QueryResponse, type ThreadNodesResponse } from "../contracts";
import { BrowseView, useBrowsePage, type BrowsePage } from "./BrowseView";
import type { BrowseQuery } from "./BrowseQueryControls";
import { mergeLive } from "./browseCatalog";
import { UNLIMITED } from "./pageSize";
import { ThreadedBrowseView } from "./ThreadedBrowseView";

const meta = { semantic_version: 1, catalog_revision: 17, policy_generation: 4 };
const file = (id: number): FileRowDto => ({ file_id: String(id), display_filename: `file ${id}.zip`, content_type: "archives", extension: "zip",
  normalized_sender: "alice", normalized_subject: null, post_date_utc: 100, known_bytes: 1200,
  completeness: "structurally_complete", availability: "available" });
const list = (ids: number[], next_cursor: string | null = null, extra: Partial<QueryResponse> = {}): QueryResponse =>
  ({ meta, total_distinct: ids.length, next_cursor, items: ids.map(file), hierarchy: [], ...extra });
const ids = (result: QueryResponse) => result.items.map(row => "file_id" in row ? Number(row.file_id) : 0);

describe("merging what is new", () => {
  const merge = (shown: QueryResponse, fresh: QueryResponse, place: Parameters<typeof mergeLive>[2], size: number | null) => {
    const { result, waiting } = mergeLive(shown, fresh, place, size);
    return [ids(result), result.next_cursor, waiting];
  };
  const at = (id: number) => ({ row: "file:" + id });

  it("shows everything to a reader at the top", () => {
    expect(merge(list([5, 4, 3], "c3"), list([7, 6, 5], "c5"), "top", 3)).toEqual([[7, 6, 5], "c5", 0]);
    expect(merge(list([5, 4, 3], "c3"), list([7, 6, 5], "c5"), "top", null)).toEqual([[7, 6, 5, 4, 3], "c3", 0]);
  });
  it("holds back what belongs above the reader and shows what belongs below", () => {
    // 45 lands between 5 and 4. Files 3 and 2 were pushed out of the part that is read again.
    expect(merge(list([6, 5, 4, 3, 2], "c2"), list([7, 6, 5, 45, 4], "c4"), at(5), 5)).toEqual([[6, 5, 45, 4, 3, 2], "c2", 1]);
    expect(merge(list([6, 5], "c5"), list([7, 6], "c6"), { row: null }, 2)).toEqual([[6, 5], "c5", 1]);
  });
  it("drops files that are gone, also at the end of a complete list", () => {
    expect(merge(list([5, 4, 3, 2]), list([5, 3]), at(3), null)).toEqual([[5, 3], null, 0]);
    expect(merge(list([5, 4]), list([]), at(4), null)).toEqual([[], null, 0]);
  });
  it("leaves no hole when more is new than was read", () => {
    expect(merge(list([5, 4], "c4"), list([99, 98], "c98"), at(4), null)).toEqual([[5, 4], "c4", Infinity]);
    expect(merge(list([5, 4], "c4"), list([99, 98], "c98"), "top", null)).toEqual([[99, 98], "c98", 0]);
  });
  it("keeps the last counts while the server counts again", () => {
    const shown = list([5], null, { total_distinct: 900, hierarchy: [{ key: "sender", buckets: [{ value: "alice", count: 9 }] }] });
    expect(mergeLive(shown, list([6, 5], null, { total_distinct: 5000, pending: true }), "top", null).result)
      .toMatchObject({ total_distinct: 900, total_is_exact: false, hierarchy: shown.hierarchy });
  });
});

let host: HTMLElement;
let root: Root;
let client: ApiClient;
let page: BrowsePage;
let top: Map<string, number>;
beforeEach(() => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  top = new Map();
  // jsdom has no layout. Rows in `top` end there, and all others below the top of the list.
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
    return { top: 0, bottom: top.get((this as HTMLElement).dataset?.rowKey ?? "") ?? 50 } as DOMRect;
  });
  client = new ApiClient();
  vi.spyOn(client, "getFileStatuses").mockResolvedValue({ files: [] });
  host = document.body.appendChild(document.createElement("main")); root = createRoot(host);
  host.scrollTo = vi.fn(() => top.clear()) as unknown as typeof host.scrollTo;
});
afterEach(() => { act(() => root.unmount()); host.remove(); vi.useRealTimers(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });
const wait = (ms = 0) => act(() => vi.advanceTimersByTimeAsync(ms));
// The query holds the time that it was made, so it is made once.
const ast = buildDefaultQueryAst("archives");
const query = (page_size: number): BrowseQuery => ({ ast: { ...ast, page_size }, phrase: "", branch: null });
function Browse({ size, live = true }: { size: number; live?: boolean }) {
  page = useBrowsePage(client, query(size), vi.fn(), true, live);
  const nothing = vi.fn();
  return <BrowseView client={client} query={query(size)} page={page} onQueryChange={nothing} presentation="details" onPresentationChange={nothing}
    groups={[]} providerCount={1} showFileTypeIcons inspectorOpen={false} onToggleInspector={nothing}
    onSaveSearch={nothing} onActiveItem={nothing} onInspect={nothing} onInspectSet={nothing} onPreview={nothing} onRefresh={page.retry}
    onStatus={nothing} onFollowGroup={nothing} onProviders={nothing} onImportNzb={nothing} onExportNzb={nothing} />;
}
const shown = () => Array.from(host.querySelectorAll<HTMLElement>("[data-result]")).map(el => el.dataset.rowKey!.replace("file:", ""));
const newRows = () => host.querySelector<HTMLButtonElement>(".new-rows button");
const later = { ...meta, catalog_revision: 18 };

it("adds files as they arrive and keeps the selection and the focus", async () => {
  const read = vi.spyOn(client, "queryCatalog").mockResolvedValueOnce(list([5, 4]));
  await act(async () => root.render(<Browse size={UNLIMITED} />));
  await act(async () => host.querySelector<HTMLInputElement>('[aria-label="Select file file 4.zip"]')!.click());
  const row = host.querySelector<HTMLElement>('[data-row-key="file:4"]')!;
  act(() => row.focus());
  read.mockResolvedValue(list([6, 5, 4], null, { meta: later }));
  act(() => page.refresh!());
  await wait();
  expect(shown()).toEqual(["6", "5", "4"]);
  expect(host.querySelector<HTMLInputElement>('[aria-label="Select file file 4.zip"]')!.checked).toBe(true);
  expect(document.activeElement).toBe(row);
  expect(newRows()).toBeNull();
});

it("lets files wait above a reader who scrolled, until the button is used", async () => {
  const read = vi.spyOn(client, "queryCatalog").mockResolvedValueOnce(list([5, 4, 3]));
  await act(async () => root.render(<Browse size={UNLIMITED} />));
  top.set("file:5", -10);
  read.mockResolvedValue(list([7, 6, 5, 4, 3], null, { meta: later }));
  act(() => page.refresh!());
  await wait();
  expect(shown()).toEqual(["5", "4", "3"]);
  expect(newRows()!.textContent).toBe("2 new files");
  await act(async () => newRows()!.click());
  await wait();
  expect(host.scrollTo).toHaveBeenCalledWith({ top: 0 });
  expect(shown()).toEqual(["7", "6", "5", "4", "3"]);
  expect(newRows()).toBeNull();
});

it("shows waiting files when the reader scrolls back to the top", async () => {
  const read = vi.spyOn(client, "queryCatalog").mockResolvedValueOnce(list([5, 4]));
  await act(async () => root.render(<Browse size={UNLIMITED} />));
  top.set("file:5", -10);
  read.mockResolvedValue(list([6, 5, 4]));
  act(() => page.refresh!());
  await wait();
  top.clear();
  vi.stubGlobal("requestAnimationFrame", (run: () => void) => { run(); return 0; });
  await act(async () => { document.dispatchEvent(new Event("scroll")); });
  await wait();
  expect(shown()).toEqual(["6", "5", "4"]);
});

it("reads at most once every two seconds, and not while the list is out of sight", async () => {
  const read = vi.spyOn(client, "queryCatalog").mockResolvedValue(list([5]));
  await act(async () => root.render(<Browse size={UNLIMITED} />));
  for (let i = 0; i < 5; i++) { act(() => page.refresh!()); await wait(100); }
  expect(read).toHaveBeenCalledTimes(2);
  await wait(2000);
  expect(read).toHaveBeenCalledTimes(3);
  await act(async () => root.render(<Browse size={UNLIMITED} live={false} />));
  act(() => page.refresh!());
  await wait(10_000);
  expect(read).toHaveBeenCalledTimes(3);
  await act(async () => root.render(<Browse size={UNLIMITED} />));
  await wait();
  expect(read).toHaveBeenCalledTimes(4);
});

it("reads again until the server has counted the last change", async () => {
  const read = vi.spyOn(client, "queryCatalog").mockResolvedValueOnce(list([5]))
    .mockResolvedValueOnce(list([5], null, { total_is_exact: false })).mockRejectedValueOnce(new Error("offline")).mockResolvedValue(list([6, 5]));
  await act(async () => root.render(<Browse size={UNLIMITED} />));
  act(() => page.refresh!());
  await wait();
  expect(read).toHaveBeenCalledTimes(2);
  await wait(3000);
  await wait(6000);
  expect(shown()).toEqual(["6", "5"]);
  await wait(60_000);
  expect(read).toHaveBeenCalledTimes(4);
});

it("reads a list again that the server gave as it was before", async () => {
  const read = vi.spyOn(client, "queryCatalog").mockResolvedValueOnce(list([5], null, { total_is_exact: false }))
    .mockResolvedValueOnce(list([5], null, { total_is_exact: false })).mockResolvedValue(list([6, 5]));
  await act(async () => root.render(<Browse size={UNLIMITED} />));
  expect(shown()).toEqual(["5"]);
  await wait();
  await wait(3000);
  expect(shown()).toEqual(["6", "5"]);
  await wait(60_000);
  expect(read).toHaveBeenCalledTimes(3);
});

it("starts the list anew when hide or block rules changed", async () => {
  const read = vi.spyOn(client, "queryCatalog").mockResolvedValueOnce(list([5, 4]));
  await act(async () => root.render(<Browse size={UNLIMITED} />));
  await act(async () => host.querySelector<HTMLInputElement>('[aria-label="Select file file 4.zip"]')!.click());
  read.mockResolvedValue(list([5], null, { meta: { ...meta, policy_generation: 5 } }));
  act(() => page.refresh!());
  await wait();
  expect(shown()).toEqual(["5"]);
  expect(host.querySelector('[aria-label="Bulk selection"]')).toBeNull();
});

it("offers a reload when a later page cannot be read after a change", async () => {
  const read = vi.spyOn(client, "queryCatalog").mockResolvedValueOnce(list([5], "a")).mockResolvedValueOnce(list([4]));
  await act(async () => root.render(<Browse size={25} />));
  await act(async () => page.next!());
  read.mockRejectedValue(new ApiError(409, "stale"));
  act(() => page.refresh!());
  await wait();
  expect(shown()).toEqual(["4"]);
  expect(newRows()!.textContent).toBe("Show new files");
});

it("updates an open tree in place", async () => {
  const branch = (value: string, file_count: number) => ({ value, label: value, file_count, total_known_bytes: 0, unknown_size_count: 0,
    predicate: null, key: "group_name" as const, set_id: null, latest_post_date_utc: null });
  const nodes = (extra: Partial<ThreadNodesResponse>): ThreadNodesResponse =>
    ({ kind: "branches", meta, files: [], branches: [], total_distinct: 1, next_cursor: null, ...extra });
  const leaves = (...ids: number[]) => nodes({ kind: "files", files: ids.map(id => ({ ...file(id), set_id: null, set_title: null, group_names: [] })) });
  const read = vi.spyOn(client, "queryThreadNodes").mockResolvedValueOnce(nodes({ branches: [branch("alt.samples", 1)] })).mockResolvedValueOnce(leaves(5));
  const tree = (tick: number) => <ThreadedBrowseView client={client} query={query(25)} selected={new Set()} known={new Map()} onSelectBranch={vi.fn()} onToggle={vi.fn()} onPreview={vi.fn()} onInspect={vi.fn()}
    onInspectSet={vi.fn()} onRefresh={vi.fn()} onThreadLevelsChange={vi.fn()} threadLevels={DEFAULT_THREAD_LEVELS.slice(0, 1)} catalogTick={tick} />;
  await act(async () => root.render(tree(1)));
  await act(async () => host.querySelector<HTMLButtonElement>('[aria-label="Expand alt.samples"]')!.click());
  read.mockResolvedValueOnce(nodes({ branches: [branch("alt.new", 1), branch("alt.samples", 2)] })).mockResolvedValueOnce(leaves(6, 5));
  await act(async () => root.render(tree(2)));
  await wait();
  expect(Array.from(host.querySelectorAll('[role="treeitem"]')).map(el => el.getAttribute("aria-label")))
    .toEqual(["alt.new", "alt.samples", "file 6.zip", "file 5.zip"]);
});
