import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ApiClient } from "../api";
import { branchForBucket, buildDefaultQueryAst, DEFAULT_THREAD_LEVELS, type FacetBucketDto, type FileRowDto,
  type PolicyRuleDto, type ThreadGroupKey, type ThreadLevelSpec, type ThreadNodesResponse } from "../contracts";
import { ContentTabs, type BrowseQuery } from "./BrowseQueryControls";
import { BrowseView, type BrowseViewProps } from "./BrowseView";
import { CategoryFacetsPanel } from "./CategoryFacetsPanel";
import { GroupSort } from "./GroupSort";
import { GROUP_LABELS, levelFor, levelInstead } from "./grouping";
import { RulesReviewView } from "./RulesReviewView";
import { ThreadedBrowseView } from "./ThreadedBrowseView";

const meta = { semantic_version: 1, catalog_revision: 17, policy_generation: 4 };
const query: BrowseQuery = { ast: buildDefaultQueryAst("archives"), phrase: "", branch: null };
const file: FileRowDto = { file_id: "5", display_filename: "sample.zip", content_type: "archives",
  extension: "zip", normalized_sender: "alice", normalized_subject: null, post_date_utc: 100,
  known_bytes: 1200, completeness: "structurally_complete", availability: "available" };
// The client keeps the trees that were read, so each test has its own.
let client = new ApiClient();
let host: HTMLDivElement;
let root: Root;
beforeEach(() => {
  client = new ApiClient();
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  // jsdom has no modal dialogs.
  HTMLDialogElement.prototype.showModal ??= function () { this.open = true; };
  HTMLDialogElement.prototype.close ??= function () { this.open = false; };
  host = document.body.appendChild(document.createElement("div")); root = createRoot(host);
});
afterEach(() => { act(() => root.unmount()); host.remove(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });
async function render(view: ReactNode) { await act(async () => root.render(view)); }
function button(name: string, parent: ParentNode = host) {
  const node = Array.from(parent.querySelectorAll("button")).find(b => b.textContent?.trim() === name || b.getAttribute("aria-label") === name);
  if (!node) throw new Error("Missing button " + name);
  return node;
}
async function click(name: string, parent: ParentNode = host) { await act(async () => button(name, parent).click()); }
async function check(name: string) {
  const node = Array.from(host.querySelectorAll<HTMLInputElement>('input[type="checkbox"]')).find(input =>
    input.getAttribute("aria-label") === name || input.closest("label")?.textContent?.trim() === name);
  if (!node) throw new Error("Missing checkbox " + name);
  await act(async () => node.click());
}
async function key(node: HTMLElement, key: string, altKey = false) {
  await act(async () => node.dispatchEvent(new KeyboardEvent("keydown", { key, altKey, bubbles: true, cancelable: true })));
}
async function field(name: string, value: string) {
  const label = Array.from(host.querySelectorAll("label")).find(l => l.firstChild?.textContent?.trim() === name);
  const input = host.querySelector(`select[aria-label="${name}"]`) ?? label?.control;
  if (!(input instanceof HTMLInputElement || input instanceof HTMLSelectElement)) throw new Error("Missing field " + name);
  await act(async () => {
    Object.getOwnPropertyDescriptor(Object.getPrototypeOf(input), "value")!.set!.call(input, value);
    input.dispatchEvent(new Event(input instanceof HTMLSelectElement ? "change" : "input", { bubbles: true }));
  });
}

it("renders supplied live counts including zero and omits unknown counts", async () => {
  await render(<ContentTabs value="photos" onChange={vi.fn()} counts={{ photos: 1234, archives: 0 }} />);
  expect(host.querySelector("#tab-photos .tab-count.item-count")?.textContent).toBe((1234).toLocaleString());
  expect(host.querySelector("#tab-archives .item-count")?.textContent).toBe("0");
  expect(host.querySelector("#tab-videos .item-count")).toBeNull();
});

function bucket(value: string): FacetBucketDto {
  return { value, label: value, file_count: 3, total_known_bytes: 2000, unknown_size_count: 1, predicate: branchForBucket("extension", value) };
}
const buckets = [bucket("zip"), bucket("par2")];
const predicates = buckets.map(b => b.predicate!);
async function facets() {
  const onRefresh = vi.fn(), onQueryChange = vi.fn();
  const queryFacets = vi.spyOn(client, "queryFacets").mockImplementation(async ({ dimensions }) => ({
    meta, total_matching: 6, facets: [{ dimension: dimensions[0], buckets }],
  }));
  const q: BrowseQuery = { ...query, phrase: "sample", branch: branchForBucket("sender", "alice"), ast: {
    ...query.ast, projection: "sets", hide_known_incomplete: true, scope: { scope: "group", value: "9" },
    member_selector: branchForBucket("availability", "available"),
  } };
  const props = { client, query: q, onRefresh, onQueryChange };
  await render(<CategoryFacetsPanel {...props} open={false} />);
  expect(queryFacets).not.toHaveBeenCalled();
  await render(<CategoryFacetsPanel {...props} open />);
  expect(queryFacets).toHaveBeenLastCalledWith(expect.objectContaining({ dimensions: ["sender"], content_type: "archives", sort_by: "count", ascending: false, limit: 100 }), expect.any(AbortSignal));
  await field("Category dimension", "extension");
  expect(queryFacets).toHaveBeenLastCalledWith(expect.objectContaining({ dimensions: ["extension"], content_type: "archives",
    search_phrase: "sample", scope: q.ast.scope, hide_known_incomplete: true, member_selector: { node: "and", value: [q.ast.member_selector, q.branch] } }), expect.any(AbortSignal));
  await check("Select zip"); await check("Select par2");
  return { onRefresh, onQueryChange, queryFacets, q };
}

it("filters a union in Sets and undoes every created hide rule", async () => {
  const { onRefresh, onQueryChange, q } = await facets();
  const apply = vi.spyOn(client, "applyCategoryPolicy").mockResolvedValue({ rule_ids: ["8", "9223372036854775806"], affected_files: 6, meta });
  const remove = vi.spyOn(client, "undoCategoryPolicy").mockResolvedValue({ deleted: 2, meta });
  await click("Filter selected");
  expect(onQueryChange).toHaveBeenCalledWith({ ...q, branch: { node: "or", value: predicates } });
  await click("Hide zip, par2");
  expect(apply).toHaveBeenCalledWith({ action: "hide", predicates, mode: "per_category", label: "zip, par2" });
  await click("Undo");
  expect(remove).toHaveBeenCalledExactlyOnceWith(["8", "9223372036854775806"]);
  expect(onRefresh).toHaveBeenCalledTimes(2);
});

it("shows what a block covers, and deletes downloads only when that is ticked and confirmed", async () => {
  const { onRefresh } = await facets();
  const plan = vi.spyOn(client, "planCategoryPolicy").mockResolvedValue({ affected_files: 3, local_copies_count: 2, local_copies_bytes: 2000, protected_copies: 1 });
  const apply = vi.spyOn(client, "applyCategoryPolicy").mockResolvedValue({ rule_ids: ["4", "5"], affected_files: 3, deleted_copies: 1, kept_copies: 1, meta });
  await click("Block zip, par2");
  expect(plan).toHaveBeenCalledExactlyOnceWith({ action: "block", predicates }, expect.any(AbortSignal));
  expect(Array.from(host.querySelectorAll("dialog dd"), d => d.textContent)).toEqual(["3", "2 (2 KB)"]);
  expect(host.querySelector<HTMLInputElement>("dialog input")?.checked).toBe(false);
  await click("Cancel");
  await click("Block zip, par2"); await click("Block");
  expect(apply).toHaveBeenLastCalledWith({ action: "block", predicates, mode: "per_category", delete_local_copies: false, label: "zip, par2" });
  expect(onRefresh).toHaveBeenCalledOnce();

  await check("Select zip"); await check("Select par2");
  await click("Block zip, par2"); await check("Also delete downloaded files on disk");
  await click("Block and delete downloads");
  expect(host.textContent).toContain("Delete 2 downloaded copies (2 KB) from disk? They cannot be brought back.");
  expect(apply).toHaveBeenCalledOnce();
  await click("Confirm Block and delete downloads");
  expect(apply).toHaveBeenLastCalledWith({ action: "block", predicates, mode: "per_category", delete_local_copies: true, label: "zip, par2" });
  expect(host.textContent).toContain("Deleted the downloads of 1 file, and kept those of 1");
});

it("begins with the setting for blocked files, and keeps downloads when that is unticked", async () => {
  await facets();
  vi.spyOn(client, "listAutomationSwitches").mockResolvedValue({ switches: [{ switch_key: "auto_delete_on_block", enabled: true, updated_at_utc: 1 }] });
  vi.spyOn(client, "planCategoryPolicy").mockResolvedValue({ affected_files: 3, local_copies_count: 2, local_copies_bytes: 2000, protected_copies: 0 });
  const apply = vi.spyOn(client, "applyCategoryPolicy").mockResolvedValue({ rule_ids: ["4"], affected_files: 3, meta });
  await click("Block zip, par2");
  expect(host.querySelector<HTMLInputElement>("dialog input")?.checked).toBe(true);
  expect(host.textContent).toContain("Block and delete downloads");
  await check("Also delete downloaded files on disk"); await click("Block");
  expect(apply).toHaveBeenLastCalledWith({ action: "block", predicates, mode: "per_category", delete_local_copies: false, label: "zip, par2" });
});

it("replans category deletion when options change and executes only the reviewed plan", async () => {
  const { onRefresh, queryFacets, q } = await facets();
  const plan = vi.spyOn(client, "planCategoryDelete").mockImplementation(async req => ({
    matching_files: 5, eligible_files: req.include_protected ? 5 : 4, skipped_protected_files: req.include_protected ? 0 : 1,
    local_copies_count: 2, local_copies_bytes: 2000, affected_sets: 3,
  }));
  const execute = vi.spyOn(client, "executeCategoryDelete").mockResolvedValue({ deleted_files: 5, deleted_articles: 9, deleted_sets: 1, skipped_protected_files: 0, meta });
  await click("Delete zip, par2");
  expect(Array.from(host.querySelectorAll("dialog dd"), d => d.textContent)).toEqual(["4", "5", "1", "2 (2 KB)", "3"]);
  await click("Delete files");
  await check("Include protected files"); await check("Also delete downloaded files on disk");
  const expected = { content_type: "archives", scope: q.ast.scope, predicates, include_protected: true, delete_local_copies: true };
  expect(plan).toHaveBeenLastCalledWith(expected, expect.any(AbortSignal));
  await click("Delete files");
  expect(execute).not.toHaveBeenCalled();
  await click("Confirm Delete files");
  expect(execute).toHaveBeenCalledWith({ ...expected, confirmed: true, label: "zip, par2" });
  expect(host.querySelector("dialog")).toBeNull();
  expect(onRefresh).toHaveBeenCalledOnce();
  expect(queryFacets).toHaveBeenCalledTimes(3);
});

function branches(key: ThreadGroupKey, value: string): ThreadNodesResponse {
  return { kind: "branches", meta, files: [], branches: [{ ...bucket(value), key, set_id: null, latest_post_date_utc: null }],
    total_distinct: 1, next_cursor: null };
}
const leaves: ThreadNodesResponse = { kind: "files", meta, branches: [], files: [{ ...file, group_names: [], set_id: null, set_title: null }], total_distinct: 1, next_cursor: null };
const threadProps = () => ({ client, query, selected: new Set<string>(), known: new Map(), onSelectBranch: vi.fn(), onToggle: vi.fn(), onPreview: vi.fn(), onInspect: vi.fn(),
  onInspectSet: vi.fn(), onRefresh: vi.fn(), onThreadLevelsChange: vi.fn() });
const items = () => Array.from(host.querySelectorAll<HTMLElement>('[role="treeitem"]'));

it("mounts photo loaders only with threaded thumbnails enabled and remembers the choice", async () => {
  const pref = "bindiggity.threadedThumbnails";
  localStorage.removeItem(pref);
  const url = vi.spyOn(client, "thumbnailUrl");
  Object.defineProperty(client, "streamThumbnails", { value: undefined });
  const props = threadProps();
  const photos: ThreadNodesResponse = { ...leaves, files: [{ ...leaves.files[0], content_type: "photos", display_filename: "trip.jpg" }] };
  vi.spyOn(client, "queryThreadNodes").mockImplementation(async req => req.path.length ? photos : branches("sender", "alice"));
  const view = <ThreadedBrowseView {...props} threadLevels={DEFAULT_THREAD_LEVELS.slice(1, 2)} />;
  await render(view);
  await key(items()[0], "ArrowRight");
  expect(host.querySelector(".thread-line img.photo-thumbnail")).toBeTruthy();
  expect(url).toHaveBeenCalled();
  await check("Thumbnails");
  expect(host.querySelector(".thread-line :is(img,.media-tile,.thumbnail-placeholder)")).toBeNull();
  url.mockClear();
  await render(null);
  await render(view);
  if (items().length === 1) await key(items()[0], "ArrowRight");
  expect(items()).toHaveLength(2);
  expect(localStorage.getItem(pref)).toBe("false");
  expect(host.querySelector(".thread-line :is(img,.media-tile,.thumbnail-placeholder)")).toBeNull();
  expect(url).not.toHaveBeenCalled();
  await check("Thumbnails");
  expect(host.querySelector(".thread-line img.photo-thumbnail")).toBeTruthy();
  expect(url).toHaveBeenCalled();
  localStorage.removeItem(pref);
});

it("records the selected branch depth and uses the immediate parent for leaves", async () => {
  const props = { ...threadProps(), onLeafOrigin: vi.fn() };
  const levels: ThreadLevelSpec[] = (["sender", "subject_pattern", "set_number"] as const).map(key => ({ key, sort_by: "count", direction: "desc" }));
  vi.spyOn(client, "queryThreadNodes").mockImplementation(async req => {
    const n = req.path.length;
    return n === 3 ? leaves : branches(levels[n].key, ["Alice", "Trip", "Set 4"][n]);
  });
  await render(<ThreadedBrowseView {...props} threadLevels={levels} />);
  for (const [at, label] of ["Alice", "Trip", "Set 4"].entries()) {
    await key(items()[at], " ");
    expect(props.onSelectBranch.mock.lastCall?.[4]).toEqual({ at, label });
    await key(items()[at], "ArrowRight");
  }
  await key(items()[3], " ");
  expect(props.onLeafOrigin).toHaveBeenCalledWith("5", { at: 2, label: "Set 4" });
});

it("hides, blocks and deletes any level of the tree", async () => {
  const props = { ...threadProps(), onUndoNotice: vi.fn(), onStatus: vi.fn(), query: { ...query, phrase: "sample" } };
  const alice = branchForBucket("sender", "alice")!;
  const node = (key: ThreadGroupKey, value: string, change: object) => {
    const page = branches(key, value);
    Object.assign(page.branches[0], change);
    return page;
  };
  vi.spyOn(client, "queryThreadNodes").mockImplementation(async req => [() => node("sender", "alice", { predicate: alice }),
    () => node("subject_pattern", "harbour view", { predicate: null }), () => node("extension", "", { value: null, label: "Unknown", predicate: null })][req.path.length]());
  await render(<ThreadedBrowseView {...props} threadLevels={(["sender", "subject_pattern", "extension"] as const).map(key => ({ ...DEFAULT_THREAD_LEVELS[0], key }))} />);
  await key(items()[0], "ArrowRight"); await key(items()[1], "ArrowRight");
  const path = [{ key: "sender", value: "alice", set_id: null }, { key: "subject_pattern", value: "harbour view", set_id: null }, { key: "extension", value: null, set_id: null }];
  const apply = vi.spyOn(client, "applyCategoryPolicy").mockResolvedValue({ rule_ids: ["4"], affected_files: 3, meta });
  const archives = branchForBucket("content_type", "archives");

  await click("Hide harbour view", items()[1]);
  const [{ predicates: made }] = apply.mock.lastCall!;
  expect(made).toEqual([{ node: "and", value: [{ node: "and", value: [alice, expect.objectContaining({ node: "leaf" })] }, archives] }]);
  // No filter can name files without an extension, so the rule lists them.
  const list = vi.spyOn(client, "queryGroupedFiles").mockResolvedValue(["5", "6"]);
  await click("Hide Unknown", items()[2]);
  expect(list).toHaveBeenCalledWith(expect.objectContaining({ search_phrase: "sample" }), expect.objectContaining({ within: path }), []);
  expect(apply).toHaveBeenLastCalledWith({ action: "hide", predicates: [], file_ids: ["5", "6"], mode: "per_category", label: "Unknown" });

  // The deletion covers what the list shows, and does not wait until that is counted.
  vi.spyOn(client, "planCategoryDelete").mockReturnValue(new Promise(() => {}));
  const execute = vi.spyOn(client, "executeCategoryDelete").mockResolvedValue({ deleted_files: 3, deleted_articles: 9, deleted_sets: 1, skipped_protected_files: 0, meta });
  await click("Delete harbour view", items()[1]);
  expect(host.querySelector("dialog")?.textContent).not.toContain("Block sender");
  await click("Cancel");
  await click("Delete alice", items()[0]); await check("Block sender"); await click("Delete files");
  expect(host.querySelector("dialog")?.textContent).toContain("Delete all matching files, about 3, before they are counted? Files that are protected or downloaded are kept.");
  await click("Confirm Delete files");
  expect(execute).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ confirmed: true, predicates: [], within: path.slice(0, 1), search_phrase: "sample",
    include_protected: false, delete_local_copies: false, block_predicates: [alice] }));
  expect(props.onStatus).toHaveBeenLastCalledWith("Deleted 3 files and blocked alice.");
});

it("lazily expands multiple levels, navigates to leaves and reuses cached children", async () => {
  const props = threadProps();
  const read = vi.spyOn(client, "queryThreadNodes").mockImplementation(async req => req.path.length === 0 ?
    branches("group_name", "alt.samples") : req.path.length === 1 ? branches("sender", "alice") : leaves);
  await render(<ThreadedBrowseView {...props} threadLevels={DEFAULT_THREAD_LEVELS.slice(0, 2)} />);
  const [group] = items(); act(() => group.focus());
  expect(read).toHaveBeenCalledTimes(1);
  await key(group, "ArrowRight");
  const sender = items()[1];
  expect(read.mock.lastCall?.[0].path).toEqual([{ key: "group_name", value: "alt.samples", set_id: null }]);
  await key(group, "ArrowRight"); expect(document.activeElement).toBe(sender);
  await key(sender, "Enter");
  expect(read.mock.lastCall?.[0].path.map(s => s.value)).toEqual(["alt.samples", "alice"]);
  await key(sender, "ArrowDown"); const leaf = items()[2];
  expect(document.activeElement).toBe(leaf);
  await key(leaf, " "); await key(leaf, "Enter");
  expect(props.onToggle).toHaveBeenCalledWith("5"); expect(props.onPreview).toHaveBeenCalledWith(leaves.files[0], leaves.files);
  await key(leaf, "ArrowLeft"); expect(document.activeElement).toBe(sender);
  await key(sender, "ArrowLeft"); expect(sender.getAttribute("aria-expanded")).toBe("false");
  await key(sender, "ArrowRight"); expect(items()).toHaveLength(3); expect(read).toHaveBeenCalledTimes(3);
});

it("requeries the ordered pipeline using move buttons, Alt+arrows and the all-types toggle", async () => {
  const props = threadProps();
  const read = vi.spyOn(client, "queryThreadNodes").mockResolvedValue(branches("group_name", "alt.samples"));
  await render(<ThreadedBrowseView {...props} />);
  await click("Move Group down");
  const expected = ["sender", "group_name", "release_set", "extension"];
  expect(props.onThreadLevelsChange.mock.lastCall?.[0].map((l: { key: string }) => l.key)).toEqual(expected);
  expect(read.mock.lastCall?.[0].levels.map(l => l.key)).toEqual(expected);
  await click("Move Group up");
  await vi.waitFor(() => expect(read.mock.lastCall?.[0].levels).toEqual(DEFAULT_THREAD_LEVELS));
  host.querySelector('.level-editor')!.removeAttribute('popover'); // jsdom keeps closed popovers hidden and unfocusable.
  const pill = host.querySelector<HTMLElement>('[aria-label="Group level"]')!;
  act(() => pill.focus()); await key(pill, "ArrowDown", true);
  expect(document.activeElement).toBe(pill);
  await vi.waitFor(() => expect(read.mock.lastCall?.[0].levels.map(l => l.key)).toEqual(expected));
  await check("Include all file types");
  expect(read.mock.lastCall?.[0]).toMatchObject({ path: [], content_type: null });
});

it("discards child pages from a newer publication and restarts at the root", async () => {
  const read = vi.spyOn(client, "queryThreadNodes").mockResolvedValueOnce(branches("group_name", "old"))
    .mockResolvedValueOnce({ ...branches("sender", "stale child"), meta: { ...meta, policy_generation: 5 } })
    .mockResolvedValueOnce({ ...branches("group_name", "current"), meta: { ...meta, policy_generation: 5 } });
  await render(<ThreadedBrowseView {...threadProps()} />);
  await click("Expand old");
  expect(items().map(el => el.getAttribute("aria-label"))).toEqual(["current"]);
  expect(read.mock.calls.map(([r]) => r.path.length)).toEqual([0, 1, 0]);
});

it("keeps the tree and what is open in it when a filter is used and cleared", async () => {
  let answer: (() => void) | undefined;
  const read = vi.spyOn(client, "queryThreadNodes").mockImplementation(async request => {
    const filtered = !!request.search_phrase;
    if (filtered && !request.path.length) await new Promise<void>(done => { answer = done; });
    return request.path.length ? { ...leaves, files: [{ ...leaves.files[0], display_filename: filtered ? "found.zip" : "sample.zip" }] } : branches("group_name", "alt.samples");
  });
  const props = { ...threadProps(), threadLevels: [DEFAULT_THREAD_LEVELS[0]] };
  const names = () => items().map(row => row.getAttribute("aria-label"));
  await render(<ThreadedBrowseView {...props} />);
  await click("Expand alt.samples");
  expect(names()).toEqual(["alt.samples", "sample.zip"]);

  await render(<ThreadedBrowseView {...props} query={{ ...props.query, phrase: "found" }} />);
  // The rows from before stay in view, but nothing can act on them.
  expect(names()).toEqual(["alt.samples", "sample.zip"]);
  expect(host.querySelector('[role="tree"]')!.hasAttribute("inert")).toBe(true);
  await act(async () => answer!());
  expect(names()).toEqual(["alt.samples", "found.zip"]);
  expect(host.querySelector('[role="tree"]')!.hasAttribute("inert")).toBe(false);

  read.mockImplementation(() => new Promise(() => {}));
  await render(<ThreadedBrowseView {...props} />);
  expect(names()).toEqual(["alt.samples", "sample.zip"]);
  expect(host.querySelector('[role="tree"]')!.hasAttribute("inert")).toBe(false);
});

it("appends a branch cursor page without replacing its siblings or refetching the root", async () => {
  const first = { ...leaves, total_distinct: 2, next_cursor: "17:4:1" };
  const second = { ...leaves, total_distinct: 2, files: [{ ...leaves.files[0], file_id: "6", display_filename: "second.zip" }] };
  const read = vi.spyOn(client, "queryThreadNodes").mockResolvedValueOnce(branches("group_name", "alt.samples"))
    .mockResolvedValueOnce(first).mockResolvedValueOnce(second);
  await render(<ThreadedBrowseView {...threadProps()} threadLevels={[DEFAULT_THREAD_LEVELS[0]]} />);
  await click("Expand alt.samples"); await click("Load more…");
  expect(read.mock.lastCall?.[0]).toMatchObject({ path: [{ key: "group_name", value: "alt.samples", set_id: null }], cursor: "17:4:1" });
  expect(items().map(row => row.getAttribute("aria-label"))).toEqual(["alt.samples", "sample.zip", "second.zip"]);
});

it("authors extension and content-type rules, displays summaries and confirms rule deletion", async () => {
  let rules: PolicyRuleDto[] = [];
  vi.spyOn(client, "listPolicies").mockImplementation(async () => ({ rules, exceptions: [] }));
  const create = vi.spyOn(client, "createPolicy").mockImplementation(async payload => {
    const rule: PolicyRuleDto = { rule_id: rules.length + 1, rule_revision: 1, axis: payload.axis, target_kind: payload.target_kind,
      predicate_json: payload.predicate_json ?? null, target_id: null, enabled: true };
    rules = [...rules, rule]; return { rule, meta };
  });
  const remove = vi.spyOn(client, "deletePolicy").mockImplementation(async id => { rules = rules.filter(r => r.rule_id !== id); return { deleted: true }; });
  await render(<RulesReviewView client={client} onChanged={vi.fn()} onUndoNotice={vi.fn()}
    hidden={{ data: { files: [] }, error: "", refresh: vi.fn(), setData: vi.fn() }} />);
  await click("New rule"); await click("Extension", host.querySelector(".rule-palette")!); await act(async () => {
    const input = host.querySelector<HTMLInputElement>('input[aria-label="Extension is"]')!;
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, "par2"); input.dispatchEvent(new Event("input", { bubbles: true }));
  }); await click("Create rule");
  await click("New rule"); await click("Type"); await click("Archives"); await act(async () => host.querySelector<HTMLInputElement>('input[value="block"]')!.click()); await click("Create rule");
  expect(create.mock.calls.map(([p]) => [p.axis, JSON.parse(p.predicate_json!)])).toEqual([
    ["hide", branchForBucket("extension", "par2")], ["block", branchForBucket("content_type", "archives")],
  ]);
  const cards = host.querySelectorAll(".rule-card");
  expect(cards[0].textContent).toContain("Hide files whose extension is “par2”");
  expect(cards[1].textContent).toContain("Block files whose type is archives");
  await click("Delete rule 1", cards[0]); expect(remove).not.toHaveBeenCalled();
  await click("Confirm Delete", cards[0]); expect(remove).toHaveBeenCalledWith(1);
  expect(host.querySelectorAll(".rule-card")).toHaveLength(1);
});

it("keeps singleton and set identities distinct and confirms a frozen local-copy deletion", async () => {
  const onRefresh = vi.fn();
  const freeze = vi.spyOn(client, "createSelection").mockResolvedValue({ manifest_id: "13", digest_hex: "abc", meta,
    known_bytes: 1200, unknown_size_count: 0, excluded_blocked_count: 0, excluded_hidden_count: 0 });
  freeze.mockResolvedValueOnce({ manifest_id: "12", digest_hex: "abc", meta,
    known_bytes: 0, unknown_size_count: 0, excluded_blocked_count: 1, excluded_hidden_count: 0 });
  const execute = vi.spyOn(client, "executeSelectionManifest").mockResolvedValue({ manifest_id: "13", changed: 1, meta });
  const props: BrowseViewProps = { client, query: { ...query, ast: { ...query.ast, projection: "sets" } },
    page: { result: { meta, total_distinct: 2, next_cursor: null, hierarchy: [], items: [{ ...file, is_singleton: true },
      { set_id: "5", title: "Archive set", content_type: "archives", set_tag: null, eligible_count: 2, matching_count: 2, total_authorized_count: 2 }] },
      loading: false, error: null, previous: null, next: null, retry: vi.fn() }, onRefresh,
    presentation: "grid", onPresentationChange: vi.fn(), onQueryChange: vi.fn(),
    groups: [], providerCount: 1, showFileTypeIcons: true, inspectorOpen: false, onToggleInspector: vi.fn(), onSaveSearch: vi.fn(),
    onActiveItem: vi.fn(), onInspect: vi.fn(), onInspectSet: vi.fn(), onPreview: vi.fn(), onStatus: vi.fn(),
    onFollowGroup: vi.fn(), onProviders: vi.fn(), onImportNzb: vi.fn(), onExportNzb: vi.fn() };
  await render(<BrowseView {...props} />);
  const [singleton, realSet] = host.querySelectorAll<HTMLElement>("[data-result]");
  act(() => singleton.focus()); await key(singleton, "ArrowRight"); expect(document.activeElement).toBe(realSet);
  await key(realSet, "ArrowLeft"); expect(document.activeElement).toBe(singleton);
  await check("Select file sample.zip");
  expect(host.querySelector<HTMLInputElement>('[aria-label="Select set Archive set"]')!.checked).toBe(false);
  await click("Delete downloaded copies…");
  expect(host.querySelector(".bulk-question")?.textContent).toContain("All of the files you selected are hidden or blocked.");
  expect(button("Delete copies").disabled).toBe(true);
  await click("Cancel"); await click("Delete downloaded copies…");
  expect(freeze).toHaveBeenCalledWith("delete_local_copy", ["5"]);
  expect(host.querySelector(".bulk-question")?.textContent).toContain("Delete the downloaded copies of 1 file?");
  expect(execute).not.toHaveBeenCalled();
  await click("Delete copies"); expect(execute).toHaveBeenCalledWith("13", { confirmed: true });
  expect(onRefresh).toHaveBeenCalledOnce(); expect(host.querySelector(".bulk-question")).toBeNull();
});

it("sorts groups at all levels or at one, and keeps that order when the attribute changes", async () => {
  const levels = DEFAULT_THREAD_LEVELS.slice(0, 2), onChange = vi.fn();
  const select = async (label: string, value: string) => {
    const input = Array.from(host.querySelectorAll("label")).find(l => l.firstChild?.textContent?.trim() === label)!.querySelector("select")!;
    await act(async () => { input.value = value; input.dispatchEvent(new Event("change", { bubbles: true })); });
    return onChange.mock.lastCall![0] as ThreadLevelSpec[];
  };
  await render(<GroupSort levels={levels} onChange={onChange} />);
  const all = await select("All levels", "most");
  expect(all.map(level => [level.key, level.sort_by, level.direction])).toEqual(levels.map(level => [level.key, "count", "desc"]));
  const one = await select(GROUP_LABELS[levels[1].key], "name_down");
  expect(one).toEqual([levels[0], { ...levels[1], sort_by: "label", direction: "desc" }]);
  expect(levelInstead(all[0], "extension")).toEqual({ key: "extension", sort_by: "count", direction: "desc" });
  expect(levelInstead(levelFor("group_name"), "sender")).toEqual(levelFor("sender"));
});

it("opens a single NZB as a job and polls the pending file page until it arrives", async () => {
  const rootPage = branches("extension", "nzb");
  rootPage.branches[0].file_count = 1;
  const read = vi.spyOn(client, "queryThreadNodes").mockResolvedValueOnce(rootPage)
    .mockResolvedValueOnce({ ...leaves, files: [], pending: true, job_id: "17" })
    .mockResolvedValueOnce({ ...leaves, files: [{ ...leaves.files[0], display_filename: "single.nzb" }] });
  await render(<ThreadedBrowseView {...threadProps()} threadLevels={[{ ...DEFAULT_THREAD_LEVELS[0], key: "extension" }]} />);
  await click("Expand nzb");
  await act(async () => { await new Promise(done => setTimeout(done, 500)); });
  expect(read.mock.calls.map(([r]) => r.opens)).toEqual([true, true, false]);
  expect(items().map(row => row.getAttribute("aria-label"))).toContain("single.nzb");
});
