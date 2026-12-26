import { useEffect, useRef, useState, type ReactNode } from "react";
import { errorText, type ApiClient, type CategoryDeleteRequest } from "../api";
import type { CategoryDeletePlanDto, CategoryPolicyPlanDto, DecimalId, MemberExpr } from "../contracts";
import { ConfirmButton } from "./ConfirmButton";
import { useOperation } from "./FileDetails";
import { formatBytes, plural, senderName } from "./format";
import { Modal } from "./interaction";
import type { UndoNotice } from "./UndoToast";

/** What a hide or block rule covers: predicates, or exactly these files where no predicate can name them. */
export type RuleTarget = { predicates: MemberExpr[] } | { files: () => Promise<DecimalId[]> };
export async function rulePayload(target: RuleTarget): Promise<{ predicates: MemberExpr[]; file_ids?: DecimalId[] }> {
  return "files" in target ? { predicates: [], file_ids: await target.files() } : { predicates: target.predicates };
}

/** Takes back the rules that one action made. */
export function undoRules(client: ApiClient, rule_ids: DecimalId[], message: string, onRefresh: () => void): UndoNotice {
  return { message, onUndo: async () => { try { await client.undoCategoryPolicy(rule_ids); } finally { onRefresh(); } } };
}

/** The frame that deleting and blocking a category share. */
function CategoryDialog({ verb, label, text, options, counts, action, disabled, onDismiss }: {
  verb: string; label: string; text: ReactNode; options: ReactNode; counts: ReactNode; action: ReactNode; disabled: boolean; onDismiss: () => void;
}) {
  return <Modal className="app-dialog" aria-label={verb + " category"} onDismiss={() => { if (!disabled) onDismiss(); }}>
    <h2>{verb} “{label}”</h2><p>{text}</p>
    <fieldset disabled={disabled}><legend className="visually-hidden">Options</legend>{options}</fieldset>
    {counts}
    <div className="dialog-actions"><button type="button" disabled={disabled} onClick={onDismiss}>Cancel</button>{action}</div>
  </Modal>;
}

/** Counts that the server makes for a dialog. The latest question wins. */
function usePlan<T>(key: string, read: () => Promise<T>, failed: string) {
  const [revision, setRevision] = useState(0);
  const [state, setState] = useState<{ key: string; plan?: T; error?: string }>();
  const latest = useRef(read);
  latest.current = read;
  useEffect(() => {
    let current = true;
    latest.current().then(plan => { if (current) setState({ key, plan }); })
      .catch(err => { if (current) setState({ key, error: errorText(err, failed) }); });
    return () => { current = false; };
  }, [key, revision, failed]);
  const { plan, error } = state?.key === key ? state : {};
  return { plan, error, retry: () => { setState(undefined); setRevision(n => n + 1); } };
}
function Counts({ rows, error, retry, waiting }: { rows?: [string, string | number][]; error?: string; retry: () => void; waiting: string }) {
  return rows ? <dl className="stat-grid">{rows.filter(([, value], i) => !i || value).map(([term, value]) =>
    <div className="stat-row" key={term}><dt>{term}</dt><dd>{value.toLocaleString()}</dd></div>)}</dl>
    : error ? <p role="alert">{error} <button type="button" onClick={retry}>Retry</button></p> : <p role="status">{waiting}</p>;
}
const copies = (count: number, bytes: number) => count && `${count.toLocaleString()} (${formatBytes(bytes)})`;

interface DialogProps {
  client: ApiClient; label: string;
  /** What the action leaves out of account. */
  note: string;
  /** How many files the list shows, for the time until they are counted. */
  shown?: number;
  onDismiss: () => void; onRefresh: () => void; onStatus?: (text: string) => void;
}

export function DeleteCategoryDialog({ client, label, target, senders = [], note, shown, onDismiss, onRefresh, onStatus }: DialogProps & {
  target: CategoryDeleteRequest;
  /** The senders whose files these are, when the category is named by its senders. */
  senders?: readonly string[];
}) {
  const [disk, setDisk] = useState(false);
  const [protectedFiles, setProtectedFiles] = useState(false);
  const [block, setBlock] = useState(false);
  const [executing, setExecuting] = useState(false);
  const request = { ...target, delete_local_copies: disk, include_protected: protectedFiles };
  const key = JSON.stringify(request);
  const { plan, error, retry } = usePlan<CategoryDeletePlanDto>(key, () => client.planCategoryDelete(request), "Could not plan deletion.");
  const kept = [!protectedFiles && "protected", !disk && "downloaded"].filter(Boolean).join(" or ");
  const who = senders.length === 1 ? senderName(senders[0]) : `these ${senders.length} senders`;
  return <CategoryDialog verb="Delete" label={label} disabled={executing} onDismiss={onDismiss}
    options={<>
      <label className="check-label"><input type="checkbox" checked={disk} onChange={e => setDisk(e.target.checked)} /> Also delete downloaded files on disk</label>
      <label className="check-label"><input type="checkbox" checked={protectedFiles} onChange={e => setProtectedFiles(e.target.checked)} /> Include protected files</label>
      {senders.length > 0 && <label className="check-label"><input type="checkbox" checked={block} onChange={e => setBlock(e.target.checked)} /> Block sender</label>}
      {block && <p className="muted">Everything from {who} leaves every list and cannot be downloaded, also files that arrive later. You can turn this off in Rules.</p>}
    </>}
    counts={<Counts error={error} retry={retry} waiting="Counting the files… You can delete them without waiting for this." rows={plan && [
      ["Files to delete", plan.eligible_files], ["Matching files", plan.matching_files === plan.eligible_files ? 0 : plan.matching_files],
      ["Protected files kept", plan.skipped_protected_files], ["Downloaded copies", copies(plan.local_copies_count, plan.local_copies_bytes)],
      ["Sets changed", plan.affected_sets], ["Articles no file uses any more", plan.orphan_articles]]} />}
    text={<>This removes the matching files from the catalog, also hidden ones.{note && " " + note}</>}
    action={<ConfirmButton label="Delete files" target={key} disabled={!!plan && !plan.eligible_files}
      description={plan ? `Delete ${plural(plan.eligible_files, "file")}?` : `Delete all matching files${shown ? `, about ${shown.toLocaleString()},` : ""} before they are counted?` +
        (kept && ` Files that are ${kept} are kept.`) + (disk ? " Downloaded copies are deleted from disk and cannot be brought back." : "")}
      onConfirm={async () => {
        setExecuting(true);
        try {
          const outcome = await client.executeCategoryDelete({ ...request, confirmed: true,
            ...(block && { block_predicates: senders.map((value): MemberExpr => ({ node: "leaf", value: { op: "eq", field: "sender", value } })) }) });
          const failures = outcome.failed_local_paths?.length;
          onStatus?.(`Deleted ${plural(outcome.deleted_files, "file")}${block ? ` and blocked ${who}` : ""}.` + (failures ? ` ${failures} local paths could not be deleted.` : ""));
          onDismiss(); onRefresh();
        } finally { setExecuting(false); }
      }} />} />;
}

export function BlockCategoryDialog({ client, label, target, note, shown, onDismiss, onRefresh, onUndoNotice }: DialogProps & {
  target: RuleTarget; onUndoNotice: (notice: UndoNotice) => void;
}) {
  const [chosen, setChosen] = useState<boolean>();
  const [automatic, setAutomatic] = useState(false);
  // The box begins as the setting for blocked files says. What it shows is what happens.
  useEffect(() => {
    let current = true;
    void client.listAutomationSwitches().then(({ switches }) => { if (current) setAutomatic(switches.some(s => s.switch_key === "auto_delete_on_block" && s.enabled)); }, () => {});
    return () => { current = false; };
  }, [client]);
  const disk = chosen ?? automatic;
  const { run, busy, error: failure } = useOperation();
  const lasting = "predicates" in target;
  // The files are listed once, for the counts and for the block itself.
  const listed = useRef<ReturnType<typeof rulePayload> | null>(null);
  const payload = () => (listed.current ??= rulePayload(target).catch(err => { listed.current = null; throw err; }));
  const { plan, error, retry } = usePlan<CategoryPolicyPlanDto>("block", async () => client.planCategoryPolicy({ action: "block", ...await payload() }), "Could not count the files.");
  async function block() {
    const outcome = await client.applyCategoryPolicy({ action: "block", ...await payload(), mode: "per_category", delete_local_copies: disk });
    const { deleted_copies: deleted = 0, kept_copies: kept = 0 } = outcome;
    onUndoNotice(undoRules(client, outcome.rule_ids, "Blocked " + label + (disk ? `. ${deleted ? `Deleted the downloads of ${plural(deleted, "file")}` : "Nothing was deleted from disk"}${kept ? `, and kept those of ${kept.toLocaleString()}` : ""}` : ""), onRefresh));
    onDismiss(); onRefresh();
  }
  return <CategoryDialog verb="Block" label={label} disabled={busy} onDismiss={onDismiss}
    options={<label className="check-label"><input type="checkbox" checked={disk} onChange={e => setChosen(e.target.checked)} /> Also delete downloaded files on disk</label>}
    counts={<><Counts error={error} retry={retry} waiting="Counting the files… You can block them without waiting for this." rows={plan && [
      ["Files to block", plan.affected_files], ["Downloaded copies", copies(plan.local_copies_count, plan.local_copies_bytes) || (disk ? "None" : 0)],
      ["Protected copies kept", disk ? plan.protected_copies : 0]]} />{failure && <p role="alert">{failure}</p>}</>}
    text={<>These files leave every list and cannot be loaded or downloaded. {lasting ? "This also goes for files that arrive later." : "Files that arrive later are not blocked, because no rule can name this group."} You can turn this off in Rules.{note && " " + note}</>}
    action={disk && plan?.local_copies_count !== 0 ? <ConfirmButton label="Block and delete downloads" target="block" busy={busy} onConfirm={() => run(block)}
      description={(plan ? `Delete ${plural(plan.local_copies_count, "downloaded copy", "downloaded copies")} (${formatBytes(plan.local_copies_bytes)}) from disk` : `Delete every downloaded copy of these files${shown ? ` (about ${plural(shown, "file")})` : ""} from disk`) + "? They cannot be brought back."} />
      : <button type="button" className="danger-btn" disabled={busy} onClick={() => run(block)}>Block</button>} />;
}
