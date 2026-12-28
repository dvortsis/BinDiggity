const UNITS = ["B", "KB", "MB", "GB", "TB", "PB"];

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

/** A moment in the reader's time zone, to the minute. */
export function formatTime(at: number): string {
  return new Date(at).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });
}

/** How long ago, in one unit: "now", "5 min ago", "3 h ago", "12 d ago". The exact moment belongs in the tooltip. */
export function relativeAge(at: number, now = Date.now()): string {
  const minutes = Math.floor((now - at) / 60_000);
  if (minutes < 1) return "now";
  if (minutes < 60) return `${minutes} min ago`;
  if (minutes < 48 * 60) return `${Math.floor(minutes / 60)} h ago`;
  return `${Math.floor(minutes / 1440).toLocaleString()} d ago`;
}
