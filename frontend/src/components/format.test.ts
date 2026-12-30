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
    ["=?UTF-8?Q?Hello?= <hello@email.com>", "Hello"],
    ["=?UTF-8?B?SGVsbG8=?= <hello@email.com>", "Hello"],
    ["=?UTF-8?Q?Jos=C3=A9=2C_Jr.?= <hello@email.com>", "José, Jr."],
    ["Dr. =?ISO-8859-1?Q?Andr=E9?= \r\n\t=?US-ASCII?B?cw==?= Smith <hello@email.com>", "Dr. Andrés Smith"],
    ["=?utf-8?b?Sm9zw6k=?=", "José"],
    ["=?UTF-8?Q?Hello?= =?UTF-8?Q?=ZZ?= <hello@email.com>", "Hello =?UTF-8?Q?=ZZ?="],
    ["=?UTF-8?B?!!!?= <hello@email.com>", "=?UTF-8?B?!!!?="],
    ["Tom &amp; Jerry <hello@email.com>", "Tom & Jerry"],
    ["&quot;O&#39;Brien &amp; O&apos;Neill&quot; <hello@email.com>", "O'Brien & O'Neill"],
    ["&amp;lt;", "&lt;"],
    ["&amp;lt; <hello@email.com>", "&lt;"],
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
