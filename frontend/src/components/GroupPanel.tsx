import { useId, useState, type ReactNode } from "react";
import type { ApiClient } from "../api";
import type { DecimalId, GroupRefreshDto, GroupScheduleDto, NewsgroupDto, ProviderDto, WorkScheduleResponse } from "../contracts";
import { DEFAULT_HEADERS, headerProblem, MAX_HEADERS, MIN_HEADERS, readBackText, validHeaders } from "./CrawlRefresh";
import { useOperation } from "./FileDetails";
import { formatUtc, plural } from "./format";
import { GroupCrawl } from "./GroupCrawl";
import { RecrawlPanel } from "./RecrawlPanel";

interface Props {
  client: ApiClient;
  group: NewsgroupDto;
  /** The providers that are in use. */
  providers: ProviderDto[];
  schedule: WorkScheduleResponse | null;
  onSchedule: (data: WorkScheduleResponse) => void;
  refresh: () => void;
  onJobChanged: () => void;
  onTransfers: (id: DecimalId) => void;
  onSettings: (tab: "Automation" | "Storage") => void;
  /** Buttons for the newsgroup as a whole. */
  children: ReactNode;
}

const STOP_LENGTHS: ReadonlyArray<[string, number]> = [["30 minutes", 30], ["1 hour", 60], ["4 hours", 240], ["24 hours", 1440]];

/** Everything about one newsgroup: its settings, how far it was read at each provider, and crawls of a part of it. */
export function GroupPanel({ client, group, providers, schedule, onSchedule, refresh, onJobChanged, onTransfers, onSettings, children }: Props) {
  const id = useId();
  const plan = schedule?.groups.find(g => g.group_id === group.group_id);
  const op = useOperation();
  return <div className="group-panel" role="region" aria-label={`Settings of ${group.group_name}`}>
    {plan && <section aria-labelledby={id + "settings"}><h3 id={id + "settings"}>Settings</h3>
      <GroupSettings client={client} plan={plan} defaults={schedule!} onSaved={onSchedule} onSettings={onSettings} /></section>}
    {plan && plan.sources.length > 0 && <section aria-labelledby={id + "read"}><h3 id={id + "read"}>At each provider</h3>
      <dl className="group-sources">{plan.sources.map(source => <div key={source.endpoint_id}>
        <dt>{providers.find(p => p.endpoint_id === source.endpoint_id)?.name ?? `Provider ${source.endpoint_id}`}</dt>
        <dd>{[readBackText(source, plan.keep_days) || (source.cadence?.last_completed_utc ? "New posts read" : "Not refreshed yet"),
          source.cadence?.last_completed_utc ? `last crawl ${formatUtc(source.cadence.last_completed_utc)}` : "",
          // The first crawl of a newsgroup counts as 1, whatever it read.
          (source.cadence?.last_new_articles ?? 0) > 1 ? `${source.cadence!.last_new_articles!.toLocaleString()} new` : ""].filter(Boolean).join(" · ")}
          {(source.cadence?.error_streak ?? 0) > 0 && ` · the last crawl failed`}</dd></div>)}</dl></section>}
    {providers.length > 0 && <section aria-labelledby={id + "crawl"}><h3 id={id + "crawl"}>Crawl a part of it</h3>
      <GroupCrawl {...{ client, group, providers, refresh, onJobChanged, onTransfers }} /></section>}
    {providers.length > 0 && <RecrawlPanel {...{ client, group, providers, onJobChanged }} />}
    <div className="group-panel-footer">
      {plan && !schedule?.schedule.groups[group.group_id] && <select aria-label={`Stop ${group.group_name} for a while`} disabled={op.busy} value="" onChange={e => {
        const minutes = Number(e.target.value);
        void op.run(async () => { onSchedule(await client.pauseWork({ scope: "group", id: group.group_id }, minutes)); onJobChanged(); });
      }}><option value="" disabled>Stop for…</option>{STOP_LENGTHS.map(([label, minutes]) => <option key={minutes} value={minutes}>{label}</option>)}</select>}
      {children}
    </div>
    {op.error && <p role="alert">{op.error}</p>}
  </div>;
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
  const problemId = useId();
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
  }}><fieldset className="field-row" disabled={op.busy}>
    <label>Automatic refresh<select value={choiceOf(settings.auto_refresh)} onChange={e => void save({ auto_refresh: ownOf(e.target.value) })}>
      <option value="default">Default ({defaults.auto_refresh ? "on" : "off"})</option><option value="on">On</option><option value="off">Off</option></select></label>
    <label>Headers per refresh<select value={limit} onChange={e => {
      if (e.target.value === "own") setTyping(true);
      else void save({ headers_per_refresh: e.target.value === "none" ? { most: null } : null });
    }}><option value="default">Default ({headers_per_refresh?.toLocaleString() ?? "no limit"})</option>
      <option value="none">No limit</option><option value="own">Another number…</option></select></label>
    {limit === "own" && <label>Number of headers<input type="number" min={MIN_HEADERS} max={MAX_HEADERS} step="1" value={count}
      aria-invalid={!valid || undefined} aria-describedby={valid ? undefined : problemId} onChange={e => setCount(e.target.value)} /></label>}
    {limit === "own" && (typing || Number(count) !== saved?.most) && <button className="primary-btn" disabled={!valid}>Save</button>}
    <label>Older posts<select value={choiceOf(settings.read_older)} onChange={e => void save({ read_older: ownOf(e.target.value) })}>
      <option value="default">Default ({read_older ? "read them too" : "new posts only"})</option><option value="on">Read them too</option><option value="off">New posts only</option></select></label>
    </fieldset>
    {limit === "own" && !valid && <p id={problemId} role="alert">{headerProblem}</p>}
    {op.error && <p role="alert">{op.error}</p>}
    <p className="muted">{own ? <>This newsgroup has its own settings. <button type="button" className="link-button" disabled={op.busy}
        onClick={() => void save({ auto_refresh: null, headers_per_refresh: null, read_older: null })}>Use the defaults</button></>
      : <>These follow the <button type="button" className="link-button" onClick={() => onSettings("Automation")}>default refresh</button>, also when you change it.</>}
      {" "}Posts are kept {keep_days === null ? "for as long as you like" : `for ${plural(keep_days, "day")}`}. <button type="button" className="link-button"
        onClick={() => onSettings("Storage")}>Change how long</button></p>
  </form>;
}
