import { useEffect, useRef, useState } from "react";
import type { ConnectionReportDto } from "../contracts";
import { useOperation } from "./FileDetails";

/** One test at a time, which the user can stop. Leaving the page stops it too. */
export function useStoppableTest() {
  const active = useRef<AbortController | null>(null);
  const [running, setRunning] = useState(false);
  const op = useOperation();
  useEffect(() => () => active.current?.abort(), []);
  function start(test: (signal: AbortSignal) => Promise<void>) {
    return op.run(async () => {
      const controller = new AbortController();
      active.current = controller;
      setRunning(true);
      try { await test(controller.signal); }
      catch (err) { if (!controller.signal.aborted) throw err; }
      finally { active.current = null; setRunning(false); }
    });
  }
  return { start, stop: () => active.current?.abort(), running, busy: op.busy, error: op.error };
}

const STAGES: Record<string, string> = { local_limits: "Free connection", dns: "Find the server", connect: "Connect", tls: "Secure the connection", sign_in: "Sign in",
  group: "Open a group", overview: "Read a header listing", body: "Read an article" };
/** What to check in the form when a step fails. */
const HINTS: Record<string, string> = {
  dns: "Check the host name.",
  connect: "Check the host and port. A firewall can also block this port.",
  tls: "Check that the port matches the encryption. Port 563 normally uses TLS, and port 119 uses STARTTLS.",
  sign_in: "Check the user name and password. A provider can also refuse when all of the account's connections are in use.",
};

export function ConnectionReport({ report, name, summary, headline = "The connection works." }: {
  report: ConnectionReportDto; name: string; summary: string;
  /** Said when every step passed. */
  headline?: string;
}) {
  // A step that was never meant to run is not a result.
  const stages = report.stages.filter(s => s.status !== "skipped");
  const failed = stages.find(s => s.status === "failed");
  return <div className="connection-report" data-ok={report.ok}>
    <p role="status"><strong>{report.ok ? headline : "The connection test failed."}</strong> {summary}
      {failed && HINTS[failed.stage] && ` ${HINTS[failed.stage]}`}</p>
    <div className="table-scroll"><table className="data-table" aria-label={"Connection test for " + name}><thead><tr>
      {["Step", "Result", "Time", "Detail"].map(h => <th key={h} scope="col">{h}</th>)}</tr></thead>
      <tbody>{stages.map(s => <tr key={s.stage}><th scope="row">{STAGES[s.stage] ?? s.stage}</th>
        <td><span className={"badge tone-" + (s.status === "passed" ? "success" : "warning")}>{s.status === "passed" ? "Passed" : s.status === "failed" ? "Failed" : s.status}</span></td>
        <td className="numeric">{s.elapsed_ms.toLocaleString()} ms</td><td>{s.detail}</td></tr>)}</tbody></table></div>
    {report.capabilities.length > 0 && <details><summary>Server capabilities</summary><p>{report.capabilities.join(", ")}</p></details>}
  </div>;
}
