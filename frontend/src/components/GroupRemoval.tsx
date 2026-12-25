import { useEffect, useId, useState } from "react";
import { errorText, type ApiClient } from "../api";
import type { GroupRemovalPlanDto, NewsgroupDto } from "../contracts";
import { useOperation } from "./FileDetails";
import { formatBytes } from "./format";
import { Modal } from "./interaction";

export function GroupRemoval({ client, group, close, onRemoved }: { client: ApiClient; group: NewsgroupDto; close: () => void; onRemoved: (msg: string) => void }) {
  const [plan, setPlan] = useState<GroupRemovalPlanDto | null>(null);
  const [error, setError] = useState("");
  const [attempt, retry] = useState(0);
  const [local, setLocal] = useState(false);
  const [override, setOverride] = useState(false);
  const title = useId();
  const op = useOperation();
  useEffect(() => {
    let current = true;
    client.planGroupRemoval(group.group_id).then(result => { if (current) setPlan(result); })
      .catch(reason => { if (current) setError(errorText(reason, "Could not count what would be removed.")); });
    return () => { current = false; };
  }, [client, group.group_id, attempt]);
  return <Modal className="app-dialog" aria-labelledby={title} aria-busy={op.busy} onDismiss={() => { if (!op.busy) close(); }}>
    <h2 id={title}>Remove {group.group_name}?</h2>
    {!plan && !error && <p role="status">Counting what would be removed…</p>}
    {plan && <>
      <dl className="stat-grid">{[
        ["Files to remove from the catalog", plan.exclusive_files], ["Articles to remove", plan.exclusive_articles],
        ["Sets left empty", plan.emptied_sets], ["Files kept because other groups have them", plan.shared_files_preserved],
        ["Running jobs to cancel", plan.active_jobs], ["Protected files", plan.protected_files],
        ["Bookmarked files", plan.bookmarked_files], ["Downloaded files", plan.local_copies_count && `${plan.local_copies_count.toLocaleString()} (${formatBytes(plan.local_copies_bytes)})`],
      ].filter(([, count], i) => !i || count).map(([label, count]) => <div className="stat-row" key={label}><dt>{label}</dt><dd>{count.toLocaleString()}</dd></div>)}</dl>
      {plan.local_copies_count > 0 && <label className="check-row"><input type="checkbox" disabled={op.busy} checked={local} onChange={e => setLocal(e.target.checked)} /> Also delete the downloaded files from disk</label>}
      {(plan.protected_files > 0 || plan.bookmarked_files > 0) && <label className="check-row"><input type="checkbox" disabled={op.busy} checked={override}
        onChange={e => setOverride(e.target.checked)} /> Also remove protected and bookmarked files</label>}
    </>}
    {op.busy && <p role="status">Removing the group…</p>}
    {(error || op.error) && <p role="alert">{error || op.error} {error && <button onClick={() => { setError(""); retry(n => n + 1); }}>Retry</button>}</p>}
    <div className="dialog-actions"><button disabled={op.busy} onClick={close}>Cancel</button>
      <button className="danger-btn" disabled={!plan || op.busy} onClick={() => op.run(async () => {
        const outcome = await client.removeGroup(group.group_id, { confirmed: true, delete_local_copies: local, override_protections: override });
        const failed = outcome.failed_local_paths?.length;
        onRemoved(`Removed ${group.group_name}.` + (failed ? ` ${failed} downloaded files could not be deleted.` : ""));
      })}>Remove group</button></div>
  </Modal>;
}
