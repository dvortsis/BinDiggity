import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ApiClient } from "../api";
import { buildDefaultQueryAst, DEFAULT_THREAD_LEVELS, type FileRowDto, type QueryResponse,
  type ThreadNodesResponse } from "../contracts";
import type { BrowseQuery } from "./BrowseQueryControls";
import { countLabel, resolveSelectionFiles, useBrowsePage, type BrowsePage } from "./browseCatalog";
import { ThreadedBrowseView } from "./ThreadedBrowseView";

const meta = { semantic_version: 1, catalog_revision: 17, policy_generation: 4 };
const query: BrowseQuery = { ast: buildDefaultQueryAst("archives"), phrase: "", branch: null };
const file: FileRowDto = { file_id: "5", display_filename: "sample.zip", content_type: "archives",
  extension: "zip", normalized_sender: "alice", normalized_subject: null, post_date_utc: 100,
  known_bytes: 1200, completeness: "structurally_complete", availability: "available" };
const page = (extra: Partial<QueryResponse>): QueryResponse =>
  ({ meta, total_distinct: 1, next_cursor: null, items: [file], hierarchy: [], ...extra });
const hierarchy: QueryResponse["hierarchy"] = [{ key: "sender", buckets: [{ value: "alice", count: 9 }] }];
let client: ApiClient;
let host: HTMLDivElement;
let root: Root;
let current: BrowsePage;
const onStatus = vi.fn();
function Probe() { current = useBrowsePage(client, query, onStatus); return null; }
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  client = new ApiClient();
  host = document.body.appendChild(document.createElement("div")); root = createRoot(host);
});
afterEach(() => { act(() => root.unmount()); host.remove(); vi.useRealTimers(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });

it("shows a page before its counts and fills them in when the server has them", async () => {
  vi.spyOn(client, "queryCatalog").mockResolvedValue(page({ total_distinct: 5_000_000, total_is_exact: false, pending: true }));
  let finish!: () => void;
  const summary = vi.spyOn(client, "queryCatalogSummary")
    .mockResolvedValueOnce({ meta, total_distinct: 5_000_000, total_is_exact: false, pending: true, hierarchy: [] })
    .mockReturnValueOnce(new Promise(done => {
      finish = () => done({ meta, total_distinct: 4_200_000, total_is_exact: true, pending: false, hierarchy });
    }));
  await act(async () => root.render(<Probe />));
  expect(current).toMatchObject({ loading: false, result: { items: [file], pending: true } });
  expect(countLabel(current.result!)).toBe("up to " + (5_000_000).toLocaleString());
  // It asks again after a moment.
  await act(() => vi.waitFor(() => expect(summary).toHaveBeenCalledTimes(2)));
  await act(async () => finish());
  expect(current.result).toMatchObject({ items: [file], total_distinct: 4_200_000, pending: false, hierarchy });
  expect(countLabel(current.result!)).toBe((4_200_000).toLocaleString());
});

it("keeps the page when its counts cannot be read", async () => {
  vi.spyOn(client, "queryCatalog").mockResolvedValue(page({ total_is_exact: false, pending: true }));
  vi.spyOn(client, "queryCatalogSummary").mockRejectedValue(new Error("offline"));
  await act(async () => root.render(<Probe />));
  expect(current).toMatchObject({ loading: false, error: null, result: { items: [file] } });
});

it("continues past stretches of a huge newsgroup without a match", async () => {
  const read = vi.spyOn(client, "queryCatalog").mockResolvedValueOnce(page({ items: [], next_cursor: "17:4:aa:0" }))
    .mockResolvedValueOnce(page({ items: [], next_cursor: "17:4:bb:0" })).mockResolvedValueOnce(page({}));
  await act(async () => root.render(<Probe />));
  expect(read.mock.calls.map(([r]) => r.cursor)).toEqual([null, "17:4:aa:0", "17:4:bb:0"]);
  expect(current.result?.items).toEqual([file]);
});

const branches = (value: string, extra: Partial<ThreadNodesResponse> = {}): ThreadNodesResponse => ({ kind: "branches", meta, files: [],
  branches: [{ value, label: value, file_count: 3, total_known_bytes: 0, unknown_size_count: 0, predicate: null,
    key: "group_name", set_id: null, latest_post_date_utc: null }], total_distinct: 1, next_cursor: null, ...extra });
const tree = () => <ThreadedBrowseView client={client} query={query} selected={new Set()} known={new Map()} onSelectBranch={vi.fn()} onToggle={vi.fn()} onPreview={vi.fn()} onInspect={vi.fn()}
  onInspectSet={vi.fn()} onRefresh={vi.fn()} onThreadLevelsChange={vi.fn()} threadLevels={DEFAULT_THREAD_LEVELS.slice(0, 2)} />;
const labels = () => Array.from(host.querySelectorAll('[role="treeitem"]')).map(el => el.getAttribute("aria-label"));

it("keeps an open thread tree when a crawl publishes a new catalog revision", async () => {
  const read = vi.spyOn(client, "queryThreadNodes").mockResolvedValueOnce(branches("alt.samples"))
    .mockResolvedValueOnce(branches("alice", { meta: { ...meta, catalog_revision: 18 } }));
  await act(async () => root.render(tree()));
  await act(async () => host.querySelector<HTMLButtonElement>('[aria-label="Expand alt.samples"]')!.click());
  expect(labels()).toEqual(["alt.samples", "alice"]);
  expect(read).toHaveBeenCalledTimes(2);
});

it("asks again for thread branches that are still being counted", async () => {
  vi.useFakeTimers();
  const read = vi.spyOn(client, "queryThreadNodes")
    .mockResolvedValueOnce(branches("", { branches: [], total_distinct: 0, pending: true }))
    .mockResolvedValueOnce(branches("alt.samples"));
  await act(async () => root.render(tree()));
  expect(host.textContent).toContain("Loading thread…");
  expect(host.textContent).not.toContain("No matching files.");
  await act(async () => { await vi.advanceTimersByTimeAsync(300); });
  expect(read).toHaveBeenCalledTimes(2);
  expect(labels()).toEqual(["alt.samples"]);
});

it("matches the files of selected sets by name while a crawl adds posts, and stops when rules change", async () => {
  const members = Array.from({ length: 1500 }, (_, i) => ({ ...file, file_id: String(i + 1) }));
  vi.spyOn(client, "listSetMembers").mockResolvedValue({ members } as unknown as Awaited<ReturnType<ApiClient["listSetMembers"]>>);
  const match = vi.spyOn(client, "matchFiles").mockImplementation(async (_, ids) =>
    ({ meta: { ...meta, catalog_revision: 99 }, file_ids: ids.filter(id => Number(id) % 2 === 0) }));
  const sets: BrowseQuery = { ...query, ast: { ...query.ast, projection: "sets" } };
  const found = await resolveSelectionFiles(client, sets, meta, ["7"], "download_matching", () => true);
  expect(found).toHaveLength(750);
  expect(match.mock.calls.map(([payload, ids]) => [payload.ast.projection, ids.length])).toEqual([["files", 1000], ["files", 500]]);
  match.mockResolvedValue({ meta: { ...meta, policy_generation: 5 }, file_ids: [] });
  await expect(resolveSelectionFiles(client, sets, meta, ["7"], "download_matching", () => true)).rejects.toThrow("rules changed");
});

it("stops reading a list when another one takes its place", async () => {
  const signals: AbortSignal[] = [];
  vi.spyOn(client, "queryCatalog").mockImplementation(({ search_phrase }, signal) => {
    signals.push(signal!);
    return search_phrase === "last" ? Promise.resolve(page({})) : new Promise((_, fail) => signal!.addEventListener("abort", () => fail(signal!.reason)));
  });
  function Search({ phrase }: { phrase: string }) { current = useBrowsePage(client, { ...query, phrase }, onStatus); return null; }
  await act(async () => root.render(<Search phrase="first" />));
  await act(async () => root.render(<Search phrase="second" />));
  expect(signals.map(signal => signal.aborted)).toEqual([true, false]);
  await act(async () => root.render(<Search phrase="last" />));
  expect(signals.map(signal => signal.aborted)).toEqual([true, true, false]);
  expect(current).toMatchObject({ loading: false, error: null, result: { items: [file] } });
});

it("stops waiting for the counts of a list that was left", async () => {
  vi.spyOn(client, "queryCatalog").mockResolvedValue(page({ total_is_exact: false, pending: true }));
  const summary = vi.spyOn(client, "queryCatalogSummary").mockReturnValue(new Promise(() => {}));
  await act(async () => root.render(<Probe />));
  expect(summary.mock.lastCall![1]!.aborted).toBe(false);
  await act(async () => root.render(null));
  expect(summary.mock.lastCall![1]!.aborted).toBe(true);
});

it("stops reading the threaded view when it is left", async () => {
  const read = vi.spyOn(client, "queryThreadNodes").mockReturnValue(new Promise(() => {}));
  await act(async () => root.render(tree()));
  expect(read.mock.lastCall![1]!.aborted).toBe(false);
  await act(async () => root.render(null));
  expect(read.mock.lastCall![1]!.aborted).toBe(true);
});
