import { useEffect, useRef, useState } from "react";
import { type ApiClient, errorText } from "../api";
import type { CompactEndedDto, CompactPlanDto, CompactProgressDto } from "../contracts";
import { ConfirmButton } from "./ConfirmButton";
import { formatBytes } from "./format";
import { useResource } from "./WorkspacePanels";
import { Skeleton } from "./Skeleton";
import { ProgressBar } from "./ProgressBar";
import { off } from "./tip";

const POLL_MS = 1500;
const PHASES: Record<CompactProgressDto["phase"], string> = {
  copying: "Copying the catalog",
  checking: "Checking the copy",
  switching: "Finishing",
};

export function compactResult(ended: CompactEndedDto): string {
  if (ended.result === "done") return `Gave ${formatBytes(Math.max(0, ended.before_bytes - ended.after_bytes))} back to the disk.`;
  return ended.result === "cancelled" ? "Compacting was cancelled. The catalog is as it was."
    : `The catalog could not be compacted, and is as it was. ${ended.message}`;
}

function minutes(seconds: number): string {
  const n = Math.max(1, Math.round(seconds / 60));
  return n === 1 ? "about a minute" : `about ${n.toLocaleString()} minutes`;
}

function refusal(plan: CompactPlanDto): string | null {
  switch (plan.refusal) {
    case "little_to_gain":
      return "Not worth it yet. There should be at least 1 GB to give back, and a tenth of the catalog.";
    case "low_space":
      return `Compacting needs ${formatBytes(plan.needed_bytes)} free for a while, and only ${formatBytes(plan.free_bytes)} is free.`;
    case "unfinished":
      return "Restart BinDiggity to finish the last compaction first.";
    case null:
      return null;
  }
}

/** Gives the free space inside the catalog file back to the disk (SRL-006, SRL-026). */
export function CompactPanel({ client, freeSpace, onFinished }: {
  client: ApiClient; /** Changes when old posts were removed. */ freeSpace: number | null; onFinished: () => void;
}) {
  const compact = useResource(() => client.getCompact());
  const { data, refresh, setData } = compact;
  const [error, setError] = useState("");
  const [cancelling, setCancelling] = useState(false);
  const running = data?.running ?? null;
  const wasRunning = useRef(false);
  const heading = useRef<HTMLHeadingElement>(null);
  const hadFocus = useRef(false);
  const finished = useRef(onFinished);
  finished.current = onFinished;

  // Starting and ending a run replaces the button that had the focus.
  useEffect(() => { if (hadFocus.current && document.activeElement === document.body) heading.current?.focus(); }, [!running]);
  useEffect(() => { if (freeSpace !== null) void refresh(); }, [freeSpace, refresh]);
  useEffect(() => {
    if (!running) {
      if (wasRunning.current) { setCancelling(false); finished.current(); }
      wasRunning.current = false;
      return;
    }
    wasRunning.current = true;
    const timer = setTimeout(() => void refresh(), POLL_MS);
    return () => clearTimeout(timer);
  }, [running, refresh, compact.error]);

  async function cancel() {
    setCancelling(true);
    setError("");
    try {
      setData(await client.cancelCompact());
    } catch (err) {
      setCancelling(false);
      setError(errorText(err, "Compacting could not be cancelled."));
    }
  }

  const reason = data && refusal(data.plan);
  const label = running && `${running.cancelling || cancelling ? "Cancelling" : PHASES[running.phase]}, ${running.percent}%`;
  return <section className="panel" aria-labelledby="compact-heading"
    onFocus={() => { hadFocus.current = true; }} onBlur={(e) => { if (e.relatedTarget) hadFocus.current = e.currentTarget.contains(e.relatedTarget); }}>
    <h2 id="compact-heading" ref={heading} tabIndex={-1}>Give space back to the disk</h2>
    <p className="panel-lead">Compacting frees the space that removed posts left inside the catalog.</p>
    {data && !running && <dl className="stat-grid compact-stats" aria-label="Compacting the catalog">
      <dt>Catalog now</dt><dd>{formatBytes(data.plan.catalog_bytes)}</dd>
      <dt>Given back</dt><dd>{formatBytes(data.plan.reclaimable_bytes)}</dd>
      <dt>Free space it needs</dt><dd>{formatBytes(data.plan.needed_bytes)}</dd>
      <dt>Takes</dt><dd>{minutes(data.plan.estimated_seconds)}</dd>
    </dl>}
    {running && <div className="compact-progress">
      <div><span>{label}</span></div>
      <ProgressBar value={running.percent} label="Compacting the catalog" />
      <small>Crawls, downloads and changes wait. Browsing keeps working.</small>
      <div className="form-actions">
        <button type="button" disabled={running.cancelling || cancelling || running.phase === "switching"}
          {...off(running.cancelling || cancelling ? "It is being cancelled" : running.phase === "switching" && "The last step cannot be interrupted")} onClick={() => void cancel()}>Cancel</button>
      </div>
    </div>}
    {data && !running && <div className="form-actions compact-actions">
      <ConfirmButton label="Compact catalog" confirmLabel="Compact" variant="default" target="compact" disabled={!!reason} why={reason}
        description={`Compact the catalog? Crawls, downloads and changes pause for ${minutes(data.plan.estimated_seconds)}. Browsing keeps working.`}
        onConfirm={async () => { setError(""); setData(await client.startCompact()); }} />
      {reason && <span className="muted">{reason}</span>}
    </div>}
    <p className="compact-result" role="status">{data?.last && !running ? compactResult(data.last) : ""}</p>
    {error && <p role="alert">{error}</p>}
    {compact.error && !running && <p role="alert">{compact.error}</p>}
    {!data && !compact.error && <Skeleton label="Loading…" rows={2} />}
  </section>;
}
