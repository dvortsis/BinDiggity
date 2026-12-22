/// <reference types="vite/client" />
import { useEffect, useState } from "react";
import { errorText, type ApiClient } from "../api";
import { MEDIA_GROUP_KEYS } from "../contracts";
import type { CategoryDeletePlanDto, ContentType, FacetBucketDto, FacetDimension, MediaGroupKey, MemberExpr, QueryScope } from "../contracts";
import { contentTypes, type BrowseQuery } from "./BrowseQueryControls";
import { ConfirmButton } from "./ConfirmButton";
import { useOperation } from "./FileDetails";
import { Modal } from "./interaction";
import { formatMediaValue, MEDIA_GROUP_LABELS, mediaGroupsFor } from "./mediaFields";
import { formatBytes } from "./StorageBackupPanel";
import { useUndoNotice, type UndoNotice } from "./UndoToast";

const dimensions: Record<FacetDimension, string> = {
  content_type: "File Type", extension: "Extension", group_name: "Group", sender: "Sender",
  age_bucket: "Age", date_day: "Date", size_bucket: "Size", completeness: "Completeness",
  availability: "Availability", set_tag: "Set Tag", set_status: "Set Status", ...MEDIA_GROUP_LABELS,
};

const mediaKeys: readonly string[] = MEDIA_GROUP_KEYS;
/** Media categories hold raw numbers, such as 23976 for 23.976 fps. */
export function bucketLabel(key: string, bucket: { value: string | null; label: string }): string {
  return bucket.value !== null && mediaKeys.includes(key) ? formatMediaValue(key as FacetDimension & MediaGroupKey, bucket.label) : bucket.label;
}

export function groupedFilter({ ast, phrase, branch }: BrowseQuery, content_type: ContentType | null) {
  const member_selector: MemberExpr | null = branch && ast.member_selector
    ? { node: "and", value: [ast.member_selector, branch] } : branch ?? ast.member_selector;
  return { scope: ast.scope, content_type, member_selector, search_phrase: phrase.trim() || null,
    hide_known_incomplete: ast.hide_known_incomplete, evaluated_at_utc_secs: ast.evaluated_at_utc_secs,
    timezone_offset_secs: ast.timezone_offset_secs };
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
  return <Modal className="category-delete-dialog" aria-label="Delete category" onDismiss={() => { if (!executing) onDismiss(); }}>
    <h2>Delete category</h2><p>{label}</p>{disclosure && <p>{disclosure}</p>}
    <fieldset disabled={executing}><legend>Deletion options</legend>
      <label><input type="checkbox" checked={disk} onChange={e => setDisk(e.target.checked)} /> Also delete downloaded files on disk</label>
      <label><input type="checkbox" checked={protectedFiles} onChange={e => setProtectedFiles(e.target.checked)} /> Include protected files</label>
    </fieldset>
    {plan ? <dl className="stat-grid">{[
      ["Matching files", plan.matching_files.toLocaleString()], ["Eligible files", plan.eligible_files.toLocaleString()],
      ["Skipped protected files", plan.skipped_protected_files.toLocaleString()],
      ["Local copies", plan.local_copies_count.toLocaleString() + " (" + formatBytes(plan.local_copies_bytes) + ")"],
      ["Affected sets", plan.affected_sets.toLocaleString()], ["Orphan articles", plan.orphan_articles.toLocaleString()],
    ].map(([term, value]) => <div className="stat-row" key={term}><dt>{term}</dt><dd>{value}</dd></div>)}</dl>
      : error ? <p role="alert">{error} <button onClick={() => { setRead(undefined); retry(n => n + 1); }}>Retry</button></p>
      : <p role="status">Calculating deletion plan…</p>}
    <ConfirmButton label="Delete category" target={key} description={`Delete ${plan?.eligible_files.toLocaleString()} eligible files? ${disclosure}`}
      disabled={!plan?.eligible_files} onConfirm={async () => {
        setExecuting(true);
        try {
          const outcome = await client.executeCategoryDelete({ ...request, confirmed: true });
          const failures = outcome.failed_local_paths?.length;
          onStatus?.(`Deleted ${outcome.deleted_files.toLocaleString()} files.` + (failures ? ` ${failures} local paths could not be deleted.` : ""));
          onDismiss(); onRefresh();
        } finally { setExecuting(false); }
      }} />
    <button disabled={executing} onClick={onDismiss}>Close</button>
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
  const policyScope = ["Hide and Block apply across the catalog wherever the rule matches.", props.policyScopeNote,
    wholeCategories && contentType ? "The current file type is also excluded from the rule." : "", disclosure].filter(Boolean).join(" ");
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
    <small className={multiple ? undefined : "visually-hidden"}>{policyScope}</small>
    <button aria-label={"Hide " + label} disabled={op.busy} onClick={() => op.run(() => apply("hide"))}>Hide{suffix}</button>
    <ConfirmButton label={"Block" + suffix} ariaLabel={"Block " + label} target={JSON.stringify([policyFilters, predicates, policyScope])} disabled={op.busy}
      description={"Block retrieval of files matching " + label + "? " + policyScope} onConfirm={() => apply("block")} />
    <button aria-label={"Delete " + label} disabled={op.busy} onClick={() => setPlanning(true)}>Delete{suffix}…</button>
    {planning && <DeleteCategoryDialog {...props} predicates={constrained(extra)} disclosure={disclosure} onDismiss={() => setPlanning(false)} />}
    {op.error && <span role="alert">{op.error}</span>}
  </div>;
}

interface FacetProps {
  client: ApiClient; query: BrowseQuery; onQueryChange: (query: BrowseQuery) => void;
  onRefresh: () => void; onUndoNotice?: (notice: UndoNotice) => void;
  onStatus?: (message: string) => void; snapshot?: string;
}

export function CategoryFacetsPanel(props: FacetProps) {
  const [open, setOpen] = useState(false);
  const [dimension, setDimension] = useState<FacetDimension>("content_type");
  const [revision, refresh] = useState(0);
  const undo = useUndoNotice();
  const currentType = props.query.ast.content_type;
  useEffect(() => {
    setDimension(old => mediaKeys.includes(old) && !mediaGroupsFor(currentType).includes(old as MediaGroupKey) ? "content_type" : old);
  }, [currentType]);
  const contentType = dimension === "content_type" ? null : props.query.ast.content_type;
  const request = JSON.stringify({ ...groupedFilter(props.query, contentType), dimensions: [dimension] });
  return <section className="category-panel panel" aria-label="Categories">
    <button className="pill" aria-expanded={open} onClick={() => setOpen(!open)}>Categories</button>
    {open && <>
      <div className="facet-dimensions" role="group" aria-label="Category dimension">{Object.entries(dimensions).filter(([key]) => !mediaKeys.includes(key) ||
        mediaGroupsFor(props.query.ast.content_type).includes(key as MediaGroupKey)).map(([key, text]) =>
        <button key={key} aria-pressed={key === dimension} onClick={() => setDimension(key as FacetDimension)}>{text}</button>)}</div>
      <FacetBuckets key={JSON.stringify([request, props.snapshot, revision])} {...props} dimension={dimension}
        request={request} contentType={contentType} scope={props.query.ast.scope}
        onUndoNotice={props.onUndoNotice ?? undo.onUndoNotice} onRefresh={() => { refresh(n => n + 1); props.onRefresh(); }} />
    </>}{undo.toast}
  </section>;
}

function FacetBuckets(props: FacetProps & CategoryContext & { request: string; dimension: FacetDimension }) {
  const { client, request, dimension, query, onQueryChange } = props;
  const [buckets, setBuckets] = useState<FacetBucketDto[]>();
  const [limitToFilters, setLimitToFilters] = useState(false);
  const [checked, setChecked] = useState<FacetBucketDto[]>([]);
  const [error, setError] = useState("");
  const [attempt, retry] = useState(0);
  useEffect(() => {
    let active = true;
    setError("");
    const read = async () => {
      let result = await client.queryFacets(JSON.parse(request));
      // Each request waits on the server until the counts are ready or ten seconds have passed.
      while (active && result.pending) result = await client.queryFacets(JSON.parse(request));
      return result;
    };
    read().then(result => {
      if (active) setBuckets((result.facets.find(group => group.dimension === dimension)?.buckets ?? [])
        .map(bucket => ({ ...bucket, label: bucketLabel(dimension, bucket) })));
    }).catch(err => { if (active) setError(errorText(err, "Could not load categories.")); });
    return () => { active = false; };
  }, [client, request, dimension, attempt]);
  function filter(rows: FacetBucketDto[], multiple = false) {
    const predicates = rows.flatMap(row => row.predicate ? [row.predicate] : []);
    const branch: MemberExpr = multiple ? { node: "or", value: predicates } : predicates[0];
    const types = contentTypes.filter(type => rows.some(row => row.value === type));
    const content_type = dimension === "content_type" && types.length && !types.includes(query.ast.content_type)
      ? types[0] : query.ast.content_type;
    onQueryChange({ ...query, ast: { ...query.ast, content_type },
      branch: (!multiple || limitToFilters) && query.branch ? { node: "and", value: [query.branch, branch] } : branch });
  }
  return <>
    {error ? <p role="alert">{error} <button onClick={() => retry(n => n + 1)}>Retry</button></p>
      : !buckets ? <p role="status">Loading categories…</p> : !buckets.length && <p>No matching categories.</p>}
    {!!checked.length && <div className="category-bar" role="group" aria-label="Selected categories">
      {(query.branch || query.ast.member_selector || query.ast.hide_known_incomplete || props.contentType) &&
        <label><input type="checkbox" checked={limitToFilters} onChange={e => setLimitToFilters(e.target.checked)} />
          Limit selected actions to current file filters</label>}
      <strong>{checked.length} selected</strong>{(dimension !== "content_type" || checked.length === 1) &&
        <button title={limitToFilters ? "Narrow the current branch" : "Replace the current branch with the selected categories"} onClick={() => filter(checked, true)}>Filter selected</button>}
      <CategoryActions {...props} multiple limitToFilters={limitToFilters} predicates={checked.map(b => b.predicate!)} label={checked.map(b => b.label).join(", ")} />
    </div>}
    {!!buckets?.length && <p className="muted facet-note">Hide and Block apply to your whole catalog, also to files that arrive later. Delete removes the files that match now.</p>}
    <ul className="facet-list">{buckets?.map(bucket => <li key={JSON.stringify(bucket.value)}>
      {bucket.predicate && <input type="checkbox" aria-label={"Select " + bucket.label} checked={checked.includes(bucket)}
        onChange={e => setChecked(e.target.checked ? [...checked, bucket] : checked.filter(b => b !== bucket))} />}
      {bucket.predicate ? <button className="link-button" onClick={() => filter([bucket])}>{bucket.label}</button> : <span>{bucket.label}</span>}
      <span className="item-count">{bucket.file_count.toLocaleString()} files</span>
      {bucket.total_known_bytes > 0 && <span>{formatBytes(bucket.total_known_bytes)}</span>}
      {bucket.predicate && <CategoryActions {...props} predicates={[bucket.predicate]} label={bucket.label} />}
    </li>)}</ul>
  </>;
}
