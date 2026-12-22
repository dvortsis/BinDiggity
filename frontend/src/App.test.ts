import { describe, expect, it, vi } from "vitest";
import { ApiClient } from "./api";

import { buildDefaultQueryAst, type MemberExpr, type QueryAst, type SetGateExpr } from "./contracts";

describe("BinDiggity ID boundary", () => {
  it("preserves 64-bit decimal-string IDs above Number.MAX_SAFE_INTEGER", async () => {
    const fileId = "9007199254740993";
    const fetch = vi.fn(async () => Response.json({file_id: fileId, hidden: true}));
    vi.stubGlobal("fetch", fetch);
    try {
      const hidden = await new ApiClient({csrfToken: "test-token"}).hideFile(fileId);
      expect(hidden.file_id).toBe(fileId);
      expect(fetch).toHaveBeenCalledWith("/api/v1/files/9007199254740993/hide", expect.objectContaining({
        method: "POST", credentials: "same-origin", headers: expect.objectContaining({"X-CSRF-Token": "test-token"}),
      }));
    } finally {
      vi.unstubAllGlobals();
    }
  });
});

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
