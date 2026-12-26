import { act, useState, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ApiClient } from "../api";
import { buildDefaultQueryAst, type FileRowDto, type GroupHeadingDto, type Presentation, type QueryResponse, type ThreadGroupKey, type ThreadNodesResponse } from "../contracts";
import type { BrowseQuery } from "./BrowseQueryControls";
import { BrowseView, useBrowsePage } from "./BrowseView";
import { filesOfBranch, headingMarks, type KnownGroups } from "./groupSelection";

const meta = { semantic_version: 1, catalog_revision: 17, policy_generation: 4 };
const file = (id: number): FileRowDto => ({ file_id: String(id), display_filename: `${id}.jpg`, content_type: "photos", extension: "jpg", normalized_sender: "Ann",
  normalized_subject: `${id}.jpg`, post_date_utc: 100, known_bytes: 1200, completeness: "structurally_complete", availability: "available" });
const heading = (path: string[], at: number, file_count: number, more: Partial<GroupHeadingDto> = {}): GroupHeadingDto => ({ path, at, file_count, key: "subject_pattern",
  value: path.at(-1)!, set_id: null, label: path.at(-1)!, single: false, total_known_bytes: 0, latest_post_date_utc: 100, predicate: null, closed: false, continued: false, ...more });
const list = (ids: number[], headings: GroupHeadingDto[]): QueryResponse =>
  ({ meta, items: ids.map(file), headings, next_cursor: null, total_distinct: 900, total_groups: 2, hierarchy: [] });
const query: BrowseQuery = { ast: { ...buildDefaultQueryAst("photos"), page_size: 100 }, phrase: "", branch: null, levels: [{ key: "subject_pattern", sort_by: "latest_date", direction: "desc" }] };

let client: ApiClient, host: HTMLDivElement, root: Root;
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  client = new ApiClient();
  vi.spyOn(client, "getFileStatuses").mockResolvedValue({ files: [] });
  host = document.body.appendChild(document.createElement("div")); root = createRoot(host);
});
afterEach(() => { act(() => root.unmount()); host.remove(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });
const render = (view: ReactNode) => act(async () => root.render(view));
const labelled = <T extends HTMLElement>(name: string) => host.querySelector<T>(`[aria-label="${name}"]`)!;
const click = (name: string, more: MouseEventInit = {}) => act(async () => { labelled(name).dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, ...more })); });
const box = (name: string) => { const input = labelled<HTMLInputElement>(name); return input.indeterminate ? "some" : input.checked ? "all" : "none"; };
const count = () => host.querySelector(".bulk-count")?.textContent ?? "0 selected";
const status = vi.fn();
function Browse({ view = "details" }: { view?: Presentation }) {
  const [now, setQuery] = useState(query);
  const page = useBrowsePage(client, now, vi.fn(), true, view !== "threaded");
  const nothing = vi.fn();
  return <BrowseView client={client} query={now} page={page} onQueryChange={setQuery} presentation={view} onPresentationChange={nothing} groups={[]} providerCount={1}
    showFileTypeIcons inspectorOpen={false} onToggleInspector={nothing} onSaveSearch={nothing} onActiveItem={nothing} onInspect={nothing} onInspectSet={nothing} onPreview={nothing}
    onRefresh={page.retry} onStatus={status} onFollowGroup={nothing} onProviders={nothing} onImportNzb={nothing} onExportNzb={nothing} threadLevels={levels} />;
}
const levels = (["sender", "extension"] as ThreadGroupKey[]).map(key => ({ key, sort_by: "count" as const, direction: "desc" as const }));

it("selects a group from its heading, and shows how much of it is selected", async () => {
  vi.spyOn(client, "queryGrouped").mockResolvedValue(list([1, 2, 3], [heading(["a"], 0, 2), heading(["b"], 2, 1)]));
  const read = vi.spyOn(client, "queryGroupedFiles");
  await render(<Browse />);
  await click("Select group a");
  expect([count(), box("Select group a"), box("Select group b"), box("Select all shown")]).toEqual(["2 selected", "all", "none", "some"]);
  await click("Select file 1.jpg");
  expect([count(), box("Select group a")]).toEqual(["1 selected", "some"]);
  await click("Select group a");
  expect([count(), box("Select group a")]).toEqual(["2 selected", "all"]);
  await click("Select group a");
  expect([count(), box("Select group a")]).toEqual(["0 selected", "none"]);
  // The list held every file, so the server was not asked.
  expect(read).not.toHaveBeenCalled();
  // Ctrl+click selects a group as it does a file, and leaves it open.
  await click("Close group b", { ctrlKey: true });
  expect([count(), box("Select group b")]).toEqual(["1 selected", "all"]);
  expect(labelled("Close group b")).not.toBeNull();
});

it("asks the server for the files that the list does not show, also of a closed group", async () => {
  vi.spyOn(client, "queryGrouped").mockResolvedValue(list([1, 2], [heading(["a"], 0, 5), heading(["b"], 2, 3, { closed: true })]));
  const read = vi.spyOn(client, "queryGroupedFiles").mockResolvedValueOnce(["1", "2", "3", "4", "5"]).mockResolvedValueOnce(["6", "7", "8"]).mockRejectedValueOnce(new Error("a group of more than 100000 files is too large for this"));
  await render(<Browse />);
  await click("Select group a");
  // The files with one value need no list of all groups.
  expect(read.mock.lastCall?.slice(1)).toEqual([expect.objectContaining({ levels: [], within: [{ key: "subject_pattern", value: "a", set_id: null }] }), []]);
  await click("Select group b");
  expect([count(), box("Select group a"), box("Select group b")]).toEqual(["8 selected", "all", "all"]);
  await click("Select file 2.jpg");
  expect([count(), box("Select group a"), box("Select group b")]).toEqual(["7 selected", "some", "all"]);
  await click("Select group a");
  expect(status).toHaveBeenLastCalledWith("a group of more than 100000 files is too large for this");
  expect(count()).toBe("7 selected");
});

it("works out the marks of groups inside groups", () => {
  const nested = list([1, 2, 3], [heading(["a"], 0, 6), heading(["a", "x"], 0, 2), heading(["a", "y"], 2, 1), heading(["a", "z"], 3, 3, { closed: true })]);
  const marks = (ids: number[], known: KnownGroups = new Map()) => [...headingMarks(nested, new Set(ids.map(String)), known).entries()].map(([key, mark]) => JSON.parse(key).at(-1) + ":" + mark).sort().join(" ");
  expect(marks([])).toBe("a:none x:none y:none z:none");
  expect(marks([1, 2])).toBe("a:some x:all y:none z:none");
  const z = ["4", "5", "6"], all = ["1", "2", "3", ...z];
  expect(marks([1, 2, 3, 4, 5, 6], new Map([['["a","z"]', z]]))).toBe("a:all x:all y:all z:all");
  expect(marks([1, 2, 3, 4, 5, 6], new Map([['["a"]', all]]))).toBe("a:all x:all y:all z:all");
  // The file that is missing is in the list, so the closed group holds the others.
  expect(marks([1, 2, 4, 5, 6], new Map([['["a"]', all]]))).toBe("a:some x:all y:none z:all");
  expect(marks([1, 2, 3, 4], new Map([['["a"]', all]]))).toBe("a:some x:all y:all z:some");
  // A crawl added a file after the group was selected.
  expect(marks([1, 2, 3, 4, 5], new Map([['["a"]', all.slice(0, 5)]]))).toBe("a:some x:all y:all z:some");
});

const branch = (key: ThreadGroupKey, value: string, file_count: number) => ({ key, value, label: value, set_id: null, file_count, total_known_bytes: 0, unknown_size_count: 0, latest_post_date_utc: null, predicate: null });
const nodes = (extra: Partial<ThreadNodesResponse>): ThreadNodesResponse => ({ kind: "branches", meta, files: [], branches: [], total_distinct: 1, next_cursor: null, ...extra });
it("selects a branch of the threaded view with everything below it", async () => {
  vi.spyOn(client, "queryCatalog").mockResolvedValue(list([1], []));
  vi.spyOn(client, "queryThreadNodes").mockImplementation(async ({ path }) => path.length === 0 ? nodes({ branches: [branch("sender", "ann", 3), branch("sender", "bob", 9)] })
    : path.length === 1 ? nodes({ branches: [branch("extension", "jpg", 2), branch("extension", "png", 1)] })
    : nodes({ kind: "files", files: [1, 2].map(id => ({ ...file(id), set_id: null, set_title: null, group_names: [] })) }));
  const read = vi.spyOn(client, "queryGroupedFiles").mockImplementation(async (_, { within }) => within.length > 1 ? ["3"] : ["1", "2", "3"]);
  await render(<Browse view="threaded" />);
  await click("Select group ann");
  expect(read.mock.lastCall?.[1]).toMatchObject({ levels: [], within: [{ key: "sender", value: "ann", set_id: null }] });
  expect([count(), box("Select group ann"), box("Select group bob")]).toEqual(["3 selected", "all", "none"]);
  await click("Expand ann");
  expect([box("Select group jpg"), box("Select group png")]).toEqual(["all", "all"]);
  // Clearing one branch says nothing about its neighbour.
  await click("Select group png");
  expect([count(), box("Select group ann"), box("Select group jpg"), box("Select group png")]).toEqual(["2 selected", "some", "all", "none"]);
  await click("Select group png");
  await click("Expand jpg");
  await click("Select 2.jpg");
  expect([count(), box("Select group ann"), box("Select group jpg")]).toEqual(["2 selected", "some", "some"]);
  // Every file of this branch is loaded.
  await click("Select group jpg");
  expect([count(), box("Select group ann"), box("Select group jpg")]).toEqual(["3 selected", "all", "all"]);
  const row = host.querySelector<HTMLElement>('[role="treeitem"][aria-label="ann"]')!;
  await act(async () => { row.focus(); row.dispatchEvent(new KeyboardEvent("keydown", { key: " ", bubbles: true })); });
  expect([count(), box("Select group ann")]).toEqual(["0 selected", "none"]);
});

it("reads a branch over all file types one type at a time", async () => {
  const read = vi.spyOn(client, "queryGroupedFiles").mockImplementation(async ({ ast }) => ast.content_type === "photos" ? ["1", "2"] : ast.content_type === "videos" ? ["3"] : []);
  const sender = { key: "sender" as const, value: "ann", set_id: null };
  expect(await filesOfBranch(client, query, null, [sender])).toEqual(["1", "2", "3"]);
  expect(read).toHaveBeenCalledTimes(4);
  expect(await filesOfBranch(client, query, null, [{ key: "content_type", value: "videos", set_id: null }, sender])).toEqual(["3"]);
  expect(read).toHaveBeenCalledTimes(5);
});
