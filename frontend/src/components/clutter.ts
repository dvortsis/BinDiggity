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

/** The preset travels with the list, but never edits the user's saved filters. */
export function catalogQuery({ ast, phrase, branch, clutter }: BrowseQuery) {
  const extra = clutter?.selector;
  const member_selector: MemberExpr | null = extra && ast.member_selector
    ? { node: "and", value: [ast.member_selector, extra] } : extra ?? ast.member_selector;
  return { ast: extra ? { ...ast, member_selector } : ast, search_phrase: phrase, branch,
    ...(clutter?.max_crosspost_groups && { max_crosspost_groups: clutter.max_crosspost_groups }) };
}
