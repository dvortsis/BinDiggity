import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ApiClient, ApiError } from "../api";
import { buildDefaultQueryAst, DEFAULT_THREAD_LEVELS, type FileRowDto, type ThreadBranchNodeDto, type ThreadNodesRequest, type ThreadNodesResponse } from "../contracts";
import { BrowseView, useBrowsePage, type BrowseQuery, type BrowseViewProps } from "./BrowseView";
import { UNLIMITED } from "./pageSize";
import { CategoryQuestionProvider } from "./CategoryDialogs";
import { ContextMenuHost } from "./contextMenu";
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

it("restarts an immediately reopened branch and ignores its previous reply", async () => {
  const replies: ((value: ThreadNodesResponse) => void)[] = [];
  answer = ({ path }) => path.length ? new Promise(resolve => replies.push(resolve)) : nodes(["a"]);
  const cancel = vi.spyOn(client, "cancelBranchJob").mockResolvedValue({ jobs: [], when_another_starts: "finish" });
  const toggle = () => act(async () => host.querySelector<HTMLButtonElement>('[aria-label="a"] .thread-toggle')!.click());
  await show(query());
  await toggle(); await toggle(); await toggle();
  expect(cancel).toHaveBeenCalledTimes(1);
  expect(replies).toHaveLength(2);
  await act(async () => replies[1](nodes(["fresh"])));
  await act(async () => replies[0](nodes(["stale"])));
  expect(shown()).toEqual(["a", "fresh"]);
  // Collapsing and reopening a settled branch reuses its cached response.
  await toggle(); await toggle();
  expect(replies).toHaveLength(2);
  expect(shown()).toEqual(["a", "fresh"]);
});

it("discards a pending descendant when its parent collapses and reloads it on reopen", async () => {
  let old!: (value: ThreadNodesResponse) => void;
  let attempts = 0;
  answer = ({ path }) => !path.length ? nodes(["a"]) : path.length === 1 ? nodes(["child"])
    : ++attempts === 1 ? new Promise(resolve => { old = resolve; }) : nodes(["fresh"]);
  vi.spyOn(client, "cancelBranchJob").mockResolvedValue({ jobs: [], when_another_starts: "finish" });
  const toggle = (name: string) => act(async () => host.querySelector<HTMLButtonElement>(`[aria-label="${name}"] .thread-toggle`)!.click());
  await show(query());
  await toggle("a"); await toggle("child"); await toggle("a"); await toggle("a");
  expect(attempts).toBe(2);
  await act(async () => old(nodes(["stale"])));
  expect(shown()).toEqual(["a", "child", "fresh"]);
});

it("renews a first page after a conflict and rejects a cursor page from a different alias generation", async () => {
  const original = { ...meta, alias_generation: 1 }, next = { ...meta, alias_generation: 2 };
  let turn = 0;
  answer = ({ cursor }) => {
    if (cursor) return nodes(["stale"], { meta: next });
    if (++turn === 1) throw new ApiError(409, "The catalog changed.");
    return turn === 2 ? nodes(["a"], { meta: original, next_cursor: "more" }) : nodes(["updated"], { meta: next });
  };
  await show(query());
  await wait();
  expect(shown()).toEqual(["updated"]);
  expect(read.mock.calls.map(([req]) => req.cursor)).toEqual([null, null, "more", null]);
});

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

function Browse(props: Partial<BrowseViewProps>) {
  const page = useBrowsePage(client, query(), nothing, true, false);
  return <BrowseView client={client} query={query()} page={page} onQueryChange={nothing} presentation="threaded" onPresentationChange={nothing} groups={[]} providerCount={1}
    showFileTypeIcons inspectorOpen={false} onToggleInspector={nothing} onSaveSearch={nothing} onActiveItem={nothing} onInspect={nothing} onInspectSet={nothing} onPreview={nothing}
    onRefresh={nothing} onStatus={status} onFollowGroup={nothing} onProviders={nothing} onImportNzb={nothing} onExportNzb={nothing} threadLevels={DEFAULT_THREAD_LEVELS.slice(1, 2)} {...props} />;
}
const volume = (file_id: string): FileRowDto => ({ file_id, content_type: "archives", display_filename: `trip.part${file_id}.rar`,
  extension: "rar", normalized_subject: null, normalized_sender: null, post_date_utc: 1700000000, known_bytes: 1024,
  completeness: "structurally_complete", availability: "available" });
const archive: FileRowDto = { ...volume("1"), collapsed_archive: { base_name: "trip", pattern: "rar", member_file_ids: ["1", "2", "4"],
  present_count: 3, missing_count: 1, missing_parts: [3], has_duplicates: false, unknown_completeness: false, members: ["1", "2", "4"].map(volume) } };

const pressKey = (element: Element, key: string) => act(async () => {
  element.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
});

const flagged = { ...archive, completeness: "known_incomplete" as const,
  collapsed_archive: { ...archive.collapsed_archive!, has_duplicates: true, unknown_completeness: true } };

it.each(["details", "grid", "gallery"] as const)("keeps all archive warnings and reachable parts in %s", async presentation => {
  const preview = vi.fn();
  const result = { meta, total_distinct: 2, next_cursor: null, items: [flagged, volume("9")], hierarchy: [] };
  vi.spyOn(client, "queryCatalog").mockResolvedValue(result);
  await act(async () => root.render(<Browse presentation={presentation} onPreview={preview}
    page={{ result, previous: null, next: null, loading: false, error: null, retry: nothing }} />));
  const row = host.querySelector<HTMLElement>('[data-result="1"]')!;
  const badges = row.querySelectorAll(presentation === "details" ? 'th .cell-status .badge' : '.card-evidence .badge');
  expect([...badges].map(badge => badge.textContent)).toEqual(["3 parts", "Incomplete", "Missing 1 part: 3", "Duplicate parts", "Completeness unknown"]);
  const toggle = row.querySelector<HTMLButtonElement>('[aria-label="Show archive parts for trip"]')!;
  expect(toggle.tabIndex).toBe(0);
  await act(async () => toggle.click());
  expect(toggle.getAttribute("aria-label")).toBe("Hide archive parts for trip");
  expect(toggle.getAttribute("aria-expanded")).toBe("true");
  const parts = [...host.querySelectorAll<HTMLButtonElement>(".archive-member button")];
  expect(parts).toHaveLength(3);
  if (presentation === "details") {
    expect(host.querySelector("table")?.getAttribute("aria-rowcount")).toBe("6");
    for (const part of parts) expect(part.closest("tbody > tr")?.children).toHaveLength(8);
    await pressKey(row, "ArrowDown");
    expect(document.activeElement).toBe(parts[0]);
    await pressKey(parts[0], "ArrowDown");
    expect(document.activeElement).toBe(parts[1]);
    await pressKey(parts[1], "End");
    expect(document.activeElement).toBe(host.querySelector('[data-result="9"]'));
    await pressKey(document.activeElement!, "ArrowUp");
    expect(document.activeElement).toBe(parts[2]);
    await pressKey(parts[2], "Home");
    expect(document.activeElement).toBe(row);
  }
  await act(async () => parts[1].click());
  expect(preview).toHaveBeenCalledExactlyOnceWith(volume("2"), flagged.collapsed_archive.members);
  await act(async () => toggle.click());
  expect(host.contains(parts[1])).toBe(false);
});

it("targets sender identities from the branch even when a combined label collides or aliases are delayed", async () => {
  const alice = "alice@example.com", bob = "bob@example.com", carol = "carol@example.com";
  const eq = (value: string) => ({ node: "leaf", value: { op: "eq", field: "sender", value } } as const);
  const combined = { ...branch(alice), label: carol, predicate: { node: "or" as const, value: [eq(alice), eq(bob)] } };
  answer = () => nodes([alice, carol], { branches: [combined, { ...branch(carol), predicate: eq(carol) }] });
  const aliases = { alias_generation: 1, groups: [
    { group_key: "sender" as const, canonical_key: alice, display_label: carol, members: [alice, bob], created_at_utc: 1 },
  ] };
  let resolve!: (response: typeof aliases) => void;
  vi.spyOn(client, "listGroupAliases").mockReturnValue(new Promise<typeof aliases>(done => { resolve = done; }));
  const ask = vi.fn();
  await act(async () => root.render(<CategoryQuestionProvider value={ask}>{tree(query())}</CategoryQuestionProvider>));
  const rows = host.querySelectorAll<HTMLElement>('[role="treeitem"]');
  const check = (row: HTMLElement, senders: string[]) => {
    act(() => row.querySelector<HTMLButtonElement>('[aria-label^="Delete "]')!.click());
    expect(ask).toHaveBeenLastCalledWith(expect.objectContaining({ kind: "delete", senders }));
  };
  check(rows[0], [alice, bob]);
  await act(async () => resolve(aliases));
  expect(rows[0].getAttribute("aria-description")).toBe("Combined");
  expect(rows[1].getAttribute("aria-description")).toBeNull();
  check(rows[0], [alice, bob]);
  check(rows[1], [carol]);
});

it("describes combined and picked branches, announces the count and restores focus on cancel", async () => {
  answer = () => nodes(["north", "West"], { branches: [{ ...branch("north"), label: "North" }, branch("West")] });
  vi.spyOn(client, "listGroupAliases").mockResolvedValue({ alias_generation: 1, groups: [
    { group_key: "sender", canonical_key: "north", display_label: "North", members: ["north", "south"], created_at_utc: 1 },
  ] });
  await act(async () => root.render(<>{tree(query())}<ContextMenuHost /></>));
  const rows = host.querySelectorAll<HTMLElement>('[role="treeitem"]');
  expect(rows[0].getAttribute("aria-description")).toBe("Combined");
  for (const row of rows) {
    await act(async () => {
      row.focus();
      row.querySelector<HTMLButtonElement>('[aria-label^="More actions"]')!.click();
    });
    const pick = document.querySelector<HTMLElement>('[role="menuitem"][data-label="Combine with…"]')!;
    await act(async () => { pick.click(); });
    await act(async () => { await Promise.resolve(); });
    expect(row.querySelector(".thread-toggle")?.getAttribute("aria-description")).toContain("Selected to combine");
  }
  const tray = host.querySelector('[role="region"][aria-label="Combine groups"]')!;
  expect(tray.querySelector('[role="status"]')?.textContent).toContain("Combine 2 Sender groups");
  expect(tray.querySelector(".primary-btn")?.textContent).toBe("Combine 2");
  await act(async () => tray.querySelector<HTMLButtonElement>('[aria-label="Cancel combining groups"]')!.click());
  expect(document.activeElement).toBe(rows[1]);
  expect(host.contains(tray)).toBe(false);
  expect(rows[0].getAttribute("aria-description")).toBe("Combined");
});

it("keeps the archive option available in Threaded after browsing sets", async () => {
  const previous = query(), onQueryChange = vi.fn();
  answer = () => nodes([]);
  vi.spyOn(client, "queryCatalog").mockResolvedValue({ meta, total_distinct: 0, next_cursor: null, items: [], hierarchy: [] });
  await act(async () => root.render(<Browse query={{ ...previous, ast: { ...previous.ast, projection: "sets" } }} onQueryChange={onQueryChange} />));
  const option = host.querySelector<HTMLInputElement>('[id$="fold-archives"]')!;
  expect(option.labels?.[0].textContent).toBe("Collapse archive parts");
  expect(document.getElementById(option.getAttribute("aria-describedby")!)?.textContent).toContain("missing parts");
  await act(async () => option.click());
  expect(onQueryChange).toHaveBeenCalledWith(expect.objectContaining({ collapse_archives: true }));
  expect(read.mock.calls.at(-1)?.[0].collapse_archives).toBe(true);
});

it("navigates a branch, archive and its physical volumes as one tree", async () => {
  const preview = vi.fn(), changed = vi.fn();
  vi.spyOn(client, "queryCatalog").mockResolvedValue({ meta, total_distinct: 0, next_cursor: null, items: [], hierarchy: [] });
  answer = ({ path }) => path.length ? nodes([], { kind: "files", total_distinct: 1,
    files: [{ ...flagged, set_id: null, set_title: null, group_names: [] }] }) : nodes(["Alice"]);
  await act(async () => root.render(<Browse onPreview={preview} onSelectionChange={changed} />));
  const branch = host.querySelector<HTMLElement>('[role="treeitem"]')!;
  await pressKey(branch, "ArrowRight");
  expect(branch.getAttribute("aria-expanded")).toBe("true");
  await pressKey(branch, "ArrowRight");
  const parent = document.activeElement!;
  expect(parent.getAttribute("aria-label")).toBe("trip");
  expect(document.getElementById(parent.getAttribute("aria-describedby")!)?.querySelectorAll('[role="note"]')).toHaveLength(3);
  const toggle = parent.querySelector<HTMLButtonElement>('[aria-label="Show archive parts for trip"]')!;
  await pressKey(parent, "ArrowRight");
  expect(toggle.getAttribute("aria-expanded")).toBe("true");
  await pressKey(parent, "ArrowRight");
  expect(document.activeElement?.getAttribute("aria-level")).toBe("3");
  await pressKey(document.activeElement!, "ArrowDown");
  const second = document.activeElement!;
  expect(second.getAttribute("aria-posinset")).toBe("2");
  await pressKey(second, " ");
  expect(changed).toHaveBeenLastCalledWith("files", ["2"]);
  expect(second.getAttribute("aria-selected")).toBe("true");
  expect(parent.querySelector<HTMLInputElement>('[aria-label="Select archive trip"]')?.indeterminate).toBe(true);
  await pressKey(second, "Enter");
  expect(preview).toHaveBeenCalledWith(volume("2"), flagged.collapsed_archive.members);
  await pressKey(second, "ArrowLeft");
  expect(document.activeElement).toBe(parent);
  await pressKey(parent, "ArrowLeft");
  expect(parent.getAttribute("aria-expanded")).toBe("false");
  expect(host.contains(second)).toBe(false);
  await pressKey(parent, "ArrowLeft");
  expect(document.activeElement).toBe(branch);
  await pressKey(branch, "ArrowLeft");
  expect(branch.getAttribute("aria-expanded")).toBe("false");
});

it("selects physical volumes across pages, keeps the archive out of duplicate folding and previews its members", async () => {
  const changed = vi.fn(), preview = vi.fn();
  const result = { meta, total_distinct: 3, next_cursor: null, items: [volume("9"), volume("10"), archive], hierarchy: [] };
  vi.spyOn(client, "queryCatalog").mockResolvedValue(result);
  vi.spyOn(client, "getFileStatuses").mockImplementation(async ids => ({ files: ids.map(file_id => ({
    file_id, queued: false, local_copy: null, history: { state: "off" as const }, source_key: "same", content_key: null,
  })) }));
  const page = (items: FileRowDto[]) => act(async () => root.render(<Browse presentation="details" onSelectionChange={changed} onPreview={preview}
    page={{ result: { ...result, items }, previous: null, next: null, loading: false, error: null, retry: nothing }} />));
  const checkbox = () => host.querySelector<HTMLInputElement>('[aria-label="Select file trip.part1.rar"]')!;
  vi.stubGlobal("localStorage", { getItem: (key: string) => key === "bindiggity.browseView" ?
    JSON.stringify({ collapse: true, collapseArchives: true }) : null, setItem: vi.fn(), removeItem: vi.fn() });
  await page(result.items);
  expect(client.getFileStatuses).toHaveBeenCalled();
  expect(host.querySelectorAll("[data-result]")).toHaveLength(2);
  expect(host.querySelector('[data-result="10"]')).toBeNull();
  expect(host.textContent?.match(/Missing 1 part: 3/g)).toHaveLength(1);
  await act(async () => checkbox().click());
  expect(changed).toHaveBeenLastCalledWith("files", ["1", "2", "4"]);
  await page([volume("8")]);
  expect(host.querySelector(".bulk-count")?.textContent).toBe("3 selected");
  await page(result.items);
  expect(checkbox().checked).toBe(true);
  await act(async () => checkbox().click());
  expect(changed).toHaveBeenLastCalledWith("files", []);
  const expand = host.querySelector<HTMLButtonElement>('[aria-label="Show archive parts for trip"]')!;
  await act(async () => expand.click());
  expect(expand.getAttribute("aria-expanded")).toBe("true");
  const fourth = [...host.querySelectorAll("button")].find(b => b.textContent === "trip.part4.rar")!;
  await act(async () => fourth.click());
  expect(preview).toHaveBeenCalledWith(volume("4"), archive.collapsed_archive!.members);
  await act(async () => expand.click());
  expect(host.contains(fourth)).toBe(false);
});

it("toggles every volume with Space or the threaded checkbox", async () => {
  vi.spyOn(client, "queryCatalog").mockResolvedValue({ meta, total_distinct: 0, next_cursor: null, items: [], hierarchy: [] });
  answer = () => nodes([], { kind: "files", total_distinct: 1, files: [{ ...archive, set_id: null, set_title: null, group_names: [] }] });
  const changed = vi.fn();
  await act(async () => root.render(<Browse onSelectionChange={changed} />));
  const row = host.querySelector<HTMLElement>('[role="treeitem"]')!;
  const space = () => act(async () => { row.dispatchEvent(new KeyboardEvent("keydown", { key: " ", bubbles: true, cancelable: true })); });
  await space();
  expect(changed).toHaveBeenLastCalledWith("files", ["1", "2", "4"]);
  expect(row.getAttribute("aria-selected")).toBe("true");
  await act(async () => row.querySelector("input")!.click());
  expect(changed).toHaveBeenLastCalledWith("files", []);
  await space(); await space();
  expect(changed).toHaveBeenLastCalledWith("files", []);
  expect(row.textContent?.match(/Missing 1 part: 3/g)).toHaveLength(1);
});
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
