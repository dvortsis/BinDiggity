import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { DurableJobDto } from "../contracts";
import { CrawlPanel, type CrawlPanelProps } from "./CrawlPanel";
import { crawlDay, runningByGroup } from "./crawlProgress";
import { CrawlSpeedContext, NO_SPEED, type CrawlSpeed } from "./crawlSpeed";

const NOW = 1_700_000_000;
let next = 1;
function crawl(state: DurableJobDto["state"], group: string, outcome: Record<string, number>, more: Partial<DurableJobDto> = {}): DurableJobDto {
  return { job_id: String(next++), kind: "header_crawl", state, payload_json: JSON.stringify({ group_name: group, outcome }), dedupe_key: null,
    attempts: 1, max_attempts: 5, failure_class: null, last_error: null, progress_done: 0, progress_total: null, created_at_utc: NOW - 100, updated_at_utc: NOW, ...more };
}

let host: HTMLDivElement, root: Root;
beforeEach(() => { host = document.body.appendChild(document.createElement("div")); root = createRoot(host); });
afterEach(async () => { await act(async () => root.unmount()); host.remove(); });
const show = (jobs: DurableJobDto[] | null, speed: CrawlSpeed = NO_SPEED, more: Partial<CrawlPanelProps> = {}) => act(async () => root.render(
  <CrawlSpeedContext.Provider value={speed}><CrawlPanel jobs={jobs} jobsAtUtc={NOW} error="" onOpen={() => {}} onViewJob={() => {}} {...more} /></CrawlSpeedContext.Provider>));
const figures = () => Object.fromEntries([...host.querySelectorAll("dl > div")].map(one =>
  [one.querySelector("dt")!.textContent, [...one.querySelectorAll("dd")].map(dd => dd.textContent).join(" | ")]));

it("counts only the crawls that ended in the last 24 hours", () => {
  const old = crawl("succeeded", "alt.old", { headers: 999, photos: 99 }, { updated_at_utc: NOW - 86_400 });
  const failed = crawl("failed", "alt.test", { headers: 5 }, { updated_at_utc: NOW - 60 });
  const day = crawlDay([old, failed, crawl("succeeded", "alt.photos", { headers: 100, photos: 7, archives: 1 }, { updated_at_utc: NOW - 86_399 }),
    crawl("running", "alt.photos", { headers: 40, photos: 4 }), { ...failed, kind: "file_download" }], NOW);
  expect(day).toMatchObject({ ended: 2, failed: 1, headers: 105, finds: [{ kind: "photos", count: 7 }, { kind: "archives", count: 1 }] });
  expect(day.last).toBe(failed);
  expect(crawlDay([old], NOW)).toMatchObject({ ended: 0, headers: 0, finds: [], last: old });
});

it("puts the crawls of one newsgroup from several providers together", () => {
  const rows = runningByGroup([crawl("running", "alt.b", {}), crawl("running", "alt.a", {}), crawl("running", "alt.b", {}), crawl("queued", "alt.c", {})]);
  expect(rows.map(row => [row.name, row.jobs.length])).toEqual([["alt.a", 1], ["alt.b", 2]]);
});

it("shows how far the running crawls are, how fast and what they found", async () => {
  const jobs = [crawl("running", "alt.photos", { headers: 400, photos: 1200, videos: 3 }, { progress_done: 400_000, progress_total: 1_000_000 }),
    crawl("running", "alt.test", { headers: 100 }, { progress_done: 100_000, progress_total: 1_000_000 }), crawl("queued", "alt.misc", {})];
  const onViewJob = vi.fn();
  await show(jobs, { now: 5000, points: [{ x: 0, rate: 4000 }, { x: 1, rate: 5000 }] }, { onViewJob });
  expect(host.querySelector(".crawl-panel-state")!.textContent).toBe("2 newsgroups · 1 waiting");
  expect(figures()).toMatchObject({ "Headers read": "500,000 of 2,000,000 | 25%", "Time left": "~5 min", "Last 24 hours": "No crawl ended" });
  expect(figures().Speed).toContain("5,000 headers/s");
  expect(figures()["New files"]).toBe("1,203 | 1,200 new photos3 new videos");
  const rows = [...host.querySelectorAll<HTMLButtonElement>(".crawl-rows button")];
  expect(rows.map(row => row.querySelector("strong")!.textContent)).toEqual(["alt.photos", "alt.test"]);
  expect(rows[1].textContent).toContain("No new files yet");
  await act(async () => rows[1].click());
  expect(onViewJob).toHaveBeenCalledWith(jobs[1]);
});

it("does not guess a time before the size and the speed are known", async () => {
  await show([crawl("running", "alt.photos", {}, { progress_done: 10, progress_total: 100 })]);
  expect(figures()).toMatchObject({ Speed: "Measuring… | ", "Time left": "Measuring…" });
  await show([crawl("running", "alt.photos", {}, { progress_done: 10 })], { now: 50, points: [] });
  expect(figures()["Time left"]).toBe("Not known yet");
  expect(host.querySelector(".crawl-figures progress")).toBeNull();
});

it("names the last crawl and says why nothing runs", async () => {
  await show([crawl("succeeded", "alt.photos", { headers: 2000, photos: 5 }, { updated_at_utc: NOW - 120 })]);
  expect(host.textContent).toContain("No crawl is running.");
  expect(figures()["Last 24 hours"]).toContain("2,000 headers · 1 crawl");
  expect(figures()["Last crawl"]).toContain("alt.photos");
  await show([], NO_SPEED, { pauseAll: true });
  expect(host.textContent).toContain("Pause all is on. No crawl starts.");
  expect(figures()["Last crawl"]).toBe("None yet");
});

it("offers the rest of many newsgroups on the Groups page", async () => {
  await show(Array.from({ length: 7 }, (_, i) => crawl("running", `alt.g${i}`, {})));
  expect(host.querySelectorAll(".crawl-rows li")).toHaveLength(5);
  expect(host.textContent).toContain("2 more newsgroups in Groups");
});
