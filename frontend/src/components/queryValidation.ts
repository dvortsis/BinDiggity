import { MEDIA_LABELS } from "./mediaFields";
import { buildDefaultQueryAst, type ContentType, type MemberExpr, type QueryAst } from "../contracts";

const fields = ["sender", "subject", "filename", "extension", "post_date_utc", "size_bytes", "group_name",
  "completeness", "availability", "set_tag", "content_type", ...Object.keys(MEDIA_LABELS)];
const numericMedia = Object.keys(MEDIA_LABELS).filter(field => !field.endsWith("_codec"));
const numeric = ["post_date_utc", "size_bytes", ...numericMedia];
const record = (v: unknown): v is Record<string, unknown> => !!v && typeof v === "object" && !Array.isArray(v);
const keys = (v: Record<string, unknown>, ...names: string[]) => Object.keys(v).length === names.length && names.every(k => Object.hasOwn(v, k));

export function decimalId(v: unknown): v is string {
  if (typeof v !== "string" || !/^0*[1-9]\d{0,18}$/.test(v)) return false;
  return BigInt(v) <= 9223372036854775807n;
}

export function isMemberExpr(expr: unknown, depth = 0): expr is MemberExpr {
  if (depth > 100 || !record(expr) || !keys(expr, "node", "value")) return false;
  const { node, value } = expr;
  if (node === "not") return isMemberExpr(value, depth + 1);
  if (node === "and" || node === "or") return Array.isArray(value) && value.every(v => isMemberExpr(v, depth + 1));
  if (node !== "leaf" || !record(value) || typeof value.field !== "string" || !fields.includes(value.field)) return false;
  const { op, field } = value;
  if (op === "is_unknown" || op === "is_not_applicable" || op === "has_conflict") return keys(value, "op", "field");
  if (!keys(value, "op", "field", "value")) return false;
  if (op === "gte_i64" || op === "lte_i64") return numeric.includes(field) && Number.isSafeInteger(value.value);
  if (op === "matches") return ["sender", "subject", "filename", "extension"].includes(field) && typeof value.value === "string" && /[^*]/.test(value.value);
  if (op === "none_in_collection") return field === "group_name" && typeof value.value === "string";
  // Categories match one exact media number as text, such as a frame rate.
  if (op === "eq" && numericMedia.includes(field)) return typeof value.value === "string" && /^\d+$/.test(value.value);
  return (op === "eq" || op === "contains") && !numeric.includes(field) && typeof value.value === "string";
}

function validGate(expr: unknown, depth = 0): boolean {
  if (depth > 100 || !record(expr) || !keys(expr, "node", "value")) return false;
  if (expr.node === "set_tag_eq") return typeof expr.value === "string";
  if (expr.node === "not") return validGate(expr.value, depth + 1);
  if (expr.node === "and" || expr.node === "or") return Array.isArray(expr.value) && expr.value.every(v => validGate(v, depth + 1));
  return ["any_member", "all_members_non_empty", "none_members"].includes(String(expr.node)) && isMemberExpr(expr.value);
}

export function readSavedQuery(json: string): QueryAst {
  const raw: unknown = JSON.parse(json);
  if (!record(raw) || raw.semantic_version !== 1) throw new Error("Unsupported saved query version.");
  if (typeof raw.content_type !== "string" || !["photos", "videos", "archives", "nzb", "unidentified"].includes(raw.content_type)) {
    throw new Error("Invalid saved content type.");
  }
  const defaults = buildDefaultQueryAst(raw.content_type as ContentType);
  const ast = { ...defaults, ...raw, evaluated_at_utc_secs: defaults.evaluated_at_utc_secs } as QueryAst;
  const scope = ast.scope;
  const validScope = scope && (scope.scope === "followed_groups" ||
    ((scope.scope === "group" || scope.scope === "set") && decimalId(scope.value)) ||
    (scope.scope === "virtual_groups" && Array.isArray(scope.value) && scope.value.every(decimalId)));
  if (!validScope || !["files", "sets"].includes(ast.projection) ||
    !Array.isArray(ast.sort_keys) || !ast.sort_keys.every(s => s && fields.includes(s.field) &&
      ["asc", "desc"].includes(s.direction) && ["unknown_first", "unknown_last"].includes(s.null_ordering)) ||
    !Array.isArray(ast.hierarchy_keys) || !ast.hierarchy_keys.every(k => fields.includes(k)) ||
    (ast.member_selector !== null && !isMemberExpr(ast.member_selector)) || (ast.set_gate !== null && !validGate(ast.set_gate)) ||
    typeof ast.hide_known_incomplete !== "boolean" || typeof ast.include_singletons_in_sets !== "boolean" ||
    !Number.isInteger(ast.page_size) || ast.page_size <= 0 || !Number.isInteger(ast.timezone_offset_secs)) throw new Error("Malformed saved query.");
  return ast;
}

/**
 * Sender, subject and extension are stored lowercased by the catalog and
 * predicates compare exactly, so text typed with a capital letter would never
 * match. Fold those operands the same way before they reach the server.
 */
export function normalizePredicateText(field: string, value: string): string {
  return ["sender", "subject", "extension", "video_codec", "audio_codec"].includes(field) ? value.toLowerCase() : value;
}
