import { useState } from "react";
import type { ApiClient } from "../api";
import type { BookmarkDto, ContentType, DecimalId, Presentation, QueryAst, ThreadLevelSpec } from "../contracts";
import { ConfirmButton } from "./ConfirmButton";
import { useOperation } from "./FileDetails";
import { inventoryResponse, ReadStatus, useResource } from "./WorkspacePanels";
import { decimalId, readSavedQuery } from "./queryValidation";
import type { BrowseQuery } from "./BrowseQueryControls";
import { WatchesPanel } from "./WatchesPanel";
import { humanizeKey } from "./ThemesSettings";

export function SavedViewsPanel({ client, query, presentation, threadLevels, onLoad, onJump, watchRevision = 0, onWatchesChanged = () => {}, onOpenFile, onStatus = () => {} }: {
  watchRevision?: number;
  onWatchesChanged?: () => void;
  onOpenFile?: (id: DecimalId) => void;
  onStatus?: (message: string) => void;
  client: ApiClient; query: BrowseQuery; presentation: Presentation;
  threadLevels?: ThreadLevelSpec[];
  onThreadLevelsChange?: (levels: ThreadLevelSpec[]) => void;
  contentTypeCounts?: Partial<Record<ContentType, number>>;
  onLoad: (ast: QueryAst, presentation: Presentation, threadConfig?: string | ThreadLevelSpec[] | null) => void;
  onJump: (bookmark: BookmarkDto) => void;
}) {
  const searches = useResource(() => inventoryResponse(client.listSavedSearches(), "searches"));
  const bookmarks = useResource(() => inventoryResponse(client.listBookmarks(), "bookmarks"));
  const scopes = useResource(() => inventoryResponse(client.listVirtualScopes(), "scopes"));
  const [name, setName] = useState("");
  const [scopeName, setScopeName] = useState("");
  const [targetKind, setTargetKind] = useState<"file" | "set">("file");
  const [targetId, setTargetId] = useState("");
  const [bookmarkLabel, setBookmarkLabel] = useState("");
  const [note, setNote] = useState("");
  const [status, setStatus] = useState("");
  const op = useOperation();

  const searchName = name.trim();
  const scopeTitle = scopeName.trim();
  const bookmarkId = targetId.trim().replace(/^0+(?=\d)/, "");
  const label = bookmarkLabel.trim();
  const existingSearch = searches.data?.searches.find(s => s.name === searchName);
  const existingScope = scopes.data?.scopes.find(s => s.name === scopeTitle);
  const existingBookmark = bookmarks.data?.bookmarks.find(b => b.target_kind === targetKind && String(b.target_id) === bookmarkId);
  const searchDisabled = op.busy || !searchName || !searches.data;
  const scopeDisabled = op.busy || !scopeTitle || !scopes.data;
  const bookmarkDisabled = op.busy || !decimalId(bookmarkId) || !label || !bookmarks.data;

  function load(json: string, layout: string, threadConfig?: string | null) {
    void op.run(async () => onLoad(readSavedQuery(json), ["grid", "details", "threaded", "gallery"].includes(layout) ? layout as Presentation : "grid", threadConfig ?? null));
  }
  function saveSearch() {
    return op.run(async () => {
      await client.createSavedSearch(searchName, query.ast, presentation, threadLevels?.length ? JSON.stringify(threadLevels) : null);
      setName("");
      await searches.refresh();
    });
  }
  function saveBookmark() {
    return op.run(async () => {
      await client.createBookmark({ target_kind: targetKind, target_id: bookmarkId, label, note: note.trim() || undefined });
      setTargetId("");
      setBookmarkLabel("");
      setNote("");
      await bookmarks.refresh();
    });
  }
  function saveScope() {
    return op.run(async () => {
      await client.createVirtualScope(scopeTitle, query.ast);
      setScopeName("");
      await scopes.refresh();
    });
  }
  return <div className="section-columns">
    {op.error && <p role="alert" className="section-wide">{op.error}</p>}
    {status && <p role="status" className="section-wide">{status}</p>}
    {(query.phrase || query.branch) && <p className="section-wide">Saved searches and virtual scopes omit the active
      {" "}{[query.phrase && "search phrase", query.branch && "hierarchy branch"].filter(Boolean).join(" and ")}.</p>}
    <section className="panel"><h2>Saved Searches</h2>
      <form className="field-row" onSubmit={e => {
        e.preventDefault();
        if (!searchDisabled && !existingSearch) void saveSearch();
      }}>
        <label>Saved search name <input disabled={op.busy} value={name} onChange={e => setName(e.target.value)} /></label>
        {existingSearch ? <ConfirmButton label="Replace Search" target={String(existingSearch.search_id)} disabled={searchDisabled}
          description={`Replace the saved search "${existingSearch.name}" with the current search?`} onConfirm={saveSearch} />
          : <button type="submit" disabled={searchDisabled}>Save Current Search</button>}
      </form>
      <ReadStatus {...searches} retry={searches.refresh} loading={!searches.data && !searches.error} />
      {searches.data?.searches.length === 0 && <p className="empty-note">No saved searches.</p>}
      <ul className="member-list">{searches.data?.searches.map(s => <li key={s.search_id} className="inventory-row">
        <div className="grow"><strong>{s.name}</strong><small> {humanizeKey(s.presentation)} view</small></div>
        <div className="row-actions"><button disabled={op.busy} aria-label={`Load saved search ${s.name}`} onClick={() => load(s.query_ast_json, s.presentation, s.thread_config_json)}>Load</button>
        <ConfirmButton ariaLabel={`Delete saved search ${s.name}`} label="Delete" confirmLabel="Delete Saved Search" target={String(s.search_id)}
          disabled={op.busy} description={`Delete saved search "${s.name}" (#${s.search_id})?`}
          onConfirm={() => op.run(async () => { await client.deleteSavedSearch(s.search_id); await searches.refresh(); })} /></div>
      </li>)}</ul></section>
    <section className="panel"><h2>Bookmarks</h2>
      <details><summary>Add bookmark</summary><form onSubmit={e => {
        e.preventDefault();
        if (!bookmarkDisabled && !existingBookmark) void saveBookmark();
      }}><fieldset className="provider-fields" disabled={op.busy}>
        <label>Target<select value={targetKind} onChange={e => setTargetKind(e.target.value as "file" | "set")}>
          <option value="file">File</option><option value="set">Set</option></select></label>
        <label>Target ID<input inputMode="numeric" value={targetId} onChange={e => setTargetId(e.target.value)}/></label>
        <label>Label<input value={bookmarkLabel} onChange={e => setBookmarkLabel(e.target.value)}/></label>
        <label>Note (optional)<textarea value={note} onChange={e => setNote(e.target.value)}/></label>
        {existingBookmark ? <ConfirmButton label="Update Bookmark" target={JSON.stringify([existingBookmark.bookmark_id, label, note.trim()])}
          disabled={bookmarkDisabled} description={`Update the label and note for "${existingBookmark.label}" (${targetKind} #${bookmarkId})?`}
          onConfirm={saveBookmark} /> : <button type="submit" disabled={bookmarkDisabled}>Save Bookmark</button>}
      </fieldset></form></details>
      <ReadStatus {...bookmarks} retry={bookmarks.refresh} loading={!bookmarks.data && !bookmarks.error} />
      {bookmarks.data?.bookmarks.length === 0 && <p className="empty-note">No bookmarks.</p>}
      <ul className="member-list">{bookmarks.data?.bookmarks.map(b => <li key={b.bookmark_id} className="inventory-row">
        <span className="badge">{b.target_kind}</span><div className="grow"><strong>{b.label}</strong>{b.note && <p>{b.note}</p>}</div>
        <div className="row-actions"><button disabled={op.busy} aria-label={`Jump to bookmark ${b.label}`} onClick={() => onJump(b)}>Jump</button>
        <ConfirmButton ariaLabel={`Delete bookmark ${b.label}`} label="Delete" confirmLabel="Remove Bookmark" target={String(b.bookmark_id)}
          disabled={op.busy} description={`Remove "${b.label}" for ${b.target_kind} ${b.target_id}?${b.note ? ` This also removes the note "${b.note}".` : ""}`}
          onConfirm={() => op.run(async () => { await client.deleteBookmark(b.bookmark_id); await bookmarks.refresh(); })} /></div>
      </li>)}</ul></section>
    <section className="panel"><h2>Virtual Scopes</h2>
      <form className="field-row" onSubmit={e => {
        e.preventDefault();
        if (!scopeDisabled && !existingScope) void saveScope();
      }}>
        <label>Virtual scope name <input disabled={op.busy} value={scopeName} onChange={e => setScopeName(e.target.value)} /></label>
        {existingScope ? <ConfirmButton label="Replace Scope" target={String(existingScope.scope_id)} disabled={scopeDisabled}
          description={`Replace the query for virtual scope "${existingScope.name}"?`} onConfirm={saveScope} />
          : <button type="submit" disabled={scopeDisabled}>Create Scope from Current Query</button>}
      </form>
      <ReadStatus {...scopes} retry={scopes.refresh} loading={!scopes.data && !scopes.error} />
      {scopes.data?.scopes.length === 0 && <p className="empty-note">No virtual scopes.</p>}
      <ul className="member-list">{scopes.data?.scopes.map(s => <li key={s.scope_id} className="inventory-row">
        <div className="grow"><strong>{s.name}</strong><small> {s.new_since_reviewed_count.toLocaleString()} new since you last reviewed it</small></div>
        <div className="row-actions"><button disabled={op.busy} aria-label={`Open virtual scope ${s.name}`} onClick={() => load(s.query_ast_json, presentation)}>Open</button>
        <button aria-label={`Mark ${s.name} reviewed`} disabled={op.busy || s.new_since_reviewed_count === 0} onClick={() => op.run(async () => {
          await client.markVirtualScopeReviewed(s.scope_id); await scopes.refresh();
        })}>Mark Reviewed</button>
        {typeof client.deleteVirtualScope === "function" && <ConfirmButton ariaLabel={`Delete virtual scope ${s.name}`} label="Delete"
          confirmLabel="Delete Virtual Scope" target={String(s.scope_id)} description={`Delete virtual scope "${s.name}" (#${s.scope_id})?`}
          disabled={op.busy} onConfirm={() => op.run(async () => {
            await client.deleteVirtualScope(s.scope_id);
            setStatus(`Deleted virtual scope ${s.name}.`);
            await scopes.refresh();
          })} />}</div>
      </li>)}</ul></section>
    <WatchesPanel client={client} query={query} revision={watchRevision} onChanged={onWatchesChanged}
      onOpenFile={id => onOpenFile?.(id)} onStatus={onStatus} /></div>;
}
