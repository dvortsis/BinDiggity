import type { DurableJobDto } from "../contracts";

export interface CrawlSummary {
  running: number;
  queued: number;
  /** Headers read by the running crawls, and how many they will read. Null while one of them does not know yet. */
  done: number;
  total: number | null;
  /** Whole percent, rounded down so that it says 100 only at the end. Null without a total. */
  percent: number | null;
  /** One line for each running crawl. */
  lines: string[];
}

function groupName(job: DurableJobDto): string {
  try {
    const { group_name } = JSON.parse(job.payload_json) as { group_name?: unknown };
    if (typeof group_name === "string" && group_name) return group_name;
  } catch { /* The kind of the job is enough. */ }
  return "Crawl";
}
const share = (done: number, total: number) => Math.floor(Math.min(1, done / total) * 100);
const known = (job: DurableJobDto) => job.progress_total !== null && job.progress_total > 0;

/** The running crawls together, for the indicator in the top bar. */
export function summarizeCrawls(jobs: readonly DurableJobDto[] | null): CrawlSummary {
  const crawls = (jobs ?? []).filter(job => job.kind === "header_crawl");
  const running = crawls.filter(job => job.state === "running");
  const done = running.reduce((sum, job) => sum + job.progress_done, 0);
  const total = running.length && running.every(known) ? running.reduce((sum, job) => sum + job.progress_total!, 0) : null;
  return {
    running: running.length, queued: crawls.filter(job => job.state === "queued").length, done, total,
    percent: total === null ? null : share(done, total),
    lines: running.map(job => `${groupName(job)}: ` + (known(job)
      ? `${share(job.progress_done, job.progress_total!)}%, ${job.progress_done.toLocaleString()} of ${job.progress_total!.toLocaleString()} headers`
      : job.progress_done ? `${job.progress_done.toLocaleString()} headers` : "starting")),
  };
}
