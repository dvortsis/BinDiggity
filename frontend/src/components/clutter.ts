import type { MemberExpr, UsenetQolSettings } from "../contracts";
import type { BrowseQuery } from "./BrowseQueryControls";

export interface ClutterFilter {
  selector: MemberExpr | null;
  max_crosspost_groups?: number;
}

/** Keep unknown sizes and extensions visible. Only known clutter is excluded. */
export function clutterFilter(settings?: UsenetQolSettings["clutter_hygiene"]): ClutterFilter | undefined {
  if (!settings?.enabled) return;
  const parts: MemberExpr[] = [];
  if (settings.hide_tiny_files) parts.push({ node: "or", value: [
    { node: "leaf", value: { field: "size_bytes", op: "is_unknown" } },
    { node: "leaf", value: { field: "size_bytes", op: "gte_i64", value: settings.tiny_file_max_bytes + 1 } },
  ] });
  if (settings.hide_companion_junk && settings.companion_extensions.length) {
    const extensions = settings.companion_extensions.map((value): MemberExpr =>
      ({ node: "leaf", value: { field: "extension", op: "eq", value } }));
    parts.push({ node: "or", value: [
      { node: "leaf", value: { field: "extension", op: "is_unknown" } },
      { node: "not", value: { node: "or", value: extensions } },
    ] });
  }
  return { selector: parts.length > 1 ? { node: "and", value: parts } : parts[0] ?? null,
    ...(settings.hide_crosspost_floods && { max_crosspost_groups: settings.max_crosspost_groups }) };
}

function isTinyClutter(expr: MemberExpr): boolean {
  return expr.node === "or" && expr.value.length === 2
    && expr.value[0].node === "leaf" && expr.value[0].value.op === "is_unknown" && expr.value[0].value.field === "size_bytes"
    && expr.value[1].node === "leaf" && expr.value[1].value.op === "gte_i64" && expr.value[1].value.field === "size_bytes";
}

function isCompanionClutter(expr: MemberExpr): boolean {
  return expr.node === "or" && expr.value.length === 2
    && expr.value[0].node === "leaf" && expr.value[0].value.op === "is_unknown" && expr.value[0].value.field === "extension"
    && expr.value[1].node === "not" && expr.value[1].value.node === "or"
    && expr.value[1].value.value.length > 0
    && expr.value[1].value.value.every(part => part.node === "leaf" && part.value.op === "eq" && part.value.field === "extension");
}

/** Separate clutter clauses embedded in a saved list job from the user's own filters. */
export function stripClutter(
  selector: MemberExpr | null,
  maxCrosspost?: number,
): { selector: MemberExpr | null; clutter?: ClutterFilter } {
  const user: MemberExpr[] = [];
  const clutterParts: MemberExpr[] = [];
  const visit = (expr: MemberExpr) => {
    if (isTinyClutter(expr) || isCompanionClutter(expr)) clutterParts.push(expr);
    else if (expr.node === "and") expr.value.forEach(visit);
    else user.push(expr);
  };
  if (selector) visit(selector);
  const clutterSelector = clutterParts.length > 1
    ? ({ node: "and", value: clutterParts } as MemberExpr)
    : clutterParts[0] ?? null;
  const clutter = clutterSelector || maxCrosspost
    ? { selector: clutterSelector, ...(maxCrosspost && { max_crosspost_groups: maxCrosspost }) }
    : undefined;
  return {
    selector: user.length > 1 ? { node: "and", value: user } : user[0] ?? null,
    clutter,
  };
}

/** The preset travels with the list, but never edits the user's saved filters. */
export function catalogQuery({ ast, phrase, branch, clutter }: BrowseQuery) {
  const extra = clutter?.selector;
  const member_selector: MemberExpr | null = extra && ast.member_selector
    ? { node: "and", value: [ast.member_selector, extra] } : extra ?? ast.member_selector;
  return { ast: extra ? { ...ast, member_selector } : ast, search_phrase: phrase, branch,
    ...(clutter?.max_crosspost_groups && { max_crosspost_groups: clutter.max_crosspost_groups }) };
}
