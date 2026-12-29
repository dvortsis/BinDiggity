import { act, StrictMode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ApiClient } from "../api";
import { branchForBucket, buildDefaultQueryAst, DEFAULT_THREAD_LEVELS } from "../contracts";
import { usenetSettings } from "../test-fixtures";
import type { BrowseQuery } from "./BrowseQueryControls";
import { catalogQuery, clutterFilter } from "./clutter";
import { useBrowsePage } from "./browseCatalog";
import { ThreadedBrowseView } from "./ThreadedBrowseView";
import { UsenetPanel, useUsenetSettings } from "./UsenetSettings";

const preset = { ...usenetSettings.clutter_hygiene, enabled: true, hide_tiny_files: true, hide_companion_junk: true, hide_crosspost_floods: true };
const ast = { ...buildDefaultQueryAst(), member_selector: branchForBucket("sender", "Pat") };
const query: BrowseQuery = { ast, phrase: "trip", branch: branchForBucket("availability", "available"), clutter: clutterFilter(preset) };
let host: HTMLDivElement, root: Root, client: ApiClient;
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
  client = new ApiClient();
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it("composes an inclusive tiny-file ceiling and companion exclusions without changing the user's filters", () => {
  const filter = catalogQuery(query);
  expect(filter.ast.member_selector).toEqual({ node: "and", value: [ast.member_selector, { node: "and", value: [
    { node: "or", value: [branchForBucket("size_bytes", null), { node: "leaf", value: { field: "size_bytes", op: "gte_i64", value: 51201 } }] },
    { node: "or", value: [branchForBucket("extension", null), { node: "not", value: { node: "or",
      value: ["nfo", "sfv"].map(ext => branchForBucket("extension", ext)) } }] },
  ] }] });
  expect(filter.max_crosspost_groups).toBe(5);
  expect(ast.member_selector).toEqual(branchForBucket("sender", "Pat"));
  expect(clutterFilter({ ...preset, enabled: false })).toBeUndefined();
  const off = catalogQuery({ ...query, clutter: undefined });
  expect(off.ast).toBe(ast);
  expect(off).not.toHaveProperty("max_crosspost_groups");
  expect(clutterFilter({ ...preset, hide_tiny_files: false, companion_extensions: [], hide_crosspost_floods: false })).toEqual({ selector: null });
});

it("sends matching limits with flat, summary, grouped and threaded reads", async () => {
  const calls = new Map<string, unknown>();
  vi.stubGlobal("fetch", vi.fn(async (url: string, options: RequestInit) => {
    calls.set(url, JSON.parse(String(options.body)));
    return Response.json({ meta: { semantic_version: 1, catalog_revision: 1, policy_generation: 1 }, pending: url === "/api/v1/query",
      total_distinct: 0, items: [], hierarchy: [], headings: [], next_cursor: null, kind: "branches", branches: [], files: [] });
  }));
  function Lists() {
    useBrowsePage(client, query, vi.fn());
    useBrowsePage(client, { ...query, levels: DEFAULT_THREAD_LEVELS.slice(0, 1) }, vi.fn());
    return <ThreadedBrowseView client={client} query={query} selected={new Set()} known={new Map()} onSelectBranch={vi.fn()}
      onToggle={vi.fn()} onPreview={vi.fn()} onInspect={vi.fn()} onInspectSet={vi.fn()} onRefresh={vi.fn()} />;
  }
  await act(async () => root.render(<Lists />));
  const expected = catalogQuery(query);
  expect(calls.get("/api/v1/query")).toMatchObject(expected);
  expect(calls.get("/api/v1/query/summary")).toMatchObject(expected);
  expect(calls.get("/api/v1/query/grouped")).toMatchObject({ query: expected });
  expect(calls.get("/api/v1/query/thread-nodes")).toMatchObject({ max_crosspost_groups: 5, search_phrase: "trip",
    member_selector: { node: "and", value: [expected.ast.member_selector, query.branch] } });
  expect(calls.size).toBe(4);
});

it("reads once under Strict Mode, keeps failed edits and uses the server-normalized result on retry", async () => {
  const read = vi.spyOn(client, "getUsenetQolSettings").mockResolvedValue(usenetSettings);
  const save = vi.spyOn(client, "updateUsenetQolSettings").mockRejectedValueOnce(new Error("Could not save"))
    .mockResolvedValue({ ...usenetSettings, archive_trap_warnings: { enabled: true, dangerous_extensions: ["bat"] } });
  function Settings() { return <UsenetPanel tab="Browsing" qol={useUsenetSettings(client, true)} />; }
  await act(async () => root.render(<StrictMode><Settings /></StrictMode>));
  const field = () => host.querySelector<HTMLInputElement>('[name="dangerous"]')!;
  const submit = () => act(async () => host.querySelector("button")!.click());
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(field(), "BAT, bat");
    field().dispatchEvent(new Event("input", { bubbles: true }));
  });
  await submit();
  expect(host.querySelector('[role="alert"]')?.textContent).toContain("Could not save");
  expect(field().value).toBe("BAT, bat");
  await submit();
  expect(save).toHaveBeenCalledTimes(2);
  expect(read).toHaveBeenCalledTimes(1);
  expect(field().value).toBe("bat");
  expect(host.querySelector('[role="alert"]')).toBeNull();
});
