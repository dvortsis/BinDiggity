import { useEffect, useId, useState } from "react";
import { errorText, type ApiClient } from "../api";
import type { GroupRemovalPlanDto, NewsgroupDto } from "../contracts";
import { formatBytes } from "./format";
import { Modal } from "./interaction";
import { GroupName } from "./GroupName";

export interface RemovalChoice { delete_local_copies: boolean; override_protections: boolean }

/** Up to this many files the exact numbers take a moment. In a huge newsgroup they can take minutes, so there they are counted only on request. */
const COUNTED_AT_ONCE = 20_000;

/** Asks before a newsgroup is removed. Nothing here has to be counted first. */
export function GroupRemoval({ client, group, close, onRemove }: { client: ApiClient; group: NewsgroupDto; close: () => void; onRemove: (choice: RemovalChoice) => void }) {
  const files = group.catalog_stats?.total_files ?? 0;
  const [counting, setCounting] = useState(files <= COUNTED_AT_ONCE);
  const [plan, setPlan] = useState<GroupRemovalPlanDto | null>(null);
  const [error, setError] = useState("");
  const [local, setLocal] = useState(false);
  const [override, setOverride] = useState(false);
  const title = useId();
  useEffect(() => {
    if (!counting) return;
    const stop = new AbortController();
    client.planGroupRemoval(group.group_id, stop.signal).then(result => { if (!stop.signal.aborted) setPlan(result); })
      .catch(reason => { if (!stop.signal.aborted) { setError(errorText(reason, "Could not count what would be removed.")); setCounting(false); } });
    return () => stop.abort();
  }, [client, group.group_id, counting]);
  return <Modal className="app-dialog" aria-labelledby={title} onDismiss={close}>
    <h2 id={title}>Remove <GroupName name={group.group_name} />?</h2>
    <p>{files > 0 && `It lists ${files.toLocaleString()} ${files === 1 ? "file" : "files"}. `}Files that other groups have too stay in the catalog. Removing goes on in the background, and in a large newsgroup it takes a while.</p>
    {plan && <dl className="stat-grid">{[
      ["Files to remove from the catalog", plan.exclusive_files], ["Articles to remove", plan.exclusive_articles],
      ["Sets left empty", plan.emptied_sets], ["Files kept because other groups have them", plan.shared_files_preserved],
      ["Running jobs to cancel", plan.active_jobs], ["Protected files", plan.protected_files],
      ["Bookmarked files", plan.bookmarked_files], ["Downloaded files", plan.local_copies_count && `${plan.local_copies_count.toLocaleString()} (${formatBytes(plan.local_copies_bytes)})`],
    ].filter(([, count], i) => !i || count).map(([label, count]) => <div className="stat-row" key={label}><dt>{label}</dt><dd>{count.toLocaleString()}</dd></div>)}</dl>}
    {(!plan || plan.local_copies_count > 0) && <label className="check-row"><input type="checkbox" checked={local} onChange={e => setLocal(e.target.checked)} /> Also delete the downloaded files from disk</label>}
    {(!plan || plan.protected_files > 0 || plan.bookmarked_files > 0) && <label className="check-row"><input type="checkbox" checked={override}
      onChange={e => setOverride(e.target.checked)} /> Also remove protected and bookmarked files</label>}
    {!plan && (counting ? <p role="status" className="muted">Counting what would be removed… You don't have to wait for it.</p>
      : <div><button type="button" onClick={() => { setError(""); setCounting(true); }}>Count what would be removed</button></div>)}
    {error && <p role="alert">{error}</p>}
    <div className="dialog-actions"><button onClick={close}>Cancel</button>
      <button className="danger-btn" onClick={() => onRemove({ delete_local_copies: local, override_protections: override })}>Remove group</button></div>
  </Modal>;
}
