import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import type { DurableJobDto } from "../contracts";
import { crawlSpeed, NO_TRACK, SPEED_SPAN_MS, speedText, trackCrawls, type SpeedTrack } from "./crawlSpeed";
import { CrawlFinds, SpeedLine } from "./CrawlStatus";

const crawl = (job_id: string, headers: number, state = "running") =>
  ({ job_id, kind: "header_crawl", state, payload_json: JSON.stringify({ group_name: "alt.binaries.example", outcome: { headers } }) }) as DurableJobDto;
/** Takes in one list of jobs a second. */
const follow = (seconds: number, jobs: (second: number) => DurableJobDto[], track: SpeedTrack = NO_TRACK, from = 0) => {
  for (let second = from; second <= from + seconds; second++) track = trackCrawls(track, jobs(second), second * 1000);
  return track;
};

describe("the speed of the crawls", () => {
  it("adds up the running crawls, and does not count what they read before it looked", () => {
    const speed = crawlSpeed(follow(30, s => [crawl("1", 900_000 + s * 2000), crawl("2", s * 500), crawl("3", 7, "succeeded"),
      { ...crawl("4", s * 9000), kind: "file_download" }]));
    expect(speed.now).toBeCloseTo(2500);
    expect(speed.points.every(point => Math.abs(point.rate - 2500) < 1)).toBe(true);
    expect(speed.points.at(-1)!.x).toBe(1);
  });

  it("evens out headers that arrive in large pieces", () => {
    const speed = crawlSpeed(follow(40, s => [crawl("1", Math.floor(s / 5) * 10_000)]));
    expect(speed.now).toBeCloseTo(2000);
  });

  it("says nothing before there is something to measure", () => {
    expect(crawlSpeed(NO_TRACK)).toEqual({ now: null, points: [] });
    expect(crawlSpeed(follow(1, s => [crawl("1", s * 1000)])).now).toBeNull();
    expect(trackCrawls(NO_TRACK, [crawl("1", 5, "queued")], 0)).toBe(NO_TRACK);
  });

  it("falls to zero when a crawl stands still, and ignores a list that tells nothing new", () => {
    const track = follow(20, s => [crawl("1", s * 1000)]);
    expect(trackCrawls(track, [crawl("1", 20_000)], 21_000)).toBe(track);
    let still = track;
    for (let at = 25_000; at <= 45_000; at += 5000) still = trackCrawls(still, [crawl("1", 20_000)], at);
    expect(crawlSpeed(still).now).toBe(0);
  });

  it("goes on from one crawl to the next, and begins again after a break", () => {
    let track = follow(20, s => [crawl("1", s * 1000)]);
    track = trackCrawls(track, [crawl("1", 21_000, "succeeded")], 21_000);
    const next = follow(10, s => [crawl("2", (s - 23) * 1000)], track, 23);
    expect(crawlSpeed(next).points.length).toBeGreaterThan(5);
    // The pause between the two counts.
    expect(crawlSpeed(next).now).toBeGreaterThan(900);
    const later = follow(4, s => [crawl("2", (s - 900) * 1000)], track, 900);
    expect(crawlSpeed(later).now).toBeCloseTo(1000);
    expect(crawlSpeed(later).points.length).toBeLessThan(4);
  });

  it("keeps the last two minutes only", () => {
    const track = follow(600, s => [crawl("1", s * 1000)]);
    expect(track.samples.length).toBeLessThan(SPEED_SPAN_MS / 1000 + 15);
    expect(crawlSpeed(track).points[0].x).toBeGreaterThanOrEqual(0);
  });

  it("writes three digits", () => {
    expect([18_293, 0, 0.4, 942.6].map(speedText)).toEqual(["18,300 headers/s", "0 headers/s", "0 headers/s", "943 headers/s"]);
  });
});

describe("the crawl figures on screen", () => {
  it("names each count for a tooltip and a screen reader", () => {
    const html = renderToStaticMarkup(<CrawlFinds onOpen={() => {}} empty="" finds={[{ kind: "photos", count: 1700, name: "new photos" }, { kind: "videos", count: 1, name: "new video" }]} />);
    const host = document.createElement("div");
    host.innerHTML = html;
    expect([...host.querySelectorAll<HTMLElement>(".crawl-find")].map(find => [find.title, find.textContent])).toEqual([
      ["1,700 new photos", "1,700 new photos"], ["1 new video", "1 new video"]]);
    expect(host.querySelectorAll("svg[aria-hidden=true]")).toHaveLength(2);
    expect(renderToStaticMarkup(<CrawlFinds onOpen={() => {}} finds={[]} empty="" />)).toBe("");
    expect(renderToStaticMarkup(<CrawlFinds onOpen={() => {}} finds={[]} empty="No new files yet" />)).toContain("No new files yet");
  });

  it("draws the line from zero, and only a base line without a speed", () => {
    const draw = (points: { x: number; rate: number }[]) => renderToStaticMarkup(<SpeedLine points={points} />);
    expect(draw([])).not.toContain("circle");
    expect(draw([])).not.toContain("NaN");
    expect(draw([{ x: 0, rate: 0 }, { x: 1, rate: 0 }])).not.toContain("NaN");
    // At half the peak, the line is halfway up.
    expect(draw([{ x: 0, rate: 50 }, { x: 1, rate: 100 }])).toContain('d="M3.5 16.3L116.5 3.5"');
  });
});
