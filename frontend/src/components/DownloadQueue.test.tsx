import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ApiClient } from "../api";
import type { DownloadQueueDto, DurableJobDto, JobState } from "../contracts";
import { ContextMenuHost } from "./contextMenu";
import { formatUtc } from "./format";
import { DownloadQueue } from "./DownloadQueue";
import type { LocalCopy } from "./JobList";
import { amountOf, durationText, inSections, leftText, leftToDownload, neighbour, paceText, useDownloadQueue } from "./queueFigures";
(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const GB = 1_000_000_000, MB = 1_000_000;
function job(id: number, state: JobState, over: Partial<DurableJobDto> = {}): DurableJobDto {
  return { job_id: String(id), kind: "file_download", state, payload_json: JSON.stringify({ file_id: String(id), dest_rel_path: `file-${id}.rar` }), dedupe_key: null,
    attempts: 0, max_attempts: 3, failure_class: null, last_error: null, progress_done: 0, progress_total: GB, priority: 0, queue_rank: id, created_at_utc: 1, updated_at_utc: id, ...over };
}
const queue = (over: Partial<DownloadQueueDto> = {}): DownloadQueueDto => ({ now_utc: 1000, paused: false, paused_until_utc: null, at_once: 2, hold: null,
  connections: { active: 12, limit: 30 }, speed_limit: null, bytes_per_sec: 50 * MB, history: [0, 10 * MB, 50 * MB], history_step_secs: 2, session_bytes: 3 * GB,
  jobs: { "7": { bytes_per_sec: 20 * MB, bytes_done: 600 * MB, bytes_total: GB, parts_done: 600, parts_total: 1000, parts_missing: 0 } }, ...over });
const some = () => [job(1, "queued"), job(2, "queued", { queue_rank: 9 }), job(3, "paused", { progress_done: 400 * MB }), job(4, "failed", { last_error: "2 parts are missing." }),
  job(5, "succeeded"), job(6, "queued", { priority: 1 }), job(7, "running", { progress_done: 500 * MB }), job(8, "cancelled")];

let root: Root, host: HTMLDivElement;
const status = vi.fn(), refresh = vi.fn(), setQueue = vi.fn();
const client = {
  changeDownloads: vi.fn(async (ids: string[]) => ({ changed: ids.length })), moveDownloads: vi.fn(async () => ({ changed: true })), startDownloadNow: vi.fn(async () => ({ changed: true })),
  clearDownloads: vi.fn(async (_: string[], ids: string[]) => ({ cleared: ids.length })),
  deleteDownloads: vi.fn(async ({ job_ids }: { job_ids: string[] }) => ({ changed: 1, total_copies: 2, failed_local_paths: ["downloads/file-9.rar"], cleared: job_ids.length - 1, stopped: false })),
  pauseDownloadQueue: vi.fn(async () => queue({ paused: true })), resumeDownloadQueue: vi.fn(async () => queue()),
  setDownloadsAtOnce: vi.fn(async () => queue()), setBandwidth: vi.fn(async () => ({})), setJobPriority: vi.fn(async () => ({})),
};
beforeEach(() => {
  HTMLDialogElement.prototype.showModal ??= function (this: HTMLDialogElement) { this.open = true; };
  HTMLDialogElement.prototype.close ??= function (this: HTMLDialogElement) { this.open = false; };
  host = document.body.appendChild(document.createElement("div")); root = createRoot(host);
});
afterEach(() => { act(() => root.unmount()); host.remove(); vi.clearAllMocks(); });

function show(jobs: DurableJobDto[] | null = some(), figures: DownloadQueueDto | null = queue()) {
  act(() => root.render(<><DownloadQueue client={client as unknown as ApiClient} jobs={jobs} error="" stale={false} figures={{ queue: figures, setQueue, refresh: vi.fn() }}
    copyOf={job => job.state === "succeeded" ? { local_copy_id: `c${job.job_id}`, byte_size: 2 * GB } as LocalCopy : undefined} refresh={refresh} status={status} /><ContextMenuHost /></>));
}
const named = <T extends Element = HTMLButtonElement>(label: string) => {
  const found = [...document.querySelectorAll<T>("button, select, input")].find(e => e.getAttribute("aria-label") === label || e.textContent === label);
  expect(found, label).toBeTruthy();
  return found!;
};
const click = (label: string) => act(async () => { named(label).click(); });
const choose = (label: string, value: string) => act(async () => {
  const select = named<HTMLSelectElement>(label);
  select.value = value;
  select.dispatchEvent(new Event("change", { bubbles: true }));
});
const titles = () => [...host.querySelectorAll(".job-row strong")].map(e => e.textContent);
const EVERY = ["running", "queued", "paused", "succeeded", "failed", "cancelled"];
const labels = () => [...document.querySelectorAll("[role^='menuitem']")].map(e => e.querySelector(".context-label")!.textContent);
const choice = (label: string) => act(async () => { [...document.querySelectorAll<HTMLElement>("[role^='menuitem']")].find(e => e.dataset.label === label)!.click(); });
const row = (id: number) => [...host.querySelectorAll<HTMLElement>(".job-row")].find(e => e.textContent!.includes(`file-${id}.rar`))!;

describe("the order of the queue", () => {
  it("begins with what is downloading, then what comes next in its turn, and ends with the latest results", () => {
    show();
    expect([...host.querySelectorAll(".download-section h2")].map(e => e.textContent)).toEqual(["Downloading 1", "Up next 3", "Paused 1", "Failed 1", "Finished 1", "Cancelled 1"]);
    expect(titles()).toEqual([7, 6, 1, 2, 3, 4, 5, 8].map(id => `file-${id}.rar`));
    expect([6, 1, 2].map(id => row(id).querySelector(".job-kind-icon")!.textContent)).toEqual(["1", "2", "3"]);
  });

  it("moves a row by one place, or by dragging it", async () => {
    const queued = inSections(some()).queued;
    expect(neighbour(queued, "6", "up")).toBeNull();
    expect(neighbour(queued, "1", "up")).toEqual({ before: "6" });
    expect(neighbour(queued, "6", "down")).toEqual({ before: "2" });
    expect(neighbour(queued, "1", "down")).toBe("last");
    show();
    const drag = (type: string, on: HTMLElement, clientY = 0) => act(async () => {
      const event = Object.assign(new Event(type, { bubbles: true, cancelable: true }), { clientY, dataTransfer: { setData() {}, effectAllowed: "" } });
      on.dispatchEvent(event);
    });
    await drag("dragstart", row(2));
    await drag("dragover", row(6), -5);
    expect(row(6).dataset.over).toBe("before");
    await drag("drop", row(6));
    expect(client.moveDownloads).toHaveBeenLastCalledWith(["2"], { before: "6" });
    await drag("dragstart", row(6));
    await drag("dragover", row(2), 5);
    await drag("drop", row(2));
    expect(client.moveDownloads).toHaveBeenLastCalledWith(["6"], "last");
    expect(row(7).draggable).toBe(false);
  });
});

describe("the figures of the queue", () => {
  it("shows propagation times from jobs and the live queue without treating waits as progress", () => {
    const queued = job(1, "queued", { failure_class: "transient_remote", propagation_wait_until_utc: 2000 });
    show([queued], null);
    expect(row(1).textContent).toContain("Waiting for propagation until " + formatUtc(2000));
    expect(row(1).textContent).not.toContain("Waiting for the provider");
    const live = queue({ jobs: { "1": { state: "queued", waiting_propagation: true, propagation_wait_until_utc: 3000 } } });
    show([queued], live);
    expect(row(1).textContent).toContain("Waiting for propagation until " + formatUtc(3000));
    show([{ ...queued, state: "running" }], live);
    expect(row(1).textContent).not.toContain("Waiting for propagation");
    expect(row(1).textContent).not.toContain("NaN");
  });

  it("show the speed, the time left and how far each download is", () => {
    show();
    const head = host.querySelector(".queue-status")!;
    expect(head.querySelector(".queue-speed")!.textContent).toBe("50 MB/s");
    expect([...head.querySelectorAll("dd")].map(e => e.textContent)).toEqual(["1 min", "~3.4 GB in 4 files", "3 GB", "12 of 30"]);
    expect(row(7).querySelector(".job-progress")!.textContent).toBe("60% · 600 MB of 1 GB20 MB/s · 20 s left");
    expect(row(7).textContent).toContain("Part 600 of 1,000");
    expect(row(3).querySelector(".job-progress")!.textContent).toBe("40% · 400 MB of 1 GB");
    expect(paceText(some(), queue())).toBe("50 MB/s · 1 min left");
    expect(paceText(some(), queue({ bytes_per_sec: null }))).toBe("");
  });

  it("say what is not known", () => {
    const open = inSections([job(1, "queued", { progress_total: null }), job(2, "running", { progress_done: 1 })]);
    expect(leftText(leftToDownload(open, null))).toBe("at least 1 GB");
    expect(leftText(leftToDownload(inSections([job(1, "queued", { progress_total: null })]), null))).toBe("Size unknown");
    expect(amountOf(job(7, "paused", { progress_done: 5 }), queue()).done).toBe(5);
    expect([0.2, 59, 150, 3600, 5000, 100_000, 9e9].map(durationText)).toEqual(["1 s", "59 s", "3 min", "1 h", "1 h 23 min", "1 d 4 h", "more than 2 weeks"]);
  });

  it("say why nothing is downloaded", () => {
    show(some().filter(({ state }) => state !== "running"), queue({ hold: "unreachable", bytes_per_sec: null, jobs: {} }));
    expect(host.querySelector(".queue-speed")!.textContent).toContain("Waiting");
    expect(host.querySelector(".queue-hold")!.textContent).toContain("No provider can be reached.");
    show([job(1, "succeeded")], queue({ hold: "unreachable" }));
    expect(host.querySelector(".queue-hold")).toBeNull();
  });
});

describe("the controls of the queue", () => {
  it("pause it, also for a time, and resume it", async () => {
    show();
    await click("Pause queue");
    expect(client.pauseDownloadQueue).toHaveBeenLastCalledWith(undefined);
    expect(setQueue).toHaveBeenLastCalledWith(expect.objectContaining({ paused: true }));
    await click("Pause the queue for a time");
    await click("For 1 hour");
    expect(client.pauseDownloadQueue).toHaveBeenLastCalledWith(60);
    show(some(), queue({ paused: true, hold: "paused", paused_until_utc: 5000 }));
    expect(host.querySelector(".queue-hold")!.textContent).toContain("The queue is paused until");
    await click("Resume queue");
    expect(client.resumeDownloadQueue).toHaveBeenCalledOnce();
  });

  it("set how many run at once and how fast", async () => {
    show();
    await choose("Downloads at once", "4");
    expect(client.setDownloadsAtOnce).toHaveBeenCalledWith(4);
    await choose("Speed limit for downloads, crawls and previews together", "5000000");
    expect(client.setBandwidth).toHaveBeenCalledWith({ bytes_per_sec: 5 * MB, until_utc: null, then_bytes_per_sec: null });
  });

  it("change one download from its row", async () => {
    show();
    await click("Download file-2.rar now");
    expect(client.startDownloadNow).toHaveBeenCalledWith("2");
    await click("Pause file-7.rar");
    expect(client.changeDownloads).toHaveBeenLastCalledWith(["7"], "pause");
    await click("Resume file-3.rar");
    expect(client.changeDownloads).toHaveBeenLastCalledWith(["3"], "resume");
    await click("Retry file-4.rar");
    expect(client.changeDownloads).toHaveBeenLastCalledWith(["4"], "retry");
    expect(refresh).toHaveBeenCalledTimes(4);
  });

  it("ask before throwing away what is already here, and only then", async () => {
    show();
    await click("Cancel file-1.rar");
    expect(client.changeDownloads).toHaveBeenLastCalledWith(["1"], "cancel");
    await click("Cancel file-7.rar");
    expect(client.changeDownloads).toHaveBeenCalledOnce();
    expect(document.querySelector("dialog")!.textContent).toContain("The 600 MB that are already here are deleted.");
    await click("Stop and delete");
    expect(client.changeDownloads).toHaveBeenLastCalledWith(["7"], "cancel");
  });

  it("offer moves and priorities in the menu of a row", async () => {
    show();
    await click("More actions for file-1.rar");
    const entries = () => [...document.querySelectorAll("[role^='menuitem']")].map(e => e.querySelector(".context-label")!.textContent);
    expect(entries()).toEqual(["Select", "Download now", "Pause", "Cancel", "Details", "Copy name", "Move", "Priority", "Clear from list", "Delete…"]);
    await act(async () => { [...document.querySelectorAll<HTMLElement>("[role='menuitem']")].find(e => e.dataset.label === "Move")!.click(); });
    await act(async () => { [...document.querySelectorAll<HTMLElement>("[role='menuitem']")].find(e => e.dataset.label === "Up")!.click(); });
    expect(client.moveDownloads).toHaveBeenLastCalledWith(["1"], { before: "6" });
  });

  it("change all that are selected, and only what the filter shows", async () => {
    show();
    const box = (id: number, shiftKey = false) => act(async () => {
      named<HTMLInputElement>(`Select file-${id}.rar`).dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, shiftKey }));
    });
    await box(6);
    await box(3, true);
    expect(host.querySelector(".queue-selection strong")!.textContent).toBe("4 selected");
    await click("Pause");
    expect(client.changeDownloads).toHaveBeenLastCalledWith(["6", "1", "2"], "pause");
    await click("To the top");
    expect(client.moveDownloads).toHaveBeenLastCalledWith(["6", "1", "2", "3"], "first");
    await click("Deselect all");
    await click("Failed1");
    expect(titles()).toEqual(["file-4.rar"]);
    await act(async () => { named<HTMLInputElement>("Select all downloads in the list").click(); });
    await click("Clear from list");
    expect(client.clearDownloads).toHaveBeenLastCalledWith(EVERY, ["4"]);
  });

  it("clear what has finished without a question, because no file goes", async () => {
    show([...some(), job(9, "succeeded")]);
    await click("Clear from list");
    expect(client.clearDownloads).toHaveBeenCalledWith(EVERY, ["9", "5"]);
    expect(status).toHaveBeenCalledWith("Cleared 2 downloads from the list. The files stay.");
  });

  it("clear the whole list, and ask when that stops something", async () => {
    show();
    await click("Clear or delete all");
    expect(labels()).toEqual(["Clear the 3 that have ended from the list", "Clear all 8 from the list", "Delete all 8…"]);
    await choice("Clear the 3 that have ended from the list");
    expect(client.clearDownloads).toHaveBeenLastCalledWith(EVERY, ["4", "5", "8"]);
    await click("Clear or delete all");
    await choice("Clear all 8 from the list");
    expect(client.clearDownloads).toHaveBeenCalledOnce();
    const question = document.querySelector("dialog")!;
    expect(question.textContent).toContain("5 of them have not finished and are stopped. No file is deleted. The 1 GB that are already here stay under Downloads");
    await act(async () => { [...question.querySelectorAll("button")].find(e => e.textContent === "Clear from list")!.click(); });
    expect(client.clearDownloads).toHaveBeenLastCalledWith(EVERY, ["1", "2", "3", "4", "5", "6", "7", "8"]);
  });

  it("delete files only after a question that says which", async () => {
    show([job(5, "succeeded"), job(9, "succeeded"), job(3, "paused", { progress_done: 400 * MB })]);
    await click("Clear or delete all");
    await choice("Delete all 3…");
    expect(document.querySelector("dialog")!.textContent).toContain(
      "2 saved files (4 GB) are deleted from the disk. 1 has not finished and is stopped. The 400 MB of unfinished files are deleted too. All of them leave the list.");
    expect(client.deleteDownloads).not.toHaveBeenCalled();
    await click("Delete 2 files");
    expect(client.deleteDownloads).toHaveBeenCalledWith({ job_ids: ["5", "9", "3"] });
    expect(status).toHaveBeenCalledWith("Deleted 1 saved file. 2 downloads left the list. 1 file could not be deleted. It is protected, in use, or changed by another program.");
    // The same for one, from its menu, and for the files of a search.
    await click("More actions for file-5.rar");
    await choice("Delete…");
    expect(document.querySelector("dialog")!.textContent).toContain("file-5.rar. The saved file (2 GB) is deleted from the disk. It leaves the list.");
    await click("Delete 1 file");
    expect(client.deleteDownloads).toHaveBeenLastCalledWith({ job_ids: ["5"] });
  });
});

describe("following the queue", () => {
  function Follow({ client, running, here }: { client: ApiClient; running: boolean; here: boolean }) {
    return <output>{useDownloadQueue(client, running, here).queue?.session_bytes ?? "none"}</output>;
  }
  it("reads the figures only on its page or while something runs", async () => {
    vi.useFakeTimers();
    try {
      const getDownloadQueue = vi.fn(async () => queue());
      const follow = (running: boolean, here: boolean) => act(async () => root.render(<Follow client={{ getDownloadQueue } as unknown as ApiClient} running={running} here={here} />));
      await follow(false, false);
      await act(async () => { await vi.advanceTimersByTimeAsync(10_000); });
      expect(getDownloadQueue).not.toHaveBeenCalled();
      await follow(true, true);
      await act(async () => { await vi.advanceTimersByTimeAsync(5_100); });
      expect(getDownloadQueue).toHaveBeenCalledTimes(6);
      expect(host.textContent).toBe("3000000000");
      getDownloadQueue.mockRejectedValue(new Error("gone"));
      await act(async () => { await vi.advanceTimersByTimeAsync(1_000); });
      expect(host.textContent).toBe("none");
    } finally { vi.useRealTimers(); }
  });
});
