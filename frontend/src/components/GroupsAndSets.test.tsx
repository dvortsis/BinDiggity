import { act, useState, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ApiClient } from "../api";
import { buildDefaultQueryAst, type FileRowDto, type GroupHeadingDto, type QueryResponse, type SetMemberDto } from "../contracts";
import type { BrowseQuery } from "./BrowseQueryControls";
import { BrowseView, useBrowsePage } from "./BrowseView";
import { mergeLive } from "./browseCatalog";
import { CategoryFacetsPanel } from "./CategoryFacetsPanel";
import { closeGroup, filesOfGroup, groupValueLabel } from "./grouping";
import { InspectorDrawer } from "./InspectorDrawer";
import { limitTo } from "./itemMenus";
import { UNLIMITED } from "./pageSize";
import { MY_SETS, SetDialog, suggestedName } from "./SetDialog";
import { watchInput } from "./WatchesPanel";

const meta = { semantic_version: 1, catalog_revision: 17, policy_generation: 4 };
const file = (id: number, subject_pattern = "garden party"): FileRowDto => ({ file_id: String(id), display_filename: `${id}.jpg`, content_type: "photos", extension: "jpg",
  normalized_sender: "Ann <ann@example.test>", normalized_subject: `${subject_pattern} - ${id}.jpg`, subject_pattern, post_date_utc: 100, known_bytes: 1200,
  completeness: "structurally_complete", availability: "available" });
const heading = (path: string[], at: number, file_count: number, more: Partial<GroupHeadingDto> = {}): GroupHeadingDto => ({ path, at, file_count,
  key: path.length > 1 ? "date_day" : "subject_pattern", value: path.at(-1)!.slice(1), set_id: null, label: path.at(-1)!.slice(1), single: false,
  total_known_bytes: 0, latest_post_date_utc: 100, predicate: null, closed: false, continued: false, ...more });
const list = (items: FileRowDto[], headings: GroupHeadingDto[], next_cursor: string | null = null): QueryResponse =>
  ({ meta, items, headings, next_cursor, total_distinct: 900, total_groups: 12, hierarchy: [] });
const query: BrowseQuery = { ast: { ...buildDefaultQueryAst("photos"), page_size: UNLIMITED }, phrase: "", branch: null,
  levels: [{ key: "subject_pattern", sort_by: "latest_date", direction: "desc" }] };

let client: ApiClient, host: HTMLDivElement, root: Root;
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  client = new ApiClient();
  vi.spyOn(client, "getFileStatuses").mockResolvedValue({ files: [] });
  host = document.body.appendChild(document.createElement("div")); root = createRoot(host);
});
afterEach(() => { act(() => root.unmount()); host.remove(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });
const render = (view: ReactNode) => act(async () => root.render(view));
const labelled = <T extends HTMLElement>(name: string) => {
  const found = host.querySelector<T>(`[aria-label="${name}"]`) ?? [...host.querySelectorAll<HTMLElement>("button")].find(b => b.textContent?.trim() === name) as T | undefined;
  if (!found) throw new Error("Missing " + name);
  return found;
};
const click = (name: string) => act(async () => labelled(name).click());
async function fill(input: HTMLElement, value: string) {
  await act(async () => {
    Object.getOwnPropertyDescriptor(Object.getPrototypeOf(input), "value")!.set!.call(input, value);
    input.dispatchEvent(new Event(input instanceof HTMLSelectElement ? "change" : "input", { bubbles: true }));
  });
}

function Browse({ start = query }: { start?: BrowseQuery }) {
  const [query, setQuery] = useState(start);
  const page = useBrowsePage(client, query, vi.fn());
  const nothing = vi.fn();
  return <BrowseView client={client} query={query} page={page} onQueryChange={setQuery} presentation="details" onPresentationChange={nothing}
    groups={[]} providerCount={1} showFileTypeIcons inspectorOpen={false} onToggleInspector={nothing}
    onSaveSearch={nothing} onActiveItem={nothing} onInspect={nothing} onInspectSet={nothing} onPreview={nothing} onRefresh={page.retry}
    onStatus={nothing} onFollowGroup={nothing} onProviders={nothing} onImportNzb={nothing} onExportNzb={nothing} />;
}
/** The table as it reads: headings by name, and files by ID. */
const shown = () => [...host.querySelectorAll(".results-table tbody tr")].map(row => row.getAttribute("data-result") ?? row.querySelector(".group-heading")!.textContent);

it("groups by two attributes on the server, with the counts of whole groups", async () => {
  vi.spyOn(client, "queryCatalog").mockResolvedValue(list([file(1)], []));
  const grouped = vi.spyOn(client, "queryGrouped").mockResolvedValue(list([file(1), file(2)], [
    heading(["=garden party"], 0, 400), heading(["=garden party", "=2026-12-24"], 0, 1), heading(["=garden party", "=2026-12-23"], 1, 399)]));
  await render(<Browse start={{ ...query, levels: [] }} />);
  expect(grouped).not.toHaveBeenCalled();
  await fill(labelled("Group by"), "subject_pattern");
  await fill(labelled("Then group by"), "date_day");
  expect(grouped.mock.lastCall?.[1]).toMatchObject({ within: [], closed: false, toggled: [],
    levels: [{ key: "subject_pattern", sort_by: "latest_date", direction: "desc" }, { key: "date_day", sort_by: "label", direction: "desc" }] });
  const day = (n: number) => groupValueLabel("date_day", "2026-12-" + n, "");
  expect(shown()).toEqual(["garden party400 files", day(24) + "1 file", "1", day(23) + "399 files", "2"]);
  expect(host.querySelector(".result-count")?.textContent).toContain("900 files in 12 groups");
  // The same attribute twice says nothing.
  expect([...labelled<HTMLSelectElement>("Then group by").options].map(o => o.value)).not.toContain("subject_pattern");
});

it("closes a group at once, and asks the server for the files of one that is opened", async () => {
  const headings = [heading(["=a"], 0, 2), heading(["=b"], 2, 1)];
  const grouped = vi.spyOn(client, "queryGrouped").mockResolvedValue(list([file(1), file(2), file(3)], headings));
  await render(<Browse />);
  await click("Close group a");
  expect(grouped).toHaveBeenCalledTimes(1);
  expect(shown()).toEqual(["a2 files", "b1 file", "3"]);
  await click("Open group a");
  expect(grouped).toHaveBeenCalledTimes(2);
  expect(grouped.mock.lastCall?.[1]).toMatchObject({ closed: false, toggled: [] });
  expect(shown()).toEqual(["a2 files", "1", "2", "b1 file", "3"]);
  grouped.mockResolvedValue(list([], headings.map(h => ({ ...h, at: 0, closed: true }))));
  await click("Close all groups");
  expect(grouped.mock.lastCall?.[1]).toMatchObject({ closed: true, toggled: [] });
  // A list with every group closed is not an empty one.
  expect(shown()).toEqual(["a2 files", "b1 file"]);
});

it("joins the parts of a grouped list without repeating the heading they share", async () => {
  vi.stubGlobal("innerHeight", 0);
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(() => ({ top: 1, bottom: 1 }) as DOMRect);
  const grouped = vi.spyOn(client, "queryGrouped").mockResolvedValueOnce(list([file(1), file(2)], [heading(["=a"], 0, 3)], "g1"))
    // The server lost the list meanwhile, and makes it again.
    .mockResolvedValueOnce({ ...list([], [], "g1"), pending: true })
    .mockResolvedValueOnce(list([file(3), file(4)], [heading(["=a"], 0, 3, { continued: true }), heading(["=b"], 1, 1)]));
  await render(<Browse />);
  await click("Load more");
  // It asks again after a moment.
  await act(() => vi.waitFor(() => expect(grouped).toHaveBeenCalledTimes(3)));
  expect(shown()).toEqual(["a3 files", "1", "2", "3", "b1 file", "4"]);
});

it("keeps the place of a reader in a grouped list, with counts that are up to date", () => {
  const before = list([file(1), file(2)], [heading(["=a"], 0, 1), heading(["=b"], 1, 1)]);
  const after = list([file(9), file(1), file(2)], [heading(["=b"], 0, 2), heading(["=a"], 2, 1)]);
  const kept = mergeLive(before, after, { row: "file:2" }, null);
  expect(kept.waiting).toBe(1);
  expect(kept.result.items.map(row => "file_id" in row && row.file_id)).toEqual(["1", "2"]);
  expect(kept.result.headings!.map(h => [h.path[0], h.at, h.file_count])).toEqual([["=a", 0, 1], ["=b", 1, 2]]);
  expect(mergeLive(before, after, "top", null)).toEqual({ result: after, waiting: 0 });
});

it("closes a group with the groups inside it", () => {
  const result = closeGroup(list([file(1), file(2), file(3)], [heading(["=a"], 0, 2), heading(["=a", "=x"], 0, 1), heading(["=a", "=y"], 1, 1), heading(["=b"], 2, 1)]), ["=a"]);
  expect(result.items).toHaveLength(1);
  expect(result.headings!.map(h => [h.path.join(), h.at, h.closed])).toEqual([["=a", 0, true], ["=b", 0, false]]);
});

it("limits every request to a chosen subject, and says so in a chip", async () => {
  const limited = limitTo(query, heading(["=garden party"], 0, 3));
  expect(limited).toMatchObject({ levels: [], within: [{ key: "subject_pattern", value: "garden party", set_id: null, label: "garden party" }] });
  const grouped = vi.spyOn(client, "queryGrouped").mockResolvedValue(list([file(1)], []));
  vi.spyOn(client, "queryCatalog").mockResolvedValue(list([file(1)], []));
  await render(<Browse start={limited} />);
  expect(grouped.mock.lastCall?.[1]).toMatchObject({ levels: [], within: [{ key: "subject_pattern", value: "garden party", set_id: null }] });
  await click("Remove Subject up to number is garden party");
  expect(client.queryCatalog).toHaveBeenCalledOnce();
  // A watch outlives the group, so it looks for the text.
  expect(watchInput(limited, "w", false).query_ast.member_selector).toEqual({ node: "leaf", value: { op: "contains", field: "subject", value: "garden party" } });
});

it("reads the files of a whole group, also while the server still makes the list", async () => {
  const answers = [{ pending: true, file_ids: [] }, { pending: false, file_ids: ["1", "2"] }];
  const send = vi.fn(async (_url: string, _init: RequestInit) => Response.json(answers.shift()));
  vi.stubGlobal("fetch", send);
  expect(await filesOfGroup(client, query, ["=a"])).toEqual(["1", "2"]);
  expect(send.mock.lastCall![0]).toBe("/api/v1/query/grouped/files");
  expect(JSON.parse(send.mock.lastCall![1].body as string)).toMatchObject({ group: ["=a"], levels: query.levels });
});

it("counts by subject, and shows exactly the files of one", async () => {
  const onQueryChange = vi.fn();
  const read = vi.spyOn(client, "queryFacets").mockImplementation(async ({ dimensions, limit }) => ({ meta, total_matching: 500, facets: [{ dimension: dimensions[0], total_values: 101,
    buckets: Array.from({ length: Math.min(limit!, 101) }, (_, i) => ({ value: "subject " + i, label: "subject " + i, file_count: 200 - i, total_known_bytes: 0, unknown_size_count: 0, predicate: null })) }] }));
  await render(<CategoryFacetsPanel open client={client} query={query} onQueryChange={onQueryChange} onRefresh={vi.fn()} />);
  await fill(labelled("Category dimension"), "subject_pattern");
  expect(host.querySelector(".facet-total")?.textContent).toBe("101 subjects");
  expect(host.querySelectorAll(".facet-list > li")).toHaveLength(100);
  await click("Show more (1 left)");
  expect(host.querySelectorAll(".facet-list > li")).toHaveLength(101);
  await fill(labelled("Order of the counts"), "name");
  expect(read.mock.lastCall?.[0]).toMatchObject({ dimensions: ["subject_pattern"], sort_by: "label", ascending: true, limit: 100 });
  await click("subject 3");
  expect(onQueryChange.mock.lastCall![0]).toMatchObject({ branch: null, within: [{ key: "subject_pattern", value: "subject 3" }] });
  // No filter can look for the start of a filename, so Hide goes by the exact files.
  await fill(labelled("Category dimension"), "file_pattern");
  expect(host.querySelector(".facet-total")?.textContent).toBe("101 file names");
  await click("subject 3");
  expect(onQueryChange.mock.lastCall![0]).toMatchObject({ branch: null, within: [{ key: "file_pattern", value: "subject 3" }] });
  const files = vi.spyOn(client, "queryGroupedFiles").mockResolvedValue(["8", "9"]);
  const hide = vi.spyOn(client, "applyCategoryPolicy").mockRejectedValue(new Error("enough"));
  await click("Hide subject 3");
  expect(files.mock.lastCall![1]).toMatchObject({ within: [{ key: "file_pattern", value: "subject 3" }] });
  expect(JSON.stringify(hide.mock.lastCall![0])).toContain('"8"');
});

const member = (id: number, content_type: "photos" | "archives" = "photos"): SetMemberDto => ({ ...file(id), content_type, membership_id: "m" + id, set_id: "7", ordinal: id });
const drawer = (item: Parameters<typeof InspectorDrawer>[0]["item"], more = {}) => {
  const nothing = vi.fn();
  return <InspectorDrawer open client={client} item={item} contentType="photos" onClose={nothing} onViewer={nothing} onBrowseSet={nothing} onInspectSet={nothing}
    onTransfers={nothing} onOpenQueue={nothing} onStatus={nothing} onRefresh={nothing} onUndoNotice={nothing} onViewJob={nothing} onViewCrawl={nothing} onProtect={nothing} onUnavailable={nothing} {...more} />;
};
const at = () => [host.querySelector(".slide-position")?.textContent, host.querySelector(".set-filmstrip [aria-pressed='true']")?.getAttribute("aria-label")];
const press = (target: Element, key: string) => act(async () => { target.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true })); });

it.each(["photos", "archives"] as const)("steps through every file of a set of %s with the arrow keys", async type => {
  // The first part of a large set comes alone, and the rest after it.
  const members = Array.from({ length: 502 }, (_, i) => member(i + 1, type));
  const read = vi.spyOn(client, "listSetMembers").mockImplementation(async (set_id, _type, page) => ({ set_id, members: members.slice(page!.offset, page!.offset + page!.limit) }));
  vi.spyOn(client, "listFileSets").mockResolvedValue({ sets: [{ set_id: "7", title: "Mine", content_type: type, hand_made: true, files: 502, position: 1 }] });
  const dissolve = vi.spyOn(client, "dissolveSet").mockResolvedValue({ set_id: "7", meta });
  await render(drawer({ set_id: "7", content_type: type, title: "Mine" }, { setStart: { set: "7", file: "3" } }));
  expect(read.mock.calls.map(call => call[2]?.offset)).toEqual([0, 500]);
  expect(at()).toEqual(["3 of 502", "Show 3.jpg"]);
  const pane = host.querySelector("aside")!;
  await press(pane, "ArrowRight"); expect(at()).toEqual(["4 of 502", "Show 4.jpg"]);
  await press(pane, "ArrowLeft"); await press(pane, "ArrowLeft"); expect(at()[0]).toBe("2 of 502");
  await press(pane, "End"); expect(at()).toEqual(["502 of 502", "Show 502.jpg"]);
  // The button stays there at the end, so the keys go on from it.
  const next = labelled<HTMLButtonElement>("Next file of the set");
  await press(pane, "ArrowLeft"); next.focus(); await click("Next file of the set"); await click("Next file of the set");
  expect(at()[0]).toBe("502 of 502"); expect(next.getAttribute("aria-disabled")).toBe("true");
  expect(document.activeElement).toBe(next);
  await press(document.activeElement!, "ArrowLeft"); expect(at()[0]).toBe("501 of 502");
  // The picture and its place in the filmstrip are new ones after a step.
  labelled("Show 501.jpg").focus(); await press(document.activeElement!, "Home"); expect(at()[0]).toBe("1 of 502");
  expect(pane.contains(document.activeElement)).toBe(true);
  await press(document.activeElement!, "End");
  // The tabs below have arrow keys of their own.
  await press(host.querySelector('[role="tab"]')!, "Home"); expect(at()[0]).toBe("502 of 502");
  await click("Take the set apart"); expect(dissolve).not.toHaveBeenCalled();
  await click("Confirm Take apart"); expect(dissolve).toHaveBeenCalledWith("7");
});

it("shows the reported gaps of the set and clears them on the next set", async () => {
  const members = [member(1, "archives"), member(5, "archives")];
  const read = vi.spyOn(client, "listSetMembers").mockResolvedValueOnce({ set_id: "7", members,
    volume_gaps: { has_gaps: true, gaps: [{ base_name: "Movie", pattern: "part_rar", first_part: 1,
      last_part: 5, present_count: 2, missing_parts: [2, 3, 4], missing_count: 3 }] } })
    .mockResolvedValue({ set_id: "8", members, volume_gaps: null });
  vi.spyOn(client, "listFileSets").mockResolvedValue({ sets: [] });
  await render(drawer({ set_id: "7", content_type: "archives", title: "Mine" }));
  expect(host.textContent).toContain("Possible missing volumes");
  expect(host.textContent).toContain("Movie — missing parts 2, 3, 4");
  expect(read).toHaveBeenCalledTimes(1);
  await render(drawer({ set_id: "8", content_type: "archives", title: "Next" }));
  expect(host.textContent).not.toContain("Possible missing volumes");
});

it("says about how large a set and its files are while only the posts are known", async () => {
  const members = [{ ...member(1), known_bytes: 1_000_000 }, { ...member(2), known_bytes: null, posted_bytes: 1_500_000 }];
  const read = vi.spyOn(client, "listSetMembers").mockImplementation(async set_id => ({ set_id, members }));
  vi.spyOn(client, "listFileSets").mockResolvedValue({ sets: [] });
  const set = { set_id: "7", content_type: "photos" as const, title: "Mine" };
  await render(drawer(set, { setStart: { set: "7", file: "2" } }));
  expect(host.querySelector(".stage-caption")!.textContent).toContain("~1.5 MB");
  expect(host.querySelector(".set-facts")!.textContent).toContain("Total size~2.5 MB");
  read.mockResolvedValue({ set_id: "7", members: [...members, { ...member(3), known_bytes: null, posted_bytes: null }] });
  await render(drawer({ ...set, set_id: "8" }));
  expect(host.querySelector(".set-facts")!.textContent).toContain("Total sizeat least 2.5 MB");
});

it("suggests a name without the marks that stand for numbers", () => {
  expect(["tower#.jpg", "img_#-#.part#.rar", "elegant ladies retro", "vol. 2 (#)", "Release 1.5", "a_#_b.r#", "#.jpg", null].map(suggestedName))
    .toEqual(["tower", "img", "elegant ladies retro", "vol. 2", "Release 1.5", "a b", "", ""]);
});

it("offers the sets of a file, and opens one at that file", async () => {
  vi.useFakeTimers();
  try {
    vi.spyOn(client, "listFileSets").mockResolvedValue({ sets: [{ set_id: "7", title: "Garden", content_type: "photos", hand_made: false, files: 24, position: 3 }] });
    const onInspectSet = vi.fn();
    await render(drawer(file(3), { onInspectSet }));
    await act(async () => { await vi.advanceTimersByTimeAsync(200); });
    const offer = host.querySelector<HTMLButtonElement>(".set-of-file")!;
    expect(offer.textContent).toBe("Garden3 of 24 files");
    act(() => offer.click());
    expect(onInspectSet).toHaveBeenCalledWith("7", "3");
  } finally { vi.useRealTimers(); }
});

it("makes a set with a way back, or adds to one that the user made", async () => {
  HTMLDialogElement.prototype.showModal ??= function () { this.open = true; };
  HTMLDialogElement.prototype.close ??= function () { this.open = false; };
  vi.spyOn(client, "listGroups").mockResolvedValue({ groups: [] });
  const sets = vi.spyOn(client, "queryCatalog").mockResolvedValue({ meta, total_distinct: 1, next_cursor: null, hierarchy: [], items: [
    { set_id: "8", title: "Favourites", content_type: "photos", set_tag: MY_SETS, total_authorized_count: 5, eligible_count: 5, matching_count: 5 }] });
  const create = vi.spyOn(client, "createSet").mockResolvedValue({ set_id: "9", meta });
  const add = vi.spyOn(client, "addSetMembers").mockResolvedValue({ set_id: "8", added: 1, meta });
  const dissolve = vi.spyOn(client, "dissolveSet").mockResolvedValue({ set_id: "9", meta });
  const onDone = vi.fn();
  const dialog = <SetDialog client={client} contentType="photos" files={{ files: async () => ["1", "2"], count: 2, title: "garden party" }} onClose={vi.fn()} onDone={onDone} />;
  await render(dialog);
  expect(sets.mock.lastCall![0].ast).toMatchObject({ projection: "sets", set_gate: { node: "set_tag_eq", value: MY_SETS } });
  const input = host.querySelector("input")!;
  expect(input.value).toBe("garden party");
  await fill(input, " Best ");
  await click("Make the set");
  expect(create).toHaveBeenCalledWith(["1", "2"], "Best", MY_SETS);
  await onDone.mock.lastCall![2]();
  expect(dissolve).toHaveBeenCalledWith("9");
  await fill(host.querySelector("select")!, "8");
  await click("Add to the set");
  expect(add).toHaveBeenCalledWith("8", ["1", "2"]);
  expect(onDone.mock.lastCall).toEqual(["8", "Added 1 file to Favourites."]);
});
