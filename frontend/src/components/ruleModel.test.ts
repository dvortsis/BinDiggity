import { describe, expect, it } from "vitest";
import type { AttributeKey, MemberExpr, PolicyRuleDto } from "../contracts";
import { asText, copyOf, draftOf, emptyDraft, find, insert, move, newCondition, newGroup, payloadOf, readRule, remove, rootOf, RuleError, secondsOf, slotOf, stepSlot, toExpr, unwrap, update, wordsOf, wrap, type Condition, type Group } from "./ruleModel";
import { partsFor } from "./ruleParts";

const leaf = (op: string, field: AttributeKey, value?: string | number) => ({ node: "leaf", value: { op, field, ...(value !== undefined && { value }) } }) as MemberExpr;
const not = (value: MemberExpr): MemberExpr => ({ node: "not", value });
const and = (...value: MemberExpr[]): MemberExpr => ({ node: "and", value });
const or = (...value: MemberExpr[]): MemberExpr => ({ node: "or", value });
const eq = (field: AttributeKey, value: string) => leaf("eq", field, value);
const again = (expr: MemberExpr) => toExpr(rootOf(expr));
const words = (expr: MemberExpr) => asText(wordsOf(rootOf(expr)));

describe("stored conditions in the builder", () => {
  const day = secondsOf("2024-03-05", false)!, dayEnd = secondsOf("2024-03-05", true)!;
  it.each<[string, MemberExpr, string]>([
    ["a sender", leaf("contains", "sender", "spam"), "sender contains “spam”"],
    ["two types", or(eq("content_type", "archives"), eq("content_type", "photos")), "type is archives or photos"],
    ["none of two extensions", not(or(eq("extension", "nfo"), eq("extension", "sfv"))), "extension is not “nfo” or “sfv”"],
    ["a size range", and(leaf("gte_i64", "size_bytes", 5_000_000), leaf("lte_i64", "size_bytes", 2_000_000_000)), "size is at least 5 MB and size is at most 2 GB"],
    ["an odd size", leaf("gte_i64", "size_bytes", 1_234_567), "size is at least 1.23 MB"],
    ["less than a size", not(leaf("gte_i64", "size_bytes", 1000)), "size is less than 1 KB"],
    ["from a day on", leaf("gte_i64", "post_date_utc", day), ""], ["up to the end of a day", leaf("lte_i64", "post_date_utc", dayEnd), ""],
    ["a moment", leaf("gte_i64", "post_date_utc", day + 3723), ""], ["after a day", not(leaf("lte_i64", "post_date_utc", dayEnd)), ""],
    ["a part of a file name", leaf("matches", "filename", "a \\* b"), "file name contains “a * b”"],
    ["a file name pattern", leaf("matches", "filename", "img_*.jpg"), "file name fits the pattern “img_*.jpg”"],
    ["a file name with its capitals", leaf("contains", "filename", "DSC"), "file name contains, with these capitals “DSC”"],
    ["no such newsgroup", leaf("none_in_collection", "group_name", "alt.test"), "newsgroup is not “alt.test”"],
    ["an unknown value", leaf("is_unknown", "extension"), "extension is not known"], ["a known value", not(leaf("is_unknown", "width")), "width is known"],
    ["a value that does not apply", leaf("is_not_applicable", "duration_ms"), "duration does not apply"], ["a conflict", leaf("has_conflict", "completeness"), "completeness is in conflict"],
    ["codecs", eq("video_codec", "h264"), "video codec is “h264”"],
    ["groups in groups", and(eq("extension", "jpg"), or(leaf("contains", "subject", "a"), and(leaf("contains", "sender", "b"), eq("completeness", "known_incomplete")))),
      "extension is “jpg” and (subject contains “a” or (sender contains “b” and completeness is incomplete))"],
    ["none of several", not(or(leaf("contains", "subject", "a"), eq("extension", "b"))), "not (subject contains “a” or extension is “b”)"],
    ["not all", not(and(leaf("contains", "subject", "a"), eq("extension", "b"))), "not (subject contains “a” and extension is “b”)"],
    ["not not", not(not(eq("extension", "b"))), "not (extension is not “b”)"],
    ["a group with one part", or(and(eq("extension", "a")), eq("extension", "b")), "(extension is “a”) or extension is “b”"],
  ])("keeps %s as it is", (_, expr, text) => {
    // A group around a single part inside another one stays, the outermost one says nothing.
    expect(again(expr)).toEqual(expr);
    if (text) expect(words(expr).replace("(extension is “a”)", "extension is “a”")).toBe(text.replace("(extension is “a”)", "extension is “a”"));
  });

  it("shows the archives rule that also names NZB files as one part, whichever types this version has", () => {
    const expr = or(eq("content_type", "archives"), eq("content_type", "nzb"));
    const root = rootOf(expr);
    expect(root.children).toHaveLength(1);
    expect(root.children[0]).toMatchObject({ field: "content_type", op: "is", values: ["archives", "nzb"] });
    expect(toExpr(root)).toEqual(expr);
  });

  it("keeps any nesting of conditions", () => {
    let seed = 7;
    const pick = (n: number) => (seed = seed * 1103515245 + 12345 & 0x7fffffff) % n;
    const leaves = [() => eq("extension", "e" + pick(3)), () => leaf("contains", "sender", "s" + pick(3)), () => leaf("matches", "filename", pick(2) ? "x*" : "plain" + pick(3)), () => leaf("contains", "filename", "F" + pick(3)),
      () => leaf(pick(2) ? "gte_i64" : "lte_i64", "size_bytes", pick(5_000_000)), () => leaf(pick(2) ? "gte_i64" : "lte_i64", "post_date_utc", 1_700_000_000 + pick(9_000_000)),
      () => leaf("none_in_collection", "group_name", "g" + pick(3)), () => eq("group_name", "g" + pick(3)), () => leaf("is_unknown", "duration_ms"), () => leaf("gte_i64", "duration_ms", pick(9_999_999))];
    const make = (depth: number): MemberExpr => {
      const kind = depth ? pick(5) : 0;
      if (kind < 2) return leaves[pick(leaves.length)]();
      if (kind === 2) return not(make(depth - 1));
      return (kind === 3 ? and : or)(...Array.from({ length: 2 + pick(3) }, () => make(depth - 1)));
    };
    for (let i = 0; i < 2000; i++) { const expr = make(4); expect(again(expr)).toEqual(expr); }
  });

  it("reads the whole rule, and nothing that it does not know", () => {
    const rule = (patch: Partial<PolicyRuleDto>): PolicyRuleDto => ({ rule_id: 4, rule_revision: 2, axis: "hide", target_kind: "predicate", target_id: null, enabled: false, predicate_json: JSON.stringify(eq("extension", "jpg")), ...patch });
    const draft = readRule(rule({}), [{ exception_id: 1, rule_id: 4, target_kind: "logical_file", target_id: 12, created_at_utc: 0 }])!;
    expect(payloadOf(draft)).toEqual({ axis: "hide", target_kind: "predicate", target_id: null, predicate_json: rule({}).predicate_json, enabled: false, exceptions: [{ target_kind: "logical_file", target_id: "12" }] });
    expect(readRule(rule({ predicate_json: '{"node":"leaf","value":{"op":"later","field":"sender","value":"x"}}' }), [])).toBeNull();
    expect(readRule(rule({ axis: "auto_delete" }), [])).toBeNull();
    expect(payloadOf(readRule(rule({ axis: "protect", target_kind: "real_set", target_id: 10, predicate_json: null }), [])!)).toMatchObject({ target_kind: "real_set", target_id: "10" });
  });

  it("says what is missing, and where", () => {
    const missing = (root: Group) => { try { toExpr(root); } catch (err) { return err as RuleError; } throw new Error("nothing was missing"); };
    const empty = newGroup("any"), sender = newCondition("sender"), stars = newCondition("subject", { op: "matches", values: ["**"] }), size = newCondition("size_bytes", { values: ["-1"] });
    expect(missing(newGroup("all")).message).toContain("at least one part");
    expect(missing(newGroup("all", [newCondition("extension", { draft: ".JPG" }), empty]))).toMatchObject({ id: empty.id });
    for (const one of [sender, stars, size]) expect(missing(newGroup("all", [one])).id).toBe(one.id);
    // What is still in the field counts, and is written the way the catalog does it.
    expect(toExpr(newGroup("all", [newCondition("extension", { values: ["png"], draft: ".JPG" })]))).toEqual(or(eq("extension", "png"), eq("extension", "jpg")));
    expect(() => payloadOf({ ...emptyDraft(), target: { kind: "logical_file", id: null } })).toThrow("Find a file");
  });

  it("begins with what another page looks for", () => {
    const start = draftOf({ axis: "hide", expr: or(eq("extension", "a"), leaf("contains", "sender", "b")), contentType: "photos" });
    expect(JSON.parse(payloadOf(start).predicate_json!)).toEqual(and(eq("content_type", "photos"), or(eq("extension", "a"), leaf("contains", "sender", "b"))));
  });
});

describe("moving parts", () => {
  const [a, b, c, d] = ["a", "b", "c", "d"].map(value => newCondition("extension", { values: [value] }));
  const inner = newGroup("any", [b, c]), root = newGroup("all", [a, inner, d]);
  const shape = (group: Group): string => group.children.map(node => node.kind === "group" ? `[${shape(node)}]` : (node as Condition).values[0]).join("");
  it("goes to any place, and never into itself", () => {
    expect(shape(root)).toBe("a[bc]d");
    expect(shape(move(root, d.id, { group: root.id, index: 0 })!)).toBe("da[bc]");
    expect(shape(move(root, a.id, { group: root.id, index: 3 })!)).toBe("[bc]da");
    expect(shape(move(root, a.id, { group: inner.id, index: 1 })!)).toBe("[bac]d");
    expect(shape(move(root, c.id, { group: root.id, index: 0 })!)).toBe("ca[b]d");
    expect(move(root, inner.id, { group: inner.id, index: 0 })).toBeNull();
    expect(move(root, a.id, { group: root.id, index: 1 })).toBeNull();
    expect(shape(root)).toBe("a[bc]d");
  });
  it("goes step by step through the groups, and back the same way", () => {
    const seen = [shape(root)];
    let now = root;
    for (const by of [1, 1, 1, 1, 1, -1, -1, -1, -1, -1] as const) { const to = stepSlot(now, a.id, by); if (to) now = move(now, a.id, to)!; seen.push(shape(now)); }
    expect(seen).toEqual(["a[bc]d", "[abc]d", "[bac]d", "[bca]d", "[bc]ad", "[bc]da", "[bc]ad", "[bca]d", "[bac]d", "[abc]d", "a[bc]d"]);
    expect(stepSlot(root, a.id, -1)).toBeNull();
  });
  it("wraps, takes apart, copies, adds and removes", () => {
    expect(shape(wrap(root, a.id, "any"))).toBe("[a][bc]d");
    expect(shape(unwrap(root, inner.id))).toBe("abcd");
    expect(shape(remove(root, b.id))).toBe("a[c]d");
    const copy = copyOf(inner) as Group;
    expect(shape(insert(root, copy, slotOf(root, d.id)!))).toBe("a[bc][bc]d");
    expect(find(copy, b.id)).toBeNull();
    expect(shape(update(root, b.id, node => ({ ...node, values: ["x"] }) as Condition))).toBe("a[xc]d");
    expect(update(root, 999_999, node => node)).toBe(root);
  });
});

it("finds the parts that a few typed words stand for", () => {
  const groups = [{ group_name: "alt.binaries.test.photos" }, { group_name: "alt.binaries.test.videos" }] as never;
  const labels = (typed: string, senders: string[] = []) => partsFor(typed, groups, senders).map(part => part.label);
  expect(labels("jpg")[0]).toBe("Extension is “jpg”");
  expect(labels("500 mb").slice(0, 2)).toEqual(["Size is at least 500 MB", "Size is at most 500 MB"]);
  expect(labels("< 2GB")[0]).toBe("Size is at most 2 GB");
  expect(labels("2024")[0]).toMatch(/^Posted is on or after/);
  expect(labels("size")[0]).toBe("Size");
  expect(labels("test.photos")).toContain("Newsgroup is “alt.binaries.test.photos”");
  expect(labels("ali", ["alice <a@example.test>"])).toEqual(expect.arrayContaining(["Sender is “alice”", "Subject contains “ali”"]));
  expect(labels("")).toContain("Any of these");
  for (const typed of ["jpg", "500 mb", "2024", "video"]) for (const part of partsFor(typed, groups, []).filter(part => part.label.includes("“"))) expect(() => toExpr(newGroup("all", [part.make()]))).not.toThrow();
});
