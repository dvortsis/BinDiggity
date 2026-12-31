import { useCallback, useEffect, useRef, useState } from "react";
import { ApiError, errorText, type ApiClient } from "../api";
import type { ActionKind, CountState, DecimalId, QueryPublicationMeta, QueryResponse } from "../contracts";
import { CURRENT_SEMANTIC_VERSION } from "../contracts";
import { askAgain } from "../turns";
import { catalogQuery } from "./clutter";
import type { BrowseQuery } from "./BrowseQueryControls";
import { appendHeadings, closeGroup, groupedOptions, isGrouped, NO_FOLDS, recount, toggleFold, type Folds } from "./grouping";
import { useListJob } from "./listJobs";
import { useLiveRefresh } from "./liveRefresh";
import { UNLIMITED } from "./pageSize";
import { isNarrowed } from "./Working";

export interface BrowsePage {
  result: QueryResponse | null;
  /** The list that was shown before, while the first part of this one is read. Nothing may act on its rows. */
  outgoing?: QueryResponse | null;
  /** Counts from one. */
  pageNumber?: number;
  loading: boolean;
  error: string | null;
  previous: (() => void) | null;
  next: (() => void) | null;
  retry: () => void;
  /** Set for an unlimited page only: reads the next files into the same list. */
  more?: (() => void) | null;
  loadingMore?: boolean;
  /** Why the next files could not be read. `more` tries again. */
  moreError?: string | null;
  /** The list is read again in place, so its rows stay on screen. */
  refreshing?: boolean;
  /** Reads the list again in the background and adds what is new, without moving what is on screen. */
  refresh?: () => void;
  /** New rows that belong above the reader's place. `count` is Infinity when there
   *  are more than were read, and null when only a full reload can show them. */
  waiting?: { count: number | null; show: () => void } | null;
  /** Opens and closes the groups of a grouped list. */
  folds?: { toggle: (path: string[], close: boolean) => void; setAll: (closed: boolean) => void; closed: boolean };
  /** The job of the server that makes the list, until the list is complete. */
  job?: DecimalId;
  cancelled?: boolean;
  /** The view says here where the reader is in the list. */
  place?: { current: (() => Place) | null };
}

/** The reader sees the start of the list, or has this row at the top. Without a row, every new row waits. */
export type Place = "top" | { row: string | null };

export function rowKey(row: QueryResponse["items"][number]) { return "file_id" in row ? "file:" + row.file_id : "set:" + row.set_id; }

function showing(result: QueryResponse, query: BrowseQuery) {
  const total = totalLabel(result, query);
  return `Showing ${result.items.length.toLocaleString()}${total ? " of " + total : ""} results.`;
}

/** A crawl can move a file while the list is read, so a later part can repeat a row. */
function appendPage(list: QueryResponse, next: QueryResponse): QueryResponse {
  const seen = new Set(list.items.map(rowKey));
  const isNew = next.items.map(row => !seen.has(rowKey(row)));
  // The counts and the publication stay those of the first part: the list is still the same one.
  return { ...list, items: [...list.items, ...next.items.filter((_, index) => isNew[index])], next_cursor: next.next_cursor,
    ...(list.headings && { headings: appendHeadings(list.headings, next.headings ?? [], list.items.length, at => isNew.slice(0, at).filter(Boolean).length) }) };
}
/** Closed groups stand in the list without any of their files. */
const isEmpty = (result: QueryResponse) => !result.items.length && !result.headings?.length;
/** The files and closed groups that a list shows. The size of a page counts both. */
const entries = (result: QueryResponse) => result.items.length + (result.headings ?? []).filter(heading => heading.closed).length;

/** The most rows that a list keeps up to date. Rows after them stay as they were read. */
const LIVE_ROWS = 5000;

/**
 * Adds what is new in `fresh`, the first part of the same list read again. Rows that belong above the
 * reader's place wait, so that nothing moves under the pointer. `size` is the page size, or null for
 * a list that has no pages. `waiting` is Infinity when more rows wait than were read.
 */
export function mergeLive(shown: QueryResponse, fresh: QueryResponse, place: Place, size: number | null): { result: QueryResponse; waiting: number } {
  if (shown.headings && fresh.headings) {
    if (place === "top") return { result: fresh, waiting: 0 };
    // A new file can belong anywhere in the groups, so all of them wait. The counts are up to date at once.
    const known = new Set(shown.items.map(rowKey));
    return { result: { ...fresh, items: shown.items, headings: recount(shown.headings, fresh.headings), next_cursor: shown.next_cursor },
      waiting: fresh.items.filter(row => !known.has(rowKey(row))).length };
  }
  const counts = fresh.pending ? { total_distinct: shown.total_distinct, total_is_exact: false, pending: shown.pending, hierarchy: shown.hierarchy } : {};
  const whole = { ...fresh, ...counts };
  if (!shown.items.length || (place === "top" && size !== null && (fresh.items.length >= size || !fresh.next_cursor))) return { result: whole, waiting: 0 };
  const known = new Set(shown.items.map(rowKey)), read = new Set(fresh.items.map(rowKey));
  let lastRead = shown.items.length - 1;
  while (lastRead >= 0 && !read.has(rowKey(shown.items[lastRead]))) lastRead--;
  const isNew = (row: QueryResponse["items"][number]) => !known.has(rowKey(row));
  if (lastRead < 0 && fresh.next_cursor) {
    // So much is new that the two parts do not meet. Joining them would leave a hole.
    return place === "top" ? { result: whole, waiting: 0 }
      : { result: { ...whole, items: shown.items, next_cursor: shown.next_cursor }, waiting: Infinity };
  }
  // What follows the last row read again was pushed out of that part. In a complete list it is gone.
  const rest = fresh.next_cursor ? shown.items.slice(lastRead + 1) : [];
  let items = fresh.items;
  if (place !== "top") {
    const at = fresh.items.findIndex(row => rowKey(row) === place.row);
    items = fresh.items.filter((row, index) => !isNew(row) || (at >= 0 && index > at));
  }
  return { result: { ...whole, items: [...items, ...rest], next_cursor: rest.length ? shown.next_cursor : fresh.next_cursor },
    waiting: fresh.items.length - items.length };
}

/** A crawl or download can commit while a first page is read. The page has no position to lose, so read it again. */
async function firstPageRetries<T>(read: () => Promise<T>, firstPage: boolean, stillCurrent: () => boolean): Promise<T> {
  for (let attempt = 1; ; attempt++) {
    try { return await read(); }
    catch (err) {
      if (!firstPage || attempt === 4 || !(err instanceof ApiError) || err.status !== 409 || !stillCurrent()) throw err;
      await new Promise(resolve => setTimeout(resolve, attempt * 100));
    }
  }
}

/** One page of the list that a query describes, in groups or without. `opens` is as for `queryCatalog`. */
function readPage(client: ApiClient, query: BrowseQuery, cursor: string | null, folds: Folds, page_size: number, signal?: AbortSignal, opens?: boolean): Promise<QueryResponse> {
  const request = catalogQuery(query);
  const payload = { ...request, ast: { ...request.ast, page_size }, cursor, ...(opens !== undefined && { opens }), ...(query.collapse_archives ? { collapse_archives: true } : {}) };
  return isGrouped(query) ? client.queryGrouped(payload, groupedOptions(query, folds), signal) : client.queryCatalog(payload, signal);
}

type PageState = { identity: string; history: (string | null)[]; index: number };
type ReadState = { identity: string; cursor: string | null; result: QueryResponse | null; loading: boolean; error: string | null };
/** Lists that are kept after the reader left them, such as the one from before a filter. */
const KEPT_LISTS = 12;
const KEPT_ROWS = 200_000;
/** What decides whether the rows of one list can stand in for another while that one is read. */
const sameShape = (a: BrowseQuery, b: BrowseQuery) => a.ast.content_type === b.ast.content_type && a.ast.projection === b.ast.projection &&
  JSON.stringify(a.ast.scope) === JSON.stringify(b.ast.scope);

// Keep one owner of the catalog page so the shell, inspector and viewer see the same publication.
// Without `jobs`, a long list is dropped when nobody waits for it, because the page shows something else.
export function useBrowsePage(client: ApiClient, query: BrowseQuery, onStatus: (message: string) => void, autoLoad = true, live = true, jobs = true): BrowsePage {
  const identity = JSON.stringify(query);
  const [page, setPage] = useState<PageState>({ identity, history: [null], index: 0 });
  const sameQuery = page.identity === identity;
  const cursor = sameQuery ? page.history[page.index] : null;
  const [revision, setRevision] = useState(0);
  const [read, setRead] = useState<ReadState>({ identity, cursor: null, result: null, loading: true, error: null });
  const unlimited = query.ast.page_size === UNLIMITED;
  const [tail, setTail] = useState<{ loading: boolean; error: string | null; stale?: boolean }>({ loading: false, error: null });
  const list = useRef<{ identity: string; result: QueryResponse } | null>(null);
  list.current = read.result && { identity: read.identity, result: read.result };
  const [waiting, setWaiting] = useState<number | null>(0);
  const [job, setJob] = useState<{ identity: string; id: DecimalId } | null>(null);
  const jobId = job?.identity === identity ? job.id : undefined;
  const associated = useListJob(jobId);
  const [cancelledList, setCancelledList] = useState<string | null>(null);
  const cancelled = cancelledList === identity;
  const noteJob = (result: QueryResponse) => setJob(result.pending && result.job_id !== undefined ? { identity, id: result.job_id } : null);
  /** Whether a job may make the list, and if so, whether this request is the one that opens it. */
  const asJob = (opens: boolean) => jobs ? opens : undefined;
  /** The list came back before it was complete, so the next request opens it again. */
  const reopened = useRef(false);
  const place = useRef<(() => Place) | null>(null);
  const recovery = useRef<string | null>(null);
  const latest = useRef({ query, onStatus });
  latest.current = { query, onStatus };
  const reread = useCallback(() => setRevision(n => n + 1), []);
  const readRevision = useRef(0);
  const kept = useRef(new Map<string, { client: ApiClient; page: PageState; read: ReadState; folds: Folds }>());
  /** After a change by the user, a list from before it could show what is gone. */
  const retry = useCallback(() => { kept.current.clear(); reread(); }, [reread]);
  // Which groups are closed belongs to the attributes and not to the filters.
  const grouping = JSON.stringify(query.levels?.map(level => level.key) ?? []);
  const [foldState, setFolds] = useState({ grouping, folds: NO_FOLDS });
  const folds = foldState.grouping === grouping ? foldState.folds : NO_FOLDS;
  const latestFolds = useRef(folds);
  latestFolds.current = folds;
  function changeFolds(next: Folds) { setFolds({ grouping, folds: next }); }
  /** Where a list was shown again from memory. The first read of that place is a refresh. */
  const returned = useRef<string | null>(null);
  const outgoing = useRef<{ query: BrowseQuery; result: QueryResponse } | null>(null);
  useEffect(() => {
    if (!read.result || read.loading || read.error || read.identity !== identity || !sameQuery) return;
    outgoing.current = { query, result: read.result };
    const lists = kept.current;
    lists.delete(identity);
    lists.set(identity, { client, page, read, folds });
    let rows = 0;
    for (const [key, { read: { result } }] of [...lists].reverse()) {
      rows += entries(result!);
      if (key !== identity && (rows > KEPT_ROWS || lists.size > KEPT_LISTS || result!.meta.policy_generation !== read.result.meta.policy_generation)) lists.delete(key);
    }
  }, [client, identity, sameQuery, page, read, folds]);
  if (read.identity !== identity) {
    const list = kept.current.get(identity);
    // A group that was opened or closed meanwhile is a different list.
    if (list?.client === client && list.folds === folds) {
      returned.current = [identity, list.read.cursor].join("/");
      setPage(list.page);
      setRead(list.read);
    }
  }
  /** Aborts what is still read for a list when another one takes its place. */
  const reading = useRef<AbortController>(undefined);
  // A cancellation can arrive from Jobs or from a poll after history was cleared.
  const stopPolling = useCallback((signal?: AbortSignal) => {
    if (!signal || signal.aborted || signal !== reading.current?.signal) return;
    reading.current.abort();
    setCancelledList(identity);
    setRead(prev => ({ ...prev, loading: false, error: null }));
    setTail({ loading: false, error: null });
    setWaiting(0);
  }, [identity]);
  useEffect(() => {
    if (associated?.state === "cancelled") stopPolling(reading.current?.signal);
  }, [associated, stopPolling]);
  useEffect(() => {
    const stop = new AbortController();
    reading.current = stop;
    setJob(null);
    setCancelledList(null);
    return () => stop.abort();
  }, [client, identity, cursor, revision, autoLoad]);
  useEffect(() => {
    if (!autoLoad && revision === 0) return;
    if (returned.current === [identity, cursor].join("/") && revision === readRevision.current) {
      setTail({ loading: false, error: null });
      setWaiting(0);
      if (list.current) latest.current.onStatus(showing(list.current.result, latest.current.query));
      reopened.current = !!list.current?.result.pending;
      refreshNow();
      return;
    }
    returned.current = null;
    reopened.current = false;
    readRevision.current = revision;
    let active = true;
    const signal = reading.current?.signal;
    const summary = { ...catalogQuery(latest.current.query), ...(latest.current.query.collapse_archives && { collapse_archives: true }) };
    const { ast } = summary;
    // A reload of an unlimited list brings back as many rows as it had, so the place in it is kept.
    const wanted = unlimited && list.current?.identity === identity ? entries(list.current.result) : 0;
    // The files of a group that was opened come first, and the rows below it move down.
    const grouped = isGrouped(latest.current.query);
    const request = async (token: string | null, opens = false) => {
      signal?.throwIfAborted();
      const result = await readPage(client, latest.current.query, token, latestFolds.current,
        grouped && wanted && token === null ? Math.min(LIVE_ROWS, wanted + UNLIMITED) : ast.page_size, signal, asJob(opens));
      if (result.cancelled) stopPolling(signal);
      signal?.throwIfAborted();
      if (active && token === null) noteJob(result);
      return result;
    };
    setTail({ loading: false, error: null });
    setWaiting(0);
    if (!sameQuery) setPage({ identity, history: [null], index: 0 });
    setRead(prev => ({ identity, cursor: prev.cursor, result: prev.identity === identity ? prev.result : null, loading: true, error: null }));
    async function load() {
      try {
        if (ast.semantic_version !== CURRENT_SEMANTIC_VERSION) throw new Error("Unsupported saved query version.");
        let result = await firstPageRetries(() => request(cursor, cursor === null), cursor === null, () => active);
        // A selective filter over a huge newsgroup can examine many files before the first match.
        // Narrowed flat searches also run as background list jobs returning pending: true with job_id.
        for (let turn = 0; active && isEmpty(result) && (result.next_cursor || (grouped && result.pending) || (!grouped && result.pending && result.job_id !== undefined)); turn++) {
          if (result.pending && (grouped || !result.next_cursor)) await askAgain(turn);
          if (!active) return;
          latest.current.onStatus(grouped ? "Still grouping the files…" : "Still searching…");
          result = await request(result.next_cursor);
        }
        while (active && entries(result) < wanted && result.next_cursor) {
          try { result = appendPage(result, await request(result.next_cursor)); }
          catch (err) {
            if (err instanceof ApiError && err.status === 409) break; // A shorter list is better than none.
            throw err;
          }
        }
        if (!active) return;
        setRead({ identity, cursor, result, loading: false, error: null });
        latest.current.onStatus(recovery.current === identity ? "Catalog updated. Reloaded page 1." :
          showing(result, latest.current.query));
        recovery.current = null;
        // A grouped list comes with its counts, also when it is read again.
        const counted = grouped ? result : await count(result);
        // The server gives the list as it was before, while it makes a new one. Nothing may report that later.
        if (active && (grouped || !counted.pending) && (counted.pending || counted.total_is_exact === false || counted.sizes_pending)) refresh();
      } catch (err) {
        if (!active || signal?.aborted) return;
        if (cursor !== null && err instanceof ApiError && err.status === 409) {
          // Resetting the cursor schedules exactly one first-page request, with the same query.
          setRead({ identity, cursor: null, result: null, loading: true, error: null });
          recovery.current = identity;
          setPage({ identity, history: [null], index: 0 });
        } else {
          recovery.current = null;
          setRead(prev => ({ ...prev, loading: false, error: errorText(err, "Catalog query failed.") }));
        }
      }
    }
    async function count(result: QueryResponse): Promise<QueryResponse> {
      let current: QueryResponse = result;
      for (let turn = 0; active && current.pending; turn++) {
        try {
          if (turn) await askAgain(turn);
          if (!active || signal?.aborted) break;
          const response =
            await client.queryCatalogSummary({ ...summary, ...(asJob(false) !== undefined && { opens: false }) }, signal);
          if (!active || signal?.aborted) break;
          if (response.cancelled) { stopPolling(signal); break; }
          const { total_distinct, total_is_exact, pending, hierarchy, job_id } = response;
          const counted = { total_distinct, total_is_exact, pending, hierarchy, job_id: pending ? job_id ?? current.job_id : undefined };
          current = { ...result, ...counted };
          if (active) noteJob(current);
          // Keep the rows that were read into the list meanwhile.
          if (active && !pending) setRead(prev => prev.identity === identity && prev.result ? { ...prev, result: { ...prev.result, ...counted } } : prev);
        } catch { break; } // The page stays usable with its approximate count.
      }
      return current;
    }
    void load();
    return () => { active = false; };
  }, [client, identity, cursor, revision, autoLoad]);
  const position = useRef("");
  position.current = [identity, cursor, revision, JSON.stringify(folds)].join("/");
  const { request: refresh, now: refreshNow } = useLiveRefresh(async () => {
    const signal = reading.current?.signal;
    if (cancelled || signal?.aborted) return true;
    if (read.loading || tail.loading) return false;
    if (!list.current) { retry(); return true; }
    const started = position.current;
    const { ast } = query;
    const page_size = unlimited ? Math.min(LIVE_ROWS, Math.max(UNLIMITED, entries(list.current.result))) : ast.page_size;
    const opens = reopened.current;
    reopened.current = false;
    try {
      const fresh = await readPage(client, query, cursor, folds, page_size, signal, asJob(opens));
      const shown = list.current?.result;
      if (position.current !== started || !shown) return true;
      if (signal?.aborted) return true;
      if (fresh.cancelled) { stopPolling(signal); return true; }
      noteJob(fresh);
      // Hide or block rules can remove any row, also those that are not read again here.
      if (fresh.meta.policy_generation !== shown.meta.policy_generation) { retry(); return true; }
      if (isEmpty(fresh) && fresh.next_cursor) return fresh.pending ? "soon" : false; // The server has not found the first match yet.
      const merged = mergeLive(shown, fresh, place.current?.() ?? "top", unlimited ? null : ast.page_size);
      setRead(prev => prev.result === shown ? { ...prev, result: merged.result } : prev);
      setWaiting(merged.waiting);
      if (fresh.pending && fresh.headings) return "soon";
      return !fresh.pending && fresh.total_is_exact !== false && !fresh.sizes_pending;
    } catch (err) {
      if (cursor === null || !(err instanceof ApiError) || err.status !== 409) throw err;
      // This kind of query can only be read from its start after a change.
      if (position.current === started) setWaiting(null);
      return true;
    }
  }, live && autoLoad && !cancelled);
  async function loadMore() {
    const from = list.current?.result.next_cursor;
    if (!from || tail.loading || read.loading) return;
    const started = position.current, signal = reading.current?.signal;
    if (signal?.aborted) return;
    setTail({ loading: true, error: null });
    try {
      let next = await readPage(client, query, from, folds, query.ast.page_size, signal, asJob(false));
      // The server makes the grouped list anew when it no longer has it.
      for (let turn = 0; !next.cancelled && isEmpty(next) && next.pending && position.current === started; turn++) {
        await askAgain(turn);
        if (signal?.aborted) return;
        next = await readPage(client, query, from, folds, query.ast.page_size, signal, asJob(false));
      }
      if (position.current !== started) return;
      if (signal?.aborted) return;
      if (next.cancelled) { stopPolling(signal); return; }
      const grown = appendPage(list.current!.result, next);
      setRead(prev => prev.result?.next_cursor === from ? { ...prev, result: { ...prev.result, items: grown.items, headings: grown.headings, next_cursor: grown.next_cursor } } : prev);
      onStatus(showing(grown, query));
      setTail({ loading: false, error: null });
    } catch (err) {
      if (position.current !== started || signal?.aborted) return;
      // Hide or block rules changed, or this kind of query cannot go on after a crawl. A crawl can
      // cause that again and again, so the reader chooses when to read the list again.
      if (err instanceof ApiError && err.status === 409) setTail({ loading: false, stale: true, error: "The catalog changed, so this list has to be read again before it can go on." });
      else setTail({ loading: false, error: errorText(err, "Could not load more results.") });
    }
  }
  const before = outgoing.current && sameShape(outgoing.current.query, query) ? outgoing.current.result : null;
  if (read.identity !== identity) return { result: null, outgoing: before, pageNumber: 1, loading: true, error: null, previous: null, next: null, retry, refresh, place };
  if (cancelled) return { result: read.result, cancelled, job: jobId, loading: false, error: null,
    previous: null, next: null, retry: () => { setPage({ identity, history: [null], index: 0 }); retry(); } };
  const view = { refresh, place, job: jobId, folds: { closed: folds.closed,
      toggle: (path: string[], close: boolean) => {
        changeFolds(toggleFold(folds, path));
        if (close) setRead(prev => prev.identity === identity && prev.result ? { ...prev, result: closeGroup(prev.result, path) } : prev);
        // The groups that follow fill up a page. A list without pages reads them when they come near.
        if (!close || read.loading || (!unlimited && read.result?.next_cursor)) reread();
        else setTail({ loading: false, error: null });
      },
      setAll: (closed: boolean) => {
        changeFolds({ closed, toggled: [] });
        setPage({ identity, history: [null], index: 0 });
        reread();
      } }, waiting: waiting === 0 ? null : { count: waiting, show: waiting === null ? retry : refreshNow }, result: read.result, outgoing: read.loading && !read.result ? before : null,
    pageNumber: sameQuery ? page.index + 1 : 1, loading: read.loading, error: read.error, retry,
    refreshing: read.loading && !!read.result && read.cursor === cursor };
  if (unlimited) return { ...view, previous: null, next: null, loadingMore: tail.loading, moreError: tail.error,
    more: read.result?.next_cursor && !read.loading && !tail.loading ? tail.stale ? retry : () => void loadMore() : null };
  return { ...view,
    previous: sameQuery && page.index > 0 && !read.loading ? () => setPage(p => ({ ...p, index: p.index - 1 })) : null,
    next: read.result?.next_cursor && sameQuery && !read.loading ? () => {
      const history = [...page.history.slice(0, page.index + 1), read.result!.next_cursor];
      setPage({ identity, history, index: history.length - 1 });
    } : null };
}

/** Changes when rows that are already shown may have to go. A crawl only adds files and does not change it. */
export function policyKey(meta: QueryPublicationMeta | undefined) {
  return meta && [meta.semantic_version, meta.policy_generation].join("/");
}

/** The same, or null while a search or filter is still being counted: the size of the newsgroups says nothing about it. */
export function totalLabel(result: { total_distinct: number } & CountState, query: BrowseQuery): string | null {
  return result.pending && result.total_is_exact === false && isNarrowed(query) ? null : countLabel(result);
}

/** The total as far as it is known: "1,234", "about 1,234" or "up to 1,234". */
export function countLabel(result: { total_distinct: number } & CountState): string {
  const total = result.total_distinct.toLocaleString();
  return result.total_is_exact !== false ? total : (result.pending ? "up to " : "about ") + total;
}

const MATCH_BATCH = 1000;

export async function resolveSelectionFiles(client: ApiClient, query: BrowseQuery, meta: QueryPublicationMeta,
  selected: readonly DecimalId[], action: ActionKind, stillCurrent: () => boolean): Promise<DecimalId[]> {
  if (query.ast.projection === "files") return [...selected];
  // A crawl only adds posts, so just a change of rules can make the selection wrong.
  const verify = (now: QueryPublicationMeta) => {
    if (!stillCurrent() || now.semantic_version !== meta.semantic_version || now.policy_generation !== meta.policy_generation)
      throw new Error("Hide or block rules changed. Review the selection again.");
  };
  const eligible = new Set<DecimalId>();
  for (const id of selected) {
    if (!stillCurrent()) throw new Error("Selection changed.");
    const { members } = await client.listSetMembers(id, query.ast.content_type);
    for (const member of members) eligible.add(member.file_id);
  }
  if (action === "download_entire_set") {
    verify((await client.queryCatalog(catalogQuery(query))).meta);
    return [...eligible];
  }
  // A set gate cannot be evaluated in Files projection. Ask for an explicit file selection.
  if (query.ast.set_gate) throw new Error("Use Browse set files and select explicit files for this set filter.");
  const files = [...eligible];
  const matches: DecimalId[] = [];
  const request = catalogQuery(query);
  for (let start = 0; start < files.length; start += MATCH_BATCH) {
    const found = await client.matchFiles({ ...request, ast: { ...request.ast, projection: "files" } },
      files.slice(start, start + MATCH_BATCH));
    verify(found.meta);
    matches.push(...found.file_ids);
  }
  return matches;
}
