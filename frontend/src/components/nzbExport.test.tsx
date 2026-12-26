import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ApiClient } from "../api";
import { buildDefaultQueryAst, type FileRowDto, type NzbExportDto, type NzbExportReportDto } from "../contracts";
import { BrowseView } from "./BrowseView";
import { NzbExportTray, useNzbExport, type StartExport } from "./nzbExport";

const report = (changes: Partial<NzbExportReportDto> = {}): NzbExportReportDto => ({
  file_count: 2, total_segments: 4, missing_parts: 0, incomplete_files: [], empty_files: [], unnamed_files: 0, without_groups: 0,
  unconfirmed_availability: 0, unavailable_files: 0, includes_password: false, ...changes,
});
const done: NzbExportDto = { xml: "<nzb/>", file_count: 2, report: report() };

let host: HTMLElement, root: Root, start: StartExport, saved: string[];
const status = vi.fn();
const exportNzb = vi.fn<ApiClient["exportNzb"]>();
const client = new ApiClient();

function Page() {
  const { start: begin, ...tray } = useNzbExport(client, status);
  start = begin;
  return <NzbExportTray {...tray} />;
}
const press = (name: string) => act(async () => { [...host.querySelectorAll("button")].find(b => b.textContent === name)!.click(); });

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  exportNzb.mockReset(); status.mockReset(); saved = [];
  client.exportNzb = exportNzb;
  vi.spyOn(client, "getFileStatuses").mockResolvedValue({ files: [] });
  vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(function (this: HTMLAnchorElement) { saved.push(this.download); });
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
  act(() => root.render(<Page />));
});
afterEach(() => { act(() => root.unmount()); host.remove(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });

it("shows a running export, and saves the file when it is ready", async () => {
  let answer!: (result: NzbExportDto) => void;
  exportNzb.mockReturnValue(new Promise(resolve => { answer = resolve; }));
  await act(async () => start(["1", "2"]));
  expect(host.textContent).toContain("Making an NZB of 2 files");
  expect(saved).toEqual([]);
  await act(async () => answer(done));
  expect(saved).toEqual(["bindiggity-export.nzb"]);
  expect(status).toHaveBeenCalledWith("Exported 2 files to NZB.");
  await press("Dismiss");
  expect(host.textContent).toBe("");
});

it("stops the request on Cancel, and ignores what still comes", async () => {
  let answer!: (result: NzbExportDto) => void;
  exportNzb.mockReturnValue(new Promise(resolve => { answer = resolve; }));
  await act(async () => start(["1", "2"]));
  await press("Cancel");
  expect(exportNzb.mock.calls[0][2]!.aborted).toBe(true);
  await act(async () => answer(done));
  expect(saved).toEqual([]);
  expect(host.textContent).toBe("");
});

it("asks before it exports with missing parts", async () => {
  exportNzb.mockResolvedValueOnce({ xml: null, file_count: 2, report: report({ missing_parts: 3, incomplete_files: ["2"] }) }).mockResolvedValueOnce(done);
  await act(async () => start(async () => ["1", "2"], "A set"));
  expect(host.textContent).toContain("1 file is incomplete: 3 parts missing.");
  expect(saved).toEqual([]);
  await press("Export anyway");
  expect(exportNzb.mock.calls.map(call => call.slice(0, 2))).toEqual([[["1", "2"], false], [["1", "2"], true]]);
  expect(saved).toEqual(["A set.nzb"]);
});

it("says why an export failed", async () => {
  exportNzb.mockRejectedValue(new Error("retrieval denied by policy"));
  await act(async () => start(["1"]));
  expect(host.querySelector('[role="alert"]')?.textContent).toContain("retrieval denied by policy");
});

it("leaves the bar of the selected files usable while an export runs", async () => {
  exportNzb.mockReturnValue(new Promise(() => {}));
  const query = { ast: buildDefaultQueryAst("photos"), phrase: "", branch: null };
  const file = { file_id: "1", display_filename: "1.jpg", content_type: "photos", extension: "jpg", normalized_sender: "Ann", normalized_subject: "1.jpg",
    post_date_utc: 100, known_bytes: 1200, completeness: "structurally_complete", availability: "available" } as FileRowDto;
  const page = { result: { meta: { semantic_version: 1, catalog_revision: 1, policy_generation: 1 }, items: [file], next_cursor: null, total_distinct: 1, hierarchy: [] },
    loading: false, error: "", retry: vi.fn() } as unknown as React.ComponentProps<typeof BrowseView>["page"];
  const nothing = vi.fn();
  function Discover() {
    const { start: begin, ...tray } = useNzbExport(client, status);
    return <><BrowseView client={client} query={query} page={page} onQueryChange={nothing} presentation="details" onPresentationChange={nothing} groups={[]} providerCount={1}
      showFileTypeIcons inspectorOpen={false} onToggleInspector={nothing} onSaveSearch={nothing} onActiveItem={nothing} onInspect={nothing} onInspectSet={nothing} onPreview={nothing}
      onRefresh={nothing} onStatus={status} onFollowGroup={nothing} onProviders={nothing} onImportNzb={nothing} onExportNzb={begin} /><NzbExportTray {...tray} /></>;
  }
  await act(async () => root.render(<Discover />));
  await act(async () => host.querySelector<HTMLElement>('[aria-label="Select file 1.jpg"]')!.click());
  await press("Export NZB");
  expect(host.textContent).toContain("Making an NZB of 1 file");
  const bar = [...host.querySelectorAll<HTMLButtonElement>(".bulk-bar button")];
  expect(bar.length).toBeGreaterThan(3);
  expect(bar.filter(button => button.disabled)).toEqual([]);
});
