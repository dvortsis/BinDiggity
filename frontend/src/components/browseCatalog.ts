import { useCallback, useEffect, useRef, useState } from "react";
import { ApiError, errorText, type ApiClient } from "../api";
import type { ActionKind, CountState, DecimalId, QueryPublicationMeta, QueryResponse } from "../contracts";
import { CURRENT_SEMANTIC_VERSION } from "../contracts";
import type { BrowseQuery } from "./BrowseQueryControls";

export interface BrowsePage {
  result: QueryResponse | null;
  loading: boolean;
  error: string | null;
  previous: (() => void) | null;
  next: (() => void) | null;
  retry: () => void;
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

// Keep one owner of the catalog page so the shell, inspector and viewer see the same publication.
export function useBrowsePage(client: ApiClient, query: BrowseQuery, onStatus: (message: string) => void, autoLoad = true): BrowsePage {
  const identity = JSON.stringify(query);
  const [page, setPage] = useState({ identity, history: [null] as (string | null)[], index: 0 });
  const sameQuery = page.identity === identity;
  const cursor = sameQuery ? page.history[page.index] : null;
  const [revision, setRevision] = useState(0);
  const [read, setRead] = useState<{ identity: string; result: QueryResponse | null; loading: boolean; error: string | null }>({
    identity, result: null, loading: true, error: null,
  });
  const recovery = useRef<string | null>(null);
  const latest = useRef({ query, onStatus });
  latest.current = { query, onStatus };
  const retry = useCallback(() => setRevision(n => n + 1), []);
  useEffect(() => {
    if (!autoLoad && revision === 0) return;
    let active = true;
    const { ast, phrase, branch } = latest.current.query;
    const request = (token: string | null) => client.queryCatalog({ ast, search_phrase: phrase, branch, cursor: token });
    if (!sameQuery) setPage({ identity, history: [null], index: 0 });
    setRead(prev => ({ identity, result: prev.identity === identity ? prev.result : null, loading: true, error: null }));
    async function load() {
      try {
        if (ast.semantic_version !== CURRENT_SEMANTIC_VERSION) throw new Error("Unsupported saved query version.");
        let result = await firstPageRetries(() => request(cursor), cursor === null, () => active);
        // A selective filter over a huge newsgroup can examine many files before the first match.
        while (active && !result.items.length && result.next_cursor) {
          latest.current.onStatus("Still searching…");
          result = await request(result.next_cursor);
        }
        if (!active) return;
        setRead({ identity, result, loading: false, error: null });
        latest.current.onStatus(recovery.current === identity ? "Catalog updated. Reloaded page 1." :
          `Showing ${result.items.length.toLocaleString()} of ${countLabel(result)} results.`);
        recovery.current = null;
        await count(result);
      } catch (err) {
        if (!active) return;
        if (cursor !== null && err instanceof ApiError && err.status === 409) {
          // Resetting the cursor schedules exactly one first-page request, with the same query.
          setRead({ identity, result: null, loading: true, error: null });
          recovery.current = identity;
          setPage({ identity, history: [null], index: 0 });
        } else {
          recovery.current = null;
          setRead(prev => ({ ...prev, loading: false, error: errorText(err, "Catalog query failed.") }));
        }
      }
    }
    async function count(result: QueryResponse) {
      let current: QueryResponse = result;
      while (active && current.pending) {
        try {
          const { total_distinct, total_is_exact, pending, hierarchy } =
            await client.queryCatalogSummary({ ast, search_phrase: phrase, branch });
          current = { ...result, total_distinct, total_is_exact, pending, hierarchy };
        } catch { return; } // The page stays usable with its approximate count.
        if (active && !current.pending) setRead(prev => prev.identity === identity ? { ...prev, result: current } : prev);
      }
    }
    void load();
    return () => { active = false; };
  }, [client, identity, cursor, revision, autoLoad]);
  if (read.identity !== identity) return { result: null, loading: true, error: null, previous: null, next: null, retry };
  return { ...read, retry,
    previous: sameQuery && page.index > 0 && !read.loading ? () => setPage(p => ({ ...p, index: p.index - 1 })) : null,
    next: read.result?.next_cursor && sameQuery && !read.loading ? () => {
      const history = [...page.history.slice(0, page.index + 1), read.result!.next_cursor];
      setPage({ identity, history, index: history.length - 1 });
    } : null };
}

/** The total as far as it is known: "1,234", "about 1,234" or "up to 1,234". */
export function countLabel(result: { total_distinct: number } & CountState): string {
  const total = result.total_distinct.toLocaleString();
  return result.total_is_exact !== false ? total : (result.pending ? "up to " : "about ") + total;
}

export function publicationKey(meta: QueryPublicationMeta | undefined) {
  return meta && [meta.semantic_version, meta.catalog_revision, meta.policy_generation].join("/");
}

export async function resolveSelectionFiles(client: ApiClient, query: BrowseQuery, meta: QueryPublicationMeta,
  selected: readonly DecimalId[], action: ActionKind, stillCurrent: () => boolean): Promise<DecimalId[]> {
  if (query.ast.projection === "files") return [...selected];
  const eligible = new Set<DecimalId>();
  const verify = (page: QueryResponse) => {
    if (!stillCurrent() || publicationKey(page.meta) !== publicationKey(meta))
      throw new Error("Catalog changed. Review the selection again.");
  };
  for (const id of selected) {
    if (!stillCurrent()) throw new Error("Selection changed.");
    const { members } = await client.listSetMembers(id, query.ast.content_type);
    for (const member of members) eligible.add(member.file_id);
  }
  if (action === "download_entire_set") {
    verify(await client.queryCatalog({ ast: query.ast, branch: query.branch, search_phrase: query.phrase }));
    return [...eligible];
  }
  // A set gate cannot be evaluated in Files projection. Ask for an explicit file selection.
  if (query.ast.set_gate) throw new Error("Use Browse Set Files and select explicit files for this set filter.");
  const matches = new Set<DecimalId>();
  const seen = new Set<string>();
  let cursor: string | null = null;
  do {
    const page: QueryResponse = await client.queryCatalog({ ast: { ...query.ast, projection: "files" },
      branch: query.branch, search_phrase: query.phrase, cursor });
    verify(page);
    for (const row of page.items) if ("file_id" in row && eligible.has(row.file_id)) matches.add(row.file_id);
    cursor = page.next_cursor;
    if (cursor && seen.has(cursor)) throw new Error("Catalog returned a repeated cursor. Retry the selection.");
    if (cursor) seen.add(cursor);
  } while (cursor);
  return [...matches];
}
