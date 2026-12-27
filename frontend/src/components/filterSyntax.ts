import type { MemberExpr } from "../contracts";
import { normalizePredicateText } from "./queryValidation";

/**
 * The words that a reader types into a filter, and the conditions that the server understands.
 *
 *     filter = all ("OR" all)*          all  = item ("AND"? item)*
 *     item   = "NOT" item | "-" item | field ":" item | "(" filter ")" | term
 *
 * A term may hold `*`, `?` and quoted text. A round bracket inside a word belongs to the word.
 */
export const textFields = ["filename", "sender", "extension", "subject"] as const;
export type TextField = typeof textFields[number];
export interface TextFilter { exclude: boolean; field: TextField; text: string }

export const MAX_FILTER_LENGTH = 4000;
/** The server allows 1,024 bytes and 16 * in one pattern, and 256 patterns in one search. */
const MAX_TERM_BYTES = 1024, MAX_STARS = 16, MAX_TERMS = 100, MAX_DEPTH = 20;
const QUOTES = "\"“”„";
const PREFIX = new RegExp(`^(${textFields.join("|")}):`, "i");
const escaped = (char: string) => "*?\\".includes(char) ? "\\" + char : char;

type Token = { kind: "(" | ")" | "OR" | "AND" | "NOT" } | { kind: "field"; field: TextField } | { kind: "term"; pattern: string };
export class FilterSyntaxError extends Error {}
function fail(message: string): never { throw new FilterSyntaxError(message); }

function tokenize(text: string): Token[] {
  const tokens: Token[] = [];
  let at = 0;
  while (at < text.length) {
    const char = text[at];
    if (/\s/.test(char)) { at++; continue; }
    if (char === "(" || char === ")") { tokens.push({ kind: char }); at++; continue; }
    if (char === "|") { tokens.push({ kind: "OR" }); at++; continue; }
    // A dash on its own, as in "part - name", is text.
    if (char === "-" && at + 1 < text.length && !/[\s)|]/.test(text[at + 1])) { tokens.push({ kind: "NOT" }); at++; continue; }
    const prefix = PREFIX.exec(text.slice(at));
    if (prefix) { tokens.push({ kind: "field", field: prefix[1].toLowerCase() as TextField }); at += prefix[0].length; continue; }
    let pattern = "", inner = 0;
    const start = at;
    for (; at < text.length; at++) {
      const char = text[at];
      if (QUOTES.includes(char)) {
        for (at++; ; at++) {
          if (at >= text.length) fail("A quotation mark is not closed. Add another \" at the end of the exact words.");
          if (QUOTES.includes(text[at])) break;
          if (text[at] === "\\" && at + 1 < text.length && (QUOTES + "\\").includes(text[at + 1])) at++;
          pattern += escaped(text[at]);
        }
      } else if (/[\s|]/.test(char) || (char === ")" && !inner)) break;
      else if (char === "\\" && at + 1 < text.length && (QUOTES + "\\*?()|-").includes(text[at + 1])) pattern += escaped(text[++at]);
      else {
        inner += Number(char === "(") - Number(char === ")");
        pattern += char === "\\" ? "\\\\" : char;
      }
    }
    const word = text.slice(start, at);
    if (word === "OR" || word === "AND" || word === "NOT") tokens.push({ kind: word });
    else tokens.push({ kind: "term", pattern });
  }
  return tokens;
}

/** `surely` makes a file without a value count as "does not match", so that leaving out a sender keeps files without one. */
function condition(field: TextField, pattern: string, surely: boolean): MemberExpr {
  let value = normalizePredicateText(field, pattern);
  if (field === "extension") value = value.replace(/^\./, "");
  if (!value.replace(/\*/g, "") && !value.includes("\\*")) fail("Add at least one letter or digit to each word. A * alone, or empty quotation marks, match everything.");
  if (new TextEncoder().encode(value).length > MAX_TERM_BYTES) fail("One of the words is too long.");
  if (value.replace(/\\./g, "").replace(/\*+/g, "*").split("*").length - 1 > MAX_STARS) fail(`One word can have at most ${MAX_STARS} *.`);
  const leaf: MemberExpr = { node: "leaf", value: { op: "matches", field, value } };
  return surely ? { node: "and", value: [{ node: "not", value: { node: "leaf", value: { op: "is_unknown", field } } }, leaf] } : leaf;
}

/** Reads a filter as typed. Throws a `FilterSyntaxError` whose message tells the reader what to change. */
export function parseFilter({ text, field, exclude }: TextFilter): MemberExpr {
  if (text.length > MAX_FILTER_LENGTH) fail("The filter is too long.");
  const tokens = tokenize(text);
  if (!tokens.length) fail("Type at least one word.");
  if (tokens.filter(token => token.kind === "term").length > MAX_TERMS) fail(`A filter can have at most ${MAX_TERMS} words.`);
  let at = 0;
  const peek = () => tokens[at]?.kind;
  function any(field: TextField, negated: boolean, depth: number): MemberExpr {
    const parts = [all(field, negated, depth)];
    while (peek() === "OR") { at++; parts.push(all(field, negated, depth)); }
    return parts.length === 1 ? parts[0] : { node: "or", value: parts };
  }
  function all(field: TextField, negated: boolean, depth: number): MemberExpr {
    const parts = [item(field, negated, depth)];
    while (at < tokens.length && peek() !== "OR" && peek() !== ")") {
      if (peek() === "AND") at++;
      parts.push(item(field, negated, depth));
    }
    return parts.length === 1 ? parts[0] : { node: "and", value: parts };
  }
  function item(field: TextField, negated: boolean, depth: number): MemberExpr {
    if (depth > MAX_DEPTH) fail("The filter has too many brackets inside each other.");
    const before = tokens[at - 1]?.kind, token = tokens[at++];
    switch (token?.kind) {
      case "term": return condition(field, token.pattern, negated);
      case "NOT": return { node: "not", value: item(field, true, depth + 1) };
      case "field": return item(token.field, negated, depth + 1);
      case "(": {
        const inside = any(field, negated, depth + 1);
        if (peek() !== ")") fail("A bracket is not closed. Add a ), or put quotation marks around a ( that is part of the text.");
        at++;
        return inside;
      }
      default:
        if (before === "(" ) fail("There is nothing between the brackets.");
        if (before === "OR" || before === "AND" || before === "NOT") fail(`Add a word after ${before}. To find the word itself, write "${before}".`);
        if (before === "field") fail("Add a word after the colon.");
        if (token?.kind === ")") fail("There is a ) without a ( before it. Put quotation marks around it if it is part of the text.");
        return fail(`Add a word before ${token?.kind ?? "the end"}. To find the word itself, write "${token?.kind ?? ""}".`);
    }
  }
  const expr = any(field, exclude, 0);
  if (at < tokens.length) fail("There is a ) without a ( before it. Put quotation marks around it if it is part of the text.");
  return exclude ? { node: "not", value: expr } : expr;
}

/** The condition on one text field that `condition` made, or null. */
function readCondition(expr: MemberExpr): { field: TextField; value: string } | null {
  if (expr.node === "and" && expr.value.length === 2) {
    const [known, leaf] = expr.value;
    if (known.node !== "not" || known.value.node !== "leaf" || known.value.value.op !== "is_unknown") return null;
    const read = leaf.node === "leaf" ? readCondition(leaf) : null;
    return read?.field === known.value.value.field ? read : null;
  }
  if (expr.node !== "leaf" || expr.value.op !== "matches") return null;
  const { field, value } = expr.value;
  return textFields.some(known => known === field) ? { field: field as TextField, value } : null;
}

/** Writes a pattern the way a reader types it. */
function writeTerm(value: string): string {
  const pieces: { literal: boolean; text: string }[] = [];
  for (let i = 0; i < value.length; i++) {
    const literal = value[i] !== "*" && value[i] !== "?";
    const char = value[i] === "\\" && i + 1 < value.length ? value[++i] : value[i];
    const last = pieces.at(-1);
    if (last?.literal === literal) last.text += char;
    else pieces.push({ literal, text: char });
  }
  return pieces.map(({ literal, text }, i) => {
    if (!literal) return text;
    const plain = !/[\s()|*?\\"“”„]/.test(text) && !(i === 0 && (text.startsWith("-") || PREFIX.test(text))) &&
      !(pieces.length === 1 && ["AND", "OR", "NOT"].includes(text));
    return plain ? text : `"${text.replace(/[\\"“”„]/g, "\\$&")}"`;
  }).join("");
}

/** The filter that a condition came from, to show it and to change it. Null for a condition that no text filter makes. */
export function readFilter(expr: MemberExpr): TextFilter | null {
  const exclude = expr.node === "not";
  let field: TextField | undefined;
  /** `within`: 0 is a whole filter, 1 a part of OR, 2 a part of AND, 3 what follows NOT. */
  function write(expr: MemberExpr, within: number): string | null {
    const term = readCondition(expr);
    if (term) {
      field ??= term.field;
      return (term.field === field ? "" : term.field + ":") + writeTerm(term.value);
    }
    if (expr.node === "leaf") return null;
    if (expr.node === "not") {
      const inside = write(expr.value, 3);
      return inside && (within === 3 ? `(-${inside})` : "-" + inside);
    }
    if (!expr.value.length) return null;
    const level = expr.node === "or" ? 1 : 2;
    const parts = expr.value.map(part => write(part, level));
    if (parts.includes(null)) return null;
    const text = parts.join(expr.node === "or" ? " OR " : " ");
    return within >= level && within > 0 ? `(${text})` : text;
  }
  const text = write(exclude ? expr.value : expr, 0);
  return text === null || !field ? null : { exclude, field, text };
}

/** Letters that always fit into one condition. */
export const MAX_TEXT = 200;
/** The condition that a field contains exactly this text, whatever characters it has. Up to `MAX_TEXT` letters. */
export function containsText(field: TextField, text: string): MemberExpr {
  return condition(field, [...text.trim()].map(escaped).join(""), false);
}

/** Adds a condition to those of a search. */
export function addCondition(selector: MemberExpr | null, expr: MemberExpr): MemberExpr {
  const parts = selector?.node === "and" ? selector.value : selector ? [selector] : [];
  const all = [...parts.filter(part => JSON.stringify(part) !== JSON.stringify(expr)), expr];
  // A list of its own keeps a single "and" filter in one piece.
  return all.length === 1 && expr.node !== "and" ? expr : { node: "and", value: all };
}

const NAMES_A_FIELD = new RegExp(`(^|[\\s(])-?(${textFields.join("|")}):\\S`, "i");
/** What is typed into the search at the top. With a field in it, such as `sender:alice`, it is a filter, and otherwise words. */
export function readSearch(text: string): { phrase: string; filter: MemberExpr | null } {
  if (NAMES_A_FIELD.test(text) && text.length <= MAX_FILTER_LENGTH) {
    try { return { phrase: "", filter: parseFilter({ exclude: false, field: "filename", text }) }; }
    catch (error) { if (!(error instanceof FilterSyntaxError)) throw error; }
  }
  return { phrase: text, filter: null };
}
