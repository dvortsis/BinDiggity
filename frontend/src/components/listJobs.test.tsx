import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { App } from "../App";
import { ApiClient } from "../api";
import { buildDefaultQueryAst, DEFAULT_THREAD_LEVELS, type ListJobDto, type ListJobsDto, type QueryResponse, type ThreadNodesResponse, type ThreadPathSegment, type WorkDto } from "../contracts";
import { useBrowsePage, type BrowsePage } from "./browseCatalog";
import type { BrowseQuery } from "./BrowseQueryControls";
import { isGrouped } from "./grouping";
import { JobsView } from "./JobsView";
import { useBackgroundWork, WorkRows } from "./backgroundWork";
import { jobName, jobPercent, jobScope, jobTitle, ListJobNote, ListJobsProvider, ListJobStore, useJobOnPage, useListJobStore } from "./listJobs";
import { ThreadedBrowseView } from "./ThreadedBrowseView";

const level = (key: "sender" | "date_day") => ({ key, sort_by: "count", direction: "desc" }) as const;
const about: ListJobDto["about"] = { view: "grouped", scope: { scope: "group", value: "4" }, content_type: "photos", phrase: null, filtered: false, within: [], levels: [level("sender")], sort: [] };
const job = (id: string, changes: Partial<ListJobDto> = {}): ListJobDto => ({ id, about, state: "running", arranging: false, done: 0, total: null, secs_left: null, worked_secs: 0,
  created_at_utc: 1_760_000_000, ended_at_utc: null, error: null, ...changes });
const archives: ListJobDto["about"] = { ...about, content_type: "archives", view: "threaded", levels: [level("sender"), level("date_day")] };
const state = (...jobs: ListJobDto[]): ListJobsDto => ({ jobs, when_another_starts: "finish" });

let host: HTMLDivElement, root: Root, client: ApiClient, jobs: ReturnType<typeof useListJobStore>;
const open = vi.fn(async () => {}), again = vi.fn(), status = vi.fn(), showAll = vi.fn();
const button = (name: string) => [...host.querySelectorAll("button")].find(b => (b.getAttribute("aria-label") ?? b.textContent) === name);
const press = (name: string) => act(async () => { button(name)!.click(); });
const put = (...list: ListJobDto[]) => act(async () => jobs.store.put(state(...list)));
function Provided({ children }: { children: React.ReactNode }) {
  jobs = useListJobStore(client, true, true);
  return <ListJobsProvider value={{ ...jobs, groupName: id => id === "4" ? "alt.binaries.example" : undefined, onShowAll: showAll }}>{children}</ListJobsProvider>;
}
const show = (children: React.ReactNode) => act(async () => root.render(<Provided>{children}</Provided>));
const works = { works: [] as WorkDto[], stop: vi.fn(async () => {}), dismiss: vi.fn(async () => {}) };
const screen = (work = works) => show(<JobsView work={work} onOpen={open} onStatus={status} />);

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  for (const mock of [open, again, status, showAll]) mock.mockClear();
  client = new ApiClient();
  vi.spyOn(client, "getListJobs").mockResolvedValue(state());
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
});
afterEach(() => { act(() => root.unmount()); host.remove(); vi.useRealTimers(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });

it("names what a job makes, and which files it is about", () => {
  const groups = (id: string) => id === "4" ? "alt.binaries.example" : undefined;
  expect(jobTitle(job("1"))).toBe("Photos, grouped by sender");
  expect(jobTitle(job("1", { about: { ...archives, content_type: null } }))).toBe("All file types, threaded by sender");
  expect(jobTitle(job("1", { about: { ...about, view: "sets" } }))).toBe("Photos in sets");
  expect(jobTitle(job("1", { about: { ...about, view: "counts", dimensions: ["extension"] } }))).toBe("Photos, counted by extension");
  expect(jobTitle(job("1", { about: { ...about, view: "sorted", sort: [{ field: "size_bytes", direction: "desc", null_ordering: "unknown_last" }, { field: "filename", direction: "asc", null_ordering: "unknown_last" }] } })))
    .toBe("Photos, sorted by size, then filename");
  expect(jobScope(job("1", { about: { ...about, phrase: "harbour", filtered: true } }), groups)).toBe("alt.binaries.example · “harbour” · with filters");
  expect(jobScope(job("1", { about: { ...about, scope: { scope: "followed_groups" } } }), groups)).toBe("All your groups");
});

const newsgroup = (value: string) => ({ key: "group_name" as const, value, set_id: null });
const inside: ListJobDto["about"] = { ...archives, scope: { scope: "followed_groups" }, levels: [{ ...level("sender"), key: "group_name" }, level("sender"), level("date_day")], path: [newsgroup("alt.binaries.example")] };

it("names the branch of a threaded view that a job makes", () => {
  expect(jobTitle(job("1", { about: inside }))).toBe("Archives, threaded by sender");
  expect(jobScope(job("1", { about: { ...inside, phrase: "harbour" } }), () => undefined)).toBe("alt.binaries.example · “harbour”");
  const deeper = { ...inside, path: [...inside.path!, { key: "sender" as const, value: "alice", set_id: null }] };
  expect(jobName(job("1", { about: deeper }))).toBe("Archives, threaded by date in alt.binaries.example › alice");
});

it("says how far the index is that a list waits for", async () => {
  await screen();
  await put(job("1", { preparing: 43, total: 3_500_000 }), job("2", { about: inside, state: "waiting" }));
  expect(host.querySelector(".job-row")!.textContent).toContain("43% · Preparing the catalog for fast lists");
  await show(<ListJobNote id="2" onAgain={again} />);
  expect(host.textContent).toContain("alt.binaries.example: waiting for “Photos, grouped by sender”");
  expect(host.textContent).toContain("Preparing the catalog, 43%");
});

it("never says 100% before the end, because rules can leave files out", () => {
  expect(jobPercent({ done: 0, total: null })).toBe(null);
  expect(jobPercent({ done: 333, total: 1000 })).toBe(33);
  expect(jobPercent({ done: 1000, total: 1000 })).toBe(99);
});

it("lists the jobs with their progress, and runs, cancels, opens and clears them", async () => {
  await screen();
  expect(host.textContent).toContain("No list is being made.");
  await put(job("1", { done: 1_200_000, total: 3_500_000, secs_left: 130 }), job("2", { about: archives, state: "waiting" }),
    job("3", { state: "done", worked_secs: 75, ended_at_utc: 1_760_000_100 }), job("4", { state: "failed", error: "too many files", ended_at_utc: 1_760_000_100 }));
  const rows = [...host.querySelectorAll(".job-row")].map(row => row.textContent);
  expect(rows).toHaveLength(4);
  expect(rows[0]).toContain("34% · 1.2M of 3.5M files read");
  expect(rows[0]).toContain("about 2 min left");
  expect(rows[1]).toContain("Not started yet");
  expect(rows[2]).toContain("Ready · took 1 min");
  expect(rows[3]).toContain("Too many files.");
  // The running one is first already.
  expect(button("Make now: Photos, grouped by sender")).toBeUndefined();
  const second = "Archives, threaded by sender";
  const run = vi.spyOn(client, "runListJobNow").mockResolvedValue(state(job("2", { about: archives }), job("1", { state: "paused", done: 1_200_000, total: 3_500_000 })));
  await press("Make now: " + second);
  expect(run).toHaveBeenCalledExactlyOnceWith("2");
  expect(host.querySelector('.progress[data-state="paused"]')).not.toBeNull();
  const cancel = vi.spyOn(client, "cancelListJob").mockResolvedValue(state(job("1", { state: "cancelled" })));
  await press("Cancel: " + second);
  expect(cancel).toHaveBeenCalledExactlyOnceWith("2");
  await press("Start again: Photos, grouped by sender");
  expect(open).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ id: "1" }));
  const clear = vi.spyOn(client, "clearListJobs").mockResolvedValue(state());
  await press("Clear from list: Photos, grouped by sender");
  expect(clear).toHaveBeenCalledExactlyOnceWith("1");
  expect(host.querySelector(".job-row")).toBeNull();
});

it("keeps what happens to the first list when another one is opened", async () => {
  await screen();
  const choice = host.querySelector("select")!;
  expect(choice.value).toBe("finish");
  const save = vi.spyOn(client, "setWhenAnotherListStarts").mockResolvedValue({ jobs: [], when_another_starts: "queue" });
  await act(async () => { choice.value = "queue"; choice.dispatchEvent(new Event("change", { bubbles: true })); });
  expect(save).toHaveBeenCalledExactlyOnceWith("queue");
  expect(choice.value).toBe("queue");
});

const queued: WorkDto = { id: "12", kind: "build_selection", label: "trip", started_at_utc: 1_760_000_000,
  state: "queued", queue_position: 1, stopping: false, done: 0, total: null, result: null, error: null };

it("shows a cancellable queue position on Jobs", async () => {
  const stop = vi.fn(async () => {});
  await screen({ ...works, works: [queued], stop });
  expect(host.querySelector('.job-row[data-state="queued"] .state-queued')?.textContent).toBe("Queued (#1)");
  expect(host.querySelector(".job-row [role=progressbar]")).toBeNull();
  await press("Cancel: Preparing large selection from “trip”");
  expect(stop).toHaveBeenCalledExactlyOnceWith("12");
});

it("polls queued work, updates its position, permits cancellation and reports completion once", async () => {
  vi.useFakeTimers();
  const ended = vi.fn();
  const list = vi.spyOn(client, "listWork").mockResolvedValue({ work: [{ ...queued, queue_position: 2 }] });
  const stop = vi.spyOn(client, "stopWork").mockResolvedValue({ work: { ...queued, id: "13", state: "stopped" } });
  let background!: ReturnType<typeof useBackgroundWork>;
  function Tray() {
    background = useBackgroundWork(client, true, ended);
    return <WorkRows {...background} onStatus={status} />;
  }
  await act(async () => root.render(<Tray />));
  expect(host.querySelector('[role="status"]')?.textContent).toBe("Preparing large selection from “trip” queued");
  expect(host.querySelector(".tray-note .state-queued")?.textContent).toBe("Queued (#2)");
  expect(host.querySelector(".tray-bar")).toBeNull();
  list.mockResolvedValue({ work: [queued] });
  await act(async () => vi.advanceTimersByTimeAsync(5000));
  expect(host.textContent).toContain("Queued (#1)");
  expect(button("Cancel: Preparing large selection from “trip”")).toBeDefined();
  expect(button("Dismiss")).toBeUndefined();
  await act(async () => background.put({ ...queued, state: "running" }));
  expect(button("Stop: Preparing large selection from “trip”")).toBeDefined();
  expect(host.textContent).not.toContain("Queued");
  expect(ended).not.toHaveBeenCalled();
  const done: WorkDto = { ...queued, state: "done", result: { manifest_id: "42", total_files: 100001 } };
  await act(async () => {
    background.put(done); background.put(queued); background.put({ ...queued, state: "running" }); background.put(done);
  });
  expect(ended).toHaveBeenCalledExactlyOnceWith(done);
  expect(button("Dismiss")).toBeDefined();
  expect(button("Stop: Preparing large selection from “trip”")).toBeUndefined();
  await act(async () => background.put({ ...queued, id: "13" }));
  expect(button("Dismiss all")).toBeUndefined();
  await press("Cancel: Preparing large selection from “trip”");
  expect(stop).toHaveBeenCalledExactlyOnceWith("13");
  expect(ended).toHaveBeenLastCalledWith(expect.objectContaining({ id: "13", state: "stopped" }));
});

it("shows the other long work, too", async () => {
  const work: WorkDto = { id: "9", kind: "delete_files", label: "alice", started_at_utc: 1_760_000_000, state: "running", stopping: false, done: 300, total: 1200, result: null, error: null };
  await screen({ ...works, works: [work] });
  expect(host.textContent).toContain("300 of 1,200 files");
  await press("Stop: Deleting files from “alice”");
  expect(works.stop).toHaveBeenCalledExactlyOnceWith("9");
});

it("says on the page what its list waits for, and can put it first", async () => {
  await show(<ListJobNote id="2" onAgain={again} />);
  expect(host.textContent).toBe("");
  await put(job("1", { done: 50, total: 100, secs_left: 30 }), job("2", { about: archives, state: "waiting" }));
  expect(host.textContent).toContain("Waiting for “Photos, grouped by sender”50%, about 30 s left");
  const run = vi.spyOn(client, "runListJobNow").mockResolvedValue(state(job("2", { about: archives, arranging: true, done: 10 }), job("1", { state: "paused" })));
  await press("Make this one now");
  expect(run).toHaveBeenCalledExactlyOnceWith("2");
  expect(host.textContent).toContain("Putting them in order");
  vi.spyOn(client, "cancelListJob").mockResolvedValue(state(job("2", { about: archives, state: "cancelled" })));
  await press("Cancel");
  await press("Start again");
  expect(again).toHaveBeenCalledOnce();
  await press("All jobs");
  expect(showAll).toHaveBeenCalledOnce();
});

it("tells of a list that is ready only when it is not on the page", async () => {
  const store = new ListJobStore(), ready = store.onReady = vi.fn();
  function Shown({ list, id }: { list: string; id?: string }) { useJobOnPage(list, id); return null; }
  const page = (list: string, id?: string) => act(async () => root.render(
    <ListJobsProvider value={{ ...jobsOf(store) }}><Shown list={list} id={id} /></ListJobsProvider>));
  store.put(state(job("1"), job("2", { state: "waiting" })));
  await page("photos", "1");
  await page("archives", "2");
  // The first list was left, so this is news.
  store.put(state(job("2"), job("1", { state: "done" })));
  expect(ready).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ id: "1" }));
  // The page showed the second one until it was complete.
  await page("archives");
  store.put(state(job("2", { state: "done" }), job("1", { state: "done" })));
  store.put(state(job("2", { state: "done" }), job("1", { state: "done" })));
  expect(ready).toHaveBeenCalledOnce();
});
const jobsOf = (store: ListJobStore) => ({ store, run: vi.fn(), cancel: vi.fn(), clear: vi.fn(), setWhenAnotherStarts: vi.fn(), refresh: vi.fn(), groupName: () => undefined });

const query: BrowseQuery = { ast: buildDefaultQueryAst("photos"), phrase: "", branch: null, levels: [level("sender")] };
const meta = { semantic_version: 1, catalog_revision: 1, policy_generation: 1 };

it("opens a list once as a job, and only asks for it after that", async () => {
  vi.useFakeTimers();
  let page!: BrowsePage;
  function Probe({ query, jobs = true }: { query: BrowseQuery; jobs?: boolean }) { page = useBrowsePage(client, query, status, true, true, jobs); return null; }
  const empty: QueryResponse = { meta, total_distinct: 0, next_cursor: null, items: [], headings: [], hierarchy: [], pending: true, job_id: "7" };
  const read = vi.spyOn(client, "queryGrouped").mockResolvedValue(empty);
  await act(async () => root.render(<Probe query={query} />));
  await act(() => vi.advanceTimersByTimeAsync(5000));
  expect(page.job).toBe("7");
  const opens = () => read.mock.calls.map(([payload]) => payload.opens);
  expect(opens()[0]).toBe(true);
  expect(opens().length).toBeGreaterThan(2);
  expect(opens().slice(1).every(value => value === false)).toBe(true);
  read.mockResolvedValue({ ...empty, pending: false, job_id: undefined });
  await act(() => vi.advanceTimersByTimeAsync(5000));
  expect(page.job).toBeUndefined();
  // Behind the threaded view nobody sees this list, so it is no job.
  read.mockClear();
  await act(async () => root.render(<Probe query={{ ...query, phrase: "harbour" }} jobs={false} />));
  expect(opens()[0]).toBeUndefined();
});

it("stops polling an empty pending branch when Jobs cancels it", async () => {
  vi.useFakeTimers();
  const read = vi.spyOn(client, "queryThreadNodes").mockResolvedValue({ meta, total_distinct: 0, next_cursor: null,
    kind: "branches", branches: [], files: [], pending: true, job_id: "7" });
  await threaded();
  await put(job("7", { about: archives, state: "cancelled" }));
  await act(() => vi.advanceTimersByTimeAsync(2000));
  expect(read).toHaveBeenCalledTimes(1);
  expect(host.textContent).toContain("Branch load cancelled.");
});

it("opens the first level of the threaded view as a job, and shows what it does", async () => {
  const nodes: ThreadNodesResponse = { meta, total_distinct: 0, next_cursor: null, kind: "branches", branches: [], files: [], pending: true, job_id: "7" };
  const read = vi.spyOn(client, "queryThreadNodes").mockResolvedValue(nodes);
  await show(<ThreadedBrowseView client={client} query={query} threadLevels={DEFAULT_THREAD_LEVELS.slice(1, 2)} selected={new Set()} known={new Map()}
    onToggle={vi.fn()} onSelectBranch={vi.fn()} onPreview={vi.fn()} onInspect={vi.fn()} onInspectSet={vi.fn()} onRefresh={vi.fn()} />);
  expect(read.mock.calls[0][0]).toMatchObject({ path: [], opens: true });
  await put(job("7", { about: archives, done: 25, total: 100 }));
  expect(host.querySelector(".list-job-note")!.textContent).toContain("25% · 25 of 100 files read");
});

const node = (value: string, file_count: number): ThreadNodesResponse["branches"][number] => ({ key: "group_name", value, set_id: null, label: value, file_count,
  total_known_bytes: 0, estimated_bytes: 0, unknown_size_count: 0, latest_post_date_utc: null, predicate: null });
/** Two newsgroups, of which the first one is long. Its senders are still being counted. */
function tree(pending = () => true) {
  const answer: ThreadNodesResponse = { meta, total_distinct: 2, next_cursor: null, kind: "branches", files: [], branches: [node("alt.binaries.example", 8_000_000), node("alt.binaries.test", 90)] };
  return vi.spyOn(client, "queryThreadNodes").mockImplementation(async ({ path }) => !path.length ? answer
    : { ...answer, branches: [{ ...node("alice", 40), key: "sender" }], ...(pending() && path[0].value === "alt.binaries.example" && { pending: true, job_id: "7" }) });
}
const threaded = (props: { start?: { path: ThreadPathSegment[] } } = {}) => show(<ThreadedBrowseView client={client} query={{ ...query, ast: { ...query.ast, content_type: "archives" } }} threadLevels={inside.levels} selected={new Set()} known={new Map()}
  onToggle={vi.fn()} onSelectBranch={vi.fn()} onPreview={vi.fn()} onInspect={vi.fn()} onInspectSet={vi.fn()} onRefresh={vi.fn()} {...props} />);
const asked = (read: ReturnType<typeof tree>, name: string) => read.mock.calls.filter(([{ path }]) => path[0]?.value === name).map(([{ opens }]) => opens);

it("opens a long newsgroup of the threaded view as a job, which goes on with its time while the page is left", async () => {
  vi.useFakeTimers();
  let busy = true;
  const read = tree(() => busy);
  await threaded();
  await press("Expand alt.binaries.example");
  await press("Expand alt.binaries.test");
  expect(asked(read, "alt.binaries.example")[0]).toBe(true);
  expect(asked(read, "alt.binaries.test")[0], "all expanded branches register as jobs").toBe(true);
  const running = { about: inside, worked_secs: 58, done: 25, total: 100 };
  await put(job("7", running));
  const note = () => host.querySelector(".list-job-note")?.textContent;
  expect(note()).toContain("alt.binaries.example25% · 25 of 100 files read");

  await show(null);
  read.mockClear();
  await threaded();
  await act(() => vi.advanceTimersByTimeAsync(10));
  expect(asked(read, "alt.binaries.example")[0], "it is opened again").toBe(true);
  expect(note()).toContain("25%");
  expect(host.querySelector(".working-time")!.textContent).toBe("58 s");
  await act(() => vi.advanceTimersByTimeAsync(5000));
  expect(asked(read, "alt.binaries.example").slice(1).every(opens => opens === false)).toBe(true);

  // Its end is seen on the page, so nothing else has to tell of it.
  jobs.store.onReady = again;
  busy = false;
  await act(() => vi.advanceTimersByTimeAsync(5000));
  await put(job("7", { ...running, state: "done" }));
  expect(again).not.toHaveBeenCalled();
  expect(note()).toBeUndefined();
  expect(host.querySelector(".working")).toBeNull();
});

it("starts a cancelled branch again", async () => {
  vi.useFakeTimers();
  const read = tree();
  await threaded();
  await press("Expand alt.binaries.example");
  await put(job("7", { about: inside, state: "cancelled" }));
  expect(host.querySelector(".list-job-note")!.textContent).toContain("“alt.binaries.example” was cancelled");
  expect(host.querySelector(".working")).toBeNull();
  read.mockClear();
  await press("Start again");
  await act(() => vi.advanceTimersByTimeAsync(3000));
  expect(asked(read, "alt.binaries.example")[0]).toBe(true);
});

it("begins with the branch that a job has made", async () => {
  const read = tree(() => false);
  await threaded({ start: { path: inside.path! } });
  expect(asked(read, "alt.binaries.example")).toEqual([true]);
  expect(button("Collapse alt.binaries.example")).toBeDefined();
});

it("has the server make a list for every order that the catalog does not keep", () => {
  const sorted = (type: "photos" | "unidentified", ...fields: ("post_date_utc" | "size_bytes" | "completeness")[]) => isGrouped({ phrase: "", branch: null,
    ast: { ...buildDefaultQueryAst(type), projection: "files", sort_keys: fields.map(field => ({ field, direction: "asc", null_ordering: "unknown_last" })) } });
  expect(sorted("photos", "size_bytes")).toBe(false);
  expect(sorted("unidentified", "post_date_utc")).toBe(false);
  expect(sorted("unidentified", "size_bytes")).toBe(true);
  expect(sorted("photos", "completeness")).toBe(true);
  expect(sorted("photos", "size_bytes", "post_date_utc")).toBe(true);
});

it("counts the jobs beside its place in the left bar, and opens a list as it was asked for", async () => {
  vi.stubGlobal("fetch", async () => Response.json({}));
  HTMLElement.prototype.showPopover ??= function (this: HTMLElement) { this.removeAttribute("popover"); };
  vi.spyOn(client, "getAuthStatus").mockResolvedValue({ mode: "loopback", authenticated: true, csrf_token: "t" } as never);
  const ended = job("8", { about: { ...about, content_type: "archives", scope: { scope: "followed_groups" }, phrase: "harbour" }, state: "done", ended_at_utc: 1_760_000_100 });
  vi.mocked(client.getListJobs).mockResolvedValue(state(job("9", { done: 10, total: 100 }), ended));
  const ast = { ...buildDefaultQueryAst("archives"), hide_known_incomplete: true };
  vi.spyOn(client, "getListRequest").mockResolvedValue({ request: { ast, search_phrase: "harbour", branch: null, levels: [level("sender")], within: [] } });
  const page = { meta: { semantic_version: 1, catalog_revision: 1, policy_generation: 1 }, items: [], hierarchy: [], next_cursor: null, total_distinct: 0 };
  vi.spyOn(client, "queryCatalog").mockResolvedValue(page as never);
  const grouped = vi.spyOn(client, "queryGrouped").mockResolvedValue({ ...page, headings: [], total_groups: 0 } as never);
  await act(async () => root.render(<App client={client} />));
  const nav = host.querySelector('nav[aria-label="Workspace sections"]')!, names = [...nav.querySelectorAll("button")].map(b => b.getAttribute("aria-label"));
  expect(names.slice(names.indexOf("Downloads"), names.indexOf("Rules"))).toEqual(["Downloads", "Jobs"]);
  expect(button("Jobs")!.textContent).toContain("1");
  await press("Jobs");
  expect(host.querySelector("main h1")!.textContent).toBe("Jobs");
  await press("Open: Archives, grouped by sender");
  expect(client.getListRequest).toHaveBeenCalledExactlyOnceWith("8");
  expect(host.querySelector("main h1")!.textContent).toBe("Archives");
  const [query, options] = grouped.mock.lastCall!;
  expect(query).toMatchObject({ search_phrase: "harbour", ast: { content_type: "archives", hide_known_incomplete: true } });
  expect(options).toMatchObject({ levels: [level("sender")] });
});

it("shows the file type and full path for a threaded leaf in Jobs", async () => {
  const leaf = { ...inside, levels: inside.levels!.slice(0, 1) };
  await screen();
  await put(job("7", { about: leaf, state: "running" }));
  const row = host.querySelector(".job-row")!;
  expect(row.textContent).toContain("Archives");
  expect(row.textContent).toContain("alt.binaries.example");
  expect(row.textContent).not.toContain("threaded by");
  expect(jobName(job("7", { about: leaf }))).toBe("Archives in alt.binaries.example");
});
