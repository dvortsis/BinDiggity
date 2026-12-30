import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ApiClient, ApiError } from "../api";
import type { FileRowDto, MemberExpr, PolicyExceptionDto, PolicyRuleDto } from "../contracts";
import { ContextMenuHost } from "./contextMenu";
import type { RuleStart } from "./ruleModel";
import type { RuleWork } from "./RuleBuilder";
import { RulesReviewView } from "./RulesReviewView";

const eq = (field: string, value: string) => ({ node: "leaf", value: { op: "eq", field, value } }) as MemberExpr;
const contains = (field: string, value: string) => ({ node: "leaf", value: { op: "contains", field, value } }) as MemberExpr;
const stored = (rule_id: number, expr: MemberExpr, patch: Partial<PolicyRuleDto> = {}): PolicyRuleDto => ({ rule_id, rule_revision: 3, axis: "hide", target_kind: "predicate", target_id: null, predicate_json: JSON.stringify(expr), enabled: true, ...patch });
const meta = {} as never;
let client: ApiClient, host: HTMLDivElement, root: Root, rules: PolicyRuleDto[], exceptions: PolicyExceptionDto[];
const desk: { current: RuleWork | null } = { current: null };
const undo = vi.fn(), changed = vi.fn();
const plan = { affected_files: 12, local_copies_count: 0, local_copies_bytes: 0, protected_copies: 0 };

async function show(start: RuleStart | null = null) {
  await act(async () => root.render(<><ContextMenuHost /><RulesReviewView client={client} start={start} desk={desk} onChanged={changed} onUndoNotice={undo} groups={[{ group_id: "1", group_name: "alt.binaries.test" }] as never}
    hidden={{ data: { files: [] }, error: "", refresh: vi.fn(), setData: vi.fn() }} /></>));
}
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true); vi.useFakeTimers();
  client = new ApiClient(); rules = []; exceptions = []; desk.current = null; undo.mockClear(); changed.mockClear();
  vi.spyOn(client, "listPolicies").mockImplementation(async () => ({ rules, exceptions }));
  vi.spyOn(client, "planCategoryPolicy").mockResolvedValue(plan);
  vi.spyOn(client, "findSenders").mockResolvedValue([]);
  vi.spyOn(client, "listAutomationSwitches").mockResolvedValue({ switches: [] });
  vi.spyOn(client, "createPolicy").mockImplementation(async rule => { const made = { ...stored(50, eq("extension", "x")), ...rule, rule_revision: 1, target_id: rule.target_id && Number(rule.target_id) } as PolicyRuleDto; rules = [...rules, made]; return { rule: made, meta }; });
  vi.spyOn(client, "updatePolicy").mockImplementation(async (id, rule) => { const made = { ...rules.find(r => r.rule_id === id)!, predicate_json: rule.predicate_json!, axis: rule.axis, enabled: rule.enabled!, rule_revision: rule.rule_revision + 1 }; rules = rules.map(r => r.rule_id === id ? made : r); return { rule: made, meta }; });
  host = document.body.appendChild(document.createElement("div")); root = createRoot(host);
});
afterEach(() => { act(() => root.unmount()); host.remove(); vi.useRealTimers(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });

const pass = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
const all = (selector: string) => [...document.querySelectorAll<HTMLElement>(selector)];
const named = (name: string | RegExp, selector = "button, input, select, [role=menuitem]") => {
  const found = all(selector).find(e => { const own = e.getAttribute("aria-label") ?? e.textContent!.trim(); return typeof name === "string" ? own === name : name.test(own); });
  if (!found) throw new Error("Missing " + name);
  return found;
};
const click = (name: string | RegExp, selector?: string) => act(async () => named(name, selector).click());
async function type(text: string, input = document.activeElement as HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement) {
  await act(async () => { Object.getOwnPropertyDescriptor(Object.getPrototypeOf(input), "value")!.set!.call(input, text); input.dispatchEvent(new Event(input instanceof HTMLSelectElement ? "change" : "input", { bubbles: true })); });
}
const press = (key: string, init: KeyboardEventInit = {}) => act(async () => { document.activeElement!.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...init })); });
const sentence = () => host.querySelector(".rule-preview")!.textContent;
const quick = () => named("Add a part") as HTMLInputElement;
async function add(text: string) { quick().focus(); await type(text); await pass(250); await press("Enter"); }
const saved = () => JSON.parse(vi.mocked(client.createPolicy).mock.lastCall![0].predicate_json!) as MemberExpr;

it("builds a rule from parts by typing alone, counts its files and saves it", async () => {
  await show(); await click("New rule");
  await add("jpg"); await add("500 mb");
  // Typing goes on in the new part, so the next value is only typed.
  await click("Sender");
  expect(document.activeElement!.getAttribute("aria-label")).toBe("Sender contains");
  await type("Spam");
  expect(sentence()).toBe("Hide files whose extension is “jpg” and size is at least 500 MB and sender contains “Spam”");
  await pass(700);
  expect(client.planCategoryPolicy).toHaveBeenCalledTimes(1);
  expect(host.querySelector(".rule-count")!.textContent).toContain("12 files fit now.");
  await click("Create rule");
  expect(client.createPolicy).toHaveBeenCalledWith(expect.objectContaining({ axis: "hide", target_kind: "predicate", target_id: null, enabled: true, exceptions: [] }));
  expect(saved()).toEqual({ node: "and", value: [eq("extension", "jpg"), { node: "leaf", value: { op: "gte_i64", field: "size_bytes", value: 500_000_000 } }, contains("sender", "spam")] });
  expect(host.querySelector(".rule-builder")).toBeNull();
  expect(host.querySelector(".rule-receipt")!.textContent).toContain("Rule created: Hide files whose extension is “jpg”");
  expect(host.querySelector(".rule-card")!.textContent).toContain("sender contains “spam”");
  expect(changed).toHaveBeenCalled();
});

it("takes a sender from the suggestions as that sender, and lets several stand beside each other", async () => {
  vi.mocked(client.findSenders).mockResolvedValue(["alice <a@example.test>", "alina <b@example.test>"]);
  await show(); await click("New rule"); await click("Sender");
  await type("ali"); await pass(250);
  expect(all("[role=option]").map(o => o.querySelector(".group-suggestion-name")!.textContent)).toEqual(["alice", "alina"]);
  await press("ArrowDown"); await press("Enter");
  expect(sentence()).toContain("sender is “alice <a@example.test>”");
  await type("bob"); await press("Enter");
  await click("Create rule");
  expect(saved()).toEqual({ node: "or", value: [eq("sender", "alice <a@example.test>"), eq("sender", "bob")] });
});

it("moves, groups and removes parts with the keyboard and the menu, and takes each step back", async () => {
  rules = [stored(7, { node: "and", value: [eq("extension", "a"), eq("extension", "b"), contains("subject", "c")] })];
  await show(); await click("Edit rule 7");
  const parts = () => all(".rule-part").map(p => p.getAttribute("aria-label"));
  act(() => named("Move extension is “a”").focus());
  await press("ArrowDown");
  expect(parts()).toEqual(["extension is “b”", "extension is “a”", "subject contains “c”"]);
  // The part that moved keeps the focus, so that the next press moves it on.
  expect(document.activeElement).toBe(named("Move extension is “a”"));
  await press("ArrowDown"); await press("ArrowDown");
  expect(parts()).toEqual(["extension is “b”", "subject contains “c”", "extension is “a”"]);
  await click("More for subject contains “c”"); await click("Put in a group", "[role=menuitem]");
  expect(sentence()).toBe("Hide files whose extension is “b” and subject contains “c” and extension is “a”");
  expect(all(".rule-group")).toHaveLength(1);
  act(() => named("Move extension is “b”").focus());
  await press("ArrowDown"); await press("ArrowDown");
  expect(sentence()).toBe("Hide files whose (subject contains “c” or extension is “b”) and extension is “a”");
  await press("Delete");
  expect(sentence()).not.toContain("“b”");
  for (let i = 0; i < 6; i++) await press("z", { ctrlKey: true });
  expect(parts()).toEqual(["extension is “a”", "extension is “b”", "subject contains “c”"]);
  expect((named("Undo") as HTMLButtonElement).disabled).toBe(true);
  expect((named("Save rule") as HTMLButtonElement).disabled).toBe(true);
  await press("y", { ctrlKey: true });
  expect(parts()[0]).toBe("extension is “b”");
  await click("Undo changes");
  expect(parts()[0]).toBe("extension is “a”");
});

it("changes a stored rule together with its exceptions, at the revision that was opened", async () => {
  rules = [stored(7, { node: "or", value: [eq("content_type", "archives"), eq("content_type", "nzb")] })];
  exceptions = [{ exception_id: 1, rule_id: 7, target_kind: "logical_file", target_id: 301, created_at_utc: 1 }];
  vi.spyOn(client, "getFile").mockImplementation(async id => ({ file_id: id, display_filename: `f${id}.zip` }) as FileRowDto);
  vi.spyOn(client, "queryCatalog").mockResolvedValue({ items: [] } as never);
  await show(); await click("Edit rule 7");
  // The type that this version does not offer stays in the rule.
  await act(async () => named("Photos", ".rule-choices button").click());
  await act(async () => host.querySelector<HTMLInputElement>('.rule-action input[value="block"]')!.click());
  await click("Leave out another file");
  await type("302", host.querySelector<HTMLInputElement>(".file-picker input")!); await click("Find"); await click(/^f302\.zip/);
  await click("Save rule");
  const [id, rule] = vi.mocked(client.updatePolicy).mock.lastCall!;
  expect(id).toBe(7);
  expect(rule).toMatchObject({ rule_revision: 3, axis: "block", enabled: true, exceptions: [{ target_kind: "logical_file", target_id: "301" }, { target_kind: "logical_file", target_id: "302" }] });
  expect(JSON.parse(rule.predicate_json!)).toEqual({ node: "or", value: ["archives", "nzb", "photos"].map(type => eq("content_type", type)) });
  expect(host.querySelector(".rule-receipt")!.textContent).toContain("Rule saved");
});

it("says at the part what is missing, and that someone else changed the rule", async () => {
  await show(); await click("New rule"); await click("Create rule");
  expect(host.querySelector("[role=alert]")!.textContent).toContain("Add at least one part");
  expect(document.activeElement).toBe(quick());
  await click("Size"); await add("jpg"); await click("Create rule");
  expect(client.createPolicy).not.toHaveBeenCalled();
  expect(document.activeElement!.getAttribute("aria-label")).toBe("Size is at least");
  expect(document.getElementById(document.activeElement!.getAttribute("aria-describedby")!)!.textContent).toBe("Enter a size.");
  await click("Remove size is at least …");
  vi.mocked(client.createPolicy).mockRejectedValueOnce(new ApiError(409, "stale", "stale_revision"));
  await click("Create rule");
  expect(host.textContent).toContain("This rule was changed elsewhere");
  expect(host.querySelector(".rule-builder")).toBeTruthy();
});

it("asks before a block rule deletes downloads", async () => {
  vi.mocked(client.listAutomationSwitches).mockResolvedValue({ switches: [{ switch_key: "auto_delete_on_block", enabled: true, updated_at_utc: 1 }] } as never);
  vi.mocked(client.planCategoryPolicy).mockResolvedValue({ ...plan, local_copies_count: 2, local_copies_bytes: 3_000_000 });
  await show({ axis: "block", expr: contains("sender", "spam") }); await pass(700);
  expect(host.querySelector(".rule-warning")).toBeTruthy();
  await click("Create rule");
  expect(client.createPolicy).not.toHaveBeenCalled();
  expect(host.querySelector(".confirm-box")!.textContent).toContain("Delete 2 downloaded copies (3 MB) from disk?");
  await act(async () => all(".confirm-box .danger-btn")[0].click());
  expect(client.createPolicy).toHaveBeenCalledTimes(1);
});

it("keeps a rule that is not saved while another page is shown, and offers it again after Cancel", async () => {
  await show(); await click("New rule"); await add("jpg");
  await act(async () => root.render(null)); await show();
  expect(sentence()).toContain("“jpg”");
  await click("Cancel");
  expect(host.querySelector(".rule-builder")).toBeNull();
  const notice = undo.mock.lastCall![0];
  expect(notice.message).toBe("The new rule was not saved");
  await act(async () => notice.onUndo());
  expect(sentence()).toContain("“jpg”");
  // Without a change there is nothing to go back to.
  undo.mockClear(); await click("Remove extension is “jpg”"); await click("Cancel");
  expect(undo).not.toHaveBeenCalled();
});

it("leaves rules alone that it cannot show, but lets them be deleted", async () => {
  rules = [stored(8, {} as MemberExpr, { predicate_json: '{"node":"later"}' }), stored(9, eq("extension", "x"), { axis: "auto_delete" })];
  await show();
  const edit = named("Edit rule 8") as HTMLButtonElement;
  expect(edit.disabled).toBe(true);
  expect(edit.getAttribute("aria-description")).toContain("cannot show");
  expect(all('[aria-label="Edit rule 9"]')).toHaveLength(0);
  expect(named("Delete rule 9")).toBeTruthy();
});

it("takes conditions as JSON, and refuses what it does not know", async () => {
  await show(); await click("New rule");
  const text = () => host.querySelector("textarea")!;
  await type("{nope", text()); await click("Use these conditions");
  expect(host.querySelector(".rule-json [role=alert]")!.textContent).toContain("not conditions that BinDiggity knows");
  await type(JSON.stringify({ node: "not", value: eq("extension", "nfo") }), text()); await click("Use these conditions");
  expect(sentence()).toContain("extension is not “nfo”");
});

it("drags a part from the side into the rule and between its groups", async () => {
  rules = [stored(7, { node: "and", value: [eq("extension", "a"), { node: "or", value: [eq("extension", "b"), contains("sender", "c")] }] })];
  await show(); await click("Edit rule 7");
  // Every element is ten pixels high, in the order of the page, and a group reaches down to its last part.
  const canvas = host.querySelector<HTMLElement>(".rule-canvas")!;
  const line = (e: Element) => [...canvas.querySelectorAll("*")].indexOf(e) * 10;
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
    if (this === canvas) return new DOMRect(0, 0, 500, 1e6);
    const last = this.lastElementChild ? [...this.querySelectorAll("*")].at(-1)! : this;
    return new DOMRect(0, line(this), 500, line(last) - line(this) + 10);
  });
  document.elementFromPoint = (_x, y) => canvas.querySelectorAll("*")[Math.floor(y / 10)] ?? canvas;
  const PtrEvent = globalThis.PointerEvent ?? MouseEvent;
  const pointer = (type: string, target: EventTarget, y: number) => act(async () => {
    const fields = { isPrimary: true, pointerId: 1, pointerType: "mouse" };
    const event = new PtrEvent(type, { bubbles: true, cancelable: true, button: 0, clientX: 50, clientY: y, ...fields });
    if (PtrEvent === MouseEvent) Object.assign(event, fields);
    target.dispatchEvent(event);
  });
  const slot = (index: number) => line(all(".rule-group [data-slot]")[index]) + 5;
  await pointer("pointerdown", named("Subject", ".rule-block"), 5000); await pointer("pointermove", window, slot(1));
  expect(all(".rule-ghost")).toHaveLength(1);
  expect(all("[data-over]")).toEqual([all(".rule-group [data-slot]")[1]]);
  await pointer("pointerup", window, slot(1));
  expect(all(".rule-group .rule-part-name").map(e => e.textContent)).toEqual(["Extension", "Subject", "Sender"]);
  expect(document.activeElement!.getAttribute("aria-label")).toBe("Subject contains");
  await type("x");
  await pointer("pointerdown", named("Move extension is “a”"), 5000); await pointer("pointermove", window, slot(3)); await pointer("pointerup", window, slot(3));
  expect(sentence()).toBe("Hide files whose (extension is “b” or subject contains “x” or sender contains “c” or extension is “a”)");
  // Escape leaves everything where it is.
  const before = sentence();
  await pointer("pointerdown", named("Move extension is “a”"), 5000); await pointer("pointermove", window, slot(0)); await press("Escape"); await pointer("pointerup", window, slot(0));
  expect(sentence()).toBe(before);
});
