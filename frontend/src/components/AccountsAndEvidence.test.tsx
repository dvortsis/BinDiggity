import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ApiClient, ApiError } from "../api";
import { buildDefaultQueryAst, type FileStatusDto, type MediaFactsDto, type ProviderUsageDto, type WatchDto } from "../contracts";
import { AccountsPanel } from "./AccountsPanel";
import { type BrowseQuery } from "./BrowseQueryControls";
import { bucketLabel } from "./CategoryFacetsPanel";
import { collapseDuplicates, fileSize, MediaFacts } from "./FileEvidence";
import { formatMediaValue, mediaFactRows, mediaFieldsFor } from "./mediaFields";
import { PresetDownloadDialog } from "./PresetDownloads";
import { isMemberExpr } from "./queryValidation";
import { watchInput, WatchesPanel } from "./WatchesPanel";

const client = new ApiClient();
let host: HTMLDivElement;
let root: Root;
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  HTMLDialogElement.prototype.showModal ??= function () { this.open = true; };
  HTMLDialogElement.prototype.close ??= function () { this.open = false; };
  host = document.body.appendChild(document.createElement("div")); root = createRoot(host);
});
afterEach(() => { act(() => root.unmount()); host.remove(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });
async function render(view: ReactNode) { await act(async () => root.render(view)); }
function button(name: string) {
  const node = Array.from(host.querySelectorAll("button")).find(b => b.textContent?.trim() === name || b.getAttribute("aria-label") === name);
  if (!node) throw new Error("Missing button " + name);
  return node;
}
async function click(name: string) { await act(async () => button(name).click()); }
async function field(name: string, value: string) {
  const input = Array.from(host.querySelectorAll("label")).find(l => l.textContent?.trim().startsWith(name))?.control as HTMLInputElement;
  await act(async () => {
    Object.getOwnPropertyDescriptor(Object.getPrototypeOf(input), "value")!.set!.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

const usage: ProviderUsageDto = { endpoint_id: "7", name: "Block account", role: "fill", allowance_bytes: 2e9, reset_at_utc: null,
  reset_timezone: null, allow_optional: false, observed_bytes: 2e9, reserved_bytes: 0, period_started_at_utc: null,
  reported_remaining_bytes: null, reported_at_utc: null, exhausted: true, optional_work_allowed: false };
function mockAccounts() {
  const response = { providers: [usage], connections: {} };
  vi.spyOn(client, "getProviderUsage").mockResolvedValue(response);
  vi.spyOn(client, "getBandwidth").mockResolvedValue({ policy: { bytes_per_sec: null, until_utc: null, then_bytes_per_sec: null }, effective_bytes_per_sec: null });
  return response;
}

describe("CFW-002 and CFW-017 usage and bandwidth", () => {
  it("says that an exhausted account stops, and saves an allowance in gigabytes without a guessed reset", async () => {
    const save = vi.spyOn(client, "setProviderAllowance").mockResolvedValue(mockAccounts());
    await render(<AccountsPanel client={client} revision="" />);
    expect(host.textContent).toContain("Allowance used up");
    await field("Data allowance (GB)", "3.5");
    await click("Save allowance");
    expect(save).toHaveBeenCalledWith("7", { allowance_bytes: 3.5e9, reported_remaining_bytes: null, reset_at_utc: null,
      reset_timezone: null, allow_optional: false });
  });

  it("sends the bandwidth cap in bytes per second", async () => {
    mockAccounts();
    const save = vi.spyOn(client, "setBandwidth").mockResolvedValue({
      policy: { bytes_per_sec: 2_500_000, until_utc: null, then_bytes_per_sec: null }, effective_bytes_per_sec: 2_500_000 });
    await render(<AccountsPanel client={client} revision="" />);
    await field("Speed limit (MB per second)", "2.5");
    await click("Save speed limit");
    expect(save).toHaveBeenCalledWith({ bytes_per_sec: 2_500_000, until_utc: null, then_bytes_per_sec: null });
    expect(host.textContent).toContain("2.5 MB/s");
  });
});

describe("CFW-003 provider tests", () => {
  it("runs nothing on its own, and a speed test only after confirmation", async () => {
    mockAccounts();
    const connection = vi.spyOn(client, "testProvider");
    const speed = vi.spyOn(client, "testProviderThroughput").mockResolvedValue({ report: { received_bytes: 5e7, elapsed_ms: 1000,
      bytes_per_second: 5e7, articles_read: 60, articles_missing: 0, ended_by: "bytes", bandwidth_cap: null, connection_limit: 4, error: null } });
    await render(<AccountsPanel client={client} revision="" />);
    await click("Test speed");
    expect(host.textContent).toContain("Download up to 50 MB from Block account?");
    expect(connection).not.toHaveBeenCalled();
    expect(speed).not.toHaveBeenCalled();
    await click("Confirm Start speed test");
    expect(speed).toHaveBeenCalledWith("7", { max_bytes: 5e7, max_seconds: 15, connections: 2, confirmed: true, allow_fill: true }, expect.any(AbortSignal));
    expect(host.textContent).toContain("50 MB/s");
  });

  it("shows each stage and stops a running test on request", async () => {
    mockAccounts();
    let signal: AbortSignal | undefined;
    const test = vi.spyOn(client, "testProvider").mockImplementationOnce((_, s) => { signal = s;
      return new Promise((_, reject) => s!.addEventListener("abort", () => reject(new Error("aborted")))); });
    await render(<AccountsPanel client={client} revision="" />);
    await click("Test connection");
    await click("Stop test");
    expect(signal?.aborted).toBe(true);
    expect(host.querySelector('[role="alert"]')).toBeNull();
    test.mockResolvedValueOnce({ group_name: "alt.test", report: { ok: false, compressed: false, capabilities: [], stages: [
      { stage: "tls", status: "passed", elapsed_ms: 4, detail: "Certificate valid.", failure_class: null },
      { stage: "sign_in", status: "failed", elapsed_ms: 9, detail: "The provider refused the sign-in.", failure_class: "user_or_config_action" }] } });
    await click("Test connection");
    expect(host.textContent).toContain("The provider refused the sign-in.");
    expect(host.textContent).toContain("The connection test failed.");
  });
});

const query: BrowseQuery = { ast: { ...buildDefaultQueryAst("videos"), projection: "sets",
  member_selector: { node: "leaf", value: { op: "eq", field: "sender", value: "ann" } } }, phrase: " demo ",
  branch: { node: "leaf", value: { op: "eq", field: "extension", value: "mkv" } } };

describe("CFW-010 watches", () => {
  it("keeps the phrase and the branch, and watches files", () => {
    const input = watchInput(query, "Demo", false);
    expect(input).toMatchObject({ name: "Demo", search_phrase: "demo", include_existing: false });
    expect(input.query_ast.projection).toBe("files");
    expect(input.query_ast.member_selector).toEqual({ node: "and", value: [query.ast.member_selector, query.branch] });
  });

  it("shows lag and coverage and marks items reviewed without a download", async () => {
    const watch: WatchDto = { ...watchInput(query, "Demo", false), watch_id: 3, enabled: true, watch_revision: 1, seed_state: "too_large",
      backlog: 12, new_items: 1, dropped_items: 0, evaluated_at_utc: 100, last_error: null };
    vi.spyOn(client, "listWatches").mockResolvedValue({ watches: [watch] });
    vi.spyOn(client, "listReviewItems").mockResolvedValue({ next_before: null, items: [{ item_id: 9, watch_id: 3, watch_name: "Demo",
      file_id: "5", display_filename: "demo.mkv", normalized_subject: null, content_type: "videos", known_bytes: 10, post_date_utc: 1,
      reason: "new_file", state: "new", created_at_utc: 1 }] });
    const mark = vi.spyOn(client, "markReviewItems").mockResolvedValue({ reviewed: 1 });
    const download = vi.spyOn(client, "enqueueDownload");
    const open = vi.fn();
    await render(<WatchesPanel client={client} query={query} revision={0} onChanged={vi.fn()} onOpenFile={open} onStatus={vi.fn()} />);
    expect(host.textContent).toContain("12 changed files are waiting to be checked");
    expect(host.textContent).toContain("changes to older files are not reported");
    await click("Open demo.mkv");
    expect(open).toHaveBeenCalledWith("5");
    await click("Mark demo.mkv reviewed");
    expect(mark).toHaveBeenCalledWith({ item_ids: [9] });
    expect(download).not.toHaveBeenCalled();
  });
});

const status = (file_id: string, source_key: string | null, content_key: string | null): FileStatusDto =>
  ({ file_id, source_key, content_key, queued: false, local_copy: null, history: { state: "off" } });

describe("CFW-013 duplicate evidence", () => {
  it("folds only equal posts or equal content, in order, and says why", () => {
    const rows = [status("1", "a", null), status("2", "b", "x"), status("3", "a", null), status("4", "c", "x"), status("5", null, null), status("6", null, null)];
    const { rows: shown, hidden } = collapseDuplicates(rows, row => row);
    expect(shown.map(row => row.file_id)).toEqual(["1", "2", "5", "6"]);
    expect(hidden.get(rows[0])).toEqual({ copies: [rows[2]], reason: "Same post" });
    expect(hidden.get(rows[1])).toEqual({ copies: [rows[3]], reason: "Same verified content" });
    expect(collapseDuplicates(rows, () => undefined).rows).toEqual(rows);
  });
});

const facts: MediaFactsDto = { file_id: "5", container: "mkv", width: 1920, height: 1080, duration_ms: 3_723_000, duration_conflict: false,
  video_codec: "h264", audio_codec: null, frame_rate_milli: 23976, bit_rate: 5_000_000, audio_sample_rate: 48000, audio_channels: 6,
  evidence: "verified_bytes", read_at_utc: 1 };

describe("CFW-014 media fields", () => {
  it("formats values, and separates missing from conflicting ones", () => {
    const rows = new Map(mediaFactRows(facts, "videos"));
    expect(rows.get("Duration")).toBe("1:02:03");
    expect(rows.get("Frame rate")).toBe("23.976 fps");
    expect(rows.get("Audio codec")).toBe("Not stated by the file");
    expect(new Map(mediaFactRows({ ...facts, duration_conflict: true }, "videos")).get("Duration")).toContain("Conflict");
    expect(formatMediaValue("aspect_ratio_milli", 1778)).toBe("1.78:1");
    expect(bucketLabel("audio_sample_rate", { value: "44100", label: "44100" })).toBe("44.1 kHz");
    expect(bucketLabel("duration_bucket", { value: "<1 min", label: "<1 min" })).toBe("<1 min");
    expect(mediaFieldsFor("photos")).not.toContain("video_codec");
    expect(mediaFieldsFor("archives")).toEqual([]);
  });

  it("accepts media predicates in saved searches", () => {
    const leaf = (value: unknown) => ({ node: "leaf", value });
    expect(isMemberExpr(leaf({ op: "gte_i64", field: "duration_ms", value: 60000 }))).toBe(true);
    expect(isMemberExpr(leaf({ op: "eq", field: "frame_rate_milli", value: "23976" }))).toBe(true);
    expect(isMemberExpr(leaf({ op: "eq", field: "video_codec", value: "h264" }))).toBe(true);
    expect(isMemberExpr(leaf({ op: "contains", field: "width", value: "19" }))).toBe(false);
    expect(isMemberExpr(leaf({ op: "gte_i64", field: "video_codec", value: 1 }))).toBe(false);
  });

  it("reads a file only when asked", async () => {
    vi.spyOn(client, "getMediaFacts").mockResolvedValue({ facts: null });
    const probe = vi.spyOn(client, "probeMediaFacts").mockResolvedValue({ facts });
    await render(<MediaFacts client={client} fileId="5" contentType="videos" />);
    expect(probe).not.toHaveBeenCalled();
    await click("Read from the file");
    expect(host.textContent).toContain("1,920 × 1,080 px");
  });
});

describe("CFW-017 destination presets", () => {
  it("queues exactly the previewed paths, and plans again when they changed", async () => {
    vi.spyOn(client, "listPresets").mockResolvedValue({ tokens: [], presets: [{ preset_id: 4, name: "By group", path_template: "{group}", collision: "reject", priority: 1 }] });
    const preview = vi.spyOn(client, "previewPreset").mockResolvedValue({ items: [
      { file_id: "1", dest_rel_path: "alt/a.jpg", state: "ready", reason: null },
      { file_id: "2", dest_rel_path: "alt/b.jpg", state: "conflict", reason: "Taken" }] });
    const queue = vi.spyOn(client, "downloadWithPreset").mockRejectedValueOnce(new ApiError(409, "The destinations changed.", "preset_plan_changed"))
      .mockResolvedValueOnce({ jobs: [] });
    const close = vi.fn(), queued = vi.fn();
    await render(<PresetDownloadDialog client={client} fileIds={["1", "2"]} onClose={close} onQueued={queued} />);
    expect(host.textContent).toContain("1 file will be queued. 1 left out.");
    await click("Download");
    expect(queue).toHaveBeenCalledWith(4, [{ file_id: "1", dest_rel_path: "alt/a.jpg" }]);
    expect(host.textContent).toContain("The destinations changed.");
    expect(preview).toHaveBeenCalledTimes(2);
    expect(close).not.toHaveBeenCalled();
    await click("Download");
    expect(queued).toHaveBeenCalledWith([]);
    expect(close).toHaveBeenCalled();
  });
});

it("marks a size that comes from the posts as approximate and prefers the known one", () => {
  const posted = { posted_bytes: 1_500_000_000 } as FileStatusDto;
  expect(fileSize({ known_bytes: 2048 }, posted)).not.toContain("~");
  expect(fileSize({ known_bytes: null }, posted)).toMatch(/^~1\.\d* GB$/);
  expect(fileSize({ known_bytes: null }, { posted_bytes: null } as FileStatusDto)).toBeNull();
  expect(fileSize({ known_bytes: null })).toBeNull();
});
