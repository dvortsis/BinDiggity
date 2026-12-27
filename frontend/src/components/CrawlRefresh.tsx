import { useId, useState } from "react";
import type { ApiClient } from "../api";
import type { DecimalId, GroupReadBackDto, GroupScheduleDto, GroupSourceDto, ProviderDto, WorkScheduleResponse } from "../contracts";
import { useOperation } from "./FileDetails";
import { formatBytes, formatDay, plural } from "./format";
import { off } from "./tip";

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

/** How far a newsgroup has been read, at one account. */
export interface SourceReach {
  endpoint_id: DecimalId;
  name: string;
  /** Everything there is, everything up to the limit in its settings, a part, or not looked at yet. */
  state: "all" | "limit" | "part" | "unknown";
  covered: number;
  /** All headers of the newsgroup there. Null until a refresh has looked. */
  articles: number | null;
  /** "81.5%", or empty while it is not known. */
  share: string;
  /** The day of the oldest posts that were crawled. Empty before the first crawl. */
  back: string;
  /** The same in a sentence. Empty before the first look. */
  text: string;
}

export function sourceReach(source: GroupSourceDto, keep_days: number | null, name: string): SourceReach {
  const { read_back: read, endpoint_id } = source;
  const state = !read ? "unknown" : read.reached === "start" ? "all" : reachedLimit(read, keep_days) ? "limit" : "part";
  return { endpoint_id, name, state, covered: !read ? 0 : state === "all" ? read.articles : read.covered, articles: read?.articles ?? null,
    share: !read ? "" : state === "all" ? "100%" : share(read.covered, read.articles), back: crawledBackTo(source), text: readBackText(source, keep_days) };
}

/** The accounts that a newsgroup is crawled from, the one that has read the most first. Each one numbers the same posts in its own way,
 *  so their headers are never added up. */
export function groupReach({ sources, keep_days }: GroupScheduleDto, providers: readonly ProviderDto[] | null): SourceReach[] {
  const part = (reach: SourceReach) => reach.state === "all" ? 1 : reach.articles ? reach.covered / reach.articles : -1;
  return sources.filter(source => source.used).map(source =>
    sourceReach(source, keep_days, providers?.find(p => p.endpoint_id === source.endpoint_id)?.name ?? `Provider ${source.endpoint_id}`))
    .sort((a, b) => part(b) - part(a));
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
      <label>Headers per refresh<input type="number" min={MIN_HEADERS} max={MAX_HEADERS} step="1" required disabled={unlimited} {...off(unlimited && "Untick “No limit” to enter a number")}
        aria-describedby={hint} aria-invalid={!valid || undefined} value={count} onChange={e => setCount(e.target.value)} /></label>
      <label className="check-row"><input type="checkbox" checked={unlimited} onChange={e => setUnlimited(e.target.checked)} /> No limit</label>
      <label className="check-row"><input type="checkbox" checked={older} onChange={e => setOlder(e.target.checked)} /> Keep reading older posts until the whole newsgroup is covered</label>
      <p id={hint} className="muted">{!valid ? headerProblem
        : unlimited ? "Reads on until it has everything. A huge newsgroup can fill the drive, so older posts stop when less than 5 GB is free."
        : `Up to about ${formatBytes(headers * BYTES_PER_HEADER)} more in the catalog for each refresh of a newsgroup.`}</p>
      {data.older_hold === "low_disk" && <p role="status">Older posts wait: less than 5 GB is free on the drive that holds the catalog.</p>}
      {op.error && <p role="alert">{op.error}</p>}
      {changed && <button className="primary-btn" disabled={!valid} {...off(!valid && headerProblem)}>Save default refresh</button>}
    </fieldset>
  </form>;
}
