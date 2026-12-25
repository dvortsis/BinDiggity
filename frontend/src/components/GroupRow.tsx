import type { ReactNode } from "react";
import type { DecimalId, NewsgroupDto, ProviderDto } from "../contracts";
import { formatHeaderCount } from "./GroupHead";
import { FILE_KINDS, type GroupCrawlState } from "./groupCrawlState";
import { AlertIcon, ArchiveIcon, FileIcon, ImageIcon, VideoIcon } from "./Icons";

const KIND_ICONS = { photos: ImageIcon, videos: VideoIcon, archives: ArchiveIcon, unidentified: FileIcon };
const short = new Intl.NumberFormat("en", { notation: "compact", maximumFractionDigits: 1 });
/** Exact as long as it fits its column. */
const fileCount = (count: number) => count < 1_000_000 ? count.toLocaleString() : short.format(count);

interface Props {
  group: NewsgroupDto;
  providers: readonly ProviderDto[] | null;
  /** Its number in the crawl order. */
  place?: number;
  /** Null while it is being removed. */
  state: GroupCrawlState | null;
  onBrowse?: () => void;
  onRetry: () => void;
  retrying: boolean;
  /** Its buttons. */
  children?: ReactNode;
}

/** One newsgroup: what it is, how its crawls stand and what it holds, each in its own column. A click on it opens its files. */
export function GroupRow({ group, providers, place, state, onBrowse, onRetry, retrying, children }: Props) {
  const carriers = (id: DecimalId) => group.endpoint_ids?.includes(id);
  const names = providers?.filter(p => carriers(p.endpoint_id)).map(p => p.name) ?? [];
  const size = group.estimated_articles;
  return <div className="group-main">
    <div className="group-identity">
      <div className="group-name">{place !== undefined && <span className="group-place" title="Place in the crawl order">{place}</span>}
        {onBrowse ? <button type="button" className="link-button group-open" title="Browse this newsgroup" onClick={onBrowse}><span className="visually-hidden">Browse </span>{group.group_name}</button>
          : <strong>{group.group_name}</strong>}
        {!group.followed && <span className="badge">Not followed</span>}</div>
      {group.description?.trim() && <p className="group-description">{group.description}</p>}
      <p className="group-origin">{[names.length > 0 && names.join(", "), size != null && `${formatHeaderCount(size)} headers`].filter(Boolean).join(" · ")}</p>
    </div>
    <div className="group-status">{state ? <Status {...{ state, onRetry, retrying }} name={group.group_name} /> : <span className="state-pill" role="status">Removing…</span>}</div>
    <Files group={group} state={state} />
    <div className="row-actions">{children}</div>
  </div>;
}

/** All crawls of a newsgroup as one, with a bar while there is something to measure. */
function Status({ state, name, onRetry, retrying }: { state: GroupCrawlState; name: string; onRetry: () => void; retrying: boolean }) {
  const { progress, label, tone, text, problem, failed, back, covered } = state;
  const percent = progress?.total ? Math.floor(Math.min(1, progress.done / progress.total) * 100) : null;
  const read = progress && (progress.done > 0 || percent !== null) && (percent === null ? `${progress.done.toLocaleString()} headers`
    : `${percent}% · ${progress.done.toLocaleString()} of ${progress.total!.toLocaleString()} headers`);
  const reach = [back, covered].filter(Boolean).join(" · ");
  return <>
    {(label || text) && <p className="group-now">{label && <span className="state-pill" data-state={tone}>{label}</span>}{text && <span>{text}</span>}</p>}
    {progress && <div className="group-progress"><progress value={percent ?? undefined} max={100} aria-label={`Crawl of ${name}`} />{read && <span>{read}</span>}</div>}
    {problem && <p className="group-problem"><AlertIcon size={16} /><span>{problem}</span>
      {failed.length > 0 && <button type="button" className="link-button" disabled={retrying} aria-label={`Try the crawl of ${name} again`} onClick={onRetry}>{retrying ? "Trying…" : "Try again"}</button>}</p>}
    {reach && <p className="group-reach">{reach}</p>}
  </>;
}

/** Its files by type, and below them how many the crawls that go on now have added. */
function Files({ group, state }: { group: NewsgroupDto; state: GroupCrawlState | null }) {
  const stats = group.catalog_stats;
  if (!stats) return <p className="group-files-none">No files yet</p>;
  return <ul className="group-files" aria-label={`Files of ${group.group_name}`}>{FILE_KINDS.map(kind => {
    const Icon = KIND_ICONS[kind];
    const fresh = state?.found[kind] ?? 0;
    // The two numbers are read at different moments.
    const total = Math.max(stats[kind], fresh);
    return <li key={kind} data-none={!total || undefined} title={`${total.toLocaleString()} ${kind}${fresh ? `, ${fresh.toLocaleString()} of them from the crawls that go on now` : ""}`}>
      <Icon size={16} /><b>{fileCount(total)}</b> <span>{kind === "unidentified" ? "other" : kind}</span>{fresh > 0 && <small>+{fileCount(fresh)}<span className="visually-hidden"> new</span></small>}</li>;
  })}</ul>;
}
