import { useEffect, useId, useState } from "react";
import type { ApiClient } from "../api";
import type { PauseDto, PauseScope, PrefetchHold, ProviderDto, QuietHoursDto, ScanHold, WorkScheduleResponse } from "../contracts";
import { readBackText, RefreshSettings } from "./CrawlRefresh";
import { useOperation } from "./FileDetails";
import { ReadStatus, useResource } from "./WorkspacePanels";

const REFRESH_MS = 15_000;

const SCAN_HOLDS: Record<ScanHold, string> = {
  pause_all: "All work is paused.",
  offline: "Offline mode is on.",
  switched_off: "Automatic scans are switched off above.",
  optional_paused: "Automatic work is paused.",
  quiet_hours: "Waiting for quiet hours to end.",
  no_provider: "No provider is available for automatic work.",
  low_disk: "Stopped because the disk is almost full.",
  backlog: "Waiting while earlier results are being grouped.",
};

const PREFETCH_HOLDS: Record<PrefetchHold, string> = {
  switched_off: "switched off",
  profile: "off in this resource profile",
  paused: "paused",
  quiet_hours: "waiting for quiet hours to end",
  offline: "offline",
  no_provider: "no provider available",
  requested_work: "waiting for work you started",
  low_disk: "stopped, the disk is almost full",
  provider_errors: "resting after provider errors",
  rarely_used: "resting, its results were rarely opened",
};

const LENGTHS: ReadonlyArray<[string, number | null]> = [
  ["30 minutes", 30],
  ["1 hour", 60],
  ["4 hours", 240],
  ["24 hours", 1440],
  ["until I resume", null],
];

export function minutesToTime(minutes: number): string {
  return `${String(Math.floor(minutes / 60)).padStart(2, "0")}:${String(minutes % 60).padStart(2, "0")}`;
}

export function timeToMinutes(time: string): number | null {
  const match = /^([01]\d|2[0-3]):([0-5]\d)$/.exec(time);
  return match && Number(match[1]) * 60 + Number(match[2]);
}

const clock = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });
const formatTime = (utc: number) => clock.format(new Date(utc * 1000));

function zones(current: string): string[] {
  const local = Intl.DateTimeFormat().resolvedOptions().timeZone;
  const all = typeof Intl.supportedValuesOf === "function" ? Intl.supportedValuesOf("timeZone") : [];
  return [...new Set(["UTC", local, current, ...all])].filter(Boolean);
}

function pauseText(pause: PauseDto): string {
  return pause.until_utc === null ? "Paused until you resume" : `Paused until ${formatTime(pause.until_utc)}`;
}

function PauseControl({ name, pause, busy, onPause, onResume }: {
  name: string; pause: PauseDto | null | undefined; busy: boolean;
  onPause: (minutes: number | null) => void; onResume: () => void;
}) {
  if (pause) return <span className="row-inline"><span>{pauseText(pause)}</span>
    <button type="button" disabled={busy} aria-label={`Resume ${name}`} onClick={onResume}>Resume</button></span>;
  return <select aria-label={`Pause ${name}`} disabled={busy} value="" onChange={e => {
    const length = LENGTHS[Number(e.target.value)];
    if (length) onPause(length[1]);
  }}><option value="" disabled>Pause…</option>
    {LENGTHS.map(([label], index) => <option key={label} value={index}>{label}</option>)}</select>;
}

function QuietHours({ saved, fixed, busy, save }: {
  saved: QuietHoursDto; fixed: boolean; busy: boolean;
  save: (quiet: QuietHoursDto, fixed: boolean) => void;
}) {
  const hint = useId();
  const [draft, setDraft] = useState(saved);
  const [start, setStart] = useState(minutesToTime(saved.start_minute));
  const [end, setEnd] = useState(minutesToTime(saved.end_minute));
  const startMinute = timeToMinutes(start);
  const endMinute = timeToMinutes(end);
  const valid = startMinute !== null && endMinute !== null && (!draft.enabled || startMinute !== endMinute);
  const changed = JSON.stringify({ ...draft, start_minute: startMinute, end_minute: endMinute }) !== JSON.stringify({ ...saved });
  return <form onSubmit={e => {
    e.preventDefault();
    if (valid) save({ ...draft, start_minute: startMinute, end_minute: endMinute }, fixed);
  }}>
    <fieldset className="provider-fields" disabled={busy}>
      <label className="check-row"><input type="checkbox" checked={draft.enabled} aria-describedby={hint}
        onChange={e => setDraft({ ...draft, enabled: e.target.checked })}/> Keep quiet hours</label>
      <p id={hint} className="muted">No automatic scans, loading ahead or new video thumbnails in this period. What you open yourself still loads.</p>
      {draft.enabled && <>
        <label>From<input type="time" required value={start} onChange={e => setStart(e.target.value)}/></label>
        <label>To<input type="time" required value={end} onChange={e => setEnd(e.target.value)}/></label>
        <label>Time zone<select value={draft.timezone} onChange={e => setDraft({ ...draft, timezone: e.target.value })}>
          {zones(draft.timezone).map(zone => <option key={zone}>{zone}</option>)}</select></label>
        <label className="check-row"><input type="checkbox" checked={draft.hold_queue}
          onChange={e => setDraft({ ...draft, hold_queue: e.target.checked })}/> Also hold queued downloads and scans</label>
        {startMinute !== null && startMinute === endMinute && <p role="alert">Choose different start and end times.</p>}
      </>}
      {changed && <button className="primary-btn" disabled={!valid}>Save quiet hours</button>}
    </fieldset></form>;
}

function scanText(cadence: NonNullable<WorkScheduleResponse["groups"][number]["cadence"]>, now: number): string {
  const every = `about every ${Math.round(cadence.interval_secs / 60)} min`;
  if (cadence.error_streak > 0) return `Last scan failed, next try ${formatTime(cadence.next_due_utc)}`;
  return cadence.next_due_utc <= now ? `Due now, ${every}` : `Next ${formatTime(cadence.next_due_utc)}, ${every}`;
}

/** Automatic scans, quiet hours and every pause level except single jobs, which pause in Transfers. */
export function SchedulePanel({ client, providers, onSwitchesChanged }: {
  client: ApiClient; providers: ProviderDto[]; onSwitchesChanged: () => void;
}) {
  const schedule = useResource(() => client.getWorkSchedule());
  const op = useOperation();
  const { refresh, setData } = schedule;
  useEffect(() => {
    const timer = window.setInterval(() => { if (!document.hidden) void refresh(); }, REFRESH_MS);
    return () => window.clearInterval(timer);
  }, [refresh]);
  const run = (change: () => Promise<WorkScheduleResponse>) => op.run(async () => {
    setData(await change());
    onSwitchesChanged();
  });
  const control = (name: string, scope: PauseScope, pause: PauseDto | null | undefined) =>
    <PauseControl name={name} pause={pause} busy={op.busy}
      onPause={minutes => void run(() => client.pauseWork(scope, minutes))}
      onResume={() => void run(() => client.resumeWork(scope))}/>;
  const data = schedule.data;
  const status = <ReadStatus {...schedule} loading={!data && !schedule.error} retry={refresh}/>;
  if (!data) return <section className="panel"><h2>Schedule</h2>{status}</section>;
  const { quiet_hours, fixed_connections, pause_all_until_utc, optional, providers: pausedProviders, groups: pausedGroups } = data.schedule;
  const names = new Map(providers.map(p => [p.endpoint_id, p.name]));
  const allPaused = data.scan_hold === "pause_all" ? { until_utc: pause_all_until_utc } : null;
  return <><section className="panel"><h2>Pause</h2>{status}
      {op.error && <p role="alert">{op.error}</p>}
      <ul className="member-list schedule-list">
        <li><span><strong>All work</strong><small>Nothing new starts, including downloads.</small></span>
          {control("all work", { scope: "all" }, allPaused)}</li>
        <li><span><strong>Automatic work</strong><small>Scans of followed groups and loading ahead. Your downloads continue.</small></span>
          {control("automatic work", { scope: "optional" }, optional)}</li>
        {data.connections.map(({ endpoint_id, load }) => {
          const name = names.get(endpoint_id) ?? `Provider ${endpoint_id}`;
          return <li key={endpoint_id}><span><strong>{name}</strong>
            <small>{load.active} of {load.hard_cap} connections in use. Crawls and downloads use up to {load.active_limit} for now.</small></span>
            {control(name, { scope: "provider", id: endpoint_id }, pausedProviders[endpoint_id])}</li>;
        })}
      </ul>
      <label className="check-row panel-footer"><input type="checkbox" checked={!fixed_connections} disabled={op.busy}
        onChange={e => void run(() => client.updateWorkSchedule({ quiet_hours, fixed_connections: !e.target.checked }))}/> Use only as many connections as help, within your limit</label>
    </section>
    <section className="panel"><h2>Quiet hours</h2>
      <QuietHours key={JSON.stringify(quiet_hours)} saved={quiet_hours} fixed={fixed_connections} busy={op.busy}
        save={(quiet, fixed) => void run(() => client.updateWorkSchedule({ quiet_hours: quiet, fixed_connections: fixed }))}/></section>
    <section className="panel"><h2>Automatic scans</h2>
      {data.scan_hold && <p role="status">{SCAN_HOLDS[data.scan_hold]}</p>}
      <RefreshSettings client={client} data={data} onSaved={setData} />
      {data.groups.length === 0 ? <p className="empty-note">Follow a newsgroup to scan it automatically.</p> :
        <ul className="member-list schedule-list">{data.groups.map(group => <li key={group.group_id}>
          <span><strong>{group.group_name}</strong><small>{group.cadence ? scanText(group.cadence, data.now_utc) : "Not scanned yet"}
            {group.cadence?.last_new_articles != null && ` · ${group.cadence.last_new_articles.toLocaleString()} new last time`}</small>
            {readBackText(group) && <small>{readBackText(group)}</small>}</span>
          {control(group.group_name, { scope: "group", id: group.group_id }, pausedGroups[group.group_id])}</li>)}</ul>}
      <p className="muted">Loading ahead: {data.prefetch.hold ? PREFETCH_HOLDS[data.prefetch.hold] : "ready"}. {data.prefetch.used + data.prefetch.unused > 0 && `You opened ${data.prefetch.used.toLocaleString()} of the ${(data.prefetch.used + data.prefetch.unused).toLocaleString()} files it loaded.`}</p>
      <p className="muted">Scans run while BinDiggity runs, also when this window is closed. Scans missed while it was off run once.</p>
    </section></>;
}
