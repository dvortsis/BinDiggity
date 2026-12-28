import { useContext, type ComponentType, type ReactNode } from "react";
import type { DecimalId, DurableJobDto, GroupScheduleDto, NewsgroupDto, ProviderDto } from "../contracts";
import type { SourceReach } from "./CrawlRefresh";
import { CrawlPaceContext, crawlLeft, newsgroupLeft, reachLeft, shortDuration, type TimeLeft } from "./crawlLeft";
import { relativeAge } from "./FileDetails";
import { formatDay, formatUtc, shortCount } from "./format";
import { groupDescription } from "./GroupHead";
import { GroupName } from "./GroupName";
import { crawlOf, FILE_KINDS, type GroupCrawlState } from "./groupCrawlState";
import { AlertIcon, ArchiveIcon, CalendarIcon, CheckIcon, ClockIcon, DatabaseIcon, FileIcon, ImageIcon, PauseIcon, PointerIcon, VideoIcon, NzbIcon } from "./Icons";
import { ProgressBar, type ProgressState } from "./ProgressBar";
import { tip } from "./tip";

const KIND_ICONS = { photos: ImageIcon, videos: VideoIcon, archives: ArchiveIcon, nzb: NzbIcon, unidentified: FileIcon };
const KIND_NAMES = { photos: ["photo", "photos"], videos: ["video", "videos"], archives: ["archive", "archives"], nzb: ["NZB file", "NZB files"], unidentified: ["other file", "other files"] } as const;
const BRIEF_ICONS = { manual: PointerIcon, clock: ClockIcon, hold: PauseIcon };
/** How much each row says: one line, the usual, or everything. */
export const GROUP_DETAIL = { compact: "Compact", standard: "Standard", detailed: "Detailed" } as const;
export type GroupDetail = keyof typeof GROUP_DETAIL;

interface Props {
  group: NewsgroupDto;
  providers: readonly ProviderDto[] | null;
  /** Its number in the crawl order. */
  place?: number;
  state: GroupCrawlState;
  /** Its crawls, ended ones too. */
  crawls: readonly DurableJobDto[];
  detail: GroupDetail;
  /** How far it was read from each account, for the most detail. */
  plan?: GroupScheduleDto;
  onBrowse?: () => void;
  onRetry: () => void;
  retrying: boolean;
  /** Its buttons. */
  children?: ReactNode;
}

/** One newsgroup: its name and its accounts on the first line. Below them stand what it holds on the left, and how far it is read beside its buttons on the right. A click on it opens its files. */
export function GroupRow({ group, providers, place, state, crawls, detail, plan, onBrowse, onRetry, retrying, children }: Props) {
  const carriers = (id: DecimalId) => group.endpoint_ids?.includes(id);
  const names = providers?.filter(p => carriers(p.endpoint_id)).map(p => p.name) ?? [];
  const own = groupDescription(group);
  const description = detail === "detailed" && own;
  const origin = detail !== "compact" && names.join(", ");
  return <div className="group-main" onClick={event => {
    // Its name is the button, and lies over the rest except for what has a tooltip.
    if (event.target instanceof Element && !event.target.closest("button, a, input")) onBrowse?.();
  }}>
    <div className="group-identity">
      <div className="group-name">{place !== undefined && <span className="group-place" title={tip(["Place in the crawl order", place], "Set order… changes it")}>{place}</span>}
        {onBrowse ? <button type="button" className="link-button group-open" onClick={onBrowse}><span className="visually-hidden">Browse </span>
          <GroupName name={group.group_name} more={[own, "Click to browse its files"]} /></button>
          : <strong><GroupName name={group.group_name} /></strong>}
        {!group.followed && <span className="badge" title="It is not crawled, and its files are not in Discover">Not followed</span>}
        {origin && <span className="group-origin" title={tip(names.length > 1 ? "Crawled from these accounts" : "Crawled from this account", ...names)}>{origin}</span>}
        {description && <span className="group-description" title={description}>{description}</span>}</div>
    </div>
    <Files group={group} state={state} detail={detail} />
    <div className="group-status"><Status {...{ state, crawls, detail, onRetry, retrying, plan }} name={group.group_name} total={group.estimated_articles ?? null} /></div>
    <div className="row-actions">{children}</div>
    {detail === "detailed" && <Facts {...{ group, state, crawls, plan }} />}
  </div>;
}

/** A few words with an icon. Screen readers get the whole sentence. */
function Tag({ icon: Icon, short, full, title }: { icon: ComponentType<{ size?: number }>; short: string; full: string; title?: string }) {
  return <span className="tag" title={title ?? (full === short ? undefined : full)}><Icon size={14} />
    {full === short ? short : <><span aria-hidden="true">{short}</span><span className="visually-hidden">{full}</span></>}</span>;
}

const PILL_TIPS: Partial<Record<string, string>> = {
  Crawling: "New headers are being read now", Finishing: "Everything is read, and the last part is being stored", Starting: "The first crawl begins in a moment",
  Stopped: "Nothing is crawled here until you press Start", Paused: "A crawl was paused. Start goes on where it stopped.",
  Waiting: "It has a place in the queue and goes on by itself", "Waiting for its turn": "Other groups are being crawled. This one starts by itself when a place is free.",
};

/** The bar of a crawl that is not over. */
const crawlBar = ({ tone, problem, label }: GroupCrawlState): ProgressState =>
  tone === "running" ? "active" : label === "Stopped" ? "stopped" : tone === "paused" ? "paused" : problem ? "failed" : "waiting";

/** A time left as a column shows it. `most` is for a crawl that may end before that. */
const leftText = (left: TimeLeft, most: boolean) => left === null ? "–" : left === "measuring" ? "Measuring…" : left === 0 ? "Finishing" : `${most ? "<" : "~"} ${shortDuration(left)} left`;
const DAY_SECS = 86_400;
/** The same for a tooltip, with the moment at which it ends. */
function leftTip(left: TimeLeft): (string | [string, string])[] {
  if (typeof left !== "number" || !left) return [];
  const end = new Date(Date.now() + left * 1000);
  return [["Time left", "About " + shortDuration(left)], ["Done around", left < DAY_SECS ? end.toLocaleTimeString(undefined, { timeStyle: "short" }) : formatDay(end.getTime() / 1000)]];
}

/** A bar with its name, its share, its numbers and the time that is left in fixed columns, so that all of them line up from row to row. */
function Meter({ name, value, max, state, share, count, left, most = false, title, spoken, label }: {
  name: string; value: number | undefined; max: number; state: ProgressState; share: ReactNode; count: ReactNode; title?: string;
  /** Undefined where there is nothing left to do. */
  left?: TimeLeft; most?: boolean;
  /** All of it in one sentence. */
  spoken: string;
  label: string;
}) {
  return <div className="meter" title={title}>
    <span className="meter-name" aria-hidden="true">{name}</span>
    <ProgressBar value={value} max={max} state={state} label={label} />
    <b className="meter-share" aria-hidden="true">{share}</b><span className="meter-count" aria-hidden="true">{count}</span>
    <span className="meter-left" aria-hidden="true">{left !== undefined && leftText(left, most)}</span>
    <span className="visually-hidden">{spoken}{typeof left === "number" && left > 0 && ` About ${shortDuration(left)} left.`}</span></div>;
}

/** The place of a bar that has nothing to show, so that the other lines stay where they are when it comes. */
const NoMeter = ({ name }: { name: string }) => <div className="meter" data-none="" aria-hidden="true"><span className="meter-name">{name}</span><span className="progress" /><b className="meter-share">–</b></div>;

const outOf = (done: number, total: number | null) => total === null ? shortCount(done) : <>{shortCount(done)} <i>of</i> {shortCount(total)}</>;

/** How much of the whole newsgroup is read, at one account or at the one that is the furthest. */
function ReachMeter({ reach, total, title, group, reading, left, most }: { reach?: SourceReach; total: number | null; title?: string; group: string; reading: boolean; left: TimeLeft; most: boolean }) {
  const articles = reach?.articles ?? total;
  if (articles === null) return null;
  const known = !!reach && reach.state !== "unknown", whole = reach?.state === "all" || reach?.state === "limit";
  return <Meter {...{ title, most }} name="Newsgroup" left={whole ? undefined : left} label={`${group}, read so far`} value={known ? whole ? articles : reach.covered : 0} max={articles || 1}
    state={whole ? "done" : reading ? "waiting" : "stopped"}
    share={!known ? "–" : whole ? <><CheckIcon size={14} />{reach.state === "all" ? "All" : "Limit"}</> : reach.share}
    count={known && !whole ? outOf(reach.covered, articles) : shortCount(articles)}
    spoken={`${reach?.text || "Not measured yet"}, ${articles.toLocaleString()} headers in all.`} />;
}

const reachValue = (reach: SourceReach) => [reach.share || "Not measured yet", reach.back && `back to ${reach.back}`].filter(Boolean).join(", ");

/** The whole newsgroup and the crawl that goes on now, below each other, so that nobody takes one share for the other. */
function Status({ state, crawls, detail, name, total, plan, onRetry, retrying }: {
  state: GroupCrawlState; crawls: readonly DurableJobDto[]; detail: GroupDetail; name: string; total: number | null; plan?: GroupScheduleDto; onRetry: () => void; retrying: boolean;
}) {
  const { progress, label, tone, text, brief, problem, failed, reach } = state;
  const percent = progress?.total ? Math.floor(Math.min(1, progress.done / progress.total) * 100) : null;
  const read = progress && (progress.done > 0 || percent !== null) && (percent === null ? `${progress.done.toLocaleString()} headers`
    : `${percent}% · ${progress.done.toLocaleString()} of ${progress.total!.toLocaleString()} headers`);
  const pace = useContext(CrawlPaceContext);
  const lefts = new Map(plan ? reach.map(one => [one.endpoint_id, reachLeft(one, plan, crawls, pace, state.active && tone !== "queued", total)]) : []);
  const left = newsgroupLeft([...lefts.values()]), thisLeft = crawlLeft(crawls, pace);
  // Older posts than the limit are not read, so it can be over sooner.
  const most = (plan?.keep_days ?? null) !== null;
  const best = reach[0], days = [...new Set(reach.map(one => one.back).filter(Boolean))];
  const again = failed.length > 0 && <button type="button" className="link-button" disabled={retrying} aria-label={`Try the crawl of ${name} again`} onClick={onRetry}>{retrying ? "Trying…" : "Try again"}</button>;
  const all = best?.articles ?? total;
  const reachTip = tip("The whole newsgroup", best && best.state !== "unknown" && ["Headers read", best.covered], all !== null && ["Headers in all", all],
    ...reach.length > 1 ? ["At each account:", ...reach.map((one): [string, string] => [one.name, reachValue(one)])]
      : [best?.share && best.state === "part" && ["Read", best.share] as const, best?.back && ["Oldest post read", best.back] as const],
    (!best || best.state === "unknown") && "How much is read is known after the next crawl.",
    best?.state === "limit" && best.text, ...leftTip(left), typeof left === "number" && left > 0 && "At the speed of the last crawl. Pauses between crawls come on top.");
  const crawlTip = progress && tip("This crawl only", ["Headers read", progress.done], progress.total !== null && ["Headers to read", progress.total],
    progress.total !== null && ["Left", Math.max(0, progress.total - progress.done)], ...leftTip(thisLeft), "A crawl reads the newsgroup in parts, one after the other.");
  const pill = label && <span className="state-pill" data-state={tone} title={problem ?? PILL_TIPS[label]}>{label}</span>;
  const plans = text && (brief ? <Tag icon={BRIEF_ICONS[brief.icon]} short={brief.text} full={text} /> : <span>{text}</span>);
  const whole = all !== null && <ReachMeter reach={best} total={total} title={reachTip} group={name} reading={tone === "running"} left={left} most={most} />;
  if (detail === "compact") {
    // One line. The numbers are in the tooltips, and in the other views.
    return <div className="group-line">{pill || plans}{problem ? <><span className="group-more" title={problem}>{problem}</span>{again}</> : whole}</div>;
  }
  return <>
    {(pill || plans || days.length > 0) && <p className="group-now">{pill}{plans}
      {days.length > 0 && <Tag icon={CalendarIcon} short={`Back to ${best.back || days[0]}`}
        full={`Crawled back to ${days.length === 1 ? days[0] : reach.filter(one => one.back).map(one => `${one.back} at ${one.name}`).join(" and ")}`}
        title={tip("The oldest posts that were read", ...reach.filter(one => one.back).map(one => [one.name, one.back] as const))} />}</p>}
    {problem && <p className="group-problem"><AlertIcon size={16} /><span>{problem}</span>
      {again}</p>}
    <div className="group-meters">
      {whole || <NoMeter name="Newsgroup" />}
      {progress ? <Meter name="This crawl" title={crawlTip || undefined} value={percent ?? undefined} max={100} state={crawlBar(state)} left={thisLeft} label={`Crawl of ${name}`}
        share={percent === null ? "" : `${percent}%`} count={progress.done || progress.total ? outOf(progress.done, progress.total) : ""} spoken={read ? `This crawl: ${read}` : ""} /> : <NoMeter name="This crawl" />}
    </div>
  </>;
}

/** The moment at which something ends: a time today, otherwise a day. */
function endsAt(left: TimeLeft): string {
  if (left === "measuring") return "Measuring…";
  if (left === null) return "–";
  const end = new Date(Date.now() + left * 1000);
  return end.toDateString() === new Date().toDateString() ? end.toLocaleTimeString(undefined, { timeStyle: "short" }) : formatDay(end.getTime() / 1000);
}

type Fact = [label: string, value: string | number | null | undefined, title?: string];
/** Values with their names above them, in the same columns in every row. What is not known keeps its place. */
const FactLine = ({ name, account, facts }: { name: string; account?: boolean; facts: Fact[] }) =>
  <div className="fact-line" data-account={account || undefined}><strong title={account ? name : undefined}>{account && <DatabaseIcon size={14} />}<span>{name}</span></strong>
    <dl>{facts.map(([label, value, title]) => <div key={label} title={title}><dt>{label}</dt><dd>{typeof value === "number" ? value.toLocaleString() : value || "–"}</dd></div>)}</dl></div>;

/** What only the most detailed view shows: exact numbers for each account, and how the newsgroup is crawled. */
function Facts({ group, state, crawls, plan }: { group: NewsgroupDto; state: GroupCrawlState; crawls: readonly DurableJobDto[]; plan?: GroupScheduleDto }) {
  const pace = useContext(CrawlPaceContext);
  const total = group.estimated_articles ?? null;
  const cadences = plan?.sources.flatMap(source => source.used && source.cadence ? source.cadence : []) ?? [];
  const automatic = !!plan?.effective.auto_refresh;
  const fresh = Object.values(state.found).reduce((sum, count) => sum + count, 0);
  const most = plan?.effective.headers_per_refresh;
  return <div className="fact-block">
    {plan && state.reach.map(one => {
      const source = plan.sources.find(source => source.endpoint_id === one.endpoint_id);
      const last = source?.cadence?.last_completed_utc, epoch = source?.epoch_id;
      const reading = !!epoch && crawls.some(job => job.state === "running" && crawlOf(job).epoch_id === epoch);
      const speed = epoch ? pace.get(epoch) : undefined;
      const known = one.state !== "unknown";
      return <FactLine key={one.endpoint_id} account name={one.name} facts={[
        ["Read", one.share, one.text || undefined],
        ["Headers read", known ? one.covered : null],
        ["Headers in all", one.articles ?? total],
        ["Oldest post read", one.back],
        ["Last crawl", last && relativeAge(last), last ? formatUtc(last) : undefined],
        ["New headers then", source?.cadence?.last_new_articles],
        ["Speed now", reading ? speed === undefined ? "Measuring…" : `${Math.round(speed).toLocaleString()}/s` : null, reading ? "Headers a second, over the last two minutes" : undefined],
        ["All read around", one.state === "all" || one.state === "limit" ? "Done" : endsAt(reachLeft(one, plan, crawls, pace, state.active && state.tone !== "queued", total)), "At the speed of the last crawl. Pauses between crawls come on top."],
      ]} />;
    })}
    <FactLine name="Newsgroup" facts={[
      ["Files in all", group.catalog_stats?.total_files ?? 0],
      ["New in this crawl", state.progress ? fresh : null],
      ...plan ? [
        ["Refreshes", !automatic ? "By hand" : cadences.length ? `Every ${shortDuration(Math.min(...cadences.map(c => c.interval_secs)))}` : "By itself"],
        ["Next refresh", automatic && cadences.length ? formatNext(Math.min(...cadences.map(c => c.next_due_utc))) : null],
        ["Headers a refresh", most === null ? "No limit" : most, "How many headers one refresh reads at most"],
        ["Older posts", plan.effective.read_older || plan.started ? "Read too" : "Not read"],
        ["Keeps posts", plan.keep_days === null ? "Always" : `${plan.keep_days} ${plan.keep_days === 1 ? "day" : "days"}`],
        ["This crawl ends", endsAt(crawlLeft(crawls, pace))],
      ] as Fact[] : [],
    ]} />
  </div>;
}
const formatNext = (utc: number) => utc * 1000 <= Date.now() ? "Soon" : endsAt(utc - Date.now() / 1000);

/** Its files by type, and below them how many the crawls that go on now have added. The icons stand for the types. */
function Files({ group, state, detail }: { group: NewsgroupDto; state: GroupCrawlState; detail: GroupDetail }) {
  const stats = group.catalog_stats;
  if (!stats) return <p className="group-files-none">No files yet</p>;
  return <ul className="group-files" aria-label={`Files of ${group.group_name}`}>{FILE_KINDS.map(kind => {
    const Icon = KIND_ICONS[kind];
    const fresh = state.found[kind] ?? 0;
    // The two numbers are read at different moments.
    const total = Math.max(stats[kind], fresh);
    const name = KIND_NAMES[kind][total === 1 ? 0 : 1];
    const plain = KIND_NAMES[kind][1];
    return <li key={kind} data-none={!total || undefined} title={tip([plain[0].toUpperCase() + plain.slice(1), total], fresh > 0 && ["From this crawl", "+" + fresh.toLocaleString()])}>
      <Icon size={16} />{total ? <b>{detail === "detailed" ? total.toLocaleString() : shortCount(total)}</b> : <><b aria-hidden="true">–</b><span className="visually-hidden">0</span></>}<span className="visually-hidden"> {name}</span>{fresh > 0 && detail !== "compact" && <small>+{shortCount(fresh)}<span className="visually-hidden"> new</span></small>}</li>;
  })}</ul>;
}
