import { act, useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, onTestFinished, vi } from "vitest";
import { ApiClient } from "../api";
import { buildDefaultQueryAst, type ContentType, type Presentation, type QueryResponse } from "../contracts";
import { BrowseView } from "./BrowseView";

beforeEach(() => { vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true); localStorage.clear(); });
afterEach(() => vi.unstubAllGlobals());

const nothing = () => {};
const client = new ApiClient();
Object.defineProperty(client, "streamThumbnails", { value: undefined });
const result = (type: ContentType, extension: string): QueryResponse => ({ meta: { semantic_version: 1, catalog_revision: 1, policy_generation: 1 },
  total_distinct: 1, next_cursor: null, hierarchy: [], items: [{ file_id: "7", content_type: type, display_filename: "one." + extension, extension,
    normalized_sender: null, normalized_subject: null, post_date_utc: null, known_bytes: 5, completeness: "structurally_complete", availability: "available" }] });

function List({ type, extension }: { type: ContentType; extension: string }) {
  const [view, setView] = useState<Presentation>("details");
  return <BrowseView client={client} query={{ ast: buildDefaultQueryAst(type), phrase: "", branch: null }} presentation={view} onPresentationChange={setView} groups={[]}
    page={{ result: result(type, extension), error: null, loading: false, previous: null, next: null, retry: nothing }}
    providerCount={1} showFileTypeIcons inspectorOpen={false} onQueryChange={nothing} onToggleInspector={nothing} onSaveSearch={nothing}
    onActiveItem={nothing} onInspect={nothing} onInspectSet={nothing} onPreview={nothing} onRefresh={nothing} onStatus={nothing}
    onFollowGroup={nothing} onProviders={nothing} onImportNzb={nothing} onExportNzb={nothing} />;
}
function show(type: ContentType, extension: string) {
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  act(() => root.render(<List type={type} extension={extension} />));
  const close = () => { act(() => root.unmount()); host.remove(); };
  onTestFinished(close);
  const press = (name: string) => act(() => [...host.querySelectorAll("button")].find(b => (b.getAttribute("aria-label") ?? b.textContent) === name)!.click());
  const choice = () => host.querySelector('[aria-label="Thumbnails in the list"] [aria-pressed="true"]')?.textContent;
  const table = () => host.querySelector("table");
  return { host, press, choice, table, close };
}

it("shows pictures in the rows of the list in the size that was chosen, and remembers it", () => {
  const first = show("photos", "jpg");
  expect(first.choice()).toBe("None");
  expect(first.host.querySelector(".row-picture")).toBeNull();
  for (const [size, edge] of [["Small", 256], ["Medium", 256], ["Large", 256]] as const) {
    first.press(size);
    expect(first.table()!.dataset.thumbnails).toBe(size.toLowerCase());
    expect(first.host.querySelector(".row-picture img")!.getAttribute("src")).toBe(client.thumbnailUrl("7", edge, false));
  }
  first.press("Grid view");
  expect(first.choice()).toBeUndefined();
  first.close();
  const again = show("photos", "jpg");
  expect(again.choice()).toBe("Large");
  again.press("None");
  expect(again.host.querySelector(".row-picture")).toBeNull();
});

it("keeps rows without a picture low", () => {
  localStorage.setItem("bindiggity.browseView", JSON.stringify({ rows: "large" }));
  expect(show("videos", "mkv").table()!.dataset.thumbnails).toBe("large");
  const archives = show("archives", "rar");
  expect(archives.table()!.dataset.thumbnails).toBeUndefined();
  expect(archives.choice()).toBeUndefined();
});
