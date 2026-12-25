import { useEffect, useId, useState } from "react";
import { type ApiClient, errorText } from "../api";
import type { CrawlDirection, CrawlEstimateDto, DecimalId, NewsgroupDto, ProviderDto } from "../contracts";
import { roughDuration, useCrawlQueue, type CrawlOptions, type FollowResult } from "./crawlQueue";
import { useOperation } from "./FileDetails";
import { formatBytes } from "./format";

interface Props {
  client: ApiClient;
  group: NewsgroupDto;
  providers: ProviderDto[];
  /** Those that the newsgroup is not crawled from unless they are chosen here. */
  unused: DecimalId[];
  refresh: () => void;
  onJobChanged: () => void;
  onTransfers: (id: DecimalId) => void;
}
type Scope = "new" | "newest" | "dates" | "range" | "full";
type Checked = { options: CrawlOptions } | { problem: string };

const olderCounts = [[50000, "50K"], [250000, "250K"], [1000000, "1M"]] as const;
const GB = 1e9;

export const wholeNumber = (text: string) => {
  const value = Number(text);
  return text.trim() && Number.isSafeInteger(value) && value >= 1 ? value : null;
};

/** Start of a local calendar day in Unix seconds, `days` after the one given. */
export function dayStart(date: string, days = 0) {
  const [year, month, day] = date.split("-").map(Number);
  const time = new Date(year, month - 1, day + days).getTime();
  return date && Number.isFinite(time) ? Math.floor(time / 1000) : null;
}

export function GroupCrawl({ client, group, providers, unused, onJobChanged, onTransfers, refresh }: Props) {
  const [provider, setProvider] = useState((providers.find(p => !unused.includes(p.endpoint_id)) ?? providers[0]).endpoint_id);
  const [confirmed, setConfirmed] = useState<FollowResult | null>(null);
  const [job, setJob] = useState<{ id: DecimalId; direction: CrawlDirection } | null>(null);
  const [scope, setScope] = useState<Scope>(group.followed ? "new" : "newest");
  const [newest, setNewest] = useState("50000");
  const [from, setFrom] = useState("");
  const [to, setTo] = useState("");
  const [rangeStart, setRangeStart] = useState("");
  const [rangeEnd, setRangeEnd] = useState("");
  const [limit, setLimit] = useState("");
  const [backfillCount, setBackfillCount] = useState(50000);
  const problemId = useId();
  const op = useOperation();
  const crawl = useCrawlQueue(client);
  const available = providers.some(p => p.endpoint_id === provider);
  const followed = group.followed || !!confirmed;

  const limitGb = Number(limit);
  const limitProblem = limit.trim() && !(limitGb > 0 && Number.isFinite(limitGb)) ? "Enter a catalog size above 0 GB, or leave it empty." : "";
  const limitOption: CrawlOptions = limit.trim() ? { stop_at_catalog_bytes: Math.round(limitGb * GB) } : {};

  function check(): Checked {
    if (limitProblem) return { problem: limitProblem };
    if (scope === "newest") {
      const count = wholeNumber(newest);
      return count ? { options: { initial_window: count, ...limitOption } } : { problem: "Enter how many headers to read." };
    }
    if (scope === "dates") {
      const since = dayStart(from), until = to ? dayStart(to, 1) : null;
      if (since === null) return { problem: "Choose the first day." };
      if (until !== null && until <= since) return { problem: "The last day must not be before the first." };
      return { options: { since_utc: since, ...(until === null ? {} : { until_utc: until }), ...limitOption } };
    }
    if (scope === "range") {
      const start = wholeNumber(rangeStart), end = wholeNumber(rangeEnd);
      if (!start || !end || end < start) {
        return { problem: "Enter article numbers from 1. The last must not be below the first." };
      }
      return { options: { range_start: start, range_end: end, ...limitOption } };
    }
    return { options: { ...(scope === "full" ? { backfill: true, initial_window: 0 } : { refresh: true }), ...limitOption } };
  }
  const checked = check();
  const problem = "problem" in checked ? checked.problem : "";

  function change(update: () => void) {
    update();
    setJob(null);
    crawl.dismiss();
  }

  function enqueue(options: CrawlOptions) {
    return op.run(async () => {
      const follow = confirmed ?? await client.createGroup({ endpoint_id: provider, group_name: group.group_name, followed: true });
      setConfirmed(follow);
      if (!group.followed) refresh();
      await crawl.queue(follow, options, queued => {
        setJob({ id: queued.job_id, direction: options.direction ?? "forward" });
        onJobChanged();
      });
    });
  }

  return <div className="group-crawl">
    <div className="field-row">
      <label>Provider <select value={available ? provider : ""} disabled={op.busy}
        onChange={e => change(() => { setProvider(e.target.value); setConfirmed(null); })}>
        {!available && <option value="">Choose a provider</option>}
        {providers.map(p => <option key={p.endpoint_id} value={p.endpoint_id}>{p.name}</option>)}</select></label>
      <label>What to crawl <select value={scope} disabled={op.busy} onChange={e => change(() => setScope(e.target.value as Scope))}>
        {group.followed && <option value="new">New posts, then older ones</option>}
        <option value="newest">Newest headers</option><option value="dates">Dates</option>
        <option value="range">Article range</option><option value="full">Full group</option>
      </select></label>
      {scope === "newest" && <label>Number of headers <input type="number" min="1" step="1" value={newest} disabled={op.busy}
        aria-describedby={problem ? problemId : undefined} onChange={e => change(() => setNewest(e.target.value))} /></label>}
      {scope === "dates" && <>
        <label>From <input type="date" value={from} max={to || undefined} disabled={op.busy}
          aria-describedby={problem ? problemId : undefined} onChange={e => change(() => setFrom(e.target.value))} /></label>
        <label>To (optional) <input type="date" value={to} min={from || undefined} disabled={op.busy}
          aria-describedby={problem ? problemId : undefined} onChange={e => change(() => setTo(e.target.value))} /></label>
        <small>Posters set these dates, so a few headers outside them can be included.</small>
      </>}
      {scope === "range" && <>
        <label>First article <input type="number" min="1" value={rangeStart} disabled={op.busy}
          aria-describedby={problem ? problemId : undefined} onChange={e => change(() => setRangeStart(e.target.value))} /></label>
        <label>Last article <input type="number" min="1" value={rangeEnd} disabled={op.busy}
          aria-describedby={problem ? problemId : undefined} onChange={e => change(() => setRangeEnd(e.target.value))} /></label>
      </>}
      <label>Stop when the catalog reaches (GB) <input type="number" min="0" step="any" placeholder="No limit" value={limit} disabled={op.busy}
        aria-invalid={!!limitProblem || undefined} aria-describedby={problem ? problemId : undefined}
        onChange={e => change(() => setLimit(e.target.value))} /></label>
    </div>
    {problem ? <p className="muted" role="status" id={problemId}>{problem}</p>
      : "options" in checked && <CrawlSize client={client} groupName={group.group_name} provider={provider} follow={confirmed} options={checked.options} />}
    <div className="form-actions">
      <button type="button" className="primary-btn" aria-label={(followed ? "Crawl now " : "Follow and crawl ") + group.group_name}
        disabled={!available || op.busy || !!problem || job?.direction === "forward"}
        onClick={() => { if ("options" in checked) void enqueue(checked.options); }}>
        {followed ? "Crawl now" : "Follow and crawl"}</button>
    </div>
    {followed && <>
      <div className="field-row">
        <label>Load older posts <select value={backfillCount} disabled={op.busy} onChange={e => change(() => setBackfillCount(Number(e.target.value)))}>
          {olderCounts.map(([count, label]) => <option key={count} value={count}>{label} headers</option>)}
        </select></label>
        <button type="button" aria-label={"Crawl older headers " + group.group_name} disabled={!available || op.busy || !!limitProblem || job?.direction === "backward"}
          onClick={() => enqueue({ direction: "backward", backfill_count: backfillCount, ...limitOption })}>Crawl older headers</button>
      </div>
    </>}
    {crawl.prompt}
    {job && <div><button onClick={() => onTransfers(job.id)}>Show in Queue</button></div>}
    {op.error && <p role="alert">{op.error}</p>}
  </div>;
}

export function CrawlSize({ client, groupName, provider, follow, options }: {
  client: ApiClient; groupName: string; provider: DecimalId; follow: FollowResult | null; options: CrawlOptions;
}) {
  const request = JSON.stringify({ group_name: groupName, endpoint_id: provider,
    ...(follow && { group_id: follow.group.group_id, epoch_id: follow.epoch_id }), ...options });
  const [answer, setAnswer] = useState<{ request: string; estimate: CrawlEstimateDto | string } | null>(null);
  const [found, setFound] = useState<{ request: string; share: number } | null>(null);
  useEffect(() => {
    const stop = new AbortController();
    // Each answer costs the provider a connection, so wait until typing stops.
    const timer = setTimeout(async () => {
      const estimate = await client.estimateCrawl(JSON.parse(request), {
        signal: stop.signal,
        onSearching: share => { if (!stop.signal.aborted) setFound({ request, share }); },
      }).catch((err: unknown) => errorText(err, "The provider did not answer."));
      if (!stop.signal.aborted) setAnswer({ request, estimate });
    }, 500);
    return () => { stop.abort(); clearTimeout(timer); };
  }, [client, request]);

  const estimate = answer?.request === request ? answer.estimate : undefined;
  return <p className="muted" role="status">{estimate === undefined
      ? found?.request === request ? `Finding these dates at your provider… ${Math.round(found.share * 100)}%` : "Checking the size…"
    : typeof estimate === "string" ? `The size is unknown. ${estimate}`
    : describe(estimate, options.stop_at_catalog_bytes)}</p>;
}

function describe(estimate: CrawlEstimateDto, stopAt?: number) {
  const { headers, seconds, catalog_bytes, catalog_total_bytes, volume_free_bytes } = estimate;
  if (headers === 0) return "Everything that this provider lists has been read. To look for missing files, recrawl the group.";
  const after = catalog_total_bytes + catalog_bytes;
  return [
    `${headers.toLocaleString()} header${headers === 1 ? "" : "s"}, estimated at ${seconds < 60 ? "under a minute" : `about ${roughDuration(seconds)}`} and ${formatBytes(catalog_bytes)}.`,
    estimate.speed_measured ? "" : "The time is a cautious guess until a crawl from this provider has been measured.",
    `The catalog is ${formatBytes(catalog_total_bytes)} and ${formatBytes(volume_free_bytes)} is free.`,
    stopAt !== undefined && after > stopAt ? "The crawl will probably stop at your limit before it finishes." : "",
    catalog_bytes > volume_free_bytes ? "This probably needs more space than is free." : "",
  ].filter(Boolean).join(" ");
}
