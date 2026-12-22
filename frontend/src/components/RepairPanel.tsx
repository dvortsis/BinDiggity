import { useState } from "react";
import type { ApiClient } from "../api";
import type { DecimalId, DurableJobDto, RepairPlanDto } from "../contracts";
import { useOperation } from "./FileDetails";
import { formatBytes } from "./StorageBackupPanel";

const VERDICTS: Record<RepairPlanDto["verdict"], string> = {
  nothing_missing: "Every block appears to be there. A repair would check the data.",
  possible: "There appear to be enough recovery blocks.",
  needs_downloads: "Download the other files of this set first. There are not enough recovery blocks to replace them too.",
  not_enough_recovery_blocks: "There are not enough recovery blocks to repair this.",
  unknown: "The recovery files do not say how many blocks they hold. A repair may work.",
  no_recovery_files: "No PAR2 recovery files for this file are in the catalog.",
};
const STATES = {
  downloaded: "Downloaded", partly_downloaded: "Partly downloaded", not_downloaded: "Not downloaded", not_in_catalog: "Not in catalog",
} as const;

/** Estimates a PAR2 repair and queues it. Nothing is fetched beyond the smallest recovery file until then. */
export function RepairPanel({ client, fileId, onQueued }: {
  client: ApiClient; fileId: DecimalId; onQueued: (jobs: DurableJobDto[]) => void;
}) {
  const op = useOperation();
  const [plan, setPlan] = useState<RepairPlanDto | null>(null);
  const repairable = plan && (plan.verdict === "possible" || plan.verdict === "unknown" || plan.verdict === "nothing_missing");
  return <div className="repair-panel">
    <button type="button" disabled={op.busy} onClick={() => op.run(async () => setPlan(await client.getRepairPlan(fileId)))}>Check PAR2 Repair</button>
    {plan && <div role="status"><p>{VERDICTS[plan.verdict]}</p>
      {plan.total_blocks > 0 && <dl className="stat-grid">
        <dt>Missing blocks</dt><dd>{plan.missing_blocks.toLocaleString()} of {plan.total_blocks.toLocaleString()} (estimate)</dd>
        <dt>Recovery blocks</dt><dd>{plan.recovery_blocks.toLocaleString()} in {plan.recovery_files.toLocaleString()} files</dd>
        <dt>Block size</dt><dd>{formatBytes(plan.block_size)}</dd>
        <dt>Still to fetch</dt><dd>{formatBytes(plan.fetch_bytes)}</dd></dl>}
      {plan.files.length > 0 && <details><summary>Files in the recovery set ({plan.files.length})</summary>
        <table className="data-table"><thead><tr><th scope="col">File</th><th scope="col">Size</th><th scope="col">Missing blocks</th><th scope="col">State</th></tr></thead>
          <tbody>{plan.files.map((file, i) => <tr key={i}><td>{file.filename}</td><td>{formatBytes(file.byte_size)}</td>
            <td>{file.missing_blocks} of {file.blocks}</td><td>{STATES[file.state]}</td></tr>)}</tbody></table></details>}
    </div>}
    {repairable && <button type="button" className="primary-btn" disabled={op.busy} onClick={() => op.run(async () => {
      const receipt = await client.enqueueRepair(fileId);
      setPlan(null);
      onQueued(receipt.jobs);
    })}>Start Repair</button>}
    {op.error && <p role="alert">{op.error}</p>}
  </div>;
}
