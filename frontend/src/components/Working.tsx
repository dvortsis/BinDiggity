import { useEffect, useRef, useState, type ReactNode } from "react";
import type { BrowseQuery } from "./BrowseQueryControls";

/** Seconds after which the time is worth showing. */
const SHOW_AFTER = 3;
const time = (secs: number) => secs < 60 ? `${secs} s` : `${Math.floor(secs / 60)} min ${secs % 60} s`;

/**
 * Says that something is still being read or counted, and for how long. It comes after a moment, because most answers
 * are there sooner. `since` keeps the time when one kind of work follows another. Screen readers do not hear the seconds.
 */
export function Working({ children, since }: { children: ReactNode; since?: number }) {
  const [mounted] = useState(() => performance.now());
  const [, tick] = useState(0);
  useEffect(() => {
    const timer = window.setInterval(() => tick(n => n + 1), 1000);
    return () => window.clearInterval(timer);
  }, []);
  const secs = Math.floor((performance.now() - (since ?? mounted)) / 1000);
  return <span className="working"><i className="working-ring" aria-hidden="true" /><span role="status">{children}</span>
    {secs >= SHOW_AFTER && <span className="working-time" aria-hidden="true">{time(secs)}</span>}</span>;
}

/** A line that moves along the top edge of the results, also when they are scrolled. */
export const WorkingBar = () => <div className="working-bar" aria-hidden="true"><i /></div>;

/** When the present work on `key` began. Another key, or a pause, starts the time anew. */
export function useSince(key: string, busy: boolean): number | undefined {
  const started = useRef<{ key: string; at: number } | null>(null);
  if (!busy) started.current = null;
  else if (started.current?.key !== key) started.current = { key, at: performance.now() };
  return started.current?.at;
}

/** Whether the list leaves out files of its newsgroups, so that their number says nothing about it. */
export function isNarrowed({ ast, phrase, branch, within }: BrowseQuery): boolean {
  return !!(phrase.trim() || branch || within?.length || ast.member_selector || ast.set_gate || ast.hide_known_incomplete);
}

/** What the page does until there is something to show. */
export function readingText(query: BrowseQuery, grouped: boolean): string {
  const phrase = query.phrase.trim();
  return phrase ? `Searching for “${phrase}”…` : isNarrowed(query) ? "Searching for matching files…" : grouped ? "Grouping the files…" : "Loading files…";
}

/** What the page does while the groups of the newest files are shown. */
export function groupingText(query: BrowseQuery): string {
  return (isNarrowed(query) ? "Still searching and grouping." : "Still grouping all files.") + " Counts with a + go up, and more groups follow.";
}
