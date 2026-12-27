import type { ReactNode } from "react";
import type { DecimalId, GroupScheduleDto, NewsgroupDto, ProviderDto } from "../contracts";
import { crawledBackTo, readBackText } from "./CrawlRefresh";
import { relativeAge } from "./FileDetails";
import { plural } from "./format";
import { formatHeaderCount, groupDescription } from "./GroupHead";
import { FILE_KINDS, type GroupCrawlState } from "./groupCrawlState";
import { AlertIcon, ArchiveIcon, FileIcon, ImageIcon, VideoIcon } from "./Icons";

const KIND_ICONS = { photos: ImageIcon, videos: VideoIcon, archives: ArchiveIcon, unidentified: FileIcon };
const short = new Intl.NumberFormat("en", { notation: "compact", maximumFractionDigits: 1 });
const KIND_NAMES = { photos: ["photo", "photos"], videos: ["video", "videos"], archives: ["archive", "archives"], unidentified: ["other file", "other files"] } as const;
/** How much each row says: one line, the usual, or everything. */
export const GROUP_DETAIL = { compact: "Compact", standard: "Standard", detailed: "Detailed" } as const;
export type GroupDetail = keyof typeof GROUP_DETAIL;
/** Every large count in the same way, so that a row can be compared at a glance. The exact number is its hint, and in the most detailed view. */
const fileCount = (count: number) => count < 10_000 ? count.toLocaleString() : short.format(count);

interface Props {
  group: NewsgroupDto;
  providers: readonly ProviderDto[] | null;
  /** Its number in the crawl order. */
  place?: number;
  state: GroupCrawlState;
  detail: GroupDetail;
  /** How far it was read from each account, for the most detail. */
  plan?: GroupScheduleDto;
  onBrowse?: () => void;
  onRetry: () => void;
  retrying: boolean;
  /** Its buttons. */
  children?: ReactNode;
}

/** One newsgroup: what it is, how its crawls stand and what it holds, each in its own column. A click on it opens its files. */
export function GroupRow({ group, providers, place, state, detail, plan, onBrowse, onRetry, retrying, children }: Props) {
  const carriers = (id: DecimalId) => group.endpoint_ids?.includes(id);
  const names = providers?.filter(p => carriers(p.endpoint_id)).map(p => p.name) ?? [];
  const size = group.estimated_articles;
  const description = detail === "detailed" && groupDescription(group);
  // The most detailed view has a line for each account.
  const origin = detail !== "compact" && [names.length > 0 && !(detail === "detailed" && plan) && names.join(", "), size != null && `${formatHeaderCount(size)} headers`].filter(Boolean).join(" · ");
  return <div className="group-main">
    <div className="group-identity">
      <div className="group-name">{place !== undefined && <span className="group-place" title="Place in the crawl order">{place}</span>}
        {onBrowse ? <button type="button" className="link-button group-open" title="Browse this newsgroup" onClick={onBrowse}><span className="visually-hidden">Browse </span>{group.group_name}</button>
          : <strong>{group.group_name}</strong>}
        {!group.followed && <span className="badge">Not followed</span>}</div>
      {description && <p className="group-description">{description}</p>}
      {origin && <p className="group-origin">{origin}</p>}
    </div>
    <div className="group-status"><Status {...{ state, detail, onRetry, retrying }} name={group.group_name} />
      {detail === "detailed" && plan && <Sources plan={plan} providers={providers} />}</div>
    <Files group={group} state={state} detail={detail} />
    <div className="row-actions">{children}</div>
  </div>;
}

/** All crawls of a newsgroup as one, with a bar while there is something to measure. */
function Status({ state, detail, name, onRetry, retrying }: { state: GroupCrawlState; detail: GroupDetail; name: string; onRetry: () => void; retrying: boolean }) {
  const { progress, label, tone, text, problem, failed, back, covered } = state;
  const percent = progress?.total ? Math.floor(Math.min(1, progress.done / progress.total) * 100) : null;
  const read = progress && (progress.done > 0 || percent !== null) && (percent === null ? `${progress.done.toLocaleString()} headers`
    : `${percent}% · ${progress.done.toLocaleString()} of ${progress.total!.toLocaleString()} headers`);
  const reach = [back, covered].filter(Boolean).join(" · ");
  const again = failed.length > 0 && <button type="button" className="link-button" disabled={retrying} aria-label={`Try the crawl of ${name} again`} onClick={onRetry}>{retrying ? "Trying…" : "Try again"}</button>;
  if (detail === "compact") {
    // One line. The rest is a hint, and in the other views.
    const more = problem ?? (percent !== null ? `${percent}%` : text);
    return <p className="group-now" title={[problem, text, read, reach].filter(Boolean).join(" · ")}>{label && <span className="state-pill" data-state={tone}>{label}</span>}
      {more && <span className="group-more">{more}</span>}{problem && again}</p>;
  }
  return <>
    {(label || text) && <p className="group-now">{label && <span className="state-pill" data-state={tone}>{label}</span>}{text && <span>{text}</span>}</p>}
    {progress && <div className="group-progress"><progress value={percent ?? undefined} max={100} aria-label={`Crawl of ${name}`} />{read && <span>{read}</span>}</div>}
    {problem && <p className="group-problem"><AlertIcon size={16} /><span>{problem}</span>
      {again}</p>}
    {reach && detail !== "detailed" && <p className="group-reach">{reach}</p>}
  </>;
}

/** How far it was read from each account, and when. */
function Sources({ plan, providers }: { plan: GroupScheduleDto; providers: readonly ProviderDto[] | null }) {
  const used = plan.sources.filter(source => source.used);
  return <ul className="group-reads">{used.map(source => {
    const back = crawledBackTo(source), last = source.cadence?.last_completed_utc;
    const read = readBackText(source, plan.keep_days);
    const facts = [back && `Crawled back to ${back}`, read, last && `Last crawl ${relativeAge(last)}`].filter(Boolean).join(" · ") || "Not crawled yet";
    return <li key={source.endpoint_id}><strong>{providers?.find(p => p.endpoint_id === source.endpoint_id)?.name ?? `Provider ${source.endpoint_id}`}</strong><span>{facts}</span></li>;
  })}{plan.keep_days !== null && <li>Keeps posts for {plural(plan.keep_days, "day")}</li>}</ul>;
}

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
    return <li key={kind} data-none={!total || undefined} title={`${total.toLocaleString()} ${name}${fresh ? `, ${fresh.toLocaleString()} of them from the crawls that go on now` : ""}`}>
      <Icon size={16} />{total ? <b>{detail === "detailed" ? total.toLocaleString() : fileCount(total)}</b> : <><b aria-hidden="true">–</b><span className="visually-hidden">0</span></>}<span className="visually-hidden"> {name}</span>{fresh > 0 && detail !== "compact" && <small>+{fileCount(fresh)}<span className="visually-hidden"> new</span></small>}</li>;
  })}</ul>;
}
