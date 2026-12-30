import { noBackups, nothingToCompact, playbackSettings, thumbnailSettings, usenetSettings, workSchedule } from "./test-fixtures";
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
  vi.useRealTimers();
  window.localStorage.clear();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

async function flushAsync(): Promise<void> {
  await act(async () => {
    await new Promise((r) => setTimeout(r, 0));
  });
}

const cacheStats = {
  payload_entries: 1, payload_bytes: 2_000_000, payload_budget_bytes: 10_000_000,
  thumbnail_entries: 1, thumbnail_bytes: 500_000, thumbnail_budget_bytes: 1_000_000,
  thumbnail_disk_entries: 20, thumbnail_disk_bytes: 300_000, thumbnail_disk_budget_bytes: 500_000_000,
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
        return Response.json({ stats: { ...cacheStats, payload_bytes: 0, thumbnail_bytes: 0, thumbnail_disk_entries: 0, thumbnail_disk_bytes: 0 } });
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
      if (url === "/api/v1/query/facets") {
        return new Response(
          JSON.stringify({
            meta: { semantic_version: 1, catalog_revision: 3, policy_generation: 1 },
            facets: [
              {
                dimension: "sender",
                buckets: [
                  {
                    value: "alice@example.test",
                    label: "alice@example.test",
                    file_count: 2,
                    total_known_bytes: 2048,
                    predicate: { node: "leaf", value: { op: "eq", field: "sender", value: "alice@example.test" } },
                  },
                ],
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
  const match = Array.from(root.querySelectorAll("button")).find((b) => b.textContent?.trim() === label || b.getAttribute("aria-label") === label);
  if (!match) throw new Error(`Missing button: ${label}`);
  return match;
}

describe("BinDiggity browsing & grouping workspace", () => {
  it("switches projections/presentations, refines hierarchy branch without altering set_gate, creates manifests, and runs set corrections with CSRF", async () => {
    const { root, calls } = await setupWorkspace();

    // Accessibility landmarks, tabpanel link, & skip link.
    expect(root.querySelector("a.skip-link")?.getAttribute("href")).toBe("#main-results");
    const mainPanel = root.querySelector("main#main-results [role=tabpanel]");
    expect(mainPanel?.getAttribute("role")).toBe("tabpanel");
    expect(mainPanel?.getAttribute("aria-labelledby")).toBe("tab-photos");
    expect(root.querySelector('[role="tablist"]')).not.toBeNull();
    expect(root.querySelector('[role="status"][aria-live="polite"]')).not.toBeNull();
    const tabs = Array.from(root.querySelectorAll('[role="tab"]'));
    expect(tabs[0]?.getAttribute("aria-selected")).toBe("true");

    // Hidden Files section renders and Unhide calls /api/v1/files/199/unhide with CSRF.
    await openSection(root, "Rules", "Hidden files");
    expect(root.textContent).toContain("hidden_sample.jpg");
    const unhideBtn = Array.from(root.querySelectorAll("button")).find(
      (b) => b.textContent === "Show again",
    )!;
    act(() => {
      unhideBtn.click();
    });
    await flushAsync();
    const unhideCall = calls.find((c) => c.url === "/api/v1/files/199/unhide")!;
    expect(unhideCall.csrf).toBe("csrf-test-token");

    // Failed Hide error is surfaced cleanly in the live status region instead of swallowed.
    await openSection(root, "Discover");
    await clickAndFlush(byLabel(root, "Details for alpine_02.jpg"));
    await clickAndFlush(button(root, "Hide"));
    expect(byLabel(root, "Details and Set inspector").querySelector('[role="alert"]')?.textContent).toContain("simulated hide failure");

    await clickAndFlush(button(root, "Close details"));
    await clickAndFlush(button(root, "Counts"));
    const categories = root.querySelector<HTMLElement>('section[aria-label="Counts"]')!;
    setFieldValue(byLabel<HTMLSelectElement>(categories, "Category dimension"), "sender");
    await flushAsync();
    const bucketBtn = Array.from(categories.querySelectorAll(".facet-list button")).find((b) =>
      b.textContent?.includes("alice@example.test"),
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
      (b) => b.textContent === "Download…",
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
    expect(root.querySelector(".bulk-question")?.textContent).toContain("Download 1 file");

    // Switch Presentation to Details (table rendered) then Projection to Sets.
    await clickAndFlush(byLabel(root, "Details view"));
    expect(byLabel(root, "Details view").getAttribute("aria-pressed")).toBe("true");
    expect(root.querySelector("table.data-table")).not.toBeNull();

    setFieldValue(byLabel<HTMLSelectElement>(root, "Group by"), "sets");
    await flushAsync();

    // Inspect set 10 and invoke Lock Membership, Reject, Reorder, Split with CSRF.
    const inspectBtn = Array.from(root.querySelectorAll("button")).find(
      (b) => b.getAttribute("aria-label")?.startsWith("Inspect set "),
    )!;
    act(() => {
      inspectBtn.click();
    });
    await flushAsync();

    await disclose(root, "Name, tag and locks");
    const drawer = root.querySelector(".inspector-drawer")!;
    await clickAndFlush(drawer.querySelector<HTMLButtonElement>('[aria-label="Next file of the set"]')!);
    expect(drawer.querySelector(".slide-position")?.textContent).toBe("2 of 2");
    await clickAndFlush(drawer.querySelector<HTMLButtonElement>(".set-retrieval button")!);
    await clickAndFlush([...drawer.querySelectorAll("button")].find(b => b.textContent?.startsWith("Confirm "))!);
    expect(calls.filter(c => c.url === "/api/v1/selections").at(-1)?.body).toEqual({
      action_kind: "download_entire_set", file_ids: ["101", "102"],
    });
    expect(calls.filter(c => c.url === "/api/v1/downloads" && c.method === "POST").at(-1)?.body).toEqual({ manifest_id: "55" });
    const lockBtn = Array.from(root.querySelectorAll("button")).find(
      (b) => b.textContent === "Lock files",
    )!;
    act(() => {
      lockBtn.click();
    });
    await flushAsync();
    const lockCall = calls.find((c) => c.url === "/api/v1/sets/10/lock")!;
    expect(lockCall.csrf).toBe("csrf-test-token");

    await clickAndFlush(button(root.querySelector(".inspector-drawer")!, "Order"));
    await disclose(root, "Edit this set");
    const upButtons = Array.from(root.querySelectorAll("button")).filter(
      (b) => b.textContent === "Up",
    );
    act(() => {
      upButtons[1].click();
    });
    const saveOrderBtn = Array.from(root.querySelectorAll("button")).find(
      (b) => b.textContent === "Save order",
    )!;
    act(() => {
      saveOrderBtn.click();
    });
    await flushAsync();
    const reorderCall = calls.find((c) => c.url === "/api/v1/sets/10/reorder")!;
    expect(reorderCall.csrf).toBe("csrf-test-token");
    expect(reorderCall.body).toEqual({ file_ids: ["102", "101"] });

    const splitCheckbox = byLabel<HTMLInputElement>(root, "alpine_01.jpg");
    act(() => {
      splitCheckbox.click();
    });
    const splitBtn = Array.from(root.querySelectorAll("button")).find(
      (b) => b.textContent === "Move ticked files to a new set",
    )!;
    act(() => {
      splitBtn.click();
    });
    await flushAsync();
    expect(calls.some(c => c.url.endsWith("/split"))).toBe(false);
    await clickAndFlush(button(root, "Confirm Split set"));
    const splitCall = calls.find((c) => c.url === "/api/v1/sets/10/split")!;
    expect(splitCall.csrf).toBe("csrf-test-token");
    expect(splitCall.body).toEqual({ file_ids: ["101"], title: undefined });

    await clickAndFlush(button(root.querySelector(".inspector-drawer")!, "Order"));
    await disclose(root, "Edit this set");
    const rejectBtn = Array.from(root.querySelectorAll("button")).find(
      (b) => b.textContent === "Remove",
    )!;
    act(() => {
      rejectBtn.click();
    });
    await flushAsync();
    expect(calls.some(c => c.url.endsWith("/reject-member"))).toBe(false);
    await clickAndFlush(button(root, "Confirm Remove"));
    expect(lastCall(calls, "POST", "/api/v1/sets/11/reject-member").csrf).toBe("csrf-test-token");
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
    const image = card.querySelector("img.photo-thumbnail")!;
    expect(image.getAttribute("src")).toBe("/api/v1/media/101/thumbnail?edge=256&include_duration=false");
    expect(image.getAttribute("loading")).toBe("lazy");
    act(() => image.dispatchEvent(new Event("error")));
    expect(card.querySelector("img.photo-thumbnail")).toBeNull();
    expect(card.textContent).toContain("Thumbnail unavailable");
    act(() => card.click());
    const dialog = root.querySelector('[role="dialog"][aria-modal="true"]')!;
    expect(dialog.hasAttribute("open")).toBe(true);
    expect(dialog.querySelector("img")?.getAttribute("src")).toBe("/api/v1/media/101");
    act(() => document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" })));
    expect(root.querySelector('[role="dialog"]')).toBeNull();
  });

  it("queues file and manifest downloads with CSRF", async () => {
    const { root, calls } = await setupWorkspace();
    await clickAndFlush(byLabel(root, "Details for alpine_01.jpg"));
    act(() => button(root, "Download").click());
    await flushAsync();
    act(() => root.querySelector<HTMLInputElement>('input[aria-label="Select file alpine_01.jpg"]')!.click());
    act(() => button(root, "Download…").click());
    await flushAsync();
    act(() => button(root, "Start download").click());
    await flushAsync();
    expect(calls.filter((c) => c.url === "/api/v1/downloads" && c.method === "POST")
      .map(({ csrf, body }) => ({ csrf, body }))).toEqual([
        { csrf: "csrf-test-token", body: { file_id: "101" } },
        { csrf: "csrf-test-token", body: { manifest_id: "55" } },
      ]);
  });

  it("purges the cache with CSRF and displays the returned usage", async () => {
    const { root, calls } = await setupWorkspace();
    await openSection(root, "Downloads", "Cache");
    const rows = () => [...byLabel(root, "Cache statistics").querySelectorAll("tbody tr")].map(row =>
      [...row.children].map(cell => cell.textContent));
    expect(rows()[0]).toEqual(["Files in memory", "1", "2 MB", "10 MB"]);
    await clickAndFlush(button(root, "Empty cache"));
    expect(calls.some(c => c.url.endsWith("/cache/purge"))).toBe(false);
    await clickAndFlush(button(root, "Confirm Empty cache"));
    expect(calls).toContainEqual(expect.objectContaining({
      method: "POST", url: "/api/v1/cache/purge", csrf: "csrf-test-token",
    }));
    expect(rows()).toEqual([["Files in memory", "1", "0 B", "10 MB"],
      ["Thumbnails in memory", "1", "0 B", "1 MB"], ["Thumbnails on disk", "0", "0 B", "500 MB"]]);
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
      (b) => b.textContent === "Next page",
    )!;
    act(() => {
      nextBtn.click();
    });
    await flushAsync();
    expect(root.textContent).toContain("page2_photo.jpg");

    // Hide file on page 2 -> re-query with stale cursor gets 409 and reloads page 1 cleanly.
    await clickAndFlush(byLabel(root, "Details for page2_photo.jpg"));
    const hideBtn = Array.from(root.querySelectorAll("button")).find(
      (b) => b.textContent === "Hide",
    )!;
    act(() => {
      hideBtn.click();
    });
    await flushAsync();

    expect(root.textContent).toContain("page1_photo.jpg");
    const statusText = Array.from(root.querySelectorAll('[role="status"]'), el => el.textContent).join(" ");
    expect(statusText).not.toContain("Error:");
    expect(statusText).toContain("Catalog updated. Reloaded page 1.");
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

async function setupPhase5Workspace(providers: ProviderDto[] = []) {
  const calls: Call[] = [];
  let nextId = 100;
  let hidden = false;
  const job = {job_id: "88", kind: "header_crawl", state: "queued", attempts: 0, max_attempts: 3,
    progress_done: 0, progress_total: null, created_at_utc: 1, updated_at_utc: 1};
  const download = {...job, job_id: "89", kind: "file_download", state: "failed", payload_json: JSON.stringify({file_id: "301", dest_rel_path: "p1.jpg"})};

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
      counted_revision: 8,
      created_at_utc: 1700000000,
      updated_at_utc: 1700000000,
    },
  ];
  const rules: Record<string, unknown>[] = [{rule_id: 90, axis: "auto_delete", target_kind: "logical_file", target_id: 301, enabled: true, rule_revision: 1}];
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
        const items = ast.projection === "sets" ? ["10", "11"].map(set_id => ({
          set_id, content_type: "photos", title: "Set " + set_id, matching_count: 1, eligible_count: 1,
        })) : ast.content_type === "archives"
          ? [fileRow("401", "bundle.rar", "archives")]
          : [fileRow("301", "p1.jpg"), fileRow("302", "p2.jpg"), fileRow("303", "p3.jpg")].filter(f => !(hidden && f.file_id === "301"));
        return Response.json({ meta: META, total_distinct: items.length, next_cursor: null, items, hierarchy: [] });
      }
      if (url === "/api/v1/groups") return Response.json({ groups: [] });
      if (url === "/api/v1/providers") return Response.json({ providers });
      if (url === "/api/v1/settings/usenet-qol") return Response.json(method === "GET" ? usenetSettings : body);
      if (url === "/api/v1/jobs") return Response.json({jobs: [job, download]});
      if (url === "/api/v1/jobs/88/cancel") {
        job.state = "cancelled";
        return Response.json({changed: true, job});
      }
      if (url === "/api/v1/sets/merge") return Response.json({target_set_id: body.target_set_id, meta: META});
      if (url.startsWith("/api/v1/sets/10/members")) return Response.json({set_id: "10", members: []});
      if (url === "/api/v1/files/301/hide" || url === "/api/v1/files/301/unhide") {
        hidden = url.endsWith("/hide");
        return Response.json({file_id: "301", hidden});
      }
      if (url === "/api/v1/files/hidden") return Response.json({files: hidden ? [fileRow("301", "p1.jpg")] : []});
      if ((m = url.match(/^\/api\/v1\/files\/(30[1-3])$/))) return Response.json(fileRow(m[1], `p${m[1][2]}.jpg`));
      if (url === "/api/v1/cache/stats") return Response.json(cacheStats);
      if (url === "/api/v1/downloads" && method === "GET") {
        return Response.json({
          local_copies: [{
            local_copy_id: "71", file_id: "301", managed_rel_path: "photos/p1.jpg", blake3_hex: "ab",
            byte_size: 2048, state: "verified", verified_at_utc: 1700000000,
          }],
          jobs: [download],
        });
      }
      if (url === "/api/v1/downloads" && method === "POST") return Response.json({ jobs: [] }, { status: 201 });
      if (url === "/api/v1/downloads/local-copies/clear" && method === "POST") return Response.json({ cleared: 1 });
      if (url === "/api/v1/downloads/71" && method === "DELETE") return Response.json({ deleted: true });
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
      if (url === "/api/v1/automation/schedule") return Response.json(workSchedule);
      if (url === "/api/v1/settings/playback") return Response.json(playbackSettings);
      if (url === "/api/v1/settings/thumbnails") return Response.json(thumbnailSettings);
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
        const counted = calls.filter(call => call.url === url).length > 1;
        return Response.json({
          providers: [{
            endpoint_id: "1", name: "Primary Feed", host: "news.example.test", port: 563, role: "primary",
            max_connections: 20, epoch_count: 2, location_count: counted ? 12345 : null, unscanned_or_partial_ranges: 1,
            unresolved_ranges: 0, pruned_ranges: 4,
          }],
          counting: counted ? null : { done: 4399, total: 10000 },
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
      if (/^\/api\/v1\/jobs\/\d+\/supplemental-nzb\/preview$/.test(url)) {
        return Response.json({ file_id: "301", expected_parts: 3, missing_parts_before: 1, missing_parts_after: 0, unmatched_files: 0, needs_confirmation: false,
          matches: [{ subject: "set", evidence: "shared_articles", shared_articles: 2, new_parts: [3], alternative_parts: [], new_declared_bytes: 700_000 }] });
      }
      if ((m = url.match(/^\/api\/v1\/jobs\/(\d+)\/supplemental-nzb$/))) {
        return Response.json({ job_id: m[1], added_segments: 7 });
      }
      if (url === "/api/v1/files/401/passwords") return Response.json({ passwords: [], encrypted: false });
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
        for (const e of body.exceptions ?? []) exceptions.push({ exception_id: nextId++, rule_id: rule.rule_id, target_kind: e.target_kind, target_id: Number(e.target_id), created_at_utc: 1 });
        return Response.json({ rule, meta: META }, { status: 201 });
      }
      if ((m = url.match(/^\/api\/v1\/policies\/(\d+)$/)) && method === "DELETE") {
        const index = rules.findIndex((r) => String(r.rule_id) === m![1]);
        if (index >= 0) rules.splice(index, 1);
        return Response.json({ removed: index >= 0, meta: META });
      }
      if ((m = url.match(/^\/api\/v1\/policies\/(\d+)$/)) && method === "PUT") {
        const rule = rules.find((r) => String(r.rule_id) === m![1])!;
        Object.assign(rule, { axis: body.axis, target_kind: body.target_kind, predicate_json: body.predicate_json, enabled: body.enabled, rule_revision: body.rule_revision + 1 });
        for (let i = exceptions.length; i--;) if (exceptions[i].rule_id === rule.rule_id) exceptions.splice(i, 1);
        for (const e of body.exceptions) exceptions.push({ exception_id: nextId++, rule_id: rule.rule_id, target_kind: e.target_kind, target_id: Number(e.target_id), created_at_utc: 1 });
        return Response.json({ rule, meta: META });
      }
      if ((m = url.match(/^\/api\/v1\/policies\/(\d+)\/toggle$/))) {
        const rule = rules.find((r) => String(r.rule_id) === m![1])!;
        rule.enabled = body.enabled;
        rule.rule_revision = (rule.rule_revision as number) + 1;
        return Response.json({ rule, meta: META });
      }

      // Storage & backups.
      if (url === "/api/v1/storage/diagnostics") {
        return Response.json({
          root_path: "D:/bindiggity", root_uuid: "uuid-1", volume_total_bytes: 1_000_000_000_000,
          volume_free_bytes: 400_000_000_000, catalog_db_bytes: 5_000_000, catalog_wal_bytes: 123_000,
          catalog_shm_bytes: 32_768, downloads_bytes: 7_000_000, cache_dir_bytes: 2_000_000,
          media_memory_cache_bytes: 1_000, staging_bytes: 0, backups_bytes: 3_000_000, scratch_bytes: 0,
          logs_bytes: 10_000, sqlite_page_size: 4096, sqlite_page_count: 1220, sqlite_freelist_count: 3,
          dbstat_allocated_bytes: 4_900_000, article_count: 10_000, file_count: 300,
          estimated_bytes_per_article: 512,
        });
      }
      if (url === "/api/v1/storage/retention") return Response.json({ rules: [], hold: null });
      if (url === "/api/v1/storage/prune/plan") {
        return Response.json({ eligible_files: 12, eligible_articles: 340, affected_ranges: 3, skipped_protected_files: 2 });
      }
      if (url === "/api/v1/storage/prune/execute") {
        return Response.json({ deleted_files: 12, deleted_articles: 340, pruned_ranges: 3, meta: META });
      }
      if (url === "/api/v1/storage/maintenance") return Response.json({ freed_bytes: 4096, integrity_ok: true });
      if (url === "/api/v1/storage/compact") return Response.json(nothingToCompact);
      if (url === "/api/v1/backups" && method === "GET") return Response.json({ ...noBackups, receipts });
      if (url === "/api/v1/backups") {
        const receipt = {
          receipt_id: nextId++, tier: body.tier, rel_path: `backups/${body.tier}.bak`,
          blake3_hex: "0123456789abcdef0123", byte_size: 9000, schema_version: 4, created_at_utc: 1700000000,
          origin: "manual", file_present: true,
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

it("uses the saved archive collapse preference on the first catalog request", async () => {
  localStorage.setItem("bindiggity.browseView", JSON.stringify({ collapseArchives: true }));
  const { calls } = await setupPhase5Workspace();
  expect(calls.find(call => call.url === "/api/v1/query")?.body).toMatchObject({ collapse_archives: true });
});

it.each(["immediate", "background"])("offers the %s branch manifest with its original download folder", async mode => {
  localStorage.setItem("bindiggity.defaultViews", JSON.stringify({ photos: "threaded" }));
  let events!: EventTarget;
  vi.stubGlobal("EventSource", class extends EventTarget {
    constructor() { super(); events = this; }
    close() {}
  });
  const branch = { key: "group_name" as const, value: "alt.trip", set_id: null, label: "alt.trip", file_count: 100001,
    total_known_bytes: 0, unknown_size_count: 0, latest_post_date_utc: null, predicate: null };
  vi.spyOn(ApiClient.prototype, "queryThreadNodes").mockResolvedValue({ meta: META, kind: "branches", total_distinct: 1,
    branches: [branch], files: [], next_cursor: null });
  const work = { id: "89", kind: "build_selection" as const, label: "alt.trip", started_at_utc: 1700000000, state: "queued" as const,
    queue_position: 1, stopping: false, done: 0, total: null, result: null, error: null };
  const result = { manifest_id: "44", digest_hex: "abc", total_files: 2, alias_generation: 1, meta: META };
  const create = vi.spyOn(ApiClient.prototype, "createSelectionFromQuery").mockImplementation(async ({ query }) => {
    if (mode === "background") return { work };
    return query.ast.content_type === "photos" ? result : { ...result, total_files: 0 };
  });
  const grouped = vi.spyOn(ApiClient.prototype, "queryGrouped").mockImplementation(async ({ cursor }) => ({
    meta: META, total_distinct: 2, hierarchy: [], next_cursor: cursor ? null : "next",
    items: [{ ...fileRow(cursor ? "302" : "301", "trip.jpg"), content_type: "photos" as const }],
  }));
  const enqueue = vi.spyOn(ApiClient.prototype, "enqueueManifestDownload").mockResolvedValue({ jobs: [] });
  const { root } = await setupPhase5Workspace();
  if (mode === "immediate") await clickAndFlush(byLabel(root, "Include all file types"));
  await clickAndFlush(button(root, "More actions for alt.trip"));
  await clickAndFlush(button(document, "Download branch…"));
  expect(create.mock.calls.map(([payload]) => payload.query.ast.content_type)).toEqual(
    mode === "immediate" ? ["photos", "videos", "archives", "nzb", "unidentified"] : ["photos"]);
  expect(create).toHaveBeenCalledWith(expect.objectContaining({
    query: expect.objectContaining({ ast: expect.objectContaining({ content_type: "photos", projection: "files" }) }),
    options: expect.objectContaining({ within: [{ key: "group_name", value: "alt.trip", set_id: null }] }),
  }));
  if (mode === "background") {
    expect(root.querySelector('[aria-label="Download branch"]')).toBeNull();
    await openSection(root, "Jobs");
    await act(async () => {
      const data = JSON.stringify({ ...work, state: "done", result });
      events.dispatchEvent(new MessageEvent("work_updated", { data }));
      events.dispatchEvent(new MessageEvent("work_updated", { data }));
    });
  }
  expect(root.querySelectorAll('[aria-label="Download branch"]')).toHaveLength(1);
  expect(enqueue).not.toHaveBeenCalled();
  await clickAndFlush(button(root, "Start download"));
  expect(grouped.mock.calls.map(([request]) => request.cursor)).toEqual([null, "next"]);
  expect(enqueue).toHaveBeenCalledExactlyOnceWith("44", expect.objectContaining({
    starts: [{ at: 0, label: "alt.trip", files: ["301", "302"] }],
  }));
  expect(root.querySelector('[aria-label="Download branch"]')).toBeNull();
});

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
  const match = root.querySelector<Element>(`[aria-label="${label}"]`) ??
    [...root.querySelectorAll("label")].find(el => [...el.childNodes]
      .filter(node => node.nodeType === Node.TEXT_NODE).map(node => node.textContent).join("").trim() === label)?.control;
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

/** The text box inside a label that starts with these words. */
function fieldLabelled(root: ParentNode, words: string) {
  const label = [...root.querySelectorAll("label")].find(label => label.textContent!.trim().startsWith(words));
  if (!label) throw new Error(`No field ${words}`);
  return label.querySelector<HTMLTextAreaElement>("textarea")!;
}

const PAGE_TITLES: Record<string, string> = { Rules: "Rules & review" };

function pageTitle(root: ParentNode) {
  return root.querySelector("main .page-header h1")?.textContent;
}

async function openSection(root: HTMLElement, label: string, tab?: string): Promise<HTMLElement> {
  await clickAndFlush(byLabel(byLabel(root, "Workspace sections"), label));
  const main = root.querySelector("main")!;
  if (tab) await clickAndFlush(button(main, tab));
  expect(pageTitle(root)).toBe(PAGE_TITLES[label] ?? label);
  return main;
}

async function disclose(root: ParentNode, label: string) {
  const summary = [...root.querySelectorAll("summary")].find(el => el.textContent === label)!;
  if (!summary.parentElement!.hasAttribute("open")) await clickAndFlush(summary);
}

function keypress(key: string, target: EventTarget = document, options: KeyboardEventInit = {}) {
  act(() => { target.dispatchEvent(new KeyboardEvent("keydown", {key, bubbles: true, cancelable: true, ...options})); });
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

it("saves all four Usenet panels together and toggles the preset without another settings read", async () => {
  const id = "9007199254740993";
  const { root, calls } = await setupPhase5Workspace([{ endpoint_id: id, name: "News", role: "primary", host: "news.example",
    port: 563, max_connections: 8, tls_mode: "tls" }]);
  const url = "/api/v1/settings/usenet-qol";
  const main = await openSection(root, "Settings", "Providers");
  const toggle = (name: string) => clickAndFlush(byLabel<HTMLInputElement>(main, name));
  const field = (name: string, value: string) => setFieldValue(byLabel<HTMLInputElement>(main, name), value);
  await toggle("Use provider priority tiers");
  await toggle("Skip providers beyond their retention");
  field("Priority (0–99) for News", "100");
  await clickAndFlush(button(main, "Save provider settings"));
  expect(calls.some(c => c.method === "PUT" && c.url === url)).toBe(false);
  field("Priority (0–99) for News", "0");
  field("Max retention (days) for News", "999");
  await clickAndFlush(button(main, "Save provider settings"));
  await clickAndFlush(button(main, "Automation"));
  await toggle("Enable propagation delay");
  field("Minimum post age (minutes)", "0");
  field("Retry window (minutes)", "120");
  field("Retry delay (minutes)", "20");
  await toggle("Use PAR2 to restore scrambled filenames for non-archive files");
  await clickAndFlush(button(main, "Save automation settings"));
  await clickAndFlush(button(main, "Storage"));
  await toggle("Use custom free space limits");
  field("Pause downloads below (MiB)", "512");
  field("Pause crawls below (MiB)", "1024");
  await toggle("Use background I/O priority on Windows");
  await clickAndFlush(button(main, "Save storage settings"));
  await clickAndFlush(button(main, "Browsing"));
  for (const label of ["Enable clutter filter", "Hide tiny files", "Hide companion files", "Hide crosspost floods",
    "Warn about archive traps", "Warn about missing volumes in sets"]) await toggle(label);
  field("Maximum tiny file size (bytes)", "1024");
  field("Maximum crosspost groups", "6");
  field("Companion extensions", "sfv, nfo txt");
  field("Dangerous extensions", "exe, cmd");
  await clickAndFlush(button(main, "Save browsing settings"));
  expect(lastCall(calls, "PUT", url)).toMatchObject({ csrf: "csrf-p5", body: {
    provider_routing: { priority_tiers_enabled: false, retention_skip_enabled: false, overrides: { [id]: { priority: 0, max_retention_days: 999 } } },
    propagation_delay: { enabled: true, min_post_age_minutes: 0, retry_window_minutes: 120, retry_delay_minutes: 20 },
    par2_deobfuscation: { enabled: false },
    disk_and_io: { custom_free_space_enabled: true, min_free_download_mib: 512, min_free_crawl_mib: 1024, background_io_priority_enabled: false },
    volume_gap_detection: { enabled: false }, archive_trap_warnings: { enabled: false, dangerous_extensions: ["exe", "cmd"] },
    clutter_hygiene: { enabled: true, hide_tiny_files: true, tiny_file_max_bytes: 1024, hide_companion_junk: true,
      companion_extensions: ["sfv", "nfo", "txt"], hide_crosspost_floods: true, max_crosspost_groups: 6 },
  } });
  await openSection(root, "Discover");
  expect(lastCall(calls, "POST", "/api/v1/query").body).toMatchObject({ max_crosspost_groups: 6, ast: { member_selector: { node: "and" } } });
  expect(byLabel<HTMLInputElement>(root, "Clutter filter").checked).toBe(true);
  await clickAndFlush(byLabel(root, "Clutter filter"));
  expect(byLabel<HTMLInputElement>(root, "Clutter filter").checked).toBe(false);
  expect(calls.filter(c => c.method === "GET" && c.url === url)).toHaveLength(1);
  expect(calls.filter(c => c.method === "PUT" && c.url === url)).toHaveLength(4);
});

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

  it("applies two appearance changes in one batch and persists their combined values", async () => {
    const { root } = await setupPhase5Workspace();
    const settings = await openSection(root, "Settings");
    const density = byLabel<HTMLSelectElement>(settings, "Density");
    act(() => {
      button(settings, "Forest Ink").click();
      density.value = "compact";
      density.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(document.documentElement.dataset).toMatchObject({ palette: "forest-ink", density: "compact" });
    expect(window.localStorage.getItem("bindiggity.palette")).toBe("forest-ink");
    expect(window.localStorage.getItem("bindiggity.density")).toBe("compact");
  });

  it("switches themes, density and resource profile, and drives Offline mode / Pause all switches", async () => {
    const { root, calls } = await setupPhase5Workspace();
    const nav = byLabel(root, "Workspace sections");
    expect(nav.tagName).toBe("NAV");
    expect(button(nav, "Discover").getAttribute("aria-current")).toBe("page");

    await clickAndFlush(byLabel(root, "Local session"));
    const themeSelect = byLabel<HTMLSelectElement>(root, "Colors");
    expect(themeSelect.querySelectorAll("option")).toHaveLength(32);
    expect(Array.from(themeSelect.querySelectorAll("optgroup")).map((g) => g.label)).toEqual(["Light palettes", "Dark palettes"]);
    setFieldValue(themeSelect, "paper-light");
    expect(document.documentElement.dataset.theme).toBe("paper-light");
    expect(document.documentElement.dataset.scheme).toBe("light");
    expect(window.localStorage.getItem("bindiggity.theme")).toBe("paper-light");

    const offline = button(root, "Offline mode");
    expect(offline.getAttribute("aria-pressed")).toBe("false");
    await clickAndFlush(offline);
    expect(lastCall(calls, "POST", "/api/v1/automation/switches/offline_mode")).toMatchObject({
      csrf: "csrf-p5", body: { enabled: true, reason: "Workspace control" },
    });
    expect(offline.getAttribute("aria-pressed")).toBe("true");

    const pause = button(root, "Pause all");
    await clickAndFlush(pause);
    expect(lastCall(calls, "POST", "/api/v1/automation/switches/pause_all")).toMatchObject({
      csrf: "csrf-p5", body: { enabled: true, reason: "Workspace control" },
    });
    expect(pause.getAttribute("aria-pressed")).toBe("true");

    const settings = await openSection(root, "Settings");
    await flushAsync();
    expect(root.querySelector("main#main-results")?.closest("[hidden]")).toBeNull();
    expect(settings.querySelectorAll(".theme-swatch")).toHaveLength(30);
    act(() => button(settings, "Forest Ink").click());
    expect(document.documentElement.dataset.theme).toBe("forest-ink");
    expect(themeSelect.value).toBe("forest-ink");
    setFieldValue(byLabel<HTMLSelectElement>(settings, "Density"), "compact");
    expect(document.documentElement.dataset.density).toBe("compact");

    await clickAndFlush(button(settings, "Providers"));
    const contribution = () => [...byLabel(settings, "Provider contribution").querySelectorAll("tbody tr > *")].map(cell => cell.textContent);
    expect(contribution()).toEqual(["Primary Feed", "Counting, 43%", "1", "0", "4", "2"]);
    await clickAndFlush(byLabel<HTMLButtonElement>(settings, "Refresh activity"));
    expect(contribution()).toEqual(["Primary Feed", "12,345", "1", "0", "4", "2"]);
    await openSection(root, "Rules", "Decision history");
    expect(settings.textContent).toContain("Switched to download profile");
    await openSection(root, "Settings", "Automation");
    setFieldValue(byLabel<HTMLSelectElement>(settings, "Profile"), "download");
    await clickAndFlush(button(settings, "Apply profile"));
    await flushAsync();
    await flushAsync();
    expect(lastCall(calls, "POST", "/api/v1/settings/profile")).toMatchObject({
      csrf: "csrf-p5", body: { profile_name: "download", custom_limits: null },
    });
    expect(settings.querySelector("dl")?.textContent).toContain("Downloads at once6");

    const checkbox = byLabel<HTMLInputElement>(settings, "Offline mode");
    expect(checkbox.checked).toBe(true);
    await clickAndFlush(checkbox);
    expect(offline.getAttribute("aria-pressed")).toBe("false");
    expect(checkbox.checked).toBe(false);
    await clickAndFlush(pause);
    expect(lastCall(calls, "POST", "/api/v1/automation/switches/pause_all").body).toEqual({enabled: false, reason: "Workspace control"});
    expect(pause.getAttribute("aria-pressed")).toBe("false");
    await openSection(root, "Settings", "Storage");
    await flushAsync();
    await clickAndFlush(byLabel<HTMLInputElement>(settings, "Back up settings every day"));
    expect(lastCall(calls, "POST", "/api/v1/automation/switches/auto_backup").body).toEqual({
      enabled: true, reason: "Workspace control",
    });
  });

  it("saves, loads and deletes searches, manages bookmarks, and marks virtual scopes reviewed", async () => {
    stubDialog();
    const { root, calls } = await setupPhase5Workspace();

    // Bookmark a file card from Browse.
    await clickAndFlush(byLabel(root, "Details for p1.jpg"));
    await clickAndFlush(button(root, "Bookmark"));
    expect(lastCall(calls, "POST", "/api/v1/bookmarks")).toMatchObject({
      csrf: "csrf-p5", body: { target_kind: "file", target_id: "301", label: "p1.jpg", note: null },
    });

    let view = await openSection(root, "Saved views");
    await flushAsync();
    setFieldValue(byLabel<HTMLInputElement>(view, "Name"), "My photos");
    await clickAndFlush(button(view, "Save"));
    const saveCall = lastCall(calls, "POST", "/api/v1/saved-searches");
    expect(saveCall.csrf).toBe("csrf-p5");
    expect(saveCall.body).toMatchObject({ name: "My photos", presentation: "grid", query_ast: { content_type: "photos", semantic_version: 1 } });
    expect(view.textContent).toContain("My photos");

    await clickAndFlush(byLabel(view, "Delete saved search My photos"));
    await clickAndFlush(button(view, "Confirm Delete"));
    expect(calls.some((c) => c.method === "DELETE" && /\/api\/v1\/saved-searches\/\d+$/.test(c.url) && c.csrf === "csrf-p5")).toBe(true);
    expect(view.querySelector('[aria-label="Open saved search My photos"]')).toBeNull();

    // Virtual scope review badge.
    expect(view.textContent).toContain("3 new since you last looked");
    await clickAndFlush(button(view, "Mark reviewed"));
    expect(lastCall(calls, "POST", "/api/v1/virtual-scopes/5/mark-reviewed")).toMatchObject({ csrf: "csrf-p5", body: { up_to_revision: 8 } });
    expect(view.textContent).not.toContain("3 new since you last looked");
    setFieldValue(byLabel<HTMLInputElement>(view, "Name"), "Fresh photos");
    setFieldValue(byLabel<HTMLSelectElement>(view, "Save as"), "collection");
    await clickAndFlush(button(view, "Save"));
    expect(lastCall(calls, "POST", "/api/v1/virtual-scopes").body).toMatchObject({
      name: "Fresh photos", query_ast: { content_type: "photos" },
    });

    // Load a saved search: returns to Browse with the stored AST and presentation.
    await clickAndFlush(byLabel(view, "Open saved search Holiday videos"));
    expect(button(byLabel(root, "Workspace sections"), "Discover").getAttribute("aria-current")).toBe("page");
    const loaded = lastCall(calls, "POST", "/api/v1/query").body as { ast: QueryAst };
    expect(loaded.ast.content_type).toBe("videos");
    expect(loaded.ast.page_size).toBe(50);
    expect(root.querySelector("#tab-videos")?.getAttribute("aria-selected")).toBe("true");
    expect(root.querySelector("table.data-table")).not.toBeNull();
    // Its view is its own: videos still open as tiles.
    await clickAndFlush(root.querySelector<HTMLButtonElement>("#tab-photos")!);
    await clickAndFlush(root.querySelector<HTMLButtonElement>("#tab-videos")!);
    expect(root.querySelector("table.data-table")).toBeNull();

    // Bookmarks list: jump opens the preview, delete removes.
    view = await openSection(root, "Saved views");
    await flushAsync();
    expect(view.textContent).toContain("p1.jpg");
    await clickAndFlush(byLabel(view, "Open bookmark p1.jpg"));
    expect(root.querySelector('[role="dialog"]')?.textContent).toContain("p1.jpg");
    act(() => document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" })));
    view = await openSection(root, "Saved views");
    await flushAsync();
    await clickAndFlush(byLabel(view, "Delete bookmark p1.jpg"));
    await clickAndFlush(button(view, "Confirm Delete"));
    expect(calls.some((c) => c.method === "DELETE" && /\/api\/v1\/bookmarks\/\d+$/.test(c.url))).toBe(true);
    expect(view.textContent).toContain("No bookmarks");
  });

  it("previews, imports, exports and attaches NZBs, and lists archive members", async () => {
    stubDialog();
    const { root, calls } = await setupPhase5Workspace();

    // Select a file in Browse for export.
    act(() => root.querySelector<HTMLInputElement>('input[aria-label="Select file p1.jpg"]')!.click());

    const view = await openSection(root, "Downloads", "NZB");
    const fileInput = view.querySelector<HTMLInputElement>('.nzb-picker input[type="file"]')!;
    expect(fileInput.getAttribute("accept")).toBe(".nzb");
    expect(fileInput.multiple).toBe(true);
    const nzbXml = "<nzb><file subject=\"set [1/2]\"/></nzb>";
    Object.defineProperty(fileInput, "files", { value: [new File([nzbXml], "set.nzb")], configurable: true });
    act(() => fileInput.dispatchEvent(new Event("change", { bubbles: true })));
    await flushAsync();
    await flushAsync();
    expect(lastCall(calls, "POST", "/api/v1/nzb/preview")).toMatchObject({ csrf: "csrf-p5", body: { xml: nzbXml, file_name: "set.nzb" } });
    expect(view.textContent).toContain("2 files, at least 3 MB");
    expect(calls.some(c => c.url === "/api/v1/nzb/import")).toBe(false);
    const contents = view.querySelector<HTMLDetailsElement>(".nzb-details")!;
    await act(async () => { contents.open = true; contents.dispatchEvent(new Event("toggle")); });
    expect(view.textContent).toContain("nzb_photo.jpg");
    expect(view.textContent).toContain("Articles42");

    setFieldValue(byLabel<HTMLInputElement>(view, "Only this newsgroup (optional)"), "alt.binaries.test");
    await clickAndFlush(button(view, "Import NZB"));
    expect(lastCall(calls, "POST", "/api/v1/nzb/import").body).toEqual({ xml: nzbXml, group_name: "alt.binaries.test", file_name: "set.nzb" });
    expect(view.textContent).toContain("Imported 2 files, 42 articles.");

    await clickAndFlush(button(view, "Export selected files"));
    expect(lastCall(calls, "POST", "/api/v1/nzb/export").body).toEqual({ file_ids: ["301"] });
    expect(byLabel<HTMLTextAreaElement>(view, "Exported NZB").value).toContain("<nzb>");

    setFieldValue(byLabel<HTMLSelectElement>(view, "Download"), "89");
    await clickAndFlush(button(view, "Check this NZB"));
    expect(view.textContent).toContain("Adds 1 missing part (700 KB)");
    await clickAndFlush(button(view, "Add the missing parts"));
    expect(lastCall(calls, "POST", "/api/v1/jobs/89/supplemental-nzb").body).toEqual({ xml: nzbXml });

    // Inspect Archive inside the preview dialog for an archives file.
    await openSection(root, "Discover");
    await clickAndFlush(root.querySelector<HTMLButtonElement>("#tab-archives")!);
    // Archives open in the list view, and photos and videos as tiles.
    act(() => root.querySelector<HTMLElement>("table.data-table [data-result]")!.click());
    const dialog = root.querySelector('[role="dialog"]')!;
    await clickAndFlush(button(dialog, "Show contents"));
    expect(calls.some((c) => c.method === "GET" && c.url === "/api/v1/archives/401/entries")).toBe(true);
    expect(lastCall(calls, "POST", "/api/v1/archives/401/inspect").csrf).toBe("csrf-p5");
    expect(dialog.textContent).toContain("docs/readme.txt");
  });

  it("authors Hide/Block/Protect rules with exceptions and runs explicit Delete Local Copy / Purge Metadata", async () => {
    const { root, calls } = await setupPhase5Workspace();

    // Protect from a file card goes through the policy engine; Hide/Block stay on the file routes.
    await clickAndFlush(byLabel(root, "Details for p1.jpg"));
    await clickAndFlush(button(root, "Protect"));
    await clickAndFlush(button(root, "Create rule"));
    expect(lastCall(calls, "POST", "/api/v1/policies")).toMatchObject({
      csrf: "csrf-p5", body: { axis: "protect", target_kind: "logical_file", target_id: "301", enabled: true },
    });

    // Delete Local Copy requires an explicit confirmation.
    const inspector = await openSection(root, "Downloads", "Downloads");
    act(() => button(inspector, "Delete…").click());
    expect(calls.some((c) => c.method === "DELETE")).toBe(false);
    await clickAndFlush(button(inspector, "Confirm Delete file"));
    expect(lastCall(calls, "DELETE", "/api/v1/downloads/71").csrf).toBe("csrf-p5");

    await clickAndFlush(inspector.querySelector<HTMLButtonElement>('[aria-label^="Details of "]')!);
    act(() => button(inspector, "Remove from catalog").click());
    expect(calls.some(c => c.url.endsWith("/301/metadata"))).toBe(false);
    await clickAndFlush(button(inspector, "Confirm Remove"));
    expect(lastCall(calls, "DELETE", "/api/v1/files/301/metadata").csrf).toBe("csrf-p5");
    expect(root.textContent).toContain("from the catalog.");
    const view = await openSection(root, "Rules");
    const choose = async (axis: string) => { await act(async () => view.querySelector<HTMLInputElement>(`.rule-action input[value="${axis}"]`)!.click()); };
    const findFile = async (name: string) => {
      setFieldValue(byLabel<HTMLInputElement>(view, "File name"), name);
      await clickAndFlush(button(view, "Find"));
      await clickAndFlush(byLabel(view, "Files found").querySelector("button")!);
    };
    for (const [axis, part, field, value, summary, predicate] of [
      ["hide", "Sender", "Sender contains", "spam", "sender contains “spam”", {op: "contains", field: "sender", value: "spam"}],
      ["block", "Newsgroup", "Newsgroup is", "alt.test", "newsgroup is “alt.test”", {op: "eq", field: "group_name", value: "alt.test"}],
      ["block", "one file", null, "302", "p2.jpg", null],
    ] as const) {
      await clickAndFlush(button(view, "New rule"));
      await clickAndFlush(button(view, part));
      // A file is found by its name or number, then chosen.
      if (field) setFieldValue(byLabel<HTMLInputElement>(view, field), value); else await findFile(value);
      await choose(axis);
      expect(view.querySelector(".rule-preview")?.textContent).toContain(summary);
      await clickAndFlush(button(view, "Create rule"));
      expect(lastCall(calls, "POST", "/api/v1/policies")).toMatchObject({csrf: "csrf-p5", body: {
        axis, target_kind: predicate ? "predicate" : "logical_file", target_id: predicate ? null : value,
        enabled: true, predicate_json: predicate ? JSON.stringify({node: "leaf", value: predicate}) : null, exceptions: [],
      }});
    }

    const rule = byLabel(view, "Turn off rule 101").closest("li")!;
    await clickAndFlush(byLabel(rule, "Turn off rule 101"));
    expect(lastCall(calls, "POST", "/api/v1/policies/101/toggle").body).toEqual({enabled: false});
    await clickAndFlush(byLabel(rule, "Turn on rule 101"));
    expect(lastCall(calls, "POST", "/api/v1/policies/101/toggle").body).toEqual({enabled: true});
    // A rule and its exceptions are changed in one step.
    await clickAndFlush(byLabel(rule, "Edit rule 101"));
    await clickAndFlush(button(view, "Leave out a file"));
    await findFile("303");
    await clickAndFlush(button(view, "Save rule"));
    expect(lastCall(calls, "PUT", "/api/v1/policies/101")).toMatchObject({
      csrf: "csrf-p5", body: { rule_revision: 3, exceptions: [{ target_kind: "logical_file", target_id: "303" }] },
    });
    expect(byLabel(view, "Turn off rule 101").closest("li")!.textContent).toContain("Except p3.jpg");
    const autoDeleteRule = [...view.querySelectorAll(".rule-card")].find(el => el.textContent?.includes("Delete the download of"))!;
    // It does nothing by itself, so it can be cleared away but not changed.
    expect(autoDeleteRule.textContent).toContain("Read-only");
    expect(autoDeleteRule.textContent).not.toMatch(/Turn off|Edit/);
    await clickAndFlush(button(autoDeleteRule, "Delete"));
    await clickAndFlush(button(autoDeleteRule, "Confirm Delete"));
    expect(lastCall(calls, "DELETE", "/api/v1/policies/90").csrf).toBe("csrf-p5");
    expect([...view.querySelectorAll(".rule-card")].some(el => el.textContent?.includes("Delete the download of"))).toBe(false);
  });

  it("shows storage diagnostics, plans then executes prunes, runs maintenance, and manages backups", async () => {
    const { root, calls } = await setupPhase5Workspace();
    const view = await openSection(root, "Settings", "Storage");
    await flushAsync();

    const diag = byLabel(view, "Technical details");
    expect(diag.textContent).toContain("Catalog WAL");
    expect(diag.textContent).toContain("123 KB");
    expect(byLabel(view, "Space used").textContent).toContain("400 GB of 1 TB");
    expect(diag.textContent).toContain("Per article512 B");

    expect(view.textContent).not.toContain("Remove old posts?");
    setFieldValue(byLabel<HTMLInputElement>(view, "Older than (days)"), "30");
    await clickAndFlush(button(view, "Count old posts"));
    const planBody = lastCall(calls, "POST", "/api/v1/storage/prune/plan").body as { older_than_utc: number };
    expect(Math.abs(planBody.older_than_utc - (Math.floor(Date.now() / 1000) - 30 * 86_400))).toBeLessThan(5);
    expect(byLabel(view, "Posts to remove").textContent).toContain("Files kept because they are protected2");
    await clickAndFlush(button(view, "Remove old posts"));
    keypress("Escape");
    expect(calls.some(c => c.url.endsWith("/prune/execute"))).toBe(false);
    await clickAndFlush(button(view, "Remove old posts"));
    await clickAndFlush(button(view, "Confirm Remove old posts"));
    expect(lastCall(calls, "POST", "/api/v1/storage/prune/execute")).toMatchObject({
      csrf: "csrf-p5", body: { older_than_utc: planBody.older_than_utc, group_id: null, confirmed: true },
    });
    expect(view.textContent).toContain("Removed 12 files and 340 posts from the catalog.");

    await clickAndFlush(button(view, "Check the catalog now"));
    expect(lastCall(calls, "POST", "/api/v1/storage/maintenance").csrf).toBe("csrf-p5");

    await clickAndFlush(button(view, "Back up settings now"));
    await clickAndFlush(button(view, "Back up full catalog now"));
    expect(calls.filter((c) => c.method === "POST" && c.url === "/api/v1/backups").map((c) => c.body)).toEqual([
      { tier: "tier_a" }, { tier: "tier_b" },
    ]);
    const receipts = byLabel(view, "Backups");
    expect(receipts.textContent).toContain("tier_a.bak");
    expect(receipts.textContent).toContain("Full catalog backup");

    const restore = [...view.querySelectorAll("label")].find(l => l.textContent?.startsWith("Or paste its text"))!.control as HTMLTextAreaElement;
    setFieldValue(restore, "{not json");
    act(() => button(view, "Restore from file").click());
    expect(view.textContent).toContain("not valid JSON");
    const bundle = "{\"schema_version\":4,\"saved_searches\":[]}";
    setFieldValue(restore, bundle);
    act(() => button(view, "Restore from file").click());
    expect(calls.some((c) => c.url === "/api/v1/backups/restore-tier-a")).toBe(false);
    await clickAndFlush(button(view, "Cancel"));
    await clickAndFlush(button(view, "Restore from file"));
    setFieldValue(restore, bundle + " ");
    expect(view.textContent).not.toContain("Confirm Restore from file");
    expect(calls.some(c => c.url.endsWith("/restore-tier-a"))).toBe(false);
    setFieldValue(restore, bundle);
    await clickAndFlush(button(view, "Restore from file"));
    await clickAndFlush(button(view, "Confirm Restore from file"));
    expect(lastCall(calls, "POST", "/api/v1/backups/restore-tier-a")).toMatchObject({
      csrf: "csrf-p5", body: { bundle_json: bundle },
    });
    expect(view.textContent).toContain("Settings restored: 17 entries.");
  });

  it("steps the preview with keyboard and buttons, runs a pausable slideshow, and downloads current media", async () => {
    stubDialog();
    const { root, calls } = await setupPhase5Workspace();
    act(() => root.querySelector<HTMLImageElement>("article .photo-thumbnail")!.click());
    const dialog = () => root.querySelector('[role="dialog"]')!;
    const mediaSrc = () => dialog().querySelector("img")?.getAttribute("src");
    const key = (k: string) => keypress(k, dialog());
    expect(mediaSrc()).toBe("/api/v1/media/301");
    expect(dialog().textContent).toContain("1 of 3");

    key("ArrowRight");
    expect(mediaSrc()).toBe("/api/v1/media/302");
    key("ArrowLeft");
    expect(mediaSrc()).toBe("/api/v1/media/301");
    key("ArrowLeft");
    expect(mediaSrc()).toBe("/api/v1/media/301");
    act(() => button(dialog(), "Next").click());
    expect(mediaSrc()).toBe("/api/v1/media/302");
    act(() => button(dialog(), "Previous").click());
    expect(mediaSrc()).toBe("/api/v1/media/301");

    // Slideshow: off by default, advances on a timer, pauses on manual navigation.
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
    const slideshow = () => button(dialog(), "Start slideshow");
    expect(slideshow().disabled).toBe(false);
    act(() => slideshow().click());
    expect(button(dialog(), "Stop slideshow").disabled).toBe(false);
    act(() => vi.advanceTimersByTime(SLIDESHOW_INTERVAL_MS));
    expect(mediaSrc()).toBe("/api/v1/media/302");
    key("ArrowRight");
    expect(mediaSrc()).toBe("/api/v1/media/303");
    expect(slideshow().disabled).toBe(false);
    act(() => vi.advanceTimersByTime(SLIDESHOW_INTERVAL_MS * 2));
    expect(mediaSrc()).toBe("/api/v1/media/303");

    // End-of-set "Stop" halts at the last file; "Loop" wraps around.
    act(() => slideshow().click());
    act(() => vi.advanceTimersByTime(SLIDESHOW_INTERVAL_MS));
    expect(mediaSrc()).toBe("/api/v1/media/303");
    expect(slideshow().disabled).toBe(false);
    setFieldValue(byLabel<HTMLSelectElement>(dialog(), "At end"), "loop");
    act(() => slideshow().click());
    act(() => vi.advanceTimersByTime(SLIDESHOW_INTERVAL_MS));
    expect(mediaSrc()).toBe("/api/v1/media/301");
    expect(button(dialog(), "Stop slideshow").disabled).toBe(false);
    vi.useRealTimers();

    await clickAndFlush(button(dialog(), "Download current media"));
    expect(lastCall(calls, "POST", "/api/v1/downloads")).toMatchObject({ csrf: "csrf-p5", body: { file_id: "301" } });
    expect(dialog()).not.toBeNull();

    act(() => button(dialog(), "Remove from catalog").click());
    expect(button(dialog(), "Confirm Remove")).toBeTruthy();

    key("Escape");
    expect(dialog().textContent).not.toContain("Confirm Remove");
    key("Escape");
    expect(root.querySelector('[role="dialog"]')).toBeNull();
  });
});
describe("keyboard-first workspace", () => {
  it("opens the old queue link on Downloads and clears a saved copy with CSRF", async () => {
    const { root, calls } = await setupPhase5Workspace();
    await openSection(root, "Downloads", "Cache");
    const original = window.location.href;
    try {
      window.history.replaceState(null, "", "#queue");
      await act(async () => { window.dispatchEvent(new HashChangeEvent("hashchange")); });
      await flushAsync();
      expect(root.querySelector('[role="tab"][aria-selected="true"]')?.textContent).toBe("Downloads");
      await clickAndFlush(byLabel(root, "Clear photos/p1.jpg from the list"));
      expect(lastCall(calls, "POST", "/api/v1/downloads/local-copies/clear")).toMatchObject({
        csrf: "csrf-p5", body: { local_copy_ids: ["71"] },
      });
      expect(calls.some(call => call.method === "DELETE")).toBe(false);
    } finally {
      window.history.replaceState(null, "", original);
    }
  });

  it("navigates by Alt+number and palette, changes skins, and dismisses with Escape", async () => {
    stubDialog();
    const {root} = await setupPhase5Workspace();
    expect(root.querySelector(".footer-jobs")?.getAttribute("href")).toBe("#downloads");
    const operations = root.querySelectorAll("nav .rail-group")[1];
    expect([...operations.querySelectorAll("button")].map(button => button.getAttribute("aria-label")))
      .toEqual(["Groups", "Downloads", "Jobs"]);
    for (const [i, label] of ["Home", "Discover", "Saved views", "Groups", "Downloads", "Rules", "Settings"].entries()) {
      keypress(String(i + 1), document, {altKey: true});
      await flushAsync();
      expect(root.querySelector('nav [aria-current="page"]')?.getAttribute("aria-label")).toBe(label);
    }
    const palette = () => {
      keypress("k", document, {ctrlKey: true});
      return byLabel<HTMLInputElement>(root.querySelector("dialog[open]")!, "Search commands or files");
    };
    keypress("Escape", palette());
    expect(root.querySelector("dialog")).toBeNull();
    for (const command of ["Groups", "Futuristic skin"]) {
      const search = palette();
      setFieldValue(search, command);
      keypress("Enter", search);
      await flushAsync();
      expect(root.querySelector("dialog")).toBeNull();
      expect(pageTitle(root)).toBe("Groups");
    }
    expect(document.documentElement.dataset.skin).toBe("futuristic");
  });

  it("collapses the menu bar into icon menus in the top bar, with every function, and remembers it", async () => {
    stubDialog();
    const {root} = await setupPhase5Workspace();
    const top = () => root.querySelector<HTMLElement>(".top-bar .icon-menus");
    const controls = (area: Element) => new Set([...area.querySelectorAll("select, input")].map(control =>
      control.getAttribute("aria-label") ?? control.closest("label")?.textContent?.trim().split(/  |Any|All/)[0]));
    const bar = root.querySelector("main .page-bar")!;
    expect(top()).toBeNull();
    expect(bar.querySelector('[role="tablist"]')).toBeTruthy();
    const inBar = controls(bar);
    expect(inBar).toContain("Group by");
    await clickAndFlush(byLabel(root, "Collapse the menu bar"));
    expect(bar.querySelector("button, select")).toBeNull();
    expect(controls(top()!)).toEqual(inBar);
    for (const label of ["Content type", "View", "Filters", "Counts", "Grouping", "Save search", "Details", "Show the full menu bar"]) {
      expect(top()!.querySelector(`:scope > button[aria-label="${label}"]`), label).toBeTruthy();
    }
    expect(pageTitle(root)).toBe("Discover");
    await clickAndFlush(byLabel(top()!, "Details view"));
    expect(root.querySelector(".results-table")).toBeTruthy();
    expect(localStorage.getItem("bindiggity.menuBarCollapsed")).toBe("true");
    // Other pages have no menu bar to collapse, and the icons are gone there.
    await openSection(root, "Settings");
    expect(top()).toBeNull();
    keypress("t");
    await openSection(root, "Discover");
    expect(top()).toBeTruthy();
    keypress("t");
    expect(top()).toBeNull();
    expect(root.querySelector('main .page-bar [role="tablist"]')).toBeTruthy();
  });

  it("respects typing, AltGr and the single-character shortcut preference", async () => {
    stubDialog();
    const {root} = await setupPhase5Workspace();
    const shell = root.querySelector<HTMLElement>(".app-shell")!;
    const search = byLabel(root, "Search");
    keypress("[", search);
    expect(shell.dataset.railCollapsed).toBe("false");
    keypress("[");
    expect(shell.dataset.railCollapsed).toBe("true");
    keypress("i", search);
    expect(shell.dataset.inspectorOpen).toBe("false");
    keypress("i");
    expect(shell.dataset.inspectorOpen).toBe("true");
    keypress("i");
    expect(shell.dataset.inspectorOpen).toBe("false");
    for (const key of ["6", "k", "?"]) keypress(key, document, {altKey: true, ctrlKey: true});
    expect(root.querySelector("dialog")).toBeNull();
    expect(pageTitle(root)).toBe("Discover");
    await openSection(root, "Saved views");
    keypress("?", byLabel(root.querySelector("main:not([hidden])")!, "Name"));
    expect(root.querySelector("dialog")).toBeNull();
    keypress("?");
    const shortcuts = root.querySelector("dialog[open]")!;
    expect(shortcuts.querySelector("h2")?.textContent).toBe("Keyboard shortcuts");
    await clickAndFlush(byLabel(shortcuts, "Shortcuts of a single key, such as j or x"));
    keypress("Escape", shortcuts);
    keypress("?");
    keypress("[");
    expect(shell.dataset.railCollapsed).toBe("true");
    expect(root.querySelector("dialog")).toBeNull();
    keypress("2", document, {altKey: true});
    await flushAsync();
    expect(pageTitle(root)).toBe("Discover");
    keypress("i");
    expect(shell.dataset.inspectorOpen).toBe("false");
    const row = root.querySelector<HTMLElement>("[data-result]")!;
    act(() => row.focus());
    keypress("j", row);
    keypress("x", row);
    expect(document.activeElement).toBe(row);
    expect(row.querySelector("input")?.checked).toBe(false);
  });

  it("moves result focus, toggles selection, restores a cleared selection, and previews the focused file", async () => {
    stubDialog();
    const {root} = await setupPhase5Workspace();
    const [first, second, third] = root.querySelectorAll<HTMLElement>("[data-result]");
    act(() => first.focus());
    for (const [key, expected] of [["j", second], ["k", first], ["ArrowRight", second], ["ArrowLeft", first]] as const) {
      keypress(key, document.activeElement!);
      expect(document.activeElement).toBe(expected);
    }
    keypress(" ", first);
    keypress("j", first);
    keypress("x", second);
    const selected = () => [...root.querySelectorAll<HTMLInputElement>("[data-result] input:checked")].map(el => el.closest<HTMLElement>("[data-result]")!.dataset.result);
    expect(selected()).toEqual(["301", "302"]);
    keypress("Escape", second);
    expect(selected()).toEqual([]);
    await clickAndFlush(button(root, "Select them again"));
    expect(selected()).toEqual(["301", "302"]);
    expect(document.activeElement).toBe(second);
    keypress("ArrowRight", second);
    keypress("Enter", third);
    expect(root.querySelector("dialog[open] h2")?.textContent).toBe("p3.jpg");
    keypress("Escape");
  });

  it("selects with Ctrl, Shift and Ctrl+A, and goes to the first and last result", async () => {
    stubDialog();
    const {root} = await setupPhase5Workspace();
    const [first, second, third] = root.querySelectorAll<HTMLElement>("[data-result]");
    const selected = () => [...root.querySelectorAll<HTMLInputElement>("[data-result] input:checked")].map(el => el.closest<HTMLElement>("[data-result]")!.dataset.result);
    const click = (target: Element, init: MouseEventInit) => act(() => { target.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, ...init })); });
    click(first, { ctrlKey: true });
    expect(selected()).toEqual(["301"]);
    click(third.querySelector(".file-title")!, { shiftKey: true });
    expect(selected()).toEqual(["301", "302", "303"]);
    click(second, { metaKey: true });
    expect(selected()).toEqual(["301", "303"]);
    expect(root.querySelector("dialog")).toBeNull();
    keypress("Escape", second);
    act(() => second.focus());
    click(second.querySelector("input")!, {});
    click(first.querySelector("input")!, { shiftKey: true });
    expect(selected()).toEqual(["301", "302"]);
    keypress("Escape", second);
    keypress("a", byLabel(root, "Search"), { ctrlKey: true });
    expect(selected()).toEqual([]);
    keypress("a", second, { ctrlKey: true });
    expect(selected()).toEqual([...root.querySelectorAll<HTMLElement>("[data-result]")].map(el => el.dataset.result));
    keypress("End", second);
    expect(document.activeElement).toBe([...root.querySelectorAll("[data-result]")].at(-1));
    keypress("Home", document.activeElement!);
    expect(document.activeElement).toBe(first);
  });

  it("makes a filter of a search that names a field, and leaves the search box empty", async () => {
    const {root} = await setupPhase5Workspace();
    const search = byLabel<HTMLInputElement>(root, "Search");
    setFieldValue(search, "sender:poster"); act(() => search.form!.requestSubmit()); await flushAsync();
    expect(root.textContent).toContain("Sender contains poster");
    expect(search.value).toBe("");
    setFieldValue(search, "harbour view"); act(() => search.form!.requestSubmit()); await flushAsync();
    expect(root.textContent).toContain("“harbour view”");
    expect(root.textContent).toContain("Sender contains poster");
    expect(search.value).toBe("harbour view");
  });

  it("returns to the same place in the results, and starts another list at its top", async () => {
    const {root} = await setupPhase5Workspace();
    const main = root.querySelector<HTMLElement>("#main-results")!;
    const scroll = () => act(() => { main.scrollTop = 640; main.dispatchEvent(new Event("scroll")); });
    scroll();
    await openSection(root, "Settings");
    expect(main.scrollTop).toBe(0);
    await openSection(root, "Discover");
    expect(main.scrollTop).toBe(640);
    await clickAndFlush(root.querySelector("#tab-archives")!);
    expect(main.scrollTop).toBe(0);
  });
});

describe("reversible and confirmed workspace actions", () => {
  it("applies a disclosed filter to the wire query and removes its chip", async () => {
    const {root, calls} = await setupPhase5Workspace();
    const trigger = button(root, "Filters");
    await clickAndFlush(trigger);
    const filters = byLabel(root, "Filters");
    expect(trigger.getAttribute("popovertarget")).toBe(filters.id);
    setFieldValue(byLabel<HTMLSelectElement>(filters, "Filter field"), "sender");
    setFieldValue(fieldLabelled(filters, "Contains"), "Alice");
    await clickAndFlush(button(filters, "Include"));
    const ast = () => (lastCall(calls, "POST", "/api/v1/query").body as {ast: QueryAst}).ast;
    expect(ast().member_selector).toEqual({node: "leaf", value: {op: "matches", field: "sender", value: "alice"}});
    await clickAndFlush(byLabel(root, "Remove Sender contains alice"));
    expect(ast().member_selector).toBeNull();
  });

  it("combines an include and an exclude filter, and keeps each as one chip", async () => {
    const {root, calls} = await setupPhase5Workspace();
    const filters = byLabel(root, "Filters");
    const selector = () => (lastCall(calls, "POST", "/api/v1/query").body as {ast: QueryAst}).ast.member_selector;
    const chips = () => [...root.querySelectorAll(".chip-pair")].map(chip => chip.textContent!.trim());
    const matches = (field: string, value: string) => ({node: "leaf", value: {op: "matches", field, value}});
    setFieldValue(fieldLabelled(filters, "Contains"), "beach day");
    await clickAndFlush(button(filters, "Include"));
    const both = {node: "and", value: [matches("filename", "beach"), matches("filename", "day")]};
    // Alone, the two words still make one filter and one chip.
    expect(selector()).toEqual({node: "and", value: [both]});
    expect(chips()).toEqual(["Filename contains beach day"]);

    setFieldValue(byLabel<HTMLSelectElement>(filters, "Exclude filter field"), "subject");
    setFieldValue(fieldLabelled(filters, "Does not contain"), "party OR \"(1/3)\"");
    await clickAndFlush(button(filters, "Exclude"));
    const known = {node: "not", value: {node: "leaf", value: {op: "is_unknown", field: "subject"}}};
    expect(selector()).toEqual({node: "and", value: [both, {node: "not", value: {node: "or", value: [
      {node: "and", value: [known, matches("subject", "party")]}, {node: "and", value: [known, matches("subject", "(1/3)")]}]}}]});
    expect(chips()).toEqual(["Filename contains beach day", "Subject does not contain party OR \"(1/3)\""]);
    expect(fieldLabelled(filters, "Does not contain").value).toBe("");
  });

  it("changes an applied filter in place", async () => {
    const {root, calls} = await setupPhase5Workspace();
    const filters = byLabel(root, "Filters");
    for (const text of ["beach", "lake"]) {
      setFieldValue(fieldLabelled(filters, "Contains"), text);
      await clickAndFlush(button(filters, "Include"));
    }
    await clickAndFlush(byLabel(root, "Change Filename contains beach"));
    expect(fieldLabelled(filters, "Contains").value).toBe("beach");
    setFieldValue(fieldLabelled(filters, "Contains"), "be?ch");
    await clickAndFlush(button(filters, "Update"));
    expect((lastCall(calls, "POST", "/api/v1/query").body as {ast: QueryAst}).ast.member_selector).toEqual({node: "and", value: ["be?ch", "lake"]
      .map(value => ({node: "leaf", value: {op: "matches", field: "filename", value}}))});
    expect(button(filters, "Include")).toBeTruthy();
  });

  it("explains a filter that it cannot read, and sends nothing", async () => {
    const {root, calls} = await setupPhase5Workspace();
    const filters = byLabel(root, "Filters");
    const before = calls.length;
    setFieldValue(fieldLabelled(filters, "Contains"), "(beach");
    await clickAndFlush(button(filters, "Include"));
    expect(filters.querySelector("[role=alert]")!.textContent).toContain("A bracket is not closed");
    expect(calls.length).toBe(before);
    expect(fieldLabelled(filters, "Contains").value).toBe("(beach");
    setFieldValue(fieldLabelled(filters, "Contains"), "(beach)");
    expect(filters.querySelector("[role=alert]")).toBeNull();
  });

  it("undoes a hide and restores a hidden file from review", async () => {
    const {root, calls} = await setupPhase5Workspace();
    async function hide() {
      await clickAndFlush(byLabel(root, "Details for p1.jpg"));
      await clickAndFlush(button(root, "Hide"));
      expect(root.querySelector('[data-result="301"]')).toBeNull();
      expect(lastCall(calls, "POST", "/api/v1/files/301/hide").csrf).toBe("csrf-p5");
    }
    await hide();
    const toast = root.querySelector(".undo-toast")!;
    expect(toast.textContent).toContain("Hidden p1.jpg");
    await clickAndFlush(button(toast, "Undo"));
    expect(root.querySelector('[data-result="301"]')).toBeTruthy();
    await hide();
    const main = await openSection(root, "Rules", "Hidden files");
    await clickAndFlush(byLabel(main, "Unhide p1.jpg"));
    expect(main.textContent).toContain("You have not hidden any files.");
    expect(calls.filter(c => c.url.endsWith("/301/unhide")).map(c => [c.method, c.csrf])).toEqual([
      ["POST", "csrf-p5"], ["POST", "csrf-p5"],
    ]);
  });

  it("requires confirmation before blocking a file, merging sets, or cancelling a job", async () => {
    const {root, calls} = await setupPhase5Workspace();
    async function confirm(label: string, confirmation: string, path: string, body: unknown) {
      await clickAndFlush(button(root, label));
      expect(calls.filter(c => c.url === path)).toHaveLength(0);
      await clickAndFlush(button(root, confirmation));
      expect(calls.filter(c => c.url === path)).toEqual([{url: path, method: "POST", csrf: "csrf-p5", body}]);
    }
    await clickAndFlush(byLabel(root, "Details for p1.jpg"));
    await confirm("Block", "Confirm Block file", "/api/v1/files/301/block", {});
    setFieldValue(byLabel<HTMLSelectElement>(root, "Group by"), "sets");
    await flushAsync();
    for (const id of ["10", "11"]) await clickAndFlush(byLabel(root, "Select set Set " + id));
    await confirm("Merge sets…", "Confirm merge", "/api/v1/sets/merge", {target_set_id: "10", source_set_ids: ["11"]});
    await clickAndFlush(button(await openSection(root, "Groups"), "All crawls"));
    await confirm("Cancel", "Confirm Cancel job", "/api/v1/jobs/88/cancel", {});
    expect(root.querySelector(".job-list")?.textContent).toContain("Cancelled");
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
      "/api/v1/cache/stats": cacheStats, "/api/v1/automation/schedule": workSchedule,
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

describe("crawls in the top and bottom bars", () => {
  it("shows the finds with icons, keeps crawls out of the queue's count, and opens Groups", async () => {
    const job = (job_id: string, kind: string, progress_done: number, payload: object) => ({ job_id, kind, state: "running", progress_done, progress_total: 2000,
      payload_json: JSON.stringify(payload), dedupe_key: null, attempts: 0, max_attempts: 5, failure_class: null, last_error: null, created_at_utc: 1, updated_at_utc: 2 });
    sessionServer(url => url === "/api/v1/auth/status" ? Response.json({ authenticated: true, mode: "loopback", csrf_token: "c" })
      : url === "/api/v1/jobs" ? Response.json({ jobs: [job("1", "header_crawl", 1000, { group_name: "alt.binaries.example", outcome: { headers: 990, photos: 640, videos: 1 } }),
        job("2", "file_download", 5, {}), job("3", "grouping_refresh", 5, {})] }) : undefined);
    const root = mountApp(new ApiClient());
    for (let i = 0; i < 4; i++) await flushAsync();
    const crawl = root.querySelector<HTMLButtonElement>(".crawl-widget")!;
    expect(crawl.getAttribute("aria-label")).toBe("Crawl: 50%, 1,000 of 2,000 headers, Measuring speed");
    expect(crawl.textContent).not.toContain("photo");
    const footer = root.querySelector("footer")!;
    expect([...footer.querySelectorAll<HTMLElement>(".crawl-find")].map(find => find.title)).toEqual(["640 new photos", "1 new video"]);
    expect(footer.querySelector(".footer-jobs")!.textContent).toBe("Downloads · 1 running");
    expect(byLabel(root, "Downloads").getAttribute("aria-description")).toBe("1 active or queued jobs");
    for (const open of [crawl, footer.querySelector<HTMLElement>(".crawl-finds")!]) {
      await clickAndFlush(byLabel(root, "Home"));
      await clickAndFlush(open);
      expect(byLabel(root, "Groups").getAttribute("aria-current")).toBe("page");
    }
  });
});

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
    await clickAndFlush(button(root, "Try again"));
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
    expect(root.querySelector("header")?.textContent).not.toContain("Sign out");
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
    await clickAndFlush(button(root, "Sign in"));
    const requests = fetchMock.mock.calls;
    expect(requests[1][1].body).toBe(JSON.stringify({ password: " password " }));
    const query = requests.find(([url]) => url.endsWith("/query"));
    expect(query?.[1]).toMatchObject({ credentials: "same-origin", headers: { "X-CSRF-Token": "session-token" } });
    const clear = vi.spyOn(client, "setCsrfToken");
    await clickAndFlush(byLabel(root, "Docker session"));
    await clickAndFlush(button(root, "Sign out"));
    expect(requests.at(-1)).toMatchObject(["/api/v1/auth/logout", { method: "POST", headers: { "X-CSRF-Token": "session-token" } }]);
    expect(clear).toHaveBeenCalledWith(null);
    expect(root.querySelector("input")?.autocomplete).toBe("current-password");
    expect(root.querySelector(".browse-workspace")).toBeNull();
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

  it("stays signed in when a used sign-in link is opened again", async () => {
    history.replaceState(null, "", "/#bootstrap=used");
    onTestFinished(() => history.replaceState(null, "", "/"));
    const fetchMock = sessionServer(url => {
      if (url.endsWith("/bootstrap")) return Response.json({ error: "bootstrap_consumed" }, { status: 401 });
      if (url.endsWith("/auth/status")) return Response.json({ authenticated: true, mode: "loopback", csrf_token: "kept" });
    });
    const root = mountApp(new ApiClient());
    await flushAsync();
    expect(root.querySelector('[role="alert"]')).toBeNull();
    expect(fetchMock.mock.calls.find(([url]) => url.endsWith("/query"))?.[1].headers).toMatchObject({ "X-CSRF-Token": "kept" });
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
      "This unlock code has already been used. Restart BinDiggity to write a new one to runtime/bootstrap.nonce."
    );
  });

  it("unmounts a viewer and its armed confirmation on 401 and never replays the request after login", async () => {
    stubDialog();
    const fetchMock = sessionServer((url, init) => {
      if (url.endsWith("/auth/status")) return Response.json({authenticated: true, mode: "docker", csrf_token: "revoked"});
      if (url.endsWith("/query")) return Response.json({meta: META, items: [fileRow("301", "p1.jpg")], hierarchy: [], total_distinct: 1, next_cursor: null});
      if (url.endsWith("/downloads") && init.method === "POST") return new Response(null, {status: 401});
      if (url.endsWith("/auth/login")) return Response.json({csrf_token: "replacement"});
    });
    const client = new ApiClient();
    const tokens = vi.spyOn(client, "setCsrfToken");
    const root = mountApp(client);
    await flushAsync();
    await clickAndFlush(root.querySelector<HTMLButtonElement>("button.file-title")!);
    const dialog = root.querySelector("dialog[open]")!;
    await clickAndFlush(button(dialog, "Remove from catalog"));
    expect(button(dialog, "Confirm Remove")).toBeTruthy();
    await clickAndFlush(button(dialog, "Download current media"));
    expect(tokens).toHaveBeenLastCalledWith(null);
    expect(root.querySelector("dialog,.confirm-box,.app-shell")).toBeNull();
    expect(root.querySelector("main h1")?.textContent).toBe("BinDiggity");
    expect(root.querySelector('[role="alert"]')?.textContent).toContain("Session expired");
    setFieldValue(input(root, "secret"), "again");
    await clickAndFlush(button(root, "Sign in"));
    expect(pageTitle(root)).toBe("Discover");
    expect(root.querySelector("dialog,.confirm-box")).toBeNull();
    expect(fetchMock.mock.calls.filter(([url, init]) => url.endsWith("/downloads") && init.method === "POST"))
      .toEqual([["/api/v1/downloads", expect.objectContaining({headers: expect.objectContaining({"X-CSRF-Token": "revoked"})})]]);
    expect(fetchMock.mock.calls.some(([url]) => url.endsWith("/metadata"))).toBe(false);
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
    await clickAndFlush(button(root, "Unlock"));
    expect(fetchMock.mock.calls[1][1].body).toBe(JSON.stringify({ nonce: "manual" }));
    expect(csrf).toHaveBeenCalledWith("manual-token");
    expect(csrf).toHaveBeenLastCalledWith(null);
    expect(root.querySelector('[role="alert"]')?.textContent).toContain("Session expired");
    expect(input(root, "secret").value).toBe("");
  });
});

describe("provider and newsgroup configuration", () => {
  it("retries a listed group's crawl with the confirmed provider epoch", async () => {
    const group = { group_id: "7", group_name: "alt.test.photos", followed: true };
    let attempts = 0;
    const requests = sessionServer((url, init) => {
      if (url.endsWith("/status")) return Response.json({ authenticated: true, mode: "docker" });
      if (url.endsWith("/providers")) return Response.json({ providers: [{ endpoint_id: "5", name: "Local", role: "primary" }] });
      if (url.endsWith("/groups")) return Response.json(init.method === "POST" ? { group, epoch_id: "91" } : { groups: [group] });
      if (url.endsWith("/jobs") && init.method === "POST") {
        return ++attempts === 1 ? Response.json({ message: "Retry crawl" }, { status: 503 }) : Response.json({ job_id: "88" });
      }
    });
    const root = mountApp(new ApiClient());
    await flushAsync();
    const view = await openSection(root, "Groups");
    await clickAndFlush(button(view, "Settings"));
    await clickAndFlush(button(view, "Crawl a part"));
    await clickAndFlush(button(view, "Crawl these posts"));
    expect(view.textContent).toContain("Retry crawl");
    await clickAndFlush(button(view, "Crawl these posts"));
    expect(view.textContent).toContain("Show this crawl");
    const posts = requests.mock.calls.filter(([, init]) => init.method === "POST");
    expect(posts.filter(([url]) => url.endsWith("/groups"))).toHaveLength(1);
    const payload = { group_id: "7", group_name: "alt.test.photos", epoch_id: "91", refresh: true };
    expect(posts.filter(([url]) => url.endsWith("/jobs")).map(([, init]) => JSON.parse(String(init.body)).payload))
      .toEqual([payload, payload]);
  });
  it("manages write-only credentials, follows and starts a group, and handles both removal outcomes", async () => {
    const client = new ApiClient();
    let providers: ProviderDto[] = [];
    const groups: {group_name: string; group_id: string; followed: boolean}[] = [];
    const fetchMock = sessionServer((url, init) => {
      if (url.endsWith("/auth/status")) return Response.json({ authenticated: true, mode: "docker", csrf_token: "active" });
      if (url.endsWith("/providers") && init.method === "GET") return Response.json({ providers });
      if ((url.endsWith("/providers") && init.method === "POST") || init.method === "PUT") {
        const { username, password, clear_credentials, ...data } = JSON.parse(String(init.body));
        providers = [{ ...data, endpoint_id: "5", credentials_locked: init.method === "POST", has_credentials: !clear_credentials }];
        return Response.json({ provider: providers[0], credentials_locked: providers[0].credentials_locked });
      }
      if (url.endsWith("/groups") && init.method === "GET") return Response.json({groups});
      if (url.endsWith("/groups") && init.method === "POST") {
        groups.push({group_name: JSON.parse(String(init.body)).group_name, group_id: "7", followed: true});
        return Response.json({group: groups[0], epoch_id: "8"});
      }
      if (url.endsWith("/start")) return Response.json(workSchedule);
      if (url.includes("/groups/directory")) return Response.json({ items: [], total: 0, last_synced_utc: null });
      if (init.method === "DELETE") {
        const inUse = providers[0].role !== "disabled";
        providers = inUse ? [{ ...providers[0], role: "disabled" }] : [];
        return Response.json({ status: inUse ? "disabled_in_use" : "deleted" });
      }
    });
    const root = mountApp(client);
    await flushAsync();
    const view = await openSection(root, "Settings", "Providers");
    setFieldValue(input(view, "name"), "News");
    setFieldValue(input(view, "host"), "news.example.org");
    setFieldValue(input(view, "username"), "reader");
    setFieldValue(input(view, "password"), "secret");
    await clickAndFlush(button(view, "Add provider"));
    const create = fetchMock.mock.calls.find(([url, init]) => url.endsWith("/providers") && init.method === "POST")!;
    expect(create[1].headers).toMatchObject({ "X-CSRF-Token": "active" });
    expect(JSON.parse(String(create[1].body))).toMatchObject({ port: 563, username: "reader", password: "secret" });
    expect(view.querySelector('[role="alert"]')?.textContent).toContain("enter the user name and password again");
    await clickAndFlush(button(view, "Edit"));
    expect(input(view, "password").value).toBe("");
    expect(input(view, "username").value).toBe("");
    await clickAndFlush(button(view, "Save changes"));
    expect(fetchMock.mock.calls.filter(([, init]) => init.method === "PUT")).toHaveLength(0);
    await clickAndFlush(button(view, "Confirm Update provider"));
    const update = fetchMock.mock.calls.find(([url, init]) => url.endsWith("/providers/5") && init.method === "PUT")!;
    expect(JSON.parse(String(update[1].body))).toEqual({ name: "News", host: "news.example.org", port: 563,
      tls_mode: "implicit_tls", role: "primary", max_connections: 4 });
    expect(view.textContent).toContain("Stored");
    await clickAndFlush(button(view, "Edit"));
    setFieldValue(input(view, "host"), "new.example.org");
    await clickAndFlush(view.querySelector<HTMLInputElement>('.provider-fields input[type="checkbox"]')!);
    await clickAndFlush(button(view, "Save changes"));
    const review = view.querySelector(".confirm-box")!;
    expect(review.textContent).toContain("The stored user name and password will be removed.");
    expect(review.textContent).toContain("Host: news.example.org → new.example.org.");
    expect(fetchMock.mock.calls.filter(([, init]) => init.method === "PUT")).toHaveLength(1);
    await clickAndFlush(button(view, "Confirm Update provider"));
    const confirmed = fetchMock.mock.calls.filter(([, init]) => init.method === "PUT").at(-1)![1];
    expect(JSON.parse(String(confirmed.body))).toMatchObject({host: "new.example.org", clear_credentials: true});
    expect(confirmed.headers).toMatchObject({"X-CSRF-Token": "active"});
    expect(view.textContent).toContain("None");
    await openSection(root, "Groups");
    await clickAndFlush(Array.from(view.querySelectorAll<HTMLButtonElement>('[role="tab"]')).find(tab => tab.textContent === "Find groups")!);
    setFieldValue(input(view, "group"), "alt.test");
    await clickAndFlush(button(view, "Only follow"));
    await clickAndFlush(button(view, "Start"));
    const bodyFor = (path: string) => JSON.parse(String(fetchMock.mock.calls.find(([url, init]) =>
      url === path && init.method === "POST")![1].body));
    expect(bodyFor("/api/v1/groups")).toEqual({ endpoint_id: "5", group_name: "alt.test", followed: true });
    await clickAndFlush(button(view, "Browse alt.test"));
    expect(JSON.parse(String(fetchMock.mock.calls.filter(([url]) => url.endsWith("/query")).at(-1)![1].body)).ast.scope).toEqual({scope: "group", value: "7"});
    await openSection(root, "Settings", "Providers");
    expect(bodyFor("/api/v1/automation/groups/7/start")).toEqual({});
    await clickAndFlush(button(view, "Remove"));
    expect(fetchMock.mock.calls.filter(([, init]) => init.method === "DELETE")).toHaveLength(0);
    await clickAndFlush(button(view, "Confirm Remove provider"));
    expect(view.textContent).toContain("was disabled");
    await clickAndFlush(button(view, "Remove"));
    await clickAndFlush(button(view, "Confirm Remove provider"));
    expect(view.textContent).toContain("Provider removed");
    expect(view.querySelector(".provider-table")).toBeNull();
  });
});
