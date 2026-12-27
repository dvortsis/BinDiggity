import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ApiClient } from "../api";
import type { BackupReceiptDto, BackupsResponse, WorkDto } from "../contracts";
import { noBackups } from "../test-fixtures";
import { BackgroundWorkProvider } from "./backgroundWork";
import { BackupsPanel } from "./BackupsPanel";

let host: HTMLDivElement;
let root: Root;
const client = new ApiClient();
const onSwitch = vi.fn();
const onRestored = vi.fn();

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
  onSwitch.mockReset();
  onRestored.mockReset();
});

const settings: BackupReceiptDto = {
  receipt_id: 2, tier: "tier_a", rel_path: "tier-a-2.json", blake3_hex: "ab12", byte_size: 9_000, schema_version: 15,
  created_at_utc: 1_700_000_000, origin: "auto", file_present: true,
};
const full: BackupReceiptDto = { ...settings, receipt_id: 1, tier: "tier_b", rel_path: "catalog-tier-b-1.sqlite", origin: "manual" };

async function show(data: Partial<BackupsResponse>, on: string[] = ["optional_automation", "auto_backup_cleanup"]) {
  vi.spyOn(client, "listBackups").mockResolvedValue({ ...noBackups, ...data });
  const switches = ["optional_automation", "auto_backup", "auto_backup_full", "auto_backup_cleanup"]
    .map(switch_key => ({ switch_key, enabled: on.includes(switch_key), updated_at_utc: 1 }));
  await act(async () => root.render(<BackupsPanel client={client} switches={switches} pendingSwitch={null} onSwitch={onSwitch}
    rootPath="C:\Data" onRestored={onRestored} onChanged={() => {}} />));
}
const button = (name: string) => {
  const found = [...host.querySelectorAll("button")].find(b => (b.getAttribute("aria-label") ?? b.textContent)?.startsWith(name));
  if (!found) throw new Error("Missing " + name);
  return found;
};
const click = (name: string) => act(async () => button(name).click());
const field = (label: string) => [...host.querySelectorAll("label")].find(l => l.textContent?.startsWith(label))!.control as HTMLInputElement;
async function type(label: string, value: string) {
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(field(label), value);
    field(label).dispatchEvent(new Event("input", { bubbles: true }));
  });
}

it("says how large a full backup is and turns the weekly one on (SRL-031)", async () => {
  await show({});
  expect(host.textContent).toContain("about 38 GB now, on the same disk");
  expect(host.textContent).toContain("No backups yet.");
  expect(Array.from(host.querySelectorAll('dl[aria-label="Last backups"] dd'), value => value.textContent)).toEqual(["Never", "Never"]);
  await act(async () => field("Back up the full catalog every week").click());
  expect(onSwitch).toHaveBeenCalledWith("auto_backup_full", true);
});

it("saves how many automatic backups stay and refuses zero", async () => {
  await show({});
  const save = vi.spyOn(client, "saveBackupPolicy").mockResolvedValue({ ...noBackups, policy: { keep_settings: 3, keep_full: 2 } });
  await type("Settings backups to keep", "0");
  expect(button("Save").disabled).toBe(true);
  expect(host.textContent).toContain("Enter whole numbers from 1 through 100.");
  await type("Settings backups to keep", "3");
  await click("Save");
  expect(save).toHaveBeenCalledWith({ keep_settings: 3, keep_full: 2 });
  expect(field("Settings backups to keep").value).toBe("3");
});

it("hides the numbers while old backups are kept", async () => {
  await show({}, ["optional_automation"]);
  expect(host.textContent).not.toContain("backups to keep");
  expect(host.textContent).toContain("Backups made by hand are never deleted.");
});

it("explains why an automatic backup was not made", async () => {
  const status = (problem: BackupsResponse["status"]["full"]["problem"]) => ({
    ...noBackups.status, full: { last_auto_utc: null, problem, problem_at_utc: 1_700_000_000 },
  });
  const on = ["optional_automation", "auto_backup_full"];
  await show({ status: status({ low_space: { needed_bytes: 40_000_000_000 } }) }, on);
  expect(host.textContent).toContain("needs 40 GB free");
  await show({ status: status("failed") }, []);
  expect(host.textContent).not.toContain("failed on");
});

it("says that automatic work is off", async () => {
  await show({}, ["auto_backup"]);
  expect(host.textContent).toContain("because automatic work is off");
});

it("restores a settings backup and deletes a backup only after a question", async () => {
  await show({ receipts: [settings, full] });
  expect(host.textContent).toContain("Automatic");
  expect(host.textContent).toContain('--restore-tier-b "C:\\Data\\backups\\catalog-tier-b-1.sqlite" --blake3 ab12');
  const restore = vi.spyOn(client, "restoreBackup").mockResolvedValue({ restored_rows: 1, meta: {} as never });
  const remove = vi.spyOn(client, "deleteBackup").mockResolvedValue({ ...noBackups, receipts: [settings] });
  await click("Restore settings from");
  expect(restore).not.toHaveBeenCalled();
  await click("Confirm Restore");
  expect(restore).toHaveBeenCalledWith(2);
  expect(onRestored).toHaveBeenCalled();
  expect(host.textContent).toContain("Settings restored: 1 entry.");
  await click("Delete full catalog backup");
  await click("Confirm Delete");
  expect(remove).toHaveBeenCalledWith(1);
  expect(host.textContent).toContain("Full catalog backup deleted.");
  expect(host.querySelectorAll(".inventory-row")).toHaveLength(1);
});

it("offers no restore for a missing file, and no second full backup while one runs", async () => {
  await show({ receipts: [{ ...settings, file_present: false }], running: { origin: "auto", started_at_utc: 1_700_000_000 } });
  expect(host.textContent).toContain("The file is missing or was changed.");
  expect([...host.querySelectorAll("button")].some(b => b.textContent === "Restore")).toBe(false);
  expect(button("Back up full catalog now").disabled).toBe(true);
  expect(host.textContent).toContain("Backing up the full catalog since");
});

it("hands a full backup over to the row above the footer, and reads the list again when it ends", async () => {
  await show({});
  const job = (state: WorkDto["state"]): WorkDto => ({ id: "7", kind: "back_up_catalog", label: "", started_at_utc: 1, state, stopping: false, done: 0, total: null, result: null, error: null });
  vi.spyOn(client, "createBackup").mockResolvedValue({ work: job("running") });
  await click("Back up full catalog now");
  expect(host.querySelector("[role=alert]")).toBeNull();
  const onChanged = vi.fn();
  const rerender = (works: WorkDto[]) => act(async () => root.render(<BackgroundWorkProvider value={{ works }}><BackupsPanel client={client} switches={[]}
    pendingSwitch={null} onSwitch={onSwitch} onRestored={onRestored} onChanged={onChanged} /></BackgroundWorkProvider>));
  await rerender([job("running")]);
  expect(button("Back up full catalog now").disabled).toBe(true);
  expect(button("Back up settings now").disabled).toBe(false);
  const list = vi.spyOn(client, "listBackups").mockResolvedValue({ ...noBackups, receipts: [full] });
  await rerender([job("done")]);
  expect(list).toHaveBeenCalled();
  expect(onChanged).toHaveBeenCalledTimes(1);
  expect(host.textContent).toContain("Full catalog backup");
});
