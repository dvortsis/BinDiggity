/** The start of one part of a name, long enough to tell it from the same part of the others. */
function start(part: string, others: readonly string[]): string {
  let length = 1;
  for (const other of others) {
    let same = 0;
    while (same < part.length && part[same] === other[same]) same++;
    length = Math.max(length, same + 1);
  }
  return part.slice(0, length);
}

/**
 * A newsgroup name with its first `count` parts cut to their beginnings, such as "a.b.pictures.trains" for 2.
 * `known` holds the names that it can be mistaken for. Where another one would look the same, the part that
 * differs keeps as many letters as it takes: "a.b.so.nature" beside "a.b.se.nature".
 */
export function shortGroupName(name: string, count: number, known: readonly string[] = []): string {
  const parts = name.split(".");
  const cut = Math.min(count, parts.length - 1);
  if (cut <= 0) return name;
  const alike = known.filter(other => other !== name).map(other => other.split(".")).filter(other =>
    other.length === parts.length && other.every((part, i) => i < cut ? part[0] === parts[i][0] : part === parts[i]));
  // Each name that looks the same differs in one of the cut parts. The last such part tells them apart.
  const apart = parts.map(() => [] as string[]);
  for (const other of alike) {
    const at = parts.reduce((last, part, i) => part === other[i] ? last : i, -1);
    if (at >= 0) apart[at].push(other[at]);
  }
  return parts.map((part, i) => i < cut ? start(part, apart[i]) : part).join(".");
}

/** The fullest form that fits, by a measure of its width. The last part loses its middle only when nothing else is left to shorten. */
export function fitGroupName(name: string, known: readonly string[], fits: (text: string) => boolean): string {
  const parts = name.split(".").length;
  let short = name;
  for (let count = 0; count < parts; count++) {
    short = shortGroupName(name, count, known);
    if (fits(short)) return short;
  }
  const last = short.lastIndexOf(".") + 1, head = short.slice(0, last), tail = short.slice(last);
  for (let kept = tail.length - 1; kept >= 4; kept--) {
    const text = head + tail.slice(0, Math.ceil(kept / 2)) + "…" + tail.slice(-Math.floor(kept / 2));
    if (fits(text)) return text;
  }
  return short;
}
