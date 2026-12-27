import { useEffect, useId, useState } from "react";
import type { ApiClient } from "../api";
import type { DecimalId, NewsgroupDto, ProviderCoverageDto, ProviderDto } from "../contracts";
import { recrawlText } from "./crawlProgress";
import { useCrawlQueue, type CrawlOptions } from "./crawlQueue";
import { relativeAge, useOperation } from "./FileDetails";
import { formatUtc } from "./format";
import { CrawlSize, dayStart, wholeNumber } from "./GroupCrawl";
import { RefreshIcon } from "./Icons";
import { inventoryResponse, ReadStatus, useResource } from "./WorkspacePanels";
import { ProgressBar } from "./ProgressBar";
import { off } from "./tip";

interface Props {
  client: ApiClient;
  group: NewsgroupDto;
  /** The providers that are switched on. */
  providers: ProviderDto[];
  /** Those that are left out until they are chosen here. */
  unused: DecimalId[];
  onJobChanged: () => void;
}
type Scope = "all" | "newest" | "dates";

const REST = [["unread", "not read yet"], ["unanswered", "in parts with gaps, to be read again"],
  ["unreadable", "with an unreadable answer"], ["removed", "removed from the catalog"]] as const;

const ACTIVE = new Set(["queued", "running", "paused"]);

/** Rounded down, so that it says 100% only when everything was read. */
const share = (part: number, whole: number) => Math.floor(part / whole * 1000) / 10;

/** How completely a group was read from each provider, and a recrawl that looks for what is missing. */
export function RecrawlPanel({ client, group, providers, unused, onJobChanged }: Props) {
  const [open, setOpen] = useState(false);
  const [skipped, setSkipped] = useState<ReadonlySet<DecimalId>>(new Set(unused));
  const [scope, setScope] = useState<Scope>("all");
  const [newest, setNewest] = useState("1000000");
  const [from, setFrom] = useState("");
  const [to, setTo] = useState("");
  const [queued, setQueued] = useState<DecimalId[]>([]);
  const id = useId();
  const op = useOperation();
  const crawl = useCrawlQueue(client);
  const coverage = useResource(() => inventoryResponse(client.groupCoverage(group.group_id), "providers"));
  const { refresh } = coverage;
  useEffect(() => {
    const timer = window.setInterval(() => { if (!document.hidden) void refresh(); }, 5000);
    return () => window.clearInterval(timer);
  }, [refresh]);
  const chosen = providers.filter(p => !skipped.has(p.endpoint_id));
  const last = (id: DecimalId) => coverage.data?.providers.find(c => c.endpoint_id === id)?.last_recrawl;
  // The list says how a queued recrawl stands once it knows about it.
  const unlisted = queued.filter(id => !providers.some(p => last(p.endpoint_id)?.job_id === id));
  const allBusy = unlisted.length > 0 || chosen.length > 0 && chosen.every(p => ACTIVE.has(last(p.endpoint_id)?.state ?? ""));

  function change(update: () => void) {
    update();
    setQueued([]);
    crawl.dismiss();
  }

  function check(): CrawlOptions | string {
    if (!chosen.length) return "Choose a provider.";
    if (scope === "newest") {
      const count = wholeNumber(newest);
      return count ? { recrawl: true, initial_window: count } : "Enter how many headers to read again.";
    }
    if (scope === "dates") {
      const since = dayStart(from), until = to ? dayStart(to, 1) : null;
      if (since === null) return "Choose the first day.";
      if (until !== null && until <= since) return "The last day must not be before the first.";
      return { recrawl: true, since_utc: since, ...(until === null ? {} : { until_utc: until }) };
    }
    return { recrawl: true };
  }
  const options = check();
  const problem = typeof options === "string" ? options : "";

  function start() {
    if (typeof options === "string") return;
    void op.run(async () => {
      const follows = [];
      for (const provider of chosen) {
        follows.push(await client.createGroup({ endpoint_id: provider.endpoint_id, group_name: group.group_name, followed: group.followed }));
      }
      setQueued([]);
      await crawl.queueAll(follows, options, job => { setQueued(ids => [...ids, job.job_id]); onJobChanged(); });
      void refresh();
    });
  }

  return <section className="recrawl" aria-labelledby={id}>
    <h3 id={id}>Find missing files</h3>
    <p className="muted">A recrawl reads the headers again. It adds posts that are missing and leaves everything else as it is.</p>
    <ReadStatus error={coverage.error} retry={refresh} loading={!coverage.data} />
    <ul className="member-list">{providers.map(p => <li key={p.endpoint_id}>
      {open && providers.length > 1 ? <label className="check-row"><input type="checkbox" checked={!skipped.has(p.endpoint_id)} disabled={op.busy}
        onChange={e => change(() => {
          const next = new Set(skipped);
          if (e.target.checked) next.delete(p.endpoint_id); else next.add(p.endpoint_id);
          setSkipped(next);
        })} />{p.name}</label> : <strong>{p.name}</strong>}
      {coverage.data && <Coverage name={p.name} part={coverage.data.providers.find(c => c.endpoint_id === p.endpoint_id)} />}
      {open && typeof options !== "string" && !skipped.has(p.endpoint_id) &&
        <CrawlSize client={client} groupName={group.group_name} provider={p.endpoint_id} follow={null} options={options} />}
    </li>)}</ul>
    {!open ? <div><button type="button" aria-label={"Recrawl " + group.group_name} onClick={() => setOpen(true)}><RefreshIcon size={16} />Recrawl…</button></div>
      : <div className="field-row">
        <label>What to read again <select autoFocus value={scope} disabled={op.busy} onChange={e => change(() => setScope(e.target.value as Scope))}>
          <option value="all">Everything</option><option value="newest">Newest headers</option><option value="dates">Dates</option></select></label>
        {scope === "newest" && <label>Headers from each provider <input type="number" min="1" step="1" value={newest} disabled={op.busy}
          aria-describedby={problem ? id + "-problem" : undefined} onChange={e => change(() => setNewest(e.target.value))} /></label>}
        {scope === "dates" && <>
          <label>First day <input type="date" value={from} max={to || undefined} disabled={op.busy}
            aria-describedby={problem ? id + "-problem" : undefined} onChange={e => change(() => setFrom(e.target.value))} /></label>
          <label>Last day (optional) <input type="date" value={to} min={from || undefined} disabled={op.busy}
            aria-describedby={problem ? id + "-problem" : undefined} onChange={e => change(() => setTo(e.target.value))} /></label>
        </>}
        <button type="button" className="primary-btn" aria-label={"Start recrawl of " + group.group_name} disabled={op.busy || !!problem || allBusy}
          {...off(problem, allBusy && "A recrawl from each chosen provider is waiting or running")}
          onClick={start}>Start recrawl</button>
        <button type="button" disabled={op.busy} onClick={() => change(() => setOpen(false))}>Close</button>
      </div>}
    {open && problem && <p className="muted" role="status" id={id + "-problem"}>{problem}</p>}
    {crawl.prompt}
    {unlisted.length > 0 && <p role="status">Queued.</p>}
    {op.error && <p role="alert">{op.error}</p>}
  </section>;
}

function Coverage({ name, part }: { name: string; part?: ProviderCoverageDto }) {
  if (!part) return <p className="muted">Not crawled yet</p>;
  const last = part.last_recrawl;
  const finds = last && recrawlText(last.outcome, !ACTIVE.has(last.state));
  const recrawl = !last ? "" : [last.state === "running" ? "Recrawling now" : last.state === "queued" ? "Recrawl queued" : last.state === "paused" ? "Recrawl paused"
    : `Last recrawl ${relativeAge(last.updated_at_utc)}${last.state === "succeeded" ? "" : `, ${last.state}`}`, finds].filter(Boolean).join(": ");
  return <>
    {part.listed > 0 ? <>
      <ProgressBar value={part.read + part.removed} max={part.listed} state="done" label={`Read from ${name}`} />
      <p><b>{share(part.read, part.listed)}%</b> read: {part.read.toLocaleString()} of {part.listed.toLocaleString()} headers</p>
      {REST.some(([key]) => part[key] > 0) &&
        <p className="muted">{REST.filter(([key]) => part[key] > 0).map(([key, text]) => `${part[key].toLocaleString()} ${text}`).join(", ")}</p>}
    </> : <p className="muted">Known after the next crawl</p>}
    {last && <p title={formatUtc(last.updated_at_utc)}>{recrawl}</p>}
  </>;
}
