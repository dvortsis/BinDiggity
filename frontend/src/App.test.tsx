import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, onTestFinished, describe, expect, it, vi } from "vitest";
import { App } from "./App";
import { ApiClient } from "./api";
import {
  buildDefaultQueryAst,
  type MemberExpr,
  type QueryAst,
  type SetGateExpr,
} from "./contracts";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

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
