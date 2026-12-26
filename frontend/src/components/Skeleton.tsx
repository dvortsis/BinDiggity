import { useEffect, useState } from "react";

/**
 * Grey lines in the place of rows that are still being read, so that the page keeps its shape. The style sheet
 * shows them only after a moment, because most answers are there sooner. Screen readers hear `label`.
 */
export function Skeleton({ label, rows = 4 }: { label: string; rows?: number }) {
  return <div className="skeleton" role="status"><span className="visually-hidden">{label}</span>
    {Array.from({ length: rows }, (_, i) => <span key={i} className="skeleton-row" aria-hidden="true"><i /><i /></span>)}</div>;
}

/** Longer than this, the rows from before would look like the answer to the new question. */
const BRIEF_MS = 300;
/** Whether `active` has been set for a moment only. */
export function useBriefly(active: boolean): boolean {
  const [over, setOver] = useState(false);
  useEffect(() => {
    if (!active) { setOver(false); return; }
    const timer = window.setTimeout(() => setOver(true), BRIEF_MS);
    return () => window.clearTimeout(timer);
  }, [active]);
  return active && !over;
}
