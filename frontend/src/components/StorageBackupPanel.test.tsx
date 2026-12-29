import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ApiClient } from "../api";
import type { StorageLocations } from "../contracts";
import { LocationsPanel } from "./StorageBackupPanel";

let host: HTMLDivElement;
let root: Root;
let client: ApiClient;
let status: StorageLocations;
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
  client = new ApiClient();
  const item = { path: "C:/Data", file_system: "NTFS", available: true, has_permissions: true, custom: false,
    free_bytes: 5000, used_bytes: 9000, pending: null, pending_error: null, different_volume: false };
  status = {
    data: item, downloads: { ...item, path: "C:/Data/downloads" }, cache: { ...item, path: "D:/Cache", custom: true, different_volume: true },
    downloads_blocking: { local_copies: 0, local_bytes: 0, partials: 0, partial_bytes: 0, deletions: 0, deletion_bytes: 0 },
    can_edit: true, restart_required: false,
  };
  vi.spyOn(client, "getStorageLocations").mockResolvedValue(status);
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.unstubAllGlobals();
});
const render = () => act(async () => { root.render(<LocationsPanel client={client} />); });
const button = (name: string) => Array.from(host.querySelectorAll("button")).find(b => b.textContent === name)!;
const click = (el: HTMLElement) => act(async () => { el.click(); });

it("shows paths and a read-only browser explanation", async () => {
  status.can_edit = false;
  await render();
  expect(host.textContent).toContain("D:/Cache");
  expect(host.textContent).toContain("read-only");
  expect(host.textContent).toContain("Different drive");
  expect(host.querySelector("button")).toBeNull();
});
it("blocks Downloads and allows cache reset and cancellation", async () => {
  status.downloads_blocking.partials = 2;
  const reset = vi.spyOn(client, "setStorageLocation").mockResolvedValue({ ...status, restart_required: true, cache: { ...status.cache, pending: "C:/Data/cache" } });
  const cancel = vi.spyOn(client, "cancelStorageLocation").mockResolvedValue(status);
  await render();
  expect(button("Change").disabled).toBe(true);
  expect(host.textContent).toContain("unfinished downloads (2");
  await click(button("Reset to default"));
  expect(reset).toHaveBeenCalledWith("cache", undefined);
  expect(host.textContent).toContain("Restart required");
  await click(button("Cancel pending"));
  expect(cancel).toHaveBeenCalledWith("cache");
  expect(host.textContent).not.toContain("Restart required");
});
it("requires both consents before submitting only the picker token", async () => {
  vi.spyOn(client, "pickStorageLocation").mockResolvedValue({ token: "picked", preview: {
    role: "downloads", path: "X:/BinDiggity Downloads", file_system: "exFAT", has_permissions: false, different_volume: true, free_bytes: 10000,
  } });
  const save = vi.spyOn(client, "setStorageLocation").mockResolvedValue(status);
  await render();
  await click(button("Change"));
  expect(host.textContent).toContain("VeraCrypt");
  expect(host.textContent).toContain("exFAT has no file permissions");
  const boxes = host.querySelectorAll("input");
  expect(button("Save for restart").disabled).toBe(true);
  await click(boxes[0]);
  expect(button("Save for restart").disabled).toBe(true);
  await click(boxes[1]);
  await click(button("Save for restart"));
  expect(save).toHaveBeenCalledWith("downloads", { token: "picked", accept_different_volume: true, accept_no_permissions: true });
});
