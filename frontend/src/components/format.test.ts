import { describe, expect, it } from "vitest";
import { senderName } from "./format";

describe("senderName", () => {
  it.each([
    ["hello@email.com (hello)", "hello"],
    ["hello@email.com <hello>", "hello"],
    ["hello@email.com  (hello)", "hello"],
    ["hello <hello@email.com>", "hello"],
    ["hello (hello@email.com)", "hello"],
    ["hello [hello@email.com]", "hello"],
    ["hello {hello@email.com}", "hello"],
    ["<hello@email.com> (hello)", "hello"],
    ["(hello) <hello@email.com>", "hello"],
    ["\"hello\" <hello@email.com>", "hello"],
    ["'hello' (hello@email.com)", "hello"],
    ["\\\"hello\\\" <hello@email.com>", "hello"],
    ["\"hello <hello@email.com>\"", "hello"],
    ["\"hello@email.com (hello)\"", "hello"],
    ["hello@email.com\u200B (hello)", "hello"],
    ["hello@email.com\u00A0 (hello)", "hello"],
    ["hello &lt;hello@email.com&gt;", "hello"],
    ["“Hello” <hello@email.com>", "Hello"],
    ["Hello（hello@email.com）", "Hello"],
    ["O'Brien <obrien@example.com>", "O'Brien"],
    ["O\u2019Brien <obrien@example.com>", "O\u2019Brien"],
    ["hello@email.com (hello@email.com)", "hello@email.com"],
    ["<hello@email.com>", "hello@email.com"],
    ["\"hello\"@email.com", "hello@email.com"],
    ["Hello <mailto:hello@email.com>", "Hello"],
    ["alice", "alice"],
    ["bob@x <alice@example.com>", "bob@x <alice@example.com>"],
    ["alice@example.com, bob", "alice@example.com, bob"],
  ])("formats %s as %s", (raw, expected) => {
    expect(senderName(raw)).toBe(expected);
  });
});
