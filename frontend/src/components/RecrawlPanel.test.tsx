import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ApiClient } from "../api";
import type { CrawlEstimateDto, DurableJobDto, HeaderCrawlPayload, NewsgroupDto, ProviderCoverageDto, ProviderDto } from "../contracts";
import { RecrawlPanel } from "./RecrawlPanel";

const group = { group_id: "7", group_name: "alt.binaries.example", followed: true } as NewsgroupDto;
const providers = [{ endpoint_id: "1", name: "First" }, { endpoint_id: "2", name: "Second" }] as ProviderDto[];
const part: ProviderCoverageDto = { endpoint_id: "1", epoch_id: "11", first_article: 1, last_article: 1000, listed: 1000,
  read: 989, unread: 6, unanswered: 4, unreadable: 0, removed: 1, last_recrawl: null };
const small: CrawlEstimateDto = { headers: 900, seconds: 5, speed_measured: true, catalog_bytes: 0, first_article: 1, last_article: 1000,
  confirmation_required: false, catalog_total_bytes: 1, volume_free_bytes: 1e12 } as CrawlEstimateDto;

let client: ApiClient;
let host: HTMLDivElement;
let tree: Root;
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  host = document.body.appendChild(document.createElement("div"));
  tree = createRoot(host);
  vi.useFakeTimers();
  client = new ApiClient();
  vi.spyOn(client, "groupCoverage").mockResolvedValue({ providers: [part] });
  vi.spyOn(client, "createGroup").mockImplementation(async req => ({ group, epoch_id: "1" + req.endpoint_id }));
});
afterEach(() => {
  act(() => tree.unmount());
  host.remove();
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

function mountTree(node: ReactNode) {
  act(() => tree.render(node));
  return host;
}
function changeInput(input: HTMLInputElement, value: string) {
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

const settle = () => act(async () => { await vi.advanceTimersByTimeAsync(600); });
const named = (root: HTMLElement, label: string) =>
  [...root.querySelectorAll("button")].find(b => b.getAttribute("aria-label") === label || b.textContent === label)!;
async function open() {
  const root = mountTree(<RecrawlPanel client={client} group={group} providers={providers} unused={[]} onJobChanged={() => {}} />);
  await settle();
  return root;
}

it("shows what was read from each provider and what is missing, without asking the provider", async () => {
  const estimate = vi.spyOn(client, "estimateCrawl").mockResolvedValue(small);
  const root = await open();
  const [first, second] = [...root.querySelectorAll("li")].map(li => li.textContent);
  expect(first).toContain("98.9% read: 989 of 1,000 headers");
  expect(first).toContain("6 not read yet, 4 in parts with gaps, to be read again, 1 removed from the catalog");
  expect(second).toContain("Not crawled yet");
  expect(estimate).not.toHaveBeenCalled();
});

it("follows a recrawl while it runs", async () => {
  const outcome = { headers: 500, parts: 3, identified: 0, photos: 12, videos: 0, archives: 0, nzb: 0, unidentified: 0 };
  const recrawl = (state: string, found = outcome) =>
    ({ providers: [{ ...part, last_recrawl: { job_id: "9", state, updated_at_utc: Date.now() / 1000, outcome: found } }] });
  const read = vi.spyOn(client, "groupCoverage").mockResolvedValue(recrawl("running"));
  const root = await open();
  expect(root.textContent).toContain("Recrawling now: 12 new photos, 3 missing parts");
  read.mockResolvedValue(recrawl("running", { ...outcome, photos: 40 }));
  await act(async () => { await vi.advanceTimersByTimeAsync(5000); });
  expect(root.textContent).toContain("40 new photos");
  read.mockResolvedValue(recrawl("succeeded", { ...outcome, parts: 0, photos: 0 }));
  await act(async () => { await vi.advanceTimersByTimeAsync(5000); });
  expect(root.textContent).toMatch(/Last recrawl .*: Nothing was missing/);
  read.mockResolvedValue(recrawl("failed"));
  await act(async () => { await vi.advanceTimersByTimeAsync(5000); });
  expect(root.textContent).toMatch(/Last recrawl .*, failed: 12 new photos/);
});

it("queues one recrawl for each chosen provider, under that provider's own numbering", async () => {
  vi.spyOn(client, "estimateCrawl").mockResolvedValue(small);
  const enqueue = vi.spyOn(client, "enqueueJob").mockResolvedValue({ job_id: "9" } as DurableJobDto);
  const root = await open();
  await act(async () => named(root, "Recrawl alt.binaries.example").click());
  await act(async () => named(root, "Start recrawl of alt.binaries.example").click());
  const target = { recrawl: true, group_name: group.group_name, group_id: "7" };
  expect(enqueue.mock.calls.map(([job]) => job)).toEqual([
    { kind: "header_crawl", payload: { ...target, epoch_id: "11" }, dedupe_key: "recrawl:11" },
    { kind: "header_crawl", payload: { ...target, epoch_id: "12" }, dedupe_key: "recrawl:12" },
  ]);
  expect(root.textContent).toContain("Queued.");
  expect(named(root, "Start recrawl of alt.binaries.example").disabled).toBe(true);
});

it("reads only the newest headers at the providers that stay ticked", async () => {
  vi.spyOn(client, "estimateCrawl").mockResolvedValue(small);
  const enqueue = vi.spyOn(client, "enqueueJob").mockResolvedValue({ job_id: "9" } as DurableJobDto);
  const root = await open();
  await act(async () => named(root, "Recrawl alt.binaries.example").click());
  await act(async () => root.querySelector<HTMLInputElement>("input[type=checkbox]")!.click());
  const select = root.querySelector("select")!;
  await act(async () => { select.value = "newest"; select.dispatchEvent(new Event("change", { bubbles: true })); });
  const count = root.querySelector<HTMLInputElement>("input[type=number]")!;
  await act(async () => changeInput(count, "0"));
  expect(named(root, "Start recrawl of alt.binaries.example").disabled).toBe(true);
  await act(async () => changeInput(count, "2500"));
  await act(async () => named(root, "Start recrawl of alt.binaries.example").click());
  expect(enqueue.mock.calls.map(([job]) => (job.payload as HeaderCrawlPayload))).toEqual([
    { recrawl: true, initial_window: 2500, group_name: group.group_name, group_id: "7", epoch_id: "12" }]);
});

it("asks once before a very large recrawl, with the size of all providers together", async () => {
  vi.spyOn(client, "estimateCrawl").mockResolvedValue({ ...small, headers: 11_000_000, confirmation_required: true });
  const enqueue = vi.spyOn(client, "enqueueJob").mockResolvedValue({ job_id: "9" } as DurableJobDto);
  const root = await open();
  await act(async () => named(root, "Recrawl alt.binaries.example").click());
  await act(async () => named(root, "Start recrawl of alt.binaries.example").click());
  expect(enqueue).not.toHaveBeenCalled();
  const prompt = root.querySelector<HTMLElement>("[role=group]")!;
  expect(prompt.textContent).toContain("22,000,000 headers");
  await act(async () => named(prompt, "Start large crawl").click());
  expect(enqueue.mock.calls.map(([job]) => (job.payload as HeaderCrawlPayload).confirmed_headers)).toEqual([11_000_000, 11_000_000]);
});
