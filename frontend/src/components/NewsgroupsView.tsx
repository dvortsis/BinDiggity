import { useEffect, useId, useRef, useState } from "react";
import { errorText, type ApiClient } from "../api";
import type { DecimalId, DirectoryGroupEntryDto, DirectorySearchPageDto, GroupRemovalPlanDto, NewsgroupDto, ProviderDto } from "../contracts";
import { GroupCrawl } from "./GroupCrawl";
import { readBackText, RefreshSettings } from "./CrawlRefresh";
import { useCrawlQueue } from "./crawlQueue";
import { Modal } from "./interaction";
import { formatBytes, formatUtc } from "./format";
import { ChevronDownIcon, CompassIcon, RefreshIcon } from "./Icons";
import { useUndoNotice, type UndoNotice } from "./UndoToast";
import { useOperation } from "./FileDetails";
import { ReadStatus, useResource } from "./WorkspacePanels";

interface Props {
  onGroupRemoved?: () => void;
  onStatus?: (msg: string) => void;
  onUndoNotice?: (notice: UndoNotice) => void;
  client: ApiClient;
  providers: ProviderDto[] | null;
  groups: NewsgroupDto[] | null;
  error: string;
  refresh: () => void;
  onJobChanged: () => void;
  initialGroup?: string;
  initialProvider?: DecimalId;
  onBrowse: (id: DecimalId) => void;
  onProviders: () => void;
  onTransfers: (id: DecimalId) => void;
}

export function NewsgroupsView({ client, providers, groups, error, refresh, onJobChanged, initialGroup = "", initialProvider, onBrowse, onProviders, onTransfers, onGroupRemoved, onStatus, onUndoNotice }: Props) {
  const [tab, setTab] = useState<"catalog" | "directory">("catalog");
  const id = useId();
  const catalogTab = useRef<HTMLButtonElement>(null);
  const directoryTab = useRef<HTMLButtonElement>(null);
  function selectTab(next: typeof tab) {
    setTab(next);
    (next === "catalog" ? catalogTab : directoryTab).current?.focus();
  }
  const localUndo = useUndoNotice();
  const [status, setStatus] = useState("");
  const [remove, setRemove] = useState<NewsgroupDto | null>(null);
  const [search, setSearch] = useState("");
  const [name, setName] = useState(initialGroup);
  const [crawlGroup, setCrawlGroup] = useState(initialGroup);
  const [follow, setFollow] = useState<Awaited<ReturnType<ApiClient["createGroup"]>> | null>(null);
  const [job, setJob] = useState<DecimalId | null>(null);
  const operation = useOperation();
  const crawl = useCrawlQueue(client);
  const catalogOperation = useOperation();
  const [nameError, setNameError] = useState("");
  const schedule = useResource(() => client.getWorkSchedule());
  const { refresh: refreshSchedule } = schedule;
  useEffect(() => {
    if (groups) void refreshSchedule();
    const timer = window.setInterval(() => { if (!document.hidden) void refreshSchedule(); }, 15_000);
    return () => window.clearInterval(timer);
  }, [refreshSchedule, groups]);
  const readBack = new Map(schedule.data?.groups.map(g => [g.group_id, readBackText(g)]));
  const active = providers?.filter(p => p.role !== "disabled");
  const term = search.trim().toLowerCase();
  const visible = groups?.filter(g => g.group_name.toLowerCase().includes(term) ||
    g.description?.toLowerCase().includes(term) || g.group_id === term.replace(/^#/, ""));
  async function toggleFollow(groupId: DecimalId, groupName: string, followed: boolean) {
    await client.setGroupFollowed(groupId, !followed);
    if (followed) {
      (onUndoNotice ?? localUndo.onUndoNotice)({ message: `Unfollowed ${groupName}.`, onUndo: async () => {
        await client.setGroupFollowed(groupId, true);
        refresh();
      } });
    }
    if (follow?.group.group_id === groupId) { setFollow(null); setJob(null); crawl.dismiss(); }
    setCrawlGroup("");
    refresh();
  }
  return <div className="groups-view">
    <ReadStatus error={error} retry={refresh} loading={!providers || !groups} />
    <div role="tablist" aria-label="Newsgroups" className="tablist section-tabs" onKeyDown={event => {
      if (event.ctrlKey || event.shiftKey || event.altKey || event.metaKey) return;
      if (!["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key)) return;
      event.preventDefault();
      if (event.key === "Home") selectTab("catalog");
      else if (event.key === "End") selectTab("directory");
      else selectTab(tab === "catalog" ? "directory" : "catalog");
    }}>
      {(["catalog", "directory"] as const).map(key => <button key={key} id={id + key} role="tab"
        ref={key === "catalog" ? catalogTab : directoryTab} aria-selected={tab === key} tabIndex={tab === key ? 0 : -1}
        aria-controls={id + key + "-panel"} onClick={() => selectTab(key)}>
        {key === "catalog" ? "Your groups" : "Find groups"}</button>)}
    </div>
    <div role="tabpanel" hidden={tab !== "directory"} id={id + "directory-panel"} aria-labelledby={id + "directory"}>
      {tab === "directory" && <Directory {...{client, refresh, onJobChanged, onBrowse, onStatus, onTransfers}} providers={active ?? []} />}
    </div>
    <div role="tabpanel" hidden={tab !== "catalog"} id={id + "catalog-panel"} aria-labelledby={id + "catalog"} className="groups-own">
    <section className="panel" aria-label="Your groups">{(groups?.length ?? 0) > 5 && <label className="group-search field"><span className="visually-hidden">Search groups</span><input type="search" placeholder="Search your groups" value={search} onChange={e => setSearch(e.target.value)} /></label>}
      {visible && (visible.length ? <ul className="member-list">{visible.map(g => <li key={g.group_id} className="group-row">
        <GroupMetadata group={g} providers={providers} readBack={g.followed ? readBack.get(g.group_id) : ""} />
        <div className="row-actions">
          <button type="button" aria-label={`Browse group ${g.group_name}`} onClick={() => onBrowse(g.group_id)}><CompassIcon size={16} />Browse</button>
          {!!active?.length && <button type="button" aria-label={`Crawl ${g.group_name}`} aria-expanded={crawlGroup === g.group_name}
            onClick={() => setCrawlGroup(crawlGroup === g.group_name ? "" : g.group_name)}><RefreshIcon size={16} />Crawl…</button>}
          <button type="button" className="quiet-btn" aria-label={(g.followed ? "Unfollow " : "Follow ") + g.group_name} disabled={catalogOperation.busy}
            onClick={() => catalogOperation.run(() => toggleFollow(g.group_id, g.group_name, g.followed))}>{g.followed ? "Unfollow" : "Follow"}</button>
          <button type="button" className="quiet-btn" data-danger aria-label={"Remove " + g.group_name} onClick={event => { event.currentTarget.focus(); setRemove(g); }}>Remove…</button>
        </div>
        {!!active?.length && crawlGroup === g.group_name && <GroupCrawl client={client} group={g} providers={active} {...{ refresh, onJobChanged, onTransfers }} />}
      </li>)}</ul> : <p className="empty-note">{groups?.length ? "No group matches." : "No groups yet. Find one on the Find groups tab, or add one by name."}</p>)}
      {catalogOperation.error && <p role="alert">{catalogOperation.error}</p>}
      {groups?.length === 0 && !!active?.length && <button className="primary-btn" onClick={() => selectTab("directory")}>Find groups</button>}
    </section>
    <section className="panel" aria-labelledby={id + "-add"}><h2 id={id + "-add"}>Add a group by name</h2>
      {active?.length === 0 && <p>Add a provider before you follow a newsgroup. <button type="button" onClick={onProviders}>Provider settings</button></p>}
      {!!active?.length && <form aria-label="Add and follow a group" onSubmit={e => {
        e.preventDefault();
        const form = e.currentTarget, data = new FormData(form);
        void operation.run(async () => {
          const result = await client.createGroup({ endpoint_id: String(data.get("provider")), group_name: String(data.get("group")).trim(), followed: true });
          setFollow(result); setJob(null); crawl.dismiss(); form.reset(); setName(""); refresh();
        });
      }}><fieldset className="field-row" disabled={operation.busy}>
        <label>Provider<select name="provider" defaultValue={initialProvider}>{active.map(p => <option key={p.endpoint_id} value={p.endpoint_id}>{p.name}</option>)}</select></label>
        <label>Newsgroup name<input name="group" value={name} aria-invalid={!!nameError || undefined}
          aria-describedby={nameError ? id + "-name-error" : undefined} onInvalid={e => setNameError(e.currentTarget.validationMessage)}
          onChange={e => { setName(e.target.value); setNameError(""); }} required pattern="\S+" placeholder="alt.binaries.example" /></label>
        {nameError && <p id={id + "-name-error"} role="alert">{nameError}</p>}
        <button className="primary-btn">Follow</button></fieldset></form>}
      {follow && <p>Following {follow.group.group_name}. <button aria-label={"Crawl now " + follow.group.group_name} disabled={operation.busy || !!job} onClick={() => operation.run(async () => {
        await crawl.queue(follow, { refresh: true }, queued => { setJob(queued.job_id); onJobChanged(); });
      })}>Crawl now</button></p>}
      {crawl.prompt}
      {job && <><button type="button" onClick={() => onTransfers(job)}>Show in Queue</button>
        {follow && <button onClick={() => onBrowse(follow.group.group_id)}>Browse {follow.group.group_name}</button>}</>}
      {operation.error && <p role="alert">{operation.error}</p>}
    </section>
    {schedule.data && <section className="panel" aria-labelledby={id + "-refresh"}><h2 id={id + "-refresh"}>Automatic refresh</h2>
      <RefreshSettings client={client} data={schedule.data} onSaved={schedule.setData} /></section>}
    </div>
    {remove && <Removal client={client} group={remove} close={() => setRemove(null)} onRemoved={message => {
      if (follow?.group.group_id === remove.group_id) { setFollow(null); setJob(null); crawl.dismiss(); }
      setRemove(null); refresh(); onJobChanged(); onGroupRemoved?.(); onStatus?.(message);
      if (!onStatus) setStatus(message);
    }} />}
    {localUndo.toast}
    {status && <p role="status">{status}</p>}
    </div>;
}

const fileTypes = [["photos", "photo"], ["videos", "video"], ["archives", "archive"], ["unidentified", ""]] as const;

const compactHeaders = new Intl.NumberFormat("en", { notation: "compact", maximumFractionDigits: 1 });

function formatHeaderCount(count: number) {
  return count >= 1000 ? compactHeaders.format(count) : count.toLocaleString();
}

function GroupMetadata({ group, providers, readBack }: { group: NewsgroupDto | DirectoryGroupEntryDto; providers?: ProviderDto[] | null; readBack?: string }) {
  const stats = group.catalog_stats;
  const count = group.estimated_articles;
  const carriers = providers?.filter(p => group.endpoint_ids?.includes(p.endpoint_id));
  return <>
    <div className="group-identity">
      <div className="group-name"><strong>{group.group_name}</strong>
        {group.followed ? <span className="badge badge-success">Followed</span> : providers && <span className="badge">Not followed</span>}</div>
      {group.description?.trim() && <p className="group-description">{group.description}</p>}
    </div>
    <div className="group-facts">
      {count != null && <span className="item-count" title={count.toLocaleString() + " headers"}><b>{formatHeaderCount(count)}</b> headers</span>}
      {stats && fileTypes.filter(([key]) => stats[key] > 0).map(([key, label]) =>
        <span key={key} className="item-count"><b>{stats[key].toLocaleString()}</b> {stats[key] === 1 && label ? label : key}</span>)}
      {!!carriers?.length && <span>On {carriers.map(p => p.name).join(", ")}</span>}
      {readBack && <span>{readBack}</span>}
    </div>
  </>;
}

type DirectoryOptions = Parameters<ApiClient["searchGroupDirectory"]>[0];
const pageSize = 25;

function Directory({ client, providers, refresh, onJobChanged, onBrowse, onStatus, onTransfers }: Pick<Props,
  "client" | "refresh" | "onJobChanged" | "onBrowse" | "onStatus" | "onTransfers"> & { providers: ProviderDto[] }) {
  const [options, setOptions] = useState<DirectoryOptions>({ sort: "estimated_articles_desc", offset: 0 });
  const [search, setSearch] = useState("");
  const [wildmat, setWildmat] = useState("");
  const [descriptions, setDescriptions] = useState(false);
  const [page, setPage] = useState<DirectorySearchPageDto | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [revision, setRevision] = useState(0);
  const [queued, setQueued] = useState<DecimalId | null>(null);
  const op = useOperation();
  const endpoint = providers.some(p => p.endpoint_id === options.endpoint_id) ? options.endpoint_id : undefined;
  const offset = options.offset ?? 0;
  function filter(update: DirectoryOptions) {
    setOptions(current => ({ ...current, offset: 0, ...update }));
  }
  useEffect(() => {
    const timer = window.setTimeout(() => {
      const q = search.trim() || undefined;
      setOptions(current => current.q === q ? current : { ...current, q, offset: 0 });
    }, 250);
    return () => window.clearTimeout(timer);
  }, [search]);
  useEffect(() => {
    let current = true;
    // The groups already shown stay until the answer is there.
    setLoading(true); setError("");
    client.searchGroupDirectory({ ...options, endpoint_id: endpoint, limit: pageSize }).then(result => {
      if (!current) return;
      if (offset > 0 && offset >= result.total) {
        setOptions(value => ({ ...value, offset: Math.max(0, Math.floor((result.total - 1) / pageSize) * pageSize) }));
      } else { setPage(result); setLoading(false); }
    }).catch(reason => { if (current) { setError(errorText(reason, "The list of groups could not be read.")); setLoading(false); } });
    return () => { current = false; };
  }, [client, options, endpoint, offset, revision]);
  function providerFor(g: DirectoryGroupEntryDto) {
    return endpoint ?? g.endpoint_ids.find(id => providers.some(p => p.endpoint_id === id));
  }
  const largeCrawl = useCrawlQueue(client);
  function act(g: DirectoryGroupEntryDto, crawl: boolean) {
    largeCrawl.dismiss();
    return op.run(async () => {
      const provider = providerFor(g);
      if (crawl || !g.group_id) {
        if (!provider) throw new Error("Choose an active provider for this group.");
        const followed = await client.createGroup({ group_name: g.group_name, endpoint_id: provider, followed: true });
        refresh();
        setRevision(value => value + 1);
        if (crawl) {
          await largeCrawl.queue(followed, { refresh: true }, job => {
            setQueued(job.job_id); onJobChanged();
            onStatus?.(`Queued a crawl for ${g.group_name}.`);
          });
          return;
        }
      } else {
        await client.setGroupFollowed(g.group_id, !g.followed);
        refresh(); setRevision(value => value + 1);
      }
      onStatus?.(`${g.followed ? "Unfollowed" : "Following"} ${g.group_name}.`);
    });
  }
  return <section className="panel group-directory">
    <div className="panel-toolbar">
      <label className="directory-search"><span className="visually-hidden">Search all groups</span><input type="search" placeholder="Search by name or description" value={search} onChange={e => setSearch(e.target.value)} /></label>
      {providers.length > 1 && <label className="pill pill-select"><span className="pill-label">Provider</span><select aria-label="Provider" value={endpoint ?? ""} disabled={op.busy} onChange={e => filter({ endpoint_id: e.target.value || undefined })}>
        <option value="">All</option>
        {providers.map(p => <option key={p.endpoint_id} value={p.endpoint_id}>{p.name}</option>)}</select><ChevronDownIcon size={16} /></label>}
      <label className="pill pill-select"><span className="pill-label">Show</span><select aria-label="Show" value={options.followed_only ? "followed" : options.crawled_only ? "indexed" : "all"}
        onChange={e => filter({ followed_only: e.target.value === "followed", crawled_only: e.target.value === "indexed" })}>
        <option value="all">All groups</option><option value="followed">Followed</option><option value="indexed">Already crawled</option></select><ChevronDownIcon size={16} /></label>
      <label className="pill pill-select"><span className="pill-label">Sort</span><select aria-label="Sort by" value={options.sort} onChange={e => filter({ sort: e.target.value as DirectoryOptions["sort"] })}>
        <option value="estimated_articles_desc">Most headers</option><option value="name_asc">Name, A–Z</option>
        <option value="indexed_files_desc">Most files in your catalog</option></select><ChevronDownIcon size={16} /></label>
    </div>
    <details className="directory-sync" open={page !== null && page.last_synced_utc == null ? true : undefined}>
      <summary>Update the list{page?.last_synced_utc != null && <span className="muted">Last updated {formatUtc(page.last_synced_utc)}</span>}</summary>
      <div className="field-row">
        <label>Only names like (optional)<input value={wildmat} onChange={e => setWildmat(e.target.value)} placeholder="alt.binaries.*" /></label>
        <label className="check-row"><input type="checkbox" checked={descriptions} onChange={e => setDescriptions(e.target.checked)} /> Also load descriptions (slower)</label>
        <button type="button" disabled={op.busy || !providers.length} onClick={() => op.run(async () => {
          await client.syncGroupDirectory({ endpoint_id: endpoint, wildmat: wildmat.trim() || undefined, include_descriptions: descriptions });
          setRevision(value => value + 1);
        })}>{op.busy ? "Updating…" : "Update now"}</button>
        <small>Loads the names of all newsgroups from {endpoint ? providers.find(p => p.endpoint_id === endpoint)?.name : "your providers"}.</small>
      </div></details>
    {op.error && <p role="alert">{op.error}</p>}
    {queued && <div><button type="button" onClick={() => onTransfers(queued)}>Show the crawl in Queue</button></div>}
    {error ? <p role="alert">{error} <button onClick={() => setRevision(v => v + 1)}>Retry</button></p> :
      !page ? <p role="status">Loading groups…</p> : <>
        {page.items.length ? <ul className="member-list" aria-busy={loading}>{page.items.map(g => <li className="group-row group-row-compact" key={g.group_name}>
          <GroupMetadata group={g} />
          <div className="row-actions">
            {g.group_id && <button onClick={() => onBrowse(g.group_id!)}>Browse</button>}
            <button aria-label={(g.followed ? "Crawl now " : "Follow and crawl ") + g.group_name} disabled={op.busy || !providerFor(g)} onClick={() => act(g, true)}>{g.followed ? "Crawl now" : "Follow and crawl"}</button>
            <button type="button" className={g.followed ? "quiet-btn" : undefined} aria-label={(g.followed ? "Unfollow " : "Follow ") + g.group_name} disabled={op.busy || (!g.group_id && (g.followed || !providerFor(g)))}
              onClick={() => act(g, false)}>{g.followed ? "Unfollow" : "Follow"}</button>
          </div>
          {largeCrawl.pendingGroup === g.group_name && largeCrawl.prompt}
        </li>)}</ul> : <p className="empty-note">No group matches. Update the list if you have not done so yet.</p>}
        <nav className="pager" aria-label="Directory pages"><button disabled={offset === 0} onClick={() => filter({ offset: offset - pageSize })}>Previous</button>
          <span>{page.total ? `${offset + 1}–${offset + page.items.length} of ${page.total.toLocaleString()}` : "0 groups"}</span>
          <button disabled={offset + pageSize >= page.total} onClick={() => filter({ offset: offset + pageSize })}>Next</button></nav>
      </>}
  </section>;
}

function Removal({ client, group, close, onRemoved }: { client: ApiClient; group: NewsgroupDto; close: () => void; onRemoved: (msg: string) => void }) {
  const [plan, setPlan] = useState<GroupRemovalPlanDto | null>(null);
  const [error, setError] = useState("");
  const [attempt, retry] = useState(0);
  const [local, setLocal] = useState(false);
  const [override, setOverride] = useState(false);
  const title = useId();
  const op = useOperation();
  useEffect(() => {
    let current = true;
    client.planGroupRemoval(group.group_id).then(result => { if (current) setPlan(result); })
      .catch(reason => { if (current) setError(errorText(reason, "Could not count what would be removed.")); });
    return () => { current = false; };
  }, [client, group.group_id, attempt]);
  return <Modal className="app-dialog" aria-labelledby={title} aria-busy={op.busy} onDismiss={() => { if (!op.busy) close(); }}>
    <h2 id={title}>Remove {group.group_name}?</h2>
    {!plan && !error && <p role="status">Counting what would be removed…</p>}
    {plan && <>
      <dl className="stat-grid">{[
        ["Files to remove from the catalog", plan.exclusive_files], ["Articles to remove", plan.exclusive_articles],
        ["Sets left empty", plan.emptied_sets], ["Files kept because other groups have them", plan.shared_files_preserved],
        ["Running jobs to cancel", plan.active_jobs], ["Protected files", plan.protected_files],
        ["Bookmarked files", plan.bookmarked_files], ["Downloaded files", plan.local_copies_count && `${plan.local_copies_count.toLocaleString()} (${formatBytes(plan.local_copies_bytes)})`],
      ].filter(([, count], i) => !i || count).map(([label, count]) => <div className="stat-row" key={label}><dt>{label}</dt><dd>{count.toLocaleString()}</dd></div>)}</dl>
      {plan.local_copies_count > 0 && <label className="check-row"><input type="checkbox" disabled={op.busy} checked={local} onChange={e => setLocal(e.target.checked)} /> Also delete the downloaded files from disk</label>}
      {(plan.protected_files > 0 || plan.bookmarked_files > 0) && <label className="check-row"><input type="checkbox" disabled={op.busy} checked={override}
        onChange={e => setOverride(e.target.checked)} /> Also remove protected and bookmarked files</label>}
    </>}
    {op.busy && <p role="status">Removing the group…</p>}
    {(error || op.error) && <p role="alert">{error || op.error} {error && <button onClick={() => { setError(""); retry(n => n + 1); }}>Retry</button>}</p>}
    <div className="dialog-actions"><button disabled={op.busy} onClick={close}>Cancel</button>
      <button className="danger-btn" disabled={!plan || op.busy} onClick={() => op.run(async () => {
        const outcome = await client.removeGroup(group.group_id, { confirmed: true, delete_local_copies: local, override_protections: override });
        const failed = outcome.failed_local_paths?.length;
        onRemoved(`Removed ${group.group_name}.` + (failed ? ` ${failed} downloaded files could not be deleted.` : ""));
      })}>Remove group</button></div>
  </Modal>;
}
