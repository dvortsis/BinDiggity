import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ApiClient } from "../api";
import type { ProviderDto, SortKey, WorkScheduleResponse } from "../contracts";
import { playbackSettings, thumbnailSettings, workSchedule } from "../test-fixtures";
import { PlaybackPanel } from "./PlaybackPanel";
import { minutesToTime, SchedulePanel, timeToMinutes } from "./SchedulePanel";
import { DEFAULT_SORT, MAX_SORT_KEYS, SortEditor, sortSummary } from "./SortEditor";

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
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

const labelled = <T extends HTMLElement>(name: string) => {
  const element = host.querySelector<T>(`[aria-label="${name}"]`);
  if (!element) throw new Error("Missing " + name);
  return element;
};
async function choose(name: string, value: string) {
  const select = labelled<HTMLSelectElement>(name);
  await act(async () => { select.value = value; select.dispatchEvent(new Event("change", { bubbles: true })); });
}

async function schedule(data: WorkScheduleResponse = workSchedule) {
  const client = new ApiClient();
  vi.spyOn(client, "getWorkSchedule").mockResolvedValue(data);
  const provider = { endpoint_id: "5", name: "News" } as ProviderDto;
  await act(async () => root.render(<SchedulePanel client={client} providers={[provider]} onSwitchesChanged={() => {}} />));
  return client;
}

it("reads and writes times of day", () => {
  expect([0, 425, 1439].map(minutesToTime)).toEqual(["00:00", "07:05", "23:59"]);
  expect(["07:05", "24:00", ""].map(timeToMinutes)).toEqual([425, null, null]);
});

it("pauses one group for the chosen time and resumes it (AID-018)", async () => {
  const client = await schedule();
  const paused = { ...workSchedule, schedule: { ...workSchedule.schedule, groups: { "7": { until_utc: null } } } };
  const pause = vi.spyOn(client, "pauseWork").mockResolvedValue(paused);
  const resume = vi.spyOn(client, "resumeWork").mockResolvedValue(workSchedule);
  await choose("Pause alt.photos", "1");
  expect(pause).toHaveBeenCalledWith({ scope: "group", id: "7" }, 60);
  expect(host.textContent).toContain("Paused until you resume");
  await act(async () => labelled("Resume alt.photos").click());
  expect(resume).toHaveBeenCalledWith({ scope: "group", id: "7" });
});

it("says why automatic scans wait and how connections are used (AID-013, AID-014)", async () => {
  await schedule({ ...workSchedule, scan_hold: "low_disk", prefetch: { ...workSchedule.prefetch, hold: "quiet_hours" } });
  expect(host.textContent).toContain("Stopped because the disk is almost full.");
  expect(host.textContent).toContain("1 of 20 connections in use. Crawls and downloads use up to 4 for now.");
  expect(host.textContent).toContain("Loading ahead: waiting for quiet hours to end. You opened 3 of the 4 files it loaded.");
});

it("saves the headers per refresh, or no limit, and shows how far back each group is read", async () => {
  const read_back = { epoch_id: "3", reached: "more" as const, covered: 420, articles: 1000,
    oldest_post_utc: 1_699_000_000, keep_days: null, updated_utc: 1_700_000_000 };
  const client = await schedule({ ...workSchedule, groups: [
    { ...workSchedule.groups[0], read_back },
    { ...workSchedule.groups[0], group_id: "8", read_back: { ...read_back, reached: "keep_limit", keep_days: 21 }, keep_days: 21 },
    { ...workSchedule.groups[0], group_id: "9", read_back: { ...read_back, reached: "start" } }] });
  expect(host.textContent).toContain("42% of the newsgroup");
  expect(host.textContent).toContain("Read back to your limit of 21 days");
  expect(host.textContent).toContain("The whole newsgroup has been read");
  const save = vi.spyOn(client, "updateCrawlRefresh").mockImplementation(async s => ({ ...workSchedule, schedule: { ...workSchedule.schedule, ...s } }));
  const form = () => host.querySelector<HTMLFormElement>('form[aria-label="Headers per refresh"]')!;
  const count = () => form().querySelector<HTMLInputElement>('input[type="number"]')!;
  const submit = () => form().querySelector("button");
  const type = (value: string) => act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(count(), value);
    count().dispatchEvent(new Event("input", { bubbles: true }));
  });
  // Nothing to save yet.
  expect(submit()).toBeNull();
  await type("10");
  expect(submit()!.disabled).toBe(true);
  expect(form().textContent).toContain("Enter a whole number from 1,000 to 10,000,000");
  await type("250000");
  await act(async () => submit()!.click());
  expect(save).toHaveBeenLastCalledWith({ headers_per_refresh: 250000, read_older: true });
  await act(async () => form().querySelector<HTMLInputElement>('input[type="checkbox"]')!.click());
  expect(count().disabled).toBe(true);
  await act(async () => submit()!.click());
  expect(save).toHaveBeenLastCalledWith({ headers_per_refresh: null, read_older: true });
});

it("saves the playback policy, and not without an engine (MRC-022)", async () => {
  const client = new ApiClient();
  const get = vi.spyOn(client, "getPlaybackSettings").mockResolvedValue(playbackSettings);
  const save = vi.spyOn(client, "savePlaybackSettings").mockImplementation(async policy => ({ ...playbackSettings, policy }));
  vi.spyOn(client, "getThumbnailSettings").mockResolvedValue(thumbnailSettings);
  const saveThumbnails = vi.spyOn(client, "saveThumbnailSettings").mockImplementation(async policy => ({ ...thumbnailSettings, policy }));
  await act(async () => root.render(<PlaybackPanel key="with" client={client} />));
  const convert = () => host.querySelectorAll<HTMLInputElement>('input[type="checkbox"]')[1];
  await act(async () => convert().click());
  expect(save).toHaveBeenCalledWith({ remux: true, transcode: true });
  expect(convert().checked).toBe(true);
  const stills = () => host.querySelectorAll<HTMLInputElement>('input[type="checkbox"]')[2];
  expect(stills().checked).toBe(true);
  expect(host.textContent).toContain("Uses up to 8 MB of your download allowance for each video shown.");
  await act(async () => stills().click());
  expect(saveThumbnails).toHaveBeenCalledWith({ remote_stills: false });
  expect(stills().checked).toBe(false);
  get.mockResolvedValue({ ...playbackSettings, engine_available: false, engine_detail: "Not installed." });
  await act(async () => root.render(<PlaybackPanel key="without" client={client} />));
  expect(convert().disabled).toBe(true);
  expect(host.textContent).toContain("Not installed.");
});

it("adds, orders and removes sort keys and keeps the focus in the list (PRD-003)", async () => {
  let keys: SortKey[] = [];
  function Host() {
    const [value, setValue] = useState<SortKey[]>([DEFAULT_SORT]);
    keys = value;
    return <SortEditor keys={value} onChange={setValue} />;
  }
  await act(async () => root.render(<Host />));
  const add = () => Array.from(host.querySelectorAll("button")).find(b => b.textContent === "Then sort by…")!;
  await act(async () => add().click());
  await choose("Sort key 2", "size_bytes");
  await choose("Size direction", "desc");
  await choose("Size unknown values", "unknown_first");
  expect(keys[1]).toEqual({ field: "size_bytes", direction: "desc", null_ordering: "unknown_first" });
  expect(sortSummary(keys)).toBe("Date, newest +1");
  await act(async () => labelled("Move Size up").click());
  expect(keys.map(key => key.field)).toEqual(["size_bytes", "post_date_utc"]);
  expect(host.querySelector("ol")!.contains(document.activeElement)).toBe(true);
  while (!add().disabled) await act(async () => add().click());
  expect(keys).toHaveLength(MAX_SORT_KEYS);
  expect(new Set(keys.map(key => key.field)).size).toBe(MAX_SORT_KEYS);
  await act(async () => labelled("Remove Size from sort").click());
  expect(keys).toHaveLength(MAX_SORT_KEYS - 1);
});
