import type { ApiClient } from "../api";
import type { DecimalId, DurableJobDto, NewsgroupDto, ProviderDto } from "../contracts";
import type { WorkspaceSection } from "./AppShell";
import { relativeAge } from "./FileDetails";
import { isDownloadJob, jobFailureText, jobLabel, jobStateLabel, jobTitle } from "./JobList";
import { inventoryResponse, ReadStatus, useResource } from "./WorkspacePanels";
import { BookmarkIcon, CheckCircleIcon, ChevronRightIcon, CompassIcon, DownloadIcon, GroupsIcon,
  LayersIcon, SavedViewsIcon, UploadIcon, ZapIcon } from "./Icons";
import { Skeleton } from "./Skeleton";

type Resource<T> = { data: T | null; error: string; refresh: () => Promise<void> };
export interface HomeViewProps {
  client: ApiClient;
  providers: Resource<{ providers: ProviderDto[] }>;
  groups: Resource<{ groups: NewsgroupDto[] }>;
  jobs: readonly DurableJobDto[] | null;
  jobsError: string;
  offlineMode?: boolean;
  pauseAll?: boolean;
  onNavigate: (section: WorkspaceSection) => void;
  onViewJob: (job: DurableJobDto) => void;
  onProviders: () => void;
  onImportNzb: () => void;
}

const count = (jobs: readonly DurableJobDto[] | null, test: (job: DurableJobDto) => boolean) => jobs ? jobs.filter(test).length : null;
const show = (value: number | null | undefined) => value == null ? "—" : value.toLocaleString();

export function HomeView(props: HomeViewProps) {
  const { client, providers, groups, jobs } = props;
  const scopes = useResource(() => inventoryResponse(client.listVirtualScopes(), "scopes"));
  const searches = useResource(() => inventoryResponse(client.listSavedSearches(), "searches"));
  const bookmarks = useResource(() => inventoryResponse(client.listBookmarks(), "bookmarks"));
  const providerList = providers.data?.providers;
  const enabled = providerList?.filter(p => p.role !== "disabled").length;
  const followed = groups.data?.groups.filter(g => g.followed).length;
  const crawls = (state: DurableJobDto["state"]) => count(jobs, j => j.kind === "header_crawl" && j.state === state);
  const downloads = (state: DurableJobDto["state"]) => count(jobs, j => (j.kind === "file_download" || j.kind === "file_retrieve") && j.state === state);
  const failed = downloads("failed");
  const recent = jobs ? [...jobs].sort((a, b) => b.updated_at_utc - a.updated_at_utc).slice(0, 6) : null;
  // Not the sum of their files: two collections can list the same one.
  const withNew = scopes.data?.scopes.filter(s => s.new_since_reviewed_count).length;
  const next = providerList?.length === 0 ? { text: "Add your first Usenet provider to start indexing.", label: "Add provider", run: props.onProviders }
    : followed === 0 ? { text: "Follow a newsgroup and crawl its headers to fill your catalog.", label: "Follow a group", run: () => props.onNavigate("groups") }
    : null;
  return <div className="home-page">
    <section className="home-hero" aria-labelledby="home-hero-title">
      <div className="hero-copy">
        <h2 id="home-hero-title">No diggity. Just binaries.</h2>
        <p>Browse your newsgroups as photos, videos and archives. Preview first, then download what you want.</p>
        <div className="row-inline hero-actions">
          <button type="button" className="primary-btn" onClick={() => props.onNavigate("discover")}><CompassIcon size={18} />Discover</button>
          <button type="button" onClick={props.onImportNzb}><UploadIcon size={18} />Import NZB</button>
          <button type="button" onClick={() => props.onNavigate("groups")}><GroupsIcon size={18} />Manage groups</button>
        </div>
      </div>
      <img src="/branding/illustrations/01-onboarding-welcome.webp" alt="" width="720" height="540" />
    </section>
    {next && <div className="next-step" role="note"><ZapIcon /><p>{next.text}</p>
      <button type="button" className="primary-btn" onClick={next.run}>{next.label}</button></div>}
    <div className="home-cards">
      <article className="home-card" data-state={providerList && enabled && !props.offlineMode ? "ok" : "attention"}>
        <header><span className="home-card-icon"><CheckCircleIcon /></span><h2>Providers</h2></header>
        <p className="home-figure">{show(enabled)}<small> of {show(providerList?.length)} enabled</small></p>
        <p className="muted">{props.offlineMode ? "Offline mode is on. Nothing is loaded from your providers." : providers.error || (enabled ? "Ready to load posts." : "Enable a provider to load posts.")}</p>
        <button type="button" className="link-button" onClick={props.onProviders}>Provider settings <ChevronRightIcon size={16} /></button>
      </article>
      <article className="home-card">
        <header><span className="home-card-icon"><GroupsIcon /></span><h2>Groups</h2></header>
        <p className="home-figure">{show(followed)}<small> followed of {show(groups.data?.groups.length)}</small></p>
        <p className="muted">{groups.error || "Followed groups show up in Discover."}</p>
        <button type="button" className="link-button" onClick={() => props.onNavigate("groups")}>Open Groups <ChevronRightIcon size={16} /></button>
      </article>
      <article className="home-card" data-state={crawls("running") ? "busy" : undefined}>
        <header><span className="home-card-icon"><LayersIcon /></span><h2>Crawls</h2></header>
        <p className="home-figure">{show(crawls("running"))}<small> running · {show(crawls("queued"))} queued</small></p>
        <p className="muted">{props.jobsError || (props.pauseAll ? "Pause all is on. New work will not start." : "Crawls add new posts to your catalog.")}</p>
        <button type="button" className="link-button" onClick={() => props.onNavigate("groups")}>See them in Groups <ChevronRightIcon size={16} /></button>
      </article>
      <article className="home-card" data-state={failed ? "attention" : undefined}>
        <header><span className="home-card-icon"><DownloadIcon /></span><h2>Downloads</h2></header>
        <p className="home-figure">{show(downloads("running"))}<small> active · {show(downloads("queued"))} queued</small></p>
        <p className="muted">{failed ? `${failed} failed job${failed === 1 ? " needs" : "s need"} attention.` : downloads("paused") ? `${show(downloads("paused"))} paused.` : "Files you download are kept on this device."}</p>
        <button type="button" className="link-button" onClick={() => props.onNavigate("downloads")}>Open Downloads <ChevronRightIcon size={16} /></button>
      </article>
    </div>
    <div className="home-columns">
      <section className="panel">
        <div className="panel-heading"><h2>Recent activity</h2>
          <button type="button" className="link-button" onClick={() => props.onNavigate("queue")}>Open Queue <ChevronRightIcon size={16} /></button></div>
        {!recent && !props.jobsError && <Skeleton label="Loading jobs…" rows={6} />}
        {props.jobsError && <p role="alert">{props.jobsError}</p>}
        {recent?.length === 0 && <p className="empty-note">No jobs yet. Crawl a group or queue a download to see activity here.</p>}
        <ul className="activity-list">{recent?.map(job => <li key={job.job_id}>
          <button type="button" onClick={() => props.onViewJob(job)} aria-label={`${jobLabel(job)}: ${jobTitle(job)}, ${jobStateLabel(job.state)}. Show in ${isDownloadJob(job) ? "Queue" : "Groups"}`}>
            <span className="job-kind-icon" aria-hidden="true">{job.kind === "header_crawl" ? <GroupsIcon /> : job.kind === "grouping_refresh" ? <LayersIcon /> : <DownloadIcon />}</span>
            <span className="activity-text"><strong>{jobTitle(job)}</strong>
              <small>{jobTitle(job) !== jobLabel(job) && jobLabel(job) + " · "}{relativeAge(job.updated_at_utc)}{job.last_error ? " · " + jobFailureText(job) : ""}</small></span>
            <span className="state-pill" data-state={job.state}>{jobStateLabel(job.state)}</span></button></li>)}</ul>
      </section>
      <section className="panel">
        <div className="panel-heading"><h2>Saved views</h2>
          <button type="button" className="link-button" onClick={() => props.onNavigate("saved")}>Open Saved views <ChevronRightIcon size={16} /></button></div>
        <ReadStatus error={scopes.error} loading={false} retry={scopes.refresh} />
        <dl className="mini-stats">
          <div><dt><SavedViewsIcon size={18} />Saved searches</dt><dd>{show(searches.data?.searches.length)}</dd></div>
          <div><dt><BookmarkIcon size={18} />Bookmarks</dt><dd>{show(bookmarks.data?.bookmarks.length)}</dd></div>
          <div><dt><LayersIcon size={18} />Collections</dt><dd>{show(scopes.data?.scopes.length)}</dd></div>
          <div><dt><ZapIcon size={18} />Collections with new files</dt><dd>{show(withNew)}</dd></div>
        </dl>
      </section>
    </div>
  </div>;
}
