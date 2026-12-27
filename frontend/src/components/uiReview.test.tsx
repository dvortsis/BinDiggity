import { act, createRef } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { ApiClient } from "../api";
import type { DurableJobDto, FileRowDto } from "../contracts";
import { ContextMenuHost, openMenu } from "./contextMenu";
import { useDownloadNews } from "./downloadNews";
import { FileMetadata, FileTypeIcon } from "./FileDetails";
import { jobFailureText, JobState, jobTitle } from "./JobList";
import { KeepPlace } from "./KeepPlace";

vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
HTMLElement.prototype.showPopover ??= function (this: HTMLElement) { this.removeAttribute("popover"); };

let root: Root, host: HTMLElement;
beforeEach(() => { host = document.body.appendChild(document.createElement("div")); root = createRoot(host); });
afterEach(() => { act(() => root.unmount()); host.remove(); vi.restoreAllMocks(); });
const render = (node: React.ReactNode) => act(() => root.render(node));

const job = (id: number, state: DurableJobDto["state"], over: Partial<DurableJobDto> = {}): DurableJobDto => ({ job_id: String(id), kind: "file_download", state,
  payload_json: JSON.stringify({ file_id: id, dest_rel_path: `trip/walk-${id}.jpg` }), attempts: 0, max_attempts: 3, failure_class: null, last_error: null,
  progress_done: 0, progress_total: 10, priority: 0, queue_rank: id, created_at_utc: 1, updated_at_utc: 1, ...over } as DurableJobDto);

it("says that downloads are done when none is left, and never at the start", () => {
  const say = vi.fn();
  function News({ jobs }: { jobs: DurableJobDto[] | null }) { useDownloadNews(jobs, say); return null; }
  render(<News jobs={null} />);
  render(<News jobs={[job(1, "succeeded")]} />);
  render(<News jobs={[job(1, "succeeded"), job(2, "running"), job(3, "queued"), job(4, "queued")]} />);
  render(<News jobs={[job(1, "succeeded"), job(2, "succeeded"), job(3, "running"), job(4, "running")]} />);
  expect(say).not.toHaveBeenCalled();
  render(<News jobs={[job(1, "succeeded"), job(2, "succeeded"), job(3, "succeeded"), job(4, "failed")]} />);
  expect(say.mock.calls).toEqual([["Downloaded 2 files. 1 download failed."]]);
  render(<News jobs={[job(5, "running")]} />);
  render(<News jobs={[job(5, "succeeded")]} />);
  render(<News jobs={[job(5, "succeeded")]} />);
  expect(say.mock.calls.slice(1)).toEqual([["Downloaded walk-5.jpg."]]);
});

it("closes a right-click menu when something else gets the focus, and keeps one that takes its place", () => {
  render(<><div onContextMenu={e => openMenu(e, [{ label: "First" }], "First")}>a</div><p onContextMenu={e => openMenu(e, [{ label: "Second" }], "Second")}>b</p><input /><ContextMenuHost /></>);
  const press = (target: Element) => act(() => { target.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true })); });
  const labels = () => [...document.querySelectorAll<HTMLElement>("[data-context-menu] [role='menuitem']")].map(entry => entry.dataset.label);
  press(host.querySelector("div")!);
  press(host.querySelector("p")!);
  expect(labels()).toEqual(["Second"]);
  act(() => host.querySelector("input")!.focus());
  expect(labels()).toEqual([]);
  press(host.querySelector("p")!);
  act(() => { window.dispatchEvent(new PopStateEvent("popstate")); });
  expect(labels()).toEqual([]);
});

it("names a download whose file name is unknown, and explains a record that cannot be read", () => {
  const broken = job(9, "failed", { payload_json: "{\"file_id\":\"88\"}", failure_class: "user_or_config_action", last_error: "Invalid download payload: unknown field `filename`" });
  expect(jobTitle(broken)).toBe("Download of file 88");
  expect(jobTitle(job(9, "failed", { payload_json: "{}" }))).toBe("Download #9");
  expect(jobFailureText(broken)).toBe("The record of this download can't be read. Add the file to the queue again.");
});

it("gives a badge only to a state that is not the usual one", () => {
  render(<><JobState state="succeeded" /><JobState state="failed" /></>);
  expect([...host.querySelectorAll(".state-pill")].map(pill => pill.textContent)).toEqual(["Failed"]);
  expect(host.textContent).toBe("CompletedFailed");
});

const file: FileRowDto = { file_id: "12", content_type: "archives", display_filename: "notes.nfo", extension: ".nfo", normalized_sender: "anna", normalized_subject: "notes",
  post_date_utc: 1_700_000_000, known_bytes: 10, completeness: "structurally_complete", availability: "available" };

it("shows what is out of the ordinary about a file, and keeps the rest under the technical details", async () => {
  const client = { getFile: async () => ({ ...file, original_subject: "Notes" }) } as unknown as ApiClient;
  const facts = (container: Element) => [...container.querySelectorAll("dt")].map(name => name.textContent);
  await act(async () => root.render(<FileMetadata client={client} file={file} />));
  expect(facts(host).slice(0, 4)).toEqual(["Sender", "Size", "Posted", "Type"]);
  expect(facts(host.querySelector("details")!)).toEqual(["Subject", "File ID"]);
  expect(facts(host)).not.toContain("Availability");
  await act(async () => root.render(<FileMetadata client={client} file={{ ...file, availability: "unavailable" }} />));
  expect(facts(host)).toContain("Availability");
  render(<FileTypeIcon file={file} showIcons />);
  expect(host.querySelector("img")).toBeNull();
  expect(host.querySelector("svg.file-type-icon")).toBeTruthy();
});

it("keeps the result in use at its height when the pane beside the list opens or closes", () => {
  const scroller = createRef<HTMLElement>();
  // With the pane open there are fewer columns, so that each result stands twice as far down.
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
    const list = scroller.current!;
    return this === list ? new DOMRect(0, 0, 900, 1000) : new DOMRect(0, Number(this.dataset.at) * (list.dataset.open ? 2 : 1) - list.scrollTop, 100, 90);
  });
  const page = (open: boolean) => <><main ref={scroller} data-open={open || undefined}>{[0, 100, 200, 300, 400].map(at =>
    <i key={at} data-row-key={at} data-at={at} tabIndex={at === 300 ? 0 : -1} />)}</main><KeepPlace scroller={scroller} open={open} /></>;
  render(page(false));
  scroller.current!.scrollTop = 50;
  const place = () => host.querySelector<HTMLElement>("[tabindex='0']")!.getBoundingClientRect().top;
  expect(place()).toBe(250);
  render(page(true));
  expect(place()).toBe(250);
  render(page(false));
  expect(place()).toBe(250);
});
