import { useState } from "react";
import type { ApiClient } from "../api";
import { MAX_NEW_COUNT, type BookmarkDto, type ContentType, type DecimalId, type Presentation, type QueryAst, type ThreadLevelSpec, type VirtualScopeDto } from "../contracts";
import { ConfirmButton } from "./ConfirmButton";
import { useOperation } from "./FileDetails";
import { inventoryResponse, ReadStatus, useResource } from "./WorkspacePanels";
import { readSavedQuery } from "./queryValidation";
import { groupExpr } from "./itemMenus";
import { describeSearch, type BrowseQuery } from "./BrowseQueryControls";
import { filteredAst, watchInput, WatchesPanel } from "./WatchesPanel";
import { humanizeKey } from "./ThemesSettings";
import { VIEW_LABELS } from "./views";
import { off } from "./tip";

type SaveKind = "search" | "collection" | "watch";
const SAVE_KINDS: Record<SaveKind, string> = {
  search: "Opens this search again, in the same view.",
  collection: "Opens this search again and counts what is new since you last looked.",
  watch: "Lists new files that match in the review inbox. It downloads nothing.",
};

function newText({ new_since_reviewed_count: count }: VirtualScopeDto): string {
  if (count === null) return "New files could not be counted";
  return count > MAX_NEW_COUNT ? `More than ${MAX_NEW_COUNT.toLocaleString()} new since you last looked`
    : count ? count.toLocaleString() + " new since you last looked" : "Nothing new";
}

export function SavedViewsPanel({ client, query, presentation, threadLevels, onLoad, onLoadNewTab, onJump, onJumpNewTab, watchRevision = 0, onWatchesChanged = () => {}, onOpenFile, onStatus = () => {} }: {
  watchRevision?: number;
  onWatchesChanged?: () => void;
  onOpenFile?: (id: DecimalId) => void;
  onStatus?: (message: string) => void;
  client: ApiClient; query: BrowseQuery; presentation: Presentation;
  threadLevels?: ThreadLevelSpec[];
  onThreadLevelsChange?: (levels: ThreadLevelSpec[]) => void;
  contentTypeCounts?: Partial<Record<ContentType, number>>;
  /** A collection keeps no view of its own. */
  onLoad: (ast: QueryAst, presentation: Presentation | undefined, threadConfig?: string | ThreadLevelSpec[] | null, phrase?: string) => void;
  onLoadNewTab?: (ast: QueryAst, presentation: Presentation | undefined, threadConfig?: string | ThreadLevelSpec[] | null, phrase?: string) => void;
  onJump: (bookmark: BookmarkDto) => void;
  onJumpNewTab?: (bookmark: BookmarkDto) => void;
}) {
  const searches = useResource(() => inventoryResponse(client.listSavedSearches(), "searches"));
  const bookmarks = useResource(() => inventoryResponse(client.listBookmarks(), "bookmarks"));
  const scopes = useResource(() => inventoryResponse(client.listVirtualScopes(), "scopes"));
  const [name, setName] = useState("");
  const [kind, setKind] = useState<SaveKind>("search");
  const [existing, setExisting] = useState(false);
  const [editing, setEditing] = useState<BookmarkDto | null>(null);
  const [status, setStatus] = useState("");
  const op = useOperation();
  const watching = typeof client.listWatches === "function";

  const title = name.trim();
  const existingSearch = kind === "search" ? searches.data?.searches.find(s => s.name === title) : undefined;
  const existingScope = kind === "collection" ? scopes.data?.scopes.find(s => s.name === title) : undefined;
  const existingId = existingSearch?.search_id ?? existingScope?.scope_id;
  const unnamed = query.within?.some(group => !groupExpr(group));
  const blocked = kind === "watch" && query.ast.set_gate ? "Remove the set filter from the search first. A watch checks single files."
    : kind !== "search" && unnamed ? `Remove the chosen group from the search first. A ${kind} cannot look for it.` : "";
  const saveDisabled = op.busy || !title || !!blocked || (kind === "search" ? !searches.data : kind === "collection" && !scopes.data);
  const saveWhy = blocked || !title && "Enter a name first";

  function load(json: string, phrase?: string | null, layout?: string, threadConfig?: string | null, inNewTab = false) {
    const handler = inNewTab && onLoadNewTab ? onLoadNewTab : onLoad;
    void op.run(async () => handler(readSavedQuery(json), layout === undefined || Object.hasOwn(VIEW_LABELS, layout) ? layout as Presentation | undefined : "grid", threadConfig ?? null, phrase ?? ""));
  }
  function save() {
    return op.run(async () => {
      if (kind === "watch") await client.createWatch(watchInput(query, title, existing));
      else if (kind === "collection") await client.createVirtualScope(title, filteredAst(query), query.phrase);
      else await client.createSavedSearch(title, filteredAst(query), presentation, threadLevels?.length ? JSON.stringify(threadLevels) : null, query.phrase);
      setName("");
      setStatus(`Saved ${title}.`);
      if (kind === "watch") onWatchesChanged();
      else await (kind === "collection" ? scopes : searches).refresh();
    });
  }
  return <div className="saved-views">
    <section className="panel" aria-labelledby="save-search-heading"><h2 id="save-search-heading">Save the current search</h2>
      <p className="panel-lead">{describeSearch(query)}</p>
      <form onSubmit={e => { e.preventDefault(); if (!saveDisabled && existingId === undefined) void save(); }}>
        <div className="field-row">
          <label>Name<input disabled={op.busy} value={name} onChange={e => setName(e.target.value)} /></label>
          <label>Save as<select disabled={op.busy} value={kind} onChange={e => setKind(e.target.value as SaveKind)}>
            <option value="search">Saved search</option><option value="collection">Collection</option>{watching && <option value="watch">Watch</option>}</select></label>
          {existingId !== undefined ? <ConfirmButton variant="default" label="Replace" target={kind + existingId} disabled={saveDisabled} why={saveWhy}
            description={`Replace “${title}” with the current search?`} onConfirm={save} />
            : <button type="submit" className="primary-btn" disabled={saveDisabled} {...off(saveWhy)}>Save</button>}
          <small>{blocked || SAVE_KINDS[kind]}{kind === "search" && unnamed && " This leaves out the chosen group."}</small>
        </div>
        {kind === "watch" && <label className="check-row"><input type="checkbox" checked={existing} onChange={e => setExisting(e.target.checked)} />Also list files that match now</label>}
      </form>
      {op.error && <p role="alert">{op.error}</p>}
      <p role="status" className="saved-status">{status}</p></section>
    <div className="section-columns"><div className="panel-column">
    <section className="panel"><h2>Saved searches</h2>
      <ReadStatus {...searches} retry={searches.refresh} loading={!searches.data && !searches.error} />
      {searches.data?.searches.length === 0 && <p className="empty-note">No saved searches yet.</p>}
      <ul className="member-list">{searches.data?.searches.map(s => <li key={s.search_id} className="inventory-row">
        <div className="grow"><strong>{s.name}</strong><small>{humanizeKey(s.presentation)} view</small></div>
        <div className="row-actions"><button type="button" disabled={op.busy} aria-label={`Open saved search ${s.name}`} onClick={() => load(s.query_ast_json, s.search_phrase, s.presentation, s.thread_config_json)}>Open</button>
        {onLoadNewTab && <button type="button" className="quiet-btn" disabled={op.busy} aria-label={`Open saved search ${s.name} in new tab`} onClick={() => load(s.query_ast_json, s.search_phrase, s.presentation, s.thread_config_json, true)}>New tab</button>}
        <ConfirmButton variant="quiet" ariaLabel={`Delete saved search ${s.name}`} label="Delete" target={String(s.search_id)}
          disabled={op.busy} description={`Delete the saved search “${s.name}”?`}
          onConfirm={() => op.run(async () => { await client.deleteSavedSearch(s.search_id); await searches.refresh(); })} /></div>
      </li>)}</ul></section>
    <section className="panel"><h2>Collections</h2>
      <ReadStatus {...scopes} retry={scopes.refresh} loading={!scopes.data && !scopes.error} />
      {scopes.data?.scopes.length === 0 && <p className="empty-note">No collections yet. A collection counts what is new since you last looked.</p>}
      <ul className="member-list">{scopes.data?.scopes.map(s => <li key={s.scope_id} className="inventory-row">
        <div className="grow"><strong>{s.name}</strong><small>{newText(s)}</small></div>
        <div className="row-actions"><button type="button" disabled={op.busy} aria-label={`Open collection ${s.name}`} onClick={() => load(s.query_ast_json, s.search_phrase)}>Open</button>
        {onLoadNewTab && <button type="button" className="quiet-btn" disabled={op.busy} aria-label={`Open collection ${s.name} in new tab`} onClick={() => load(s.query_ast_json, s.search_phrase, undefined, null, true)}>New tab</button>}
        {!!s.new_since_reviewed_count && <button type="button" className="quiet-btn" aria-label={`Mark ${s.name} reviewed`} disabled={op.busy} onClick={() => op.run(async () => {
          await client.markVirtualScopeReviewed(s.scope_id, s.counted_revision); await scopes.refresh();
        })}>Mark reviewed</button>}
        {typeof client.deleteVirtualScope === "function" && <ConfirmButton variant="quiet" ariaLabel={`Delete collection ${s.name}`} label="Delete"
          target={String(s.scope_id)} description={`Delete the collection “${s.name}”? Files are not affected.`}
          disabled={op.busy} onConfirm={() => op.run(async () => {
            await client.deleteVirtualScope(s.scope_id);
            setStatus(`Deleted ${s.name}.`);
            await scopes.refresh();
          })} />}</div>
      </li>)}</ul></section>
    <section className="panel"><h2>Bookmarks</h2>
      <ReadStatus {...bookmarks} retry={bookmarks.refresh} loading={!bookmarks.data && !bookmarks.error} />
      {bookmarks.data?.bookmarks.length === 0 && <p className="empty-note">No bookmarks yet. Open a file or a set and choose Bookmark.</p>}
      <ul className="member-list">{bookmarks.data?.bookmarks.map(b => <li key={b.bookmark_id} className="inventory-row">
        <div className="grow"><strong>{b.label}</strong><small>{b.target_kind === "set" ? "Set" : "File"}{b.note && " · " + b.note}</small></div>
        {editing?.bookmark_id !== b.bookmark_id && <div className="row-actions"><button type="button" disabled={op.busy} aria-label={`Open bookmark ${b.label}`} onClick={() => onJump(b)}>Open</button>
        {onJumpNewTab && b.target_kind === "set" && <button type="button" className="quiet-btn" disabled={op.busy} aria-label={`Open bookmark ${b.label} in new tab`} onClick={() => onJumpNewTab(b)}>New tab</button>}
        <button type="button" className="quiet-btn" disabled={op.busy} aria-label={`Edit bookmark ${b.label}`} onClick={() => setEditing(b)}>Edit</button>
        <ConfirmButton variant="quiet" ariaLabel={`Delete bookmark ${b.label}`} label="Delete" target={String(b.bookmark_id)}
          disabled={op.busy} description={`Delete the bookmark “${b.label}”${b.note ? " and its note" : ""}? The ${b.target_kind} stays.`}
          onConfirm={() => op.run(async () => { await client.deleteBookmark(b.bookmark_id); await bookmarks.refresh(); })} /></div>}
        {editing?.bookmark_id === b.bookmark_id && <form className="field-row row-form" onSubmit={e => {
          e.preventDefault();
          void op.run(async () => {
            await client.createBookmark({ target_kind: b.target_kind, target_id: b.target_id, label: editing.label.trim(), note: editing.note?.trim() || undefined });
            setEditing(null);
            await bookmarks.refresh();
          });
        }}>
          <label>Name<input autoFocus value={editing.label} onChange={e => setEditing({ ...editing, label: e.target.value })} /></label>
          <label>Note<input value={editing.note ?? ""} onChange={e => setEditing({ ...editing, note: e.target.value })} /></label>
          <button type="submit" className="primary-btn" disabled={op.busy || !editing.label.trim()} {...off(!editing.label.trim() && "Enter a name first")}>Save</button>
          <button type="button" onClick={() => setEditing(null)}>Cancel</button></form>}
      </li>)}</ul></section></div>
    <div className="panel-column">
    <WatchesPanel client={client} query={query} revision={watchRevision} onChanged={onWatchesChanged}
      onOpenFile={id => onOpenFile?.(id)} onStatus={onStatus} /></div></div></div>;
}
