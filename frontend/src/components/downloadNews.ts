import { useEffect, useRef } from "react";
import type { DecimalId, DurableJobDto } from "../contracts";
import { plural } from "./format";
import { isDownloadJob, jobTitle } from "./JobList";
import { activeJob } from "./useTransfers";

/** What to say about downloads that have ended, or nothing for none. */
export function downloadNews(done: readonly DurableJobDto[], failed: number): string {
  const names = done.length === 1 ? jobTitle(done[0]).split("/").at(-1)! : plural(done.length, "file");
  return [done.length > 0 && `Downloaded ${names}.`, failed > 0 && `${plural(failed, "download")} failed.`].filter(Boolean).join(" ");
}

/** Says once that the downloads are done, as soon as none is left. Otherwise the last word would be that they were queued. */
export function useDownloadNews(jobs: readonly DurableJobDto[] | null, say: (text: string) => void) {
  const before = useRef<Map<DecimalId, DurableJobDto["state"]> | null>(null);
  const ended = useRef<{ done: DurableJobDto[]; failed: number }>({ done: [], failed: 0 });
  const latest = useRef(say);
  latest.current = say;
  useEffect(() => {
    if (!jobs) return;
    const downloads = jobs.filter(isDownloadJob), old = before.current;
    before.current = new Map(downloads.map(job => [job.job_id, job.state]));
    // What had ended before the page was opened is no news.
    if (!old) return;
    for (const job of downloads) {
      if (old.get(job.job_id) === job.state) continue;
      if (job.state === "succeeded") ended.current.done.push(job);
      else if (job.state === "failed") ended.current.failed++;
    }
    if (downloads.some(activeJob)) return;
    const { done, failed } = ended.current;
    ended.current = { done: [], failed: 0 };
    if (done.length || failed) latest.current(downloadNews(done, failed));
  }, [jobs]);
}
