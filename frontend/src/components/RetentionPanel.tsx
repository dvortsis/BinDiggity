import { useEffect, useId, useState } from "react";
import type { ApiClient } from "../api";
import type { NewsgroupDto, RetentionHold, RetentionPlanDto, RetentionRuleDto } from "../contracts";
import { useOperation } from "./FileDetails";
import { formatBytes, formatUtc } from "./format";
import { ReadStatus, useResource } from "./WorkspacePanels";
import { GroupName } from "./GroupName";
import { off } from "./tip";
import { CheckIcon } from "./Icons";

const REFRESH_MS = 15_000;
const MAX_DAYS = 36_500;

const HOLDS: Record<RetentionHold, string> = {
  compacting: "Waiting, because the catalog is being compacted.",
  protect_rule: "Nothing is removed now, because a protect rule with search conditions is on. Turn it off under Rules to let the cleanup run. Rules that protect single files do not stop it.",
  switched_off: "Waiting, because automatic work is off. Turn it on under Settings, Automation to let the cleanup run.",
  pause_all: "Waiting, because all work is paused.",
  optional_paused: "Waiting, because automatic work is paused.",
  quiet_hours: "Waiting for quiet hours to end.",
};

const days = (count: number) => `${count.toLocaleString()} ${count === 1 ? "day" : "days"}`;
const files = (count: number) => `${count.toLocaleString()} ${count === 1 ? "file" : "files"}`;

function lastRun(rule: RetentionRuleDto): string {
  if (rule.last_error) return `The last cleanup failed and is tried again within an hour: ${rule.last_error}`;
  if (rule.last_run_utc === null) return "Not finished yet";
  const kept = rule.last_kept_files ? `, ${files(rule.last_kept_files)} kept` : "";
  return `Last cleaned ${formatUtc(rule.last_run_utc)}: ${files(rule.last_removed_files)} removed${kept}`;
}

/** What a removal of old posts leaves alone. */
export function Kept({ kinds }: { kinds: readonly string[] }) {
  return <p className="kept"><strong>Always stays:</strong>{kinds.map(kind => <span key={kind} className="tag"><CheckIcon size={14} />{kind}</span>)}</p>;
}

/** Automatic removal of old posts, by newsgroup. Off until the user confirms a limit. */
export function RetentionPanel({ client, groups, reusable = 0 }: {
  client: ApiClient; groups: NewsgroupDto[]; /** Bytes that compacting gives back, when it is worth it. */ reusable?: number;
}) {
  const retention = useResource(() => client.getRetention());
  const op = useOperation();
  const [groupId, setGroupId] = useState("");
  const [keep, setKeep] = useState("21");
  const [preview, setPreview] = useState<{ group: NewsgroupDto; keepDays: number; plan: RetentionPlanDto } | null>(null);
  const ids = useId();
  const { data, refresh, setData } = retention;
  useEffect(() => {
    const timer = window.setInterval(() => { if (!document.hidden) void refresh(); }, REFRESH_MS);
    return () => window.clearInterval(timer);
  }, [refresh]);
  const keepDays = Number(keep);
  const valid = keep.trim() !== "" && Number.isInteger(keepDays) && keepDays >= 1 && keepDays <= MAX_DAYS;
  const group = groups.find(g => g.group_id === groupId);
  const change = (update: () => void) => { update(); setPreview(null); };

  return <section className="panel" aria-labelledby={ids + "title"}>
    <h2 id={ids + "title"}>Remove old posts automatically</h2>
    <div id={ids + "about"}><p className="panel-lead">Once a day, posts older than a newsgroup's limit are removed.</p>
      <Kept kinds={["Downloaded", "Bookmarked", "Protected", "Queued", "Without a date", "Kept by another newsgroup"]} /></div>
    <ReadStatus {...retention} loading={!data && !retention.error} retry={refresh} />
    {data?.hold && (data.rules.length > 0 || preview) && <p role="status">{HOLDS[data.hold]}</p>}
    {data && (data.rules.length ? <ul className="member-list schedule-list">{data.rules.map(rule => <li key={rule.group_id}>
      <span><strong><GroupName name={rule.group_name} /></strong><small>Keeps {days(rule.keep_days)}. {lastRun(rule)}</small></span>
      <span className="row-actions">
        <button type="button" disabled={op.busy} aria-label={`Change cleanup of ${rule.group_name}`}
          onClick={() => change(() => { setGroupId(rule.group_id); setKeep(String(rule.keep_days)); })}>Change</button>
        <button type="button" disabled={op.busy} aria-label={`Turn off cleanup of ${rule.group_name}`}
          onClick={() => op.run(async () => { setPreview(null); setData(await client.setRetention(rule.group_id, null)); })}>Turn off</button>
      </span></li>)}</ul> : <p className="empty-note">Off. No newsgroup has a limit yet.</p>)}
    {reusable > 0 && <p>{formatBytes(reusable)} can be given back to the disk.{" "}
      <button type="button" className="link-button" onClick={() => document.getElementById("compact-heading")?.focus()}>Show how</button></p>}
    <form onSubmit={event => {
      event.preventDefault();
      if (!group || !valid) return;
      void op.run(async () => setPreview({ group, keepDays, plan: await client.planRetention(group.group_id, keepDays) }));
    }}>
      <div className="field-row">
        <label>Newsgroup <select aria-describedby={ids + "about"} required disabled={op.busy} value={groupId}
          onChange={e => change(() => setGroupId(e.target.value))}>
          <option value="">Choose a newsgroup</option>
          {groups.map(g => <option key={g.group_id} value={g.group_id}>{g.group_name}</option>)}</select></label>
        <label>Keep posts for (days) <input type="number" min={1} max={MAX_DAYS} step={1} disabled={op.busy} value={keep}
          aria-invalid={!valid || undefined} aria-describedby={valid ? undefined : ids + "error"}
          onChange={e => change(() => setKeep(e.target.value))} /></label>
        {!preview && <button disabled={op.busy || !group || !valid} {...off(!group ? "Choose a newsgroup first" : !valid && "Enter a whole number of days first")}>Preview</button>}
      </div>
      {!valid && <p id={ids + "error"} role="alert">Enter a whole number from 1 through 36,500 days.</p>}
    </form>
    {preview && <div className="confirm-box row-inline">
      <span role="status">{preview.plan.expired_files
        ? `Up to ${files(preview.plan.expired_files)} in ${preview.group.group_name} are older than ${days(preview.keepDays)}. ${data?.hold ? "Removal starts once nothing holds it back," : "Removal starts within a minute"} and then repeats every day. Removed posts are not crawled again.`
        : `Nothing in ${preview.group.group_name} is older than ${days(preview.keepDays)} yet. The check repeats every day.`}</span>
      <button type="button" className="danger-btn" disabled={op.busy} onClick={() => op.run(async () => {
        setData(await client.setRetention(preview.group.group_id, preview.keepDays));
        setPreview(null);
        setGroupId("");
      })}>Turn on</button>
      <button type="button" disabled={op.busy} onClick={() => setPreview(null)}>Cancel</button>
    </div>}
    {op.error && <p role="alert">{op.error}</p>}
  </section>;
}
