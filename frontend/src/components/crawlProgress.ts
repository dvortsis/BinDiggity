import type { DurableJobDto } from "../contracts";
import { formatDay } from "./format";

export interface CrawlSummary {
  running: number;
  queued: number;
  /** Headers read by the running crawls, and how many they will read. Null while one of them does not know yet. */
  done: number;
  total: number | null;
  /** Whole percent, rounded down so that it says 100 only at the end. Null without a total. */
  percent: number | null;
  /** The newsgroups that they read. Each provider has its own crawl of a group. */
  groups: number;
  /** The new files that the running crawls found, by kind. */
  finds: CrawlFind[];
  /** What to say while they have read something and found nothing. Empty otherwise. */
  nothingFound: string;
  /** Minutes since the last news from any running crawl, once that is long. */
  quietMinutes: number;
  /** Queued crawls that wait until their provider answers again. */
  waitingForProvider: number;
  /** One line for each running crawl. */
  lines: string[];
}

export function groupName(job: DurableJobDto): string {
  try {
    const { group_name } = JSON.parse(job.payload_json) as { group_name?: unknown };
    if (typeof group_name === "string" && group_name) return group_name;
  } catch { /* The kind of the job is enough. */ }
  return "Crawl";
}

type Outcome = Record<string, unknown>;
/** New files by kind, in the order in which they are listed. */
const KINDS = [["photos", "new photo"], ["videos", "new video"], ["archives", "new archive"], ["nzb", "new NZB file"], ["unidentified", "new unidentified file"]] as const;
/** What only a recrawl can report: in any other crawl, most parts belong to files that it found itself. */
const REPAIRS = [["parts", "missing part"], ["identified", "newly identified file"]] as const;

export type FindKind = (typeof KINDS | typeof REPAIRS)[number][0];
export interface CrawlFind {
  kind: FindKind;
  count: number;
  /** Its words for this count, such as "new photos". */
  name: string;
}

/** Whether a crawl reads headers on record again, to find missing posts. */
export function isRecrawl(job: DurableJobDto): boolean {
  if (job.kind !== "header_crawl") return false;
  try { return (JSON.parse(job.payload_json) as { recrawl?: unknown }).recrawl === true; } catch { return false; }
}

const day = (utc: unknown) => typeof utc === "number" ? formatDay(utc) : "";

/** Which headers a crawl reads, in words. Empty for any other job. */
export function crawlScope(job: DurableJobDto): string {
  if (job.kind !== "header_crawl") return "";
  let asked: Record<string, unknown>;
  try { asked = JSON.parse(job.payload_json); } catch { return "Crawl"; }
  const since = day(asked.since_utc), until = typeof asked.until_utc === "number" ? day(asked.until_utc - 1) : "";
  const newest = typeof asked.initial_window === "number" && asked.initial_window > 0 ? asked.initial_window : 0;
  const part = since ? `posts from ${since}${until ? ` to ${until}` : " on"}` : asked.range_start ? `articles ${Number(asked.range_start).toLocaleString()} to ${Number(asked.range_end).toLocaleString()}` : "";
  if (asked.recrawl === true) return `Recrawl of ${part || (newest ? `the newest ${newest.toLocaleString()} headers` : "everything")}`;
  if (part) return part[0].toUpperCase() + part.slice(1);
  if (asked.direction === "backward") return "Older posts";
  if (asked.refresh === true || asked.then_older === true) return "New posts, then older ones";
  if (asked.max_articles) return "New posts";
  if (asked.backfill === true) return "The full group";
  return newest ? `The newest ${newest.toLocaleString()} headers` : "New posts";
}

/** What a crawl has found so far. The server writes it to the job while the crawl runs. */
export function outcomeOf(job: DurableJobDto): Outcome | null {
  if (job.kind !== "header_crawl") return null;
  try {
    const { outcome } = JSON.parse(job.payload_json) as { outcome?: unknown };
    return outcome && typeof outcome === "object" ? outcome as Outcome : null;
  } catch { return null; }
}

/** Headers that a crawl has read, without those that its provider lacks. */
export function headersRead(job: DurableJobDto): number {
  return Number(outcomeOf(job)?.headers) || 0;
}

const sumOf = (outcomes: readonly Outcome[], key: string) => outcomes.reduce((total, one) => total + (Number(one[key]) || 0), 0);

function findsIn(outcomes: readonly Outcome[], recrawl: boolean): CrawlFind[] {
  return [...KINDS, ...(recrawl ? REPAIRS : [])].map(([kind, name]) => ({ kind, count: sumOf(outcomes, kind), name }))
    .filter(find => find.count > 0).map(find => find.count === 1 ? find : { ...find, name: find.name + "s" });
}

function nothingText(outcomes: readonly Outcome[], { ended, recrawl }: { ended: boolean; recrawl: boolean }): string {
  if (!sumOf(outcomes, "headers")) return "";
  return recrawl ? ended ? "Nothing was missing" : "Nothing missing so far" : ended ? "No new files" : "No new files yet";
}

function findsText(outcomes: readonly Outcome[], kind: { ended: boolean; recrawl: boolean }): string {
  if (!sumOf(outcomes, "headers")) return "";
  return findsIn(outcomes, kind.recrawl).map(({ count, name }) => `${count.toLocaleString()} ${name}`).join(", ") || nothingText(outcomes, kind);
}

const outcomesOf = (jobs: readonly DurableJobDto[]) => jobs.map(outcomeOf).filter(one => one !== null);
const allRecrawl = (jobs: readonly DurableJobDto[]) => jobs.length > 0 && jobs.every(isRecrawl);

/** The new files that these crawls found together, such as "640 new photos, 31 new videos".
 *  Empty until one has read something. `ended` is for crawls that find nothing more. */
export function foundText(jobs: readonly DurableJobDto[], ended = false): string {
  return findsText(outcomesOf(jobs), { ended, recrawl: allRecrawl(jobs) });
}

/** The same as counts, for a place that draws them with icons. */
export function crawlFinds(jobs: readonly DurableJobDto[], ended = false): Pick<CrawlSummary, "finds" | "nothingFound"> {
  const outcomes = outcomesOf(jobs), recrawl = allRecrawl(jobs), finds = findsIn(outcomes, recrawl);
  return { finds, nothingFound: finds.length ? "" : nothingText(outcomes, { ended, recrawl }) };
}

/** What a recrawl found, for one that is known without its job. */
export function recrawlText(outcome: object, ended: boolean): string {
  return findsText([outcome as Outcome], { ended, recrawl: true });
}
const share = (done: number, total: number) => Math.floor(Math.min(1, done / total) * 100);
const known = (job: DurableJobDto) => job.progress_total !== null && job.progress_total > 0;

/** The server writes the progress about once a second, so a running crawl without news for a minute stands out. */
export function quietMinutes(job: DurableJobDto, nowUtc: number | null | undefined): number {
  return nowUtc == null ? 0 : Math.max(0, Math.floor((nowUtc - job.updated_at_utc) / 60));
}

/** The running crawls together, for the indicator in the top bar and the counts in the bottom bar.
 *  `nowUtc` is the server's time when it listed the jobs. */
export function summarizeCrawls(jobs: readonly DurableJobDto[] | null, nowUtc?: number | null): CrawlSummary {
  const crawls = (jobs ?? []).filter(job => job.kind === "header_crawl");
  const running = crawls.filter(job => job.state === "running");
  const done = running.reduce((sum, job) => sum + job.progress_done, 0);
  const total = running.length && running.every(known) ? running.reduce((sum, job) => sum + job.progress_total!, 0) : null;
  const outcomes = outcomesOf(running), recrawl = allRecrawl(running);
  const finds = findsIn(outcomes, recrawl);
  return {
    running: running.length, queued: crawls.filter(job => job.state === "queued").length, done, total,
    percent: total === null ? null : share(done, total),
    groups: new Set(running.map(groupName)).size,
    quietMinutes: running.length ? Math.min(...running.map(job => quietMinutes(job, nowUtc))) : 0,
    waitingForProvider: crawls.filter(job => job.state === "queued" && job.failure_class === "transient_remote").length,
    finds, nothingFound: finds.length ? "" : nothingText(outcomes, { ended: false, recrawl }),
    lines: running.map(job => `${groupName(job)}: ` + [known(job)
      ? `${share(job.progress_done, job.progress_total!)}%, ${job.progress_done.toLocaleString()} of ${job.progress_total!.toLocaleString()} headers`
      : job.progress_done ? `${job.progress_done.toLocaleString()} headers` : "starting", quietMinutes(job, nowUtc) > 0 && `no news for ${quietMinutes(job, nowUtc)} min`, foundText([job])].filter(Boolean).join(", ")),
  };
}

export const DAY_SECS = 86_400;
export interface CrawlDay {
  /** Crawls that ended in the last 24 hours, and how many of them failed. */
  ended: number;
  failed: number;
  /** What they read and found together. */
  headers: number;
  finds: CrawlFind[];
  /** The last crawl that ended, however long ago. */
  last: DurableJobDto | null;
}

/** What the crawls that ended in the last 24 hours did. */
export function crawlDay(jobs: readonly DurableJobDto[], nowUtc: number): CrawlDay {
  const over = jobs.filter(job => job.kind === "header_crawl" && (job.state === "succeeded" || job.state === "failed" || job.state === "cancelled"));
  const recent = over.filter(job => job.updated_at_utc > nowUtc - DAY_SECS);
  return {
    ended: recent.length, failed: recent.filter(job => job.state === "failed").length,
    headers: recent.reduce((sum, job) => sum + headersRead(job), 0),
    finds: findsIn(outcomesOf(recent), false),
    last: over.reduce<DurableJobDto | null>((last, job) => !last || job.updated_at_utc > last.updated_at_utc ? job : last, null),
  };
}

/** The running crawls of each newsgroup together, whatever their provider. */
export function runningByGroup(jobs: readonly DurableJobDto[]): { name: string; jobs: DurableJobDto[] }[] {
  const groups = new Map<string, DurableJobDto[]>();
  for (const job of jobs) {
    if (job.kind !== "header_crawl" || job.state !== "running") continue;
    const name = groupName(job);
    groups.set(name, [...groups.get(name) ?? [], job]);
  }
  // By name, so that no row changes its place while the numbers grow.
  return [...groups].map(([name, jobs]) => ({ name, jobs })).sort((a, b) => a.name.localeCompare(b.name));
}
