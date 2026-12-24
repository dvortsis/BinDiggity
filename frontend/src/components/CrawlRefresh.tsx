import { useId, useState } from "react";
import type { ApiClient } from "../api";
import type { WorkScheduleResponse } from "../contracts";
import { useOperation } from "./FileDetails";
import { formatBytes } from "./format";

export const MIN_HEADERS = 1_000;
export const MAX_HEADERS = 10_000_000;
const DEFAULT_HEADERS = 500_000;
/** Rough catalog growth, the same figure as the server's size estimates. */
const BYTES_PER_HEADER = 400;

const day = new Intl.DateTimeFormat(undefined, { dateStyle: "medium" });

function share(covered: number, articles: number) {
  const percent = articles > 0 ? covered / articles * 100 : 0;
  if (percent > 0 && percent < 0.1) return "less than 0.1%";
  // Never claims all of it while something is missing.
  return `${(Math.floor(Math.min(percent, 99.9) * 10) / 10).toLocaleString()}%`;
}

/** How far back a followed newsgroup has been read. Empty until a refresh has looked. */
export function readBackText(group: WorkScheduleResponse["groups"][number]): string {
  const { read_back: read, keep_days, reading_older } = group;
  if (!read) return reading_older ? "Reading older posts" : "";
  if (read.reached === "start") return "The whole newsgroup has been read";
  if (read.reached === "keep_limit" && keep_days !== null && keep_days <= (read.keep_days ?? 0)) {
    return `Read back to your limit of ${keep_days} day${keep_days === 1 ? "" : "s"}`;
  }
  const reach = read.oldest_post_utc === null ? "" : ` back to ${day.format(new Date(read.oldest_post_utc * 1000))}`;
  return `Read${reach}, ${share(read.covered, read.articles)} of the newsgroup${reading_older ? ", reading older posts now" : ""}`;
}

/** How much each refresh reads, and whether it goes on to older posts. */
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
  const valid = unlimited || (Number.isInteger(headers) && headers >= MIN_HEADERS && headers <= MAX_HEADERS);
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
      <p id={hint} className="muted">{!valid ? `Enter a whole number from ${MIN_HEADERS.toLocaleString()} to ${MAX_HEADERS.toLocaleString()}, or choose No limit.`
        : unlimited ? "One crawl follows another until everything is read. A huge newsgroup can fill the drive, so older posts stop when less than 5 GB is free."
        : `New posts come first, then older ones. Each refresh of a newsgroup can add about ${formatBytes(headers * BYTES_PER_HEADER)} to the catalog.`}</p>
      {data.older_hold === "low_disk" && <p role="status">Older posts wait: less than 5 GB is free on the drive that holds the catalog.</p>}
      {op.error && <p role="alert">{op.error}</p>}
      {changed && <button className="primary-btn" disabled={!valid}>Save refresh settings</button>}
    </fieldset>
  </form>;
}
