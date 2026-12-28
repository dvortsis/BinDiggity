import { useEffect, useMemo, useRef, useState } from "react";
import { ApiError, errorText, type ApiClient } from "../api";
import type { DurableJobDto } from "../contracts";
import { inventoryResponse } from "./WorkspacePanels";

export type TransferTab = "Downloads" | "Queue" | "Local copies" | "NZB" | "Cache" | "Presets" | "History";
export function mainTransferTab(tab: TransferTab | null) {
  return tab === "Downloads" || tab === "Queue" || tab === "Local copies";
}
export function activeJob(job: DurableJobDto) { return job.state === "running" || job.state === "queued"; }
type Downloads = Awaited<ReturnType<ApiClient["listDownloads"]>>;
type ReadMode = "footer" | "full" | "poll";

export function useTransfers(client: ApiClient, tab: TransferTab | null, onGrouping: () => void, autoLoad = true) {
  const [jobs, setJobs] = useState<DurableJobDto[] | null>(null);
  const [jobsAtUtc, setJobsAtUtc] = useState<number | null>(null);
  const [writingSecs, setWritingSecs] = useState(0);
  const [downloads, setDownloads] = useState<Downloads | null>(null);
  const [jobError, setJobError] = useState("");
  const [downloadError, setDownloadError] = useState("");
  const [busy, setBusy] = useState(false);
  const snapshot = useRef<DurableJobDto[]>([]);
  const downloadJobs = useRef<DurableJobDto[]>([]);
  const request = useRef<(mode: ReadMode) => void>(() => {});
  /** Counts the jobs that a click changed. A list that was asked for before that is too old. */
  const changes = useRef(0);
  const context = useRef({ tab, onGrouping });
  context.current = { tab, onGrouping };

  useEffect(() => {
    let alive = true, needsFooter = autoLoad;
    const channel = () => ({ inFlight: false, pending: false, failures: 0, timer: undefined as number | undefined });
    const reads = { jobs: channel(), downloads: channel() };
    type Resource = keyof typeof reads;

    function needed(key: Resource, mode: ReadMode) {
      if (mode === "full" || mainTransferTab(context.current.tab)) return true;
      const activeDownload = downloadJobs.current.some(activeJob) || snapshot.current.some(j => j.kind === "file_download" && activeJob(j));
      return activeDownload || (key === "jobs" && (mode === "footer" || snapshot.current.some(activeJob)));
    }

    async function fetchJobs(version: number) {
      const all = await inventoryResponse(client.listJobs(), "jobs");
      if (!alive || version !== changes.current) return;
      const updated = all.jobs;
      if (updated.some(j => j.kind === "grouping_refresh" && j.state === "succeeded" &&
        snapshot.current.some(old => old.job_id === j.job_id && old.state !== "succeeded"))) context.current.onGrouping();
      snapshot.current = updated;
      setJobs(updated);
      setJobsAtUtc(all.now_utc ?? null);
      setWritingSecs(all.writing_secs ?? 0);
      setJobError("");
      needsFooter = false;
    }

    async function fetchDownloads(version: number) {
      const copies = await inventoryResponse(client.listDownloads(), "jobs", "local_copies");
      if (!alive || version !== changes.current) return;
      downloadJobs.current = copies.jobs;
      setDownloads(copies);
      setDownloadError("");
    }

    // Each inventory coalesces refreshes and backs off independently of the other.
    async function read(key: Resource, mode: ReadMode) {
      const state = reads[key];
      window.clearTimeout(state.timer);
      state.timer = undefined;
      if (!alive) return;
      if (document.hidden || state.inFlight) {
        if (mode === "full") state.pending = true;
        return;
      }
      if (!state.pending && !needed(key, mode)) return;
      const version = changes.current;
      state.pending = false;
      state.inFlight = true;
      setBusy(true);
      try {
        await (key === "jobs" ? fetchJobs(version) : fetchDownloads(version));
        state.failures = 0;
      } catch (err) {
        if (!alive) return;
        if (err instanceof ApiError && err.status === 401) {
          alive = false;
          setBusy(false);
          return;
        }
        if (version === changes.current) {
          state.failures++;
          if (key === "jobs") setJobError(errorText(err, "Job inventory unavailable."));
          else setDownloadError(errorText(err, "Download inventory unavailable."));
        }
      }
      if (!alive) return;
      state.inFlight = false;
      setBusy(reads.jobs.inFlight || reads.downloads.inFlight);
      if (version !== changes.current) state.pending = true;
      if (document.hidden) return;
      if (state.pending) { void read(key, "full"); return; }
      if (needed(key, "poll")) state.timer = window.setTimeout(() => void read(key, "poll"),
        state.failures > 1 ? 30000 : state.failures ? 15000 : 5000);
      // A footer read can discover a download when no copies poll is scheduled.
      const other = key === "jobs" ? "downloads" : "jobs";
      if (!reads[other].inFlight && reads[other].timer === undefined && needed(other, "poll")) void read(other, "poll");
    }
    function requestBoth(mode: ReadMode) {
      void read("jobs", mode);
      void read("downloads", mode);
    }
    request.current = requestBoth;
    if (autoLoad && !context.current.tab) void Promise.resolve().then(() => requestBoth("footer"));
    function visibility() {
      requestBoth(context.current.tab ? "full" : needsFooter ? "footer" : "poll");
    }
    document.addEventListener("visibilitychange", visibility);
    return () => {
      alive = false;
      request.current = () => {};
      for (const state of Object.values(reads)) window.clearTimeout(state.timer);
      document.removeEventListener("visibilitychange", visibility);
    };
  }, [client, autoLoad]);
  useEffect(() => { request.current(tab ? "full" : "poll"); }, [client, tab]);

  function reconcileJob(job: DurableJobDto) {
    changes.current++;
    const replace = (rows: DurableJobDto[]) => rows.map(previous => previous.job_id === job.job_id ? job : previous);
    snapshot.current = replace(snapshot.current);
    downloadJobs.current = replace(downloadJobs.current);
    setJobs(rows => rows && replace(rows));
    setDownloads(value => value && { ...value, jobs: replace(value.jobs) });
  }
  const summary = useMemo(() => jobs && [...new Map([...(downloads?.jobs ?? []), ...jobs].map(j => [j.job_id, j])).values()], [jobs, downloads]);
  return {
    jobs, jobsAtUtc, writingSecs, downloads, summary, busy, reconcileJob,
    errors: [jobError, downloadError].filter(Boolean).join(" "),
    jobsError: jobError,
    downloadsError: downloadError,
    jobsStale: Boolean(jobs && jobError),
    downloadsStale: Boolean(downloads && downloadError),
    refresh: () => request.current("full"),
  };
}

export type TransfersInventory = ReturnType<typeof useTransfers>;
