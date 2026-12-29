import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ApiClient, ApiError } from "../api";
import { buildDefaultQueryAst, DEFAULT_THREAD_LEVELS, type ThreadBranchNodeDto, type ThreadNodesRequest, type ThreadNodesResponse } from "../contracts";
import { BrowseView, useBrowsePage, type BrowseQuery } from "./BrowseView";
import { UNLIMITED } from "./pageSize";
import { ThreadedBrowseView } from "./ThreadedBrowseView";
import { threadDownload, appendNodes, treeRows, updateNodes } from "./threadRows";

it("keeps each download origin with its files even when branch selections overlap", () => {
  const levels = (["sender", "subject_pattern", "set_number"] as const).map(key => ({ key, sort_by: "count" as const, direction: "desc" as const }));
  const sender = { at: 0, label: "Alice" };
  const origins = new Map<string, { at: number; label: string | null }>([["1", sender], ["2", sender], ["3", { at: 1, label: "Trip" }],
    ["4", { at: 2, label: "Set 4" }], ["5", { at: 2, label: null }]]);
  expect(threadDownload(query().ast, levels, [...origins.keys()], origins)).toMatchObject({
    levels: ["sender", "subject_pattern", "set_number"], starts: [
      { files: ["1", "2"], at: 0, label: "Alice" }, { files: ["3"], at: 1, label: "Trip" },
      { files: ["4"], at: 2, label: "Set 4" }, { files: ["5"], at: 2, label: null },
    ],
  });
});

const meta = { semantic_version: 1, catalog_revision: 17, policy_generation: 4 };
const branch = (value: string, file_count = 3): ThreadBranchNodeDto => ({ key: "sender", value, label: value, set_id: null, file_count,
  total_known_bytes: 0, unknown_size_count: 0, latest_post_date_utc: null, predicate: null });
const nodes = (names: string[], extra: Partial<ThreadNodesResponse> = {}): ThreadNodesResponse =>
  ({ kind: "branches", meta, files: [], branches: names.map(name => branch(name)), total_distinct: names.length, next_cursor: null, ...extra });
// One moment for every query of a test: a query with another second in it is another tree, which starts from nothing.
const query = (page_size = UNLIMITED, group?: string): BrowseQuery => ({ phrase: "", branch: null,
  ast: { ...buildDefaultQueryAst("archives"), evaluated_at_utc_secs: 1_800_000_000, page_size, ...(group && { scope: { scope: "group", value: group } }) } });
const names = (response: ThreadNodesResponse) => response.branches.map(node => node.value);

let client: ApiClient, host: HTMLElement, root: Root;
let read: { mock: { calls: [ThreadNodesRequest, AbortSignal?][] } };
let answer: (request: ThreadNodesRequest) => ThreadNodesResponse | Promise<ThreadNodesResponse>;
/** How far the reader has scrolled down. jsdom has no layout of its own. */
let scrolled = 0;
beforeEach(() => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  scrolled = 0;
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
    return new DOMRect(0, this.getAttribute("role") === "tree" ? -scrolled : 0, 800, 600);
  });
  client = new ApiClient();
  read = vi.spyOn(client, "queryThreadNodes").mockImplementation(async request => answer(request));
  host = document.body.appendChild(document.createElement("main")); root = createRoot(host);
});
afterEach(() => { act(() => root.unmount()); host.remove(); vi.useRealTimers(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });
const wait = (ms = 0) => act(() => vi.advanceTimersByTimeAsync(ms));
const nothing = vi.fn();
const tree = (now: BrowseQuery, tick = 1) => <ThreadedBrowseView client={client} query={now} selected={new Set()} known={new Map()} onSelectBranch={nothing}
  onToggle={nothing} onPreview={nothing} onInspect={nothing} onInspectSet={nothing} onRefresh={nothing} threadLevels={DEFAULT_THREAD_LEVELS.slice(1, 2)} catalogTick={tick} />;
const show = (now: BrowseQuery, tick?: number) => act(async () => root.render(tree(now, tick)));
const shown = () => [...host.querySelectorAll('[role="treeitem"]')].map(row => row.getAttribute("aria-label"));
const waiting = () => host.querySelectorAll('[role="tree"] .skeleton-row').length;

it("reads on by itself in an unlimited tree, and shows a branch once although the catalog grew", async () => {
  let more!: (next: ThreadNodesResponse) => void;
  answer = ({ cursor }) => !cursor ? nodes(["a", "b"], { next_cursor: "17:4:2", total_distinct: 5 })
    : cursor === "17:4:2" ? new Promise(done => { more = done; }) : nodes(["e"], { total_distinct: 5 });
  await show(query());
  expect(shown()).toEqual(["a", "b"]);
  // The rows that are on their way have their place already.
  expect(waiting()).toBe(3);
  expect(host.textContent).not.toContain("Load more");
  await act(async () => more(nodes(["b", "c", "d"], { next_cursor: "18:4:4", total_distinct: 5 })));
  expect(shown()).toEqual(["a", "b", "c", "d", "e"]);
  expect(waiting()).toBe(0);
  expect(read.mock.calls.map(([request]) => request.cursor)).toEqual([null, "17:4:2", "18:4:4"]);
});

it("draws only the rows near the screen, and moves the focus to one that is not drawn", async () => {
  answer = () => nodes(Array.from({ length: 1000 }, (_, i) => "sender " + i));
  await show(query());
  expect(shown().length).toBeLessThan(200);
  expect(shown()[0]).toBe("sender 0");
  const first = host.querySelector<HTMLElement>('[role="treeitem"]')!;
  expect([first.getAttribute("aria-posinset"), first.getAttribute("aria-setsize")]).toEqual(["1", "1000"]);
  await act(async () => { first.focus(); first.dispatchEvent(new KeyboardEvent("keydown", { key: "End", bubbles: true, cancelable: true })); });
  expect(document.activeElement?.getAttribute("aria-label")).toBe("sender 999");
});

it("moves no row under a reader who has scrolled down, and takes on the new order at the top", async () => {
  answer = () => nodes(["a", "b", "c"]);
  await show(query());
  scrolled = 500;
  answer = () => nodes([], { branches: [branch("new"), branch("c", 9), branch("a"), branch("b")], total_distinct: 4 });
  await show(query(), 2); await wait(3000);
  expect(shown()).toEqual(["a", "b", "c", "new"]);
  expect(host.textContent).toContain("9 files");
  scrolled = 0;
  vi.stubGlobal("requestAnimationFrame", (run: () => void) => { run(); return 0; });
  await act(async () => { document.dispatchEvent(new Event("scroll")); });
  await wait(10);
  expect(shown()).toEqual(["new", "c", "a", "b"]);
});

it("reads the tree again in place when rules change while it reads on", async () => {
  const changed = { ...meta, policy_generation: 5 };
  let turn = 0;
  answer = ({ cursor }) => {
    if (cursor) throw new ApiError(409, "The catalog changed.");
    return turn++ ? nodes(["b", "c"], { meta: changed }) : nodes(["a", "b"], { next_cursor: "17:4:2", total_distinct: 3 });
  };
  const seen: number[] = [];
  const watch = new MutationObserver(() => seen.push(shown().length));
  watch.observe(host, { childList: true, subtree: true });
  await show(query());
  await wait(300);
  expect(shown()).toEqual(["b", "c"]);
  expect(seen.slice(seen.findIndex(rows => rows > 0))).not.toContain(0);
  expect(read.mock.calls.length).toBeLessThan(5);
  watch.disconnect();
});

it.each([["rules change", 5], ["the catalog grows", 4]])("reads a closed branch anew after %s", async (_, policy_generation) => {
  let now = meta, inside = ["x", "hidden"];
  answer = ({ path }) => path.length ? nodes(inside, { meta: now }) : nodes(["a", "b"], { meta: now });
  const toggle = (name: string) => act(async () => host.querySelector<HTMLElement>(`[role="treeitem"][aria-label="${name}"] .thread-toggle`)!.click());
  await show(query());
  await toggle("a"); await toggle("x");
  expect(shown()).toEqual(["a", "x", "x", "hidden", "hidden", "b"]);
  // The branch inside stays open, but nobody sees it.
  await toggle("a");
  now = { ...meta, policy_generation }; inside = ["y"];
  await show(query(), 2); await wait(3000);
  expect(shown()).toEqual(["a", "b"]);
  const before = read.mock.calls.length;
  await toggle("a");
  expect(read.mock.calls.length).toBe(before + 1);
  expect(shown()).toEqual(["a", "y", "b"]);
});

it("goes on from a new place when the server refuses the old one, and does not ask again and again", async () => {
  let refuse = true;
  answer = ({ cursor, page_size }) => {
    if (cursor === "17:4:2" || (cursor && refuse)) throw new ApiError(409, "The catalog changed.");
    if (cursor) return nodes(["b", "c"], { total_distinct: 4 });
    return read.mock.calls.length === 1 ? nodes(["a", "b"], { next_cursor: "17:4:2", total_distinct: 3 })
      : (expect(page_size).toBeGreaterThanOrEqual(2), nodes(["n", "a"], { next_cursor: "18:4:2", total_distinct: 4 }));
  };
  scrolled = 500;
  await show(query());
  await wait(10_000);
  expect(shown()).toEqual(["a", "b", "n"]);
  expect(read.mock.calls.length).toBeLessThan(16);
  refuse = false;
  await wait(5000);
  expect(shown()).toEqual(["a", "b", "n", "c"]);
  expect(waiting()).toBe(0);
});

it("shows waiting rows instead of a tree that no longer fits, and never the branches of another newsgroup", async () => {
  answer = ({ search_phrase, scope }) => search_phrase || (scope.scope === "group" && scope.value === "2") ? new Promise(() => {}) : nodes(["a", "b"]);
  await show(query(UNLIMITED, "1"));
  await show({ ...query(UNLIMITED, "1"), phrase: "x" });
  expect(shown()).toEqual(["a", "b"]);
  await wait(400);
  expect(shown()).toEqual([]);
  expect(waiting()).toBeGreaterThan(5);
  expect(host.querySelector("[inert]")).toBeNull();
  await show(query(UNLIMITED, "1"));
  expect(shown()).toEqual(["a", "b"]);
  await show(query(UNLIMITED, "2"));
  expect(shown()).toEqual([]);
  expect(waiting()).toBeGreaterThan(5);
});

it("offers to try again when a part could not be read, and keeps the rows above it", async () => {
  let broken = true;
  answer = ({ cursor }) => {
    if (cursor && broken) throw new Error("The server did not answer.");
    return cursor ? nodes(["c"], { total_distinct: 3 }) : nodes(["a", "b"], { next_cursor: "17:4:2", total_distinct: 3 });
  };
  await show(query());
  expect(shown()).toEqual(["a", "b"]);
  expect(host.querySelector('[role="alert"]')?.textContent).toContain("The server did not answer.");
  broken = false;
  await act(async () => [...host.querySelectorAll("button")].find(button => button.textContent === "Retry")!.click());
  expect(shown()).toEqual(["a", "b", "c"]);
});

it("puts the rows of an open branch below it, with room for those that are not read", () => {
  const open = nodes(["a", "b"], { branches: [branch("a", 2), branch("b", 700)] });
  const key = JSON.stringify([{ key: "sender", value: "b", set_id: null }]);
  const kinds = (rows: ReturnType<typeof treeRows>) => rows.map(row => row.kind + row.level).join(" ");
  expect(kinds(treeRows({ "[]": { data: open } }, new Set([key.replace("b", "a")]), true))).toBe("branch1 waiting2 waiting2 branch1");
  const inside = nodes(["x"], { next_cursor: "17:4:1", total_distinct: 700 });
  const rows = treeRows({ "[]": { data: open }, [key]: { data: inside } }, new Set([key]), true);
  expect(kinds(rows.slice(0, 4))).toBe("branch1 branch1 branch2 waiting2");
  expect(rows).toHaveLength(403);
  expect(kinds(treeRows({ "[]": { data: open }, [key]: { data: inside } }, new Set([key]), false))).toBe("branch1 branch1 branch2 more2");
});

it("joins the parts of a list that changes while it is read", () => {
  const first = nodes(["a", "b"], { next_cursor: "17:4:2", total_distinct: 4 });
  expect(appendNodes(first, nodes(["b", "c"], { next_cursor: "18:4:4", total_distinct: 5 }))).toMatchObject({ next_cursor: "18:4:4", total_distinct: 5 });
  // The whole list was read again, so what it does not name is gone.
  const whole = updateNodes(first, nodes(["b", "n"]), false);
  expect([names(whole.data), whole.data.next_cursor, whole.moved]).toEqual([["b", "n"], null, true]);
  // Only a part was read, so the others have moved further down.
  const part = updateNodes(first, nodes(["n", "a"], { next_cursor: "18:4:2" }), false);
  expect([names(part.data), part.data.next_cursor, part.moved]).toEqual([["a", "b", "n"], "18:4:2", true]);
  // The next part is under way and goes on from the old place.
  expect(updateNodes(first, nodes(["a", "b"], { next_cursor: "18:4:2" }), true)).toMatchObject({ data: { next_cursor: "17:4:2" }, moved: false });
});

function Browse() {
  const page = useBrowsePage(client, query(), nothing, true, false);
  return <BrowseView client={client} query={query()} page={page} onQueryChange={nothing} presentation="threaded" onPresentationChange={nothing} groups={[]} providerCount={1}
    showFileTypeIcons inspectorOpen={false} onToggleInspector={nothing} onSaveSearch={nothing} onActiveItem={nothing} onInspect={nothing} onInspectSet={nothing} onPreview={nothing}
    onRefresh={nothing} onStatus={status} onFollowGroup={nothing} onProviders={nothing} onImportNzb={nothing} onExportNzb={nothing} threadLevels={DEFAULT_THREAD_LEVELS.slice(1, 2)} />;
}
const status = vi.fn();
const box = (name: string) => host.querySelector<HTMLInputElement>(`[aria-label="Select group ${name}"]`)!;
it("marks a group at once, while its files are read and everything else stays usable", async () => {
  vi.spyOn(client, "queryCatalog").mockResolvedValue({ meta, total_distinct: 0, next_cursor: null, items: [], hierarchy: [] });
  const answers: { done: (ids: string[]) => void; fail: (error: Error) => void }[] = [];
  const files = vi.spyOn(client, "queryGroupedFiles").mockImplementation(() => new Promise((done, fail) => { answers.push({ done, fail }); }));
  answer = () => nodes([], { branches: [branch("a"), branch("b"), branch("huge", 100_001)], total_distinct: 3 });
  await act(async () => root.render(<Browse />));
  const download = () => [...host.querySelectorAll<HTMLButtonElement>(".bulk-bar button")].find(button => button.textContent === "Download…")!;
  const count = () => host.querySelector(".bulk-count")?.textContent;
  await act(async () => box("a").click());
  expect([box("a").checked, box("b").disabled]).toEqual([true, false]);
  expect(download().disabled).toBe(true);
  await act(async () => box("b").click());
  await act(async () => answers[0].done(["1", "2", "3"]));
  expect([count(), download().disabled]).toEqual(["3 selected", true]);
  await act(async () => answers[1].fail(new Error("The server did not answer.")));
  expect([box("a").checked, box("b").checked, download().disabled]).toEqual([true, false, false]);
  expect(status).toHaveBeenLastCalledWith("The server did not answer.");
  // The last click counts, although the answer to the one before it comes later.
  await act(async () => box("b").click()); await act(async () => box("b").click());
  await act(async () => answers[3].done(["4", "5", "6"])); await act(async () => answers[2].done(["4", "5", "6"]));
  expect([count(), box("b").checked]).toEqual(["3 selected", false]);
  await act(async () => box("huge").click());
  expect(files).toHaveBeenCalledTimes(4);
  expect(status).toHaveBeenLastCalledWith(expect.stringContaining("Large group (100,001 files)"));
});
