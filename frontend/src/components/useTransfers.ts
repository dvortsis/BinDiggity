import { useEffect, useMemo, useRef, useState } from "react";
import { ApiError, errorText, type ApiClient } from "../api";
import type { DurableJobDto } from "../contracts";
import { inventoryResponse } from "./WorkspacePanels";

export type TransferTab = "Queue" | "Local copies" | "NZB" | "Cache" | "Presets" | "History";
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
    let alive = true, inFlight = false, failures = 0;
    let pending = false, needsFooter = autoLoad;
    let timer: number | undefined;
    function resources(mode: ReadMode) {
      const { tab } = context.current;
      const activeDownload = downloadJobs.current.some(activeJob) || snapshot.current.some(j => j.kind === "file_download" && activeJob(j));
      return {
        jobs: mode !== "poll" || tab === "Queue" || snapshot.current.some(activeJob) || activeDownload,
        downloads: mode === "full" || tab === "Local copies" || activeDownload,
      };
    }
    async function read(mode: ReadMode) {
      window.clearTimeout(timer);
      if (!alive) return;
      if (document.hidden) { if (mode === "full") pending = true; return; }
      if (inFlight) {
        // The answer under way still counts. A running crawl asks every second, and on a slow
        // catalog no answer would ever be shown otherwise.
        if (mode === "full") pending = true;
        return;
      }
      const needed = resources(pending ? "full" : mode);
      if (!needed.jobs && !needed.downloads) return;
      const version = changes.current;
      pending = false;
      inFlight = true;
      setBusy(true);
      const [all, copies] = await Promise.allSettled([
        needed.jobs ? Promise.resolve().then(() => inventoryResponse(client.listJobs(), "jobs")) : null,
        needed.downloads ? Promise.resolve().then(() => inventoryResponse(client.listDownloads(), "jobs", "local_copies")) : null,
      ]);
      inFlight = false;
      if (!alive) return;
      setBusy(false);
      if ([all, copies].some(r => r.status === "rejected" && r.reason instanceof ApiError && r.reason.status === 401)) {
        alive = false;
        return;
      }
      if (version !== changes.current) pending = true;
      else {
        if (all.status === "rejected") {
          setJobError(errorText(all.reason, "Job inventory unavailable."));
        } else if (all.value) {
          const updated = all.value.jobs;
          if (updated.some(j => j.kind === "grouping_refresh" && j.state === "succeeded" &&
            snapshot.current.some(old => old.job_id === j.job_id && old.state !== "succeeded"))) context.current.onGrouping();
          snapshot.current = updated;
          setJobs(updated);
          setJobsAtUtc(all.value.now_utc ?? null);
          setWritingSecs(all.value.writing_secs ?? 0);
          setJobError("");
          needsFooter = false;
        }
        if (copies.status === "rejected") {
          setDownloadError(errorText(copies.reason, "Download inventory unavailable."));
        } else if (copies.value) {
          downloadJobs.current = copies.value.jobs;
          setDownloads(copies.value);
          setDownloadError("");
        }
        failures = all.status === "rejected" || copies.status === "rejected" ? failures + 1 : 0;
      }
      if (document.hidden) return;
      if (pending) { void read("full"); return; }
      const next = resources("poll");
      if (next.jobs || next.downloads) timer = window.setTimeout(() => void read("poll"), failures > 1 ? 30000 : failures ? 15000 : 5000);
    }
    request.current = mode => void read(mode);
    if (autoLoad && !context.current.tab) void Promise.resolve().then(() => { if (alive) void read("footer"); });
    function visibility() {
      window.clearTimeout(timer);
      if (!document.hidden) {
        if (pending || context.current.tab) void read("full");
        else void read(needsFooter ? "footer" : "poll");
      }
    }
    document.addEventListener("visibilitychange", visibility);
    return () => {
      alive = false;
      request.current = () => {};
      window.clearTimeout(timer);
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
