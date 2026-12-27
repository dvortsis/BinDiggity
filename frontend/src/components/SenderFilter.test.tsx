import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ApiClient } from "../api";
import { buildDefaultQueryAst, type MemberExpr } from "../contracts";
import { QueryControls, type BrowseQuery } from "./BrowseQueryControls";

const ALICE = "Alice Example <alice@example.test>".toLowerCase();
const jpg: MemberExpr = { node: "leaf", value: { op: "eq", field: "extension", value: "jpg" } };
const eq = (value: string): MemberExpr => ({ node: "leaf", value: { op: "eq", field: "sender", value } });
const part = (value: string): MemberExpr => ({ node: "leaf", value: { op: "matches", field: "sender", value } });
let client: ApiClient, host: HTMLDivElement, root: Root, query: BrowseQuery;
const change = vi.fn((next: BrowseQuery) => { query = next; render(); });
function render() {
  root.render(<QueryControls client={client} query={query} onQueryChange={change} presentation="details" onPresentationChange={vi.fn()} groups={[]} thumbnailSize={160} onThumbnailSize={vi.fn()} inspectorOpen={false} onToggleInspector={vi.fn()}
    onSaveSearch={vi.fn()} categoriesOpen={false} onToggleCategories={vi.fn()}
    hierarchy={[{ key: "sender", buckets: [{ value: "bob", count: 3 }] }]} />);
}
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true); vi.useFakeTimers();
  client = new ApiClient(); change.mockClear();
  query = { ast: { ...buildDefaultQueryAst("archives"), member_selector: jpg }, phrase: "", branch: null };
  host = document.body.appendChild(document.createElement("div")); root = createRoot(host);
  act(render);
});
afterEach(() => { act(() => root.unmount()); host.remove(); vi.useRealTimers(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });
const form = () => host.querySelector<HTMLFormElement>("form.sender-filter")!;
const pass = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
const names = () => [...form().querySelectorAll(".sender-choice > span")].map(e => e.textContent);
function type(text: string) {
  const input = form().querySelector("input")!;
  act(() => { Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, text); input.dispatchEvent(new Event("input", { bubbles: true })); });
}

it("names the senders that fit while a part of the name is typed", async () => {
  const find = vi.spyOn(client, "findSenders").mockResolvedValue([ALICE]);
  expect(names()).toEqual(["bob"]);
  type("al"); await pass(50); type("Ali"); await pass(300);
  expect(find).toHaveBeenCalledTimes(1);
  expect(find).toHaveBeenCalledWith("Ali", "archives", expect.any(AbortSignal));
  expect(names()).toEqual(["alice example"]);
  act(() => form().querySelector<HTMLButtonElement>(".sender-choice")!.click());
  expect(query.ast.member_selector).toEqual({ node: "and", value: [jpg, eq(ALICE)] });
  expect(host.textContent).toContain("Sender: alice example");
});

it("finds all senders with this text, and takes the place of the last choice", async () => {
  vi.spyOn(client, "findSenders").mockResolvedValue([]);
  const submit = () => act(() => { form().dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
  type("Alice"); submit();
  expect(query.ast.member_selector).toEqual({ node: "and", value: [jpg, part("alice")] });
  expect(host.textContent).toContain("Sender contains alice");
  type("bob AND <b"); submit();
  expect(query.ast.member_selector).toEqual({ node: "and", value: [jpg, part("bob and <b")] });
  act(() => [...form().querySelectorAll("button")].find(b => b.textContent === "Any sender")!.click());
  expect(query.ast.member_selector).toEqual(jpg);
});

it("says when no sender fits, and still searches when the names can't be read", async () => {
  const find = vi.spyOn(client, "findSenders").mockResolvedValue([]);
  type("zzz"); await pass(300);
  expect(form().textContent).toContain("No sender of archives contains “zzz”.");
  find.mockRejectedValue(new Error("offline"));
  type("zzzz"); await pass(300);
  expect(form().textContent).toContain("Could not look for senders");
  expect(form().querySelector<HTMLButtonElement>("[type=submit]")!.disabled).toBe(false);
});
