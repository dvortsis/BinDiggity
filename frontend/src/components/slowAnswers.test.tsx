import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { ApiClient } from "../api";
import type { DurableJobDto } from "../contracts";
import { useTransfers } from "./useTransfers";
import { useResource } from "./WorkspacePanels";

let host: HTMLDivElement;
let root: Root;
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
});
afterEach(() => { act(() => root.unmount()); host.remove(); vi.unstubAllGlobals(); });

/** Reads that end when the test says so. */
function slowReads<T>() {
  const answers: ((value: T) => void)[] = [];
  return { answers, read: () => new Promise<T>(resolve => answers.push(resolve)) };
}

it("shows a slow answer although a later read was asked for meanwhile", async () => {
  const { answers, read } = slowReads<string>();
  let resource!: ReturnType<typeof useResource<string>>;
  function Reader() { resource = useResource(read); return <>{resource.data ?? "nothing"}</>; }
  act(() => root.render(<Reader />));
  // Asked for more often than an answer takes: two at most are under way.
  await act(async () => { for (let i = 0; i < 5; i++) void resource.refresh(); });
  expect(answers).toHaveLength(2);
  await act(async () => answers[0]("first"));
  expect(host.textContent).toBe("first");
  await act(async () => answers[1]("second"));
  expect(host.textContent).toBe("second");
  // The three others share one read.
  expect(answers).toHaveLength(3);
  // What a change answered is newer than a read that began before it.
  act(() => resource.setData("changed"));
  await act(async () => answers[2]("third"));
  expect(host.textContent).toBe("changed");
});

it("never goes back to an older answer that arrives late", async () => {
  const { answers, read } = slowReads<string>();
  let resource!: ReturnType<typeof useResource<string>>;
  function Reader() { resource = useResource(read); return <>{resource.data ?? "nothing"}</>; }
  act(() => root.render(<Reader />));
  act(() => { void resource.refresh(); });
  await act(async () => answers[1]("second"));
  await act(async () => answers[0]("first"));
  expect(host.textContent).toBe("second");
});

it.each(["jobs", "downloads"])("renders %s first while the other inventory is pending", async first => {
  const jobs = slowReads<{ jobs: DurableJobDto[] }>();
  const downloads = slowReads<{ jobs: DurableJobDto[]; local_copies: [] }>();
  const client = { listJobs: jobs.read, listDownloads: downloads.read } as unknown as ApiClient;
  function Reader() {
    const result = useTransfers(client, "Downloads", () => {});
    return <>{result.jobs && "jobs"}{result.downloads && "downloads"}</>;
  }
  await act(async () => root.render(<Reader />));
  const finish = { jobs: () => jobs.answers[0]({ jobs: [] }), downloads: () => downloads.answers[0]({ jobs: [], local_copies: [] }) };
  await act(async () => finish[first as keyof typeof finish]());
  expect(host.textContent).toBe(first);
  await act(async () => finish[first === "jobs" ? "downloads" : "jobs"]());
  expect(host.textContent).toBe("jobsdownloads");
});

it("shows the jobs although a running crawl asks for them again before they arrive", async () => {
  const { answers, read } = slowReads<{ jobs: DurableJobDto[] }>();
  const client = { listJobs: read, listDownloads: () => Promise.resolve({ jobs: [], local_copies: [] }) } as unknown as ApiClient;
  let transfers!: ReturnType<typeof useTransfers>;
  function Reader() { transfers = useTransfers(client, null, () => {}); return <>{transfers.jobs?.map(job => job.state).join() ?? "nothing"}</>; }
  await act(async () => root.render(<Reader />));
  const job = { job_id: "1", kind: "header_crawl", state: "running" } as DurableJobDto;
  act(() => transfers.refresh());
  await act(async () => answers[0]({ jobs: [job] }));
  expect(host.textContent).toBe("running");
  // A list that was asked for before a click is older than what the click answered.
  act(() => transfers.reconcileJob({ ...job, state: "cancelled" }));
  await act(async () => answers[1]({ jobs: [job] }));
  expect(host.textContent).toBe("cancelled");
  expect(answers).toHaveLength(3);
});
