import { useId, useState, type ReactNode } from "react";
import type { ApiClient } from "../api";
import type { DecimalId, DurableJobDto, GroupRefreshDto, GroupScheduleDto, NewsgroupDto, ProviderDto, WorkScheduleResponse } from "../contracts";
import { crawledBackTo, DEFAULT_HEADERS, headerProblem, MAX_HEADERS, MIN_HEADERS, readBackText, validHeaders } from "./CrawlRefresh";
import { relativeAge, useOperation } from "./FileDetails";
import { plural } from "./format";
import { GroupCrawl } from "./GroupCrawl";
import { AlertIcon } from "./Icons";
import { RecentJobs } from "./JobList";
import { PillSelect } from "./PillSelect";
import { RecrawlPanel } from "./RecrawlPanel";
import { activeJob } from "./useTransfers";
import { SectionTabs } from "./WorkspacePanels";
import { Skeleton } from "./Skeleton";
import { ProgressBar } from "./ProgressBar";
import { off } from "./tip";

export type GroupTab = "Settings" | "Crawls" | "Crawl a part";

interface Props {
  client: ApiClient;
  group: NewsgroupDto;
  /** The providers that are in use. */
  providers: ProviderDto[];
  schedule: WorkScheduleResponse | null;
  /** Why there is no schedule, or none that is up to date. */
  scheduleError: string;
  onSchedule: (data: WorkScheduleResponse) => void;
  refresh: () => void;
  onJobChanged: () => void;
  onStatus: (text: string) => void;
  onSettings: (tab: "Automation" | "Storage") => void;
  tab: GroupTab;
  /** With a job, that crawl is marked. */
  onTab: (tab: GroupTab, job?: DecimalId) => void;
  focusJob?: DecimalId;
  /** All crawls of the newsgroup. */
  crawls: readonly DurableJobDto[];
  providerOf: (job: DurableJobDto) => string | undefined;
  reconcileJob: (job: DurableJobDto) => void;
  /** Opens the list of the crawls of all newsgroups. */
  onAllCrawls: () => void;
  /** Buttons for the newsgroup as a whole. */
  children: ReactNode;
}

const STOP_LENGTHS: ReadonlyArray<[string, number]> = [["30 minutes", 30], ["1 hour", 60], ["4 hours", 240], ["24 hours", 1440]];
const RECENT = 10;

/** Everything about one newsgroup: its settings, its crawls, and more to crawl. */
export function GroupPanel({ client, group, providers, schedule, scheduleError, onSchedule, refresh, onJobChanged, onStatus, onSettings, tab, onTab, focusJob, crawls, providerOf, reconcileJob, onAllCrawls, children }: Props) {
  const id = useId();
  const plan = schedule?.groups.find(g => g.group_id === group.group_id);
  const op = useOperation();
  const unused = plan?.sources.filter(source => !source.used).map(source => source.endpoint_id) ?? [];
  const open = crawls.filter(job => activeJob(job) || job.state === "paused").length;
  return <div className="group-panel" role="region" aria-label={`Settings of ${group.group_name}`}>
    <SectionTabs label={`About ${group.group_name}`} value={tab} tabs={providers.length ? ["Settings", "Crawls", "Crawl a part"] : ["Settings", "Crawls"]} change={onTab}
      labels={{ Crawls: <>Crawls{open > 0 && <span className="tab-count">{open}</span>}</> }}>
      {tab === "Settings" && <>
        {plan ? <div className="group-columns">
          <section aria-labelledby={id + "refresh"}><h3 id={id + "refresh"}>Refresh</h3>
            <GroupSettings client={client} plan={plan} defaults={schedule!} onSaved={onSchedule} onSettings={onSettings} /></section>
          {plan.sources.length > 0 && <section aria-labelledby={id + "read"}><h3 id={id + "read"}>Accounts</h3>
            <Accounts {...{ client, plan, onSchedule, onJobChanged }} nameOf={endpoint => providers.find(p => p.endpoint_id === endpoint)?.name ?? `Provider ${endpoint}`} /></section>}
        </div> : schedule ? <p className="muted">Follow this newsgroup to refresh it by itself.</p>
          : scheduleError ? <p className="muted">Its settings could not be read. Use Retry above the list.</p> : <Skeleton label="Loading its settings…" />}
        <div className="group-panel-footer">
          {plan && !schedule?.schedule.groups[group.group_id] && <PillSelect label={`Stop ${group.group_name} for a while`} text="Stop for a while" disabled={op.busy} value="" onChange={value => {
            void op.run(async () => { onSchedule(await client.pauseWork({ scope: "group", id: group.group_id }, Number(value))); onJobChanged(); });
          }}><option value="" disabled hidden></option>{STOP_LENGTHS.map(([label, minutes]) => <option key={minutes} value={minutes}>{label}</option>)}</PillSelect>}
          <span className="grow" />
          {children}
        </div>
        {op.error && <p role="alert">{op.error}</p>}
      </>}
      {tab === "Crawls" && (crawls.length ? <>
        <RecentJobs jobs={crawls} most={RECENT} ofOneGroup {...{ client, focusJob, providerOf }} refresh={onJobChanged} status={onStatus} reconcile={reconcileJob} />
        {crawls.length > RECENT && <p className="muted">These are the {RECENT} newest of {crawls.length.toLocaleString()}. <button type="button" className="link-button" onClick={onAllCrawls}>Show all crawls</button></p>}
      </> : <p className="empty-note">This newsgroup has not been crawled yet.</p>)}
      {tab === "Crawl a part" && <div className="group-columns">
        <section aria-labelledby={id + "crawl"}><h3 id={id + "crawl"}>Crawl only some posts</h3>
          <GroupCrawl key={unused.join()} {...{ client, group, providers, unused, refresh, onJobChanged }} onShowJob={job => onTab("Crawls", job)} /></section>
        <RecrawlPanel key={unused.join() + "again"} {...{ client, group, providers, unused, onJobChanged }} /></div>}
    </SectionTabs>
  </div>;
}

/** Which accounts it is crawled from, and how far it was read at each. */
function Accounts({ client, plan, nameOf, onSchedule, onJobChanged }: {
  client: ApiClient; plan: GroupScheduleDto; nameOf: (id: DecimalId) => string; onSchedule: Props["onSchedule"]; onJobChanged: () => void;
}) {
  const op = useOperation();
  const { sources, keep_days, settings, group_id } = plan;
  const used = sources.filter(source => source.used).map(source => source.endpoint_id);
  const choose = (endpoint: DecimalId) => op.run(async () => {
    const next = used.includes(endpoint) ? used.filter(other => other !== endpoint) : [...used, endpoint];
    // With all of them it follows the default again, which includes accounts that are added later.
    const all = sources.every(source => next.includes(source.endpoint_id));
    onSchedule(await client.updateGroupRefresh(group_id, { ...settings, providers: all ? null : next }));
    onJobChanged();
  });
  return <>
    <ul className="group-sources">{sources.map(source => {
      const { endpoint_id, cadence, read_back: read } = source;
      const back = crawledBackTo(source);
      const facts = [!source.used && "Not crawled from here", back && `Crawled back to ${back}`,
        readBackText(source, keep_days) || (cadence?.last_completed_utc ? "New posts read" : source.used && !back && "Not crawled yet"),
        cadence?.last_completed_utc && `Last crawl ${relativeAge(cadence.last_completed_utc)}`,
        // The first crawl of a newsgroup counts as 1, whatever it read.
        (cadence?.last_new_articles ?? 0) > 1 && `${cadence!.last_new_articles!.toLocaleString()} new posts`].filter(Boolean).join(" · ");
      return <li key={endpoint_id} data-off={!source.used || undefined}>
        {sources.length > 1 ? <label className="check-row"><input type="checkbox" checked={source.used}
          disabled={op.busy || source.used && used.length === 1} {...off(source.used && used.length === 1 && "It needs at least one account")} onChange={() => void choose(endpoint_id)} />{nameOf(endpoint_id)}</label> : <strong>{nameOf(endpoint_id)}</strong>}
        {read && read.articles > 0 && <ProgressBar value={Math.min(read.covered, read.articles)} max={read.articles} state="done" label={`Read from ${nameOf(endpoint_id)}`} />}
        <p>{facts}</p>
        {(cadence?.error_streak ?? 0) > 0 && <p className="group-problem"><AlertIcon size={16} />The last crawl failed</p>}</li>;
    })}</ul>
    {sources.length > 1 && <p className="muted">{settings.providers ? "Crawled only from the accounts you chose here." : "By default it is crawled from every account that has it."}
      {" "}Files still open and download from any of your accounts.</p>}
    {op.error && <p role="alert">{op.error}</p>}
  </>;
}

type Choice = "default" | "on" | "off";
const choiceOf = (own: boolean | null): Choice => own === null ? "default" : own ? "on" : "off";
const ownOf = (choice: string) => choice === "default" ? null : choice === "on";

/** Each setting follows the default until something else is chosen here. A choice is saved at once. */
function GroupSettings({ client, plan, defaults, onSaved, onSettings }: {
  client: ApiClient; plan: GroupScheduleDto; defaults: WorkScheduleResponse; onSaved: Props["onSchedule"]; onSettings: Props["onSettings"];
}) {
  const { settings, group_id, keep_days } = plan;
  const { headers_per_refresh, read_older } = defaults.schedule;
  const saved = settings.headers_per_refresh;
  const op = useOperation();
  // While a number is typed it is not saved yet.
  const [typing, setTyping] = useState(false);
  const [count, setCount] = useState(String(saved?.most ?? headers_per_refresh ?? DEFAULT_HEADERS));
  const limit = typing || (saved && saved.most !== null) ? "own" : saved ? "none" : "default";
  const valid = validHeaders(Number(count));
  const save = (change: Partial<GroupRefreshDto>) => op.run(async () => {
    onSaved(await client.updateGroupRefresh(group_id, { ...settings, ...change }));
    if ("headers_per_refresh" in change) setTyping(false);
  });
  const own = Object.values(settings).some(value => value !== null);
  return <form aria-label={`Refresh of ${plan.group_name}`} onSubmit={e => {
    e.preventDefault();
    if (limit === "own" && valid) void save({ headers_per_refresh: { most: Number(count) } });
  }}><fieldset className="setting-rows" disabled={op.busy}>
    <Setting label="Automatic refresh" help="Looks for new posts every 5 to 60 minutes, depending on how much is posted.">{field =>
      <select {...field} value={choiceOf(settings.auto_refresh)} onChange={e => void save({ auto_refresh: ownOf(e.target.value) })}>
        <option value="default">Default ({defaults.auto_refresh ? "on" : "off"})</option><option value="on">On</option><option value="off">Off</option></select>}</Setting>
    <Setting label="Headers per refresh" help="The most that one refresh reads from each account.">{field =>
      <select {...field} value={limit} onChange={e => {
        if (e.target.value === "own") setTyping(true);
        else void save({ headers_per_refresh: e.target.value === "none" ? { most: null } : null });
      }}><option value="default">Default ({headers_per_refresh?.toLocaleString() ?? "no limit"})</option>
        <option value="none">No limit</option><option value="own">Another number…</option></select>}</Setting>
    {limit === "own" && <Setting label="Number of headers" help={valid ? "" : headerProblem} wrong={!valid}>{field => <span className="row-inline">
      <input {...field} type="number" min={MIN_HEADERS} max={MAX_HEADERS} step="1" value={count} onChange={e => setCount(e.target.value)} />
      {(typing || Number(count) !== saved?.most) && <button className="primary-btn" disabled={!valid} {...off(!valid && headerProblem)}>Save</button>}</span>}</Setting>}
    <Setting label="Older posts" help="What a refresh does once it has the new posts.">{field =>
      <select {...field} value={choiceOf(settings.read_older)} onChange={e => void save({ read_older: ownOf(e.target.value) })}>
        <option value="default">Default ({read_older ? "read them too" : "new posts only"})</option><option value="on">Read them too</option><option value="off">New posts only</option></select>}</Setting>
    <div className="setting-row"><div><strong>Keep posts</strong><p>{keep_days === null ? "For as long as you like" : `For ${plural(keep_days, "day")}`}</p></div>
      <button type="button" className="link-button" onClick={() => onSettings("Storage")}>Change how long</button></div>
    </fieldset>
    {op.error && <p role="alert">{op.error}</p>}
    <p className="muted">{own ? <>This newsgroup has its own settings. <button type="button" className="link-button" disabled={op.busy}
        onClick={() => void save({ auto_refresh: null, headers_per_refresh: null, read_older: null, providers: null })}>Use the defaults</button></>
      : <>These follow the <button type="button" className="link-button" onClick={() => onSettings("Automation")}>default refresh</button>, also when you change it.</>}</p>
  </form>;
}

/** One line: what it is and what it does on the left, its control on the right. */
function Setting({ label, help, wrong = false, children }: {
  label: string; help: string; wrong?: boolean; children: (field: { id: string; "aria-describedby"?: string; "aria-invalid"?: true }) => ReactNode;
}) {
  const id = useId();
  return <div className="setting-row"><div><label htmlFor={id}>{label}</label>{help && <p id={id + "help"} role={wrong ? "alert" : undefined}>{help}</p>}</div>
    {children({ id, ...(help && { "aria-describedby": id + "help" }), ...(wrong && { "aria-invalid": true }) })}</div>;
}
