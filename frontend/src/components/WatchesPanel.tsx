import { useCallback, useEffect, useRef, useState } from "react";
import type { ApiClient } from "../api";
import type { DecimalId, MemberExpr, ReviewItemDto, WatchDto, WatchPayload } from "../contracts";
import type { BrowseQuery } from "./BrowseQueryControls";
import { ConfirmButton } from "./ConfirmButton";
import { useOperation } from "./FileDetails";
import { formatBytes, formatUtc } from "./StorageBackupPanel";
import { inventoryResponse, ReadStatus, useResource } from "./WorkspacePanels";

/** A watch checks files, so a set view is watched through its files. */
export function watchInput(query: BrowseQuery, name: string, include_existing: boolean): WatchPayload {
  const parts = [query.ast.member_selector, query.branch].filter((part): part is MemberExpr => part !== null);
  return { name, include_existing, search_phrase: query.phrase.trim() || null, query_ast: { ...query.ast, projection: "files",
    member_selector: parts.length > 1 ? { node: "and", value: parts } : parts[0] ?? null } };
}

const REASONS: Record<string, string> = { new_file: "New file", new_evidence: "Now matches after new details arrived",
  existing: "Already matched when the watch started" };

function coverage(watch: WatchDto): string {
  if (!watch.enabled) return "Off. Files that arrive while it is off are not reported.";
  if (watch.last_error) return "Could not check: " + watch.last_error;
  if (watch.seed_state === "pending") return "Reading the current matches. New files are reported after this.";
  const checked = watch.evaluated_at_utc === null ? "Not checked yet." : `Checked ${formatUtc(watch.evaluated_at_utc)}.`;
  const lag = watch.backlog > 0 ? ` ${watch.backlog.toLocaleString()} changed files are waiting to be checked.` : " Up to date.";
  return checked + lag + (watch.seed_state === "too_large" ? " Too many existing matches to track, so changes to older files are not reported." : "") +
    (watch.dropped_items > 0 ? ` ${watch.dropped_items.toLocaleString()} older results were dropped because the inbox was full.` : "");
}

export function WatchesPanel({ client, query, revision, onChanged, onOpenFile, onStatus }: {
  client: ApiClient; query: BrowseQuery;
  /** Changes when the server reports new matches. */
  revision: number;
  onChanged: () => void; onOpenFile: (id: DecimalId) => void; onStatus: (message: string) => void;
}) {
  const supported = typeof client.listWatches === "function";
  const watches = useResource(() => inventoryResponse(client.listWatches(), "watches"), supported);
  const [watchId, setWatchId] = useState<number>();
  const [reviewed, setReviewed] = useState(false);
  const [items, setItems] = useState<ReviewItemDto[]>([]);
  const [next, setNext] = useState<number | null>(null);
  const [name, setName] = useState("");
  const [existing, setExisting] = useState(false);
  const op = useOperation();
  const generation = useRef(0);
  const { refresh } = watches;
  const load = useCallback(async (before?: number) => {
    const current = ++generation.current;
    const page = await inventoryResponse(client.listReviewItems({ watch_id: watchId, include_reviewed: reviewed, before }), "items");
    if (current !== generation.current) return;
    setItems(old => before === undefined ? page.items : [...old, ...page.items]);
    setNext(page.next_before);
  }, [client, watchId, reviewed]);
  const [inboxError, setInboxError] = useState("");
  useEffect(() => {
    if (!supported) return;
    void refresh();
    load().then(() => setInboxError(""), () => setInboxError("Could not load the inbox."));
    return () => { generation.current++; };
  }, [supported, refresh, load, revision]);
  // Only a catch-up with matches is announced by the server, so look again while one is running.
  const behind = watches.data?.watches.some(w => w.enabled && !w.last_error && (w.seed_state === "pending" || w.backlog > 0)) ?? false;
  const changed = useRef(onChanged);
  changed.current = onChanged;
  useEffect(() => {
    if (!behind) return;
    const timer = window.setInterval(() => {
      if (document.hidden) return;
      void refresh(); load().catch(() => {}); changed.current();
    }, 2000);
    return () => window.clearInterval(timer);
  }, [behind, refresh, load]);
  if (!supported) return null;
  const title = name.trim();
  const taken = watches.data?.watches.some(w => w.name === title);
  function change(action: () => Promise<unknown>) {
    return op.run(async () => { await action(); await Promise.all([refresh(), load()]); onChanged(); });
  }
  const total = watches.data?.watches.reduce((sum, w) => sum + w.new_items, 0) ?? 0;
  return <><section className="panel"><h2>Watches</h2>
    <p className="muted">A watch checks files that arrive in your catalog against a search. It never downloads anything and never contacts a provider.</p>
    <form className="provider-fields" onSubmit={e => {
      e.preventDefault();
      if (title && !taken && !query.ast.set_gate) void change(async () => {
        await client.createWatch(watchInput(query, title, existing)); setName("");
      });
    }}><fieldset className="provider-fields" disabled={op.busy}>
      <label>Watch name<input value={name} onChange={e => setName(e.target.value)} /></label>
      <label className="check-row"><input type="checkbox" checked={existing} onChange={e => setExisting(e.target.checked)} />Also list files that already match</label>
      {taken && <p role="alert">A watch with this name exists.</p>}
      {query.ast.set_gate && <p role="note">Remove the set filter from the search first. Watches check single files.</p>}
      <button type="submit" disabled={!title || taken || !watches.data || !!query.ast.set_gate}>Watch Current Search</button></fieldset></form>
    {op.error && <p role="alert">{op.error}</p>}
    <ReadStatus {...watches} retry={watches.refresh} loading={!watches.data && !watches.error} />
    {watches.data?.watches.length === 0 && <p className="empty-note">No watches.</p>}
    <ul className="member-list">{watches.data?.watches.map(w => <li key={w.watch_id} className="inventory-row">
      <div className="grow"><strong>{w.name}</strong><p className="muted">{coverage(w)}</p></div>
      <span className="badge">{w.new_items.toLocaleString()} new</span>
      <label className="check-row"><input type="checkbox" checked={w.enabled} disabled={op.busy} aria-label={`Watch ${w.name} is on`}
        onChange={e => { const { checked } = e.target; void change(() => client.setWatchEnabled(w.watch_id, checked)); }} />On</label>
      <div className="row-actions"><ConfirmButton label="Use Current Search" ariaLabel={`Use the current search for watch ${w.name}`} variant="default" target={`${w.watch_id}/${JSON.stringify(query)}`}
        disabled={op.busy || !!query.ast.set_gate} description={`Replace the search of "${w.name}" with the current search?`}
        onConfirm={() => change(() => client.updateWatch(w.watch_id, watchInput(query, w.name, w.include_existing)))} />
      <ConfirmButton label="Delete" ariaLabel={`Delete watch ${w.name}`} confirmLabel="Delete Watch" target={String(w.watch_id)} disabled={op.busy}
        description={`Delete watch "${w.name}" and its inbox entries?`}
        onConfirm={() => change(async () => { await client.deleteWatch(w.watch_id); if (watchId === w.watch_id) setWatchId(undefined); })} /></div>
    </li>)}</ul></section>
    <section className="panel section-wide" aria-label="Review inbox"><div className="panel-heading"><h2>Review Inbox{total > 0 && ` (${total.toLocaleString()})`}</h2>
      <label>Watch <select value={watchId ?? ""} onChange={e => setWatchId(e.target.value ? Number(e.target.value) : undefined)}>
        <option value="">All watches</option>{watches.data?.watches.map(w => <option key={w.watch_id} value={w.watch_id}>{w.name}</option>)}</select></label>
      <label className="check-row"><input type="checkbox" checked={reviewed} onChange={e => setReviewed(e.target.checked)} /> Show reviewed</label>
      <button type="button" disabled={op.busy || !items.some(i => i.state === "new")} onClick={() => change(async () => {
        const result = await client.markReviewItems({ watch_id: watchId });
        onStatus(`Marked ${result.reviewed.toLocaleString()} files as reviewed.`);
      })}>Mark All Reviewed</button></div>
      {inboxError && <p role="alert">{inboxError}</p>}
      {!items.length && !inboxError && <p className="empty-note">Nothing to review.</p>}
      <ul className="member-list">{items.map(item => {
        const label = item.display_filename ?? item.normalized_subject ?? "File " + item.file_id;
        return <li key={item.item_id} className="inventory-row"><div className="grow"><strong>{label}</strong>
          <p className="muted">{[item.watch_name, REASONS[item.reason] ?? item.reason, item.known_bytes === null ? null : formatBytes(item.known_bytes),
            item.post_date_utc === null ? null : "Posted " + formatUtc(item.post_date_utc)].filter(Boolean).join(" · ")}</p></div>
          <div className="row-actions"><button type="button" aria-label={`Open ${label}`} onClick={() => onOpenFile(item.file_id)}>Open</button>
          {item.state === "new" && <button type="button" disabled={op.busy} aria-label={`Mark ${label} reviewed`}
            onClick={() => change(() => client.markReviewItems({ item_ids: [item.item_id] }))}>Mark Reviewed</button>}</div></li>;
      })}</ul>
      {next !== null && <button type="button" disabled={op.busy} onClick={() => op.run(() => load(next))}>Load More</button>}
    </section></>;
}
