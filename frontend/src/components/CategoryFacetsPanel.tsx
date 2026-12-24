/// <reference types="vite/client" />
import { useEffect, useRef, useState, type CSSProperties } from "react";
import { errorText, type ApiClient } from "../api";
import { MEDIA_GROUP_KEYS } from "../contracts";
import type { CategoryDeletePlanDto, ContentType, FacetBucketDto, FacetDimension, FacetQueryResponse, MediaGroupKey, MemberExpr, QueryScope, ThreadSortBy } from "../contracts";
import { contentTypes, type BrowseQuery } from "./BrowseQueryControls";
import { ConfirmButton } from "./ConfirmButton";
import { ChevronDownIcon } from "./Icons";
import { useOperation } from "./FileDetails";
import { Modal } from "./interaction";
import { formatMediaValue, MEDIA_GROUP_LABELS, mediaGroupsFor } from "./mediaFields";
import { formatBytes, plural, senderName } from "./format";
import { groupValueLabel, segments, withinGroup } from "./grouping";
import { patternFact } from "./itemMenus";
import { useLiveRefresh } from "./liveRefresh";
import { useUndoNotice, type UndoNotice } from "./UndoToast";

const dimensions: Record<FacetDimension, string> = {
  sender: "Sender", subject_pattern: "Subject pattern", group_name: "Newsgroup", date_day: "Date", date_month: "Month",
  extension: "Extension", content_type: "File type", size_bucket: "Size", age_bucket: "Age", completeness: "Completeness",
  availability: "Availability", set_tag: "Set tag", set_status: "Set status", ...MEDIA_GROUP_LABELS,
};

const mediaKeys: readonly string[] = MEDIA_GROUP_KEYS;
/** Media categories hold raw numbers, such as 23976 for 23.976 fps. */
export function bucketLabel(key: string, bucket: { value: string | null; label: string }): string {
  if (key === "date_day" || key === "date_month") return groupValueLabel(key, bucket.value, bucket.label);
  return bucket.value !== null && mediaKeys.includes(key) ? formatMediaValue(key as FacetDimension & MediaGroupKey, bucket.label) : bucket.label;
}

/** What the values of each attribute are called, for the line that counts them. */
const VALUES: Partial<Record<FacetDimension, [string, string]>> = { sender: ["sender", "senders"], subject_pattern: ["subject", "subjects"], group_name: ["newsgroup", "newsgroups"],
  date_day: ["day", "days"], date_month: ["month", "months"], extension: ["extension", "extensions"], set_tag: ["tag", "tags"] };
const ORDERS = [
  { id: "most", label: "Most files", sort_by: "count", ascending: false }, { id: "largest", label: "Largest", sort_by: "total_bytes", ascending: false },
  { id: "newest", label: "Newest file", sort_by: "latest_date", ascending: false }, { id: "name", label: "Name, A–Z", sort_by: "label", ascending: true },
  { id: "fewest", label: "Fewest files", sort_by: "count", ascending: true },
] as const satisfies readonly { id: string; label: string; sort_by: ThreadSortBy; ascending: boolean }[];
/** Read at first, and added by each "Show more". */
const PAGE = 100;

export function groupedFilter({ ast, phrase, branch, within }: BrowseQuery, content_type: ContentType | null) {
  const member_selector: MemberExpr | null = branch && ast.member_selector
    ? { node: "and", value: [ast.member_selector, branch] } : branch ?? ast.member_selector;
  return { scope: ast.scope, content_type, member_selector, search_phrase: phrase.trim() || null,
    hide_known_incomplete: ast.hide_known_incomplete, evaluated_at_utc_secs: ast.evaluated_at_utc_secs,
    timezone_offset_secs: ast.timezone_offset_secs, ...(within?.length && { within: segments(within) }) };
}

export interface CategoryContext {
  client: ApiClient;
  scope: QueryScope;
  contentType: ContentType | null;
  onRefresh: () => void;
  onUndoNotice: (notice: UndoNotice) => void;
  onStatus?: (text: string) => void;
}
interface CategoryTarget extends CategoryContext {
  predicates: MemberExpr[];
  label: string;
  query: BrowseQuery;
  extraScope?: string;
  policyScopeNote?: string;
}

function DeleteCategoryDialog({ client, scope, contentType, predicates, label, disclosure, onDismiss, onRefresh, onStatus }: CategoryTarget & {
  disclosure: string;
  onDismiss: () => void;
}) {
  const [disk, setDisk] = useState(false);
  const [protectedFiles, setProtectedFiles] = useState(false);
  const [revision, retry] = useState(0);
  const [executing, setExecuting] = useState(false);
  const [read, setRead] = useState<{ key: string; plan?: CategoryDeletePlanDto; error?: string }>();
  const request = { scope, content_type: contentType, predicates, delete_local_copies: disk, include_protected: protectedFiles };
  const key = JSON.stringify(request);
  useEffect(() => {
    let current = true;
    client.planCategoryDelete(JSON.parse(key)).then(plan => {
      if (current) setRead({ key, plan });
    }).catch(err => { if (current) setRead({ key, error: errorText(err, "Could not plan deletion.") }); });
    return () => { current = false; };
  }, [client, key, revision]);
  const plan = read?.key === key ? read.plan : undefined;
  const error = read?.key === key ? read.error : undefined;
  return <Modal className="app-dialog" aria-label="Delete category" onDismiss={() => { if (!executing) onDismiss(); }}>
    <h2>Delete “{label}”</h2><p>This removes the matching files from the catalog.{disclosure && " " + disclosure}</p>
    <fieldset disabled={executing}><legend className="visually-hidden">Deletion options</legend>
      <label className="check-label"><input type="checkbox" checked={disk} onChange={e => setDisk(e.target.checked)} /> Also delete downloaded files on disk</label>
      <label className="check-label"><input type="checkbox" checked={protectedFiles} onChange={e => setProtectedFiles(e.target.checked)} /> Include protected files</label>
    </fieldset>
    {plan ? <dl className="stat-grid">{[
      ["Files to delete", plan.eligible_files], ["Matching files", plan.matching_files === plan.eligible_files ? 0 : plan.matching_files],
      ["Protected files kept", plan.skipped_protected_files],
      ["Downloaded copies", plan.local_copies_count && `${plan.local_copies_count.toLocaleString()} (${formatBytes(plan.local_copies_bytes)})`],
      ["Sets changed", plan.affected_sets], ["Articles no file uses any more", plan.orphan_articles],
    ].filter(([, value], i) => !i || value).map(([term, value]) => <div className="stat-row" key={term}><dt>{term}</dt><dd>{value.toLocaleString()}</dd></div>)}</dl>
      : error ? <p role="alert">{error} <button onClick={() => { setRead(undefined); retry(n => n + 1); }}>Retry</button></p>
      : <p role="status">Counting the files…</p>}
    <div className="dialog-actions"><button type="button" disabled={executing} onClick={onDismiss}>Cancel</button>
    <ConfirmButton label="Delete files" target={key} description={`Delete ${plural(plan?.eligible_files ?? 0, "file")}?`}
      disabled={!plan?.eligible_files} onConfirm={async () => {
        setExecuting(true);
        try {
          const outcome = await client.executeCategoryDelete({ ...request, confirmed: true });
          const failures = outcome.failed_local_paths?.length;
          onStatus?.(`Deleted ${outcome.deleted_files.toLocaleString()} files.` + (failures ? ` ${failures} local paths could not be deleted.` : ""));
          onDismiss(); onRefresh();
        } finally { setExecuting(false); }
      }} /></div>
  </Modal>;
}

export function CategoryActions(props: CategoryTarget & { multiple?: boolean; limitToFilters?: boolean }) {
  const { client, predicates, multiple, label, onRefresh, onUndoNotice, onStatus } = props;
  const [planning, setPlanning] = useState(false);
  const op = useOperation();
  const suffix = multiple ? " selected" : "";
  const { query, contentType } = props;
  const extra: MemberExpr[] = [];
  const wholeCategories = multiple && !props.limitToFilters;
  if (!wholeCategories) {
    if (query.ast.member_selector) extra.push(query.ast.member_selector);
    if (query.branch) extra.push(query.branch);
    if (query.ast.hide_known_incomplete) extra.push({ node: "not", value: { node: "leaf",
      value: { op: "eq", field: "completeness", value: "known_incomplete" } } });
  }
  const constrained = (filters: MemberExpr[]) => predicates.map((p): MemberExpr =>
    filters.length ? { node: "and", value: [p, ...filters] } : p);
  const policyFilters = [...extra];
  if (!wholeCategories && contentType) policyFilters.push({ node: "leaf", value: { op: "eq", field: "content_type", value: contentType } });
  const omitted = [query.phrase.trim() && "the search phrase",
    wholeCategories && query.branch && "the active branch", wholeCategories && query.ast.member_selector && "member filters",
    wholeCategories && query.ast.hide_known_incomplete && "the completeness filter", query.ast.set_gate && "the set filter",
    !query.ast.include_singletons_in_sets && "singleton exclusion", props.extraScope].filter(Boolean);
  const disclosure = omitted.length ? "This action ignores " + omitted.join(", ") + "." : "";
  const limits = [props.policyScopeNote,
    wholeCategories && contentType ? "The rule covers every file type." : "", disclosure].filter(Boolean).join(" ");
  const policyScope = ("Hide and Block apply across the catalog wherever the rule matches. " + limits).trim();
  async function apply(action: "hide" | "block") {
    const receipt = await client.applyCategoryPolicy({ action, predicates: constrained(policyFilters), mode: "per_category" });
    if (action === "hide") {
      // The HTTP client URL-encodes its argument. Preserve decimal IDs beyond JS integer precision.
      const pending = new Set(receipt.rule_ids);
      onUndoNotice({ message: "Hidden " + label, onUndo: async () => {
        try {
          for (const id of pending) {
            await client.deletePolicy(id as unknown as number);
            pending.delete(id);
          }
        } finally { onRefresh(); }
      } });
    } else onStatus?.("Blocked " + label);
    onRefresh();
  }
  return <div className="category-actions">
    <button type="button" className="quiet-btn" aria-label={"Hide " + label} disabled={op.busy} onClick={() => op.run(() => apply("hide"))}>Hide{suffix}</button>
    <ConfirmButton variant="quiet" label={"Block" + suffix} ariaLabel={"Block " + label} target={JSON.stringify([policyFilters, predicates, policyScope])} disabled={op.busy}
      description={"Block retrieval of files matching " + label + "? " + policyScope} onConfirm={() => apply("block")} />
    <button type="button" className="quiet-btn" data-danger aria-label={"Delete " + label} disabled={op.busy} onClick={() => setPlanning(true)}>Delete{suffix}…</button>
    {multiple ? limits && <small>{limits}</small> : <small className="visually-hidden">{policyScope}</small>}
    {planning && <DeleteCategoryDialog {...props} predicates={constrained(extra)} disclosure={disclosure} onDismiss={() => setPlanning(false)} />}
    {op.error && <span role="alert">{op.error}</span>}
  </div>;
}

interface FacetProps {
  client: ApiClient; query: BrowseQuery; onQueryChange: (query: BrowseQuery) => void;
  onRefresh: () => void; onUndoNotice?: (notice: UndoNotice) => void;
  onStatus?: (message: string) => void; snapshot?: string; catalogTick?: number;
}

export function CategoryFacetsPanel({ open, ...props }: FacetProps & { open: boolean }) {
  const [dimension, setDimension] = useState<FacetDimension>("sender");
  const [order, setOrder] = useState<typeof ORDERS[number]["id"]>("most");
  const [draft, setDraft] = useState("");
  const [containing, setContaining] = useState("");
  useEffect(() => {
    const timer = window.setTimeout(() => setContaining(draft.trim()), 300);
    return () => window.clearTimeout(timer);
  }, [draft]);
  const [revision, refresh] = useState(0);
  const undo = useUndoNotice();
  const currentType = props.query.ast.content_type;
  useEffect(() => {
    setDimension(old => mediaKeys.includes(old) && !mediaGroupsFor(currentType).includes(old as MediaGroupKey) ? "sender" : old);
  }, [currentType]);
  const contentType = dimension === "content_type" ? null : props.query.ast.content_type;
  const request = JSON.stringify({ ...groupedFilter(props.query, contentType), dimensions: [dimension],
    sort_by: ORDERS.find(o => o.id === order)!.sort_by, ascending: ORDERS.find(o => o.id === order)!.ascending, containing: containing || null });
  return <>{open && <section className="category-panel panel" aria-label="Counts">
      <div className="panel-toolbar"><label className="pill pill-select"><span className="pill-label">Count by</span>
        <select aria-label="Category dimension" value={dimension} onChange={e => setDimension(e.target.value as FacetDimension)}>{Object.entries(dimensions).filter(([key]) => !mediaKeys.includes(key) ||
        mediaGroupsFor(props.query.ast.content_type).includes(key as MediaGroupKey)).map(([key, text]) =>
          <option key={key} value={key}>{text}</option>)}</select><ChevronDownIcon size={16} /></label>
        <label className="pill pill-select"><span className="pill-label">Order</span><select aria-label="Order of the counts" value={order} onChange={e => setOrder(e.target.value as typeof order)}>
          {ORDERS.map(({ id, label }) => <option key={id} value={id}>{label}</option>)}</select><ChevronDownIcon size={16} /></label>
        <input type="search" className="facet-search" aria-label="Find in the counts" placeholder={`Find a ${VALUES[dimension]?.[0] ?? "value"}`} value={draft} onChange={e => setDraft(e.target.value)} />
        </div>
      <p className="muted">Click a name to see only its files. Hide and Block apply to your whole catalog, also to files that arrive later. Delete removes the files that match now.</p>
      <FacetBuckets key={JSON.stringify([request, props.snapshot, revision])} {...props} dimension={dimension}
        request={request} contentType={contentType} scope={props.query.ast.scope}
        onUndoNotice={props.onUndoNotice ?? undo.onUndoNotice} onRefresh={() => { refresh(n => n + 1); props.onRefresh(); }} />
    </section>}{undo.toast}</>;
}

function named(result: FacetQueryResponse, dimension: FacetDimension): FacetBucketDto[] {
  return (result.facets.find(group => group.dimension === dimension)?.buckets ?? []).map(bucket => ({ ...bucket, label: bucketLabel(dimension, bucket),
    predicate: dimension === "subject_pattern" ? patternFact(bucket.value)?.expr ?? null : bucket.predicate }));
}

function FacetBuckets(props: FacetProps & CategoryContext & { request: string; dimension: FacetDimension }) {
  const { client, request, dimension, query, onQueryChange } = props;
  const [buckets, setBuckets] = useState<FacetBucketDto[]>();
  const [total, setTotal] = useState(0);
  const [limit, setLimit] = useState(PAGE);
  const [limitToFilters, setLimitToFilters] = useState(false);
  const [checked, setChecked] = useState<FacetBucketDto[]>([]);
  const [error, setError] = useState("");
  const [attempt, retry] = useState(0);
  const read = (count: number) => client.queryFacets({ ...JSON.parse(request), limit: count });
  function show(result: FacetQueryResponse) {
    const next = named(result, dimension);
    setBuckets(next);
    setTotal(result.facets.find(group => group.dimension === dimension)?.total_values ?? next.length);
    setChecked(old => old.flatMap(bucket => next.find(b => b.value === bucket.value) ?? []));
  }
  useEffect(() => {
    let active = true;
    setError("");
    const wait = async () => {
      let result = await read(limit);
      // Each request waits on the server until the counts are ready or ten seconds have passed.
      while (active && result.pending) result = await read(limit);
      return result;
    };
    wait().then(result => { if (active) show(result); }).catch(err => { if (active) setError(errorText(err, "Could not load the counts.")); });
    return () => { active = false; };
  }, [client, request, dimension, attempt, limit]);
  const { request: refresh } = useLiveRefresh(async () => {
    const result = await read(limit);
    if (result.pending) return false;
    show(result);
    return true;
  }, !!buckets && !error);
  const tick = useRef(props.catalogTick);
  useEffect(() => {
    if (tick.current === props.catalogTick) return;
    tick.current = props.catalogTick;
    refresh();
  }, [props.catalogTick, refresh]);
  function filter(rows: FacetBucketDto[], multiple = false) {
    const predicates = rows.flatMap(row => row.predicate ? [row.predicate] : []);
    const branch: MemberExpr = multiple ? { node: "or", value: predicates } : predicates[0];
    const types = contentTypes.filter(type => rows.some(row => row.value === type));
    const content_type = dimension === "content_type" && types.length && !types.includes(query.ast.content_type)
      ? types[0] : query.ast.content_type;
    onQueryChange({ ...query, ast: { ...query.ast, content_type },
      branch: (!multiple || limitToFilters) && query.branch ? { node: "and", value: [query.branch, branch] } : branch });
  }
  const subjects = dimension === "subject_pattern";
  /** A subject pattern is no filter, but the list can be limited to exactly its files. */
  function showOnly(bucket: FacetBucketDto) {
    if (subjects) onQueryChange(withinGroup(query, { key: "subject_pattern", value: bucket.value, set_id: null, label: bucket.label })); else filter([bucket]);
  }
  const most = Math.max(1, ...(buckets ?? []).map(bucket => bucket.file_count));
  const [one, many] = VALUES[dimension] ?? ["value", "values"];
  const note = subjects ? { policyScopeNote: "The rule goes by the text, so it covers every subject that contains it." } : {};
  return <>
    {error ? <p role="alert">{error} <button onClick={() => retry(n => n + 1)}>Retry</button></p>
      : !buckets ? <p role="status">Counting…</p> : !buckets.length && <p>Nothing to count here.</p>}
    {!!checked.length && <div className="category-bar" role="group" aria-label="Selected categories">
      <strong>{checked.length} selected</strong>{(dimension !== "content_type" || checked.length === 1) &&
        <button title={limitToFilters ? "Narrow the current branch" : "Replace the current branch with the selected categories"} onClick={() => filter(checked, true)}>Filter selected</button>}
      <CategoryActions {...props} {...note} multiple limitToFilters={limitToFilters} predicates={checked.map(b => b.predicate!)} label={checked.map(b => b.label).join(", ")} />
      {(query.branch || query.ast.member_selector || query.ast.hide_known_incomplete || props.contentType) &&
        <label className="check-label"><input type="checkbox" checked={limitToFilters} onChange={e => setLimitToFilters(e.target.checked)} />
          Only files that also match my filters</label>}
    </div>}
    {!!buckets?.length && <p className="facet-total">{plural(Math.max(total, buckets.length), one, many)}</p>}
    <ul className="facet-list">{buckets?.map(bucket => <li key={JSON.stringify(bucket.value)} style={{ "--share": bucket.file_count / most } as CSSProperties}>
      {bucket.predicate && <input type="checkbox" aria-label={"Select " + bucket.label} checked={checked.includes(bucket)}
        onChange={e => setChecked(e.target.checked ? [...checked, bucket] : checked.filter(b => b !== bucket))} />}
      {bucket.predicate || (subjects && bucket.value) ? <button type="button" className="link-button" data-menu-label="Show only these" title={bucket.label} aria-label={bucket.label} onClick={() => showOnly(bucket)}>
        {dimension === "sender" ? senderName(bucket.label) : bucket.label}</button> : <span>{bucket.label}</span>}
      <span className="item-count">{plural(bucket.file_count, "file")}</span>
      <span className="item-size">{bucket.total_known_bytes > 0 && formatBytes(bucket.total_known_bytes)}</span>
      {bucket.predicate && <CategoryActions {...props} {...note} predicates={[bucket.predicate]} label={bucket.label} />}
    </li>)}</ul>
    {!!buckets && buckets.length < total && <button type="button" className="quiet-btn" onClick={() => setLimit(buckets.length + PAGE)}>Show more ({(total - buckets.length).toLocaleString()} left)</button>}
  </>;
}
