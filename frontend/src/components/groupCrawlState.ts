import type { DecimalId, DurableJobDto, GroupScheduleDto, NewsgroupDto, ProviderDto, ScanHold, WorkScheduleResponse } from "../contracts";
import { groupReadBackText, olderLeft } from "./CrawlRefresh";
import { foundText, summarizeCrawls } from "./crawlProgress";
import { formatUtc, plural } from "./format";

export const SCAN_HOLDS: Record<ScanHold, string> = {
  pause_all: "All work is paused.",
  offline: "Offline mode is on.",
  automation_off: "Automatic work is switched off.",
  switched_off: "Newsgroups do not refresh by themselves, except those with their own setting.",
  optional_paused: "Automatic work is paused.",
  quiet_hours: "Waiting for quiet hours to end.",
  no_provider: "No provider is available for automatic work.",
  low_disk: "Stopped because the disk is almost full.",
  backlog: "Waiting while earlier results are being grouped.",
};
/** These hold what someone starts too. */
const HOLDS_ALL: readonly ScanHold[] = ["pause_all", "offline", "low_disk", "backlog"];

export interface GroupCrawlState {
  /** Offers Stop when true, and Start otherwise. */
  active: boolean;
  /** Headers read, of how many, by all unfinished crawls together. Null without one, and a null total while one of them does not know yet. */
  progress: { done: number; total: number | null } | null;
  /** The new files that these crawls found. */
  found?: string;
  /** What it does now, or when it goes on. */
  text: string;
  /** The same for a problem that needs attention. */
  problem?: string;
  /** Crawls that wait beside the running ones. */
  waiting?: string;
  /** How far it has been read. */
  covered: string;
}

/** The unfinished crawls by newsgroup. */
export function crawlsByGroup(jobs: readonly DurableJobDto[] | null): Map<DecimalId, DurableJobDto[]> {
  const groups = new Map<DecimalId, DurableJobDto[]>();
  for (const job of jobs ?? []) {
    if (job.kind !== "header_crawl" || !["running", "queued", "paused"].includes(job.state)) continue;
    try {
      const id = String((JSON.parse(job.payload_json) as { group_id?: unknown }).group_id ?? "");
      if (id) groups.set(id, [...groups.get(id) ?? [], job]);
    } catch { /* A crawl that names no newsgroup shows in the queue only. */ }
  }
  return groups;
}

/** All crawls of one newsgroup as one: every provider, automatic or not. */
export function groupCrawlState(group: NewsgroupDto, jobs: readonly DurableJobDto[], data: WorkScheduleResponse | null, providers: readonly ProviderDto[] | null): GroupCrawlState {
  const plan = data?.groups.find(g => g.group_id === group.group_id);
  const covered = plan ? groupReadBackText(plan) : "";
  const of = (state: DurableJobDto["state"]) => jobs.filter(job => job.state === state);
  const running = of("running"), queued = of("queued"), paused = of("paused");
  const stop = data?.schedule.groups[group.group_id];
  const hold = data?.scan_hold ?? null;
  const unfinished = [...running, ...queued, ...paused];
  // One that waits for its first turn has no size yet, and does not hide the size of the others.
  const sized = unfinished.filter(job => job.state === "running" || job.progress_total);
  const summary = summarizeCrawls(sized.map(job => ({ ...job, state: "running" as const })));
  const progress = sized.length ? { done: summary.done, total: summary.total } : null;
  const say = (text: string, more: Partial<GroupCrawlState> = {}): GroupCrawlState => ({ active: false, progress, found: foundText(sized), text, covered, ...more });

  if (running.length) return say("Crawling", { active: true, waiting: queued.length ? `${plural(queued.length, "crawl")} waiting` : undefined });
  if (queued.length) return say(hold && HOLDS_ALL.includes(hold) ? SCAN_HOLDS[hold] : "Waiting for its turn", { active: true });
  if (stop) return say(stop.until_utc === null ? "Stopped" : `Stopped until ${formatUtc(stop.until_utc)}`);
  if (paused.length) return say("Paused");
  if (!data || !plan) return say("");

  const failed = plan.sources.filter(source => (source.cadence?.error_streak ?? 0) > 0);
  const problem = failed.length ? `The last crawl ${names(failed, providers)}failed` : undefined;
  const { auto_refresh } = plan.effective;
  const older = plan.effective.read_older && plan.sources.some(source => olderLeft(source, plan.keep_days));
  if (plan.started) {
    if (hold && HOLDS_ALL.includes(hold)) return say(SCAN_HOLDS[hold], { active: true, problem });
    // Once a crawl is over, only older posts are left to do.
    const begun = plan.sources.some(source => source.read_back || source.cadence?.last_completed_utc);
    return say(begun ? "Goes on with older posts in a few minutes" : "Starting", { active: true, problem });
  }
  if (!auto_refresh) return say("Refreshes only when you start it", { problem });
  if (hold && hold !== "switched_off") return say(SCAN_HOLDS[hold], { problem });
  const next = nextRefresh(plan, data.now_utc);
  if (older) return say("Goes on with older posts in a few minutes", { active: true, problem });
  return say(next, { problem });
}

function names(sources: GroupScheduleDto["sources"], providers: readonly ProviderDto[] | null) {
  const known = sources.flatMap(source => providers?.find(p => p.endpoint_id === source.endpoint_id)?.name ?? []);
  return known.length ? `from ${known.join(" and ")} ` : "";
}

function nextRefresh({ sources }: GroupScheduleDto, now: number) {
  const due = sources.flatMap(source => source.cadence?.next_due_utc ?? []);
  if (!due.length) return "";
  const next = Math.min(...due);
  return next <= now ? "Refreshes soon" : `Next refresh ${formatUtc(next)}`;
}
