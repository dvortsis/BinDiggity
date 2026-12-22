import { useEffect, useRef, useState } from "react";
import { errorText, type ApiClient } from "../api";
import type { CrawlEstimateDto, DurableJobDto, HeaderCrawlPayload } from "../contracts";
import { formatBytes } from "./StorageBackupPanel";

export type FollowResult = Awaited<ReturnType<ApiClient["createGroup"]>>;
export type CrawlOptions = Omit<HeaderCrawlPayload, "group_name" | "group_id" | "epoch_id" | "confirmed_headers">;

interface PendingCrawl {
  payload: HeaderCrawlPayload;
  estimate: CrawlEstimateDto;
  onQueued: (job: DurableJobDto) => void;
}

export function roughDuration(seconds: number) {
  const [size, unit] = seconds >= 172_800 ? [86_400, "day"] : seconds >= 7_200 ? [3_600, "hour"] : [60, "minute"];
  const count = Math.max(1, Math.round(seconds / size));
  return `${count.toLocaleString()} ${unit}${count === 1 ? "" : "s"}`;
}

/** Queue header crawls, asking first when the server says one is very large. */
export function useCrawlQueue(client: ApiClient) {
  const [pending, setPending] = useState<PendingCrawl | null>(null);

  async function queue(follow: FollowResult, options: CrawlOptions, onQueued: PendingCrawl["onQueued"]) {
    setPending(null);
    const { group_name, group_id } = follow.group;
    const payload: HeaderCrawlPayload = { ...options, group_name, group_id, epoch_id: follow.epoch_id };
    // Without an answer from the provider, queue it anyway: the job waits for the
    // provider, and the server refuses a very large crawl that nobody confirmed.
    const estimate = await client.estimateCrawl(payload).catch(() => null);
    if (estimate?.confirmation_required) {
      setPending({ payload, estimate, onQueued });
      return false;
    }
    onQueued(await client.enqueueJob({ kind: "header_crawl", payload }));
    return true;
  }

  return {
    queue,
    dismiss: () => setPending(null),
    pendingGroup: pending?.payload.group_name,
    prompt: pending && <CrawlPrompt key={pending.payload.group_name} {...pending} client={client} close={() => setPending(null)} />,
  };
}

function CrawlPrompt({ client, payload, estimate, onQueued, close }: PendingCrawl & { client: ApiClient; close: () => void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const cancel = useRef<HTMLButtonElement>(null);
  useEffect(() => cancel.current?.focus(), []);

  async function start() {
    setBusy(true);
    setError("");
    try {
      onQueued(await client.enqueueJob({ kind: "header_crawl", payload: { ...payload, confirmed_headers: estimate.headers } }));
      close();
    } catch (err) {
      setError(errorText(err, "The crawl was not queued. Try again."));
      setBusy(false);
    }
  }

  return <div role="group" aria-label={`Confirm large crawl of ${payload.group_name}`} className="confirm-box">
    <span>This crawl covers <strong>{estimate.headers.toLocaleString()} headers</strong>. Expect
      about {roughDuration(estimate.seconds)} and {formatBytes(estimate.catalog_bytes)} of disk space, or more with a slow
      provider. For a quicker start, cancel and choose a recent window in Crawl options.</span>
    <button type="button" className="confirm-default-btn" disabled={busy} onClick={start}>Start large crawl</button>
    <button type="button" ref={cancel} disabled={busy} onClick={close}>Cancel</button>
    {error && <span role="alert">{error}</span>}
  </div>;
}
