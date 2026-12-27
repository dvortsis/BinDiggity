import { describe, expect, it } from "vitest";
import type { MemberExpr } from "../contracts";
import { addCondition, containsText, parseFilter, readFilter, readSearch, type TextField } from "./filterSyntax";
import { isMemberExpr } from "./queryValidation";

const m = (value: string, field: TextField = "subject"): MemberExpr => ({ node: "leaf", value: { op: "matches", field, value } });
const and = (...value: MemberExpr[]): MemberExpr => ({ node: "and", value });
const or = (...value: MemberExpr[]): MemberExpr => ({ node: "or", value });
const not = (value: MemberExpr): MemberExpr => ({ node: "not", value });
/** Under a NOT, a file without a value counts as "does not match". */
const sure = (value: string, field: TextField = "subject") => and(not({ node: "leaf", value: { op: "is_unknown", field } }), m(value, field));
const parse = (text: string, field: TextField = "subject", exclude = false) => parseFilter({ text, field, exclude });

describe("filter syntax", () => {
  it.each<[string, MemberExpr]>([
    ["beach", m("beach")],
    ["Beach day", and(m("beach"), m("day"))],
    ["beach AND day", and(m("beach"), m("day"))],
    ["\"beach day\"", m("beach day")],
    ["“beach day”", m("beach day")],
    ["beach OR lake", or(m("beach"), m("lake"))],
    ["beach | lake", or(m("beach"), m("lake"))],
    ["beach|lake", or(m("beach"), m("lake"))],
    ["a b OR c", or(and(m("a"), m("b")), m("c"))],
    ["a (b OR c)", and(m("a"), or(m("b"), m("c")))],
    ["beach -party", and(m("beach"), not(sure("party")))],
    ["beach NOT party", and(m("beach"), not(sure("party")))],
    ["NOT (a OR b)", not(or(sure("a"), sure("b")))],
    ["img_*.jp?", m("img_*.jp?")],
    ["\"what? *new*\"", m("what\\? \\*new\\*")],
    ["what\\?", m("what\\?")],
    ["\"my trip\"*jpg", m("my trip*jpg")],
    ["day(1/3)", m("day(1/3)")],
    ["(day(1))", m("day(1)")],
    ["harbour - walk", and(m("harbour"), m("-"), m("walk"))],
    ["well-known", m("well-known")],
    ["c:\\pics", m("c:\\\\pics")],
    ["\"OR\" or", and(m("or"), m("or"))],
    ["beach sender:Alice", and(m("beach"), m("alice", "sender"))],
    ["sender:(alice OR bob)", or(m("alice", "sender"), m("bob", "sender"))],
    ["\"sender:alice\"", m("sender:alice")],
    ["extension:.JPG", m("jpg", "extension")],
  ])("reads %s", (text, expected) => {
    const expr = parse(text);
    expect(expr).toEqual(expected);
    expect(isMemberExpr(expr)).toBe(true);
  });

  it("keeps the case of a file name, which the server ignores", () => {
    expect(parse("IMG", "filename")).toEqual(m("IMG", "filename"));
  });

  it("leaves out what matches, and keeps files without a value", () => {
    expect(parse("spam OR junk*", "sender", true)).toEqual(not(or(sure("spam", "sender"), sure("junk*", "sender"))));
  });

  it.each([
    ["", "at least one word"], ["   ", "at least one word"], ["*", "at least one letter"], ["\"\"", "at least one letter"],
    ["\"beach", "quotation mark is not closed"], ["(beach", "bracket is not closed"], ["beach)", "without a ("], [")", "without a ("],
    ["()", "nothing between"], ["beach OR", "word after OR"], ["OR beach", "word before OR"], ["a AND OR b", "word after AND"], ["NOT", "word after NOT"],
    ["sender:", "after the colon"], ["*a".repeat(17), "at most 16"], ["x".repeat(1025), "too long"], ["a ".repeat(101), "at most 100"],
    ["(".repeat(30) + "a" + ")".repeat(30), "too many brackets"], ["a".repeat(4001), "too long"],
  ])("explains what is wrong with %s", (text, message) => {
    expect(() => parse(text)).toThrow(message);
  });

  it.each(["beach", "beach day", "\"beach day\"", "a b OR c", "a (b OR c)", "beach -party", "-(a OR b) c", "-(a b) c", "img_*.jp?", "\"what? *new*\"",
    "\"my trip\"*jpg", "\"day(1/3)\"", "\"-5\"", "\"OR\"", "\"sender:x\"", "\"say \\\"hi\\\"\"", "\"c:\\\\pics\"", "beach sender:alice", "a OR sender:(b c)",
    "a - b", "(a OR b) (c OR -d)", "a -(-b)"])("writes %s so that it reads the same again", text => {
    for (const exclude of [false, true]) {
      const expr = parse(text, "subject", exclude);
      const written = readFilter(expr)!;
      expect(written).toMatchObject({ exclude, field: "subject" });
      expect(parseFilter(written)).toEqual(expr);
    }
  });

  it("does not claim conditions that a text filter cannot make", () => {
    expect(readFilter({ node: "leaf", value: { op: "contains", field: "subject", value: "a" } })).toBeNull();
    expect(readFilter(and(m("a"), { node: "leaf", value: { op: "gte_i64", field: "size_bytes", value: 1 } }))).toBeNull();
    expect(readFilter(not({ node: "leaf", value: { op: "is_unknown", field: "sender" } }))).toBeNull();
    expect(readFilter(m("a", "group_name" as TextField))).toBeNull();
  });
});

describe("search at the top", () => {
  it("is words, unless it names a field", () => {
    for (const text of ["", "harbour view", "sender alice", "sender:", "Re: harbour", "https://example.test", "(sender:alice"]) expect(readSearch(text)).toEqual({ phrase: text, filter: null });
    expect(readSearch("sender:Alice")).toEqual({ phrase: "", filter: m("alice", "sender") });
    expect(readSearch("harbour sender:alice")).toEqual({ phrase: "", filter: and(m("harbour", "filename"), m("alice", "sender")) });
  });
  it("adds a condition once and keeps the others", () => {
    const alice = containsText("sender", "alice"), jpg = containsText("extension", "jpg");
    expect(addCondition(null, alice)).toEqual(alice);
    expect(addCondition(alice, alice)).toEqual(alice);
    expect(addCondition(alice, jpg)).toEqual(and(alice, jpg));
    expect(addCondition(and(alice, jpg), alice)).toEqual(and(jpg, alice));
    // A filter of several words stays one filter.
    expect(addCondition(null, and(alice, jpg))).toEqual(and(and(alice, jpg)));
  });
  it("looks for the text itself, whatever characters it has", () => {
    for (const text of ["alice", "a*b", "why?", "back\\slash", "\"quoted\"", "sender:x"]) {
      const expr = containsText("sender", text);
      expect(isMemberExpr(expr)).toBe(true);
      expect(readFilter(expr)?.field).toBe("sender");
    }
    expect(containsText("sender", "a*b")).toEqual(m("a\\*b", "sender"));
  });
});
