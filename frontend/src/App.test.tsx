import { act, StrictMode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, onTestFinished, describe, expect, it, vi } from "vitest";
import { App, SLIDESHOW_INTERVAL_MS } from "./App";
import { ApiClient } from "./api";
import { THEMES, applyThemeToDocument, contrastRatio } from "./themes";
import {
  buildDefaultQueryAst,
  type MemberExpr,
  type ProviderDto,
  type QueryAst,
  type SetGateExpr,
} from "./contracts";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

if (typeof window.localStorage?.getItem !== "function") {
  const store = new Map<string, string>();
  Object.defineProperty(window, "localStorage", {
    configurable: true,
    value: {
      getItem: (k: string) => store.get(k) ?? null,
      setItem: (k: string, v: string) => {
        store.set(k, String(v));
      },
      removeItem: (k: string) => {
        store.delete(k);
      },
      clear: () => {
        store.clear();
      },
      key: (i: number) => Array.from(store.keys())[i] ?? null,
      get length() {
        return store.size;
      },
    } satisfies Storage,
  });
}

let activeRoot: Root | null = null;
let container: HTMLDivElement | null = null;

function mountApp(client: ApiClient): HTMLDivElement {
  container = document.createElement("div");
  document.body.appendChild(container);
  activeRoot = createRoot(container);
  act(() => {
    activeRoot!.render(<App client={client} autoLoad={true} />);
  });
  return container;
}

afterEach(() => {
  if (activeRoot) {
    act(() => {
      activeRoot!.unmount();
    });
    activeRoot = null;
  }
  container?.remove();
  container = null;
  vi.restoreAllMocks();
});

async function flushAsync(): Promise<void> {
  await act(async () => {
    await new Promise((r) => setTimeout(r, 0));
  });
}

describe("contracts adjacent-tagging serialization", () => {
  it("emits canonical adjacent-tagged MemberExpr, SetGateExpr, and QueryScope JSON", () => {
    const ast: QueryAst = {
      ...buildDefaultQueryAst("photos"),
      scope: { scope: "group", value: "7" },
      member_selector: {
        node: "not",
        value: {
          node: "leaf",
          value: { op: "eq", field: "extension", value: "tmp" },
        },
      } satisfies MemberExpr,
      set_gate: {
        node: "all_members_non_empty",
        value: {
          node: "leaf",
          value: { op: "eq", field: "completeness", value: "structurally_complete" },
        },
      } satisfies SetGateExpr,
    };

    const parsed = JSON.parse(JSON.stringify(ast)) as Record<string, unknown>;
    expect(parsed.semantic_version).toBe(1);
    expect(parsed.scope).toEqual({ scope: "group", value: "7" });
    expect(parsed.member_selector).toEqual({
      node: "not",
      value: {
        node: "leaf",
        value: { op: "eq", field: "extension", value: "tmp" },
      },
    });
    expect(parsed.set_gate).toEqual({
      node: "all_members_non_empty",
      value: {
        node: "leaf",
        value: { op: "eq", field: "completeness", value: "structurally_complete" },
      },
    });
  });
});

const cacheStats = {
  payload_entries: 1, payload_bytes: 2_000_000, payload_budget_bytes: 10_000_000,
  thumbnail_entries: 1, thumbnail_bytes: 500_000, thumbnail_budget_bytes: 1_000_000,
};

function downloadInspectorResponse(url: string) {
  if (url === "/api/v1/cache/stats") return Response.json(cacheStats);
  if (url === "/api/v1/downloads") return Response.json({ local_copies: [], jobs: [] });
}

async function setupWorkspace() {
  const calls: { method: string; url: string; csrf?: string; body?: unknown }[] = [];

  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url === "/api/v1/auth/status") return Response.json({ authenticated: true, mode: "loopback" });
      const method = init?.method ?? "GET";
      const headers = (init?.headers ?? {}) as Record<string, string>;
      const body = init?.body ? JSON.parse(String(init.body)) : undefined;
      calls.push({ method, url, csrf: headers["X-CSRF-Token"], body });

      if (url === "/api/v1/downloads" && method === "POST") {
        return Response.json({ jobs: [] }, { status: 201 });
      }
      if (url === "/api/v1/cache/purge") {
        return Response.json({ stats: { ...cacheStats, payload_bytes: 0, thumbnail_bytes: 0 } });
      }
      const auxiliary = downloadInspectorResponse(url);
      if (auxiliary) return auxiliary;
      if (url === "/api/v1/groups") {
        return new Response(
          JSON.stringify({
            groups: [{ group_id: "1", group_name: "alt.binaries.photos", followed: true }],
          }),
          { status: 200 },
        );
      }
      if (url === "/api/v1/providers") {
        return new Response(JSON.stringify({ providers: [] }), { status: 200 });
      }
      if (url === "/api/v1/jobs") {
        return new Response(JSON.stringify({ jobs: [] }), { status: 200 });
      }
      if (url === "/api/v1/files/hidden") {
        return new Response(
          JSON.stringify({
            files: [
              {
                file_id: "199",
                content_type: "photos",
                display_filename: "hidden_sample.jpg",
                extension: "jpg",
                normalized_sender: "alice@example.test",
                normalized_subject: "hidden sample",
                post_date_utc: 1700000002,
                known_bytes: 512,
                completeness: "unknown",
                availability: "unknown",
              },
            ],
          }),
          { status: 200 },
        );
      }
      if (url === "/api/v1/files/102/hide") {
        return new Response(JSON.stringify({ message: "simulated hide failure" }), {
          status: 500,
        });
      }
      if (url === "/api/v1/query") {
        const ast = body.ast as QueryAst;
        if (ast.projection === "sets") {
          return new Response(
            JSON.stringify({
              meta: { semantic_version: 1, catalog_revision: 3, policy_generation: 1 },
              total_distinct: 1,
              next_cursor: null,
              items: [
                {
                  set_id: "10",
                  title: "Alpine Set",
                  content_type: "photos",
                  set_tag: null,
                  total_authorized_count: 2,
                  eligible_count: 2,
                  matching_count: 2,
                },
              ],
              hierarchy: [],
            }),
            { status: 200 },
          );
        }
        return new Response(
          JSON.stringify({
            meta: { semantic_version: 1, catalog_revision: 3, policy_generation: 1 },
            total_distinct: 2,
            next_cursor: null,
            items: [
              {
                file_id: "101",
                content_type: "photos",
                display_filename: "alpine_01.jpg",
                extension: "jpg",
                normalized_sender: "alice@example.test",
                normalized_subject: "alpine",
                post_date_utc: 1700000000,
                known_bytes: 1024,
                completeness: "structurally_complete",
                availability: "available",
              },
              {
                file_id: "102",
                content_type: "photos",
                display_filename: "alpine_02.jpg",
                extension: "jpg",
                normalized_sender: "alice@example.test",
                normalized_subject: "alpine",
                post_date_utc: 1700000001,
                known_bytes: 1024,
                completeness: "structurally_complete",
                availability: "available",
              },
            ],
            hierarchy: [
              {
                key: "sender",
                buckets: [{ value: "alice@example.test", count: 2 }],
              },
            ],
          }),
          { status: 200 },
        );
      }
      if (url === "/api/v1/selections") {
        return new Response(
          JSON.stringify({
            manifest_id: "55",
            digest_hex: "deadbeef12345678",
            meta: { semantic_version: 1, catalog_revision: 3, policy_generation: 1 },
          }),
          { status: 201 },
        );
      }
      if (url.startsWith("/api/v1/sets/11/members")) {
        return new Response(
          JSON.stringify({
            set_id: "11",
            members: [
              {
                membership_id: "3",
                set_id: "11",
                ordinal: 1,
                file_id: "101",
                content_type: "photos",
                display_filename: "alpine_01.jpg",
                extension: "jpg",
                normalized_sender: "alice@example.test",
                normalized_subject: "alpine",
                post_date_utc: 1700000000,
                known_bytes: 1024,
                completeness: "structurally_complete",
                availability: "available",
              },
            ],
          }),
          { status: 200 },
        );
      }
      if (url.startsWith("/api/v1/sets/10/members")) {
        return new Response(
          JSON.stringify({
            set_id: "10",
            members: [
              {
                membership_id: "1",
                set_id: "10",
                ordinal: 1,
                file_id: "101",
                content_type: "photos",
                display_filename: "alpine_01.jpg",
                extension: "jpg",
                normalized_sender: "alice@example.test",
                normalized_subject: "alpine",
                post_date_utc: 1700000000,
                known_bytes: 1024,
                completeness: "structurally_complete",
                availability: "available",
              },
              {
                membership_id: "2",
                set_id: "10",
                ordinal: 2,
                file_id: "102",
                content_type: "photos",
                display_filename: "alpine_02.jpg",
                extension: "jpg",
                normalized_sender: "alice@example.test",
                normalized_subject: "alpine",
                post_date_utc: 1700000001,
                known_bytes: 1024,
                completeness: "structurally_complete",
                availability: "available",
              },
            ],
          }),
          { status: 200 },
        );
      }
      if (url === "/api/v1/sets/10/split") {
        return new Response(
          JSON.stringify({
            set_id: "11",
            meta: { semantic_version: 1, catalog_revision: 4, policy_generation: 1 },
          }),
          { status: 201 },
        );
      }
      return new Response(
        JSON.stringify({
          meta: { semantic_version: 1, catalog_revision: 4, policy_generation: 1 },
        }),
        { status: 200 },
      );
    }),
  );

  const client = new ApiClient({ csrfToken: "csrf-test-token" });
  const root = mountApp(client);
  await flushAsync();
  return { root, calls };
}

function button(root: ParentNode, label: string) {
  const match = Array.from(root.querySelectorAll("button")).find((b) => b.textContent === label);
  if (!match) throw new Error(`Missing button: ${label}`);
  return match;
}

describe("schmoozeNET browsing & grouping workspace", () => {
  it("switches projections/presentations, refines hierarchy branch without altering set_gate, creates manifests, and runs set corrections with CSRF", async () => {
    const { root, calls } = await setupWorkspace();

    // Accessibility landmarks, tabpanel link, & skip link.
    expect(root.querySelector("a.skip-link")?.getAttribute("href")).toBe("#main-results");
    const mainPanel = root.querySelector("main#main-results");
    expect(mainPanel?.getAttribute("role")).toBe("tabpanel");
    expect(mainPanel?.getAttribute("aria-labelledby")).toBe("tab-photos");
    expect(root.querySelector('[role="tablist"]')).not.toBeNull();
    expect(root.querySelector('[role="status"][aria-live="polite"]')).not.toBeNull();
    const tabs = Array.from(root.querySelectorAll('[role="tab"]'));
    expect(tabs[0]?.getAttribute("aria-selected")).toBe("true");

    // Hidden Files section renders and Unhide calls /api/v1/files/199/unhide with CSRF.
    expect(root.textContent).toContain("hidden_sample.jpg");
    const unhideBtn = Array.from(root.querySelectorAll("button")).find(
      (b) => b.textContent === "Unhide",
    )!;
    act(() => {
      unhideBtn.click();
    });
    await flushAsync();
    const unhideCall = calls.find((c) => c.url === "/api/v1/files/199/unhide")!;
    expect(unhideCall.csrf).toBe("csrf-test-token");

    // Failed Hide error is surfaced cleanly in the live status region instead of swallowed.
    const hideButtons = Array.from(root.querySelectorAll("button")).filter(
      (b) => b.textContent === "Hide",
    );
    act(() => {
      hideButtons[1].click();
    });
    await flushAsync();
    expect(root.querySelector('[role="status"]')?.textContent).toContain("simulated hide failure");

    // Hierarchy branch click sends `branch` without altering `set_gate`.
    const bucketBtn = Array.from(root.querySelectorAll("aside button")).find((b) =>
      b.textContent?.includes("alice@example.test (2)"),
    )!;
    act(() => {
      bucketBtn.click();
    });
    await flushAsync();
    const branchQuery = calls.filter((c) => c.url === "/api/v1/query").pop()!.body as {
      ast: QueryAst;
      branch: MemberExpr | null;
    };
    expect(branchQuery.branch).toEqual({
      node: "leaf",
      value: { op: "eq", field: "sender", value: "alice@example.test" },
    });
    expect(branchQuery.ast.set_gate).toBeNull();

    // Select a file and freeze selection manifest.
    const fileCheckbox = root.querySelector(
      'input[aria-label="Select file alpine_01.jpg"]',
    ) as HTMLInputElement;
    act(() => {
      fileCheckbox.click();
    });
    const manifestBtn = Array.from(root.querySelectorAll("button")).find(
      (b) => b.textContent === "Freeze Selection Manifest",
    )!;
    act(() => {
      manifestBtn.click();
    });
    await flushAsync();
    const selCall = calls.find((c) => c.url === "/api/v1/selections")!;
    expect(selCall.csrf).toBe("csrf-test-token");
    expect(selCall.body).toEqual({
      action_kind: "download_matching",
      file_ids: ["101"],
    });
    expect(root.textContent).toContain("Manifest 55");

    // Switch Presentation to Details (table rendered) then Projection to Sets.
    const detailsBtn = Array.from(root.querySelectorAll("button")).find(
      (b) => b.textContent === "Details",
    )!;
    act(() => {
      detailsBtn.click();
    });
    expect(root.querySelector("table.data-table")).not.toBeNull();

    const setsBtn = Array.from(root.querySelectorAll("button")).find(
      (b) => b.textContent === "Sets",
    )!;
    act(() => {
      setsBtn.click();
    });
    await flushAsync();

    // Inspect Set 10 and invoke Lock Membership, Reject, Reorder, Split with CSRF.
    const inspectBtn = Array.from(root.querySelectorAll("button")).find(
      (b) => b.textContent === "Inspect Set",
    )!;
    act(() => {
      inspectBtn.click();
    });
    await flushAsync();

    const lockBtn = Array.from(root.querySelectorAll("button")).find(
      (b) => b.textContent === "Lock Membership",
    )!;
    act(() => {
      lockBtn.click();
    });
    await flushAsync();
    const lockCall = calls.find((c) => c.url === "/api/v1/sets/10/lock")!;
    expect(lockCall.csrf).toBe("csrf-test-token");

    const upButtons = Array.from(root.querySelectorAll("button")).filter(
      (b) => b.textContent === "Up",
    );
    act(() => {
      upButtons[1].click();
    });
    const saveOrderBtn = Array.from(root.querySelectorAll("button")).find(
      (b) => b.textContent === "Save Order",
    )!;
    act(() => {
      saveOrderBtn.click();
    });
    await flushAsync();
    const reorderCall = calls.find((c) => c.url === "/api/v1/sets/10/reorder")!;
    expect(reorderCall.csrf).toBe("csrf-test-token");
    expect(reorderCall.body).toEqual({ file_ids: ["102", "101"] });

    const splitCheckbox = root.querySelector(
      'input[aria-label="Split select alpine_01.jpg"]',
    ) as HTMLInputElement;
    act(() => {
      splitCheckbox.click();
    });
    const splitBtn = Array.from(root.querySelectorAll("button")).find(
      (b) => b.textContent === "Split Selected",
    )!;
    act(() => {
      splitBtn.click();
    });
    await flushAsync();
    const splitCall = calls.find((c) => c.url === "/api/v1/sets/10/split")!;
    expect(splitCall.csrf).toBe("csrf-test-token");
    expect(splitCall.body).toEqual({ file_ids: ["101"], title: undefined });

    const rejectBtn = Array.from(root.querySelectorAll("button")).find(
      (b) => b.textContent === "Reject",
    )!;
    act(() => {
      rejectBtn.click();
    });
    await flushAsync();
    expect(calls.some((c) => c.url.endsWith("/reject-member"))).toBe(true);
  });

  it("loads thumbnails lazily, replaces failed images, and closes the full preview on Escape", async () => {
    const { root } = await setupWorkspace();
    // jsdom lacks the native dialog methods used by browsers for modal focus.
    const prototype = HTMLDialogElement.prototype;
    if (!prototype.showModal) {
      prototype.showModal = function () { this.open = true; };
      prototype.close = function () { this.open = false; };
      onTestFinished(() => {
        Reflect.deleteProperty(prototype, "showModal");
        Reflect.deleteProperty(prototype, "close");
      });
    }
    const card = root.querySelector("article")!;
    const image = card.querySelector("img")!;
    expect(image.getAttribute("src")).toBe("/api/v1/media/101/thumbnail?edge=256");
    expect(image.getAttribute("loading")).toBe("lazy");
    act(() => image.dispatchEvent(new Event("error")));
    expect(card.querySelector("img")).toBeNull();
    expect(card.textContent).toContain("Thumbnail unavailable");
    act(() => button(card, "Preview").click());
    const dialog = root.querySelector('[role="dialog"][aria-modal="true"]')!;
    expect(dialog.hasAttribute("open")).toBe(true);
    expect(dialog.querySelector("img")?.getAttribute("src")).toBe("/api/v1/media/101");
    act(() => document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" })));
    expect(root.querySelector('[role="dialog"]')).toBeNull();
  });

  it("queues file and manifest downloads with CSRF", async () => {
    const { root, calls } = await setupWorkspace();
    act(() => button(root, "Download").click());
    await flushAsync();
    act(() => root.querySelector<HTMLInputElement>('input[aria-label="Select file alpine_01.jpg"]')!.click());
    act(() => button(root, "Freeze Selection Manifest").click());
    await flushAsync();
    act(() => button(root, "Queue Manifest Downloads").click());
    await flushAsync();
    expect(calls.filter((c) => c.url === "/api/v1/downloads" && c.method === "POST")
      .map(({ csrf, body }) => ({ csrf, body }))).toEqual([
        { csrf: "csrf-test-token", body: { file_id: "101" } },
        { csrf: "csrf-test-token", body: { manifest_id: "55" } },
      ]);
  });

  it("purges the cache with CSRF and displays the returned usage", async () => {
    const { root, calls } = await setupWorkspace();
    expect(root.textContent).toContain("Payload: 2 / 10 MB");
    act(() => button(root, "Purge Cache").click());
    await flushAsync();
    expect(calls).toContainEqual(expect.objectContaining({
      method: "POST", url: "/api/v1/cache/purge", csrf: "csrf-test-token",
    }));
    expect(root.textContent).toContain("Payload: 0 / 10 MB");
    expect(root.textContent).toContain("Thumbnails: 0 / 1 MB");
    expect(root.querySelector('[role="status"]')?.textContent).toContain("Cache purged");
  });

  it("recovers cleanly to page 1 with no error when hiding a file from page 2 triggers 409 stale_revision", async () => {
    let recoveredPageRequests = 0;
    let policyGen = 1;
    vi.stubGlobal(
      "fetch",
      vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        const url = String(input);
        if (url === "/api/v1/auth/status") return Response.json({ authenticated: true, mode: "loopback" });
        const body = init?.body ? JSON.parse(String(init.body)) : undefined;
        const auxiliary = downloadInspectorResponse(url);
        if (auxiliary) return auxiliary;
        if (url === "/api/v1/groups") {
          return new Response(JSON.stringify({ groups: [] }), { status: 200 });
        }
        if (url === "/api/v1/providers") {
          return new Response(JSON.stringify({ providers: [] }), { status: 200 });
        }
        if (url === "/api/v1/jobs") {
          return new Response(JSON.stringify({ jobs: [] }), { status: 200 });
        }
        if (url === "/api/v1/files/hidden") {
          return new Response(JSON.stringify({ files: [] }), { status: 200 });
        }
        if (url === "/api/v1/files/202/hide") {
          policyGen += 1;
          return new Response(
            JSON.stringify({ file_id: "202", hidden: true, policy_generation: policyGen }),
            { status: 200 },
          );
        }
        if (url === "/api/v1/query") {
          const cursor = body.cursor as string | null;
          if (cursor === null && policyGen > 1) recoveredPageRequests++;
          if (cursor === "3:1:1") {
            if (policyGen !== 1) {
              return new Response(
                JSON.stringify({ error: "stale_revision", message: "stale snapshot" }),
                { status: 409 },
              );
            }
            return new Response(
              JSON.stringify({
                meta: { semantic_version: 1, catalog_revision: 3, policy_generation: 1 },
                total_distinct: 2,
                next_cursor: null,
                items: [
                  {
                    file_id: "202",
                    content_type: "photos",
                    display_filename: "page2_photo.jpg",
                    extension: "jpg",
                    normalized_sender: "alice@example.test",
                    normalized_subject: "page2",
                    post_date_utc: 1700000001,
                    known_bytes: 100,
                    completeness: "unknown",
                    availability: "unknown",
                  },
                ],
                hierarchy: [],
              }),
              { status: 200 },
            );
          }
          return new Response(
            JSON.stringify({
              meta: { semantic_version: 1, catalog_revision: 3, policy_generation: policyGen },
              total_distinct: policyGen === 1 ? 2 : 1,
              next_cursor: policyGen === 1 ? "3:1:1" : null,
              items: [
                {
                  file_id: "201",
                  content_type: "photos",
                  display_filename: "page1_photo.jpg",
                  extension: "jpg",
                  normalized_sender: "alice@example.test",
                  normalized_subject: "page1",
                  post_date_utc: 1700000000,
                  known_bytes: 100,
                  completeness: "unknown",
                  availability: "unknown",
                },
              ],
              hierarchy: [],
            }),
            { status: 200 },
          );
        }
        return new Response("{}", { status: 200 });
      }),
    );

    const client = new ApiClient({ csrfToken: "csrf-test" });
    const root = mountApp(client);
    await flushAsync();
    expect(root.textContent).toContain("page1_photo.jpg");

    const nextBtn = Array.from(root.querySelectorAll("button")).find(
      (b) => b.textContent === "Next Page",
    )!;
    act(() => {
      nextBtn.click();
    });
    await flushAsync();
    expect(root.textContent).toContain("page2_photo.jpg");

    // Hide file on page 2 -> re-query with stale cursor gets 409 and reloads page 1 cleanly.
    const hideBtn = Array.from(root.querySelectorAll("button")).find(
      (b) => b.textContent === "Hide",
    )!;
    act(() => {
      hideBtn.click();
    });
    await flushAsync();

    expect(root.textContent).toContain("page1_photo.jpg");
    const statusText = root.querySelector('[role="status"]')?.textContent ?? "";
    expect(statusText).not.toContain("Error:");
    expect(statusText).toContain("Catalog updated; reloaded page 1");
    expect(recoveredPageRequests).toBe(1);
  });
});

// ---------------------------------------------------------------------------
// Phase 5: themes, workflow views, NZB/archives, policies, storage, preview modal
// ---------------------------------------------------------------------------

const META = { semantic_version: 1, catalog_revision: 9, policy_generation: 2 };

function fileRow(fileId: string, name: string, contentType = "photos") {
  return {
    file_id: fileId,
    content_type: contentType,
    display_filename: name,
    extension: name.split(".").pop() ?? null,
    normalized_sender: "bob@example.test",
    normalized_subject: name,
    post_date_utc: 1700000000,
    known_bytes: 2048,
    completeness: "structurally_complete",
    availability: "available",
  };
}

const ARCHIVE_ENTRY = {
  entry_id: 1,
  file_id: "401",
  format: "rar",
  member_path: "docs/readme.txt",
  uncompressed_bytes: 1500,
  compressed_bytes: 700,
  encrypted: false,
  observed_at_utc: 1700000000,
};

type Call = { method: string; url: string; csrf?: string; body?: unknown };

async function setupPhase5Workspace() {
  const calls: Call[] = [];
  let nextId = 100;
  const savedSearches: Record<string, unknown>[] = [
    {
      search_id: 1,
      name: "Holiday videos",
      query_ast_json: JSON.stringify({ ...buildDefaultQueryAst("videos"), page_size: 50 }),
      presentation: "details",
      created_at_utc: 1700000000,
      updated_at_utc: 1700000000,
    },
  ];
  const bookmarks: Record<string, unknown>[] = [];
  const scopes = [
    {
      scope_id: 5,
      name: "New alpine",
      query_ast_json: JSON.stringify(buildDefaultQueryAst("photos")),
      last_reviewed_revision: 3,
      new_since_reviewed_count: 3,
      created_at_utc: 1700000000,
      updated_at_utc: 1700000000,
    },
  ];
  const rules: Record<string, unknown>[] = [];
  const exceptions: Record<string, unknown>[] = [];
  const switches = [
    { switch_key: "offline_mode", enabled: false, updated_at_utc: 1 },
    { switch_key: "pause_all", enabled: false, updated_at_utc: 1 },
    { switch_key: "auto_backup", enabled: false, updated_at_utc: 1 },
  ];
  const receipts: Record<string, unknown>[] = [];
  let profile = {
    profile_name: "balanced",
    effective_limits: { max_connections_per_provider: 8, prefetch_window: 4, batch_size: 500, max_concurrent_downloads: 2 },
    custom_limits: null,
  };

  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url === "/api/v1/auth/status") return Response.json({ authenticated: true, mode: "loopback" });
      const method = init?.method ?? "GET";
      const headers = (init?.headers ?? {}) as Record<string, string>;
      const body = init?.body ? JSON.parse(String(init.body)) : undefined;
      calls.push({ method, url, csrf: headers["X-CSRF-Token"], body });
      let m: RegExpMatchArray | null;

      if (url === "/api/v1/query") {
        const ast = body.ast as QueryAst;
        const items = ast.content_type === "archives"
          ? [fileRow("401", "bundle.rar", "archives")]
          : [fileRow("301", "p1.jpg"), fileRow("302", "p2.jpg"), fileRow("303", "p3.jpg")];
        return Response.json({ meta: META, total_distinct: items.length, next_cursor: null, items, hierarchy: [] });
      }
      if (url === "/api/v1/groups") return Response.json({ groups: [] });
      if (url === "/api/v1/providers") return Response.json({ providers: [] });
      if (url === "/api/v1/jobs") return Response.json({ jobs: [] });
      if (url === "/api/v1/files/hidden") return Response.json({ files: [] });
      if (url === "/api/v1/cache/stats") return Response.json(cacheStats);
      if (url === "/api/v1/downloads" && method === "GET") {
        return Response.json({
          local_copies: [{
            local_copy_id: "71", file_id: "301", managed_rel_path: "photos/p1.jpg", blake3_hex: "ab",
            byte_size: 2048, state: "verified", verified_at_utc: 1700000000,
          }],
          jobs: [],
        });
      }
      if (url === "/api/v1/downloads" && method === "POST") return Response.json({ jobs: [] }, { status: 201 });
      if (url === "/api/v1/downloads/71" && method === "DELETE") return new Response(null, { status: 204 });
      if ((m = url.match(/^\/api\/v1\/files\/(\d+)\/metadata$/)) && method === "DELETE") {
        return Response.json({ file_id: m[1], meta: META });
      }

      // Automation switches & settings.
      if (url === "/api/v1/automation/switches") return Response.json({ switches });
      if ((m = url.match(/^\/api\/v1\/automation\/switches\/(\w+)$/))) {
        const sw = switches.find((s) => s.switch_key === m![1])!;
        sw.enabled = body.enabled;
        return Response.json({ switch: sw });
      }
      if (url === "/api/v1/settings/profile" && method === "GET") return Response.json(profile);
      if (url === "/api/v1/settings/profile") {
        profile = {
          ...profile,
          profile_name: body.profile_name,
          effective_limits: { ...profile.effective_limits, max_concurrent_downloads: 6 },
        };
        return Response.json(profile);
      }
      if (url === "/api/v1/providers/stats") {
        return Response.json({
          providers: [{
            endpoint_id: "1", name: "Primary Feed", host: "news.example.test", port: 563, role: "primary",
            max_connections: 20, epoch_count: 2, location_count: 12345, unscanned_or_partial_ranges: 1,
            unresolved_ranges: 0, pruned_ranges: 4,
          }],
        });
      }
      if (url.startsWith("/api/v1/decision-evidence")) {
        return Response.json({
          events: [{
            event_id: 1, policy_version: 2, trigger: "resource_profile", scope_id: null,
            reason: "Switched to download profile", recorded_at_utc: 1700000000,
          }],
        });
      }

      // Saved searches, bookmarks, virtual scopes.
      if (url === "/api/v1/saved-searches" && method === "GET") return Response.json({ searches: savedSearches });
      if (url === "/api/v1/saved-searches") {
        const search = {
          search_id: nextId++, name: body.name, query_ast_json: JSON.stringify(body.query_ast),
          presentation: body.presentation, created_at_utc: 1, updated_at_utc: 1,
        };
        savedSearches.push(search);
        return Response.json({ search }, { status: 201 });
      }
      if ((m = url.match(/^\/api\/v1\/saved-searches\/(\d+)$/))) {
        savedSearches.splice(savedSearches.findIndex((s) => String(s.search_id) === m![1]), 1);
        return new Response(null, { status: 204 });
      }
      if (url === "/api/v1/bookmarks" && method === "GET") return Response.json({ bookmarks });
      if (url === "/api/v1/bookmarks") {
        const bookmark = { bookmark_id: nextId++, ...body, created_at_utc: 1 };
        bookmarks.push(bookmark);
        return Response.json({ bookmark }, { status: 201 });
      }
      if ((m = url.match(/^\/api\/v1\/bookmarks\/(\d+)$/))) {
        bookmarks.splice(bookmarks.findIndex((b) => String(b.bookmark_id) === m![1]), 1);
        return new Response(null, { status: 204 });
      }
      if (url === "/api/v1/virtual-scopes" && method === "GET") return Response.json({ scopes });
      if (url === "/api/v1/virtual-scopes") {
        const scope = {
          scope_id: nextId++, name: body.name, query_ast_json: JSON.stringify(body.query_ast),
          last_reviewed_revision: 9, new_since_reviewed_count: 0, created_at_utc: 1, updated_at_utc: 1,
        };
        scopes.push(scope);
        return Response.json({ scope }, { status: 201 });
      }
      if ((m = url.match(/^\/api\/v1\/virtual-scopes\/(\d+)\/mark-reviewed$/))) {
        const scope = scopes.find((s) => String(s.scope_id) === m![1])!;
        scope.new_since_reviewed_count = 0;
        scope.last_reviewed_revision = 9;
        return Response.json({ scope });
      }

      // NZB & archives.
      if (url === "/api/v1/nzb/preview") {
        return Response.json({
          file_count: 2, total_segments: 42, total_declared_bytes: 3_000_000, unknown_size_files: 1,
          existing_article_overlaps: 5,
          files: [
            { subject: "set [1/2]", filename: "nzb_photo.jpg", content_type: "photos", groups: ["alt.binaries.test"], declared_bytes: 3_000_000, segment_count: 40 },
            { subject: "set [2/2]", filename: null, content_type: "unidentified", groups: ["alt.binaries.test"], declared_bytes: null, segment_count: 2 },
          ],
        });
      }
      if (url === "/api/v1/nzb/import") return Response.json({ imported_files: 2, imported_articles: 42, meta: META });
      if (url === "/api/v1/nzb/export") return Response.json({ xml: "<nzb><file subject=\"p1\"/></nzb>", file_count: body.file_ids.length });
      if ((m = url.match(/^\/api\/v1\/jobs\/(\d+)\/supplemental-nzb$/))) {
        return Response.json({ job_id: m[1], added_segments: 7 });
      }
      if (url === "/api/v1/archives/401/entries") return Response.json({ file_id: "401", entries: [] });
      if (url === "/api/v1/archives/401/inspect") return Response.json({ file_id: "401", entries: [ARCHIVE_ENTRY] });

      // Policies.
      if (url === "/api/v1/policies" && method === "GET") return Response.json({ rules, exceptions });
      if (url === "/api/v1/policies") {
        const rule = {
          rule_id: nextId++, axis: body.axis, target_kind: body.target_kind,
          target_id: body.target_id === null ? null : Number(body.target_id),
          predicate_json: body.predicate_json, enabled: body.enabled, rule_revision: 1,
        };
        rules.push(rule);
        return Response.json({ rule, meta: META }, { status: 201 });
      }
      if ((m = url.match(/^\/api\/v1\/policies\/(\d+)\/toggle$/))) {
        const rule = rules.find((r) => String(r.rule_id) === m![1])!;
        rule.enabled = body.enabled;
        rule.rule_revision = (rule.rule_revision as number) + 1;
        return Response.json({ rule, meta: META });
      }
      if ((m = url.match(/^\/api\/v1\/policies\/(\d+)\/exceptions$/))) {
        const exception = {
          exception_id: nextId++, rule_id: Number(m[1]), target_kind: body.target_kind,
          target_id: Number(body.target_id), created_at_utc: 1,
        };
        exceptions.push(exception);
        return Response.json({ exception, meta: META }, { status: 201 });
      }

      // Storage & backups.
      if (url === "/api/v1/storage/diagnostics") {
        return Response.json({
          root_path: "D:/schmooze", root_uuid: "uuid-1", volume_total_bytes: 1_000_000_000_000,
          volume_free_bytes: 400_000_000_000, catalog_db_bytes: 5_000_000, catalog_wal_bytes: 123_000,
          catalog_shm_bytes: 32_768, downloads_bytes: 7_000_000, cache_dir_bytes: 2_000_000,
          media_memory_cache_bytes: 1_000, staging_bytes: 0, backups_bytes: 3_000_000, scratch_bytes: 0,
          logs_bytes: 10_000, sqlite_page_size: 4096, sqlite_page_count: 1220, sqlite_freelist_count: 3,
          dbstat_allocated_bytes: 4_900_000, article_count: 10_000, file_count: 300,
          estimated_bytes_per_article: 512,
        });
      }
      if (url === "/api/v1/storage/prune/plan") {
        return Response.json({ eligible_files: 12, eligible_articles: 340, affected_ranges: 3, skipped_protected_files: 2 });
      }
      if (url === "/api/v1/storage/prune/execute") {
        return Response.json({ deleted_files: 12, deleted_articles: 340, pruned_ranges: 3, meta: META });
      }
      if (url === "/api/v1/storage/maintenance") return Response.json({ freed_bytes: 4096, integrity_ok: true });
      if (url === "/api/v1/backups" && method === "GET") return Response.json({ receipts });
      if (url === "/api/v1/backups") {
        const receipt = {
          receipt_id: nextId++, tier: body.tier, rel_path: `backups/${body.tier}.bak`,
          blake3_hex: "0123456789abcdef0123", byte_size: 9000, schema_version: 4, created_at_utc: 1700000000,
        };
        receipts.push(receipt);
        return Response.json({ receipt }, { status: 201 });
      }
      if (url === "/api/v1/backups/restore-tier-a") return Response.json({ restored_rows: 17, meta: META });

      return Response.json({ meta: META });
    }),
  );

  const client = new ApiClient({ csrfToken: "csrf-p5" });
  const root = mountApp(client);
  await flushAsync();
  return { root, calls };
}

function stubDialog() {
  const prototype = HTMLDialogElement.prototype;
  if (!prototype.showModal) {
    prototype.showModal = function () { this.open = true; };
    prototype.close = function () { this.open = false; };
    onTestFinished(() => {
      Reflect.deleteProperty(prototype, "showModal");
      Reflect.deleteProperty(prototype, "close");
    });
  }
}

function byLabel<T extends Element = HTMLElement>(root: ParentNode, label: string): T {
  const match = root.querySelector<Element>(`[aria-label="${label}"]`);
  if (!match) throw new Error(`Missing element labelled: ${label}`);
  return match as T;
}

function setFieldValue(el: HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(el), "value")!.set!;
  act(() => {
    setter.call(el, value);
    el.dispatchEvent(new Event(el instanceof HTMLSelectElement ? "change" : "input", { bubbles: true }));
  });
}

async function openSection(root: HTMLElement, label: string): Promise<HTMLElement> {
  act(() => button(byLabel(root, "Workspace sections"), label).click());
  await flushAsync();
  return root.querySelector<HTMLElement>(`[role="region"][aria-label="${label}"]`) ?? root;
}

async function clickAndFlush(el: HTMLElement) {
  act(() => el.click());
  await flushAsync();
  await flushAsync();
}

function lastCall(calls: Call[], method: string, url: string): Call {
  const match = calls.filter((c) => c.method === method && c.url === url).pop();
  if (!match) throw new Error(`No ${method} ${url} call`);
  return match;
}

describe("Phase 5 theme catalog (PRD-011)", () => {
  afterEach(() => {
    document.documentElement.removeAttribute("style");
    for (const key of ["theme", "scheme", "density"]) delete document.documentElement.dataset[key];
  });

  it("ships exactly 30 unique WCAG 2.2 AA themes, 15 light and 15 dark", () => {
    expect(THEMES).toHaveLength(30);
    expect(new Set(THEMES.map((t) => t.id)).size).toBe(30);
    expect(new Set(THEMES.map((t) => t.name)).size).toBe(30);
    expect(THEMES.filter((t) => t.scheme === "light")).toHaveLength(15);
    expect(THEMES.filter((t) => t.scheme === "dark")).toHaveLength(15);

    const failures: string[] = [];
    for (const { id, tokens: t } of THEMES) {
      const pairs: [string, string, string][] = [
        ["text/bg", t.text, t.bg], ["text/surface", t.text, t.surface], ["text/surfaceAlt", t.text, t.surfaceAlt],
        ["muted/bg", t.muted, t.bg], ["muted/surface", t.muted, t.surface], ["muted/surfaceAlt", t.muted, t.surfaceAlt],
        ["accentText/accent", t.accentText, t.accent],
        ["danger/surface", t.danger, t.surface], ["danger/surfaceAlt", t.danger, t.surfaceAlt],
      ];
      for (const [name, fg, bg] of pairs) {
        const ratio = contrastRatio(fg, bg);
        if (ratio < 4.5) failures.push(`${id} ${name}=${ratio.toFixed(2)}`);
      }
    }
    expect(failures).toEqual([]);
  });

  it("applies CSS custom properties, scheme, and density attributes to the document", () => {
    const forest = THEMES.find((t) => t.id === "forest-ink")!;
    applyThemeToDocument("forest-ink", "compact");
    const root = document.documentElement;
    expect(root.style.getPropertyValue("--bg")).toBe(forest.tokens.bg);
    expect(root.style.getPropertyValue("--surface-alt")).toBe(forest.tokens.surfaceAlt);
    expect(root.style.getPropertyValue("--accent-text")).toBe(forest.tokens.accentText);
    expect(root.style.getPropertyValue("--danger")).toBe(forest.tokens.danger);
    expect(root.style.getPropertyValue("--density-pad")).toBe("0.2rem");
    expect(root.dataset.theme).toBe("forest-ink");
    expect(root.dataset.scheme).toBe("dark");
    expect(root.dataset.density).toBe("compact");

    applyThemeToDocument("paper-light", "spacious");
    expect(root.dataset.scheme).toBe("light");
    expect(root.dataset.density).toBe("spacious");
    expect(root.style.getPropertyValue("--density-pad")).toBe("0.6rem");
  });
});

describe("Phase 5 complete-product workspace", () => {
  afterEach(() => {
    vi.useRealTimers();
    window.localStorage.clear();
  });

  it("switches themes, density and resource profile, and drives Offline Mode / Pause All switches", async () => {
    const { root, calls } = await setupPhase5Workspace();
    const nav = byLabel(root, "Workspace sections");
    expect(nav.tagName).toBe("NAV");
    expect(button(nav, "Browse").getAttribute("aria-current")).toBe("page");

    const themeSelect = byLabel<HTMLSelectElement>(root, "Theme");
    expect(themeSelect.querySelectorAll("option")).toHaveLength(30);
    expect(Array.from(themeSelect.querySelectorAll("optgroup")).map((g) => g.label)).toEqual(["Light (15)", "Dark (15)"]);
    setFieldValue(themeSelect, "paper-light");
    expect(document.documentElement.dataset.theme).toBe("paper-light");
    expect(document.documentElement.dataset.scheme).toBe("light");
    expect(window.localStorage.getItem("schmoozenet.theme")).toBe("paper-light");

    const offline = button(root, "Offline Mode");
    expect(offline.getAttribute("aria-pressed")).toBe("false");
    await clickAndFlush(offline);
    expect(lastCall(calls, "POST", "/api/v1/automation/switches/offline_mode")).toMatchObject({
      csrf: "csrf-p5", body: { enabled: true, reason: "header_toggle" },
    });
    expect(offline.getAttribute("aria-pressed")).toBe("true");

    const pause = button(root, "Pause All");
    await clickAndFlush(pause);
    expect(lastCall(calls, "POST", "/api/v1/automation/switches/pause_all")).toMatchObject({
      csrf: "csrf-p5", body: { enabled: true, reason: "header_toggle" },
    });
    expect(pause.getAttribute("aria-pressed")).toBe("true");

    const settings = await openSection(root, "Settings & Activity");
    await flushAsync();
    expect(root.querySelector("main#main-results")?.closest("[hidden]")).not.toBeNull();
    expect(settings.querySelectorAll(".theme-swatch")).toHaveLength(30);
    act(() => button(settings, "Forest Ink").click());
    expect(document.documentElement.dataset.theme).toBe("forest-ink");
    expect(themeSelect.value).toBe("forest-ink");
    setFieldValue(byLabel<HTMLSelectElement>(settings, "Density"), "compact");
    expect(document.documentElement.dataset.density).toBe("compact");

    expect(settings.textContent).toContain("Primary Feed");
    expect(settings.textContent).toContain("Switched to download profile");
    setFieldValue(byLabel<HTMLSelectElement>(settings, "Resource profile"), "download");
    await flushAsync();
    await flushAsync();
    expect(lastCall(calls, "POST", "/api/v1/settings/profile")).toMatchObject({
      csrf: "csrf-p5", body: { profile_name: "download", custom_limits: null },
    });
    expect(byLabel(settings, "Effective limits").textContent).toContain("Concurrent downloads6");

    // Automation panel reflects the header toggles and can flip other switches.
    const autoBackup = Array.from(settings.querySelectorAll("label")).find((l) => l.textContent === "Auto Backup")!;
    await clickAndFlush(autoBackup.querySelector("input")!);
    expect(lastCall(calls, "POST", "/api/v1/automation/switches/auto_backup").body).toEqual({
      enabled: true, reason: "settings_panel",
    });
  });

  it("saves, loads and deletes searches, manages bookmarks, and marks virtual scopes reviewed", async () => {
    stubDialog();
    const { root, calls } = await setupPhase5Workspace();

    // Bookmark a file card from Browse.
    const card = root.querySelector("article")!;
    await clickAndFlush(button(card, "Bookmark"));
    expect(lastCall(calls, "POST", "/api/v1/bookmarks")).toMatchObject({
      csrf: "csrf-p5", body: { target_kind: "file", target_id: "301", label: "p1.jpg", note: null },
    });

    let view = await openSection(root, "Saved & Scopes");
    await flushAsync();
    setFieldValue(byLabel<HTMLInputElement>(view, "Saved search name"), "My photos");
    await clickAndFlush(button(view, "Save Current Search"));
    const saveCall = lastCall(calls, "POST", "/api/v1/saved-searches");
    expect(saveCall.csrf).toBe("csrf-p5");
    expect(saveCall.body).toMatchObject({ name: "My photos", presentation: "grid", query_ast: { content_type: "photos", semantic_version: 1 } });
    expect(view.textContent).toContain("My photos");

    await clickAndFlush(byLabel(view, "Delete saved search My photos"));
    expect(calls.some((c) => c.method === "DELETE" && /\/api\/v1\/saved-searches\/\d+$/.test(c.url) && c.csrf === "csrf-p5")).toBe(true);
    expect(view.querySelector('[aria-label="Load saved search My photos"]')).toBeNull();

    // Virtual scope review badge.
    expect(view.textContent).toContain("3 new");
    await clickAndFlush(button(view, "Mark Reviewed"));
    expect(lastCall(calls, "POST", "/api/v1/virtual-scopes/5/mark-reviewed").csrf).toBe("csrf-p5");
    expect(view.textContent).not.toContain("3 new");
    setFieldValue(byLabel<HTMLInputElement>(view, "Virtual scope name"), "Fresh photos");
    await clickAndFlush(button(view, "Create Scope from Current Query"));
    expect(lastCall(calls, "POST", "/api/v1/virtual-scopes").body).toMatchObject({
      name: "Fresh photos", query_ast: { content_type: "photos" },
    });

    // Load a saved search: returns to Browse with the stored AST and presentation.
    await clickAndFlush(byLabel(view, "Load saved search Holiday videos"));
    expect(button(byLabel(root, "Workspace sections"), "Browse").getAttribute("aria-current")).toBe("page");
    const loaded = lastCall(calls, "POST", "/api/v1/query").body as { ast: QueryAst };
    expect(loaded.ast.content_type).toBe("videos");
    expect(loaded.ast.page_size).toBe(50);
    expect(root.querySelector("#tab-videos")?.getAttribute("aria-selected")).toBe("true");
    expect(root.querySelector("table.data-table")).not.toBeNull();

    // Bookmarks list: jump opens the preview, delete removes.
    view = await openSection(root, "Saved & Scopes");
    await flushAsync();
    expect(view.textContent).toContain("p1.jpg");
    await clickAndFlush(byLabel(view, "Jump to bookmark p1.jpg"));
    expect(root.querySelector('[role="dialog"]')?.textContent).toContain("p1.jpg");
    act(() => document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" })));
    view = await openSection(root, "Saved & Scopes");
    await flushAsync();
    await clickAndFlush(byLabel(view, "Delete bookmark p1.jpg"));
    expect(calls.some((c) => c.method === "DELETE" && /\/api\/v1\/bookmarks\/\d+$/.test(c.url))).toBe(true);
    expect(view.textContent).toContain("No bookmarks");
  });

  it("previews, imports, exports and attaches NZBs, and lists archive members", async () => {
    stubDialog();
    const { root, calls } = await setupPhase5Workspace();

    // Select a file in Browse for export.
    act(() => root.querySelector<HTMLInputElement>('input[aria-label="Select file p1.jpg"]')!.click());

    const view = await openSection(root, "NZB & Archives");
    const fileInput = byLabel<HTMLInputElement>(view, "NZB file");
    expect(fileInput.getAttribute("accept")).toBe(".nzb");
    const nzbXml = "<nzb><file subject=\"set [1/2]\"/></nzb>";
    Object.defineProperty(fileInput, "files", { value: [new File([nzbXml], "set.nzb")], configurable: true });
    act(() => fileInput.dispatchEvent(new Event("change", { bubbles: true })));
    await flushAsync();
    await flushAsync();
    expect(byLabel<HTMLTextAreaElement>(view, "NZB XML").value).toBe(nzbXml);

    await clickAndFlush(button(view, "Preview NZB"));
    expect(lastCall(calls, "POST", "/api/v1/nzb/preview")).toMatchObject({ csrf: "csrf-p5", body: { xml: nzbXml } });
    expect(view.textContent).toContain("nzb_photo.jpg");
    expect(view.textContent).toContain("Segments42");

    setFieldValue(byLabel<HTMLInputElement>(view, "Target group (optional)"), "alt.binaries.test");
    await clickAndFlush(button(view, "Import NZB"));
    expect(lastCall(calls, "POST", "/api/v1/nzb/import").body).toEqual({ xml: nzbXml, group_name: "alt.binaries.test" });
    expect(view.textContent).toContain("Imported 2 file(s)");

    await clickAndFlush(button(view, "Export Selected NZB"));
    expect(lastCall(calls, "POST", "/api/v1/nzb/export").body).toEqual({ file_ids: ["301"] });
    expect(byLabel<HTMLTextAreaElement>(view, "Exported NZB").value).toContain("<nzb>");

    setFieldValue(byLabel<HTMLInputElement>(view, "Supplemental job ID"), "88");
    await clickAndFlush(button(view, "Attach Supplemental NZB"));
    expect(lastCall(calls, "POST", "/api/v1/jobs/88/supplemental-nzb").body).toEqual({ xml: nzbXml });

    setFieldValue(byLabel<HTMLInputElement>(view, "Archive file ID"), "401");
    await clickAndFlush(button(view, "List Members"));
    expect(calls.some((c) => c.method === "GET" && c.url === "/api/v1/archives/401/entries")).toBe(true);
    expect(lastCall(calls, "POST", "/api/v1/archives/401/inspect").csrf).toBe("csrf-p5");
    expect(byLabel(view, "Archive members").textContent).toContain("docs/readme.txt");

    // Inspect Archive inside the preview dialog for an archives file.
    await openSection(root, "Browse");
    await clickAndFlush(root.querySelector<HTMLButtonElement>("#tab-archives")!);
    act(() => button(root.querySelector("article")!, "Preview").click());
    const dialog = root.querySelector('[role="dialog"]')!;
    await clickAndFlush(button(dialog, "Inspect Archive"));
    expect(dialog.textContent).toContain("docs/readme.txt");
  });

  it("authors Hide/Block/Protect rules with exceptions and runs explicit Delete Local Copy / Purge Metadata", async () => {
    const { root, calls } = await setupPhase5Workspace();

    // Protect from a file card goes through the policy engine; Hide/Block stay on the file routes.
    await clickAndFlush(button(root.querySelector("article")!, "Protect"));
    expect(lastCall(calls, "POST", "/api/v1/policies")).toMatchObject({
      csrf: "csrf-p5", body: { axis: "protect", target_kind: "logical_file", target_id: "301", enabled: true },
    });

    // Delete Local Copy requires an explicit confirmation.
    const inspector = root.querySelector(".download-inspector") as HTMLElement;
    act(() => button(inspector, "Delete Local Copy").click());
    expect(calls.some((c) => c.method === "DELETE")).toBe(false);
    await clickAndFlush(button(inspector, "Confirm Delete Local Copy"));
    expect(lastCall(calls, "DELETE", "/api/v1/downloads/71").csrf).toBe("csrf-p5");

    act(() => button(inspector, "Purge Metadata").click());
    await clickAndFlush(button(inspector, "Confirm Purge Metadata"));
    expect(lastCall(calls, "DELETE", "/api/v1/files/301/metadata").csrf).toBe("csrf-p5");
    expect(root.querySelector('[role="status"]')?.textContent).toContain("Purged metadata for file 301");

    const view = await openSection(root, "Policies");
    const axis = byLabel(view, "Policy axis");
    for (const [label, kind, target, predicate] of [
      ["Hide", "sender", "", "{\"op\":\"contains\",\"field\":\"sender\",\"value\":\"spam\"}"],
      ["Block", "logical_file", "302", ""],
      ["Protect", "real_set", "10", ""],
    ] as const) {
      act(() => button(axis, label).click());
      expect(button(axis, label).getAttribute("aria-pressed")).toBe("true");
      setFieldValue(byLabel<HTMLSelectElement>(view, "Rule target kind"), kind);
      setFieldValue(byLabel<HTMLInputElement>(view, "Rule target ID"), target);
      setFieldValue(byLabel<HTMLTextAreaElement>(view, "Rule predicate JSON"), predicate);
      await clickAndFlush(button(view, "Create Rule"));
    }
    const created = calls.filter((c) => c.method === "POST" && c.url === "/api/v1/policies").slice(1).map((c) => c.body);
    expect(created).toEqual([
      { axis: "hide", target_kind: "sender", target_id: null, predicate_json: "{\"op\":\"contains\",\"field\":\"sender\",\"value\":\"spam\"}", enabled: true },
      { axis: "block", target_kind: "logical_file", target_id: "302", predicate_json: null, enabled: true },
      { axis: "protect", target_kind: "real_set", target_id: "10", predicate_json: null, enabled: true },
    ]);

    // Invalid predicate JSON is rejected client-side.
    setFieldValue(byLabel<HTMLTextAreaElement>(view, "Rule predicate JSON"), "{nope");
    const before = calls.length;
    act(() => button(view, "Create Rule").click());
    expect(calls.length).toBe(before);
    expect(view.textContent).toContain("predicate must be valid JSON");

    // Toggle the Hide rule (created second, after the card's Protect rule) and add an exception.
    const hideRuleId = 101; // The mock allocates ids from 100; the card's Protect rule took 100.
    await clickAndFlush(byLabel(view, `Rule ${hideRuleId} enabled`));
    expect(lastCall(calls, "POST", `/api/v1/policies/${hideRuleId}/toggle`).body).toEqual({ enabled: false });
    expect(byLabel(view, `Rule ${hideRuleId} enabled`).getAttribute("aria-pressed")).toBe("false");

    setFieldValue(byLabel<HTMLSelectElement>(view, `Exception target kind for rule ${hideRuleId}`), "logical_file");
    setFieldValue(byLabel<HTMLInputElement>(view, `Exception target ID for rule ${hideRuleId}`), "303");
    const ruleCard = byLabel(view, `Rule ${hideRuleId} enabled`).closest("li")!;
    await clickAndFlush(button(ruleCard, "Add Exception"));
    expect(lastCall(calls, "POST", `/api/v1/policies/${hideRuleId}/exceptions`)).toMatchObject({
      csrf: "csrf-p5", body: { target_kind: "logical_file", target_id: "303" },
    });
    expect(ruleCard.textContent).toContain("Except Logical File 303");
  });

  it("shows storage diagnostics, plans then executes prunes, runs maintenance, and manages Tier A/B backups", async () => {
    const { root, calls } = await setupPhase5Workspace();
    const view = await openSection(root, "Storage & Backups");
    await flushAsync();

    const diag = byLabel(view, "Storage diagnostics");
    expect(diag.textContent).toContain("Catalog WAL");
    expect(diag.textContent).toContain("123 KB");
    expect(diag.textContent).toContain("400 GB / 1 TB");
    expect(diag.textContent).toContain("Bytes per article512 B");

    expect(view.textContent).not.toContain("Execute Confirmed Prune");
    setFieldValue(byLabel<HTMLInputElement>(view, "Prune older than days"), "30");
    await clickAndFlush(button(view, "Plan Prune"));
    const planBody = lastCall(calls, "POST", "/api/v1/storage/prune/plan").body as { older_than_utc: number };
    expect(Math.abs(planBody.older_than_utc - (Math.floor(Date.now() / 1000) - 30 * 86_400))).toBeLessThan(5);
    expect(byLabel(view, "Prune plan").textContent).toContain("Skipped (protected)2");
    await clickAndFlush(button(view, "Execute Confirmed Prune"));
    expect(lastCall(calls, "POST", "/api/v1/storage/prune/execute")).toMatchObject({
      csrf: "csrf-p5", body: { older_than_utc: planBody.older_than_utc, group_id: null, confirmed: true },
    });
    expect(view.textContent).toContain("Deleted 12 file(s), 340 article(s), 3 range(s).");

    await clickAndFlush(button(view, "Run DB Maintenance"));
    expect(lastCall(calls, "POST", "/api/v1/storage/maintenance").csrf).toBe("csrf-p5");

    await clickAndFlush(button(view, "Create Tier A Backup (JSON)"));
    await clickAndFlush(button(view, "Create Tier B Backup (SQLite)"));
    expect(calls.filter((c) => c.method === "POST" && c.url === "/api/v1/backups").map((c) => c.body)).toEqual([
      { tier: "tier_a" }, { tier: "tier_b" },
    ]);
    const receipts = byLabel(view, "Backup receipts");
    expect(receipts.textContent).toContain("backups/tier_a.bak");
    expect(receipts.textContent).toContain("Tier B");

    const restore = byLabel<HTMLTextAreaElement>(view, "Tier A bundle JSON");
    setFieldValue(restore, "{not json");
    act(() => button(view, "Restore Tier A").click());
    expect(view.textContent).toContain("not valid JSON");
    const bundle = "{\"schema_version\":4,\"saved_searches\":[]}";
    setFieldValue(restore, bundle);
    act(() => button(view, "Restore Tier A").click());
    expect(calls.some((c) => c.url === "/api/v1/backups/restore-tier-a")).toBe(false);
    await clickAndFlush(button(view, "Confirm Restore Tier A"));
    expect(lastCall(calls, "POST", "/api/v1/backups/restore-tier-a")).toMatchObject({
      csrf: "csrf-p5", body: { bundle_json: bundle },
    });
    expect(view.textContent).toContain("Restored 17 row(s)");
  });

  it("steps the preview with keyboard and buttons, runs a pausable slideshow, and downloads current media", async () => {
    stubDialog();
    const { root, calls } = await setupPhase5Workspace();
    act(() => button(root.querySelector("article")!, "Preview").click());
    const dialog = () => root.querySelector('[role="dialog"]')!;
    const mediaSrc = () => dialog().querySelector("img")?.getAttribute("src");
    const key = (k: string) => act(() => document.dispatchEvent(new KeyboardEvent("keydown", { key: k })));
    expect(mediaSrc()).toBe("/api/v1/media/301");
    expect(dialog().textContent).toContain("1 / 3");

    key("ArrowRight");
    expect(mediaSrc()).toBe("/api/v1/media/302");
    key("ArrowLeft");
    expect(mediaSrc()).toBe("/api/v1/media/301");
    key("ArrowLeft");
    expect(mediaSrc()).toBe("/api/v1/media/301");
    act(() => byLabel<HTMLButtonElement>(dialog(), "Next file").click());
    expect(mediaSrc()).toBe("/api/v1/media/302");
    act(() => byLabel<HTMLButtonElement>(dialog(), "Previous file").click());
    expect(mediaSrc()).toBe("/api/v1/media/301");

    // Slideshow: off by default, advances on a timer, pauses on manual navigation.
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
    const slideshow = () => button(dialog(), "Slideshow");
    expect(slideshow().getAttribute("aria-pressed")).toBe("false");
    act(() => slideshow().click());
    expect(slideshow().getAttribute("aria-pressed")).toBe("true");
    act(() => vi.advanceTimersByTime(SLIDESHOW_INTERVAL_MS));
    expect(mediaSrc()).toBe("/api/v1/media/302");
    key("ArrowRight");
    expect(mediaSrc()).toBe("/api/v1/media/303");
    expect(slideshow().getAttribute("aria-pressed")).toBe("false");
    act(() => vi.advanceTimersByTime(SLIDESHOW_INTERVAL_MS * 2));
    expect(mediaSrc()).toBe("/api/v1/media/303");

    // End-of-set "Stop" halts at the last file; "Loop" wraps around.
    act(() => slideshow().click());
    act(() => vi.advanceTimersByTime(SLIDESHOW_INTERVAL_MS));
    expect(mediaSrc()).toBe("/api/v1/media/303");
    expect(slideshow().getAttribute("aria-pressed")).toBe("false");
    setFieldValue(byLabel<HTMLSelectElement>(dialog(), "End of set behavior"), "loop");
    act(() => slideshow().click());
    act(() => vi.advanceTimersByTime(SLIDESHOW_INTERVAL_MS));
    expect(mediaSrc()).toBe("/api/v1/media/301");
    expect(slideshow().getAttribute("aria-pressed")).toBe("true");
    vi.useRealTimers();

    await clickAndFlush(button(dialog(), "Download current media"));
    expect(lastCall(calls, "POST", "/api/v1/downloads")).toMatchObject({ csrf: "csrf-p5", body: { file_id: "301" } });
    expect(dialog()).not.toBeNull();

    act(() => button(dialog(), "Purge Metadata").click());
    expect(button(dialog(), "Confirm Purge Metadata")).toBeTruthy();

    key("Escape");
    expect(root.querySelector('[role="dialog"]')).toBeNull();
  });
});
type SessionRoute = (url: string, init: RequestInit) => Response | undefined;

function sessionServer(route: SessionRoute) {
  const fetchMock = vi.fn(async (url: string, init: RequestInit) => {
    const response = route(url, init);
    if (response) return response;
    const defaults: Record<string, unknown> = {
      "/api/v1/query": { meta: META, total_distinct: 0, items: [], hierarchy: [], next_cursor: null },
      "/api/v1/groups": { groups: [] }, "/api/v1/providers": { providers: [] },
      "/api/v1/jobs": { jobs: [] }, "/api/v1/downloads": { jobs: [], local_copies: [] },
      "/api/v1/cache/stats": cacheStats,
    };
    return Response.json(defaults[url] ?? {});
  });
  vi.stubGlobal("fetch", fetchMock);
  onTestFinished(() => vi.unstubAllGlobals());
  return fetchMock;
}

function input(scope: ParentNode, name: string) {
  return scope.querySelector<HTMLInputElement>(`input[name="${name}"]`)!;
}

describe("session lifecycle", () => {
  it("recovers from a failed status check without opening the workspace early", async () => {
    let ready = false;
    const fetchMock = sessionServer(url => {
      if (url.endsWith("/auth/status")) return ready
        ? Response.json({ authenticated: true, mode: "docker", csrf_token: "restored" })
        : new Response(null, { status: 503 });
    });
    const root = mountApp(new ApiClient());
    await flushAsync();
    expect(root.querySelector('[role="alert"]')?.textContent).toContain("503");
    expect(root.querySelector("form")).toBeNull();
    expect(fetchMock).toHaveBeenCalledTimes(1);
    ready = true;
    await clickAndFlush(button(root, "Retry Session Check"));
    expect(fetchMock.mock.calls.find(([url]) => url.endsWith("/query"))?.[1].headers).toMatchObject({ "X-CSRF-Token": "restored" });
  });

  it("loads the catalog for a legacy client without session methods", async () => {
    const fetchMock = sessionServer(() => undefined);
    const client = new ApiClient();
    Object.defineProperty(client, "getAuthStatus", { value: undefined });
    Object.defineProperty(client, "logout", { value: undefined });
    const root = mountApp(client);
    await flushAsync();
    expect(fetchMock.mock.calls.some(([url]) => url.endsWith("/query"))).toBe(true);
    expect(root.querySelector("header")?.textContent).not.toContain("Sign Out");
  });

  it("waits for Docker login, sends the session CSRF token, and signs out", async () => {
    const fetchMock = sessionServer(url => {
      if (url.endsWith("/auth/status")) return Response.json({ authenticated: false, mode: "docker" });
      if (url.endsWith("/login")) return Response.json({ csrf_token: "session-token" });
    });
    const client = new ApiClient();
    const root = mountApp(client);
    await flushAsync();
    expect(fetchMock.mock.calls.map(([url]) => url)).toEqual(["/api/v1/auth/status"]);
    setFieldValue(input(root, "secret"), " password ");
    await clickAndFlush(button(root, "Sign In"));
    const requests = fetchMock.mock.calls;
    expect(requests[1][1].body).toBe(JSON.stringify({ password: " password " }));
    const query = requests.find(([url]) => url.endsWith("/query"));
    expect(query?.[1]).toMatchObject({ credentials: "same-origin", headers: { "X-CSRF-Token": "session-token" } });
    const clear = vi.spyOn(client, "setCsrfToken");
    await clickAndFlush(button(root, "Sign Out"));
    expect(requests.at(-1)).toMatchObject(["/api/v1/auth/logout", { method: "POST", headers: { "X-CSRF-Token": "session-token" } }]);
    expect(clear).toHaveBeenCalledWith(null);
    expect(root.querySelector("input")?.autocomplete).toBe("current-password");
    expect(root.querySelector(".browse-view")).toBeNull();
  });

  it("consumes the bootstrap fragment once under StrictMode and preserves the query string", async () => {
    history.replaceState(null, "", "/?view=desktop#bootstrap=a%2Bb");
    onTestFinished(() => history.replaceState(null, "", "/"));
    const fetchMock = sessionServer((url, init) => {
      if (url.endsWith("/bootstrap")) {
        expect(location.hash).toBe("");
        expect(location.search).toBe("?view=desktop");
        expect(JSON.parse(String(init.body))).toEqual({ nonce: "a+b" });
        return Response.json({ csrf_token: "desktop-token" });
      }
    });
    container = document.createElement("div");
    document.body.appendChild(container);
    activeRoot = createRoot(container);
    await act(async () => activeRoot!.render(<StrictMode><App /></StrictMode>));
    expect(fetchMock.mock.calls.filter(([url]) => url.includes("/auth/")).map(([url]) => url)).toEqual(["/api/v1/auth/bootstrap"]);
    expect(fetchMock.mock.calls.find(([url]) => url.endsWith("/query"))?.[1].headers).toMatchObject({ "X-CSRF-Token": "desktop-token" });
  });

  it("shows restart guidance when the bootstrap nonce was already consumed", async () => {
    history.replaceState(null, "", "/#bootstrap=used");
    onTestFinished(() => history.replaceState(null, "", "/"));
    sessionServer(url => {
      if (url.endsWith("/bootstrap")) return Response.json({ error: "bootstrap_consumed" }, { status: 401 });
    });
    const root = mountApp(new ApiClient());
    await flushAsync();
    expect(root.querySelector('[role="alert"]')?.textContent).toBe(
      "This single-use bootstrap nonce has already been used. Restart schmooze-app to generate a new nonce in runtime/bootstrap.nonce."
    );
  });

  it("unlocks manually and clears a revoked session on a protected auxiliary request", async () => {
    const fetchMock = sessionServer(url => {
      if (url.endsWith("/status")) return Response.json({ mode: "loopback", authenticated: false });
      if (url.endsWith("/bootstrap")) return Response.json({ csrf_token: "manual-token" });
      if (url.endsWith("/providers")) return new Response(null, { status: 401 });
    });
    const client = new ApiClient();
    const csrf = vi.spyOn(client, "setCsrfToken");
    const root = mountApp(client);
    await flushAsync();
    expect(root.textContent).toContain("runtime/bootstrap.nonce");
    setFieldValue(input(root, "secret"), " manual ");
    await clickAndFlush(button(root, "Unlock Session"));
    expect(fetchMock.mock.calls[1][1].body).toBe(JSON.stringify({ nonce: "manual" }));
    expect(csrf).toHaveBeenCalledWith("manual-token");
    expect(csrf).toHaveBeenLastCalledWith(null);
    expect(root.querySelector('[role="alert"]')?.textContent).toContain("Session expired");
    expect(input(root, "secret").value).toBe("");
  });
});

describe("provider and newsgroup configuration", () => {
  it("manages write-only credentials, follows a group, queues its epoch, and handles both removal outcomes", async () => {
    const client = new ApiClient();
    let providers: ProviderDto[] = [];
    const fetchMock = sessionServer((url, init) => {
      if (url.endsWith("/auth/status")) return Response.json({ authenticated: true, mode: "docker", csrf_token: "active" });
      if (url.endsWith("/providers") && init.method === "GET") return Response.json({ providers });
      if ((url.endsWith("/providers") && init.method === "POST") || init.method === "PUT") {
        const { username, password, clear_credentials, ...data } = JSON.parse(String(init.body));
        providers = [{ ...data, endpoint_id: "5", credentials_locked: init.method === "POST", has_credentials: !clear_credentials }];
        return Response.json({ provider: providers[0], credentials_locked: providers[0].credentials_locked });
      }
      if (url.endsWith("/groups") && init.method === "POST") {
        return Response.json({ group: { group_name: "alt.test", group_id: "7", followed: true }, epoch_id: "8" });
      }
      if (init.method === "DELETE") {
        const inUse = providers[0].role !== "disabled";
        providers = inUse ? [{ ...providers[0], role: "disabled" }] : [];
        return Response.json({ status: inUse ? "disabled_in_use" : "deleted" });
      }
    });
    const root = mountApp(client);
    await flushAsync();
    const view = await openSection(root, "Settings & Activity");
    setFieldValue(input(view, "name"), "News");
    setFieldValue(input(view, "host"), "news.example.org");
    setFieldValue(input(view, "username"), "reader");
    setFieldValue(input(view, "password"), "secret");
    await clickAndFlush(button(view, "Add Provider"));
    const create = fetchMock.mock.calls.find(([url, init]) => url.endsWith("/providers") && init.method === "POST")!;
    expect(create[1].headers).toMatchObject({ "X-CSRF-Token": "active" });
    expect(JSON.parse(String(create[1].body))).toMatchObject({ port: 563, username: "reader", password: "secret" });
    expect(view.querySelector('[role="alert"]')?.textContent).toContain("re-enter");
    await clickAndFlush(button(view, "Edit"));
    expect(input(view, "password").value).toBe("");
    expect(input(view, "username").value).toBe("");
    await clickAndFlush(button(view, "Save Changes"));
    const update = fetchMock.mock.calls.find(([url, init]) => url.endsWith("/providers/5") && init.method === "PUT")!;
    expect(JSON.parse(String(update[1].body))).toEqual({ name: "News", host: "news.example.org", port: 563,
      tls_mode: "implicit_tls", role: "primary", max_connections: 4 });
    expect(view.textContent).toContain("Stored");
    await clickAndFlush(button(view, "Edit"));
    await clickAndFlush(view.querySelector<HTMLInputElement>('.provider-fields input[type="checkbox"]')!);
    await clickAndFlush(button(view, "Save Changes"));
    expect(view.textContent).toContain("None");
    setFieldValue(input(view, "group_name"), "alt.test");
    await clickAndFlush(button(view, "Add & Follow Group"));
    await clickAndFlush(button(view, "Crawl Now · alt.test"));
    const bodyFor = (path: string) => JSON.parse(String(fetchMock.mock.calls.find(([url, init]) =>
      url === path && init.method === "POST")![1].body));
    expect(bodyFor("/api/v1/groups")).toEqual({ endpoint_id: "5", group_name: "alt.test", followed: true });
    expect(bodyFor("/api/v1/jobs")).toEqual({ kind: "header_crawl", payload: { group_name: "alt.test", group_id: "7", epoch_id: "8" } });
    await clickAndFlush(button(view, "Remove / Disable"));
    expect(view.textContent).toContain("was disabled");
    await clickAndFlush(button(view, "Remove / Disable"));
    expect(view.textContent).toContain("Provider removed");
    expect(view.querySelector(".provider-table")).toBeNull();
  });
});
