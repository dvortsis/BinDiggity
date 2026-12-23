import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ApiClient } from "../api";
import type { CompactResponse } from "../contracts";
import { nothingToCompact } from "../test-fixtures";
import { CompactPanel } from "./CompactPanel";

let host: HTMLDivElement;
let root: Root;
const client = new ApiClient();
const onFinished = vi.fn();
const plan = { ...nothingToCompact.plan, reclaimable_bytes: 12_400_000_000, after_bytes: 25_600_000_000, estimated_seconds: 1500, refusal: null };
const ready: CompactResponse = { plan, running: null, last: null };
const going: CompactResponse = { ...ready, running: { phase: "copying", percent: 41, cancelling: false, started_at_utc: 1 } };

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.useFakeTimers();
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  onFinished.mockReset();
});

const show = () => act(async () => root.render(<CompactPanel client={client} freeSpace={null} onFinished={onFinished} />));
const button = (name: string) => [...host.querySelectorAll("button")].find(b => b.textContent === name)!;
const click = (name: string) => act(async () => button(name).click());

it("shows what compacting gives back and asks before it starts (SRL-026)", async () => {
  vi.spyOn(client, "getCompact").mockResolvedValue(ready);
  const start = vi.spyOn(client, "startCompact").mockResolvedValue(going);
  await show();
  expect(host.textContent).toContain("Given back12.4 GB");
  await click("Compact catalog");
  expect(start).not.toHaveBeenCalled();
  expect(host.textContent).toContain("Crawls, downloads and changes pause for about 25 minutes. Browsing keeps working.");
  button("Confirm Compact").focus();
  await click("Confirm Compact");
  expect(start).toHaveBeenCalledOnce();
  expect(document.activeElement?.textContent).toBe("Give space back to the disk");
  expect(host.querySelector("progress")!.value).toBe(41);
  expect(host.textContent).toContain("Copying the catalog, 41%");
  expect(button("Compact catalog")).toBeUndefined();
});

it("follows a run to its end", async () => {
  const read = vi.spyOn(client, "getCompact").mockResolvedValue(going);
  await show();
  read.mockResolvedValue({ ...going, running: { ...going.running!, phase: "switching", percent: 99 } });
  await act(async () => vi.advanceTimersByTimeAsync(1600));
  expect(button("Cancel").disabled).toBe(true);
  read.mockResolvedValue({ ...nothingToCompact, last: { result: "done", before_bytes: 38_000_000_000, after_bytes: 25_900_000_000, seconds: 1400 } });
  await act(async () => vi.advanceTimersByTimeAsync(1600));
  expect(host.textContent).toContain("Gave 12.1 GB back to the disk.");
  expect(onFinished).toHaveBeenCalledOnce();
});

it("keeps following when one reading fails, and cancels on request", async () => {
  const read = vi.spyOn(client, "getCompact").mockResolvedValue(going);
  const cancel = vi.spyOn(client, "cancelCompact").mockResolvedValue({ ...going, running: { ...going.running!, cancelling: true } });
  await show();
  read.mockRejectedValue(new Error("offline"));
  await act(async () => vi.advanceTimersByTimeAsync(1600));
  await click("Cancel");
  expect(cancel).toHaveBeenCalledOnce();
  expect(host.textContent).toContain("Cancelling, 41%");
  expect(button("Cancel").disabled).toBe(true);
  read.mockResolvedValue({ ...ready, last: { result: "cancelled" } });
  await act(async () => vi.advanceTimersByTimeAsync(3200));
  expect(host.textContent).toContain("Compacting was cancelled. The catalog is as it was.");
  expect(button("Compact catalog").disabled).toBe(false);
});

it.each([
  ["little_to_gain", "Not worth it yet. There should be at least 1 GB to give back, and a tenth of the catalog."],
  ["low_space", "Compacting needs 40 GB free for a while, and only 90 GB is free."],
  ["unfinished", "Restart BinDiggity to finish the last compaction first."],
] as const)("says why it is not possible: %s", async (refusal, text) => {
  vi.spyOn(client, "getCompact").mockResolvedValue({ ...ready, plan: { ...plan, refusal } });
  await show();
  expect(button("Compact catalog").disabled).toBe(true);
  expect(host.textContent).toContain(text);
});
