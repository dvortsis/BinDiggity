import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ApiClient } from "../api";
import type { CheckResultDto, ContentChecksDto, ContentFactsDto, ContentStage } from "../contracts";
import { checkResult, ContentChecksPanel, ContentChecksSettings, contentRows, daysLeft } from "./ContentChecks";

const stage = (changes: Partial<ContentChecksDto["stages"][ContentStage]> = {}) => ({ waiting: 0, waiting_bytes: 0, checked: 0, found: 0, left_out: 0, left_out_groups: 0, ...changes });
const counts = { checked: 0, nzb: 0, archives: 0, named: 0, bytes: 0 };
const state = (changes: Partial<ContentChecksDto> = {}): ContentChecksDto => ({
  enabled: true, settings: { daily_bytes: 5_000_000_000, thorough: false }, hold: null, working: true, search: { finished: false, done: 0.426 },
  stages: { saved: stage(), nzb: stage({ checked: 250, waiting: 50 }), small: stage({ waiting: 700 }), repair: stage(), volume: stage(), large: stage() },
  waiting: 750, waiting_bytes: 12_000_000_000, today: { ...counts, checked: 250, bytes: 1_000_000_000 }, total: { ...counts, nzb: 40, archives: 1, named: 38 }, recent: [], ...changes,
});

let host: HTMLElement, root: Root, client: ApiClient;
const show = (node: React.ReactNode) => act(async () => root.render(node));
const settle = () => act(async () => { await Promise.resolve(); });
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  client = new ApiClient();
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
});
afterEach(() => { act(() => root.unmount()); host.remove(); vi.useRealTimers(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });

it("shows how far the checks are and follows them", async () => {
  vi.useFakeTimers();
  const read = vi.spyOn(client, "getContentChecks").mockResolvedValue(state());
  await show(<ContentChecksPanel client={client} />);
  await settle();
  const text = () => host.textContent!;
  expect(host.querySelector('[role="status"]')!.textContent).toBe("Looking into files.");
  expect(host.querySelector("progress")!.value).toBe(250);
  for (const part of ["250 of 1,000 files checked", "42% of the catalog searched", "40 NZB files, 1 archive, 38 real names", "About 2 days at your daily limit"]) expect(text()).toContain(part);
  read.mockResolvedValue(state({ hold: "downloads" }));
  await act(async () => { await vi.advanceTimersByTimeAsync(3_000); });
  expect(host.querySelector('[role="status"]')!.textContent).toBe("Waits for your downloads.");
  read.mockResolvedValue(state({ waiting: 0, waiting_bytes: 0, search: { finished: true, done: 1 }, stages: { ...state().stages, small: stage({ checked: 1000, left_out: 1200, left_out_groups: 1 }) } }));
  await act(async () => { await vi.advanceTimersByTimeAsync(3_000); });
  expect(text()).toContain("Every file worth a look has been checked");
  expect(text()).toContain("1,200 files in 1 newsgroup are left out, because 1,000 checks there found nothing.");
});

it("lists what was found and opens it", async () => {
  vi.spyOn(client, "getContentChecks").mockResolvedValue(state({ recent: [
    { file_id: "7", found: "nzb", content_type: "nzb", name: "Trip to Oslo.nzb", posted_name: null },
    { file_id: "8", found: "rar", content_type: "archives", name: "Harbour walk.part01.rar", posted_name: "3f2a9c.part01.rar" },
    { file_id: "9", found: "nzb", content_type: "nzb", name: null, posted_name: null }] }));
  const open = vi.fn();
  await show(<ContentChecksPanel client={client} onOpenFile={open} />);
  await settle();
  const rows = [...host.querySelectorAll(".content-finds li")];
  expect(rows.map(row => row.textContent)).toEqual(["Trip to Oslo.nzbPosted without a name", "Harbour walk.part01.rarPosted as 3f2a9c.part01.rar", "NZB without a titlePosted without a name"]);
  await act(async () => rows[1].querySelector("button")!.click());
  expect(open).toHaveBeenCalledExactlyOnceWith("8");
});

it("changes the switch, the daily limit and what is checked", async () => {
  vi.spyOn(client, "getContentChecks").mockResolvedValue(state());
  const save = vi.spyOn(client, "saveContentCheckSettings").mockImplementation(async settings => state({ settings }));
  const flip = vi.fn();
  await show(<ContentChecksSettings client={client} item={{ switch_key: "auto_identify", enabled: true, updated_at_utc: 1 }} off={false} onSwitch={flip} />);
  await settle();
  await act(async () => host.querySelector<HTMLInputElement>("#identify-switch")!.click());
  expect(flip).toHaveBeenCalledExactlyOnceWith("auto_identify", false);
  const limit = host.querySelector<HTMLSelectElement>("#identify-limit")!;
  expect(limit.selectedOptions[0].textContent).toBe("5 GB a day");
  await act(async () => { limit.value = ""; limit.dispatchEvent(new Event("change", { bubbles: true })); });
  expect(save).toHaveBeenLastCalledWith({ daily_bytes: null, thorough: false });
  await act(async () => host.querySelector<HTMLInputElement>("#identify-thorough")!.click());
  expect(save).toHaveBeenLastCalledWith({ daily_bytes: null, thorough: true });
});

it("says in words what a check has brought", () => {
  const result = (changes: Partial<CheckResultDto>) => checkResult(changes);
  expect(result({ checked: 1, nzb: 1, named: 1 })).toBe("Found 1 NZB file, with 1 real name.");
  expect(result({ checked: 1, archives: 1 })).toBe("Found 1 archive. No new name was in there.");
  expect(result({ checked: 1, pieces: 1 })).toBe("Checked 1 file and found no NZB file or archive. It is a piece of a larger upload, which only its NZB can put together.");
  expect(result({ checked: 9, pieces: 7, missing: 1, failed: 1 })).toBe("Checked 9 files and found no NZB file or archive. 7 are pieces of larger uploads, which only their NZB can put together. "
    + "1 is no longer at the provider. 1 could not be checked, because the provider could not be reached.");
  const facts: ContentFactsDto = { found: "nzb", renamed: true, posted_name: null, source: "contents", checked_at_utc: 1,
    details: { title: "Trip to Oslo", category: "Travel", has_password: true, files: 12, bytes: 3_000_000 } };
  expect(contentRows(facts)).toEqual([["Posted as", "A post without a file name"], ["Name comes from", "The contents of the post"], ["NZB category", "Travel"], ["NZB lists", "12 files, 3 MB"],
    ["Password", "The NZB has one for its archive"]]);
  expect(contentRows(null)).toEqual([]);
  expect(daysLeft(state({ waiting_bytes: 3_000_000_000 }))).toBe(0);
  expect(daysLeft(state({ settings: { daily_bytes: null, thorough: false } }))).toBeNull();
});
