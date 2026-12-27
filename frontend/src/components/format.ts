import type { ContentType, TotalSizeDto } from "../contracts";

const UNITS = ["B", "KB", "MB", "GB", "TB", "PB"];

/**
 * How far the files of the content types are counted: not at all, only the newest ones, or about right because hidden and
 * cross-posted files count too. Nothing means that the numbers are exact.
 */
export type CountsState = "none" | "newest" | "about";
/** The number for a tab or a menu, or null when there is none to show. */
export function typeCount(files: number | undefined, state?: CountsState): string | null {
  if (state === "none" || (state === "newest" && !files)) return "…";
  if (files === undefined) return null;
  return (state === "about" && files ? "~" : "") + shortCount(files) + (state === "newest" ? "+" : "");
}

/** The exact number behind `typeCount`, for its tooltip. */
export function typeCountTip(files: number | undefined, state?: CountsState): string | undefined {
  if (state === "none" || (state === "newest" && !files)) return "Counting…";
  if (files === undefined) return undefined;
  const exact = plural(files, "file");
  return state === "newest" ? `${exact} so far. Still counting…` : state === "about" ? `About ${exact}. Hidden and cross-posted files count too.` : exact;
}

/** The files of a group: "12 files", or "12+ files" while only the newest ones are counted. */
export function filesInGroup(files: number, pending?: boolean): string {
  return pending ? `${files.toLocaleString()}+ files` : plural(files, "file");
}

/** The size of many files: "~1.2 GB" when a part of it goes by the posts, "at least 1.2 GB" when some sizes are missing. Null when nothing is known. */
export function totalSize(size: TotalSizeDto): string | null {
  const estimated = size.estimated_bytes ?? 0, bytes = size.total_known_bytes + estimated;
  return bytes > 0 ? (size.unknown_size_count ? "at least " : estimated ? "~" : "") + formatBytes(bytes) : null;
}

/** A size with three digits at most, so that sizes below each other are easy to compare. */
export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "Unknown";
  let value = bytes;
  let unit = 0;
  while (value >= 999.5 && unit < UNITS.length - 1) {
    value /= 1000;
    unit++;
  }
  const maximumFractionDigits = unit === 0 || value >= 100 ? 0 : value >= 10 ? 1 : 2;
  return `${value.toLocaleString(undefined, { maximumFractionDigits })} ${UNITS[unit]}`;
}

/** A moment in the user's time zone, to the minute. */
export function formatUtc(secs: number): string {
  return Number.isFinite(secs) ? new Date(secs * 1000).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" }) : "Unknown";
}

export function formatDay(secs: number): string {
  return Number.isFinite(secs) ? new Date(secs * 1000).toLocaleDateString(undefined, { dateStyle: "medium" }) : "Unknown";
}

/** The readable part of a posted sender, such as "Name" in `Name <name@example.com>` or `name@example.com (Name)`. */
export function senderName(sender: string): string {
  const named = /^\s*"?([^"<]*?)"?\s*<[^>]*>\s*$/.exec(sender)?.[1] || /^\s*\S+@\S+\s*\((.+)\)\s*$/.exec(sender)?.[1];
  return named?.trim() || sender.trim();
}

/**
 * A count in a row, a tab or a bar: "9,161" and "161.1K". Every such place uses this one, so that the same count looks the same
 * everywhere. The exact number belongs in its tooltip.
 */
export function shortCount(count: number): string {
  return count < 10_000 ? count.toLocaleString() : count.toLocaleString(undefined, { notation: "compact", maximumFractionDigits: 1 });
}

export function plural(count: number, one: string, many = one + "s"): string {
  return `${count.toLocaleString()} ${count === 1 ? one : many}`;
}

/** The content types as titles. */
export const TYPE_NAMES: Record<ContentType, string> = { photos: "Photos", videos: "Videos", archives: "Archives", nzb: "NZB", unidentified: "Unidentified" };
/** The same inside a sentence, such as "12 NZB files". */
export const typeWords = (type: ContentType) => type === "nzb" ? "NZB files" : type;
