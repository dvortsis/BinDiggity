import { useId, useState } from "react";
import type { ApiClient } from "../api";
import type { GroupReadBackDto, GroupScheduleDto, GroupSourceDto, ProviderDto, WorkScheduleResponse } from "../contracts";
import { useOperation } from "./FileDetails";
import { formatBytes, formatDay, plural } from "./format";

export const MIN_HEADERS = 1_000;
export const MAX_HEADERS = 10_000_000;
export const DEFAULT_HEADERS = 500_000;
export const validHeaders = (count: number) => Number.isInteger(count) && count >= MIN_HEADERS && count <= MAX_HEADERS;
export const headerProblem = `Enter a whole number from ${MIN_HEADERS.toLocaleString()} to ${MAX_HEADERS.toLocaleString()}, or choose No limit.`;
/** Rough catalog growth, the same figure as the server's size estimates. */
const BYTES_PER_HEADER = 400;

function share(covered: number, articles: number) {
  const percent = articles > 0 ? covered / articles * 100 : 0;
  if (percent > 0 && percent < 0.1) return "less than 0.1%";
  // Never claims all of it while something is missing.
  return `${(Math.floor(Math.min(percent, 99.9) * 10) / 10).toLocaleString()}%`;
}

/** The day of the oldest posts crawled from one provider. Empty before the first crawl. */
export function crawledBackTo({ oldest_post_utc, read_back }: GroupSourceDto): string {
  const oldest = oldest_post_utc ?? read_back?.oldest_post_utc;
  return oldest == null ? "" : formatDay(oldest);
}

/** The same for all providers together. They are named where they differ. */
export function groupCrawledBackText({ sources }: GroupScheduleDto, providers: readonly ProviderDto[] | null): string {
  const reached = sources.filter(source => source.used).map(source => ({ day: crawledBackTo(source), name: providers?.find(p => p.endpoint_id === source.endpoint_id)?.name }))
    .filter(source => source.day);
  if (!reached.length) return "";
  const same = reached.every(source => source.day === reached[0].day);
  return `Crawled back to ${same ? reached[0].day : reached.map(({ day, name }) => name ? `${day} at ${name}` : day).join(" and ")}`;
}

/** How much of a followed newsgroup has been read at one provider. Empty until a refresh has looked. */
export function readBackText({ read_back: read, reading_older }: GroupSourceDto, keep_days: number | null): string {
  if (!read) return reading_older ? "Reading older posts" : "";
  if (read.reached === "start") return "The whole newsgroup has been read";
  if (reachedLimit(read, keep_days)) return `Read back to your limit of ${plural(keep_days!, "day")}`;
  return `${share(read.covered, read.articles)} of the newsgroup read${reading_older ? ", reading older posts now" : ""}`;
}

const reachedLimit = (read: GroupReadBackDto, keep_days: number | null) =>
  read.reached === "keep_limit" && keep_days !== null && keep_days <= (read.keep_days ?? 0);

/** Whether older posts are left to read at this provider. False until a refresh has looked. */
export const olderLeft = ({ read_back: read }: GroupSourceDto, keep_days: number | null) =>
  !!read && read.reached !== "start" && !reachedLimit(read, keep_days);

/** The same for all providers together. */
export function groupReadBackText({ sources, keep_days }: GroupScheduleDto): string {
  const looked = sources.filter(source => source.used && (source.read_back || source.reading_older));
  if (looked.length < 2) return looked.length ? readBackText(looked[0], keep_days) : "";
  const texts = new Set(looked.map(source => readBackText(source, keep_days)));
  if (texts.size === 1) return [...texts][0];
  const reads = looked.flatMap(source => source.read_back ?? []);
  if (!looked.some(source => olderLeft(source, keep_days) || source.reading_older)) return `Read as far back as you keep posts, at ${looked.length} providers`;
  const sum = (key: "covered" | "articles") => reads.reduce((total, read) => total + read[key], 0);
  return `${share(sum("covered"), sum("articles"))} read, at ${looked.length} providers together`;
}

/** How much each refresh reads, and whether it goes on to older posts, for newsgroups without their own setting. */
export function RefreshSettings({ client, data, onSaved }: {
  client: ApiClient; data: WorkScheduleResponse; onSaved: (data: WorkScheduleResponse) => void;
}) {
  const { headers_per_refresh, read_older } = data.schedule;
  return <RefreshForm key={`${headers_per_refresh} ${read_older}`} {...{ client, data, onSaved }} />;
}

function RefreshForm({ client, data, onSaved }: Parameters<typeof RefreshSettings>[0]) {
  const { headers_per_refresh: saved, read_older } = data.schedule;
  const hint = useId();
  const op = useOperation();
  const [count, setCount] = useState(String(saved ?? DEFAULT_HEADERS));
  const [unlimited, setUnlimited] = useState(saved === null);
  const [older, setOlder] = useState(read_older);
  const headers = Number(count);
  const valid = unlimited || validHeaders(headers);
  const limit = unlimited ? null : headers;
  const changed = limit !== saved || older !== read_older;
  return <form aria-label="Headers per refresh" onSubmit={e => {
    e.preventDefault();
    if (valid) void op.run(async () => onSaved(await client.updateCrawlRefresh({ headers_per_refresh: limit, read_older: older })));
  }}>
    <fieldset className="provider-fields" disabled={op.busy}>
      <label>Headers per refresh<input type="number" min={MIN_HEADERS} max={MAX_HEADERS} step="1" required disabled={unlimited}
        aria-describedby={hint} aria-invalid={!valid || undefined} value={count} onChange={e => setCount(e.target.value)} /></label>
      <label className="check-row"><input type="checkbox" checked={unlimited} onChange={e => setUnlimited(e.target.checked)} /> No limit</label>
      <label className="check-row"><input type="checkbox" checked={older} onChange={e => setOlder(e.target.checked)} /> Keep reading older posts until the whole newsgroup is covered</label>
      <p id={hint} className="muted">{!valid ? headerProblem
        : unlimited ? "One crawl follows another until everything is read. A huge newsgroup can fill the drive, so older posts stop when less than 5 GB is free."
        : `New posts come first, then older ones. Each refresh of a newsgroup can add about ${formatBytes(headers * BYTES_PER_HEADER)} to the catalog.`}</p>
      {data.older_hold === "low_disk" && <p role="status">Older posts wait: less than 5 GB is free on the drive that holds the catalog.</p>}
      {op.error && <p role="alert">{op.error}</p>}
      {changed && <button className="primary-btn" disabled={!valid}>Save default refresh</button>}
    </fieldset>
  </form>;
}
