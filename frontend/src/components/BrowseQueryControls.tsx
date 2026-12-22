import { useId, useState } from "react";
import { ImageIcon, VideoIcon, ArchiveIcon, FileIcon, GridIcon, ListIcon, GalleryIcon, ThreadedIcon, FilterIcon, LayersIcon,
  UserIcon, TagIcon, CalendarIcon, DatabaseIcon, ShieldIcon, ChevronDownIcon, PanelRightIcon, BookmarkIcon, CloseIcon, SortIcon, SlidersIcon } from "./Icons";
import { type AttributeKey, type ContentType, type HierarchyGroup, type MemberExpr,
  type NewsgroupDto, type Presentation, type QueryAst, type SetGateExpr, type SortKey } from "../contracts";
import { AUDIO_CODECS, formatMediaValue, isMediaAttribute, MEDIA_LABELS, mediaFieldsFor, VIDEO_CODECS } from "./mediaFields";
import { ignoreKey } from "./interaction";
import { normalizePredicateText } from "./queryValidation";

export interface BrowseQuery {
  ast: QueryAst;
  phrase: string;
  branch: MemberExpr | null;
}
export function clearBrowseFilters(query: BrowseQuery): BrowseQuery {
  return { phrase: "", branch: null, ast: { ...query.ast, scope: { scope: "followed_groups" },
    member_selector: null, set_gate: null, hide_known_incomplete: false, include_singletons_in_sets: true } };
}

export const contentTypes: readonly ContentType[] = ["photos", "videos", "archives", "unidentified"];
const filterFields = ["filename", "sender", "extension", "subject"] as const;
const sortLabels: Partial<Record<AttributeKey, string>> = { post_date_utc: "Date", filename: "Filename", size_bytes: "Size", sender: "Sender" };
const directionLabels: Partial<Record<AttributeKey, [string, string]>> = {
  post_date_utc: ["Oldest", "Newest"], filename: ["A–Z", "Z–A"], size_bytes: ["Smallest", "Largest"], sender: ["A–Z", "Z–A"],
};
export const titleCase = (word: string) => word.charAt(0).toUpperCase() + word.slice(1);
const CONTENT_ICONS = { photos: ImageIcon, videos: VideoIcon, archives: ArchiveIcon, unidentified: FileIcon };
export function ContentTabs({ value, onChange, counts }: {
  value: ContentType; onChange: (value: ContentType) => void; counts?: Partial<Record<ContentType, number>>;
}) {
  return <div className="tablist content-tabs" role="tablist" aria-label="Content type">
    {contentTypes.map((type, i) => { const Icon = CONTENT_ICONS[type];
      return <button type="button" role="tab" key={type} id={"tab-" + type}
      aria-selected={type === value} aria-controls="browse-content-panel" tabIndex={type === value ? 0 : -1}
      onClick={() => onChange(type)} onKeyDown={e => {
        if (ignoreKey(e.nativeEvent) || e.ctrlKey || e.altKey || e.shiftKey) return;
        const step = { ArrowRight: i + 1, ArrowLeft: i - 1, Home: 0, End: contentTypes.length - 1 }[e.key];
        if (step === undefined) return;
        e.preventDefault();
        const next = contentTypes[(step + contentTypes.length) % contentTypes.length];
        onChange(next); document.getElementById("tab-" + next)?.focus();
      }}><Icon size={18} />{titleCase(type)}{counts?.[type] !== undefined &&
        <span className="tab-count item-count">({counts[type].toLocaleString()})</span>}</button>; })}
  </div>;
}

const fieldLabels: Partial<Record<AttributeKey, string>> = { post_date_utc: "Posted", size_bytes: "Size", completeness: "Completeness", ...MEDIA_LABELS };
function describe(expr: MemberExpr): string {
  if (expr.node === "leaf") {
    const p = expr.value;
    if (isMediaAttribute(p.field)) {
      const words = { eq: "is", contains: "contains", gte_i64: "at least", lte_i64: "at most", is_unknown: "not read yet",
        is_not_applicable: "does not apply", has_conflict: "in conflict", none_in_collection: "not in" }[p.op];
      return [MEDIA_LABELS[p.field], words, "value" in p ? formatMediaValue(p.field, p.value) : ""].join(" ").trim();
    }
    return [fieldLabels[p.field] ?? titleCase(p.field), p.op.replaceAll("_", " ").replace(" i64", ""), "value" in p ? p.value : ""].join(" ").trim();
  }
  if (expr.node === "not") return "Not (" + describe(expr.value) + ")";
  return expr.value.map(describe).join(" " + expr.node.toUpperCase() + " ");
}

function describeSetGate(gate: SetGateExpr): string {
  switch (gate.node) {
    case "set_tag_eq": return "Set tag is " + gate.value;
    case "any_member": return "Any member matches " + describe(gate.value);
    case "all_members_non_empty": return "All members match " + describe(gate.value);
    case "none_members": return "No members match " + describe(gate.value);
    case "not": return "Not (" + describeSetGate(gate.value) + ")";
    default: return "(" + gate.value.map(describeSetGate).join(" " + gate.node.toUpperCase() + " ") + ")";
  }
}

function MediaChoice<T extends number | string>({ field, values, value, onChange }: {
  field: AttributeKey; values: readonly T[]; value: number | string; onChange: (value: T | "") => void;
}) {
  const custom = value !== "" && !values.some(v => v === value);
  return <select value={String(value)} onChange={e => onChange(values.find(v => String(v) === e.target.value) ?? "")}>
    <option value="">Any</option>
    {custom && <option value={String(value)}>{formatMediaValue(field, value)}</option>}
    {values.map(v => <option key={v} value={String(v)}>{formatMediaValue(field, v)}</option>)}
  </select>;
}

export interface QueryControlsProps {
  grouping: PageGrouping;
  onGrouping: (grouping: PageGrouping) => void;
  query: BrowseQuery;
  onQueryChange: (query: BrowseQuery) => void;
  groups: readonly NewsgroupDto[];
  hierarchy: readonly HierarchyGroup[];
  presentation: Presentation;
  onPresentationChange: (presentation: Presentation) => void;
  thumbnailSize: number;
  onThumbnailSize: (size: number) => void;
  inspectorOpen: boolean;
  onToggleInspector: () => void;
  onSaveSearch: () => void;
  collapseDuplicates?: boolean;
  /** Absent when duplicate facts are unavailable. */
  onCollapseDuplicates?: (collapse: boolean) => void;
}
export type PageGrouping = "None" | "Sender" | "Subject pattern" | "Date";
const GROUPINGS = [
  { label: "Sender", icon: UserIcon }, { label: "Subject pattern", icon: TagIcon },
  { label: "Sequence", icon: LayersIcon }, { label: "Date", icon: CalendarIcon },
] as const;
const PRESENTATIONS = [
  { id: "grid", label: "Grid view", icon: GridIcon }, { id: "gallery", label: "Gallery view", icon: GalleryIcon },
  { id: "details", label: "Details view", icon: ListIcon }, { id: "threaded", label: "Threaded view", icon: ThreadedIcon },
] as const;

export function QueryControls({ query, onQueryChange, groups, hierarchy, presentation, onPresentationChange,
  thumbnailSize, onThumbnailSize, inspectorOpen, onToggleInspector, onSaveSearch, grouping, onGrouping,
  collapseDuplicates = false, onCollapseDuplicates }: QueryControlsProps) {
  const { ast, phrase, branch } = query;
  const [senderDraft, setSenderDraft] = useState("");
  const senderId = useId();
  const [field, setField] = useState<AttributeKey>("filename");
  const [contains, setContains] = useState("");
  const filterId = useId();
  const sortId = useId();
  const viewId = useId();
  function update(patch: Partial<QueryAst>, resetBranch = false) {
    onQueryChange({ ...query, ast: { ...ast, ...patch }, branch: resetBranch ? null : branch });
  }
  const sort: SortKey = ast.sort_keys[0] ?? { field: "post_date_utc", direction: "desc", null_ordering: "unknown_last" };
  const changeSort = (patch: Partial<SortKey>) => update({ sort_keys: [{ ...sort, ...patch }, ...ast.sort_keys.slice(1)] });
  const selectors = ast.member_selector?.node === "and" ? ast.member_selector.value : ast.member_selector ? [ast.member_selector] : [];
  function setSelectors(parts: MemberExpr[]) {
    update({ member_selector: !parts.length ? null : parts.length === 1 ? parts[0] : { node: "and", value: parts } });
  }
  function quickFilter(field: AttributeKey, op: "eq" | "gte_i64" | "lte_i64", value: number | string) {
    const parts = selectors.filter(s => !(s.node === "leaf" && s.value.field === field && s.value.op === op));
    if (typeof value === "number") parts.push({ node: "leaf", value: { op: op === "lte_i64" ? op : "gte_i64", field, value } });
    else if (value) parts.push({ node: "leaf", value: { op: "eq", field, value } });
    setSelectors(parts);
  }
  function filterValue(field: AttributeKey, op: string) {
    const s = selectors.find(s => s.node === "leaf" && s.value.field === field && s.value.op === op);
    return s?.node === "leaf" && "value" in s.value ? s.value.value : "";
  }
  function choose(label: typeof GROUPINGS[number]["label"]) {
    const pressed = label === "Sequence" ? ast.projection === "sets" : ast.projection === "files" && grouping === label;
    // A pressed choice toggles back to ungrouped files.
    const sets = label === "Sequence" && !pressed;
    onGrouping(pressed || label === "Sequence" ? "None" : label);
    if (ast.projection !== (sets ? "sets" : "files")) update({ projection: sets ? "sets" : "files" }, true);
  }
  const sender = filterValue("sender", "eq");
  const posted = filterValue("post_date_utc", "gte_i64");
  const directions = directionLabels[sort.field] ?? (isMediaAttribute(sort.field) && !sort.field.endsWith("_codec") ? ["Lowest", "Highest"] : ["Ascending", "Descending"]);
  const mediaFields = mediaFieldsFor(ast.content_type);
  const sortName = sortLabels[sort.field] ?? (isMediaAttribute(sort.field) ? MEDIA_LABELS[sort.field] : sort.field);
  const sortText = `${sortName} (${directions[sort.direction === "asc" ? 0 : 1]})`;
  const minimumSize = filterValue("size_bytes", "gte_i64");
  const sizePresets = [10, 100, 1000];
  const listed = new Set(groups.map(group => group.group_id));
  const savedGroups = ast.scope.scope === "virtual_groups" &&
    (ast.scope.value.length !== listed.size || ast.scope.value.some(id => !listed.has(id))) ? ast.scope.value : null;
  const chips = !!(phrase || selectors.length || ast.hide_known_incomplete || branch || ast.set_gate || !ast.include_singletons_in_sets || ast.scope.scope !== "followed_groups");
  return <div className="query-controls">
    <div className="toolbar-row">
      {presentation !== "threaded" && <div className="browse-grouping" role="group" aria-label="Group by"><span className="toolbar-label">Group by:</span>
        <div className="pill-group">{GROUPINGS.map(({ label, icon: Icon }) =>
          <button type="button" className="pill" key={label} aria-pressed={label === "Sequence" ? ast.projection === "sets" : ast.projection === "files" && grouping === label}
            onClick={() => choose(label)}><Icon size={18} />{label}</button>)}</div>
      </div>}
      <div className="toolbar-end">
        <div className="view-toggles" role="group" aria-label="Presentation">{PRESENTATIONS.map(({ id, label, icon: Icon }) =>
          <button type="button" key={id} aria-label={label} title={label} aria-pressed={presentation === id}
            onClick={() => onPresentationChange(id)}><Icon /></button>)}</div>
        {presentation !== "threaded" && <><button type="button" className="icon-button view-options-button" popoverTarget={viewId} aria-label="View options"
          title={`View options · ${titleCase(ast.projection)}`}><SlidersIcon /></button>
        <section popover="auto" id={viewId} className="panel browse-popover" aria-label="View options">
          <h3>View options</h3>
          <div className="popover-field"><span>Show</span>
            <div className="segmented-control" role="group" aria-label="Projection">
              {(["sets", "files"] as const).map(projection => <button type="button" key={projection} aria-pressed={ast.projection === projection}
                onClick={() => { onGrouping("None"); update({ projection }, true); }}>{titleCase(projection)}</button>)}
            </div></div>
          {(presentation === "grid" || presentation === "gallery")
            ? <label className="size-slider">Thumbnail size
              <span><ImageIcon size={16} /><input type="range" min="160" max="340" value={thumbnailSize} aria-valuetext={thumbnailSize + " pixels"}
                onChange={e => onThumbnailSize(e.target.valueAsNumber)} /><ImageIcon size={20} /></span></label>
            : <p className="muted">Thumbnail size applies to Grid and Gallery.</p>}
          {ast.projection === "files" && onCollapseDuplicates && <><label className="check-row"><input type="checkbox" checked={collapseDuplicates}
            onChange={e => onCollapseDuplicates(e.target.checked)} /> Fold identical files on this page</label>
            <p className="muted">Folds the same post, or files with the same verified content. Similar names are never folded.</p></>}
        </section></>}
        <button type="button" className="icon-button" aria-label="Details" aria-keyshortcuts="i" aria-expanded={inspectorOpen}
          title="Details inspector (i)" onClick={onToggleInspector}><PanelRightIcon /></button>
      </div>
    </div>
    <div className="toolbar-row filter-row" role="group" aria-label="Browse controls">
      <button type="button" className="pill pill-menu" popoverTarget={filterId}><FilterIcon size={16} />Filters
        {(selectors.length > 0 || ast.hide_known_incomplete) && <span className="pill-count" aria-hidden="true">{selectors.length + Number(ast.hide_known_incomplete)}</span>}
        <ChevronDownIcon size={16} /></button>
      <section popover="auto" id={filterId} className="panel browse-popover" aria-label="Filters">
        <h3>Filters</h3>
        <form onSubmit={e => {
          e.preventDefault();
          if (contains.trim()) {
            setSelectors([...selectors, { node: "leaf", value: { op: "contains", field, value: normalizePredicateText(field, contains.trim()) } }]);
            setContains("");
          }
        }}>
          <label>Filter Field <select value={field} onChange={e => setField(e.target.value as AttributeKey)}>
            {filterFields.map(f => <option value={f} key={f}>{titleCase(f)}</option>)}</select></label>
          <label>Contains <input value={contains} onChange={e => setContains(e.target.value)} /></label>
          <button type="submit" className="primary-btn" disabled={!contains.trim()}>Apply filter</button>
        </form>
        <label className="check-row"><input type="checkbox" checked={ast.hide_known_incomplete} onChange={e => update({ hide_known_incomplete: e.target.checked })} />
          Hide Known Incomplete</label>
        {presentation !== "threaded" && ast.projection === "sets" && <label className="check-row"><input type="checkbox" checked={ast.include_singletons_in_sets}
          onChange={e => update({ include_singletons_in_sets: e.target.checked })} /> Include singletons</label>}
        {mediaFields.length > 0 && <fieldset className="media-filters"><legend>Read from the file</legend>
          <label>Minimum resolution <MediaChoice field="pixel_count" values={[500_000, 2_000_000, 8_000_000]}
            value={filterValue("pixel_count", "gte_i64")} onChange={v => quickFilter("pixel_count", "gte_i64", v)} /></label>
          {ast.content_type !== "photos" && <>
            <label>Minimum duration <MediaChoice field="duration_ms" values={[60_000, 600_000, 1_200_000, 3_600_000]}
              value={filterValue("duration_ms", "gte_i64")} onChange={v => quickFilter("duration_ms", "gte_i64", v)} /></label>
            <label>Maximum duration <MediaChoice field="duration_ms" values={[60_000, 600_000, 1_200_000, 3_600_000]}
              value={filterValue("duration_ms", "lte_i64")} onChange={v => quickFilter("duration_ms", "lte_i64", v)} /></label>
            <label>Video codec <MediaChoice field="video_codec" values={VIDEO_CODECS}
              value={filterValue("video_codec", "eq")} onChange={v => quickFilter("video_codec", "eq", v)} /></label>
            <label>Audio codec <MediaChoice field="audio_codec" values={AUDIO_CODECS}
              value={filterValue("audio_codec", "eq")} onChange={v => quickFilter("audio_codec", "eq", v)} /></label>
          </>}
          <p className="muted">Only files that were previewed or downloaded have these values. Other files do not match.</p>
        </fieldset>}
      </section>
      <label className="pill pill-select"><LayersIcon size={16} /><span className="visually-hidden">Scope</span><select aria-label="Scope" value={savedGroups ? "saved_groups" : ast.scope.scope} onChange={e => {
        const mode = e.target.value;
        if (mode === "group" && groups.length) update({ scope: { scope: "group", value: groups[0].group_id } }, true);
        else if (mode === "virtual_groups") update({ scope: { scope: "virtual_groups", value: groups.map(g => g.group_id) } }, true);
        else update({ scope: { scope: "followed_groups" } }, true);
      }}>
        {savedGroups && <option value="saved_groups">Saved groups ({savedGroups.map(id => groups.find(g => g.group_id === id)?.group_name ?? "#" + id).join(", ") || "none"})</option>}
        <option value="followed_groups">Followed groups</option>
        <option disabled={!groups.length} value="group">Single group</option>
        <option disabled={!groups.length} value="virtual_groups">All listed groups</option>
        {ast.scope.scope === "set" && <option value="set">Set {ast.scope.value}</option>}
      </select><ChevronDownIcon size={16} /></label>
      {ast.scope.scope === "group" && <label className="pill pill-select"><span className="visually-hidden">Group</span><select aria-label="Group" value={ast.scope.value}
        onChange={e => update({ scope: { scope: "group", value: e.target.value } }, true)}>
        {groups.map(g => <option value={g.group_id} key={g.group_id}>{g.group_name}</option>)}
      </select><ChevronDownIcon size={16} /></label>}
      {!groups.length && <small className="muted">Group scopes require a listed newsgroup.</small>}
      <button type="button" className="pill pill-menu" popoverTarget={senderId} data-active={!!sender || undefined}><UserIcon size={16} />{sender ? `Sender: ${sender}` : "Any sender"}<ChevronDownIcon size={16} /></button>
      <form popover="auto" id={senderId} className="panel browse-popover" onSubmit={e => { e.preventDefault(); quickFilter("sender","eq",senderDraft.trim()); e.currentTarget.hidePopover?.(); }}>
        <label>Sender name<input value={senderDraft} onChange={e => setSenderDraft(e.target.value)} list={senderId + "-names"} /></label>
        <datalist id={senderId + "-names"}>{hierarchy.find(h => h.key === "sender")?.buckets.map(b => b.value && <option key={b.value} value={b.value}/>)}</datalist>
        <button type="submit" className="primary-btn">Apply sender</button></form>
      <label className="pill pill-select" data-active={posted !== "" || undefined}><CalendarIcon size={16} /><select aria-label="Posted within" value={posted ? "applied" : ""}
        onChange={e => quickFilter("post_date_utc","gte_i64",e.target.value ? Math.floor(Date.now()/1000) - Number(e.target.value)*86400 : "")}>
        <option value="">Any age</option>{posted !== "" && <option disabled value="applied">Since {new Date(Number(posted)*1000).toLocaleDateString()}</option>}
        {[1,7,30,90].map(d => <option key={d} value={d}>Last {d} days</option>)}</select><ChevronDownIcon size={16} /></label>
      <label className="pill pill-select" data-active={minimumSize !== "" || undefined}><DatabaseIcon size={16} /><select aria-label="Minimum file size" value={minimumSize} onChange={e => quickFilter("size_bytes","gte_i64",e.target.value ? Number(e.target.value) : "")}>
        <option value="">Any size</option>{minimumSize !== "" && !sizePresets.some(mb => mb * 1000000 === minimumSize) &&
          <option value={minimumSize}>At least {minimumSize.toLocaleString()} bytes</option>}{sizePresets.map(mb => <option key={mb} value={mb*1000000}>At least {mb} MB</option>)}</select><ChevronDownIcon size={16} /></label>
      <label className="pill pill-select" data-active={filterValue("completeness","eq") !== "" || undefined}><ShieldIcon size={16} /><select aria-label="File completeness" value={filterValue("completeness","eq")} onChange={e => quickFilter("completeness","eq",e.target.value)}>
        <option value="">Any completeness</option><option value="structurally_complete">Structurally complete</option><option value="known_incomplete">Known incomplete</option><option value="unknown">Unknown completeness</option></select><ChevronDownIcon size={16} /></label>
      <div className="toolbar-end">
        <span className="toolbar-label">Sort:</span>
        <button type="button" className="pill pill-menu" popoverTarget={sortId} aria-label={`Sort by ${sortName}, ${sort.direction === "asc" ? "ascending" : "descending"}`}>
          <SortIcon size={16} />{sortText}<ChevronDownIcon size={16} /></button>
        <div popover="auto" id={sortId} className="panel browse-popover" aria-label="Sort options">
          <label>Sort <select value={sort.field} onChange={e => changeSort({ field: e.target.value as AttributeKey })}>
            {Object.entries(sortLabels).map(([k, v]) => <option key={k} value={k}>{v}</option>)}
            {mediaFields.length > 0 && <optgroup label="Read from the file">{mediaFields.map(k => <option key={k} value={k}>{MEDIA_LABELS[k]}</option>)}</optgroup>}
            {!Object.hasOwn(sortLabels, sort.field) && !mediaFields.some(k => k === sort.field) && <option value={sort.field}>{sortName}</option>}
          </select></label>
          <div className="segmented-control" role="group" aria-label="Sort direction">
            {(["desc", "asc"] as const).map(direction => <button type="button" key={direction} aria-pressed={sort.direction === direction}
              onClick={() => changeSort({ direction })}>{direction === "asc" ? "Ascending" : "Descending"}</button>)}</div>
          <label>Unknown values <select value={sort.null_ordering}
            onChange={e => changeSort({ null_ordering: e.target.value as SortKey["null_ordering"] })}>
            <option value="unknown_last">Last</option><option value="unknown_first">First</option>
          </select></label></div>
        <button type="button" className="pill" onClick={onSaveSearch}><BookmarkIcon size={16} />Save search…</button>
      </div>
    </div>
    {chips && <div className="filter-chips" aria-label="Applied filters" role="group">
      {phrase && <button className="chip" aria-label={"Remove search " + phrase} onClick={() => onQueryChange({ ...query, phrase: "" })}>“{phrase}” <CloseIcon size={16} /></button>}
      {selectors.map((s, i) => <button className="chip" key={i} aria-label={"Remove " + describe(s)}
        onClick={() => setSelectors(selectors.filter((_, j) => i !== j))}>{describe(s)} <CloseIcon size={16} /></button>)}
      {ast.hide_known_incomplete && <button className="chip" onClick={() => update({ hide_known_incomplete: false })}>Remove Hide Known Incomplete <CloseIcon size={16} /></button>}
      {ast.set_gate && <button className="chip" onClick={() => update({ set_gate: null })} aria-label={"Remove set filter: " + describeSetGate(ast.set_gate)}>{describeSetGate(ast.set_gate)} <CloseIcon size={16} /></button>}
      {!ast.include_singletons_in_sets && <button className="chip" onClick={() => update({ include_singletons_in_sets: true })}>Remove singleton exclusion <CloseIcon size={16} /></button>}
      {branch && <button className="chip" onClick={() => onQueryChange({ ...query, branch: null })}>Clear Branch · {describe(branch)} <CloseIcon size={16} /></button>}
      <button type="button" className="link-button" onClick={() => onQueryChange(clearBrowseFilters(query))}>Clear all</button>
    </div>}
  </div>;
}
