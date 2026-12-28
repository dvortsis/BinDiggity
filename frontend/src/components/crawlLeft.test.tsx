import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { DurableJobDto, GroupScheduleDto } from "../contracts";
import type { SourceReach } from "./CrawlRefresh";
import { crawlLeft, newsgroupLeft, reachLeft, shortDuration, useCrawlPace, type CrawlPace } from "./crawlLeft";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const crawl = (epoch_id: string, progress_done: number, progress_total: number | null, more: object = {}, state = "running") =>
  ({ job_id: "job-" + epoch_id, kind: "header_crawl", state, progress_done, progress_total, payload_json: JSON.stringify({ group_name: "alt.binaries.example", epoch_id, ...more }) }) as DurableJobDto;
const pace: CrawlPace = new Map([["18", 1000], ["19", 50], ["20", 0]]);

describe("the time that is left for a crawl", () => {
  it("divides what is left by the speed of that crawl", () => {
    expect(crawlLeft([crawl("18", 40_000, 100_000)], pace)).toBe(60);
    expect(crawlLeft([crawl("18", 100_000, 100_000)], pace)).toBe(0);
  });
  it("takes the longest of several accounts", () => {
    expect(crawlLeft([crawl("18", 0, 60_000), crawl("19", 0, 60_000)], pace)).toBe(1200);
  });
  it("says when it does not know yet, and nothing without a crawl or without movement", () => {
    expect(crawlLeft([crawl("21", 0, 60_000)], pace)).toBe("measuring");
    expect(crawlLeft([crawl("18", 0, null)], pace)).toBe("measuring");
    expect(crawlLeft([crawl("20", 0, 60_000)], pace)).toBeNull();
    expect(crawlLeft([crawl("18", 0, 60_000, {}, "queued")], pace)).toBeNull();
    expect(crawlLeft([], pace)).toBeNull();
  });
});

describe("the time that is left for a whole newsgroup", () => {
  const reach = { endpoint_id: "3", state: "part", covered: 400_000, articles: 1_000_000 } as SourceReach;
  const plan = (started: boolean, read_older = false) => ({ started, effective: { read_older }, sources: [{ endpoint_id: "3", epoch_id: "18" }] }) as unknown as GroupScheduleDto;
  it("counts what the running crawl has read, because the server adds it only at the end", () => {
    expect(reachLeft(reach, plan(true), [crawl("18", 100_000, 200_000)], pace, true, null)).toBe(500);
    expect(reachLeft(reach, plan(true), [crawl("19", 100_000, 200_000)], pace, true, null)).toBe(600);
  });
  it("says nothing where the newsgroup is not being read to its beginning", () => {
    const jobs = [crawl("18", 100_000, 200_000)];
    expect(reachLeft({ ...reach, state: "all" }, plan(true), jobs, pace, true, null)).toBeNull();
    expect(reachLeft(reach, plan(true), jobs, pace, false, null)).toBeNull();
    expect(reachLeft(reach, plan(false), jobs, pace, true, null)).toBeNull();
    expect(reachLeft(reach, plan(true), [], new Map(), true, null)).toBeNull();
  });
  it("is over when the first account is through", () => {
    expect(newsgroupLeft([900, "measuring", 300, null])).toBe(300);
    expect(newsgroupLeft([null, "measuring"])).toBe("measuring");
    expect(newsgroupLeft([null])).toBeNull();
  });
});

it("writes a time in a few letters", () => {
  const HOUR = 3600, DAY = 86_400;
  expect([20, 90, 59 * 60, HOUR, 2 * HOUR + 600, 26 * HOUR, 3 * DAY + 4 * HOUR, 20 * DAY, 200 * DAY, 900 * DAY].map(shortDuration))
    .toEqual(["1 min", "2 min", "59 min", "1 h", "2 h 10 min", "26 h", "3 d 4 h", "20 days", "7 months", "years"]);
});

describe("the speed of each newsgroup", () => {
  afterEach(() => { vi.restoreAllMocks(); });
  it("is known after ten seconds, for each newsgroup on its own, and stays between two crawls", () => {
    let now = 0, seen: CrawlPace = new Map();
    vi.spyOn(performance, "now").mockImplementation(() => now);
    const Probe = ({ jobs }: { jobs: DurableJobDto[] }) => { seen = useCrawlPace(jobs); return null; };
    const root = createRoot(document.createElement("div"));
    const at = (second: number, jobs: DurableJobDto[]) => { now = second * 1000; act(() => root.render(<Probe jobs={jobs} />)); };
    const both = (second: number) => [crawl("18", second * 500, 1_000_000), crawl("19", second * 20, 1_000_000)];
    for (let second = 0; second <= 5; second++) at(second, both(second));
    expect(seen.size).toBe(0);
    for (let second = 6; second <= 30; second++) at(second, both(second));
    expect(seen.get("18")).toBeCloseTo(500);
    expect(seen.get("19")).toBeCloseTo(20);
    at(36, []);
    expect(seen.get("18")).toBeGreaterThan(0);
    act(() => root.unmount());
  });
});
