import { useEffect, useId, useRef, useState } from "react";
import type { ApiClient } from "../api";
import type { AllowancePayload, BandwidthPolicyDto, ConnectionReportDto, ProviderUsageDto, ThroughputReportDto } from "../contracts";
import { ConfirmButton } from "./ConfirmButton";
import { useOperation } from "./FileDetails";
import { formatBytes, formatUtc } from "./StorageBackupPanel";
import { ReadStatus, useResource } from "./WorkspacePanels";

const GB = 1e9;
const MB = 1e6;
const optionalNumber = (text: string, unit: number) => text.trim() === "" ? null : Math.round(Number(text) * unit);

/** A local date and time for `datetime-local`, without seconds. */
function localInput(seconds: number | null): string {
  if (seconds === null) return "";
  const date = new Date(seconds * 1000);
  return new Date(date.getTime() - date.getTimezoneOffset() * 60000).toISOString().slice(0, 16);
}
const fromLocalInput = (text: string) => text ? Math.floor(new Date(text).getTime() / 1000) : null;
const localZone = () => Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";

function formatInZone(seconds: number, zone: string | null): string {
  try {
    return new Date(seconds * 1000).toLocaleString(undefined, { timeZone: zone ?? undefined, dateStyle: "medium", timeStyle: "short" }) +
      (zone ? ` (${zone})` : "");
  } catch { return formatUtc(seconds); }
}

function AllowanceForm({ usage, save }: { usage: ProviderUsageDto; save: (allowance: AllowancePayload) => Promise<void> }) {
  const [allowance, setAllowance] = useState(usage.allowance_bytes === null ? "" : String(usage.allowance_bytes / GB));
  const [remaining, setRemaining] = useState(usage.reported_remaining_bytes === null ? "" : String(usage.reported_remaining_bytes / GB));
  const [resetAt, setResetAt] = useState(localInput(usage.reset_at_utc));
  const [optional, setOptional] = useState(usage.allow_optional);
  const op = useOperation();
  const zone = localZone();
  return <form className="provider-fields" onSubmit={e => {
    e.preventDefault();
    void op.run(() => {
      const at = fromLocalInput(resetAt);
      return save({ allowance_bytes: optionalNumber(allowance, GB), reported_remaining_bytes: optionalNumber(remaining, GB),
        reset_at_utc: at, reset_timezone: at === null ? null : zone, allow_optional: optional });
    });
  }}><fieldset className="provider-fields" disabled={op.busy}>
    <label>Data allowance (GB)<input type="number" min="0.001" step="any" value={allowance} placeholder="No limit" onChange={e => setAllowance(e.target.value)} /></label>
    <label>Resets on ({zone})<input type="datetime-local" value={resetAt} onChange={e => setResetAt(e.target.value)} /></label>
    <small className="muted">Usage restarts at zero once, on this date. Enter the next date yourself afterwards. Billing periods are never guessed.</small>
    <label>Remaining according to the provider (GB)<input type="number" min="0" step="any" value={remaining} placeholder="Not entered" onChange={e => setRemaining(e.target.value)} /></label>
    <small className="muted">For your reference. It is shown next to the measured usage and never replaces it.</small>
    <label className="check-row"><input type="checkbox" checked={optional} onChange={e => setOptional(e.target.checked)} />
      Allow previews and prefetch on this account</label>
    <button type="submit">Save Allowance</button>
  </fieldset>{op.error && <p role="alert">{op.error}</p>}</form>;
}

const STAGES: Record<string, string> = { local_limits: "Free connection", dns: "Find the server", connect: "Connect", tls: "Secure the connection", sign_in: "Sign in",
  group: "Open a group", overview: "Read a header listing", body: "Read an article" };
const ENDED: Record<string, string> = { bytes: "the data limit", seconds: "the time limit", files: "the end of the known articles", error: "an error" };

function ProviderTests({ client, usage }: { client: ApiClient; usage: ProviderUsageDto }) {
  const [connection, setConnection] = useState<{ report: ConnectionReportDto; group_name: string | null } | null>(null);
  const [speed, setSpeed] = useState<ThroughputReportDto | null>(null);
  const [megabytes, setMegabytes] = useState("50");
  const [seconds, setSeconds] = useState("15");
  const [connections, setConnections] = useState("2");
  const [running, setRunning] = useState<AbortController | null>(null);
  const active = useRef<AbortController | null>(null);
  const op = useOperation();
  // Leaving the page stops a running test.
  useEffect(() => () => active.current?.abort(), []);
  const id = usage.endpoint_id;
  function start(test: (signal: AbortSignal) => Promise<void>) {
    return op.run(async () => {
      const controller = new AbortController();
      active.current = controller;
      setRunning(controller);
      try { await test(controller.signal); }
      catch (err) { if (!controller.signal.aborted) throw err; }
      finally { active.current = null; setRunning(null); }
    });
  }
  const limits = { max_bytes: Math.round(Number(megabytes) * MB), max_seconds: Number(seconds), connections: Number(connections) };
  const valid = limits.max_bytes >= MB && limits.max_seconds >= 1 && Number.isInteger(limits.max_seconds) &&
    limits.connections >= 1 && Number.isInteger(limits.connections);
  const fill = usage.role === "fill";
  return <div className="provider-fields">
    <div className="row-inline"><button type="button" disabled={op.busy} onClick={() => start(async signal => {
      setConnection(null); setConnection(await client.testProvider(id, signal));
    })}>Test Connection</button>
      {running && <><span role="status">Testing {usage.name}.</span><button type="button" onClick={() => running.abort()}>Stop Test</button></>}</div>
    {connection && <div><p role="status">{connection.report.ok ? "The connection works." : "The connection test failed."}
      {connection.group_name && ` Group used: ${connection.group_name}.`}</p>
      <div className="table-scroll"><table className="data-table" aria-label={"Connection test for " + usage.name}><thead><tr>
        {["Stage", "Result", "Time", "Detail"].map(h => <th key={h} scope="col">{h}</th>)}</tr></thead>
        <tbody>{connection.report.stages.map(s => <tr key={s.stage}><th scope="row">{STAGES[s.stage] ?? s.stage}</th>
          <td><span className={"badge tone-" + ({ passed: "success", failed: "warning", skipped: "neutral" }[s.status])}>{s.status}</span></td>
          <td>{s.status === "skipped" ? "-" : s.elapsed_ms.toLocaleString() + " ms"}</td><td>{s.detail}</td></tr>)}</tbody></table></div>
      {connection.report.capabilities.length > 0 && <details><summary>Server capabilities</summary><p>{connection.report.capabilities.join(", ")}</p></details>}</div>}
    <details><summary>Speed test</summary><div className="provider-fields">
      <p>Downloads known articles from {usage.name} and discards them. It uses up to the amount below of your account data. It never runs by itself.</p>
      <label>Data limit (MB)<input type="number" min="1" step="1" value={megabytes} onChange={e => setMegabytes(e.target.value)} /></label>
      <label>Time limit (seconds)<input type="number" min="1" step="1" value={seconds} onChange={e => setSeconds(e.target.value)} /></label>
      <label>Connections<input type="number" min="1" step="1" value={connections} onChange={e => setConnections(e.target.value)} /></label>
      <ConfirmButton label="Test Speed" confirmLabel="Start Speed Test" variant="default" disabled={op.busy || !valid} target={JSON.stringify([id, limits])}
        description={`Download up to ${formatBytes(limits.max_bytes)} from ${usage.name}?` +
          (fill ? " This is a fill account, which often has a paid allowance." : "")}
        onConfirm={() => start(async signal => {
          setSpeed(null);
          setSpeed((await client.testProviderThroughput(id, { ...limits, confirmed: true, allow_fill: fill }, signal)).report);
        })} />
      {speed && <div role="status"><strong>{formatBytes(speed.bytes_per_second)}/s</strong>
        <p>{formatBytes(speed.received_bytes)} in {(speed.elapsed_ms / 1000).toFixed(1)} s, stopped by {ENDED[speed.ended_by] ?? speed.ended_by}.
          {" "}{speed.articles_read.toLocaleString()} articles read, {speed.articles_missing.toLocaleString()} missing.
          {speed.bandwidth_cap !== null && ` Your bandwidth cap of ${formatBytes(speed.bandwidth_cap)}/s applied.`}</p>
        {speed.error && <p>{speed.error}</p>}</div>}
    </div></details>
    {op.error && <p role="alert">{op.error}</p>}
  </div>;
}

function UsageCard({ client, usage, limit, apply }: {
  client: ApiClient; usage: ProviderUsageDto; limit?: { connection_limit: number; connection_cap: number };
  apply: (request: Promise<unknown>) => Promise<void>;
}) {
  const { allowance_bytes: allowance, observed_bytes: used, reserved_bytes: reserved } = usage;
  const state = usage.role === "disabled" ? ["Disabled", "neutral"] : usage.exhausted ? ["Allowance used up", "warning"] :
    usage.optional_work_allowed ? ["In use", "success"] : ["Required work only", "neutral"];
  return <li className="usage-card"><div className="row-inline"><h3 className="grow">{usage.name}</h3>
    <span className={"badge status-badge tone-" + state[1]}>{state[0]}</span></div>
    {allowance !== null && <progress max={allowance} value={Math.min(used, allowance)} aria-label={"Allowance used on " + usage.name} />}
    <dl className="stat-grid">
      <div className="stat-row"><dt>Measured here</dt><dd>{formatBytes(used)}{allowance !== null && ` of ${formatBytes(allowance)}`}</dd></div>
      {reserved > 0 && <div className="stat-row"><dt>Reserved for running work</dt><dd>{formatBytes(reserved)}</dd></div>}
      <div className="stat-row"><dt>Counting since</dt><dd>{usage.period_started_at_utc === null ? "First use" : formatUtc(usage.period_started_at_utc)}</dd></div>
      <div className="stat-row"><dt>Next reset</dt><dd>{usage.reset_at_utc === null ? "Not set" : formatInZone(usage.reset_at_utc, usage.reset_timezone)}</dd></div>
      {usage.reported_remaining_bytes !== null && <div className="stat-row"><dt>Provider says remaining</dt>
        <dd>{formatBytes(usage.reported_remaining_bytes)}{usage.reported_at_utc !== null && `, entered ${formatUtc(usage.reported_at_utc)}`}</dd></div>}
      {limit && <div className="stat-row"><dt>Connections in use</dt><dd>Up to {limit.connection_limit} of {limit.connection_cap}</dd></div>}
    </dl>
    {usage.exhausted && <p role="note">No more data is requested from this account until you raise the allowance or its reset date passes.</p>}
    <details><summary>Allowance</summary>
      <AllowanceForm key={JSON.stringify([allowance, usage.reset_at_utc, usage.reported_remaining_bytes, usage.allow_optional])} usage={usage}
        save={allowance => apply(client.setProviderAllowance(usage.endpoint_id, allowance))} />
      <ConfirmButton label="Reset Measured Usage" target={usage.endpoint_id} description={`Set the measured usage of ${usage.name} to zero? This does not change what your provider counts.`}
        onConfirm={() => apply(client.resetProviderUsage(usage.endpoint_id))} /></details>
    {usage.role !== "disabled" && <details><summary>Tests</summary><ProviderTests client={client} usage={usage} /></details>}
  </li>;
}

function BandwidthForm({ policy, save }: { policy: BandwidthPolicyDto; save: (policy: BandwidthPolicyDto) => Promise<void> }) {
  const text = (n: number | null) => n === null ? "" : String(n / MB);
  const [cap, setCap] = useState(text(policy.bytes_per_sec));
  const [until, setUntil] = useState(localInput(policy.until_utc));
  const [then, setThen] = useState(text(policy.then_bytes_per_sec));
  const op = useOperation();
  const noteId = useId();
  return <form className="provider-fields" onSubmit={e => {
    e.preventDefault();
    void op.run(() => save({ bytes_per_sec: optionalNumber(cap, MB), until_utc: fromLocalInput(until),
      then_bytes_per_sec: until ? optionalNumber(then, MB) : null }));
  }}><fieldset className="provider-fields" disabled={op.busy}>
    <label>Bandwidth cap (MB per second)<input type="number" min="0.001" step="any" placeholder="No cap" value={cap} aria-describedby={noteId}
      onChange={e => setCap(e.target.value)} /></label>
    <small id={noteId} className="muted">Shared by every account and all work. Changes apply at once.</small>
    <label>Until (optional)<input type="datetime-local" value={until} onChange={e => setUntil(e.target.value)} /></label>
    {until && <label>Then (MB per second)<input type="number" min="0.001" step="any" placeholder="No cap" value={then} onChange={e => setThen(e.target.value)} /></label>}
    <button type="submit">Apply Bandwidth Cap</button></fieldset>
    {op.error && <p role="alert">{op.error}</p>}</form>;
}

/** Measured usage, allowances, the bandwidth cap and explicit provider tests. */
export function AccountsPanel({ client, revision }: { client: ApiClient; revision: string }) {
  const supported = typeof client.getProviderUsage === "function";
  const usage = useResource(() => client.getProviderUsage(), supported);
  const bandwidth = useResource(() => client.getBandwidth(), supported);
  const { refresh } = usage;
  const first = useRef(true);
  useEffect(() => {
    if (first.current) { first.current = false; return; }
    if (supported) void refresh();
  }, [revision, refresh, supported]);
  if (!supported) return null;
  return <><section className="panel"><div className="panel-heading"><h2>Data Usage</h2>
    <button type="button" disabled={usage.pending} onClick={usage.refresh}>Refresh Usage</button></div>
    <p className="muted">Counts the bytes this app received, including retries. Use by other apps, and how your provider bills, can differ.</p>
    <ReadStatus {...usage} loading={!usage.data && !usage.error} retry={usage.refresh} />
    {usage.data?.providers?.length === 0 && <p>Add a provider to measure its usage.</p>}
    <ul className="usage-list">{usage.data?.providers?.map(row => <UsageCard key={row.endpoint_id} client={client} usage={row}
      limit={usage.data?.connections?.[row.endpoint_id]} apply={async request => { await request; await usage.refresh(); }} />)}</ul></section>
    <section className="panel"><h2>Bandwidth</h2>
      <ReadStatus {...bandwidth} loading={!bandwidth.data && !bandwidth.error} retry={bandwidth.refresh} />
      {bandwidth.data?.policy && <><p>Current cap · <strong>{bandwidth.data.effective_bytes_per_sec === null ? "None" :
        formatBytes(bandwidth.data.effective_bytes_per_sec) + "/s"}</strong></p>
        <BandwidthForm key={JSON.stringify(bandwidth.data.policy)} policy={bandwidth.data.policy}
          save={async policy => bandwidth.setData(await client.setBandwidth(policy))} /></>}</section></>;
}
