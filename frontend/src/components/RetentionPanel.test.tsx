import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ApiClient } from "../api";
import type { NewsgroupDto, RetentionResponse } from "../contracts";
import { RetentionPanel } from "./RetentionPanel";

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

const groups = [{ group_id: "7", group_name: "alt.photos", followed: true }] as NewsgroupDto[];
const rule = { group_id: "7", group_name: "alt.photos", keep_days: 14, last_run_utc: null,
  last_removed_files: 0, last_kept_files: 0, last_error: null };

async function show(data: RetentionResponse) {
  const client = new ApiClient();
  vi.spyOn(client, "getRetention").mockResolvedValue(data);
  await act(async () => root.render(<RetentionPanel client={client} groups={groups} />));
  return client;
}
const find = (name: string) => [...host.querySelectorAll("button")]
  .find(b => (b.getAttribute("aria-label") ?? b.textContent) === name);
const click = (name: string) => act(async () => find(name)!.click());
async function enter(control: HTMLInputElement | HTMLSelectElement, value: string) {
  const type = control instanceof HTMLSelectElement ? HTMLSelectElement : HTMLInputElement;
  await act(async () => {
    Object.getOwnPropertyDescriptor(type.prototype, "value")!.set!.call(control, value);
    control.dispatchEvent(new Event(control instanceof HTMLSelectElement ? "change" : "input", { bubbles: true }));
  });
}

it("turns cleanup on only after a preview, and off at once", async () => {
  const client = await show({ rules: [], hold: null });
  const plan = vi.spyOn(client, "planRetention").mockResolvedValue({ expired_files: 1200, oldest_post_utc: 1, undated_files: 0 });
  const set = vi.spyOn(client, "setRetention").mockResolvedValue({ rules: [rule], hold: null });
  expect(host.textContent).toContain("Off. No newsgroup has a limit.");
  expect(find("Preview Cleanup")!.disabled).toBe(true);
  const days = host.querySelector("input")!;
  await enter(host.querySelector("select")!, "7");
  await enter(days, "0");
  expect(host.querySelector("[role=alert]")!.textContent).toContain("from 1 through");
  expect(find("Preview Cleanup")!.disabled).toBe(true);
  await enter(days, "14");
  await click("Preview Cleanup");
  expect(plan).toHaveBeenCalledWith("7", 14);
  expect(host.textContent).toContain("Up to 1,200 files in alt.photos are older than 14 days.");
  await enter(days, "15");
  expect(find("Turn On Cleanup")).toBeUndefined();
  await enter(days, "14");
  await click("Preview Cleanup");
  expect(set).not.toHaveBeenCalled();
  await click("Turn On Cleanup");
  expect(set).toHaveBeenCalledWith("7", 14);
  expect(host.textContent).toContain("Keeps 14 days. Not finished yet");
  set.mockResolvedValue({ rules: [], hold: null });
  await click("Turn off cleanup of alt.photos");
  expect(set).toHaveBeenLastCalledWith("7", null);
  expect(host.textContent).toContain("Off. No newsgroup has a limit.");
});

it("says why nothing is removed", async () => {
  await show({ rules: [{ ...rule, last_error: "disk full" }], hold: "protect_rule" });
  expect(host.querySelector("[role=status]")!.textContent).toContain("a protect rule with search conditions is on");
  expect(host.textContent).toContain("The last cleanup failed and is tried again within an hour: disk full");
});

it("points to compacting when removed posts left much free space (SRL-026)", async () => {
  const client = await show({ rules: [], hold: null });
  expect(host.textContent).not.toContain("given back");
  await act(async () => root.render(<><RetentionPanel client={client} groups={groups} reusable={12.4e9} />
    <h2 id="compact-heading" tabIndex={-1}>Give space back to the disk</h2></>));
  expect(host.textContent).toContain("12.4 GB can be given back to the disk.");
  await click("Show how");
  expect(document.activeElement?.id).toBe("compact-heading");
});
