import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, onTestFinished, vi } from "vitest";
import { ApiClient } from "../api";
import { buildDefaultQueryAst, type QueryResponse, type SetRowDto } from "../contracts";
import { BrowseView } from "./BrowseView";

const meta = { semantic_version: 1, catalog_revision: 17, policy_generation: 4 };
const sets = (count: number): SetRowDto[] => Array.from({ length: count }, (_, i) => ({ set_id: String(i + 1), title: `Set ${i + 1}`,
  set_tag: null, content_type: "photos", eligible_count: 9, total_authorized_count: 9, matching_count: 9, known_bytes: 100,
  unknown_size_count: 0, membership_locked: false }));

interface Request { set: string; answer: (page: QueryResponse) => void }
let requests: Request[];
let look: Map<Element, (visible: boolean) => void>;
beforeEach(() => {
  vi.useFakeTimers();
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  requests = [];
  look = new Map();
  vi.stubGlobal("IntersectionObserver", class {
    constructor(private readonly report: (entries: { isIntersecting: boolean }[]) => void) {}
    observe(element: Element) { look.set(element, isIntersecting => this.report([{ isIntersecting }])); }
    disconnect() {}
  });
});
afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals(); });

function show(count: number) {
  const client = new ApiClient();
  vi.spyOn(client, "queryCatalog").mockImplementation(({ ast }, signal) => new Promise((answer, fail) => {
    requests.push({ set: String((ast.scope as { value: string }).value), answer });
    signal!.addEventListener("abort", () => fail(signal!.reason));
  }));
  const items = sets(count);
  const ast = { ...buildDefaultQueryAst("photos"), projection: "sets" as const };
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  act(() => root.render(<BrowseView client={client} query={{ ast, phrase: "", branch: null }} presentation="grid" groups={[]}
    page={{ result: { meta, total_distinct: count, next_cursor: null, items, hierarchy: [] }, error: null, loading: false, previous: null, next: null, retry: vi.fn() }}
    providerCount={1} showFileTypeIcons={false} inspectorOpen={false} onQueryChange={vi.fn()} onPresentationChange={vi.fn()}
    onToggleInspector={vi.fn()} onSaveSearch={vi.fn()} onActiveItem={vi.fn()} onInspect={vi.fn()} onInspectSet={vi.fn()} onPreview={vi.fn()}
    onRefresh={vi.fn()} onStatus={vi.fn()} onFollowGroup={vi.fn()} onProviders={vi.fn()} onImportNzb={vi.fn()} onExportNzb={vi.fn()} />));
  onTestFinished(() => { act(() => root.unmount()); host.remove(); });
  const cards = [...look.keys()];
  return { cards, see: (index: number, visible = true) => act(() => look.get(cards[index])!(visible)),
    wait: (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms)) };
}

it("asks for no covers of sets that only scroll past", async () => {
  const { see, wait } = show(20);
  for (let i = 0; i < 20; i++) { see(i); await wait(50); see(i, false); }
  await wait(1000);
  expect(requests).toHaveLength(0);
});

it("reads three covers at a time, and a set out of view gives up its turn", async () => {
  const { see, wait } = show(6);
  const empty: QueryResponse = { meta, total_distinct: 0, next_cursor: null, items: [], hierarchy: [] };
  const answer = (index: number) => act(async () => requests[index].answer(empty));
  const asked = () => requests.map(r => r.set).join(" ");
  for (let i = 0; i < 6; i++) see(i);
  await wait(200);
  expect(asked()).toBe("1 2 3");
  // The server stops working on the first when it is left, which makes room for another.
  see(3, false);
  await wait(0);
  expect(asked()).toBe("1 2 3");
  see(0, false);
  await wait(0);
  expect(asked()).toBe("1 2 3 5");
  see(0); await wait(200); await answer(1); await answer(2);
  expect(asked()).toBe("1 2 3 5 6 1");
});
