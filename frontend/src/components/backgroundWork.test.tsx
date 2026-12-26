import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ApiClient } from "../api";
import type { CategoryDeletePlanDto, PrunePlanDto, WorkDto } from "../contracts";
import { OldPostRow, Tray, useBackgroundWork, useOldPostCount, WorkRows, workResult } from "./backgroundWork";
import { useCategoryQuestionHost, type CategoryQuestion } from "./CategoryDialogs";

const work = (changes: Partial<WorkDto> = {}): WorkDto => ({
  id: "7", kind: "delete_files", label: "alice", started_at_utc: 1, state: "running", stopping: false, done: 0, total: null, result: null, error: null, ...changes,
});
const plan = (files: number): CategoryDeletePlanDto => ({ matching_files: files, eligible_files: files, skipped_protected_files: 0, local_copies_count: 0, local_copies_bytes: 0, affected_sets: 0 });
const scope = { scope: "group", value: "1" } as const;

let host: HTMLElement, root: Root, client: ApiClient;
let background: ReturnType<typeof useBackgroundWork>, oldPosts: ReturnType<typeof useOldPostCount>, ask: (question: CategoryQuestion) => void;
const ended = vi.fn(), status = vi.fn(), refresh = vi.fn();
const button = (name: string) => [...host.querySelectorAll("button")].find(b => b.textContent === name || b.getAttribute("aria-label") === name);
const press = (name: string) => act(async () => { button(name)!.click(); });
const tray = () => host.querySelector(".tray")!.textContent;

function Page() {
  background = useBackgroundWork(client, true, ended);
  oldPosts = useOldPostCount(client);
  const questions = useCategoryQuestionHost();
  ({ ask } = questions);
  const [typed, setTyped] = useState("");
  return <><input aria-label="Search" value={typed} onChange={e => setTyped(e.target.value)} />
    <Tray>{questions.rows}<OldPostRow {...oldPosts} onOpen={() => {}} /><WorkRows {...background} onStatus={status} /></Tray></>;
}
const begin = (kind: "delete" | "block" = "delete") => act(async () => ask(kind === "delete"
  ? { kind, client, label: "alice", note: "", target: { scope, content_type: null, predicates: [] }, onRefresh: refresh, onStatus: status }
  : { kind, client, label: "alice", note: "", target: { predicates: [] }, onRefresh: refresh, onUndoNotice: status }));

beforeEach(async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  HTMLDialogElement.prototype.showModal ??= function (this: HTMLDialogElement) { this.open = true; };
  HTMLDialogElement.prototype.close ??= function (this: HTMLDialogElement) { this.open = false; };
  ended.mockReset(); status.mockReset(); refresh.mockReset();
  client = new ApiClient();
  vi.spyOn(client, "listWork").mockResolvedValue({ work: [] });
  vi.spyOn(client, "dismissWork").mockResolvedValue({ removed: true });
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
  await act(async () => root.render(<Page />));
});
afterEach(() => { act(() => root.unmount()); host.remove(); vi.useRealTimers(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });

it("shows how far work is, stops it, and says what was done", async () => {
  await act(async () => background.put(work()));
  expect(tray()).toContain("Deleting files from “alice”…Looking for the files…");
  await act(async () => background.put(work({ done: 3000, total: 12000 })));
  expect(tray()).toContain("3,000 of 12,000 files");
  expect(host.querySelector('[role="progressbar"]')?.getAttribute("aria-valuenow")).toBe("25");
  const stop = vi.spyOn(client, "stopWork").mockResolvedValue({ work: work({ done: 3000, total: 12000, stopping: true }) });
  await press("Stop");
  expect(stop).toHaveBeenCalledExactlyOnceWith("7");
  expect(button("Stop")!.disabled).toBe(true);
  const last = work({ state: "stopped", result: { deleted_files: 4000, total_files: 12000, stopped: true } });
  await act(async () => { background.put(last); background.put(work({ done: 3500, total: 12000 })); });
  expect(tray()).toContain("Stopped. Deleted 4,000 of 12,000 files from “alice”.");
  expect(ended).toHaveBeenCalledExactlyOnceWith(last);
  await press("Dismiss");
  expect(client.dismissWork).toHaveBeenCalledExactlyOnceWith("7");
  // A report that comes late does not bring it back.
  await act(async () => background.put(last));
  expect(tray()).toBe("");
});

it("shows several at once, and dismisses all that have ended together", async () => {
  await act(async () => {
    background.put(work({ id: "1", state: "done", result: { deleted_files: 1, total_files: 1 } }));
    background.put(work({ id: "2", kind: "check_catalog", label: "", state: "failed", error: "The disk is full." }));
    background.put(work({ id: "3", kind: "queue_downloads", label: "", done: 200, total: 900 }));
    background.put(work({ id: "4", kind: "count_group" }));
  });
  expect(host.querySelectorAll(".tray-row")).toHaveLength(3);
  expect(host.querySelector('[role="alert"]')?.textContent).toBe("Checking the catalog did not work. The disk is full.");
  await press("Dismiss all");
  expect(host.querySelectorAll(".tray-row")).toHaveLength(1);
  expect(tray()).toContain("200 of 900 files");
});

it("finds work from before the page was opened, and its end without live updates", async () => {
  vi.useFakeTimers();
  vi.mocked(client.listWork).mockResolvedValue({ work: [work({ done: 5, total: 10 })] });
  await act(async () => background.refresh());
  expect(tray()).toContain("5 of 10 files");
  vi.mocked(client.listWork).mockResolvedValue({ work: [work({ state: "done", result: { deleted_files: 10, total_files: 10 } })] });
  await act(async () => { await vi.advanceTimersByTimeAsync(5100); });
  expect(tray()).toContain("Deleted 10 files from “alice”.");
  expect(ended).toHaveBeenCalledOnce();
});

it("puts a count aside, so that the page can be used, and opens it again with its numbers", async () => {
  let answer!: (plan: CategoryDeletePlanDto) => void;
  const count = vi.spyOn(client, "planCategoryDelete").mockReturnValue(new Promise(resolve => { answer = resolve; }));
  await begin();
  await press("Count in the background");
  expect(host.querySelector("dialog")).toBeNull();
  expect(tray()).toContain("Counting the files from “alice”…");
  await act(async () => answer(plan(12000)));
  expect(tray()).toContain("12,000 files to delete from “alice”.");
  await begin();
  expect(host.querySelectorAll("dialog")).toHaveLength(1);
  expect(host.querySelector("dialog")!.textContent).toContain("Files to delete12,000");
  expect(count).toHaveBeenCalledOnce();
  const execute = vi.spyOn(client, "executeCategoryDelete").mockResolvedValue({ work: work() });
  await press("Delete files"); await press("Confirm Delete files");
  expect(execute.mock.lastCall![0]).toMatchObject({ confirmed: true, label: "alice" });
  expect(host.querySelector("dialog")).toBeNull();
  expect(status).toHaveBeenLastCalledWith("Deleting files from “alice” in the background.");
});

it("ends a count that is cancelled", async () => {
  const count = vi.spyOn(client, "planCategoryPolicy").mockReturnValue(new Promise(() => {}));
  await begin("block");
  await press("Count in the background");
  expect(count.mock.calls[0][1]!.aborted).toBe(false);
  await press("Cancel");
  expect(count.mock.calls[0][1]!.aborted).toBe(true);
  expect(tray()).toBe("");
});

it("keeps the count of old posts until it is dismissed", async () => {
  let answer!: (plan: PrunePlanDto) => void;
  vi.spyOn(client, "planPrune").mockReturnValue(new Promise(resolve => { answer = resolve; }));
  await act(async () => oldPosts.start({ older_than_utc: 1, group_id: null }, 90));
  expect(tray()).toContain("Counting posts older than 90 days…");
  await act(async () => answer({ eligible_files: 12, eligible_articles: 340, affected_ranges: 1, skipped_protected_files: 0 }));
  expect(tray()).toContain("12 files and 340 posts are older than 90 days.");
  await press("Dismiss");
  expect(tray()).toBe("");
});

it("follows a long count to its result, and ends it on the server when nobody waits any more", async () => {
  vi.useFakeTimers();
  const replies: [number, unknown][] = [[202, { work: work({ kind: "count_delete" }) }], [200, { work: work({ kind: "count_delete" }) }], [200, { work: work({ state: "done", result: { ...plan(5) } }) }]];
  const asked: string[] = [];
  vi.stubGlobal("fetch", vi.fn(async (path: string, init: RequestInit) => {
    asked.push(`${init.method} ${path}`);
    const [code, body] = replies.shift() ?? [200, {}];
    return new Response(JSON.stringify(body), { status: code });
  }));
  vi.mocked(client.dismissWork).mockRestore();
  const counted = client.planCategoryDelete({ scope, content_type: null, predicates: [] });
  await vi.advanceTimersByTimeAsync(5000);
  expect(await counted).toEqual(plan(5));
  expect(asked).toEqual(["POST /api/v1/categories/delete/plan", "GET /api/v1/work/7", "GET /api/v1/work/7", "DELETE /api/v1/work/7"]);

  replies.push([202, { work: work({ kind: "count_delete" }) }]);
  asked.length = 0;
  const stop = new AbortController();
  const dropped = expect(client.planCategoryDelete({ scope, content_type: null, predicates: [] }, stop.signal)).rejects.toThrow();
  await vi.advanceTimersByTimeAsync(10);
  stop.abort();
  await vi.advanceTimersByTimeAsync(5000);
  await dropped;
  expect(asked.at(-1)).toBe("DELETE /api/v1/work/7");
});

it("says what each kind of work has done", () => {
  const said = (changes: Partial<WorkDto>) => workResult(work({ state: "done", label: "", ...changes }));
  expect(said({ kind: "delete_copies", state: "stopped", result: { changed: 2, total_copies: 9, failed_local_paths: ["a"] } })).toBe("Stopped. Deleted 2 of 9 downloaded copies. 1 downloaded copy could not be deleted.");
  expect(said({ kind: "queue_downloads", result: { jobs: 900, already_downloaded: 2, missing_files: 1, total_files: 903 } })).toBe("Queued 900 downloads. 2 files were already downloaded. 1 file is no longer in the catalog.");
  expect(said({ kind: "delete_blocked_copies", label: "bob", result: { deleted_copies: 1, kept_copies: 3 } })).toBe("Deleted the downloads of 1 blocked file from “bob”. Those of 3 were kept.");
  expect(said({ kind: "check_catalog", state: "stopped" })).toBe("Stopped.");
  expect(said({ kind: "prune", result: { deleted_files: 1, deleted_articles: 4 } })).toBe("Removed 1 file and 4 posts from the catalog.");
});
