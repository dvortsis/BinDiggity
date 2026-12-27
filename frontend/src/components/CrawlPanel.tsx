import { useContext, useMemo } from "react";
import type { DurableJobDto } from "../contracts";
import { relativeAge } from "./FileDetails";
import { crawlDay, groupName, runningByGroup, summarizeCrawls, type CrawlFind } from "./crawlProgress";
import { CrawlSpeedContext, headersPerSecond } from "./crawlSpeed";
import { FindCounts, SpeedLine } from "./CrawlStatus";
import { plural } from "./format";
import { ChevronRightIcon } from "./Icons";
import { jobStateLabel } from "./JobList";
import { durationText } from "./queueFigures";
import { Skeleton } from "./Skeleton";

/** More rows than this belong on the Groups page. */
const ROWS = 5;
const REPAIRS = ["parts", "identified"];
const filesOf = (finds: readonly CrawlFind[]) => finds.reduce((sum, find) => sum + (REPAIRS.includes(find.kind) ? 0 : find.count), 0);

export interface CrawlPanelProps {
  jobs: readonly DurableJobDto[] | null;
  jobsAtUtc?: number | null;
  error: string;
  pauseAll?: boolean;
  offlineMode?: boolean;
  onOpen: () => void;
  onViewJob: (job: DurableJobDto) => void;
}

/** The figures of the crawls for the home screen: what runs now, and what the last 24 hours brought. */
export function CrawlPanel({ jobs, jobsAtUtc, error, pauseAll, offlineMode, onOpen, onViewJob }: CrawlPanelProps) {
  const speed = useContext(CrawlSpeedContext);
  const now = useMemo(() => summarizeCrawls(jobs, jobsAtUtc), [jobs, jobsAtUtc]);
  const day = useMemo(() => jobs && crawlDay(jobs, jobsAtUtc ?? Date.now() / 1000), [jobs, jobsAtUtc]);
  const groups = useMemo(() => runningByGroup(jobs ?? []), [jobs]);
  const left = now.total !== null && speed.now ? (now.total - now.done) / speed.now : null;
  const running = now.running > 0;
  const state = !jobs ? "" : running ? [plural(now.groups, "newsgroup"), now.queued > 0 && `${now.queued.toLocaleString()} waiting`].filter(Boolean).join(" · ")
    : pauseAll ? "Pause all is on. No crawl starts." : offlineMode ? "Offline mode is on. No crawl starts."
    : now.queued ? now.waitingForProvider ? "Waiting for the provider" : `${plural(now.queued, "crawl")} waiting` : "No crawl is running.";
  return <section className="panel crawl-panel" aria-labelledby="home-crawls">
    <div className="panel-heading"><h2 id="home-crawls">Crawls</h2><span className="crawl-panel-state">{state}</span>
      <button type="button" className="link-button" onClick={onOpen}>Open Groups <ChevronRightIcon size={16} /></button></div>
    {error && <p role="alert">{error}</p>}
    {!jobs && !error && <Skeleton label="Loading crawls…" rows={2} />}
    {day && <>
      <dl className="crawl-figures" data-running={running || undefined}>
        {running && <>
          <div className="crawl-figure-wide"><dt>Headers read</dt>
            <dd>{now.done.toLocaleString()}{now.total !== null && <small> of {now.total.toLocaleString()}</small>}</dd>
            {now.percent !== null && <dd className="crawl-bar"><progress value={now.done} max={now.total!} aria-label="All running crawls" /><span>{now.percent}%</span></dd>}</div>
          <div><dt>Speed</dt><dd>{speed.now === null ? <small>Measuring…</small> : <>{headersPerSecond(speed.now)}<small> headers/s</small></>}</dd>
            <dd className="crawl-line"><SpeedLine points={speed.points} /></dd></div>
          <div><dt>Time left</dt><dd>{left === null ? <small>{now.total === null ? "Not known yet" : "Measuring…"}</small> : left <= 0 ? "Finishing" : `~${durationText(left)}`}</dd></div>
          <div><dt>New files</dt><dd>{filesOf(now.finds).toLocaleString()}</dd>
            <dd className="find-counts"><FindCounts finds={now.finds} /></dd></div>
        </>}
        <div className="crawl-day"><dt title="Crawls that ended in the last 24 hours">Last 24 hours</dt>
          {day.ended ? <>
            <dd>{filesOf(day.finds).toLocaleString()}<small> new files</small></dd>
            {!running && <dd className="find-counts"><FindCounts finds={day.finds} /></dd>}
            <dd className="crawl-note">{day.headers.toLocaleString()} headers · {plural(day.ended, "crawl")}{day.failed > 0 && <b> · {day.failed.toLocaleString()} failed</b>}</dd></>
            : <dd><small>No crawl ended</small></dd>}</div>
        {!running && <div><dt>Last crawl</dt>{day.last ? <><dd className="crawl-last"><button type="button" className="link-button" onClick={() => onViewJob(day.last!)}>{groupName(day.last)}</button></dd>
          <dd className="crawl-note">{jobStateLabel(day.last.state)} · {relativeAge(day.last.updated_at_utc)}</dd></> : <dd><small>None yet</small></dd>}</div>}
      </dl>
      {groups.length > 0 && <ul className="crawl-rows" aria-label="Running crawls by newsgroup">{groups.slice(0, ROWS).map(({ name, jobs: own }) => {
        const one = summarizeCrawls(own);
        return <li key={name}><button type="button" onClick={() => onViewJob(own[0])} title={`Show ${name} in Groups`}>
          <strong>{name}</strong>
          <span className="crawl-bar">{one.total === null ? <progress aria-label={name} /> : <progress value={one.done} max={one.total} aria-label={name} />}<span>{one.percent === null ? "" : `${one.percent}%`}</span></span>
          <span className="crawl-row-count">{one.done.toLocaleString()}{one.total !== null && ` of ${one.total.toLocaleString()}`}<small> headers</small></span>
          <span className="find-counts">{one.finds.length ? <FindCounts finds={one.finds} /> : <small>{one.nothingFound}</small>}</span></button></li>;
      })}</ul>}
      {groups.length > ROWS && <p className="crawl-note"><button type="button" className="link-button" onClick={onOpen}>{plural(groups.length - ROWS, "more newsgroup")} in Groups</button></p>}
    </>}
  </section>;
}
