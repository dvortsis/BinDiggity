import type { DecimalId, DurableJobDto, GroupScheduleDto, NewsgroupDto, ProviderDto, ScanHold, WorkScheduleResponse } from "../contracts";
import { groupReach, olderLeft, type SourceReach } from "./CrawlRefresh";
import { outcomeOf, summarizeCrawls } from "./crawlProgress";
import { formatDay, formatUtc, plural } from "./format";
import { jobFailureText } from "./JobList";
import { activeJob } from "./useTransfers";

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
/** The same in two or three words, for a tag. */
const SHORT_HOLDS: Record<ScanHold, string> = {
  pause_all: "All work paused", offline: "Offline mode", automation_off: "Automation off", switched_off: "Refresh off", optional_paused: "Automation paused",
  quiet_hours: "Quiet hours", no_provider: "No provider", low_disk: "Disk almost full", backlog: "Grouping first",
};
const MANUAL = "Refreshes only when you start it";
const TURN = "Waiting for its turn";
const NEXT_PART = "Goes on with older posts in a few minutes";
const SOON = { icon: "clock", text: "Goes on soon" } as const;
/** These hold what someone starts too. */
const HOLDS_ALL: readonly ScanHold[] = ["pause_all", "offline", "low_disk", "backlog"];

export type FileKind = "photos" | "videos" | "archives" | "nzb" | "unidentified";
export const FILE_KINDS: readonly FileKind[] = ["photos", "videos", "archives", "nzb", "unidentified"];

export interface GroupCrawlState {
  /** Offers Stop when true, and Start otherwise. */
  active: boolean;
  /** What stands out about it, in a word or two. Empty while there is no news. */
  label: string;
  tone?: "running" | "queued" | "paused" | "failed";
  /** More about that, or when it goes on. */
  text: string;
  /** The same in a few words with an icon, where there are such words. */
  brief?: { icon: "manual" | "clock" | "hold"; text: string };
  /** Headers read, of how many, by all unfinished crawls together. Null without one, and a null total while one of them does not know yet. */
  progress: { done: number; total: number | null } | null;
  /** The new files that these crawls found. */
  found: Partial<Record<FileKind, number>>;
  /** What needs attention. */
  problem?: string;
  /** The last crawl from each provider, where it failed. They can be tried again. */
  failed: DurableJobDto[];
  /** How far it has been read at each account that it is crawled from, the furthest first. */
  reach: SourceReach[];
}

/** Which part of the list a newsgroup belongs to. */
export type GroupFilter = "all" | "crawling" | "waiting" | "stopped" | "attention";
export const inFilter = (state: GroupCrawlState, filter: GroupFilter) => filter === "all" || (filter === "attention" ? !!state.problem
  : state.tone === ({ crawling: "running", waiting: "queued", stopped: "paused" } as const)[filter]);

/** The crawls of each newsgroup, finished ones too. */
export function crawlsByGroup(jobs: readonly DurableJobDto[] | null): Map<DecimalId, DurableJobDto[]> {
  const groups = new Map<DecimalId, DurableJobDto[]>();
  for (const job of jobs ?? []) {
    const { group_id } = crawlOf(job);
    if (!group_id) continue;
    const known = groups.get(group_id);
    if (known) known.push(job); else groups.set(group_id, [job]);
  }
  return groups;
}

/** The newsgroup of a crawl, and the numbering that it reads, which belongs to one provider. */
export function crawlOf(job: DurableJobDto): { group_id?: DecimalId; epoch_id?: DecimalId } {
  if (job.kind !== "header_crawl") return {};
  try {
    const { group_id, epoch_id } = JSON.parse(job.payload_json) as Record<string, unknown>;
    return { ...(group_id ? { group_id: String(group_id) } : {}), ...(epoch_id ? { epoch_id: String(epoch_id) } : {}) };
  } catch { return {}; }
}

/** Without the ended crawls of newsgroups that are no longer there. One that goes on belongs to a newsgroup that was only just added. */
export function withoutRemovedGroups(jobs: readonly DurableJobDto[] | null, groups: readonly NewsgroupDto[] | null | undefined): DurableJobDto[] | null {
  if (!jobs || !groups) return jobs && [...jobs];
  const known = new Set(groups.map(g => g.group_id));
  return jobs.filter(job => {
    const { group_id } = crawlOf(job);
    return !group_id || known.has(group_id) || activeJob(job) || job.state === "paused";
  });
}

/** How many newsgroups are being crawled, or are about to be. */
export const busyGroups = (crawls: ReadonlyMap<DecimalId, readonly DurableJobDto[]>) =>
  [...crawls.values()].filter(jobs => jobs.some(activeJob)).length;

/** The last crawl from each provider, where it failed. */
function lastFailures(jobs: readonly DurableJobDto[]) {
  const last = new Map<string, DurableJobDto>();
  for (const job of jobs) {
    const epoch = crawlOf(job).epoch_id ?? "";
    const known = last.get(epoch);
    if (!known || Number(job.job_id) > Number(known.job_id)) last.set(epoch, job);
  }
  return [...last.values()].filter(job => job.state === "failed");
}

/** All crawls of one newsgroup as one: every provider, automatic or not. `busy` counts the newsgroups that are being crawled. */
export function groupCrawlState(group: NewsgroupDto, jobs: readonly DurableJobDto[], data: WorkScheduleResponse | null, providers: readonly ProviderDto[] | null, busy = 0): GroupCrawlState {
  const plan = data?.groups.find(g => g.group_id === group.group_id);
  const reach = plan ? groupReach(plan, providers) : [];
  const of = (state: DurableJobDto["state"]) => jobs.filter(job => job.state === state);
  const running = of("running"), queued = of("queued"), paused = of("paused");
  const stop = data?.schedule.groups[group.group_id];
  const hold = data?.scan_hold ?? null;
  // One that waits for its first turn has no size yet, and does not hide the size of the others.
  const sized = [...running, ...queued, ...paused].filter(job => job.state === "running" || job.progress_total);
  const summary = summarizeCrawls(sized.map(job => ({ ...job, state: "running" as const })));
  const progress = sized.length ? { done: summary.done, total: summary.total } : null;
  const found: GroupCrawlState["found"] = {};
  for (const job of sized) for (const kind of FILE_KINDS) found[kind] = (found[kind] ?? 0) + (Number(outcomeOf(job)?.[kind]) || 0);

  const failed = lastFailures(jobs);
  // Providers that failed for the same reason share one sentence.
  const failures = new Map<string, GroupScheduleDto["sources"]>();
  for (const job of failed) {
    const source = plan?.sources.find(source => source.epoch_id && source.epoch_id === crawlOf(job).epoch_id);
    const reason = jobFailureText(job);
    failures.set(reason, [...failures.get(reason) ?? [], ...source ? [source] : []]);
  }
  const reasons = [...failures].map(([reason, sources]) => `The last ${sources.length > 1 ? "crawls" : "crawl"} ${names(sources, providers)}failed. ${reason}`);
  const used = plan?.sources.filter(source => source.used) ?? [];
  // A new crawl from there is the answer to a failed one.
  const again = new Set([...running, ...queued].map(job => crawlOf(job).epoch_id));
  const streak = used.filter(source => (source.cadence?.error_streak ?? 0) > 0 && !(source.epoch_id && again.has(source.epoch_id)));
  const problem = group.removal_error ? group.removal_error : reasons.length ? reasons.join(" ") : streak.length ? `The last crawl ${names(streak, providers)}failed.` : undefined;
  const say = (label: string, tone: GroupCrawlState["tone"], text = "", more: Partial<GroupCrawlState> = {}): GroupCrawlState =>
    ({ active: tone === "running" || tone === "queued", label, tone, text, progress, found, problem, failed, reach, ...more });
  const quiet = (text: string, brief?: GroupCrawlState["brief"]) => problem ? say("Problem", "failed", text, { brief }) : say("", undefined, text, { brief });
  const wait = (reason = "", brief?: GroupCrawlState["brief"]) => say(reason ? "Waiting" : TURN, "queued", reason, { brief });
  const held = (hold: ScanHold) => [SCAN_HOLDS[hold], { icon: "hold", text: SHORT_HOLDS[hold] }] as const;

  // The last posts are being stored, or another write to the catalog has to end first.
  const allRead = !!progress?.total && progress.done >= progress.total;
  if (running.length) return say(allRead ? "Finishing" : "Crawling", "running", queued.length ? `${plural(queued.length, "crawl")} waiting` : "",
    queued.length ? { brief: { icon: "clock", text: `+${queued.length} waiting` } } : {});
  if (queued.length) return hold && HOLDS_ALL.includes(hold) ? wait(...held(hold))
    : wait(queued.every(job => job.failure_class === "transient_remote") ? jobFailureText(queued[0]) : "");
  if (stop) return say("Stopped", "paused", stop.until_utc === null ? "" : `Until ${formatUtc(stop.until_utc)}`);
  if (paused.length) return say("Paused", "paused");
  if (!data || !plan) return quiet("");

  const inUse = (id: DecimalId) => providers?.some(p => p.endpoint_id === id && p.role !== "disabled");
  if (plan.settings.providers && providers && !used.some(source => inUse(source.endpoint_id))) {
    return say("Problem", "failed", "", { problem: "None of its accounts is in use. Choose another in its settings." });
  }
  // Every place is taken by other newsgroups.
  const full = busy >= data.schedule.groups_at_once;
  const { auto_refresh } = plan.effective;
  const older = plan.effective.read_older && used.some(source => olderLeft(source, plan.keep_days));
  if (plan.started) {
    if (hold && HOLDS_ALL.includes(hold)) return wait(...held(hold));
    // Once a crawl is over, only older posts are left to do.
    const begun = used.some(source => source.read_back || source.cadence?.last_completed_utc);
    return full ? wait() : begun ? { ...quiet(NEXT_PART, SOON), active: true } : say("Starting", "queued");
  }
  if (!auto_refresh) return quiet(MANUAL, { icon: "manual", text: "Manual" });
  if (hold && hold !== "switched_off") return quiet(...held(hold));
  if (older) return full ? wait() : { ...quiet(NEXT_PART, SOON), active: true };
  return quiet(...nextRefresh(used, data.now_utc, full));
}

function names(sources: GroupScheduleDto["sources"], providers: readonly ProviderDto[] | null) {
  const known = sources.flatMap(source => providers?.find(p => p.endpoint_id === source.endpoint_id)?.name ?? []);
  return known.length ? `from ${known.join(" and ")} ` : "";
}

function nextRefresh(sources: GroupScheduleDto["sources"], now: number, full: boolean): [string, GroupCrawlState["brief"]?] {
  const due = sources.flatMap(source => source.cadence?.next_due_utc ?? []);
  if (!due.length) return [""];
  const next = Math.min(...due);
  if (next <= now) return full ? [TURN, { icon: "clock", text: "Next in line" }] : ["Refreshes soon", { icon: "clock", text: "Refreshes soon" }];
  const at = new Date(next * 1000);
  const today = at.toDateString() === new Date(now * 1000).toDateString();
  return [`Next refresh ${formatUtc(next)}`, { icon: "clock", text: "Next " + (today ? at.toLocaleTimeString(undefined, { timeStyle: "short" }) : formatDay(next)) }];
}
