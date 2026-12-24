import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "../App";
import type { ApiClient } from "../api";
import type { NzbDocument } from "../contracts";
import { NzbDropTarget } from "./NzbDropTarget";
import { NzbIntakePanel, useNzbIntake } from "./NzbIntake";
(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const previewNzb = vi.fn();
const importNzb = vi.fn();
const client = { previewNzb, importNzb } as unknown as ApiClient;
const onStatus = vi.fn();
const onImported = vi.fn();
const onBrowse = vi.fn();
let root: Root;
let host: HTMLDivElement;

function Harness() {
  const intake = useNzbIntake(client, { onStatus, onImported });
  return <><NzbIntakePanel intake={intake} onBrowse={onBrowse} /><NzbDropTarget onFiles={intake.addFiles} /></>;
}
function render(node: React.ReactNode) {
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
  act(() => root.render(node));
}
const nzb = (name: string, body = "<nzb/>") => new File([body], name, { lastModified: 1 });

/** jsdom has no DragEvent. Returns whether the page took the event over from the browser. */
async function drag(type: string, files: File[] = [], over: { types?: string[]; relatedTarget?: unknown } = {}) {
  const dataTransfer = { types: over.types ?? ["Files"], files, dropEffect: "none" };
  const event = Object.assign(new Event(type, { bubbles: true, cancelable: true }), { dataTransfer, relatedTarget: over.relatedTarget ?? null });
  await act(async () => { document.body.dispatchEvent(event); });
  return { taken: event.defaultPrevented, dropEffect: dataTransfer.dropEffect };
}
async function settle() { await act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); }); await act(async () => {}); }
async function drop(...files: File[]) { await drag("drop", files); await settle(); }
const overlay = () => host.querySelector(".nzb-drop");
const rows = () => [...host.querySelectorAll('[aria-label="NZB files"] > li')].map(row => row.textContent!);
function button(label: string) {
  return [...host.querySelectorAll("button")].find(b => (b.getAttribute("aria-label") ?? b.textContent) === label);
}
async function click(label: string) {
  expect(button(label), label).toBeTruthy();
  await act(async () => { button(label)!.click(); });
  await settle();
}

beforeEach(() => {
  previewNzb.mockImplementation(async (xml: NzbDocument) => {
    if (xml === "broken") throw new Error("Malformed NZB: missing <nzb> root element");
    return { file_count: 12, total_segments: 90, total_declared_bytes: 4_100_000_000, unknown_size_files: 0, existing_article_overlaps: 0, existing_files: 0, files: [] };
  });
  importNzb.mockResolvedValue({ imported_files: 12, imported_articles: 90 });
});
afterEach(() => { act(() => root.unmount()); host.remove(); vi.useRealTimers(); vi.resetAllMocks(); });

describe("finding imported files", () => {
  it("names a newsgroup that is not followed and opens it on the type of most files", async () => {
    const file = (content_type: string) => ({ subject: content_type, filename: null, content_type, groups: [], segment_count: 1, declared_bytes: 1 });
    previewNzb.mockResolvedValue({ file_count: 3, total_segments: 3, total_declared_bytes: 3, unknown_size_files: 0, existing_article_overlaps: 0,
      files: ["photos", "archives", "archives"].map(file) });
    importNzb.mockResolvedValueOnce({ imported_files: 3, imported_articles: 3, newsgroup: { group_id: "7", group_name: "alt.new", followed: false } })
      .mockResolvedValueOnce({ imported_files: 3, imported_articles: 3, newsgroup: { group_id: "8", group_name: "alt.old", followed: true } });
    render(<Harness />);
    await drop(nzb("a.nzb"), nzb("b.nzb"));
    await click("Import all 2 NZB files");
    expect(rows()[0]).toContain("Listed under alt.new, which you don’t follow.");
    expect(rows()[1]).not.toContain("Listed under");
    await click("Browse alt.new for a.nzb");
    expect(onBrowse).toHaveBeenCalledWith("7", "archives");
  });
});

describe("dropping NZB files", () => {
  it("shows the overlay while files are over the window and hides it on leave, drop and Escape", async () => {
    render(<Harness />);
    const start = async () => { await drag("dragenter"); expect(overlay()?.textContent).toBe("Drop NZB files to preview them"); };
    expect(overlay()).toBeNull();
    await start();
    await drag("dragleave", [], { relatedTarget: host });
    expect(overlay()).not.toBeNull();
    await drag("dragleave");
    expect(overlay()).toBeNull();
    await start();
    await act(async () => { window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" })); });
    expect(overlay()).toBeNull();
    await start();
    await drop(nzb("a.nzb"));
    expect(overlay()).toBeNull();
    vi.useFakeTimers();
    await start();
    act(() => { vi.advanceTimersByTime(2000); });
    expect(overlay()).toBeNull();
  });

  it("leaves drags of text and of pictures from the page alone", async () => {
    render(<Harness />);
    expect((await drag("dragover", [], { types: ["text/plain"] })).taken).toBe(false);
    await drag("dragstart");
    expect((await drag("dragover")).taken).toBe(false);
    expect(overlay()).toBeNull();
    await drag("dragend");
    expect(await drag("dragover")).toEqual({ taken: true, dropEffect: "copy" });
  });

  it("refuses files while a dialog covers the page", async () => {
    render(<><Harness /><dialog open /></>);
    expect(await drag("dragover")).toEqual({ taken: true, dropEffect: "none" });
    await drop(nzb("a.nzb"));
    expect(overlay()).toBeNull();
    expect(rows()).toEqual([]);
  });

  it("previews every dropped file and imports nothing by itself", async () => {
    render(<Harness />);
    await drop(nzb("a.nzb"), nzb("B.NZB"));
    expect(rows()).toHaveLength(2);
    expect(rows()[0]).toContain("a.nzb12 files, 4.1 GB");
    expect(previewNzb).toHaveBeenCalledTimes(2);
    expect(importNzb).not.toHaveBeenCalled();
    await click("Import all 2 NZB files");
    expect(importNzb).toHaveBeenCalledTimes(2);
    expect(onImported).toHaveBeenCalledTimes(1);
    expect(onStatus).toHaveBeenLastCalledWith("Imported 2 NZB files.");
    expect(rows()[1]).toContain("Imported 12 files, 90 articles.");
  });

  it("names and skips other file types and files that are already listed", async () => {
    render(<Harness />);
    await drop(nzb("a.nzb"), nzb("cat.jpg"), nzb("notes.txt"));
    expect(host.querySelector(".nzb-note")!.textContent).toBe("2 files are not NZB files: cat.jpg, notes.txt.");
    await drop(nzb("a.nzb"));
    expect(host.querySelector(".nzb-note")!.textContent).toBe("1 file already in the list.");
    expect(rows()).toHaveLength(1);
  });

  it("adds at most 20 files at once", async () => {
    render(<Harness />);
    await drop(...Array.from({ length: 23 }, (_, i) => nzb(`${i}.nzb`)));
    expect(rows()).toHaveLength(20);
    expect(host.querySelector(".nzb-note")!.textContent).toContain("Added the first 20 of 23 NZB files.");
  });

  it("does not let one bad file block the others", async () => {
    render(<Harness />);
    importNzb.mockRejectedValueOnce(new Error("target group differs"));
    await drop(nzb("a.nzb"), nzb("bad.nzb", "broken"), nzb("c.nzb"));
    expect(rows()[1]).toContain("This is not a valid NZB file: missing <nzb> root element");
    expect(button("Import bad.nzb")).toBeUndefined();
    await click("Import all 2 NZB files");
    expect(rows()[0]).toContain("target group differs");
    expect(rows()[2]).toContain("Imported 12 files");
    expect(onStatus).toHaveBeenLastCalledWith("Imported 1 NZB file. 1 NZB file could not be imported.");
    await click("Import NZB");
    expect(importNzb).toHaveBeenCalledTimes(3);
    expect(rows()[0]).toContain("Imported 12 files");
  });

  it("imports or removes a single file of the list", async () => {
    render(<Harness />);
    await drop(nzb("a.nzb", "<nzb>a</nzb>"), nzb("b.nzb", "<nzb>b</nzb>"));
    await click("Import b.nzb");
    expect(importNzb.mock.calls).toEqual([["<nzb>b</nzb>", undefined, "b.nzb"]]);
    await click("Remove a.nzb");
    expect(rows()).toHaveLength(1);
    expect(document.activeElement?.textContent).toBe("Import NZB files");
  });

  it("refuses a file over the size limit without sending it", async () => {
    render(<Harness />);
    const huge = nzb("huge.nzb");
    Object.defineProperty(huge, "size", { value: 300 * 1024 * 1024 });
    await drop(huge);
    expect(rows()[0]).toContain("Too large.");
    expect(previewNzb).not.toHaveBeenCalled();
  });

  it("previews pasted text like a file", async () => {
    render(<Harness />);
    const text = host.querySelector("textarea")!;
    act(() => {
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(text, "<nzb>p</nzb>");
      text.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await click("Add to the list");
    expect(previewNzb).toHaveBeenCalledWith("<nzb>p</nzb>", undefined);
    expect(rows()[0]).toContain("Pasted NZB12 files");
  });

  it("opens Downloads, NZB from any section and keeps the list when leaving it", async () => {
    render(<App client={client} autoLoad={false} />);
    await settle();
    await drag("dragenter");
    expect(overlay()).not.toBeNull();
    await drop(nzb("a.nzb"));
    expect(host.querySelector("main h1")!.textContent).toBe("Downloads");
    expect(host.querySelector('[role="tab"][aria-selected="true"]')!.textContent).toBe("NZB");
    expect(rows()[0]).toContain("a.nzb");
    const go = (label: string) => act(async () => host.querySelector<HTMLButtonElement>(`nav button[aria-label="${label}"]`)!.click());
    await go("Rules");
    await go("Downloads");
    expect(rows()[0]).toContain("12 files, 4.1 GB");
    expect(importNzb).not.toHaveBeenCalled();
  });
});
