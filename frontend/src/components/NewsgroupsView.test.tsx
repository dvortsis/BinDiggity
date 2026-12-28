import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, onTestFinished, vi } from "vitest";
import { ApiClient, ApiError } from "../api";
import type { DirectoryGroupEntryDto, DirectorySearchPageDto, DurableJobDto, NewsgroupDto, ProviderDto, WorkScheduleResponse } from "../contracts";
import { workSchedule } from "../test-fixtures";
import { formatDay } from "./format";
import { withoutRemovedGroups } from "./groupCrawlState";
import { GroupDirectory } from "./GroupDirectory";
import { NewsgroupsView } from "./NewsgroupsView";

const group: NewsgroupDto = { group_id: "7", group_name: "alt.photos", followed: true };
const provider: ProviderDto = { endpoint_id: "3", name: "Primary", role: "primary", host: "news.test",
  port: 563, tls_mode: "implicit_tls", max_connections: 2 };
const entry: DirectoryGroupEntryDto = { ...group, followed: false, endpoint_ids: ["3"], estimated_articles: 120,
  catalog_stats: null, description: null, posting_status: "y", synced_at_utc: 1, low_water: 1, high_water: 120 };
let host: HTMLDivElement;
let root: Root;
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

const crawlJob = (state: DurableJobDto["state"], done: number, total: number | null, group_id = "7", kind: DurableJobDto["kind"] = "header_crawl"): DurableJobDto => ({
  job_id: `${group_id}-${state}-${done}`, kind, state, payload_json: JSON.stringify({ group_id }), dedupe_key: null, attempts: 0, max_attempts: 3,
  failure_class: null, last_error: null, progress_done: done, progress_total: total, created_at_utc: 1, updated_at_utc: 1 });

function mount(client: ApiClient, catalogGroup: NewsgroupDto | NewsgroupDto[] = group, jobs: DurableJobDto[] = []) {
  const callbacks = { refresh: vi.fn(), onJobChanged: vi.fn(), onGroupRemoved: vi.fn(), onStatus: vi.fn(),
    onBrowse: vi.fn(), onProviders: vi.fn(), onSettings: vi.fn() };
  act(() => root.render(<NewsgroupsView {...callbacks} client={client} groups={[catalogGroup].flat()} providers={[provider]} jobs={jobs} error="" />));
  return callbacks;
}
function button(name: string) {
  const element = Array.from(host.querySelectorAll("button")).find(b => b.textContent === name);
  if (!element) throw new Error("Missing button " + name);
  return element;
}
async function click(name: string) { await act(async () => button(name).click()); }
function labelled(name: string) {
  const element = host.querySelector<HTMLElement>(`[aria-label="${name}"]`);
  if (!element) throw new Error("Missing " + name);
  return element;
}
async function press(name: string) { await act(async () => labelled(name).click()); }
function checkbox(name: string) {
  const label = Array.from(host.querySelectorAll("label")).find(l => l.textContent?.trim() === name);
  if (!(label?.control instanceof HTMLInputElement)) throw new Error("Missing checkbox " + name);
  return label.control;
}

function changeCrawlOption(labelText: string, value: string) {
  const label = Array.from(host.querySelectorAll("label")).find(l => l.firstChild?.textContent?.trim() === labelText);
  const control = label?.control;
  if (!(control instanceof HTMLSelectElement || control instanceof HTMLInputElement)) throw new Error("Missing field " + labelText);
  act(() => {
    if (control instanceof HTMLSelectElement) {
      control.value = value;
      control.dispatchEvent(new Event("change", { bubbles: true }));
    } else {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(control, value);
      control.dispatchEvent(new Event("input", { bubbles: true }));
    }
  });
}

const crawlIds = { group_name: group.group_name, group_id: "7", epoch_id: "18" };

const disk = { speed_measured: true, first_article: 1, last_article: 9, catalog_total_bytes: 1_200_000_000, volume_free_bytes: 300_000_000_000 };
const small = { ...disk, headers: 50_000, seconds: 5, catalog_bytes: 20_000_000, confirmation_required: false };
const huge = { ...disk, headers: 174_200_000_000, seconds: 17_420_000, catalog_bytes: 69_680_000_000_000, confirmation_required: true };

async function openCrawlOptions(followed = true) {
  const client = new ApiClient();
  const estimate = vi.spyOn(client, "estimateCrawl").mockResolvedValue(small);
  const create = vi.spyOn(client, "createGroup").mockResolvedValue({ group, epoch_id: crawlIds.epoch_id });
  const enqueue = vi.spyOn(client, "enqueueJob").mockResolvedValue({ job_id: "19", kind: "header_crawl",
    state: "queued", payload_json: "{}", dedupe_key: null, attempts: 0, max_attempts: 3,
    failure_class: null, last_error: null, progress_done: 0, progress_total: null, created_at_utc: 1, updated_at_utc: 1 });
  const callbacks = mount(client, { ...group, followed });
  await click("Settings");
  await click("Crawl a part");
  return { create, enqueue, estimate, callbacks };
}

it("counts the new files of all running crawls of a group in its row", () => {
  const found = (outcome: object) => ({ ...crawlJob("running", 50, 100), payload_json: JSON.stringify({ group_id: "7", outcome }) });
  mount(new ApiClient(), { ...group, catalog_stats: { photos: 5000, videos: 9, archives: 1, nzb: 0, unidentified: 0, total_files: 5010 } }, [found({ headers: 50, photos: 1200, videos: 3 }), found({ headers: 50, photos: 40 })]);
  const counts = Array.from(host.querySelectorAll(".group-files > li"), kind => kind.textContent);
  expect(counts[0]).toContain("+1,240 new");
  expect(counts[1]).toContain("+3 new");
  expect(counts[2]).not.toContain("new");
});

it("queues the selected recent window and full group on the confirmed epoch", async () => {
  const { create, enqueue } = await openCrawlOptions();
  changeCrawlOption("Which posts", "newest");
  changeCrawlOption("Number of headers", "250000");
  await click("Crawl these posts");
  expect(button("Crawl these posts").disabled).toBe(true);
  changeCrawlOption("Which posts", "full");
  expect(host.textContent).not.toContain("Show this crawl");
  await click("Crawl these posts");
  expect(enqueue.mock.calls).toEqual([
    [{ kind: "header_crawl", payload: { ...crawlIds, initial_window: 250000 } }],
    [{ kind: "header_crawl", payload: { ...crawlIds, backfill: true, initial_window: 0 } }],
  ]);
  expect(create).toHaveBeenCalledOnce();
});

it("says why the size of a crawl is unknown", async () => {
  const client = new ApiClient();
  vi.spyOn(client, "estimateCrawl").mockRejectedValue(new ApiError(503, "Offline mode is on. Turn it off, then try again."));
  mount(client, group);
  await click("Settings");
  await click("Crawl a part");
  await act(async () => { await new Promise(done => setTimeout(done, 550)); });
  expect(host.textContent).toContain("The size is unknown. Offline mode is on.");
});

it("continues from the last crawl by default for a followed group", async () => {
  const { enqueue } = await openCrawlOptions();
  await click("Crawl these posts");
  expect(enqueue.mock.calls).toEqual([[{ kind: "header_crawl", payload: { ...crawlIds, refresh: true } }]]);
});

it("asks before a very large crawl and sends the size that was confirmed", async () => {
  const { enqueue, estimate, callbacks } = await openCrawlOptions();
  estimate.mockResolvedValue(huge);
  changeCrawlOption("Which posts", "full");
  await click("Crawl these posts");
  expect(host.textContent).toContain("174,200,000,000 headers");
  expect(host.textContent).toContain("about 202 days");
  expect(document.activeElement).toBe(button("Cancel"));
  await click("Cancel");
  expect(host.textContent).not.toContain("174,200,000,000 headers");
  expect(enqueue).not.toHaveBeenCalled();
  await click("Crawl these posts");
  await click("Start large crawl");
  expect(enqueue.mock.calls).toEqual([
    [{ kind: "header_crawl", payload: { ...crawlIds, backfill: true, initial_window: 0, confirmed_headers: huge.headers } }],
  ]);
  expect(callbacks.onJobChanged).toHaveBeenCalledOnce();
  expect(host.textContent).toContain("Show this crawl");
  expect(host.textContent).not.toContain("174,200,000,000 headers");
});

it("queues without a confirmation when the size cannot be read, leaving the limit to the server", async () => {
  const { enqueue, estimate } = await openCrawlOptions();
  estimate.mockRejectedValue(new Error("provider offline"));
  await click("Crawl these posts");
  expect(enqueue.mock.calls).toEqual([[{ kind: "header_crawl", payload: { ...crawlIds, refresh: true } }]]);
});

it("shows the size of the chosen crawl before it starts", async () => {
  vi.useFakeTimers();
  const { estimate, enqueue } = await openCrawlOptions(false);
  expect(host.textContent).toContain("Checking the size…");
  await act(async () => { vi.advanceTimersByTime(500); });
  expect(estimate).toHaveBeenLastCalledWith({ group_name: group.group_name, endpoint_id: "3", initial_window: 50000 }, expect.anything());
  expect(host.textContent).toContain("50,000 headers, estimated at under a minute and 20 MB.");
  expect(host.textContent).toContain("The catalog is 1.2 GB and 300 GB is free.");

  estimate.mockResolvedValue(huge);
  changeCrawlOption("Which posts", "full");
  changeCrawlOption("Stop when the catalog reaches (GB)", "50");
  await act(async () => { vi.advanceTimersByTime(500); });
  expect(estimate).toHaveBeenLastCalledWith({ group_name: group.group_name, endpoint_id: "3", backfill: true, initial_window: 0,
    stop_at_catalog_bytes: 50_000_000_000 }, expect.anything());
  expect(host.textContent).toContain("about 202 days");
  expect(host.textContent).toContain("will probably stop at your limit");
  expect(host.textContent).toContain("more space than is free");
  expect(enqueue).not.toHaveBeenCalled();
});

it("reports progress while the provider looks for the dates", async () => {
  vi.useFakeTimers();
  const { estimate } = await openCrawlOptions();
  estimate.mockRestore();
  const answers: ((body: unknown) => void)[] = [];
  vi.stubGlobal("fetch", vi.fn(() => new Promise(resolve => answers.push(body =>
    resolve(new Response(JSON.stringify(body), { status: 200, headers: { "Content-Type": "application/json" } }))))));
  changeCrawlOption("Which posts", "dates");
  changeCrawlOption("From", "2026-12-20");
  await act(async () => { vi.advanceTimersByTime(500); });
  await act(async () => answers[0]({ searching: 0.42 }));
  expect(host.textContent).toContain("Finding these dates at your provider… 42%");
  await act(async () => answers[1]({ ...small, seconds: 50, speed_measured: false }));
  expect(host.textContent).toContain("50,000 headers");
  expect(host.textContent).toContain("cautious guess");
  expect(answers).toHaveLength(2);
});

it("crawls whole local days, including the last one", async () => {
  const { enqueue } = await openCrawlOptions();
  changeCrawlOption("Which posts", "dates");
  expect(button("Crawl these posts").disabled).toBe(true);
  changeCrawlOption("From", "2026-12-20");
  changeCrawlOption("To (optional)", "2026-12-19");
  expect(button("Crawl these posts").disabled).toBe(true);
  expect(host.textContent).toContain("The last day must not be before the first.");
  changeCrawlOption("To (optional)", "2026-12-21");
  await click("Crawl these posts");
  const local = (day: number) => new Date(2026, 11, day).getTime() / 1000;
  expect(enqueue.mock.calls).toEqual([[{ kind: "header_crawl", payload: { ...crawlIds, since_utc: local(20), until_utc: local(22) } }]]);
});

it("blocks invalid custom ranges before following and queues inclusive bounds", async () => {
  const { create, enqueue } = await openCrawlOptions(false);
  changeCrawlOption("Which posts", "range");
  changeCrawlOption("First article", "0");
  changeCrawlOption("Last article", "8");
  expect(button("Follow and crawl").disabled).toBe(true);
  changeCrawlOption("First article", "9");
  expect(button("Follow and crawl").disabled).toBe(true);
  expect(host.textContent).toContain("The last must not be below the first.");
  await click("Follow and crawl");
  expect(create).not.toHaveBeenCalled();
  expect(enqueue).not.toHaveBeenCalled();
  changeCrawlOption("Last article", "9");
  await click("Follow and crawl");
  expect(enqueue.mock.calls).toEqual([[{ kind: "header_crawl", payload: { ...crawlIds, range_start: 9, range_end: 9 } }]]);
});

it("queues older headers directly for a followed group with the selected count", async () => {
  const { create, enqueue } = await openCrawlOptions();
  changeCrawlOption("Which posts", "older");
  changeCrawlOption("How many", "1000000");
  await click("Crawl these posts");
  expect(create).toHaveBeenCalledWith({ endpoint_id: "3", group_name: group.group_name, followed: true });
  expect(enqueue.mock.calls).toEqual([[{ kind: "header_crawl", payload: { ...crawlIds, direction: "backward", backfill_count: 1000000 } }]]);
});

it("allows a default backfill immediately after following and queuing a forward crawl", async () => {
  const { create, enqueue, callbacks } = await openCrawlOptions(false);
  expect(host.textContent).not.toContain("Older posts only");
  await click("Follow and crawl");
  changeCrawlOption("Which posts", "older");
  await click("Crawl these posts");
  expect(enqueue.mock.calls).toEqual([
    [{ kind: "header_crawl", payload: { ...crawlIds, initial_window: 50000 } }],
    [{ kind: "header_crawl", payload: { ...crawlIds, direction: "backward", backfill_count: 50000 } }],
  ]);
  expect(create).toHaveBeenCalledOnce();
  expect(callbacks.onJobChanged).toHaveBeenCalledTimes(2);
  await click("Show this crawl");
  expect(host.querySelector('.group-panel [aria-selected="true"]')!.textContent).toBe("Crawls");
});

it("syncs descriptions only after the user opts in", async () => {
  const client = new ApiClient();
  vi.spyOn(client, "searchGroupDirectory").mockResolvedValue({ items: [], total: 0, last_synced_utc: 1 });
  const sync = vi.spyOn(client, "syncGroupDirectory").mockResolvedValue({ endpoints: [] });
  mount(client);
  await click("Find groups");
  const descriptions = checkbox("Also load descriptions (slower)");
  expect(descriptions.checked).toBe(false);
  await click("Update now");
  expect(sync).toHaveBeenLastCalledWith(expect.objectContaining({ include_descriptions: false }));
  act(() => descriptions.click());
  await click("Update now");
  expect(sync).toHaveBeenLastCalledWith(expect.objectContaining({ include_descriptions: true }));
  expect(host.textContent).toContain("Last updated");
});

it("tells a list that was never loaded from a search without a result", async () => {
  const client = new ApiClient();
  const search = vi.spyOn(client, "searchGroupDirectory").mockResolvedValue({ items: [], total: 0, last_synced_utc: null });
  vi.spyOn(client, "syncGroupDirectory").mockResolvedValue({ endpoints: [] });
  mount(client);
  await click("Find groups");
  expect(host.querySelector(".group-directory .empty-note")!.textContent).toContain("have not been loaded yet");
  expect(host.querySelector(".group-directory .pager")).toBeNull();
  search.mockResolvedValue({ items: [], total: 0, last_synced_utc: 1 });
  await click("Update now");
  expect(host.querySelector(".group-directory .empty-note")!.textContent).toBe("No group matches.");
});

it("debounces directory searches and shows only available metadata for each group", async () => {
  vi.useFakeTimers();
  const client = new ApiClient();
  const search = vi.spyOn(client, "searchGroupDirectory").mockResolvedValue({ items: [entry, { ...entry,
    group_name: "alt.indexed", description: "Indexed photos", catalog_stats: {
      photos: 4, videos: 0, archives: 1, nzb: 0, unidentified: 0, total_files: 5 } }],
    total: 2, last_synced_utc: null });
  mount(client);
  await click("Find groups");
  const panel = host.querySelector('[role="tabpanel"]:not([hidden])')!;
  const input = panel.querySelector<HTMLInputElement>('input[type="search"]')!;
  act(() => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, "photos");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  expect(search).toHaveBeenCalledTimes(1);
  await act(async () => { vi.advanceTimersByTime(250); });
  expect(search).toHaveBeenLastCalledWith(expect.objectContaining({ q: "photos", offset: 0 }));
  const [unknown, indexed] = panel.querySelectorAll("li");
  expect(unknown.textContent).toContain("120 headers");
  expect(unknown.textContent).not.toMatch(/\d photos|videos|archives|unidentified/i);
  expect(indexed.textContent).toContain("Indexed photos");
  expect(indexed.textContent).toContain("4 photos");
  expect(indexed.textContent).toContain("1 archive");
});

it("keeps the groups on screen while the next search runs, and shows only the newest answer", async () => {
  vi.useFakeTimers();
  const client = new ApiClient();
  const answers: ((page: DirectorySearchPageDto) => void)[] = [];
  vi.spyOn(client, "searchGroupDirectory").mockImplementation(() => new Promise(resolve => { answers.push(resolve); }));
  const named = (group_name: string) => ({ items: [{ ...entry, group_name }], total: 1, last_synced_utc: 1 });
  mount(client);
  await click("Find groups");
  const panel = host.querySelector('[role="tabpanel"]:not([hidden])')!;
  expect(panel.textContent).toContain("Loading groups…");
  await act(async () => answers[0](named("alt.first")));
  const input = panel.querySelector<HTMLInputElement>('input[type="search"]')!;
  for (const text of ["tr", "trains"]) {
    act(() => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, text);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => { vi.advanceTimersByTime(250); });
  }
  expect(answers).toHaveLength(3);
  expect(panel.textContent).toContain("alt.first");
  expect(panel.textContent).not.toContain("Loading groups…");
  expect(panel.querySelector("ul")!.getAttribute("aria-busy")).toBe("true");
  await act(async () => answers[2](named("alt.trains")));
  await act(async () => answers[1](named("alt.trash")));
  expect(panel.textContent).toContain("alt.trains");
  expect(panel.textContent).not.toContain("alt.trash");
  expect(panel.querySelector("ul")!.getAttribute("aria-busy")).toBe("false");
});

it("pages directory results and returns to the first page when filtering", async () => {
  const client = new ApiClient();
  const search = vi.spyOn(client, "searchGroupDirectory").mockResolvedValue({ items: [entry], total: 26, last_synced_utc: null });
  mount(client);
  await click("Find groups");
  await click("Next");
  expect(search).toHaveBeenLastCalledWith(expect.objectContaining({ offset: 25, limit: 25 }));
  expect(button("Next").disabled).toBe(true);
  await act(async () => {
    const show = host.querySelector<HTMLSelectElement>('select[aria-label="Show"]')!;
    show.value = "indexed";
    show.dispatchEvent(new Event("change", { bubbles: true }));
  });
  expect(search).toHaveBeenLastCalledWith(expect.objectContaining({ crawled_only: true, offset: 0 }));
  expect(button("Previous").disabled).toBe(true);
});

it("follows a group at its available provider and starts it everywhere", async () => {
  const client = new ApiClient();
  vi.spyOn(client, "searchGroupDirectory").mockResolvedValue({ items: [{ ...entry, group_id: null, endpoint_ids: ["4", "3"] }],
    total: 1, last_synced_utc: null });
  const create = vi.spyOn(client, "createGroup").mockResolvedValue({ group, epoch_id: "18" });
  const start = vi.spyOn(client, "startGroup").mockResolvedValue(workSchedule);
  const callbacks = mount(client);
  await click("Find groups");
  await press("Follow and start alt.photos");
  expect(create).toHaveBeenCalledWith({ endpoint_id: "3", group_name: group.group_name, followed: true });
  expect(start).toHaveBeenCalledWith("7");
  expect(callbacks.onJobChanged).toHaveBeenCalledOnce();
  expect(callbacks.onStatus).toHaveBeenCalledWith("Crawling alt.photos. Its progress is under Your groups.");
});

it("adds a group by its name under Find groups only", async () => {
  const client = new ApiClient();
  vi.spyOn(client, "searchGroupDirectory").mockResolvedValue({ items: [], total: 0, last_synced_utc: null });
  const create = vi.spyOn(client, "createGroup").mockResolvedValue({ group, epoch_id: "18" });
  const callbacks = mount(client);
  expect(host.textContent).not.toContain("Add a group by name");
  await click("Find groups");
  expect(host.textContent).toContain("Add a group by name");
  const name = host.querySelector<HTMLInputElement>('input[name="group"]')!;
  act(() => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(name, "alt.photos");
    name.dispatchEvent(new Event("input", { bubbles: true }));
  });
  const start = vi.spyOn(client, "startGroup").mockResolvedValue(workSchedule);
  await click("Only follow");
  expect(create).toHaveBeenCalledWith({ endpoint_id: "3", group_name: "alt.photos", followed: true });
  expect(start).not.toHaveBeenCalled();
  type(name, "alt.photos");
  await click("Follow and start");
  expect(start).toHaveBeenCalledWith("7");
  expect(host.textContent).toContain("Crawling alt.photos.");
  await click("Browse alt.photos");
  expect(callbacks.onBrowse).toHaveBeenCalledWith("7");
});

function type(input: HTMLInputElement, text: string) {
  act(() => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, text);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}
const key = (input: HTMLInputElement, name: string) => {
  const event = new KeyboardEvent("keydown", { key: name, bubbles: true, cancelable: true });
  act(() => { input.dispatchEvent(event); });
  return event.defaultPrevented;
};

it("suggests newsgroups while a name is typed, and adds the chosen one", async () => {
  vi.useFakeTimers();
  const client = new ApiClient();
  const named = (group_name: string, endpoint_ids = ["3"]) => ({ ...entry, group_id: null, group_name, endpoint_ids });
  const search = vi.spyOn(client, "searchGroupDirectory").mockResolvedValue({ last_synced_utc: 1, total: 3,
    items: [named("alt.example"), named("alt.switched-off", ["9"]), named("alt.binaries.example")] });
  const create = vi.spyOn(client, "createGroup").mockResolvedValue({ group, epoch_id: "18" });
  mount(client);
  await click("Find groups");
  const input = host.querySelector<HTMLInputElement>('input[name="group"]')!;
  const options = () => [...host.querySelectorAll('[role="option"]')].map(o => o.querySelector(".group-suggestion-name")!.textContent);
  search.mockClear();
  type(input, "e");
  await act(async () => { vi.advanceTimersByTime(500); });
  expect(search).not.toHaveBeenCalled();
  type(input, "ex"); type(input, "exam");
  await act(async () => { vi.advanceTimersByTime(500); });
  expect(search.mock.calls.map(([query]) => [query.q, query.sort])).toEqual([["exam", "best_match"]]);
  expect(options()).toEqual(["alt.example", "alt.binaries.example"]);
  expect(host.querySelector('[role="option"] b')!.textContent).toBe("exam");
  expect(input.getAttribute("aria-expanded")).toBe("true");
  expect(host.querySelector('[role="option"][aria-selected="true"]')).toBeNull();

  expect(key(input, "Enter")).toBe(false);
  key(input, "ArrowDown"); key(input, "ArrowDown");
  expect(document.getElementById(input.getAttribute("aria-activedescendant")!)!.textContent).toContain("alt.binaries.example");
  expect(key(input, "Enter")).toBe(true);
  expect(input.value).toBe("alt.binaries.example");
  expect(options()).toEqual([]);
  await act(async () => { vi.advanceTimersByTime(500); });
  expect(search).toHaveBeenCalledTimes(1);
  await click("Only follow");
  expect(create).toHaveBeenCalledWith({ endpoint_id: "3", group_name: "alt.binaries.example", followed: true });
});

it("takes the provider that has the suggested newsgroup, and closes the suggestions with Escape", async () => {
  vi.useFakeTimers();
  const client = new ApiClient();
  vi.spyOn(client, "searchGroupDirectory").mockResolvedValue({ last_synced_utc: 1, total: 1,
    items: [{ ...entry, group_id: null, group_name: "alt.binaries.example", endpoint_ids: ["4"] }] });
  act(() => root.render(<GroupDirectory client={client} providers={[provider, { ...provider, endpoint_id: "4", name: "Second" }]}
    refresh={vi.fn()} onJobChanged={vi.fn()} onBrowse={vi.fn()} onProviders={vi.fn()} onStatus={vi.fn()} />));
  const input = host.querySelector<HTMLInputElement>('input[name="group"]')!;
  const chosen = host.querySelector<HTMLSelectElement>('select[name="provider"]')!;
  type(input, "example");
  await act(async () => { vi.advanceTimersByTime(500); });
  expect(host.querySelector('[role="option"]')!.textContent).toContain("Only on Second");
  expect(key(input, "Escape")).toBe(true);
  expect(host.querySelector('[role="option"]')).toBeNull();
  expect(chosen.value).toBe("3");
  key(input, "ArrowDown");
  await act(async () => { vi.advanceTimersByTime(500); });
  await act(async () => host.querySelector<HTMLElement>('[role="option"]')!.click());
  expect(input.value).toBe("alt.binaries.example");
  expect(chosen.value).toBe("4");
});

function withSchedule(client: ApiClient, change: Partial<WorkScheduleResponse> = {}) {
  vi.spyOn(client, "getWorkSchedule").mockResolvedValue({ ...workSchedule, ...change });
}
const plan = workSchedule.groups[0];
const source = { ...plan.sources[0], endpoint_id: "3" };
const settle = () => act(async () => {});

it("opens the files of a group from its header", async () => {
  const callbacks = mount(new ApiClient());
  await click("Browse alt.photos");
  expect(callbacks.onBrowse).toHaveBeenCalledWith("7");
});

it("shows all crawls of a group as one and stops them together", async () => {
  const client = new ApiClient();
  withSchedule(client);
  let answer = () => {};
  const stop = vi.spyOn(client, "pauseWork").mockImplementation(() => new Promise(done => { answer = () => done({ ...workSchedule,
    schedule: { ...workSchedule.schedule, groups: { "7": { until_utc: null } } } }); }));
  const callbacks = mount(client, group, [crawlJob("running", 100, 1000), crawlJob("running", 200, 1000), crawlJob("queued", 0, null),
    crawlJob("running", 5, 10, "8"), crawlJob("running", 7, 10, "7", "file_download")]);
  await settle();
  const status = host.querySelector(".group-status")!;
  expect(status.textContent).toContain("15% · 300 of 2,000 headers");
  expect(status.textContent).toContain("1 crawl waiting");
  expect(status.querySelector("progress")!.value).toBe(15);
  await press("Stop alt.photos");
  expect(stop).toHaveBeenCalledWith({ scope: "group", id: "7" }, null);
  expect(labelled("Stop alt.photos").textContent).toBe("Stopping…");
  await act(async () => answer());
  expect(callbacks.onJobChanged).toHaveBeenCalledOnce();
});

it("starts a stopped group and says why a started one waits", async () => {
  const client = new ApiClient();
  withSchedule(client, { schedule: { ...workSchedule.schedule, groups: { "7": { until_utc: null } } } });
  const start = vi.spyOn(client, "startGroup").mockResolvedValue({ ...workSchedule, scan_hold: "low_disk", groups: [{ ...plan, started: true }] });
  mount(client);
  await settle();
  expect(host.querySelector(".group-now")!.textContent).toBe("Stopped");
  // Both bars keep their place while there is nothing to show.
  expect(host.querySelectorAll(".group-status .meter[data-none]")).toHaveLength(2);
  await press("Start alt.photos");
  expect(start).toHaveBeenCalledWith("7");
  expect(host.querySelector(".group-now")!.textContent).toBe("WaitingDisk almost fullStopped because the disk is almost full.");
  labelled("Stop alt.photos");
});

it("stops one group for the chosen time and starts it again (AID-018)", async () => {
  const client = new ApiClient();
  withSchedule(client);
  const stop = vi.spyOn(client, "pauseWork").mockResolvedValue({ ...workSchedule,
    schedule: { ...workSchedule.schedule, groups: { "7": { until_utc: 1_700_003_600 } } } });
  const start = vi.spyOn(client, "startGroup").mockResolvedValue({ ...workSchedule, groups: [{ ...plan, started: true }] });
  mount(client);
  await settle();
  await click("Settings");
  await act(async () => {
    const lengths = labelled("Stop alt.photos for a while") as HTMLSelectElement;
    lengths.value = "60";
    lengths.dispatchEvent(new Event("change", { bubbles: true }));
  });
  expect(stop).toHaveBeenCalledWith({ scope: "group", id: "7" }, 60);
  expect(host.querySelector(".group-status")!.textContent).toMatch(/^StoppedUntil .+/);
  await press("Start alt.photos");
  expect(start).toHaveBeenCalledWith("7");
  expect(host.querySelector(".group-now")!.textContent).toBe("Starting");
});

it("joins how far each provider was read, and names the one that failed", async () => {
  const read_back = { epoch_id: "3", reached: "more" as const, covered: 420, articles: 1000,
    oldest_post_utc: null, keep_days: null, updated_utc: 1_700_000_000 };
  const cadence = { interval_secs: 900, next_due_utc: 1, last_completed_utc: 1, last_new_articles: 3, error_streak: 1 };
  const client = new ApiClient();
  withSchedule(client, { groups: [{ ...plan, sources: [
    { ...source, cadence: cadence as never, read_back, oldest_post_utc: Date.UTC(2023, 5, 5, 12) / 1000 },
    { ...source, endpoint_id: "4", read_back: { ...read_back, covered: 80 }, oldest_post_utc: Date.UTC(2024, 2, 3, 12) / 1000 }] }] });
  mount(client);
  await settle();
  const status = host.querySelector(".group-status")!;
  // Each account numbers the same posts in its own way, so the row shows the one that has read the most.
  expect(status.querySelector(".meter-share")!.textContent).toBe("42%");
  expect(status.querySelector(".meter-count")!.textContent).toBe("420 of 1,000");
  expect(status.querySelector<HTMLElement>(".meter")!.title).toMatch(/Primary\t42%, back to .*\n.*\t8%, back to /);
  expect(status.textContent).toContain("The last crawl from Primary failed");
  const days = [Date.UTC(2023, 5, 5, 12), Date.UTC(2024, 2, 3, 12)].map(time => formatDay(time / 1000));
  expect(status.textContent).toContain(`Crawled back to ${days[0]} at Primary and ${days[1]}`);
  await click("Settings");
  const sources = Array.from(host.querySelectorAll(".group-sources > li > p:not(.group-problem)"), facts => facts.textContent);
  expect(sources[0]).toContain(`Crawled back to ${days[0]} · 42% of the newsgroup read`);
  expect(sources[1]).toContain(`Crawled back to ${days[1]} · 8% of the newsgroup read`);
});

it("follows the defaults until a group gets its own settings", async () => {
  const client = new ApiClient();
  withSchedule(client);
  const save = vi.spyOn(client, "updateGroupRefresh").mockImplementation(async (_, settings) => ({ ...workSchedule, groups: [{ ...plan, settings }] }));
  const callbacks = mount(client);
  await settle();
  await click("Settings");
  const choose = (label: string) => Array.from(host.querySelectorAll("label")).find(l => l.firstChild?.textContent === label)!.control as HTMLSelectElement;
  expect(choose("Automatic refresh").selectedOptions[0].textContent).toBe("Default (on)");
  expect(choose("Headers per refresh").selectedOptions[0].textContent).toBe("Default (500,000)");
  await click("default refresh");
  expect(callbacks.onSettings).toHaveBeenCalledWith("Automation");
  const nothing = { auto_refresh: null, headers_per_refresh: null, read_older: null, providers: null };
  await act(async () => changeCrawlOption("Automatic refresh", "off"));
  expect(save).toHaveBeenLastCalledWith("7", { ...nothing, auto_refresh: false });
  changeCrawlOption("Headers per refresh", "own");
  changeCrawlOption("Number of headers", "10");
  expect(button("Save").disabled).toBe(true);
  changeCrawlOption("Number of headers", "20000");
  await click("Save");
  expect(save).toHaveBeenLastCalledWith("7", { ...nothing, auto_refresh: false, headers_per_refresh: { most: 20000 } });
  await click("Use the defaults");
  expect(save).toHaveBeenLastCalledWith("7", nothing);
  expect(host.textContent).toContain("These follow the");
});

it("puts the groups in crawl order and lets them take turns again", async () => {
  const client = new ApiClient();
  const groups = ["7", "8", "9"].map(id => ({ group_id: id, group_name: "alt.g" + id, followed: true }));
  withSchedule(client, { crawl_order: [] });
  const order = vi.spyOn(client, "updateCrawlOrder").mockImplementation(async crawl_order => ({ ...workSchedule, crawl_order }));
  mount(client, groups);
  await settle();
  await click("Set order…");
  await press("Move alt.g8 up");
  expect(order).toHaveBeenLastCalledWith(["8", "7", "9"]);
  expect(document.activeElement).toBe(labelled("Move alt.g8 down"));
  await press("Move alt.g9 to the top");
  expect(order).toHaveBeenLastCalledWith(["9", "8", "7"]);
  expect(Array.from(host.querySelectorAll(".order-list strong"), e => e.textContent)).toEqual(["alt.g9", "alt.g8", "alt.g7"]);
  await click("Done");
  expect(Array.from(host.querySelectorAll(".group-place"), e => e.textContent)).toEqual(["1", "2", "3"]);
  await click("Set order…");
  await click("Take turns instead");
  expect(order).toHaveBeenLastCalledWith([]);
});

it("starts one group while another is still stopping, and keeps the newest answer", async () => {
  const client = new ApiClient();
  const groups = ["7", "8"].map(id => ({ group_id: id, group_name: "alt.g" + id, followed: true }));
  withSchedule(client, { groups: groups.map(g => ({ ...plan, ...g })) });
  let stopped!: (data: WorkScheduleResponse) => void;
  vi.spyOn(client, "pauseWork").mockReturnValue(new Promise(resolve => { stopped = resolve; }));
  const start = vi.spyOn(client, "startGroup").mockResolvedValue({ ...workSchedule, groups: groups.map(g => ({ ...plan, ...g, started: g.group_id === "8" })) });
  mount(client, groups, [crawlJob("running", 1, 10)]);
  await settle();
  await press("Stop alt.g7");
  expect(labelled("Stop alt.g7")).toHaveProperty("disabled", true);
  expect(labelled("Start alt.g8")).toHaveProperty("disabled", false);
  await press("Start alt.g8");
  expect(start).toHaveBeenCalledWith("8");
  expect(labelled("Stop alt.g8")).toHaveProperty("disabled", false);
  await act(async () => stopped(workSchedule));
});

it("lets you choose how many groups are crawled at once, and says that the others wait", async () => {
  const client = new ApiClient();
  const groups = ["7", "8"].map(id => ({ group_id: id, group_name: "alt.g" + id, followed: true }));
  const planned = { groups: groups.map(g => ({ ...plan, ...g, started: true })) };
  withSchedule(client, planned);
  const save = vi.spyOn(client, "updateGroupsAtOnce").mockImplementation(async groups_at_once =>
    ({ ...workSchedule, ...planned, schedule: { ...workSchedule.schedule, groups_at_once } }));
  mount(client, groups, [crawlJob("running", 1, 10)]);
  await settle();
  const status = () => host.querySelectorAll(".group-status")[1].textContent;
  expect(status()).toContain("Starting");
  await act(async () => {
    const atOnce = labelled("Groups crawled at once") as HTMLSelectElement;
    atOnce.value = "1";
    atOnce.dispatchEvent(new Event("change", { bubbles: true }));
  });
  expect(save).toHaveBeenCalledWith(1);
  expect(status()).toContain("Waiting for its turn");
});

it("crawls a group only from the accounts chosen for it", async () => {
  const client = new ApiClient();
  const both = (used: string[]) => ["3", "4"].map(id => ({ ...source, endpoint_id: id, used: used.includes(id) }));
  withSchedule(client, { groups: [{ ...plan, sources: both(["3", "4"]) }] });
  const save = vi.spyOn(client, "updateGroupRefresh").mockImplementation(async (_, settings) =>
    ({ ...workSchedule, groups: [{ ...plan, settings, sources: both(settings.providers ?? ["3", "4"]) }] }));
  mount(client);
  await settle();
  await click("Settings");
  await act(async () => checkbox("Provider 4").click());
  expect(save).toHaveBeenLastCalledWith("7", { ...plan.settings, providers: ["3"] });
  expect(host.querySelectorAll(".group-sources > li > p")[1].textContent).toContain("Not crawled from here");
  // One account has to stay.
  expect(checkbox("Primary").disabled).toBe(true);
  await act(async () => checkbox("Provider 4").click());
  expect(save).toHaveBeenLastCalledWith("7", plan.settings);
});

it("turns the settings button into one that closes them", async () => {
  mount(new ApiClient());
  const icon = button("Settings").innerHTML;
  await click("Settings");
  const close = labelled("Close settings of alt.photos");
  expect(close.textContent).toBe("Close");
  expect(close.innerHTML).not.toBe(icon);
  await click("Close");
  expect(host.querySelector(".group-panel")).toBeNull();
  expect(button("Settings").getAttribute("aria-expanded")).toBe("false");
});

it("removes a large group without counting it first", async () => {
  await withDialogs(async () => {
    const client = new ApiClient();
    vi.spyOn(client, "getWorkSchedule").mockResolvedValue(workSchedule);
    const count = vi.spyOn(client, "planGroupRemoval").mockReturnValue(new Promise(() => {}));
    let removed!: () => void;
    const remove = vi.spyOn(client, "removeGroup").mockReturnValue(new Promise((_, reject) => { removed = () => reject(new Error("The drive is full.")); }));
    mount(client, { ...group, catalog_stats: { photos: 2_000_000, videos: 0, archives: 0, nzb: 0, unidentified: 0, total_files: 2_000_000 } });
    await click("Settings");
    await click("Remove…");
    expect(count).not.toHaveBeenCalled();
    expect(host.querySelector("dialog")!.textContent).toContain("It lists 2,000,000 files.");
    await click("Count what would be removed");
    expect(count).toHaveBeenCalledOnce();
    await act(async () => checkbox("Also delete the downloaded files from disk").click());
    await click("Remove group");
    expect(remove).toHaveBeenCalledWith("7", { confirmed: true, delete_local_copies: true, override_protections: false });
    expect(host.querySelector("dialog")).toBeNull();
    expect(host.querySelector(".group-main")).toBeNull();
    await act(async () => removed());
    expect(host.querySelector('[role="alert"]')!.textContent).toBe("alt.photos: The drive is full.");
    expect(host.querySelector(".group-main")!.textContent).toContain("alt.photos");
  });
});

it("hides a group as soon as it is removed, and shows it again with the reason if that fails later", async () => {
  await withDialogs(async () => {
    const client = new ApiClient();
    vi.spyOn(client, "getWorkSchedule").mockResolvedValue(workSchedule);
    vi.spyOn(client, "planGroupRemoval").mockReturnValue(new Promise(() => {}));
    vi.spyOn(client, "removeGroup").mockResolvedValue({ work: { id: "1", kind: "remove_group", label: "alt.photos", started_at_utc: 1, state: "running", stopping: false, done: 0, total: 9, result: null, error: null } });
    mount(client, { ...group, removal_error: "The last removal failed." });
    await click("Settings");
    await click("Remove…");
    await click("Remove group");
    const rows = () => host.querySelectorAll(".group-main").length;
    expect(rows()).toBe(0);
    // The list that comes next may be from before the removal began.
    await act(async () => { mount(client, { ...group }); });
    expect(rows()).toBe(0);
    await act(async () => { mount(client, []); });
    expect(rows()).toBe(0);
    await act(async () => { mount(client, { ...group, removal_error: "It was not removed completely. Remove it again to go on." }); });
    expect(host.querySelector(".group-problem")!.textContent).toContain("Remove it again to go on.");
    expect(button("Settings").disabled).toBe(false);
  });
});

it("lists no ended crawls of groups that were removed", () => {
  const jobs = [crawlJob("cancelled", 1, 9, "8"), crawlJob("succeeded", 9, 9, "7"), crawlJob("running", 2, 9, "9"), crawlJob("succeeded", 3, 3, "8", "file_download")];
  // A crawl that goes on belongs to a group that the list does not have yet.
  expect(withoutRemovedGroups(jobs, [group])).toEqual(jobs.slice(1));
  expect(withoutRemovedGroups(jobs, null)).toEqual(jobs);
});

it("shows each group's name once, and icons with hidden names for its files", () => {
  const stats = { photos: 1, videos: 2, archives: 0, nzb: 4, unidentified: 3, total_files: 10 };
  localStorage.setItem("bindiggity.groupDetail", "detailed");
  onTestFinished(() => localStorage.clear());
  mount(new ApiClient(), [{ ...group, description: "Alt.Photos.", catalog_stats: stats }, { ...group, group_id: "8", group_name: "alt.trains", description: "Trains and stations" }]);
  expect(host.querySelectorAll(".group-description")).toHaveLength(1);
  const files = host.querySelector(".group-files")!;
  files.querySelectorAll(".visually-hidden").forEach(hidden => hidden.remove());
  expect(files.textContent).toBe("12–43");
});

it("shows more or less of each group, and remembers how much", async () => {
  onTestFinished(() => localStorage.clear());
  const client = new ApiClient();
  const source = { endpoint_id: "3", epoch_id: "18", used: true, reading_older: false, oldest_post_utc: 1_700_000_000, read_back: null, cadence: null };
  vi.spyOn(client, "getWorkSchedule").mockResolvedValue({ ...workSchedule, groups: workSchedule.groups.map(plan => ({ ...plan, group_id: "7", sources: [source] })) } as WorkScheduleResponse);
  const groups = [{ ...group, endpoint_ids: ["3"] }, { ...group, group_id: "8", group_name: "alt.trains" }];
  mount(client, groups);
  await act(async () => {});
  const row = () => host.querySelector(".group-main")!;
  const view = labelled("How much each group shows") as HTMLSelectElement;
  const choose = (value: string) => act(() => { view.value = value; view.dispatchEvent(new Event("change", { bubbles: true })); });
  // On the line of the name. Below it come the files, then the progress, then the buttons.
  expect(row().querySelector(".group-name > .group-origin")!.textContent).toBe("Primary");
  expect([...row().children].map(part => part.className.split(" ").at(-1))).toEqual(["group-identity", "group-files-none", "group-status", "row-actions"]);
  expect(row().querySelector(".fact-block")).toBeNull();
  choose("compact");
  expect(row().querySelector(".group-origin, .group-reach")).toBeNull();
  // Its buttons keep their names.
  expect(row().querySelector(".group-settings")!.getAttribute("aria-label")).toBe("Settings of alt.photos");
  choose("detailed");
  // All of the usual row, and below it a line for each account and one for the newsgroup.
  expect(row().querySelector(".group-name > .group-origin")!.textContent).toBe("Primary");
  const [account, whole] = [...row().querySelectorAll(".fact-line")];
  expect(account.querySelector("strong")!.textContent).toBe("Primary");
  expect(account.textContent).toMatch(/Oldest post read.*2023.*Last crawl/);
  expect([...whole.querySelectorAll("dt")].map(label => label.textContent)).toEqual(
    ["Files in all", "New in this crawl", "Refreshes", "Next refresh", "Headers a refresh", "Older posts", "Keeps posts", "This crawl ends"]);
  expect(localStorage.getItem("bindiggity.groupDetail")).toBe("detailed");
});

it("says that the settings load, and why they could not be read, instead of leaving them blank", async () => {
  const client = new ApiClient();
  let fail!: () => void;
  const read = vi.spyOn(client, "getWorkSchedule").mockReturnValue(new Promise((_, reject) => { fail = () => reject(new Error("The catalog is busy.")); }));
  mount(client);
  await click("Settings");
  const panel = () => host.querySelector(".group-panel")!.textContent;
  expect(panel()).toContain("Loading its settings…");
  await act(async () => fail());
  expect(panel()).toContain("Its settings could not be read.");
  expect(host.querySelector('[role="alert"]')!.textContent).toContain("The catalog is busy.");
  read.mockResolvedValue({ ...workSchedule, groups: [] });
  await click("Retry");
  expect(host.querySelector('[role="alert"]')).toBeNull();
  expect(panel()).toContain("Follow this newsgroup to refresh it by itself.");
});

it("unfollows a group and offers a working standalone Undo", async () => {
  const client = new ApiClient();
  const follow = vi.spyOn(client, "setGroupFollowed").mockResolvedValue(group);
  const { refresh } = mount(client);
  await click("Settings");
  await click("Unfollow");
  expect(follow).toHaveBeenLastCalledWith("7", false);
  expect(host.textContent).toContain("Unfollowed alt.photos");
  await click("Undo");
  expect(follow).toHaveBeenLastCalledWith("7", true);
  expect(refresh).toHaveBeenCalledTimes(2);
});

async function withDialogs(run: () => Promise<void>) {
  const proto = HTMLDialogElement.prototype;
  const shim = !proto.showModal;
  if (shim) {
    proto.showModal = function () { this.open = true; };
    proto.close = function () { this.open = false; };
  }
  try { await run(); }
  finally {
    if (shim) {
      Reflect.deleteProperty(proto, "showModal");
      Reflect.deleteProperty(proto, "close");
    }
  }
}

it("reviews exact removal metrics and confirms with both deletion options off by default", async () => {
  await withDialogs(async () => {
    const client = new ApiClient();
    const plan = vi.spyOn(client, "planGroupRemoval").mockResolvedValue({ ...group, exclusive_files: 11,
      exclusive_articles: 22, emptied_sets: 3, shared_files_preserved: 4, active_jobs: 5,
      protected_files: 6, bookmarked_files: 7, local_copies_count: 8, local_copies_bytes: 9000 });
    const remove = vi.spyOn(client, "removeGroup").mockResolvedValue({ ...group, deleted_files: 11, deleted_articles: 22,
      deleted_sets: 3, shared_files_preserved: 4, deleted_file_ids: [], deleted_local_paths: [],
      meta: { semantic_version: 1, catalog_revision: 2, policy_generation: 1 } });
    const callbacks = mount(client);
    await click("Settings");
    await click("Remove…");
    expect(plan).toHaveBeenCalledWith("7", expect.any(AbortSignal));
    expect(remove).not.toHaveBeenCalled();
    expect(Array.from(host.querySelectorAll("dialog dd"), dd => dd.textContent)).toEqual(["11","22","3","4","5","6","7","8 (9 KB)"]);
    expect(checkbox("Also delete the downloaded files from disk").checked).toBe(false);
    expect(checkbox("Also remove protected and bookmarked files").checked).toBe(false);
    await click("Cancel");
    expect(document.activeElement).toBe(button("Remove…"));
    await click("Remove…");
    await click("Remove group");
    expect(remove).toHaveBeenCalledWith("7", { confirmed: true, delete_local_copies: false, override_protections: false });
    expect(callbacks.refresh).toHaveBeenCalledOnce();
    expect(callbacks.onJobChanged).toHaveBeenCalledOnce();
    expect(callbacks.onGroupRemoved).toHaveBeenCalledOnce();
    expect(callbacks.onStatus).toHaveBeenCalledWith("Removed alt.photos.");
  });
});

const named = (id: string, group_name: string, files: number): NewsgroupDto => ({ group_id: id, group_name, followed: true,
  catalog_stats: { photos: files, videos: 0, archives: 0, nzb: 0, unidentified: 0, total_files: files } });
const shownGroups = () => Array.from(host.querySelectorAll(".group-open"), open => open.lastChild!.textContent);
const crawlFrom = (id: string, epoch: string, state: DurableJobDto["state"], more: Partial<DurableJobDto> = {}): DurableJobDto =>
  ({ ...crawlJob(state, 10, 100), job_id: id, payload_json: JSON.stringify({ group_id: "7", group_name: "alt.photos", epoch_id: epoch, refresh: true }), ...more });

it("shows only the groups in the chosen state, and says how many there are", async () => {
  const client = new ApiClient();
  withSchedule(client, { groups: [], schedule: { ...workSchedule.schedule, groups: { "9": { until_utc: null } } } });
  mount(client, [named("7", "alt.a", 1), named("8", "alt.b", 1), named("9", "alt.c", 1)],
    [crawlJob("running", 1, 10, "7"), { ...crawlJob("failed", 1, 10, "8"), last_error: "The provider refused the login." }]);
  await settle();
  const filters = host.querySelector('[aria-label="Show groups"]')!;
  expect(Array.from(filters.children, filter => filter.textContent)).toEqual(["All3", "Crawling1", "Waiting0", "Stopped1", "Problems1"]);
  await click("Crawling1");
  expect(shownGroups()).toEqual(["alt.a"]);
  await click("Stopped1");
  expect(shownGroups()).toEqual(["alt.c"]);
  await click("Problems1");
  expect(shownGroups()).toEqual(["alt.b"]);
  expect(host.querySelector(".group-problem")!.textContent).toContain("The provider refused the login.");
  await click("Waiting0");
  await click("Show all");
  expect(shownGroups()).toHaveLength(3);
});

it("sorts the groups by name or number of files, and remembers it", async () => {
  onTestFinished(() => localStorage.removeItem("bindiggity.groupSort"));
  const client = new ApiClient();
  withSchedule(client, { crawl_order: ["8", "7", "9"] });
  mount(client, [named("7", "alt.a", 5), named("8", "alt.c", 9), named("9", "alt.b", 20)]);
  await settle();
  expect(shownGroups()).toEqual(["alt.c", "alt.a", "alt.b"]);
  const sortBy = (value: string) => act(async () => {
    const sort = labelled("Sort groups") as HTMLSelectElement;
    sort.value = value;
    sort.dispatchEvent(new Event("change", { bubbles: true }));
  });
  await sortBy("name");
  expect(shownGroups()).toEqual(["alt.a", "alt.b", "alt.c"]);
  await sortBy("files");
  expect(shownGroups()).toEqual(["alt.b", "alt.c", "alt.a"]);
  expect(localStorage.getItem("bindiggity.groupSort")).toBe("files");
});

it("says which provider failed and why, and tries that crawl again from the row", async () => {
  const client = new ApiClient();
  withSchedule(client, { groups: [{ ...plan, sources: [{ ...source, epoch_id: "31" }] }] });
  const retry = vi.spyOn(client, "retryJob").mockResolvedValue({ job: crawlFrom("12", "31", "queued"), changed: true });
  const { onJobChanged } = mount(client, group, [
    crawlFrom("11", "31", "failed", { last_error: "An older reason." }), crawlFrom("12", "31", "failed", { last_error: "The provider refused the login." }),
    crawlFrom("9", "32", "failed"), crawlFrom("10", "32", "succeeded")]);
  await settle();
  expect(host.querySelector(".group-problem span")!.textContent).toBe("The last crawl from Primary failed. The provider refused the login.");
  await press("Try the crawl of alt.photos again");
  expect(retry.mock.calls).toEqual([["12"]]);
  expect(onJobChanged).toHaveBeenCalledOnce();
});

it("does not call a crawl failed while a new one from the same provider is under way", async () => {
  const client = new ApiClient();
  const cadence = { interval_secs: 900, next_due_utc: 1, last_completed_utc: 1, last_new_articles: 3, error_streak: 1 };
  withSchedule(client, { groups: [{ ...plan, sources: [{ ...source, epoch_id: "31", cadence: cadence as never }] }] });
  mount(client, group, [crawlFrom("12", "31", "running")]);
  await settle();
  expect(host.querySelector(".group-status")!.textContent).toContain("Crawling");
  expect(host.querySelector(".group-problem")).toBeNull();
});

it("says that a crawl is finishing once it has read every header", async () => {
  const client = new ApiClient();
  withSchedule(client, { groups: [{ ...plan, sources: [{ ...source, epoch_id: "31" }] }] });
  mount(client, group, [crawlFrom("12", "31", "running", { progress_done: 100, progress_total: 100 })]);
  await settle();
  const status = host.querySelector(".group-status")!.textContent;
  expect(status).toContain("Finishing");
  expect(status).not.toContain("Crawling");
});

it("lists the crawls of one group in its panel, and all of them without the downloads on their own tab", async () => {
  const client = new ApiClient();
  withSchedule(client, { groups: [{ ...plan, sources: [{ ...source, epoch_id: "31" }] }] });
  const many = Array.from({ length: 11 }, (_, index) => crawlFrom(String(20 + index), "31", "succeeded", { created_at_utc: 20 + index, updated_at_utc: 20 + index }));
  mount(client, group, [...many, crawlFrom("5", "31", "running"), { ...crawlJob("running", 1, 10, "8"), job_id: "6" },
    { ...crawlJob("running", 1, 10, "7", "file_download"), job_id: "7" }]);
  await settle();
  await click("Settings");
  await act(async () => Array.from(host.querySelectorAll<HTMLElement>(".group-panel [role=tab]"))[1].click());
  const rows = (list = ".group-panel") => host.querySelectorAll(list + " .job-row");
  expect(rows()).toHaveLength(10);
  expect(rows()[0].textContent).toContain("New posts, then older ones");
  expect(rows()[0].textContent).toContain("Primary");
  expect(rows()[0].textContent).toContain("Running");
  await click("Show all crawls");
  expect(host.querySelector('[role="tab"][aria-selected="true"]')!.textContent).toBe("All crawls");
  expect(rows('[role="tabpanel"]:not([hidden]) > .panel')).toHaveLength(13);
});

it("opens the list of all crawls at the crawl that was asked for", () => {
  act(() => root.render(<NewsgroupsView client={new ApiClient()} groups={[group]} providers={[provider]} jobs={[crawlFrom("5", "31", "running")]} error="" focusJob="5"
    refresh={vi.fn()} onJobChanged={vi.fn()} onBrowse={vi.fn()} onProviders={vi.fn()} onSettings={vi.fn()} />));
  expect(host.querySelector('[role="tab"][aria-selected="true"]')!.textContent).toBe("All crawls");
  expect(document.activeElement!.closest(".job-row")!.textContent).toContain("alt.photos");
});
