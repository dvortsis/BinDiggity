import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiClient } from "../api";
import type { DurableJobDto, FileRowDto, RepairPlanDto } from "../contracts";
import { exportWarnings, readNzbFile, SupplementalNzb } from "./NzbExchange";
import type { NzbIntake } from "./NzbIntake";
import { DownloadLocationProvider } from "./SavedFiles";
import { ContextMenuHost } from "./contextMenu";
import { downloadStatus, FileActions } from "./FileDetails";
import { jobFailureText, JobList } from "./JobList";
import { TransfersView } from "./TransfersView";
import type { TransfersInventory } from "./useTransfers";
(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
let host: HTMLDivElement;
const status = vi.fn();

function render(node: React.ReactNode) {
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
  act(() => root.render(node));
}
async function click(label: string) {
  const button = [...host.querySelectorAll("button")].find(b => b.textContent === label || b.getAttribute("aria-label") === label);
  expect(button, label).toBeTruthy();
  await act(async () => { button!.click(); });
}
afterEach(() => { act(() => root.unmount()); host.remove(); status.mockReset(); });

function job(over: Partial<DurableJobDto>): DurableJobDto {
  return { job_id: "7", kind: "file_download", state: "failed", payload_json: JSON.stringify({ file_id: "31", dest_rel_path: "show.part1.rar" }),
    dedupe_key: null, attempts: 1, max_attempts: 3, failure_class: "source_absent", last_error: "2 parts missing",
    progress_done: 1_500_000_000, progress_total: 2_000_000_000, created_at_utc: 1, updated_at_utc: 2, ...over };
}
function view(client: Partial<ApiClient>, mode: "queue" | "downloads", over: Partial<TransfersInventory> = {}) {
  const inventory = { jobs: [job({})], downloads: { jobs: [], local_copies: [], partials: [] }, summary: null, busy: false, errors: "", jobsError: "",
    downloadsError: "", jobsStale: false, downloadsStale: false, refresh: vi.fn(), reconcileJob: vi.fn(), ...over } as unknown as TransfersInventory;
  render(<TransfersView client={client as ApiClient} tab={mode === "queue" ? "Queue" : "Local copies"} setTab={vi.fn()} inventory={inventory} nzbIntake={{} as NzbIntake}
    selectedFileIds={[]} onCatalogChanged={vi.fn()} onStatus={status} onBrowseGroup={vi.fn()} focusJob={null} />);
  return inventory;
}
const plan: RepairPlanDto = { file_id: "31", verdict: "possible", block_size: 1_000_000, total_blocks: 100, missing_blocks: 3, recovery_blocks: 8,
  recovery_files: 4, fetch_bytes: 4_000_000, files: [{ filename: "show.part1.rar", file_id: "31", byte_size: 9, blocks: 50, missing_blocks: 3, state: "partly_downloaded" }] };

describe("crawls", () => {
  const crawl = (state: DurableJobDto["state"], payload: object) => job({ kind: "header_crawl", state, failure_class: null, last_error: null,
    payload_json: JSON.stringify({ group_name: "alt.binaries.example", ...payload }), progress_done: 500, progress_total: 1000 });
  const list = (jobs: DurableJobDto[], client: Partial<ApiClient> = {}) => render(<JobList label="All crawls" client={client as ApiClient} jobs={jobs} error="" stale={false}
    busy={false} refresh={vi.fn()} reconcile={vi.fn()} status={status} providerOf={() => "Example"} empty="" />);

  it("are not in the queue, which holds only downloads", () => {
    view({}, "queue", { jobs: [crawl("running", {}), job({ kind: "grouping_refresh", job_id: "8" }), job({ job_id: "9" })] });
    expect([...host.querySelectorAll(".job-row strong")].map(title => title.textContent)).toEqual(["show.part1.rar"]);
  });

  it("say what they wait for", () => {
    const text = (waits: DurableJobDto["waits"], more: Partial<DurableJobDto> = {}) => {
      list([{ ...crawl("queued", {}), attempts: 3, waits, ...more }]);
      return host.querySelector(".job-row")!.textContent!;
    };
    expect(text({ for: "crawl", job_id: "7" })).toContain("Waiting for crawl #7 of the same newsgroup");
    const lost = text({ for: "provider" });
    expect(lost).toContain("Waiting for the provider to answer");
    expect(lost).not.toContain("Attempt");
    expect(text(undefined, { state: "paused" })).toContain("until you resume or cancel it");
    expect(text({ for: "turn" }, { state: "running" })).not.toContain("Waiting");
    expect(text(undefined, { state: "succeeded", progress_done: 0, progress_total: 0 })).toContain("Everything was on record already");
  });

  it("show at once that a click has arrived, and why it takes long", async () => {
    vi.useFakeTimers();
    try {
      let answer!: () => void;
      const pauseJob = vi.fn().mockReturnValue(new Promise(resolve => { answer = () => resolve({ job: crawl("paused", {}), changed: true }); }));
      list([crawl("running", {})], { pauseJob });
      await click("Pause job 7");
      await act(async () => vi.advanceTimersByTime(200));
      expect(host.textContent).toContain("Pausing…");
      expect(host.textContent).not.toContain("another write");
      await act(async () => vi.advanceTimersByTime(2500));
      expect(host.textContent).toContain("The catalog is finishing another write first.");
      await act(async () => answer());
      expect(host.textContent).not.toContain("Pausing…");
    } finally { vi.useRealTimers(); }
  });

  it("keep their row and the question before cancelling while they go on", async () => {
    let answer!: () => void;
    const cancelJob = vi.fn().mockReturnValue(new Promise(resolve => { answer = () => resolve({ job: crawl("cancelled", {}), changed: true }); }));
    const show = (jobs: DurableJobDto[]) => act(() => root.render(<JobList label="All crawls" client={{ cancelJob } as unknown as ApiClient} jobs={jobs} error="" stale={false}
      busy={false} refresh={vi.fn()} reconcile={vi.fn()} status={status} empty="" />));
    const first = { ...crawl("queued", {}), job_id: "8", updated_at_utc: 10 }, second = { ...crawl("running", {}), job_id: "9", updated_at_utc: 20 };
    const rows = () => [...host.querySelectorAll("progress")].map(bar => bar.getAttribute("aria-label"));
    list([first, second]);
    const before = rows();
    await click("Cancel job 8");
    // Its turn comes, and its progress makes it the last one that changed.
    show([{ ...first, state: "running", updated_at_utc: 30 }, second]);
    expect(rows()).toEqual(before);
    await click("Confirm Cancel job");
    expect(cancelJob).toHaveBeenCalledWith("8");
    expect(host.querySelector(".confirm-box")!.textContent).toContain("Cancelling…");
    await act(async () => answer());
    expect(host.querySelector(".confirm-box")).toBeNull();
  });

  it("can be tried again, and say why they failed and what they read", async () => {
    const retryJob = vi.fn().mockResolvedValue({ job: crawl("queued", {}), changed: true });
    list([{ ...crawl("failed", { direction: "backward" }), last_error: "The provider refused the login." }], { retryJob });
    expect(host.querySelector(".job-error")!.textContent).toContain("The provider refused the login.");
    expect(host.querySelector(".job-identity small")!.textContent).toContain("Older posts · Example · ");
    await click("Retry job 7");
    expect(retryJob).toHaveBeenCalledWith("7");
  });

  it("shows what a crawl has found while it runs, and keeps it afterwards", () => {
    list([crawl("running", { outcome: { headers: 500, photos: 640, videos: 31, parts: 9 } })]);
    expect(host.querySelector(".job-progress")!.textContent).toBe("50% · 500 of 1,000 headersFound: 640 new photos31 new videos");
    expect(Array.from(host.querySelectorAll<HTMLElement>(".crawl-find"), find => find.title)).toEqual(["640 new photos", "31 new videos"]);
    act(() => root.unmount());
    host.remove();
    list([crawl("succeeded", { recrawl: true, outcome: { headers: 1000, photos: 0, parts: 9, identified: 1 } })]);
    expect(host.querySelector(".job-progress")!.textContent).toBe("Found: 9 missing parts1 newly identified file");
    expect(host.textContent).toContain("Recrawl of everything · ");
  });
});

describe("downloaded files", () => {
  const copy = (id: string, path: string, openable: boolean) => ({ local_copy_id: id, file_id: "3" + id, managed_rel_path: "downloads/" + path,
    openable, blake3_hex: "00", byte_size: 5, state: "finalized", verified_at_utc: 2 });
  const copies = [copy("1", "photo.jpg", true), copy("2", "setup.exe", false)];
  it("clears saved rows independently of missing files, without requesting deletion", async () => {
    const clearLocalCopies = vi.fn(async (ids: readonly string[]) => ({ cleared: ids.length }));
    const deleteDownloads = vi.fn(), deleteLocalCopy = vi.fn(), purgeFileMetadata = vi.fn();
    const inventory = view({ clearLocalCopies, deleteDownloads, deleteLocalCopy, purgeFileMetadata }, "downloads", {
      jobs: [], downloads: { jobs: [], partials: [], local_copies: [...copies, { ...copy("3", "lost.jpg", true), state: "missing" }] },
    });
    await click("Clear downloads/lost.jpg from the list");
    expect(clearLocalCopies).toHaveBeenLastCalledWith(["3"]);
    const saved = host.querySelector<HTMLElement>('section[aria-label="Saved downloads"]')!;
    const toggle = saved.querySelector<HTMLButtonElement>("button[aria-expanded]")!;
    expect(toggle.textContent).toContain("2 files");
    await act(async () => toggle.click());
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(saved.querySelector(".copy-list")).toBeNull();
    await act(async () => toggle.click());
    await act(async () => saved.querySelector<HTMLButtonElement>(".queue-selection button")!.click());
    expect(clearLocalCopies).toHaveBeenLastCalledWith(["1", "2"]);
    await act(async () => saved.querySelector<HTMLInputElement>(".copy-row input")!.click());
    await click("Clear from list");
    expect(clearLocalCopies).toHaveBeenLastCalledWith(["1"]);
    expect(inventory.refresh).toHaveBeenCalledTimes(3);
    expect(deleteDownloads).not.toHaveBeenCalled();
    expect(deleteLocalCopy).not.toHaveBeenCalled();
    expect(purgeFileMetadata).not.toHaveBeenCalled();
  });

  it("restores and saves expansion independently for each section", async () => {
    const getItem = vi.fn((key: string) => key === "bindiggity.downloads.active" ? "false" : null);
    const setItem = vi.fn();
    vi.stubGlobal("localStorage", { getItem, setItem });
    try {
      view({}, "downloads", { jobs: null, downloads: null });
      const toggles = [...host.querySelectorAll<HTMLButtonElement>(".download-toggle")];
      expect(toggles.map(toggle => toggle.getAttribute("aria-expanded"))).toEqual(["false", "true", "true"]);
      await act(async () => toggles[1].click());
      expect(setItem).toHaveBeenCalledWith("bindiggity.downloads.interrupted", "false");
      expect(host.querySelectorAll(".transfer-section .skeleton")).toHaveLength(1);
    } finally { vi.unstubAllGlobals(); }
  });

  it("shows three independent placeholders before the inventories arrive", () => {
    view({}, "downloads", { jobs: null, downloads: null });
    expect(host.querySelectorAll(".transfer-section .skeleton")).toHaveLength(3);
  });

  const done = job({ state: "succeeded", failure_class: null, last_error: null, payload_json: JSON.stringify({ file_id: "31", dest_rel_path: "photo.jpg" }) });
  const downloads = { jobs: [done], local_copies: copies, partials: [] };
  async function show(client: Partial<ApiClient>, mode: "queue" | "downloads", opens_files: boolean) {
    const found = { ...client, getDownloadLocation: vi.fn().mockResolvedValue({ folder: "D:\\Data\\downloads", opens_files }) } as unknown as ApiClient;
    const inventory = { jobs: [done], downloads, refresh: vi.fn(), reconcileJob: vi.fn() } as unknown as TransfersInventory;
    render(<DownloadLocationProvider client={found} enabled><TransfersView client={found} tab={mode === "queue" ? "Queue" : "Local copies"} setTab={vi.fn()} inventory={inventory} nzbIntake={{} as NzbIntake}
      selectedFileIds={[]} onCatalogChanged={vi.fn()} onStatus={status} onBrowseGroup={vi.fn()} focusJob={null} /></DownloadLocationProvider>);
    await act(async () => {});
  }
  const names = () => [...host.querySelectorAll("button")].map(b => b.getAttribute("aria-label") ?? b.textContent);

  it("open in Windows or show their folder, and programs only show it", async () => {
    const client = { openSavedFile: vi.fn().mockResolvedValue({ opened: true }), showDownloadsFolder: vi.fn().mockResolvedValue({ opened: true }) };
    await show(client, "downloads", true);
    expect(host.textContent).toContain("Saved in D:\\Data\\downloads");
    await click("Open downloads/photo.jpg");
    await click("Show downloads/setup.exe in its folder");
    expect(client.openSavedFile.mock.calls).toEqual([["1"], ["2", true]]);
    expect(names()).not.toContain("Open downloads/setup.exe");
    await click("Open folder");
    expect(client.showDownloadsFolder).toHaveBeenCalledOnce();
    client.openSavedFile.mockRejectedValue(new Error("It was moved."));
    await click("Open downloads/photo.jpg");
    expect(host.querySelector('.copy-row [role="alert"]')!.textContent).toBe("It was moved.");
  });

  it("are saved by the browser where the application runs on another computer", async () => {
    const clicked = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
    await show({ savedFileUrl: id => "/saved/" + id }, "downloads", false);
    await click("Save a copy of downloads/setup.exe");
    expect((clicked.mock.contexts[0] as HTMLAnchorElement).getAttribute("href")).toBe("/saved/2");
    clicked.mockRestore();
    expect(names().filter(name => name?.startsWith("Open") || name?.startsWith("Show"))).toEqual([]);
  });

  it("open from a finished job in the queue", async () => {
    const client = { openSavedFile: vi.fn().mockResolvedValue({ opened: true }) };
    await show(client, "queue", true);
    await click("Open photo.jpg");
    expect(client.openSavedFile).toHaveBeenCalledWith("1");
  });
});

describe("downloads", () => {
  it("shows byte progress and queues a PAR2 repair after a check", async () => {
    const client = { getRepairPlan: vi.fn().mockResolvedValue(plan), enqueueRepair: vi.fn().mockResolvedValue({ jobs: [job({ job_id: "8" })] }) };
    view(client, "queue");
    expect(host.textContent).toContain("show.part1.rar");
    expect(host.textContent).toContain("75% · 1.5 GB of 2 GB");
    await click("Job details for show.part1.rar");
    await click("Check for a repair");
    expect(host.textContent).toContain("3 of 100 (estimate)");
    expect(client.enqueueRepair).not.toHaveBeenCalled();
    await click("Start repair");
    expect(client.enqueueRepair).toHaveBeenCalledWith("31");
    expect(status).toHaveBeenCalledWith("Queued the repair.");
  });

  it("shows the advice of a failed job and never the technical text as the message", () => {
    const advice = "4 of 149 parts are missing or damaged at your providers. Try PAR2 repair.";
    expect(jobFailureText(job({ last_error: advice }))).toBe(advice);
    expect(jobFailureText(job({ last_error: "internal persistence error: incomplete after 145 of 149 parts" })))
      .toBe("The requested content was unavailable from the source.");
  });

  it("does not offer a repair that cannot succeed", async () => {
    view({ getRepairPlan: vi.fn().mockResolvedValue({ ...plan, verdict: "not_enough_recovery_blocks" }) }, "queue");
    await click("Job details for show.part1.rar");
    await click("Check for a repair");
    expect(host.textContent).toContain("not enough recovery blocks");
    expect(host.textContent).not.toContain("Start repair");
  });

  it("says when files were downloaded before", () => {
    const queued = "Queued 1 download job(s) for a.rar.";
    const files = (n: number) => Array.from({ length: n }, (_, i) => ({ file_id: String(i), managed_rel_path: `downloads/${i}.rar` }));
    expect(downloadStatus({ jobs: [job({})] }, queued)).toBe(queued);
    expect(downloadStatus({ jobs: [job({})], already_downloaded: files(1) }, queued)).toBe(queued + " 1 file was already downloaded.");
    expect(downloadStatus({ jobs: [], already_downloaded: files(1) }, queued)).toBe("Already downloaded: downloads/0.rar");
    expect(downloadStatus({ jobs: [], already_downloaded: files(3) }, queued)).toBe("All 3 files are already downloaded.");
  });

  it("keeps the note about a finished copy on the page", async () => {
    const already_downloaded = [{ file_id: "4", managed_rel_path: "downloads/notes.nfo" }];
    const client = { enqueueDownload: vi.fn().mockResolvedValue({ jobs: [], already_downloaded }) } as unknown as ApiClient;
    const onStatus = vi.fn(), onRefresh = vi.fn(), other = vi.fn();
    const file = { file_id: "4", display_filename: "notes.nfo", content_type: "unidentified" } as FileRowDto;
    render(<FileActions file={file} client={client} onStatus={onStatus} onRefresh={onRefresh}
      onProtect={other} onViewJob={other} onUnavailable={other} onUndoNotice={other} />);
    await click("Download");
    expect(host.textContent).toContain("Already downloaded: downloads/notes.nfo");
    expect(onStatus).toHaveBeenCalledWith("Already downloaded: downloads/notes.nfo");
    expect(onRefresh).not.toHaveBeenCalled(); // It would replace the status.
  });

  it("saves into the folder that was entered, under the name of the file", async () => {
    const client = { enqueueDownload: vi.fn().mockResolvedValue({ jobs: [] }) } as unknown as ApiClient;
    const other = vi.fn();
    const file = { file_id: "4", display_filename: "a: b.jpg", content_type: "photos" } as FileRowDto;
    render(<FileActions file={file} client={client} onStatus={other} onRefresh={other}
      onProtect={other} onViewJob={other} onUnavailable={other} onUndoNotice={other} />);
    await click("Download");
    expect(client.enqueueDownload).toHaveBeenLastCalledWith("4", undefined);
    const input = host.querySelector<HTMLInputElement>(".download-options input")!;
    act(() => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, "trips\\rome/");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await click("Download");
    expect(client.enqueueDownload).toHaveBeenLastCalledWith("4", "trips/rome/a_ b.jpg");
  });

  it("deletes several saved files after one question", async () => {
    const copy = (id: string) => ({ local_copy_id: id, file_id: id, managed_rel_path: `downloads/${id}.rar`, byte_size: 1_000_000_000, state: "finalized", verified_at_utc: 1, blake3_hex: "", openable: true });
    const deleteDownloads = vi.fn(async () => ({ changed: 2, total_copies: 2, failed_local_paths: [], cleared: 0, partials: 0, stopped: false }));
    HTMLDialogElement.prototype.showModal ??= function (this: HTMLDialogElement) { this.open = true; };
    HTMLDialogElement.prototype.close ??= function (this: HTMLDialogElement) { this.open = false; };
    const inventory = view({ deleteDownloads }, "downloads", { downloads: { jobs: [], local_copies: ["1", "2", "3"].map(copy), partials: [] } });
    const menus = host.appendChild(document.createElement("div")), menuRoot = createRoot(menus);
    act(() => menuRoot.render(<ContextMenuHost />));
    expect(host.querySelector(".copy-selection .muted")!.textContent).toBe("3 files, 3 GB");
    await act(async () => { host.querySelector<HTMLInputElement>("[aria-label='Select all local copies']")!.click(); });
    await act(async () => { host.querySelector<HTMLInputElement>("[aria-label='Select downloads/2.rar']")!.click(); });
    expect(host.querySelector(".copy-selection strong")!.textContent).toBe("2 selected");
    await click("Delete…");
    expect(deleteDownloads).not.toHaveBeenCalled();
    expect(menus.querySelector("dialog")!.textContent).toContain("Delete 2 files from the disk?That frees 2 GB.");
    await click("Delete 2 files");
    expect(deleteDownloads).toHaveBeenCalledWith({ local_copy_ids: ["1", "3"] });
    expect(status).toHaveBeenCalledWith("Deleted 2 saved files.");
    expect(inventory.refresh).toHaveBeenCalled();
    act(() => menuRoot.unmount());
  });

  const partial = (id: string, name: string) => ({ file_id: id, dest_rel_path: name, bytes_done: 5_000_000, byte_size: 9_000_000, updated_at_utc: 5 });
  const interrupted = () => {
    const client = {
      enqueueDownload: vi.fn().mockResolvedValue({ jobs: [] }), clearPartialDownloads: vi.fn(async (ids: readonly string[]) => ({ cleared: ids.length })),
      deleteDownloads: vi.fn(async (what: { partial_file_ids?: readonly string[] }) => ({ changed: 0, total_copies: 0, failed_local_paths: [], cleared: 0, partials: what.partial_file_ids!.length, stopped: false })),
    };
    HTMLDialogElement.prototype.showModal ??= function (this: HTMLDialogElement) { this.open = true; };
    HTMLDialogElement.prototype.close ??= function (this: HTMLDialogElement) { this.open = false; };
    const downloads = { jobs: [], local_copies: [], partials: [partial("31", "show.part1.rar"), partial("32", "b.rar"), partial("33", "c.rar"), partial("34", "d.rar")] };
    const inventory = view(client, "downloads", { downloads, jobs: [job({ state: "running", payload_json: JSON.stringify({ file_id: "32" }) })] });
    const menus = host.appendChild(document.createElement("div")), menuRoot = createRoot(menus);
    act(() => menuRoot.render(<ContextMenuHost />));
    return { client, inventory, menus, done: () => act(() => menuRoot.unmount()) };
  };

  it("resumes, clears or deletes an interrupted download, but not a running one", async () => {
    const { client, menus, done } = interrupted();
    expect(host.textContent).toContain("5 MB of 9 MB");
    expect(host.querySelector('[aria-label="Resume download b.rar"]')).toBeNull();
    expect(host.querySelector<HTMLInputElement>('[aria-label="Select b.rar"]')!.disabled).toBe(true);
    await click("Resume download show.part1.rar");
    expect(client.enqueueDownload).toHaveBeenCalledWith("31", "show.part1.rar");
    await click("Clear show.part1.rar from the list");
    expect(client.clearPartialDownloads).toHaveBeenCalledWith(["31"]);
    expect(status).toHaveBeenLastCalledWith("Cleared 1 interrupted download from the list. No file was deleted.");
    await click("Delete the unfinished download show.part1.rar");
    expect(client.deleteDownloads).not.toHaveBeenCalled();
    expect(menus.querySelector("dialog")!.textContent).toContain("Delete this unfinished file?show.part1.rar. The 5 MB already downloaded are deleted from the disk.");
    await click("Delete 1 file");
    expect(client.deleteDownloads).toHaveBeenCalledWith({ partial_file_ids: ["31"] });
    expect(status).toHaveBeenLastCalledWith("Deleted 1 unfinished file.");
    done();
  });

  it("clears or deletes all or the selected interrupted downloads, without the running one", async () => {
    const { client, inventory, done } = interrupted();
    expect(host.querySelector(".copy-selection .muted")!.textContent).toBe("3 files, 15 MB");
    await click("Clear all");
    expect(client.clearPartialDownloads).toHaveBeenLastCalledWith(["31", "33", "34"]);
    expect(inventory.refresh).toHaveBeenCalled();
    await click("Resume all");
    expect(client.enqueueDownload.mock.calls.map(call => call[0])).toEqual(["31", "33", "34"]);
    expect(status).toHaveBeenLastCalledWith("Queued 3 downloads.");
    await act(async () => { host.querySelector<HTMLInputElement>("[aria-label='Select all interrupted downloads']")!.click(); });
    await act(async () => { host.querySelector<HTMLInputElement>("[aria-label='Select c.rar']")!.click(); });
    expect(host.querySelector(".copy-selection strong")!.textContent).toBe("2 selected");
    await click("Delete…");
    await click("Delete 2 files");
    expect(client.deleteDownloads).toHaveBeenCalledWith({ partial_file_ids: ["31", "34"] });
    expect(host.querySelector(".copy-selection strong")).toBeNull();
    done();
  });
});

describe("NZB exchange", () => {
  it("asks before a match by name only and passes the answer on", async () => {
    const client = {
      previewSupplementalNzb: vi.fn().mockResolvedValue({ file_id: "31", expected_parts: 3, missing_parts_before: 1, missing_parts_after: 0, unmatched_files: 2,
        needs_confirmation: true, matches: [{ subject: "s", evidence: "name_and_poster", shared_articles: 0, new_parts: [2], alternative_parts: [1, 3], new_declared_bytes: 0 }] }),
      supplementalNzb: vi.fn().mockResolvedValue({ job_id: "7", added_segments: 1, added_alternatives: 2 }),
    };
    render(<SupplementalNzb client={client as unknown as ApiClient} jobId="7" nzb="<nzb/>" onAttached={status} />);
    await click("Check this NZB");
    expect(host.textContent).toContain("matches by filename and poster only");
    expect(client.supplementalNzb).not.toHaveBeenCalled();
    await click("Add the missing parts");
    expect(client.supplementalNzb).toHaveBeenCalledWith("7", "<nzb/>", true);
    expect(status).toHaveBeenCalledWith(expect.stringContaining("Added 1 part and 2 alternative articles"));
  });

  it("keeps files that are not UTF-8 as files and sends them unchanged", async () => {
    render(null);
    const latin = new File([new Uint8Array([60, 233, 62])], "a.nzb");
    expect(await readNzbFile(latin)).toBe(latin);
    expect(await readNzbFile(new File(["<nzb/>"], "b.nzb"))).toBe("<nzb/>");
    const send = vi.spyOn(globalThis, "fetch").mockResolvedValue(Response.json({}));
    await new ApiClient().importNzb(latin, "alt.b&c", "Straße{{a b}}.nzb");
    const [url, init] = send.mock.calls[0]!;
    expect(url).toBe("/api/v1/nzb/import?group_name=alt.b%26c");
    expect(init!.body).toBe(latin);
    expect(init!.headers).toEqual({ "Content-Type": "application/x-nzb",
      "Content-Disposition": "attachment; filename*=UTF-8''Stra%C3%9Fe%7B%7Ba%20b%7D%7D.nzb" });
    send.mockRestore();
  });

  it("lists what an export lacks", () => {
    render(null);
    expect(exportWarnings({ file_count: 2, total_segments: 3, missing_parts: 2, incomplete_files: ["1"], empty_files: [], unnamed_files: 0,
      without_groups: 0, unconfirmed_availability: 2, unavailable_files: 0 })).toEqual([
      "1 file is incomplete: 2 parts missing.", "Availability of 2 files has not been checked."]);
  });
});
