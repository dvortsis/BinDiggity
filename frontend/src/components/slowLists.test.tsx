import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ApiClient } from "../api";
import { buildDefaultQueryAst, DEFAULT_THREAD_LEVELS, type FileRowDto, type GroupHeadingDto, type QueryResponse,
  type ThreadBranchNodeDto, type ThreadNodesResponse } from "../contracts";
import { takeTurns } from "../turns";
import type { BrowseQuery } from "./BrowseQueryControls";
import { BrowseView } from "./BrowseView";
import { typeCount } from "./format";
import { useBrowsePage, type BrowsePage } from "./browseCatalog";
import { CategoryFacetsPanel } from "./CategoryFacetsPanel";
import { ThreadedBrowseView } from "./ThreadedBrowseView";

const meta = { semantic_version: 1, catalog_revision: 17, policy_generation: 4 };
const query: BrowseQuery = { ast: buildDefaultQueryAst("archives"), phrase: "", branch: null,
  levels: [{ key: "sender", sort_by: "count", direction: "desc" }] };
const file: FileRowDto = { file_id: "5", display_filename: "sample.zip", content_type: "archives", extension: "zip",
  normalized_sender: "alice", normalized_subject: null, post_date_utc: 100, known_bytes: 1200, completeness: "structurally_complete", availability: "available" };
const heading = (file_count: number): GroupHeadingDto => ({ path: ["=alice"], key: "sender", value: "alice", set_id: null, label: "alice", single: false, file_count,
  total_known_bytes: 1200, estimated_bytes: 0, unknown_size_count: 0, latest_post_date_utc: 100, predicate: null, at: 0, closed: false, continued: false });
const list = (files: number, extra: Partial<QueryResponse> = {}): QueryResponse =>
  ({ meta, total_distinct: 9000, total_groups: 1, next_cursor: null, items: [file], headings: [heading(files)], hierarchy: [], ...extra });
const branch = (file_count: number): ThreadBranchNodeDto => ({ key: "sender", value: "alice", set_id: null, label: "alice", file_count,
  total_known_bytes: 5000, estimated_bytes: 0, unknown_size_count: 0, latest_post_date_utc: 100, predicate: null });
const nodes = (branches: ThreadBranchNodeDto[], extra: Partial<ThreadNodesResponse> = {}): ThreadNodesResponse =>
  ({ meta, total_distinct: branches.length, next_cursor: null, kind: "branches", branches, files: [], ...extra });
let client: ApiClient;
let host: HTMLDivElement;
let root: Root;
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.useFakeTimers();
  client = new ApiClient();
  host = document.body.appendChild(document.createElement("div")); root = createRoot(host);
});
afterEach(() => { act(() => root.unmount()); host.remove(); vi.useRealTimers(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });
const pass = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));

it("shows the groups of the newest files and asks again until all files are grouped", async () => {
  let current!: BrowsePage;
  const status = vi.fn();
  function Probe() { current = useBrowsePage(client, query, status); return null; }
  const newest = list(3, { pending: true, total_is_exact: false });
  const read = vi.spyOn(client, "queryGrouped").mockResolvedValue(newest);
  const summary = vi.spyOn(client, "queryCatalogSummary");
  await act(async () => root.render(<Probe />));
  expect(current).toMatchObject({ loading: false, result: { pending: true, headings: [{ file_count: 3 }] } });
  // A large newsgroup takes longer than a few repeats further and further apart.
  await pass(60_000);
  expect(read.mock.calls.length).toBeGreaterThan(20);
  read.mockResolvedValue(list(4000));
  await pass(3000);
  expect(current.result).toMatchObject({ headings: [{ file_count: 4000 }] });
  expect(current.result?.pending).toBeFalsy();
  const calls = read.mock.calls.length;
  await pass(60_000);
  expect(read).toHaveBeenCalledTimes(calls);
  expect(summary).not.toHaveBeenCalled();
});

it("shows the branches of the newest files until all files are counted", async () => {
  const read = vi.spyOn(client, "queryThreadNodes").mockResolvedValue(nodes([branch(3)], { pending: true, total_is_exact: false }));
  await act(async () => root.render(<ThreadedBrowseView client={client} query={query} threadLevels={DEFAULT_THREAD_LEVELS.slice(1, 2)} selected={new Set()} known={new Map()}
    onToggle={vi.fn()} onSelectBranch={vi.fn()} onPreview={vi.fn()} onInspect={vi.fn()} onInspectSet={vi.fn()} onRefresh={vi.fn()} />));
  const row = () => host.querySelector('[role="treeitem"]')?.textContent;
  expect(row()).toContain("3+ files");
  expect(row()).not.toContain("5 KB");
  expect(host.textContent).toContain("Counts with a + go up");
  read.mockResolvedValue(nodes([branch(4000)]));
  await pass(3000);
  expect(row()).toContain((4000).toLocaleString() + " files");
  expect(row()).toContain("5 KB");
  expect(host.textContent).not.toContain("Counts with a + go up");
  // Branches of the newest files never take the place of complete ones.
  read.mockResolvedValue(nodes([branch(3)], { pending: true, total_is_exact: false }));
  await act(async () => root.render(<ThreadedBrowseView client={client} query={query} threadLevels={DEFAULT_THREAD_LEVELS.slice(1, 2)} selected={new Set()} known={new Map()} catalogTick={1}
    onToggle={vi.fn()} onSelectBranch={vi.fn()} onPreview={vi.fn()} onInspect={vi.fn()} onInspectSet={vi.fn()} onRefresh={vi.fn()} />));
  await pass(3000);
  expect(row()).toContain((4000).toLocaleString() + " files");
});

it("shows counts of the newest files until all files are counted", async () => {
  const bucket = (file_count: number) => ({ value: "alice", label: "alice", file_count, total_known_bytes: 5000, estimated_bytes: 0, unknown_size_count: 0, predicate: null });
  const facets = (files: number, pending: boolean) => ({ meta, total_matching: files, pending, facets: [{ dimension: "sender" as const, total_values: 1, buckets: [bucket(files)] }] });
  const read = vi.spyOn(client, "queryFacets").mockResolvedValueOnce({ meta, total_matching: 0, facets: [], pending: true }).mockResolvedValue(facets(3, true));
  await act(async () => root.render(<CategoryFacetsPanel open client={client} query={query} onQueryChange={vi.fn()} onRefresh={vi.fn()} />));
  await pass(300);
  expect(host.querySelector(".facet-list")?.textContent).toContain("3+ files");
  expect(host.querySelector(".facet-total")?.textContent).toContain("Counts with a + go up");
  read.mockResolvedValue(facets(4000, false));
  await pass(3000);
  expect(host.querySelector(".facet-list")?.textContent).toContain((4000).toLocaleString() + " files");
  expect(host.querySelector(".facet-total")?.textContent).toBe("1 sender");
});

it("gives a free connection to a list before pictures, and never uses more than the shared limit", async () => {
  const shared = { parallel: 2, running: 0, next: [] };
  const lists = takeTurns(1, shared), pictures = takeTurns(2, shared);
  const order: string[] = [];
  const ends = new Map<string, () => void>();
  const load = (name: string) => () => { order.push(name); return new Promise<void>(done => ends.set(name, done)); };
  const none = new AbortController().signal, left = new AbortController();
  const all = [pictures(load("p1"), none), pictures(load("p2"), none), pictures(load("p3"), none), lists(load("l1")), lists(load("l2"))];
  const gone = pictures(load("p4"), left.signal).catch(() => "gone");
  await pass(0);
  expect(order).toEqual(["p1", "p2"]);
  left.abort();
  await expect(gone).resolves.toBe("gone");
  ends.get("p1")!(); await pass(0);
  expect(order).toEqual(["p1", "p2", "l1"]);
  ends.get("p2")!(); await pass(0);
  // One list at a time, so the picture may go.
  expect(order).toEqual(["p1", "p2", "l1", "p3"]);
  ends.get("l1")!(); await pass(0);
  ends.get("p3")!(); ends.get("l2")!();
  await Promise.all(all);
  expect(order).toEqual(["p1", "p2", "l1", "p3", "l2"]);
});

it("keeps looking while nothing is found yet, and only then says that nothing matches", async () => {
  const nothing = () => undefined, search = { ...query, levels: undefined, phrase: "poster" };
  const empty = (extra: Partial<QueryResponse> = {}) => list(0, { items: [], headings: undefined, total_distinct: 1_003_003, ...extra });
  vi.spyOn(client, "queryCatalog").mockResolvedValue(empty());
  const show = (page: Partial<BrowsePage>) => act(async () => root.render(<BrowseView client={client} query={search} page={{ result: null, loading: true, error: null, ...page } as BrowsePage} presentation="details" groups={[]} providerCount={1}
    showFileTypeIcons inspectorOpen={false} onQueryChange={nothing} onPresentationChange={nothing} onToggleInspector={nothing}
    onSaveSearch={nothing} onActiveItem={nothing} onInspect={nothing} onInspectSet={nothing} onPreview={nothing} onRefresh={nothing} onStatus={nothing}
    onFollowGroup={nothing} onProviders={nothing} onImportNzb={nothing} onExportNzb={nothing} />));
  await show({});
  expect(host.textContent).toContain("Searching for “poster”…");
  expect(host.querySelector(".working-time")).toBeNull();
  await pass(4000);
  expect(host.querySelector(".working-time")?.textContent).toBe("4 s");
  // The time goes on when an empty answer arrives that is not the last word.
  await show({ loading: false, result: empty({ pending: true, total_is_exact: false }) });
  await pass(2000);
  expect(host.querySelector(".working-time")?.textContent).toBe("6 s");
  expect(host.textContent).not.toContain("No matching results");
  // The size of the newsgroups is no result of a search.
  await show({ loading: false, result: { ...empty({ pending: true, total_is_exact: false }), items: [file] } });
  expect(host.querySelector(".result-count")?.textContent).toContain("Counting all matches…");
  expect(host.textContent).not.toContain("1,003,003");
  await show({ loading: false, result: empty({ total_distinct: 0 }) });
  expect(host.textContent).toContain("No matching results");
  expect(host.querySelector(".working-bar")).toBeNull();
  expect([...host.querySelectorAll(".search-instead button")].map(b => b.textContent)).toEqual(["Senders", "File names", "Subjects"]);
});

it("says how the tree is being read until it is complete", async () => {
  let answer!: (value: ThreadNodesResponse) => void;
  const read = vi.spyOn(client, "queryThreadNodes").mockReturnValue(new Promise(done => { answer = done; }));
  await act(async () => root.render(<ThreadedBrowseView client={client} query={query} onQueryChange={vi.fn()} threadLevels={DEFAULT_THREAD_LEVELS.slice(1, 2)} selected={new Set()} known={new Map()}
    onToggle={vi.fn()} onSelectBranch={vi.fn()} onPreview={vi.fn()} onInspect={vi.fn()} onInspectSet={vi.fn()} onRefresh={vi.fn()} />));
  await pass(5000);
  expect(host.querySelector(".facet-total")?.textContent).toBe("Grouping the files…5 s");
  read.mockResolvedValue(nodes([branch(4000)]));
  await act(async () => answer(nodes([branch(3)], { pending: true, total_is_exact: false })));
  expect(host.querySelector(".facet-total")?.textContent).toContain("more groups follow.5 s");
  expect(host.querySelector(".working-bar")).not.toBeNull();
  await pass(3000);
  expect(host.querySelector(".facet-total")?.textContent).toBe("1 sender");
  expect(host.querySelector(".working-bar")).toBeNull();
});

it("shows no zero on a tab while its files are still counted", () => {
  expect([typeCount(0, "newest"), typeCount(2100, "newest"), typeCount(2100, "about"), typeCount(0), typeCount(undefined), typeCount(7, "none")])
    .toEqual(["…", (2100).toLocaleString() + "+", "~" + (2100).toLocaleString(), "0", null, "…"]);
});
