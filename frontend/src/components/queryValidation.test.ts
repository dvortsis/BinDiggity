import { describe, expect, it } from "vitest";
import { normalizePredicateText } from "./queryValidation";

describe("normalizePredicateText", () => {
  it.each(["sender", "subject", "extension"])("lowercases %s, which the catalog stores folded", field => {
    expect(normalizePredicateText(field, "Poster@Example.ORG")).toBe("poster@example.org");
  });
  it("leaves other fields untouched", () => {
    expect(normalizePredicateText("newsgroup", "alt.Binaries.Test")).toBe("alt.Binaries.Test");
  });
});
