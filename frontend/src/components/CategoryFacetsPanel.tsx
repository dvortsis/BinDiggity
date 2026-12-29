/// <reference types="vite/client" />
import { useEffect, useRef, useState, type CSSProperties } from "react";
import { errorText, type ApiClient, type CategoryDeleteRequest } from "../api";
import { MEDIA_GROUP_KEYS } from "../contracts";
import type { ContentType, DecimalId, FacetBucketDto, FacetDimension, FacetQueryResponse, MediaGroupKey, MemberExpr, QueryScope, ThreadPathSegment, ThreadSortBy } from "../contracts";
import { PillSelect } from "./PillSelect";
import { catalogQuery } from "./clutter";
import { contentTypes, type BrowseQuery } from "./BrowseQueryControls";
import { CategoryQuestionDialog, rulePayload, undoRules, useCategoryQuestions, type CategoryQuestion, type RuleTarget } from "./CategoryDialogs";
import { useOperation } from "./FileDetails";
import { filesOfBranch } from "./groupSelection";
import { formatMediaValue, MEDIA_GROUP_LABELS, mediaGroupsFor } from "./mediaFields";
import { askAgain } from "../turns";
import { filesInGroup, plural, senderName, totalSize } from "./format";
import { groupValueLabel, segments, withinGroup } from "./grouping";
import { patternFact } from "./itemMenus";
import { useLiveRefresh } from "./liveRefresh";
import { isHeld, ListJobNote, useJobOnPage, useListJob } from "./listJobs";
import { useUndoNotice, type UndoNotice } from "./UndoToast";
import { Skeleton } from "./Skeleton";
import { groupingText, useJobSince, Working } from "./Working";
import { ValueName } from "./GroupName";

const dimensions: Record<FacetDimension, string> = {
  sender: "Sender", subject_pattern: "Subject up to number", subject_start: "Subject, first two words", file_pattern: "File pattern", set_number: "Set number", group_name: "Newsgroup", date_day: "Date", date_month: "Month",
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
export const VALUES: Partial<Record<FacetDimension, [string, string]>> = { sender: ["sender", "senders"], subject_pattern: ["subject", "subjects"], subject_start: ["subject start", "subject starts"], set_number: ["set number", "set numbers"], file_pattern: ["file name", "file names"], group_name: ["newsgroup", "newsgroups"],
  date_day: ["day", "days"], date_month: ["month", "months"], extension: ["extension", "extensions"], set_tag: ["tag", "tags"] };
const ORDERS = [
  { id: "most", label: "Most files", sort_by: "count", ascending: false }, { id: "largest", label: "Largest", sort_by: "total_bytes", ascending: false },
  { id: "newest", label: "Newest file", sort_by: "latest_date", ascending: false }, { id: "name", label: "Name, A–Z", sort_by: "label", ascending: true },
  { id: "fewest", label: "Fewest files", sort_by: "count", ascending: true },
] as const satisfies readonly { id: string; label: string; sort_by: ThreadSortBy; ascending: boolean }[];
/** Read at first, and added by each "Show more". */
const PAGE = 100;

export function groupedFilter(query: BrowseQuery, content_type: ContentType | null) {
  const { ast, search_phrase: phrase, branch, ...limits } = catalogQuery(query);
  const { within } = query;
  const member_selector: MemberExpr | null = branch && ast.member_selector
    ? { node: "and", value: [ast.member_selector, branch] } : branch ?? ast.member_selector;
  return { ...limits, scope: ast.scope, content_type, member_selector, search_phrase: phrase.trim() || null,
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
  /** What a rule goes by. Empty where no filter can name the category, so that a rule needs its exact files. */
  predicates: MemberExpr[];
  label: string;
  query: BrowseQuery;
  policyScopeNote?: string;
  /** The category as a branch or group. Deleting it follows the filters, the search phrase and the levels above it. Hidden files go too. */
  branch?: { path: ThreadPathSegment[]; count: number; section?: string[] };
  /** The senders that the category stands for. */
  senders?: readonly string[];
}

export function CategoryActions(props: CategoryTarget & { multiple?: boolean; limitToFilters?: boolean }) {
  const { client, predicates, multiple, label, onRefresh, onUndoNotice, onStatus, branch, scope, contentType } = props;
  const [question, setQuestion] = useState<CategoryQuestion | null>(null);
  const ask = useCategoryQuestions() ?? setQuestion;
  const op = useOperation();
  const suffix = multiple ? " selected" : "";
  const { query } = props;
  const extra: MemberExpr[] = [];
  const wholeCategories = multiple && !props.limitToFilters;
  if (!wholeCategories) {
    const selector = catalogQuery(query).ast.member_selector;
    if (selector) extra.push(selector);
    if (query.branch) extra.push(query.branch);
    if (query.ast.hide_known_incomplete) extra.push({ node: "not", value: { node: "leaf",
      value: { op: "eq", field: "completeness", value: "known_incomplete" } } });
  }
  const constrained = (filters: MemberExpr[]) => predicates.map((p): MemberExpr =>
    filters.length ? { node: "and", value: [p, ...filters] } : p);
  const policyFilters = [...extra];
  if (!wholeCategories && contentType) policyFilters.push({ node: "leaf", value: { op: "eq", field: "content_type", value: contentType } });
  const exact = !predicates.length && !!branch;
  const always = [!!query.clutter?.max_crosspost_groups && "the crosspost limit", query.ast.set_gate && "the set filter", !query.ast.include_singletons_in_sets && "singleton exclusion"];
  const narrowed = [query.phrase.trim() && "the search phrase", !!query.within?.length && "the groups that the list is limited to"];
  const whole = wholeCategories ? [query.clutter?.selector && "the clutter filter", query.branch && "the active branch", query.ast.member_selector && "member filters",
    query.ast.hide_known_incomplete && "the completeness filter"] : [];
  const ignores = (parts: (string | false | null | undefined)[]) => { const names = parts.filter(Boolean); return names.length ? "This action ignores " + names.join(", ") + "." : ""; };
  const section = !exact && branch?.section && [contentType && contentType[0].toUpperCase() + contentType.slice(1), ...branch.section].filter(Boolean);
  const limits = [section && section.length > 1 && `The rule covers only ${section.join(" › ")}.`, extra.length > 0 && !exact && "The filters in use limit the rule too.", props.policyScopeNote, wholeCategories && contentType ? "The rule covers every file type." : "",
    ignores([...(exact ? [] : narrowed), ...whole, ...always])].filter(Boolean).join(" ");
  const files = () => filesOfBranch(client, query, contentType, branch!.path);
  const target: RuleTarget = exact ? { files } : { predicates: constrained(policyFilters) };
  const deletion: CategoryDeleteRequest = { scope, content_type: contentType,
    predicates: !branch ? constrained(extra) : extra.length > 1 ? [{ node: "and", value: extra }] : extra,
    ...(!wholeCategories && { within: [...segments(query.within), ...(branch?.path ?? [])], search_phrase: query.phrase.trim() || null,
      evaluated_at_utc_secs: query.ast.evaluated_at_utc_secs, timezone_offset_secs: query.ast.timezone_offset_secs }) };
  async function hide() {
    const receipt = await client.applyCategoryPolicy({ action: "hide", ...await rulePayload(target), mode: "per_category", label });
    onUndoNotice(undoRules(client, receipt.rule_ids, "Hidden " + label, onRefresh));
    onRefresh();
  }
  const shared = { client, label, shown: branch?.count, onRefresh, onStatus };
  return <div className="category-actions">
    <button type="button" className="quiet-btn" aria-label={(op.busy ? "Hiding " : "Hide ") + label} disabled={op.busy} onClick={() => op.run(hide)}>{op.busy ? "Hiding…" : <>Hide{suffix}</>}</button>
    <button type="button" className="quiet-btn" aria-label={"Block " + label} disabled={op.busy} onClick={() => ask({ kind: "block", ...shared, target, note: limits, onUndoNotice })}>Block{suffix}…</button>
    <button type="button" className="quiet-btn" data-danger aria-label={"Delete " + label} disabled={op.busy} onClick={() => ask({ kind: "delete", ...shared, target: deletion, senders: props.senders, note: ignores([...(wholeCategories ? narrowed : []), ...whole, ...always]) })}>Delete{suffix}…</button>
    {multiple ? limits && <small>{limits}</small> : <small className="visually-hidden">{exact ? "Hide and Block apply to exactly these files." : "Hide and Block apply across the catalog wherever the rule matches."} {limits}</small>}
    {question && <CategoryQuestionDialog question={question} onDismiss={() => setQuestion(null)} />}
    {op.error && <span role="alert">{op.error}</span>}
  </div>;
}

interface FacetProps {
  client: ApiClient; query: BrowseQuery; onQueryChange: (query: BrowseQuery) => void;
  onRefresh: () => void; onUndoNotice?: (notice: UndoNotice) => void;
  onStatus?: (message: string) => void; snapshot?: string; catalogTick?: number;
}

export function CategoryFacetsPanel({ open, startDimension, ...props }: FacetProps & { open: boolean; startDimension?: FacetDimension }) {
  const [dimension, setDimension] = useState<FacetDimension>(startDimension ?? "sender");
  useEffect(() => { if (startDimension) setDimension(startDimension); }, [startDimension]);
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
      <div className="panel-toolbar"><PillSelect label="Category dimension" text="Count by" value={dimension} onChange={value => setDimension(value as FacetDimension)}>{Object.entries(dimensions).filter(([key]) => !mediaKeys.includes(key) ||
        mediaGroupsFor(props.query.ast.content_type).includes(key as MediaGroupKey)).map(([key, text]) =>
          <option key={key} value={key}>{text}</option>)}</PillSelect>
        <PillSelect label="Order of the counts" text="Order" value={order} onChange={value => setOrder(value as typeof order)}>
          {ORDERS.map(({ id, label }) => <option key={id} value={id}>{label}</option>)}</PillSelect>
        <input type="search" className="facet-search" aria-label="Find in the counts" placeholder={`Find a ${VALUES[dimension]?.[0] ?? "value"}`} value={draft} onChange={e => setDraft(e.target.value)} />
        </div>
      <p className="muted">Click a name to see only its files. Hide and Block apply to your whole catalog, also to files that arrive later. Delete takes the files that match now out of the catalog.</p>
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
  /** Only the newest files are counted yet. */
  const [pending, setPending] = useState(false);
  const [limit, setLimit] = useState(PAGE);
  const [limitToFilters, setLimitToFilters] = useState(false);
  const [checked, setChecked] = useState<FacetBucketDto[]>([]);
  const [error, setError] = useState("");
  const [attempt, retry] = useState(0);
  const reading = useRef<AbortSignal>(undefined);
  const read = (count: number, signal = reading.current, opens = false) => client.queryFacets({ ...JSON.parse(request), limit: count, opens }, signal);
  const [job, setJob] = useState<DecimalId>();
  function show(result: FacetQueryResponse) {
    const next = named(result, dimension);
    setBuckets(next);
    setPending(!!result.pending);
    setJob(result.pending ? result.job_id : undefined);
    setTotal(result.facets.find(group => group.dimension === dimension)?.total_values ?? next.length);
    setChecked(old => old.flatMap(bucket => next.find(b => b.value === bucket.value) ?? []));
  }
  useEffect(() => {
    let active = true;
    const stop = new AbortController();
    const signal = reading.current = stop.signal;
    setError("");
    const wait = async () => {
      let result = await read(limit, signal, true);
      for (let turn = 0; active && result.pending && !result.facets.length; turn++) {
        setJob(result.job_id);
        await askAgain(turn);
        if (active) result = await read(limit, signal);
      }
      return result;
    };
    wait().then(result => {
      if (!active) return;
      show(result);
      if (result.pending || result.sizes_pending) refresh();
    }).catch(err => { if (active) setError(errorText(err, "Could not load the counts.")); });
    return () => { active = false; stop.abort(); };
  }, [client, request, dimension, attempt, limit]);
  const { request: refresh } = useLiveRefresh(async () => {
    const result = await read(limit);
    // Counts of the newest files must not take the place of complete ones.
    if (result.pending && (!result.facets.length || !pending)) return "soon";
    show(result);
    return result.pending ? "soon" : !result.sizes_pending;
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
  /** A pattern is no filter, but the list can be limited to exactly its files. */
  const pattern = subjects || dimension === "subject_start" || dimension === "file_pattern" || dimension === "set_number" ? dimension : null;
  function showOnly(bucket: FacetBucketDto) {
    if (pattern) onQueryChange(withinGroup(query, { key: pattern, value: bucket.value, set_id: null, label: bucket.label })); else filter([bucket]);
  }
  const sendersOf = (rows: FacetBucketDto[]) => dimension === "sender" ? rows.flatMap(row => row.value ?? []) : [];
  const most = Math.max(1, ...(buckets ?? []).map(bucket => bucket.file_count));
  const [one, many] = VALUES[dimension] ?? ["value", "values"];
  const making = useListJob(job), held = isHeld(making);
  useJobOnPage(request, job);
  const since = useJobSince(undefined, making);
  const note = subjects ? { policyScopeNote: "The rule goes by the text, so it covers every subject that contains it." } : {};
  return <>
    {error ? <p role="alert">{error} <button onClick={() => retry(n => n + 1)}>Retry</button></p>
      : !buckets ? <>{!held && <p className="facet-total"><Working since={since}>Counting…</Working></p>}{making?.state !== "cancelled" && <Skeleton label="" rows={6} />}</> : !buckets.length && <p>Nothing to count here.</p>}
    {!error && <ListJobNote id={making?.id} onAgain={() => retry(n => n + 1)} />}
    {!!checked.length && <div className="category-bar" role="group" aria-label="Selected categories">
      <strong>{checked.length} selected</strong>{(dimension !== "content_type" || checked.length === 1) &&
        <button title={limitToFilters ? "Narrow the current branch" : "Replace the current branch with the selected categories"} onClick={() => filter(checked, true)}>Filter selected</button>}
      <CategoryActions {...props} {...note} multiple limitToFilters={limitToFilters} predicates={checked.map(b => b.predicate!)} senders={sendersOf(checked)} label={checked.map(b => b.label).join(", ")} />
      {(query.branch || query.ast.member_selector || query.ast.hide_known_incomplete || props.contentType) &&
        <label className="check-label"><input type="checkbox" checked={limitToFilters} onChange={e => setLimitToFilters(e.target.checked)} />
          Only files that also match my filters</label>}
    </div>}
    {!!buckets?.length && <p className="facet-total">{pending && held ? "\u00a0" : pending ? <Working>{groupingText(query)}</Working> : plural(Math.max(total, buckets.length), one, many)}</p>}
    <ul className="facet-list">{buckets?.map(bucket => <li key={JSON.stringify(bucket.value)} style={{ "--share": bucket.file_count / most } as CSSProperties}>
      {bucket.predicate && <input type="checkbox" aria-label={"Select " + bucket.label} checked={checked.includes(bucket)}
        onChange={e => setChecked(e.target.checked ? [...checked, bucket] : checked.filter(b => b !== bucket))} />}
      {bucket.predicate || (pattern && bucket.value) ? <button type="button" className="link-button" data-menu-label="Show only these" title={bucket.label} aria-label={bucket.label} onClick={() => showOnly(bucket)}>
        {dimension === "sender" ? senderName(bucket.label) : <ValueName>{bucket.label}</ValueName>}</button> : <span><ValueName>{bucket.label}</ValueName></span>}
      <span className="item-count">{filesInGroup(bucket.file_count, pending)}</span>
      <span className="item-size">{!pending && totalSize(bucket)}</span>
      {(bucket.predicate || (pattern && bucket.value)) && <CategoryActions {...props} {...(bucket.predicate ? note : {})} predicates={bucket.predicate ? [bucket.predicate] : []} senders={sendersOf([bucket])} label={bucket.label}
        branch={pattern ? { path: [{ key: pattern, value: bucket.value, set_id: null }], count: bucket.file_count } : undefined} />}
    </li>)}</ul>
    {!!buckets && buckets.length < total && <button type="button" className="quiet-btn" onClick={() => setLimit(buckets.length + PAGE)}>Show more ({(total - buckets.length).toLocaleString()} left)</button>}
  </>;
}
