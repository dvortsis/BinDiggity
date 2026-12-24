import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ApiClient, ApiError } from "../api";
import { buildDefaultQueryAst, type FileRowDto, type FileStatusDto, type QueryResponse } from "../contracts";
import { BrowseView, useBrowsePage } from "./BrowseView";
import type { BrowseQuery } from "./BrowseQueryControls";
import { useFileStatuses } from "./FileEvidence";
import { LongList, splitBlocks } from "./LongList";
import { loadPageSize, savedViewPageSize, UNLIMITED, usePageSizePreference } from "./pageSize";

const meta = { semantic_version: 1, catalog_revision: 17, policy_generation: 4 };
const files = (from: number, to: number): FileRowDto[] => Array.from({ length: to - from }, (_, i) => ({
  file_id: String(from + i), display_filename: `file ${from + i}.zip`, content_type: "archives", extension: "zip",
  normalized_sender: "alice", normalized_subject: null, post_date_utc: 100, known_bytes: 1200,
  completeness: "structurally_complete", availability: "available" }));
let host: HTMLDivElement;
let root: Root;
/** jsdom has no layout. The list starts this far above the top of the window. */
let scrolled = 0;
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  scrolled = 0;
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(() => ({ top: -scrolled }) as DOMRect);
  host = document.body.appendChild(document.createElement("div")); root = createRoot(host);
});
afterEach(() => { act(() => root.unmount()); host.remove(); localStorage.clear(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });

it("begins every block on a new row", () => {
  // The heading at 50 ends a row early.
  const blocks = splitBlocks(100, 3, index => index === 0 || index === 50);
  expect(blocks).toEqual([
    { start: 0, end: 42, rows: 14, headings: 1 },
    { start: 42, end: 83, rows: 14, headings: 1 },
    { start: 83, end: 100, rows: 6, headings: 0 },
  ]);
  expect(splitBlocks(0, 3, () => false)).toEqual([]);
});

const drawn = () => Array.from(host.querySelectorAll("[data-n]"), el => Number(el.getAttribute("data-n")));
async function scrollTo(y: number) {
  scrolled = y;
  await act(async () => { document.dispatchEvent(new Event("scroll")); await new Promise(done => requestAnimationFrame(done)); });
}
it("draws the rows near the screen and the one with the focus", async () => {
  const items = Array.from({ length: 5000 }, (_, i) => i), headings = new Map();
  await act(async () => root.render(<table><LongList kind="numbers" tableColumns={2} items={items} headings={headings} itemKey={String} pinned={0}
    render={n => <tr key={n} data-n={n}><td>{n}</td><td /></tr>} /></table>));
  expect(drawn().length).toBeLessThan(200);
  expect(drawn()[0]).toBe(0);
  await scrollTo(53 * 3000);
  expect(drawn()).toContain(3000);
  expect(drawn()).toContain(0);
  expect(drawn()).not.toContain(1000);
  expect(drawn().length).toBeLessThan(300);
  expect(host.querySelectorAll(".list-space")).toHaveLength(2);
  await scrollTo(53 * 6000);
  expect(drawn()).toContain(4999);
});

let client: ApiClient;
const response = (items: FileRowDto[], next_cursor: string | null): QueryResponse =>
  ({ meta, total_distinct: 1000, next_cursor, items, hierarchy: [] });
function Browse({ query }: { query: BrowseQuery }) {
  const page = useBrowsePage(client, query, vi.fn());
  const nothing = vi.fn();
  return <BrowseView client={client} query={query} page={page} onQueryChange={nothing} presentation="details" onPresentationChange={nothing}
    groups={[]} providerCount={1} showFileTypeIcons inspectorOpen={false} onToggleInspector={nothing}
    onSaveSearch={nothing} onActiveItem={nothing} onInspect={nothing} onInspectSet={nothing} onPreview={nothing} onRefresh={page.retry}
    onStatus={nothing} onFollowGroup={nothing} onProviders={nothing} onImportNzb={nothing} />;
}
const unlimited: BrowseQuery = { ast: { ...buildDefaultQueryAst("archives"), page_size: UNLIMITED }, phrase: "", branch: null };
const button = (name: string) => Array.from(host.querySelectorAll("button")).find(b => b.textContent === name);

it("goes on loading an unlimited list until it ends, and shows no page buttons", async () => {
  client = new ApiClient();
  vi.spyOn(client, "getFileStatuses").mockResolvedValue({ files: [] });
  const read = vi.spyOn(client, "queryCatalog").mockResolvedValueOnce(response(files(1, 401), "a"))
    // A crawl moved file 400 meanwhile, so it comes again.
    .mockResolvedValueOnce(response(files(400, 800), "b")).mockResolvedValueOnce(response(files(800, 1001), null));
  await act(async () => root.render(<Browse query={unlimited} />));
  await vi.waitFor(() => expect(read.mock.calls.map(([r]) => r.cursor)).toEqual([null, "a", "b"]));
  await act(async () => {});
  expect(host.querySelector(".result-count")!.textContent).toBe("1–1,000 of 1,000 files");
  expect(host.querySelector(".pagination")).toBeNull();
  expect(button("Next page")).toBeUndefined();
  expect(host.querySelectorAll("[data-result]").length).toBeLessThan(200);
});

it("keeps an unlimited list when more of it cannot be read, and reads it again on request", async () => {
  client = new ApiClient();
  vi.spyOn(client, "getFileStatuses").mockResolvedValue({ files: [] });
  const read = vi.spyOn(client, "queryCatalog").mockResolvedValueOnce(response(files(1, 11), "a"))
    .mockRejectedValueOnce(new ApiError(409, "stale")).mockResolvedValueOnce(response(files(5, 21), null));
  await act(async () => root.render(<Browse query={unlimited} />));
  await act(async () => {});
  expect(host.querySelector(".pagination")!.textContent).toContain("The catalog changed");
  expect(host.querySelectorAll("[data-result]")).toHaveLength(10);
  expect(read).toHaveBeenCalledTimes(2);
  await act(async () => button("Try again")!.click());
  expect(read.mock.calls.at(-1)![0].cursor).toBeNull();
  expect(host.querySelectorAll("[data-result]")).toHaveLength(16);
});

it("moves the focus to a row that is not drawn", async () => {
  client = new ApiClient();
  vi.spyOn(client, "getFileStatuses").mockResolvedValue({ files: [] });
  vi.spyOn(client, "queryCatalog").mockResolvedValue(response(files(1, 1001), null));
  await act(async () => root.render(<Browse query={{ ...unlimited, ast: { ...unlimited.ast, page_size: 1000 } }} />));
  await act(async () => {});
  // Row 40 ends the first block. Far below, only that block is kept for its focus.
  await act(async () => host.querySelector<HTMLElement>('[data-row-key="file:40"]')!.focus());
  await scrollTo(53 * 900);
  expect(host.querySelector('[data-row-key="file:41"]')).toBeNull();
  await act(async () => { document.activeElement!.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true })); });
  expect((document.activeElement as HTMLElement).dataset.rowKey).toBe("file:41");
});

it("asks for the status of every file of a long page once, 500 at a time", async () => {
  client = new ApiClient();
  const status = vi.spyOn(client, "getFileStatuses").mockImplementation(async ids =>
    ({ files: ids.map(file_id => ({ file_id }) as FileStatusDto) }));
  let known = 0;
  function Probe({ ids }: { ids: string[] }) { known = useFileStatuses(client, ids).size; return null; }
  const ids = Array.from({ length: 1300 }, (_, i) => String(i + 1));
  await act(async () => root.render(<Probe ids={ids.slice(0, 1200)} />));
  await vi.waitFor(() => expect(known).toBe(1200));
  await act(async () => root.render(<Probe ids={ids} />));
  await vi.waitFor(() => expect(known).toBe(1300));
  expect(status.mock.calls.map(([asked]) => asked.length)).toEqual([500, 500, 200, 100]);
});

it("remembers the page size here and on the server, next to the other settings", async () => {
  client = new ApiClient();
  vi.spyOn(client, "getUiPreferences").mockResolvedValue({ files_per_page: 500, thread_levels: "kept" });
  const save = vi.spyOn(client, "saveUiPreferences").mockResolvedValue(undefined as never);
  const onLoaded = vi.fn();
  let preference!: ReturnType<typeof usePageSizePreference>;
  const onStatus = vi.fn();
  function Probe() { preference = usePageSizePreference(client, true, onLoaded, onStatus); return null; }
  expect(loadPageSize()).toBe(100);
  await act(async () => root.render(<Probe />));
  expect(onLoaded).toHaveBeenCalledWith(500);
  expect(preference.pageSize).toBe(500);
  await act(async () => preference.savePageSize(UNLIMITED));
  expect(save).toHaveBeenCalledWith({ files_per_page: UNLIMITED, thread_levels: "kept" });
  expect(loadPageSize()).toBe(UNLIMITED);
  localStorage.setItem("bindiggity.filesPerPage", "7");
  expect(loadPageSize()).toBe(100);
  // Views from before the choice existed all say 25.
  expect(savedViewPageSize(25, 1000)).toBe(1000);
  expect(savedViewPageSize(50, 1000)).toBe(50);
});
