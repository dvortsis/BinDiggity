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

const OPEN_TO_CLOSE: Record<string, string> = {
  "(": ")", "<": ">", "[": "]", "{": "}",
  "\u201c": "\u201d", "\u00ab": "\u00bb", "\uff08": "\uff09",
  "\uff1c": "\uff1e", "\uff3b": "\uff3d", "\u3010": "\u3011", "\uff5b": "\uff5d",
};
const CLOSE_CHARS = new Set(Object.values(OPEN_TO_CLOSE));
const INVISIBLE_SENDER_CHARS = /[\u00AD\u200B-\u200F\u202A-\u202E\u2060\u2066-\u2069\uFEFF]/g;
const SENDER_ENTITIES: Record<string, string> = {
  "&nbsp;": " ",
  "&lt;": "<", "&#60;": "<", "&#x3c;": "<",
  "&gt;": ">", "&#62;": ">", "&#x3e;": ">",
  "&quot;": "\"", "&#34;": "\"", "&#x22;": "\"",
  "&apos;": "'", "&#39;": "'", "&#x27;": "'",
  "&amp;": "&", "&#38;": "&", "&#x26;": "&",
};

function cleanSenderText(raw: string): string {
  return raw.replace(/&(?:[a-z]+|#\d+|#x[\da-f]+);/gi, entity => SENDER_ENTITIES[entity.toLowerCase()] ?? entity)
    .replace(INVISIBLE_SENDER_CHARS, "").replace(/\s+/g, " ").trim();
}

// Decode after extracting the name so encoded punctuation cannot change the address parsing.
function decodeSenderWords(name: string): string {
  if (!name.includes("=?")) return name;
  const word = /( *)=\?(utf-8|iso-8859-1|us-ascii)\?([qb])\?([^\s?]+)\?=/gi;
  let previousEnd = -1;
  return name.replace(word, (match, space: string, charset: string, encoding: string, payload: string, offset: number) => {
    try {
      const isQ = encoding.toLowerCase() === "q";
      if (isQ && (/[^\x21-\x7e]/.test(payload) || /=(?![\da-f]{2})/i.test(payload))) return match;
      const bytes = isQ
        ? payload.replace(/_/g, " ").replace(/=([\da-f]{2})/gi, (_, hex) => String.fromCharCode(parseInt(hex, 16)))
        : atob(payload);
      // Each character of the binary string already corresponds to its Latin-1 code point.
      let decoded = bytes;
      if (/[^\x00-\x7f]/.test(bytes)) {
        if (charset.toLowerCase() === "us-ascii") return match;
        if (charset.toLowerCase() === "utf-8") {
          decoded = new TextDecoder("utf-8", { fatal: true }).decode(Uint8Array.from(bytes, c => c.charCodeAt(0)));
        }
      }
      // RFC 2047 §6.2 ignores whitespace only between successfully decoded words.
      const prefix = offset === previousEnd ? "" : space;
      previousEnd = offset + match.length;
      return prefix + decoded;
    } catch {
      return match;
    }
  }).replace(INVISIBLE_SENDER_CHARS, "").replace(/\s+/g, " ").trim();
}

function isSenderDelim(c: string): boolean {
  return /\s/.test(c) || c in OPEN_TO_CLOSE || CLOSE_CHARS.has(c) || c === "\"" || c === "," || c === ";";
}

function scanSenderDoubleQuoted(s: string, start: number): number {
  let escaped = false;
  for (let i = start + 1; i < s.length; i++) {
    const c = s[i];
    if (escaped) escaped = false;
    else if (c === "\\") escaped = true;
    else if (c === "\"") return i + 1;
  }
  return -1;
}

function scanSenderSingleQuoted(s: string, start: number, close: string): number {
  for (let i = start + 1; i < s.length; i++) {
    if (s[i] === close) {
      return i + 1 === s.length || isSenderDelim(s[i + 1]) ? i + 1 : -1;
    }
  }
  return -1;
}

function scanSenderBracket(s: string, start: number): number {
  const close = OPEN_TO_CLOSE[s[start]];
  if (!close) return -1;
  const stack = [close];
  let inQuote = false;
  let escaped = false;
  for (let i = start + 1; i < s.length; i++) {
    const c = s[i];
    if (inQuote) {
      if (escaped) escaped = false;
      else if (c === "\\") escaped = true;
      else if (c === "\"") inQuote = false;
      continue;
    }
    if (c === "\"") inQuote = true;
    else if (c in OPEN_TO_CLOSE) stack.push(OPEN_TO_CLOSE[c]);
    else if (CLOSE_CHARS.has(c)) {
      if (stack.pop() !== c) return -1;
      if (stack.length === 0) return i + 1;
    }
  }
  return -1;
}

function unescapeSenderQuoted(s: string): string {
  return s.replace(/\\(["\\])/g, "$1");
}

function peelSenderWrappers(raw: string): string {
  let s = raw.trim();
  for (;;) {
    s = s.trim();
    if (s.startsWith("\\\"")) {
      const end = s.indexOf("\\\"", 2);
      if (end !== -1 && end + 2 === s.length) { s = unescapeSenderQuoted(s.slice(2, end)); continue; }
    }
    if (s.startsWith("\"") && scanSenderDoubleQuoted(s, 0) === s.length) {
      s = unescapeSenderQuoted(s.slice(1, -1));
      continue;
    }
    if ((s.startsWith("'") && scanSenderSingleQuoted(s, 0, "'") === s.length)
      || (s.startsWith("\u2018") && scanSenderSingleQuoted(s, 0, "\u2019") === s.length)) {
      s = s.slice(1, -1);
      continue;
    }
    if (s.length > 0 && s[0] in OPEN_TO_CLOSE && scanSenderBracket(s, 0) === s.length) {
      s = s.slice(1, -1);
      continue;
    }
    return s.replace(/\s+/g, " ").trim();
  }
}

/** The readable part of a posted sender, such as "Name" in `Name <name@example.com>` or `name@example.com (Name)`. */
export function senderName(sender: string): string {
  const name = parseSender(sender).replace(/\s+/gu, " ").trim();
  // Preserve ambiguous mailboxes, literal entities and malformed encoded words.
  if (/@|=\?|^&\S+;$/.test(name)) return name;
  const edge = /[\s"'\x60()[\]{}<>«»“”‘’*~|_-]/u;
  let first = 0, last = name.length;
  while (first < last && edge.test(name[first])) first++;
  while (last > first && edge.test(name[last - 1])) {
    const tail = name.slice(first, last);
    if (/(?:\(.*\)|\[.*\]|\{.*\}|<.*>|«.*»|“.*”|".*")$/.test(tail)) break;
    last--;
  }
  return name.slice(first, last) || name;
}

function parseSender(sender: string): string {
  const cleaned = cleanSenderText(sender);
  if (!cleaned.includes("@")) return decodeSenderWords(cleaned);
  const s = peelSenderWrappers(cleaned);
  let i = 0;
  let plain = "";
  let addr: string | null = null;
  const phrases: string[] = [];
  const pending: string[] = [];
  const pushPhrase = (list: string[], phrase: string) => {
    const trimmed = phrase.trim();
    if (trimmed && list[list.length - 1]?.toLowerCase() !== trimmed.toLowerCase()) list.push(trimmed);
  };
  const flushPending = () => {
    if (pending.length) { pushPhrase(phrases, pending.join(" ")); pending.length = 0; }
  };
  const flushPlain = () => {
    if (!plain) return true;
    const token = plain;
    plain = "";
    if (token.includes("@")) {
      const bare = token.replace(/^mailto:/i, "");
      if (addr !== null && addr.toLowerCase() !== bare.toLowerCase()) return false;
      addr = bare;
      flushPending();
    } else {
      pending.push(token);
    }
    return true;
  };
  while (i < s.length) {
    const c = s[i];
    if (/\s/.test(c)) {
      if (!flushPlain()) return sender.trim();
      i++;
    } else if (c === ";" && (plain.slice(plain.lastIndexOf("&")).toLowerCase() + c) in SENDER_ENTITIES) {
      // A literal entity left by one pass (e.g. &amp;lt;) is part of the name.
      plain += c;
      i++;
    } else if (c === "," || c === ";" || CLOSE_CHARS.has(c)) {
      return sender.trim();
    } else if (c in OPEN_TO_CLOSE) {
      if (!flushPlain()) return sender.trim();
      const end = scanSenderBracket(s, i);
      if (end === -1) return sender.trim();
      const inner = peelSenderWrappers(s.slice(i + 1, end - 1));
      if (inner) {
        if (inner.includes("@")) {
          const bare = inner.replace(/^mailto:/i, "");
          if (addr !== null && addr.toLowerCase() !== bare.toLowerCase()) return sender.trim();
          addr = bare;
          flushPending();
        } else {
          flushPending();
          pushPhrase(phrases, inner);
        }
      }
      i = end;
    } else if (c === "\"") {
      if (!flushPlain()) return sender.trim();
      const end = scanSenderDoubleQuoted(s, i);
      if (end === -1) return sender.trim();
      if (s[end] === "@") {
        let domEnd = end + 1;
        while (domEnd < s.length && !isSenderDelim(s[domEnd])) domEnd++;
        const bare = unescapeSenderQuoted(s.slice(i + 1, end - 1)) + s.slice(end, domEnd);
        if (addr !== null && addr.toLowerCase() !== bare.toLowerCase()) return sender.trim();
        addr = bare;
        flushPending();
        i = domEnd;
      } else {
        const inner = peelSenderWrappers(unescapeSenderQuoted(s.slice(i + 1, end - 1)));
        if (inner) {
          if (inner.includes("@")) {
            const bare = inner.replace(/^mailto:/i, "");
            if (addr !== null && addr.toLowerCase() !== bare.toLowerCase()) return sender.trim();
            addr = bare;
            flushPending();
          } else {
            flushPending();
            pushPhrase(phrases, inner);
          }
        }
        i = end;
      }
    } else if (s.startsWith("\\\"", i) && s.indexOf("\\\"", i + 2) !== -1) {
      if (!flushPlain()) return sender.trim();
      const end = s.indexOf("\\\"", i + 2);
      const inner = peelSenderWrappers(unescapeSenderQuoted(s.slice(i + 2, end)));
      if (inner) {
        if (inner.includes("@")) {
          const bare = inner.replace(/^mailto:/i, "");
          if (addr !== null && addr.toLowerCase() !== bare.toLowerCase()) return sender.trim();
          addr = bare;
          flushPending();
        } else {
          flushPending();
          pushPhrase(phrases, inner);
        }
      }
      i = end + 2;
    } else if ((c === "'" || c === "\u2018") && !plain) {
      const end = scanSenderSingleQuoted(s, i, c === "'" ? "'" : "\u2019");
      if (end !== -1) {
        const inner = peelSenderWrappers(s.slice(i + 1, end - 1));
        if (inner) {
          if (inner.includes("@")) {
            const bare = inner.replace(/^mailto:/i, "");
            if (addr !== null && addr.toLowerCase() !== bare.toLowerCase()) return sender.trim();
            addr = bare;
            flushPending();
          } else {
            flushPending();
            pushPhrase(phrases, inner);
          }
        }
        i = end;
      } else {
        plain += c;
        i++;
      }
    } else {
      plain += c;
      i++;
    }
  }
  if (!flushPlain()) return sender.trim();
  flushPending();
  return decodeSenderWords(phrases.join(" ") || addr || sender.trim());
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
