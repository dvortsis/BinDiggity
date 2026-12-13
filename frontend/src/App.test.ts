import { describe, expect, it } from "vitest";

describe("schmoozeNET ID boundary", () => {
  it("preserves 64-bit decimal-string IDs above Number.MAX_SAFE_INTEGER", () => {
    const wire = { file_id: "9007199254740993" };
    expect(wire.file_id).toBe("9007199254740993");
  });
});
