import { useEffect, useRef, useState } from "react";
import { errorText, type ApiClient } from "../api";
import type { CrawlEstimateDto, DurableJobDto, HeaderCrawlPayload } from "../contracts";
import { formatBytes } from "./format";

export type FollowResult = Awaited<ReturnType<ApiClient["createGroup"]>>;
export type CrawlOptions = Omit<HeaderCrawlPayload, "group_name" | "group_id" | "epoch_id" | "confirmed_headers">;

type OnQueued = (job: DurableJobDto) => void;
interface MeasuredCrawl {
  payload: HeaderCrawlPayload;
  estimate: CrawlEstimateDto | null;
}
interface PendingCrawls {
  crawls: MeasuredCrawl[];
  onQueued: OnQueued;
}

export function roughDuration(seconds: number) {
  const [size, unit] = seconds >= 172_800 ? [86_400, "day"] : seconds >= 7_200 ? [3_600, "hour"] : [60, "minute"];
  const count = Math.max(1, Math.round(seconds / size));
  return `${count.toLocaleString()} ${unit}${count === 1 ? "" : "s"}`;
}

/** Queue header crawls, asking first when the server says one is very large. */
export function useCrawlQueue(client: ApiClient) {
  const [pending, setPending] = useState<PendingCrawls | null>(null);

  /** Queues the same crawl at several providers. One question covers all of them. */
  async function queueAll(follows: FollowResult[], options: CrawlOptions, onQueued: OnQueued) {
    setPending(null);
    const crawls = await Promise.all(follows.map(async ({ group: { group_name, group_id }, epoch_id }) => {
      const payload: HeaderCrawlPayload = { ...options, group_name, group_id, epoch_id };
      // Without an answer from the provider, queue it anyway: the job waits for the
      // provider, and the server refuses a very large crawl that nobody confirmed.
      return { payload, estimate: await client.estimateCrawl(payload).catch(() => null) };
    }));
    if (crawls.some(crawl => crawl.estimate?.confirmation_required)) {
      setPending({ crawls, onQueued });
      return false;
    }
    for (const { payload } of crawls) onQueued(await enqueueCrawl(client, payload));
    return true;
  }

  return {
    queue: (follow: FollowResult, options: CrawlOptions, onQueued: OnQueued) => queueAll([follow], options, onQueued),
    queueAll,
    dismiss: () => setPending(null),
    pendingGroup: pending?.crawls[0].payload.group_name,
    prompt: pending && <CrawlPrompt key={pending.crawls[0].payload.group_name} {...pending} client={client} close={() => setPending(null)} />,
  };
}

/** A second recrawl at the same provider would read the same headers, so it joins the first. */
function enqueueCrawl(client: ApiClient, payload: HeaderCrawlPayload) {
  return client.enqueueJob({ kind: "header_crawl", payload, ...(payload.recrawl && { dedupe_key: `recrawl:${payload.epoch_id}` }) });
}

function CrawlPrompt({ client, crawls, onQueued, close }: PendingCrawls & { client: ApiClient; close: () => void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const cancel = useRef<HTMLButtonElement>(null);
  // What is queued already when a later one fails.
  const queued = useRef(new Set<MeasuredCrawl>());
  useEffect(() => cancel.current?.focus(), []);
  const estimates = crawls.map(crawl => crawl.estimate).filter(estimate => estimate !== null);
  const sum = (key: "headers" | "seconds" | "catalog_bytes") => estimates.reduce((total, estimate) => total + estimate[key], 0);

  async function start() {
    setBusy(true);
    setError("");
    try {
      for (const crawl of crawls) {
        if (queued.current.has(crawl)) continue;
        const { payload, estimate } = crawl;
        onQueued(await enqueueCrawl(client, estimate ? { ...payload, confirmed_headers: estimate.headers } : payload));
        queued.current.add(crawl);
      }
      close();
    } catch (err) {
      setError(errorText(err, "The crawl was not queued. Try again."));
      setBusy(false);
    }
  }

  return <div role="group" aria-label={`Confirm large crawl of ${crawls[0].payload.group_name}`} className="confirm-box">
    <span>This crawl covers <strong>{sum("headers").toLocaleString()} headers</strong>. Expect
      about {roughDuration(sum("seconds"))} and {formatBytes(sum("catalog_bytes"))} of disk space, or more with a slow
      provider. For a quicker start, cancel and choose fewer headers.</span>
    <button type="button" className="confirm-default-btn" disabled={busy} onClick={start}>Start large crawl</button>
    <button type="button" ref={cancel} disabled={busy} onClick={close}>Cancel</button>
    {error && <span role="alert">{error}</span>}
  </div>;
}
