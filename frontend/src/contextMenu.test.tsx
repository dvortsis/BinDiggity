import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { App } from "./App";
import { ApiClient } from "./api";
import type { FileRowDto, MemberExpr, QueryAst } from "./contracts";
import { ContextMenuHost, openMenu, tidy } from "./components/contextMenu";
import { copyText } from "./components/editMenu";
import { factsOf, groupCopies, headingFacts, subjectFact, withFilter } from "./components/itemMenus";
import { readClickActions, DEFAULT_CLICKS } from "./components/clickActions";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
// jsdom hides a pop-up that is not open, and cannot open one.
HTMLElement.prototype.showPopover ??= function (this: HTMLElement) { this.removeAttribute("popover"); };
const meta = { semantic_version: 1, catalog_revision: 1, policy_generation: 1 };
const file = (id: string, extra: Partial<FileRowDto> = {}): FileRowDto => ({ file_id: id, content_type: "photos", display_filename: `walk-${id}.jpg`, extension: "JPG",
  normalized_sender: "anna <anna@example.invalid>", normalized_subject: `harbour walk [${id}/3] - "walk-${id}.jpg"`, subject_pattern: "harbour walk", subject_title: "harbour walk",
  post_date_utc: 1_700_000_000, known_bytes: 10, completeness: "structurally_complete", availability: "available", ...extra });

let root: Root | null = null, host: HTMLElement;
async function render(node: React.ReactNode) {
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  await act(async () => root!.render(node));
}
afterEach(() => {
  act(() => root?.unmount());
  root = null; host.remove();
  localStorage.clear();
  vi.unstubAllGlobals(); vi.restoreAllMocks();
});

function rightClick(target: Element) {
  const event = new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 40, clientY: 40, button: 2 });
  act(() => { target.dispatchEvent(event); });
  return event;
}
const items = () => [...document.querySelectorAll<HTMLElement>("[data-context-menu] [role^='menuitem']")];
const labels = () => items().map(item => item.dataset.label);
const item = (label: string) => items().filter(entry => entry.dataset.label === label).at(-1)!;
const press = (key: string) => act(() => { document.activeElement!.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true })); });
const choose = (...path: string[]) => path.reduce((before, label) => before.then(() => act(async () => item(label).click())), Promise.resolve());

describe("menus", () => {
  it("replaces the browser's menu everywhere, also where nothing has a menu of its own", async () => {
    await render(<><p>Plain</p><ContextMenuHost /></>);
    expect(rightClick(host.querySelector("p")!).defaultPrevented).toBe(true);
    expect(rightClick(document.body).defaultPrevented).toBe(true);
    expect(items()).toEqual([]);
  });

  it("opens the innermost menu, and closes with Escape, a click elsewhere and a choice", async () => {
    const inner = vi.fn();
    await render(<><div onContextMenu={e => openMenu(e, [{ label: "Outer" }], "Outer")}><button onContextMenu={e => openMenu(e, [{ label: "Inner", run: inner }], "Inner")}>x</button><i /></div><ContextMenuHost /></>);
    const button = host.querySelector("button")!;
    button.focus();
    rightClick(button);
    expect(labels()).toEqual(["Inner"]);
    press("Escape");
    expect(items()).toEqual([]);
    expect(document.activeElement).toBe(button);
    rightClick(host.querySelector("i")!);
    expect(labels()).toEqual(["Outer"]);
    act(() => { document.body.dispatchEvent(new Event("pointerdown", { bubbles: true })); });
    // Still there while the press is handled, so that a dialog below does not close as well.
    expect(labels()).toEqual(["Outer"]);
    await act(async () => { await new Promise(done => setTimeout(done, 1)); });
    expect(items()).toEqual([]);
    rightClick(button);
    await choose("Inner");
    expect(inner).toHaveBeenCalledOnce();
    expect(items()).toEqual([]);
  });

  it("is used with the keyboard, submenus included", async () => {
    const run = vi.fn();
    await render(<><button onContextMenu={e => openMenu(e, [{ label: "Alpha" }, "separator", { label: "Beta", entries: [{ label: "One" }, { label: "Two", run }] }, { label: "Gone", entries: [] }], "Test")}>x</button><ContextMenuHost /></>);
    rightClick(host.querySelector("button")!);
    expect(labels()).toEqual(["Alpha", "Beta"]);
    press("ArrowDown"); expect(document.activeElement).toBe(item("Alpha"));
    press("b"); expect(document.activeElement).toBe(item("Beta"));
    press("ArrowRight"); press("ArrowDown"); expect(document.activeElement).toBe(item("One"));
    press("ArrowLeft"); expect(document.activeElement).toBe(item("Beta")); expect(labels()).toEqual(["Alpha", "Beta"]);
    press("ArrowRight"); press("End");
    await act(async () => { press("Enter"); });
    expect(run).toHaveBeenCalledOnce();
  });

  it("asks before an entry that needs it, and reports a failure", async () => {
    const run = vi.fn().mockRejectedValueOnce(new Error("Offline")).mockResolvedValue(undefined);
    HTMLDialogElement.prototype.showModal ??= function (this: HTMLDialogElement) { this.open = true; };
    HTMLDialogElement.prototype.close ??= function (this: HTMLDialogElement) { this.open = false; };
    await render(<><button onContextMenu={e => openMenu(e, [{ label: "Block", confirm: { title: "Block it?", text: "Really.", action: "Yes", run } }], "Test")}>x</button><ContextMenuHost /></>);
    rightClick(host.querySelector("button")!);
    await choose("Block");
    expect(run).not.toHaveBeenCalled();
    const yes = () => [...document.querySelectorAll<HTMLButtonElement>("dialog button")].find(b => b.textContent === "Yes")!;
    await act(async () => yes().click());
    expect(document.querySelector("dialog [role=alert]")?.textContent).toContain("Offline");
    await act(async () => yes().click());
    expect(document.querySelector("dialog")).toBeNull();
  });

  it("offers cut, copy and paste in a text field, but never copies a password", async () => {
    vi.stubGlobal("navigator", { ...navigator, clipboard: { readText: async () => "pasted", writeText: vi.fn() } });
    const command = vi.fn((_name: string, _ui?: boolean, _value?: string) => true);
    document.execCommand = command as typeof document.execCommand;
    await render(<><div onContextMenu={e => openMenu(e, [{ label: "Row" }], "Row")}><input defaultValue="hello" /><input type="password" defaultValue="secret" /></div><ContextMenuHost /></>);
    const [text, password] = host.querySelectorAll("input");
    text.focus(); text.setSelectionRange(0, 5);
    rightClick(text);
    expect(labels()).toEqual(["Undo", "Cut", "Copy", "Paste", "Delete", "Select all"]);
    await choose("Paste");
    expect(command).toHaveBeenCalledWith("insertText", false, "pasted");
    password.focus(); password.setSelectionRange(0, 6);
    rightClick(password);
    expect(item("Copy").getAttribute("aria-disabled")).toBe("true");
    expect(item("Cut").getAttribute("aria-disabled")).toBe("true");
  });

  it("copies through a field where the page has no clipboard", async () => {
    vi.stubGlobal("navigator", {});
    let copied = "";
    document.execCommand = (() => { copied = (document.activeElement as HTMLTextAreaElement).value; return true; }) as typeof document.execCommand;
    await render(<button>x</button>);
    await copyText("name.jpg");
    expect(copied).toBe("name.jpg");
    expect(document.querySelector("textarea")).toBeNull();
  });

  it("gives a row the entries of its own buttons", async () => {
    const remove = vi.fn(), priority = vi.fn();
    await render(<><ul><li><strong>Report <span className="item-count">12 files</span></strong><button title="Pause" aria-label="Pause job 1"><svg /></button><button data-danger onClick={remove}>Remove…</button>
      <button disabled>Later</button><select aria-label="Priority" onChange={e => priority(e.target.value)}><option value="0">Normal</option><option value="1">High</option></select>
      <ul><li><button>Nested</button></li></ul></li></ul><ContextMenuHost /></>);
    rightClick(host.querySelector("strong")!);
    expect(labels()).toEqual(["Pause", "Remove…", "Later", "Priority", "Copy name"]);
    expect(item("Later").getAttribute("aria-disabled")).toBe("true");
    await choose("Remove…");
    expect(remove).toHaveBeenCalledOnce();
    rightClick(host.querySelector("strong")!);
    await choose("Priority", "High");
    expect(priority).toHaveBeenCalledWith("1");
    const copied = vi.fn(async () => {});
    vi.stubGlobal("navigator", { clipboard: { writeText: copied } });
    rightClick(host.querySelector("strong")!);
    await choose("Copy name");
    expect(copied).toHaveBeenCalledWith("Report");
  });

  it("drops separators and submenus that are left over", () => {
    expect(tidy(["separator", null, { label: "a" }, "separator", false, "separator", { label: "b", entries: ["separator"] }, "separator"])).toEqual([{ label: "a" }]);
  });
});

describe("what a file has in common with others", () => {
  it("offers a subject only where its words stand in the subject", () => {
    expect(subjectFact(file("1"))?.expr).toEqual({ node: "leaf", value: { op: "contains", field: "subject", value: "harbour walk" } });
    expect(subjectFact(file("1", { subject_title: "trip - rome", normalized_subject: "trip 3 of 5 - rome - a.jpg" }))).toBeNull();
    expect(subjectFact(file("1", { subject_title: "abc", normalized_subject: "abc a.jpg" }))).toBeNull();
    expect(factsOf(file("1", { extension: ".JPG" })).find(fact => fact.kind === "extension")?.expr).toEqual({ node: "leaf", value: { op: "eq", field: "extension", value: "jpg" } });
  });
  it("takes the subject of a group from its heading, and offers no filter for a file pattern", () => {
    const heading = (key: "subject_pattern" | "file_pattern", value: string) => ({ path: ["=" + value], at: 0, file_count: 3, key, value, set_id: null, label: value,
      single: false, total_known_bytes: 0, estimated_bytes: 0, unknown_size_count: 0, latest_post_date_utc: null, predicate: null, closed: false, continued: false });
    const one = file("1", { subject_title: "harbour walk 2019", normalized_subject: "harbour walk 2019 - walk-1.jpg" });
    expect(headingFacts(heading("subject_pattern", "harbour walk"), one)[0]?.expr).toEqual({ node: "leaf", value: { op: "contains", field: "subject", value: "harbour walk" } });
    expect(subjectFact(one)?.expr).toEqual({ node: "leaf", value: { op: "contains", field: "subject", value: "harbour walk 2019" } });
    expect(headingFacts(heading("subject_pattern", "walk"), file("1", { normalized_subject: null }))).toEqual([null]);
    expect(headingFacts(heading("file_pattern", "walk"), one)).toEqual([null]);
  });
  it("uses sender names for display and canonical identities for copying and filtering", async () => {
    const combinedPredicate: MemberExpr = { node: "or", value: [
      { node: "leaf", value: { op: "eq", field: "sender", value: "alice@example.com" } },
      { node: "leaf", value: { op: "eq", field: "sender", value: "bob@example.com" } },
    ] };
    const combinedHeading = { path: ["=alice@example.com"], at: 0, file_count: 6, key: "sender" as const,
      value: "alice@example.com", set_id: null, label: "Merged Poster", single: false,
      total_known_bytes: 0, estimated_bytes: 0, unknown_size_count: 0, latest_post_date_utc: null,
      predicate: combinedPredicate, closed: false, continued: false };
    const copied = vi.fn();
    vi.stubGlobal("navigator", { clipboard: { writeText: copied } });
    const headings = [{ ...combinedHeading, label: "Alice", predicate: combinedPredicate.value[0] }, combinedHeading];
    await render(<>{headings.map(heading => <button key={heading.label} onContextMenu={event =>
      openMenu(event, groupCopies(heading.key, heading.value, heading.label), heading.label)}>{heading.label}</button>)}<ContextMenuHost /></>);
    for (const [index, heading] of headings.entries()) {
      expect(headingFacts(heading)).toEqual([{
        kind: "sender", label: `Sender “${heading.label}”`, phrase: `from “${heading.label}”`,
        copy: heading.value, expr: heading.predicate,
      }]);
      const button = host.querySelectorAll("button")[index];
      rightClick(button);
      expect(labels()).toEqual(["Copy sender’s name", "Copy sender with address"]);
      await choose("Copy sender’s name");
      rightClick(button);
      await choose("Copy sender with address");
      expect(copied.mock.calls).toEqual([[heading.label], [heading.value]]);
      copied.mockClear();
    }
  });
  it("replaces a filter that cannot hold together with the new one", () => {
    const sender = (value: string): MemberExpr => ({ node: "leaf", value: { op: "eq", field: "sender", value } });
    const words = (value: string): MemberExpr => ({ node: "leaf", value: { op: "contains", field: "subject", value } });
    expect(withFilter(sender("a"), sender("b"))).toEqual(sender("b"));
    expect(withFilter(words("a"), words("b"))).toEqual({ node: "and", value: [words("a"), words("b")] });
    const not: MemberExpr = { node: "not", value: sender("a") };
    expect(withFilter({ node: "and", value: [not, words("a")] }, { node: "not", value: sender("b") })).toEqual({ node: "and", value: [not, words("a"), { node: "not", value: sender("b") }] });
    expect(withFilter(not, not)).toEqual(not);
  });
  it("reads saved clicks and ignores what it does not know", () => {
    expect(readClickActions({ file: "pane", set: "explode" })).toEqual({ ...DEFAULT_CLICKS, file: "pane" });
    expect(readClickActions(null)).toEqual(DEFAULT_CLICKS);
  });
});

describe("in the list of files", () => {
  const requests: { url: string; body: unknown }[] = [];
  async function app(prefs: Record<string, unknown> = {}) {
    requests.length = 0;
    const responses: Record<string, unknown> = {
      "/api/v1/auth/status": { mode: "loopback", authenticated: true, csrf_token: "t" },
      "/api/v1/query": { meta, total_distinct: 2, next_cursor: null, hierarchy: [], items: [file("1"), file("2", { normalized_sender: "bert" })] },
      "/api/v1/groups": { groups: [] }, "/api/v1/providers": { providers: [] }, "/api/v1/jobs": { jobs: [] }, "/api/v1/downloads": { jobs: [{ job_id: "1" }], local_copies: [] },
      "/api/v1/automation/switches": { switches: [] }, "/api/v1/files/hidden": { files: [] }, "/api/v1/watches": { watches: [] },
      "/api/v1/settings/ui-preferences": prefs, "/api/v1/categories/policy": { rule_ids: ["9"], affected_files: 12, meta },
      "/api/v1/files/1": { ...file("1"), original_subject: "Harbour Walk" },
    };
    vi.stubGlobal("fetch", async (url: string, init?: RequestInit) => {
      if (init?.body) requests.push({ url, body: JSON.parse(String(init.body)) });
      return Response.json(responses[url.split("?")[0]] ?? {});
    });
    HTMLDialogElement.prototype.showModal ??= function (this: HTMLDialogElement) { this.open = true; };
    HTMLDialogElement.prototype.close ??= function (this: HTMLDialogElement) { this.open = false; };
    await render(<App client={new ApiClient()} />);
    await act(async () => { await new Promise(done => setTimeout(done, 0)); });
  }
  const card = (id: string) => host.querySelector<HTMLElement>(`[data-result="${id}"]`)!;
  const lastFilter = () => (requests.filter(r => r.url === "/api/v1/query").at(-1)!.body as { ast: QueryAst }).ast.member_selector;

  it("filters, leaves out and hides by what a file has in common with others", async () => {
    await app();
    rightClick(card("1"));
    expect(labels()).toEqual(expect.arrayContaining(["Show in the preview pane", "Open in the viewer", "Download", "Show only", "Leave out", "Hide", "Block", "Copy", "Remove from the catalog"]));
    await choose("Leave out", "Sender “anna”");
    expect(lastFilter()).toEqual({ node: "not", value: { node: "leaf", value: { op: "eq", field: "sender", value: "anna <anna@example.invalid>" } } });
    rightClick(card("1"));
    await choose("Hide", "Sender “anna”");
    expect(requests.find(r => r.url === "/api/v1/categories/policy")?.body).toEqual({ action: "hide", mode: "per_category",
      predicates: [{ node: "leaf", value: { op: "eq", field: "sender", value: "anna <anna@example.invalid>" } }] });
    expect(host.querySelector(".undo-toast")?.textContent).toContain("Hidden: 12 files from “anna”");
  });

  it("copies the name of a sender without the address or the count", async () => {
    expect(groupCopies("sender", "anna <anna@example.invalid>", "anna <anna@example.invalid>").map(entry => entry && entry !== "separator" && entry.label)).toEqual(["Copy sender’s name", "Copy sender with address"]);
    await app();
    const copied = vi.fn(async () => {});
    vi.stubGlobal("navigator", { clipboard: { writeText: copied } });
    for (const label of ["Sender’s name", "Sender with address", "Subject", "File name"]) { rightClick(card("1")); await choose("Copy", label); }
    expect(copied.mock.calls).toEqual([["anna"], ["anna <anna@example.invalid>"], ["harbour walk"], ["walk-1.jpg"]]);
  });

  it("offers in each place only what fits there", async () => {
    await app();
    const at = (selector: string) => { rightClick(host.querySelector(selector)!); return labels(); };
    expect(at("#browse-content-panel")).toEqual(["Refresh", "Select all shown", "Preview pane", "Choose what a click does…"]);
    expect(at(".query-controls")).toEqual(["Save this search", "Full menu bar"]);
    expect(at(".nav-rail button[aria-label='Downloads']")).toEqual(["Open Downloads", "Open Downloads in new tab", "Wide navigation"]);
    expect(at(".brand")).toEqual(["About BinDiggity", "Reload BinDiggity"]);
    expect(at(".status-widget")).toEqual(["Provider settings"]);
    expect(at(".top-bar")).toEqual(["Search files", "Run a command", "Full menu bar", "Keyboard shortcuts"]);
    await act(async () => host.querySelector<HTMLElement>(".nav-rail button[aria-label='Settings']")!.click());
    expect(at("main")).not.toContain("Refresh");
  });

  it("reads the list again with the button, the R key and the menu", async () => {
    await app();
    const reads = () => requests.filter(r => r.url === "/api/v1/query").length;
    const settle = () => act(async () => { await new Promise(done => setTimeout(done, 20)); });
    for (const start of [
      () => host.querySelector<HTMLElement>("button[aria-label='Refresh']")!.click(),
      () => document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "r", bubbles: true, cancelable: true })),
    ]) { const before = reads(); await act(async () => start()); await settle(); expect(reads()).toBe(before + 1); }
    const before = reads();
    rightClick(host.querySelector("#browse-content-panel")!);
    await choose("Refresh"); await settle();
    expect(reads()).toBe(before + 1);
    expect(host.querySelector(".footer-status")?.textContent).toBe("Refreshed.");
    vi.stubGlobal("fetch", async () => { throw new TypeError("offline"); });
    await act(async () => host.querySelector<HTMLElement>("button[aria-label='Refresh']")!.click()); await settle();
    expect(host.querySelector(".footer-status")?.textContent).toBe("Could not refresh everything. Try again.");
    expect(card("1")).not.toBeNull();
  });

  it("asks before it blocks a sender", async () => {
    await app();
    rightClick(card("1"));
    await choose("Block", "Sender “anna”");
    expect(requests.some(r => r.url === "/api/v1/categories/policy")).toBe(false);
    expect(document.querySelector("dialog h2")?.textContent).toBe("Block everything from “anna”?");
    await act(async () => [...document.querySelectorAll<HTMLButtonElement>("dialog button")].find(b => b.textContent === "Block")!.click());
    expect(requests.find(r => r.url === "/api/v1/categories/policy")?.body).toMatchObject({ action: "block" });
  });

  it("offers the actions for all of the selected files on one of them", async () => {
    await app();
    for (const box of host.querySelectorAll<HTMLInputElement>("[data-result] input[type=checkbox]")) await act(async () => box.click());
    rightClick(card("1"));
    expect(labels()).toEqual(expect.arrayContaining(["Download 2 files…", "Hide 2 files", "Deselect all"]));
    expect(labels()).not.toContain("Show only");
  });

  it("does on a click what the settings say", async () => {
    await app({ click_actions: { file: "pane", file_double: "viewer" } });
    await act(async () => card("1").click());
    expect(host.querySelector(".inspector-drawer h2")?.textContent).toBe("walk-1.jpg");
    expect(document.querySelector("dialog.media-viewer")).toBeNull();
    await act(async () => { card("1").dispatchEvent(new MouseEvent("dblclick", { bubbles: true })); });
    expect(document.querySelector("dialog.media-viewer h2")?.textContent).toBe("walk-1.jpg");
  });

  it("selects on a click, and only once for a double-click", async () => {
    await app({ click_actions: { file: "select", file_double: "select" } });
    await act(async () => { card("1").dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 1 })); });
    await act(async () => { card("1").dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 2 })); });
    await act(async () => { card("1").dispatchEvent(new MouseEvent("dblclick", { bubbles: true, detail: 2 })); });
    expect(card("1").dataset.selected).toBe("true");
  });

  it("saves the choice made in Settings beside the other preferences", async () => {
    await app({ files_per_page: 100 });
    await act(async () => [...host.querySelectorAll<HTMLButtonElement>("nav button")].find(b => b.getAttribute("aria-label") === "Settings")!.click());
    await act(async () => [...host.querySelectorAll<HTMLButtonElement>("[role=tab]")].find(b => b.textContent === "Browsing")!.click());
    const select = [...host.querySelectorAll("label")].find(l => l.textContent!.startsWith("Click on a file"))!.querySelector("select")!;
    await act(async () => { select.value = "pane"; select.dispatchEvent(new Event("change", { bubbles: true })); });
    expect(requests.find(r => r.url === "/api/v1/settings/ui-preferences")?.body).toEqual({ files_per_page: 100, click_actions: { ...DEFAULT_CLICKS, file: "pane" } });
  });
});
