import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { errorText, isHandedOver, type ApiClient, type CategoryDeleteRequest } from "../api";
import type { CategoryDeletePlanDto, CategoryPolicyPlanDto, DecimalId, MemberExpr } from "../contracts";
import { TrayRow } from "./backgroundWork";
import { ConfirmButton } from "./ConfirmButton";
import { useOperation } from "./FileDetails";
import { formatBytes, plural, senderName } from "./format";
import { Modal } from "./interaction";
import { together, useBuildRule } from "./ruleStart";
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

/** Lets a dialog wait above the footer while its files are counted. */
interface Waiting { aside: boolean; setAside: (aside: boolean) => void }

/** The frame that deleting and blocking a category share. */
function CategoryDialog({ verb, label, text, options, counts, action, disabled, onDismiss, waiting, counted, failed }: {
  verb: "Delete" | "Block"; label: string; text: ReactNode; options: ReactNode; counts: ReactNode; action: ReactNode; disabled: boolean; onDismiss: () => void;
  waiting?: Waiting; /** How many files it covers, once that is known. */ counted?: number; failed?: string;
}) {
  if (waiting?.aside) return <TrayRow label={`${verb} category`} phase={failed ? "failed" : counted === undefined ? "running" : "question"}
    title={failed ? `The files from “${label}” were not counted.` : counted === undefined ? `Counting the files from “${label}”…` : `${plural(counted, "file")} to ${verb.toLowerCase()} from “${label}”.`}
    actions={<><button type="button" className={counted === undefined ? undefined : "primary-btn"} onClick={() => waiting.setAside(false)}>Open</button>
      <button type="button" onClick={onDismiss}>Cancel</button></>}>{failed ?? (counted === undefined ? "Nothing is changed yet." : null)}</TrayRow>;
  return <Modal className="app-dialog" aria-label={verb + " category"} onDismiss={() => { if (!disabled) onDismiss(); }}>
    <h2>{verb} “{label}”</h2><p>{text}</p>
    <fieldset disabled={disabled}><legend className="visually-hidden">Options</legend>{options}</fieldset>
    {counts}
    <div className="dialog-actions"><button type="button" disabled={disabled} onClick={onDismiss}>Cancel</button>
      {waiting && counted === undefined && !failed && <button type="button" disabled={disabled} title="The count goes on above the footer, and you can use the page meanwhile" onClick={() => waiting.setAside(true)}>Count in the background</button>}
      {action}</div>
  </Modal>;
}

/** Counts that the server makes for a dialog. The latest question wins. */
function usePlan<T>(key: string, read: (signal: AbortSignal) => Promise<T>, failed: string) {
  const [revision, setRevision] = useState(0);
  const [state, setState] = useState<{ key: string; plan?: T; error?: string }>();
  const latest = useRef(read);
  latest.current = read;
  useEffect(() => {
    // Nobody needs the count once the dialog is gone or asks for something else.
    const stop = new AbortController();
    latest.current(stop.signal).then(plan => { if (!stop.signal.aborted) setState({ key, plan }); })
      .catch(err => { if (!stop.signal.aborted) setState({ key, error: errorText(err, failed) }); });
    return () => stop.abort();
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
  waiting?: Waiting;
}

interface DeletionTarget {
  target: CategoryDeleteRequest;
  /** The senders whose files these are, when the category is named by its senders. */
  senders?: readonly string[];
}
export function DeleteCategoryDialog({ client, label, target, senders = [], note, shown, onDismiss, onRefresh, onStatus, waiting }: DialogProps & DeletionTarget) {
  const [disk, setDisk] = useState(false);
  const [protectedFiles, setProtectedFiles] = useState(false);
  const [block, setBlock] = useState(false);
  const [executing, setExecuting] = useState(false);
  const request = { ...target, delete_local_copies: disk, include_protected: protectedFiles };
  const key = JSON.stringify(request);
  const { plan, error, retry } = usePlan<CategoryDeletePlanDto>(key, signal => client.planCategoryDelete(request, signal), "Could not plan deletion.");
  const kept = [!protectedFiles && "protected", !disk && "downloaded"].filter(Boolean).join(" or ");
  const who = senders.length === 1 ? senderName(senders[0]) : `these ${senders.length} senders`;
  return <CategoryDialog verb="Delete" label={label} disabled={executing} onDismiss={onDismiss} waiting={waiting} counted={plan?.eligible_files} failed={error}
    options={<>
      <label className="check-label"><input type="checkbox" checked={disk} onChange={e => setDisk(e.target.checked)} /> Also delete downloaded files on disk</label>
      <label className="check-label"><input type="checkbox" checked={protectedFiles} onChange={e => setProtectedFiles(e.target.checked)} /> Include protected files</label>
      {senders.length > 0 && <label className="check-label"><input type="checkbox" checked={block} onChange={e => setBlock(e.target.checked)} /> Block sender</label>}
      {block && <p className="muted">Everything from {who} leaves every list and cannot be downloaded, also files that arrive later. You can turn this off in Rules.</p>}
    </>}
    counts={<Counts error={error} retry={retry} waiting="Counting the files… You can delete them without waiting for this." rows={plan && [
      ["Files to delete", plan.eligible_files], ["Matching files", plan.matching_files === plan.eligible_files ? 0 : plan.matching_files],
      ["Protected files kept", plan.skipped_protected_files], ["Downloaded copies", copies(plan.local_copies_count, plan.local_copies_bytes)],
      ["Sets changed", plan.affected_sets]]} />}
    text={<>This removes the matching files from the catalog, also hidden ones.{note && " " + note}</>}
    action={<ConfirmButton label="Delete files" target={key} disabled={!!plan && !plan.eligible_files} why={!!plan && !plan.eligible_files && "No file matches"}
      description={plan ? `Delete ${plural(plan.eligible_files, "file")}?` : `Delete all matching files${shown ? `, about ${shown.toLocaleString()},` : ""} before they are counted?` +
        (kept && ` Files that are ${kept} are kept.`) + (disk ? " Downloaded copies are deleted from disk and cannot be brought back." : "")}
      onConfirm={async () => {
        setExecuting(true);
        try {
          const outcome = await client.executeCategoryDelete({ ...request, confirmed: true, label,
            ...(block && { block_predicates: senders.map((value): MemberExpr => ({ node: "leaf", value: { op: "eq", field: "sender", value } })) }) });
          // The row above the footer says how it goes on.
          if (isHandedOver(outcome)) onStatus?.("Deleting the files in the background.");
          else {
            const failures = outcome.failed_local_paths?.length;
            onStatus?.(`Deleted ${plural(outcome.deleted_files, "file")}${block ? ` and blocked ${who}` : ""}.` + (failures ? ` ${plural(failures, "downloaded copy", "downloaded copies")} could not be deleted.` : ""));
          }
          onDismiss(); onRefresh();
        } finally { setExecuting(false); }
      }} />} />;
}

interface BlockTarget { target: RuleTarget; onUndoNotice: (notice: UndoNotice) => void }
export function BlockCategoryDialog({ client, label, target, note, shown, onDismiss, onRefresh, onUndoNotice, waiting }: DialogProps & BlockTarget) {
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
  const build = useBuildRule(), expr = lasting ? together("or", target.predicates) : null;
  // The files are listed once, for the counts and for the block itself.
  const listed = useRef<ReturnType<typeof rulePayload> | null>(null);
  const payload = () => (listed.current ??= rulePayload(target).catch(err => { listed.current = null; throw err; }));
  const { plan, error, retry } = usePlan<CategoryPolicyPlanDto>("block", async signal => client.planCategoryPolicy({ action: "block", ...await payload() }, signal), "Could not count the files.");
  async function block() {
    const outcome = await client.applyCategoryPolicy({ action: "block", ...await payload(), mode: "per_category", delete_local_copies: disk, label });
    const { deleted_copies: deleted = 0, kept_copies: kept = 0, work } = outcome;
    onUndoNotice(undoRules(client, outcome.rule_ids, "Blocked " + label + (work ? ". Its downloads are being deleted" : disk ? `. ${deleted ? `Deleted the downloads of ${plural(deleted, "file")}` : "Nothing was deleted from disk"}${kept ? `, and kept those of ${kept.toLocaleString()}` : ""}` : ""), onRefresh));
    onDismiss(); onRefresh();
  }
  return <CategoryDialog verb="Block" label={label} disabled={busy} onDismiss={onDismiss} waiting={waiting} counted={plan?.affected_files} failed={error}
    options={<label className="check-label"><input type="checkbox" checked={disk} onChange={e => setChosen(e.target.checked)} /> Also delete downloaded files on disk</label>}
    counts={<><Counts error={error} retry={retry} waiting="Counting the files… You can block them without waiting for this." rows={plan && [
      ["Files to block", plan.affected_files], ["Downloaded copies", copies(plan.local_copies_count, plan.local_copies_bytes) || (disk ? "None" : 0)],
      ["Protected copies kept", disk ? plan.protected_copies : 0]]} />{failure && <p role="alert">{failure}</p>}</>}
    text={<>These files leave every list and cannot be loaded or downloaded. {lasting ? "This also goes for files that arrive later." : "Files that arrive later are not blocked, because no rule can name this group."} You can turn this off in Rules.{note && " " + note}
      {build && expr && <> <button type="button" className="link-button" disabled={busy} onClick={() => { onDismiss(); build({ axis: "block", expr }); }}>Add conditions in the rule builder</button></>}</>}
    action={disk && plan?.local_copies_count !== 0 ? <ConfirmButton label="Block and delete downloads" target="block" busy={busy} onConfirm={() => run(block)}
      description={(plan ? `Delete ${plural(plan.local_copies_count, "downloaded copy", "downloaded copies")} (${formatBytes(plan.local_copies_bytes)}) from disk` : `Delete every downloaded copy of these files${shown ? ` (about ${plural(shown, "file")})` : ""} from disk`) + "? They cannot be brought back."} />
      : <button type="button" className="danger-btn" disabled={busy} onClick={() => run(block)}>Block</button>} />;
}

/** A question about a category, with everything that its dialog needs. */
export type CategoryQuestion = Omit<DialogProps, "onDismiss" | "waiting"> & (({ kind: "delete" } & DeletionTarget) | ({ kind: "block" } & BlockTarget));
export function CategoryQuestionDialog({ question, ...rest }: { question: CategoryQuestion; onDismiss: () => void; waiting?: Waiting }) {
  return question.kind === "delete" ? <DeleteCategoryDialog {...question} {...rest} /> : <BlockCategoryDialog {...question} {...rest} />;
}

const Ask = createContext<((question: CategoryQuestion) => void) | null>(null);
/** Asks at the top of the application, so that the question outlives the page that asked. `null` where there is no such place. */
export const useCategoryQuestions = () => useContext(Ask);
export const CategoryQuestionProvider = Ask.Provider;

/** The questions that are open. `rows` belongs into the tray, where those wait that were put aside. */
export function useCategoryQuestionHost() {
  const [open, setOpen] = useState<readonly { key: string; question: CategoryQuestion; aside: boolean }[]>([]);
  const ask = useCallback((question: CategoryQuestion) => {
    // The same question again shows the one that waits.
    const key = JSON.stringify([question.kind, question.label, question.note, question.target]);
    setOpen(old => old.some(one => one.key === key) ? old.map(one => one.key === key ? { ...one, aside: false } : one) : [...old, { key, question, aside: false }]);
  }, []);
  const rows = useMemo(() => open.map(({ key, question, aside }) => <CategoryQuestionDialog key={key} question={question}
    onDismiss={() => setOpen(old => old.filter(one => one.key !== key))}
    waiting={{ aside, setAside: next => setOpen(old => old.map(one => one.key === key ? { ...one, aside: next } : one)) }} />), [open]);
  return { ask, rows };
}
