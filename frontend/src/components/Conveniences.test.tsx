import { act, useRef, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi } from "vitest";
import type { DurableJobDto } from "../contracts";
import { foundText, summarizeCrawls } from "./crawlProgress";
import { Modal } from "./interaction";
import { JumpButtons } from "./JumpButtons";
import { clearRecentSearches, recentSearches, rememberSearch } from "./recentSearches";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

function mount(node: ReactNode) {
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  act(() => root.render(node));
  onTestFinished(() => { act(() => root.unmount()); host.remove(); });
  return host;
}

describe("a click beside a dialog", () => {
  beforeEach(() => {
    Object.defineProperty(HTMLDialogElement.prototype, "showModal", { configurable: true, value() { this.setAttribute("open", ""); } });
    Object.defineProperty(HTMLDialogElement.prototype, "show", { configurable: true, value() { this.setAttribute("open", ""); } });
    Object.defineProperty(HTMLDialogElement.prototype, "close", { configurable: true, value() { this.removeAttribute("open"); } });
    // The dialog covers 100 to 300 in both directions.
    vi.spyOn(HTMLDialogElement.prototype, "getBoundingClientRect").mockReturnValue(new DOMRect(100, 100, 200, 200));
  });
  afterEach(() => vi.restoreAllMocks());
  const send = (target: Element, type: string, at: number, detail = 1) =>
    act(() => { target.dispatchEvent(new MouseEvent(type, { clientX: at, clientY: at, bubbles: true, button: 0, detail })); });
  function open(props: { docked?: boolean; keepTyped?: boolean } = {}) {
    const onDismiss = vi.fn();
    const dialog = mount(<Modal onDismiss={onDismiss} {...props}><input aria-label="Name" /><input type="checkbox" /></Modal>).querySelector("dialog")!;
    const click = (from: number, to = from, detail = 1) => { send(dialog, "pointerdown", from); send(dialog, "click", to, detail); };
    const type = (field: HTMLInputElement, value: string) => act(() => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(field, value);
      field.dispatchEvent(new Event("input", { bubbles: true }));
    });
    return { onDismiss, dialog, click, type, name: dialog.querySelector("input")! };
  }

  it("closes it, but not a click on its edge, a drag out of it or the second click of a double click", () => {
    const { onDismiss, dialog, click, name } = open();
    click(110);
    click(150, 20);
    click(20, 150);
    click(20, 20, 2);
    send(name, "pointerdown", 20); send(name, "click", 20);
    expect(onDismiss).not.toHaveBeenCalled();
    click(20);
    expect(onDismiss).toHaveBeenCalledOnce();
    expect(dialog.isConnected).toBe(true);
  });

  it("keeps a dialog with typed text and puts the focus on that text", () => {
    const { onDismiss, dialog, click, type, name } = open();
    act(() => dialog.querySelector<HTMLInputElement>('[type="checkbox"]')!.click());
    type(name, "Summer");
    click(20);
    expect(onDismiss).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(name);
    type(name, "");
    click(20);
    expect(onDismiss).toHaveBeenCalledOnce();
  });

  it("closes a dialog whose text is worth nothing, and leaves a docked one alone", () => {
    const palette = open({ keepTyped: false });
    palette.type(palette.name, "retro");
    palette.click(20);
    expect(palette.onDismiss).toHaveBeenCalledOnce();
    const docked = open({ docked: true });
    docked.click(20);
    expect(docked.onDismiss).not.toHaveBeenCalled();
  });
});

describe("the crawl indicator", () => {
  const crawl = (state: string, progress_done: number, progress_total: number | null, group_name = "alt.binaries.example") =>
    ({ kind: "header_crawl", state, progress_done, progress_total, payload_json: JSON.stringify({ group_name }) }) as DurableJobDto;

  it("adds up the running crawls and counts the queued ones", () => {
    const summary = summarizeCrawls([crawl("running", 999, 1000), crawl("running", 0, 1000, "alt.binaries.test"),
      crawl("queued", 0, null), crawl("succeeded", 50, 50), { ...crawl("running", 7, 9), kind: "file_download" }]);
    expect(summary).toMatchObject({ running: 2, groups: 2, queued: 1, done: 999, total: 2000, percent: 49 });
    expect(summary.lines).toEqual(["alt.binaries.example: 99%, 999 of 1,000 headers", "alt.binaries.test: 0%, 0 of 1,000 headers"]);
  });

  it("gives no share while one crawl does not know its size, and never says 100 too early", () => {
    expect(summarizeCrawls([crawl("running", 20, null), crawl("running", 5, 10)])).toMatchObject({ done: 25, total: null, percent: null });
    expect(summarizeCrawls([crawl("running", 99_999, 100_000)]).percent).toBe(99);
    expect(summarizeCrawls([{ ...crawl("running", 0, null), payload_json: "?" }]).lines).toEqual(["Crawl: starting"]);
    expect(summarizeCrawls(null)).toMatchObject({ running: 0, queued: 0, percent: null });
  });

  it("says when no running crawl has any news, by the server's clock", () => {
    const at = (updated_at_utc: number) => ({ ...crawl("running", 10, 100), updated_at_utc });
    expect(summarizeCrawls([at(1000), at(700)], 1010).quietMinutes).toBe(0);
    const still = summarizeCrawls([at(1000), at(700)], 1190);
    expect(still.quietMinutes).toBe(3);
    expect(still.lines[1]).toContain("no news for 8 min");
    expect(summarizeCrawls([at(700)]).quietMinutes).toBe(0);
    const waiting = { ...crawl("queued", 0, null), failure_class: "transient_remote" } as DurableJobDto;
    expect(summarizeCrawls([waiting, crawl("queued", 0, null)], 1190)).toMatchObject({ quietMinutes: 0, waitingForProvider: 1 });
  });

  it("counts the new files that the running crawls found, and says nothing before the first headers", () => {
    const finds = (state: string, outcome: object, name = "alt.binaries.example") =>
      ({ ...crawl(state, 10, 100), payload_json: JSON.stringify({ group_name: name, outcome }) });
    const rail = finds("running", { headers: 900, posts: 700, photos: 1640, videos: 1, archives: 0, nzb: 0, unidentified: 2 });
    const summary = summarizeCrawls([rail, finds("running", { headers: 5, photos: 60, archives: 3 }, "alt.binaries.test"),
      finds("succeeded", { headers: 9, photos: 5000 })]);
    expect(summary.finds).toEqual([{ kind: "photos", count: 1700, name: "new photos" }, { kind: "videos", count: 1, name: "new video" },
      { kind: "archives", count: 3, name: "new archives" }, { kind: "unidentified", count: 2, name: "new unidentified files" }]);
    expect(summary.nothingFound).toBe("");
    expect(summarizeCrawls([finds("running", { headers: 80, photos: 0 })])).toMatchObject({ finds: [], nothingFound: "No new files yet" });
    expect(summarizeCrawls([crawl("running", 0, null)])).toMatchObject({ finds: [], nothingFound: "" });
    expect(summary.lines[0]).toBe("alt.binaries.example: 10%, 10 of 100 headers, 1,640 new photos, 1 new video, 2 new unidentified files");
    expect(summarizeCrawls([rail, rail])).toMatchObject({ running: 2, groups: 1 });
    expect(foundText([finds("running", { headers: 0, photos: 0 })])).toBe("");
    expect(foundText([finds("running", { headers: 80, photos: 0 })])).toBe("No new files yet");
    expect(foundText([finds("succeeded", { headers: 80 })], true)).toBe("No new files");
    expect(foundText([crawl("running", 5, 10), { ...rail, payload_json: "?" }, { ...rail, kind: "file_download" }])).toBe("");
  });
});

describe("arrows to the ends of a long page", () => {
  function Page() {
    const scroller = useRef<HTMLDivElement>(null);
    return <><div ref={scroller} tabIndex={-1} data-page="" /><JumpButtons scroller={scroller} watch="page" /></>;
  }
  function show(height: number) {
    vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(500);
    vi.spyOn(HTMLElement.prototype, "scrollHeight", "get").mockReturnValue(height);
    const host = mount(<Page />);
    const page = host.querySelector<HTMLElement>("[data-page]")!;
    const labels = () => [...host.querySelectorAll("button")].map(button => button.getAttribute("aria-label"));
    const scroll = (top: number) => act(() => { page.scrollTop = top; page.dispatchEvent(new Event("scroll")); });
    return { host, page, labels, scroll };
  }
  afterEach(() => vi.restoreAllMocks());

  it("shows the ones that lead somewhere, and none on a short page", () => {
    expect(show(800).labels()).toEqual([]);
    vi.restoreAllMocks();
    const { host, page, labels, scroll } = show(9000);
    expect(labels()).toEqual(["Go to the bottom"]);
    scroll(4000);
    expect(labels()).toEqual(["Go to the top", "Go to the bottom"]);
    act(() => host.querySelector<HTMLElement>('[aria-label="Go to the bottom"]')!.click());
    expect(page.scrollTop).toBe(8500);
    expect(document.activeElement).toBe(page);
    scroll(8500);
    expect(labels()).toEqual(["Go to the top"]);
  });

  it("stand above a wide bar of selected files, and beside a small one", () => {
    const { host, page, scroll } = show(9000);
    vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(600);
    vi.spyOn(page, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 100, 600, 500));
    const bar = document.createElement("section");
    bar.className = "bulk-bar";
    page.append(bar);
    const lift = () => host.querySelector<HTMLElement>(".jump-buttons")!.style.getPropertyValue("--jump-lift");
    const box = vi.spyOn(bar, "getBoundingClientRect").mockReturnValue(new DOMRect(20, 500, 560, 88));
    scroll(4000);
    expect(lift()).toBe("108px");
    box.mockReturnValue(new DOMRect(150, 500, 300, 88));
    scroll(4100);
    expect(lift()).toBe("");
  });
});

describe("recent searches", () => {
  afterEach(() => localStorage.clear());

  it("keeps the last eight, newest first, each once", () => {
    for (let i = 1; i <= 9; i++) rememberSearch("term " + i);
    rememberSearch("  TERM 5 "); rememberSearch(" ");
    expect(recentSearches()).toEqual(["TERM 5", "term 9", "term 8", "term 7", "term 6", "term 4", "term 3", "term 2"]);
    clearRecentSearches();
    expect(recentSearches()).toEqual([]);
    localStorage.setItem("bindiggity.recentSearches", "{broken");
    expect(recentSearches()).toEqual([]);
  });
});
