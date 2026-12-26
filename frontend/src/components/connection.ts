import { useEffect, useRef } from "react";
import type { RefreshReply } from "../api";
import type { ProviderDto } from "../contracts";
import { formatUtc } from "./format";

/** The browser does not try again after some answers, so the page does, after this long. */
export const STREAM_RESTART_MS = 5000;
const RECONNECTED = "bindiggity:reconnected";

/** Tells everything on the page that a provider, or the server itself, answers again. */
export function announceReconnected() { window.dispatchEvent(new Event(RECONNECTED)); }

/** Runs `retry` when a lost connection is back, for what failed to load in the meantime. */
export function useReconnected(retry: () => void) {
  const latest = useRef(retry);
  latest.current = retry;
  useEffect(() => {
    const again = () => latest.current();
    window.addEventListener(RECONNECTED, again);
    return () => window.removeEventListener(RECONNECTED, again);
  }, []);
}

/** What a refresh of the providers did, in words. */
export function refreshedText(reply: RefreshReply): string {
  if (reply.waiting) return "Refreshed the connections. The jobs start again as soon as the catalog is free.";
  const { restarted_jobs: restarted, resumed_jobs: resumed } = reply;
  const jobs = (count: number) => `${count.toLocaleString()} ${count === 1 ? "job" : "jobs"}`;
  return ["Refreshed the providers.", restarted > 0 && `Restarted ${jobs(restarted)}.`, resumed > 0 && `Queued ${jobs(resumed)} again that had failed.`]
    .filter(Boolean).join(" ");
}

export function lostProviders(providers: readonly ProviderDto[] | null): ProviderDto[] {
  return (providers ?? []).filter(p => p.unreachable_since_utc != null && p.role !== "disabled");
}

/** Such as "No connection to Example since 14:02." */
export function outageText(lost: readonly ProviderDto[], now = new Date()): string {
  const since = Math.min(...lost.map(p => p.unreachable_since_utc!));
  const began = new Date(since * 1000);
  const when = began.toDateString() === now.toDateString() ? began.toLocaleTimeString(undefined, { timeStyle: "short" }) : formatUtc(since);
  return `No connection to ${new Intl.ListFormat("en").format(lost.map(p => p.name))} since ${when}.`;
}
