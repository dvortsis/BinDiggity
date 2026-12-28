import { useEffect, type ReactNode } from "react";
import type { ApiClient } from "../api";
import type { AutomationSwitchDto, CheckHold, CheckResultDto, ContentChecksDto, ContentFactsDto, ContentFindDto, ContentStage, DecimalId, FileRowDto } from "../contracts";
import { useOperation } from "./FileDetails";
import { formatBytes, plural } from "./format";
import { AlertIcon, ArchiveIcon, CheckCircleIcon, NzbIcon, PauseIcon, SettingsIcon } from "./Icons";
import { ProgressBar, type ProgressState } from "./ProgressBar";
import { Skeleton } from "./Skeleton";
import { useResource } from "./WorkspacePanels";

/** While the page is open, it asks this often how far the checks are. */
const ASK_MS = 3_000;
export const IDENTIFY_SWITCH = "auto_identify";

const GB = 1_000_000_000;
const DAILY_LIMITS = [1, 2, 5, 10, 25, 50, 100].map(n => n * GB);

/** Why nothing is fetched at the moment. */
export function holdText(hold: CheckHold, limit: number | null): string {
  switch (hold) {
    case "switched_off": return "Switched off";
    case "paused": return "Paused";
    case "quiet_hours": return "Waits for the end of the quiet hours";
    case "offline": return "Waits until offline mode is off";
    case "no_provider": return "Waits for a provider that automatic work may use";
    case "provider_errors": return "The provider can’t be reached. It tries again by itself";
    case "downloads": return "Waits for your downloads";
    case "crawl": return "Waits for the crawl, which uses the connections";
    case "requested_work": return "Waits for what you opened";
    case "daily_limit": return `Today’s limit${limit ? ` of ${formatBytes(limit)}` : ""} is reached. It goes on tomorrow`;
    case "low_disk": return "Waits for more free disk space";
  }
}

/** How long the rest takes when nothing but the daily limit holds it up. */
export function daysLeft({ settings, waiting_bytes, today }: Pick<ContentChecksDto, "settings" | "waiting_bytes" | "today">): number | null {
  const limit = settings.daily_bytes;
  if (!limit || !waiting_bytes) return null;
  const now = Math.max(0, limit - today.bytes);
  return waiting_bytes <= now ? 0 : Math.ceil((waiting_bytes - now) / limit);
}

const sum = (checks: ContentChecksDto, count: (stage: ContentChecksDto["stages"][ContentStage]) => number) =>
  Object.values(checks.stages).reduce((all, stage) => all + count(stage), 0);

function stateOf(checks: ContentChecksDto): { text: string; bar: ProgressState } {
  const { hold, settings, waiting, search } = checks;
  if (hold === "switched_off" || hold === "paused") return { text: holdText(hold, null), bar: "paused" };
  if (!waiting && search.finished) return { text: "Every file worth a look has been checked. New ones follow as they arrive", bar: "done" };
  if (hold) return { text: holdText(hold, settings.daily_bytes), bar: hold === "provider_errors" ? "stalled" : "waiting" };
  return { text: waiting ? "Looking into files" : "Looking for files worth a check", bar: "active" };
}

function Finds({ finds, onOpen }: { finds: readonly ContentFindDto[]; onOpen?: (id: DecimalId) => void }) {
  return <ul className="member-list content-finds" aria-label="Found last">{finds.map(({ file_id, content_type, name, posted_name }) => {
    const Icon = content_type === "nzb" ? NzbIcon : ArchiveIcon, shown = name ?? "NZB without a title";
    return <li key={file_id}><Icon size={16} /><div>
      {onOpen ? <button type="button" className="link-button" onClick={() => onOpen(file_id)}>{shown}</button> : <span>{shown}</span>}
      <small className="muted" title={posted_name ?? undefined}>{!posted_name ? "Posted without a name" : posted_name === name ? "The posted name is all there is" : `Posted as ${posted_name}`}</small></div></li>;
  })}</ul>;
}

/** What the checks of scrambled files are doing, and what they found. */
export function ContentChecksPanel({ client, onSettings, onOpenFile }: { client: ApiClient; onSettings?: () => void; onOpenFile?: (id: DecimalId) => void }) {
  const checks = useResource(() => client.getContentChecks());
  const { error, refresh } = checks, data = checks.data?.stages ? checks.data : null;
  useEffect(() => {
    const timer = window.setInterval(() => { if (!document.hidden) void refresh(); }, ASK_MS);
    return () => window.clearInterval(timer);
  }, [refresh]);
  return <section className="panel content-checks" aria-label="Scrambled files"><div className="panel-heading"><h2>Scrambled files</h2>
    {onSettings && <button type="button" onClick={onSettings}><SettingsIcon size={16} />Settings</button>}</div>
    <p className="panel-lead">Looks inside files with random names, and gives NZB files and archives their type and real name.</p>
    {error && <p role="alert">{error} <button type="button" onClick={() => void refresh()}>Retry</button></p>}
    {!data && !error && <Skeleton label="Loading…" />}
    {data && <Progress checks={data} />}
    {data && data.recent.length > 0 && <><h3>Found last</h3><Finds finds={data.recent} onOpen={onOpenFile} /></>}</section>;
}

function Progress({ checks }: { checks: ContentChecksDto }) {
  const { settings, search, waiting, waiting_bytes, today, total } = checks;
  const { text, bar } = stateOf(checks);
  const checked = sum(checks, stage => stage.checked), leftOut = sum(checks, stage => stage.left_out), groups = sum(checks, stage => stage.left_out_groups);
  const days = daysLeft(checks);
  const Icon = bar === "stalled" ? AlertIcon : bar === "done" ? CheckCircleIcon : bar === "paused" ? PauseIcon : null;
  const facts: [string, ReactNode][] = [
    ["Found", total.nzb || total.archives || total.named ? [plural(total.nzb, "NZB file"), plural(total.archives, "archive"), plural(total.named, "real name")].join(", ") : "Nothing yet"],
    ["Today", `${plural(today.checked, "file")} checked, ${formatBytes(today.bytes)}${settings.daily_bytes ? ` of ${formatBytes(settings.daily_bytes)}` : ""} downloaded`],
    ["Left", waiting ? `${plural(waiting, "file")}, about ${formatBytes(waiting_bytes)}${days === null ? "" : days ? `. About ${plural(days, "day")} at your daily limit` : ". Fits into today’s limit"}` : "Nothing"],
  ];
  return <><p className="content-state" data-state={bar} role="status">{Icon && <Icon size={16} />}{text}.</p>
    <div className="job-progress"><ProgressBar value={checked + waiting ? checked : search.finished ? 1 : undefined} max={checked + waiting || 1} state={bar} label="Checked files" />
      <span className="progress-line"><span>{checked.toLocaleString()} of {plural(checked + waiting, "file")} checked</span>
        {!search.finished && <span title="Files that are worth a check are still being looked for">{Math.floor(search.done * 100)}% of the catalog searched</span>}</span></div>
    <dl className="stat-grid">{facts.map(([name, value]) => <div className="stat-row" key={name}><dt>{name}</dt><dd>{value}</dd></div>)}</dl>
    {leftOut > 0 && <p className="muted">{plural(leftOut, "file")} in {plural(groups, "newsgroup")} {leftOut === 1 ? "is" : "are"} left out, because 1,000 checks there found nothing. You can still check a file from its menu.</p>}</>;
}

/** The switch, the daily limit and how far the checks go. */
export function ContentChecksSettings({ client, item, off, onSwitch, onJobs }: {
  client: ApiClient; item?: AutomationSwitchDto; off: boolean; onSwitch: (key: string, enabled: boolean) => void; onJobs?: () => void;
}) {
  const checks = useResource(() => client.getContentChecks());
  const op = useOperation();
  const settings = checks.data?.settings;
  const save = (change: Partial<ContentChecksDto["settings"]>) => void op.run(async () => {
    checks.setData(await client.saveContentCheckSettings({ ...settings!, ...change }));
  });
  const limits = settings?.daily_bytes && !DAILY_LIMITS.includes(settings.daily_bytes) ? [...DAILY_LIMITS, settings.daily_bytes].sort((a, b) => a - b) : DAILY_LIMITS;
  return <section className="panel" aria-label="Scrambled files"><h2>Scrambled files</h2>
    <p className="panel-lead">Finds NZB files and archives among files with random names. It reads the first post of each, waits while you download, and keeps connections free during a crawl.</p>
    {checks.error && <p role="alert">{checks.error} <button type="button" onClick={() => void checks.refresh()}>Retry</button></p>}
    <ul className="member-list">
      {item && <li className="setting"><input id="identify-switch" type="checkbox" checked={item.enabled} disabled={off} aria-describedby="identify-switch-help" onChange={e => onSwitch(item.switch_key, e.target.checked)} />
        <label htmlFor="identify-switch">Identify scrambled files in the background</label>
        <small id="identify-switch-help">Files that you already have on disk are read there, without a download.</small></li>}
      <li className="setting"><input id="identify-thorough" type="checkbox" aria-describedby="identify-thorough-help" disabled={!settings || op.busy} checked={settings?.thorough ?? false} onChange={e => save({ thorough: e.target.checked })} />
        <label htmlFor="identify-thorough">Also check larger files of an unknown type</label>
        <small id="identify-thorough-help">These come last. Most are pieces of larger uploads, so this finds little and downloads a lot.</small></li>
    </ul>
    <div className="setting-rows"><div className="setting-row"><div><label htmlFor="identify-limit">Download at most</label>
      <p id="identify-limit-help">Files that you check from their menu don’t wait for this limit.</p></div>
      <select id="identify-limit" aria-describedby="identify-limit-help" disabled={!settings || op.busy} value={settings ? String(settings.daily_bytes ?? "") : String(5 * GB)}
        onChange={e => save({ daily_bytes: e.target.value ? Number(e.target.value) : null })}>
        {limits.map(bytes => <option key={bytes} value={bytes}>{formatBytes(bytes)} a day</option>)}<option value="">No limit</option></select></div></div>
    {op.error && <p role="alert">{op.error}</p>}
    {onJobs && <p className="panel-footer muted">Progress and finds are under <button type="button" className="link-button" onClick={onJobs}>Jobs</button>.</p>}</section>;
}

/** What a check of chosen files has brought, in a sentence or two. */
export function checkResult(result: Partial<CheckResultDto>): string {
  const n = (key: keyof CheckResultDto) => Number(result[key]) || 0;
  const found = [n("nzb") && plural(n("nzb"), "NZB file"), n("archives") && plural(n("archives"), "archive"),
    n("photos") && plural(n("photos"), "photo"), n("videos") && plural(n("videos"), "video")].filter(Boolean);
  /** `alone` is said of the only file that was checked, `one` and `several` follow a number. */
  const say = (key: keyof CheckResultDto, alone: string, one: string, several: string) => {
    const count = n(key);
    return count > 0 && (n("checked") === 1 ? alone : `${count.toLocaleString()} ${count === 1 ? one : several}`);
  };
  return [
    found.length ? `Found ${found.join(", ")}${n("named") ? `, with ${plural(n("named"), "real name")}` : ". No new name was in there"}.`
      : `Checked ${plural(n("checked"), "file")} and found no NZB file or archive.`,
    say("pieces", "It is a piece of a larger upload, which only its NZB can put together.", "is a piece of a larger upload, which only its NZB can put together.",
      "are pieces of larger uploads, which only their NZB can put together."),
    say("missing", "The provider no longer has it.", "is no longer at the provider.", "are no longer at the provider."),
    say("unreadable", "Its post is damaged.", "is damaged.", "are damaged."),
    say("blocked", "It is blocked.", "is blocked.", "are blocked."),
    say("kept", "It keeps its type, because it is in a set that you made.", "keeps its type, because it is in a set that you made.",
      "keep their type, because they are in sets that you made."),
    say("failed", "The provider could not be reached. Try again later.", "could not be checked, because the provider could not be reached.",
      "could not be checked, because the provider could not be reached."),
  ].filter(Boolean).join(" ");
}

export const canIdentify = (client: ApiClient, file: Pick<FileRowDto, "content_type">) =>
  typeof client.identifyFiles === "function" && ["unidentified", "nzb", "archives"].includes(file.content_type);

const SOURCES: Record<string, string> = {
  repair: "The repair files of its post", post: "The post itself", contents: "The contents of the post", ending: "The posted name, with the right ending",
};
const LOOKED: Record<string, string> = {
  piece: "A piece of a larger upload", photo: "A photo", video: "A video", other: "Neither an NZB nor an archive", missing: "The provider no longer has it", unreadable: "Its post is damaged",
};

/** What a look into a file has brought, for its details. */
export function contentRows(facts: ContentFactsDto | null | undefined): [string, string][] {
  if (!facts) return [];
  const { found, renamed, posted_name, source, details } = facts;
  const rows: [string, string | false | null | undefined][] = [
    ["Posted as", renamed && (posted_name ?? "A post without a file name")],
    ["Name comes from", renamed && source && SOURCES[source]],
    ["Contents", found && LOOKED[found]],
    ["NZB category", details?.category],
    ["NZB lists", details?.files ? plural(details.files, "file") + (details.bytes ? `, ${formatBytes(details.bytes)}` : "") : null],
    ["Password", details?.has_password && "The NZB has one for its archive"],
  ];
  return rows.filter((row): row is [string, string] => !!row[1]);
}
