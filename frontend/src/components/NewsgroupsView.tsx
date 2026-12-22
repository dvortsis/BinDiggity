import { useEffect, useId, useRef, useState } from "react";
import { errorText, type ApiClient } from "../api";
import type { CrawlDirection, DecimalId, DirectoryGroupEntryDto, DirectorySearchPageDto, GroupRemovalPlanDto, NewsgroupDto, ProviderDto } from "../contracts";
import { useCrawlQueue, type CrawlOptions, type FollowResult } from "./crawlQueue";
import { Modal } from "./interaction";
import { formatBytes } from "./StorageBackupPanel";
import { useUndoNotice, type UndoNotice } from "./UndoToast";
import { useOperation } from "./FileDetails";
import { ReadStatus } from "./WorkspacePanels";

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

const crawlWindows = [[50000, "50K"], [250000, "250K"], [1000000, "1M"]] as const;

function GroupCrawl({ client, group, providers, onJobChanged, onTransfers, refresh }: Pick<Props,
  "client" | "onJobChanged" | "onTransfers" | "refresh"> & { group: NewsgroupDto; providers: ProviderDto[] }) {
  const [provider, setProvider] = useState(providers[0].endpoint_id);
  const [confirmed, setConfirmed] = useState<FollowResult | null>(null);
  const [job, setJob] = useState<{ id: DecimalId; direction: CrawlDirection } | null>(null);
  const [preset, setPreset] = useState(group.followed ? "new" : "50000");
  const [rangeStart, setRangeStart] = useState("");
  const [rangeEnd, setRangeEnd] = useState("");
  const [backfillCount, setBackfillCount] = useState(50000);
  const rangeErrorId = useId();
  const op = useOperation();
  const crawl = useCrawlQueue(client);
  const available = providers.some(p => p.endpoint_id === provider);
  const followed = group.followed || !!confirmed;
  const start = Number(rangeStart), end = Number(rangeEnd);
  const startValid = Number.isSafeInteger(start) && start >= 1;
  const endValid = Number.isSafeInteger(end) && end >= 1 && (!startValid || end >= start);
  const rangeInvalid = preset === "custom" && (!startValid || !endValid);

  function enqueue(options: CrawlOptions) {
    return op.run(async () => {
      const follow = confirmed ?? await client.createGroup({ endpoint_id: provider, group_name: group.group_name, followed: true });
      setConfirmed(follow);
      if (!group.followed) refresh();
      await crawl.queue(follow, options, queued => {
        setJob({ id: queued.job_id, direction: options.direction ?? "forward" });
        onJobChanged();
      });
    });
  }

  function crawlForward() {
    if (rangeInvalid) return;
    if (preset === "custom") return enqueue({ range_start: start, range_end: end });
    if (preset === "new") return enqueue({});
    if (preset === "full") return enqueue({ backfill: true, initial_window: 0 });
    return enqueue({ initial_window: Number(preset) });
  }

  return <div className="group-crawl"><div className="field-row"><label>Provider <select value={available ? provider : ""} disabled={op.busy}
    onChange={e => { setProvider(e.target.value); setConfirmed(null); setJob(null); crawl.dismiss(); }}>
    {!available && <option value="">Choose a provider</option>}
    {providers.map(p => <option key={p.endpoint_id} value={p.endpoint_id}>{p.name}</option>)}</select></label>
    <label>Window preset <select value={preset} disabled={op.busy} onChange={e => { setPreset(e.target.value); setJob(null); crawl.dismiss(); }}>
      {group.followed && <option value="new">New since last crawl</option>}
      {crawlWindows.map(([count, label]) => <option key={count} value={count}>Recent {label}</option>)}
      <option value="full">Full group</option><option value="custom">Custom range</option>
    </select></label>
    {preset === "custom" && <>
      <label>Range start <input type="number" min="1" required value={rangeStart} disabled={op.busy}
        aria-invalid={!startValid} aria-describedby={!startValid ? rangeErrorId : undefined}
        onChange={e => { setRangeStart(e.target.value); setJob(null); }} /></label>
      <label>Range end <input type="number" min={startValid ? start : 1} required value={rangeEnd} disabled={op.busy}
        aria-invalid={!endValid} aria-describedby={!endValid ? rangeErrorId : undefined}
        onChange={e => { setRangeEnd(e.target.value); setJob(null); }} /></label>
      {rangeInvalid && <small id={rangeErrorId}>Enter whole article numbers starting at 1. Range end must be at least range start.</small>}
    </>}
    <button aria-label={(followed ? "Crawl Now " : "Follow and Crawl ") + group.group_name}
      disabled={!available || op.busy || rangeInvalid || job?.direction === "forward"} onClick={crawlForward}>
      {followed ? "Crawl Now" : "Follow and Crawl"}</button></div>
    {followed && <div className="field-row">
      <label>Older header count <select value={backfillCount} disabled={op.busy} onChange={e => { setBackfillCount(Number(e.target.value)); setJob(null); }}>
        {crawlWindows.map(([count, label]) => <option key={count} value={count}>{label}</option>)}
      </select></label>
      <button aria-label={"Crawl older headers " + group.group_name} disabled={!available || op.busy || job?.direction === "backward"}
        onClick={() => enqueue({ direction: "backward", backfill_count: backfillCount })}>Crawl older headers</button>
    </div>}
    {crawl.prompt}
    {job && <div><button onClick={() => onTransfers(job.id)}>View job {job.id} in Queue</button></div>}
    {op.error && <p role="alert">{op.error}</p>}</div>;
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
        {key === "catalog" ? "Followed & Cataloged" : "Group Directory"}</button>)}
    </div>
    <div role="tabpanel" hidden={tab !== "directory"} id={id + "directory-panel"} aria-labelledby={id + "directory"}>
      {tab === "directory" && <Directory {...{client, refresh, onJobChanged, onBrowse, onStatus, onTransfers}} providers={active ?? []} />}
    </div>
    <div role="tabpanel" hidden={tab !== "catalog"} id={id + "catalog-panel"} aria-labelledby={id + "catalog"} className="section-columns">
    <section className="panel panel-main"><h2>Cataloged newsgroups</h2>
      <label className="group-search field">Search groups<input type="search" placeholder="Filter by group name or description…" value={search} onChange={e => setSearch(e.target.value)} /></label>
      {visible && (visible.length ? <ul className="member-list">{visible.map(g => <li key={g.group_id} className="group-row">
        <GroupMetadata group={g} providers={providers} />
        <div className="row-actions">
          <button className="primary-btn" aria-label={`Browse group ${g.group_name}`} onClick={() => onBrowse(g.group_id)}>Browse Group</button>
          {!!active?.length && <button aria-expanded={crawlGroup === g.group_name}
            onClick={() => setCrawlGroup(crawlGroup === g.group_name ? "" : g.group_name)}>Crawl options</button>}
          <button aria-label={(g.followed ? "Unfollow " : "Follow ") + g.group_name} disabled={catalogOperation.busy}
            onClick={() => catalogOperation.run(() => toggleFollow(g.group_id, g.group_name, g.followed))}>{g.followed ? "Unfollow" : "Follow"}</button>
          <button className="danger-btn" aria-label={"Remove & Delete… " + g.group_name} onClick={event => { event.currentTarget.focus(); setRemove(g); }}>Remove &amp; Delete…</button>
        </div>
        {!!active?.length && crawlGroup === g.group_name && <GroupCrawl client={client} group={g} providers={active} {...{ refresh, onJobChanged, onTransfers }} />}
      </li>)}</ul> : <p className="empty-note">{groups?.length ? "No matching groups." : "No cataloged newsgroups."}</p>)}
      {catalogOperation.error && <p role="alert">{catalogOperation.error}</p>}
      {groups?.length === 0 && !!active?.length && <button className="primary-btn" onClick={() => selectTab("directory")}>Browse Group Directory</button>}
    </section>
    <section className="panel"><h2>Add &amp; Follow Group</h2>
      {active?.length === 0 && <p>Configure an active provider to follow a newsgroup. <button onClick={onProviders}>Open Settings → Providers</button></p>}
      {!!active?.length && <form aria-label="Add and follow a group" onSubmit={e => {
        e.preventDefault();
        const form = e.currentTarget, data = new FormData(form);
        void operation.run(async () => {
          const result = await client.createGroup({ endpoint_id: String(data.get("provider")), group_name: String(data.get("group")).trim(), followed: true });
          setFollow(result); setJob(null); crawl.dismiss(); form.reset(); setName(""); refresh();
        });
      }}><fieldset className="provider-fields" disabled={operation.busy}>
        <label>Provider<select name="provider" defaultValue={initialProvider}>{active.map(p => <option key={p.endpoint_id} value={p.endpoint_id}>{p.name}</option>)}</select></label>
        <label>Newsgroup name<input name="group" value={name} aria-invalid={!!nameError || undefined}
          aria-describedby={nameError ? id + "-name-error" : undefined} onInvalid={e => setNameError(e.currentTarget.validationMessage)}
          onChange={e => { setName(e.target.value); setNameError(""); }} required pattern="\S+" placeholder="alt.binaries.example" /></label>
        {nameError && <p id={id + "-name-error"} role="alert">{nameError}</p>}
        <button className="primary-btn">Add &amp; Follow Group</button></fieldset></form>}
      {follow && <p>Following {follow.group.group_name}. <button aria-label={"Crawl Now " + follow.group.group_name} disabled={operation.busy || !!job} onClick={() => operation.run(async () => {
        await crawl.queue(follow, {}, queued => { setJob(queued.job_id); onJobChanged(); });
      })}>Crawl Now</button></p>}
      {crawl.prompt}
      {job && <><button onClick={() => onTransfers(job)}>View job {job} in Queue</button>
        {follow && <button onClick={() => onBrowse(follow.group.group_id)}>Browse {follow.group.group_name}</button>}</>}
      {operation.error && <p role="alert">{operation.error}</p>}
    </section></div>
    {remove && <Removal client={client} group={remove} close={() => setRemove(null)} onRemoved={message => {
      if (follow?.group.group_id === remove.group_id) { setFollow(null); setJob(null); crawl.dismiss(); }
      setRemove(null); refresh(); onJobChanged(); onGroupRemoved?.(); onStatus?.(message);
      if (!onStatus) setStatus(message);
    }} />}
    {localUndo.toast}
    {status && <p role="status">{status}</p>}
    </div>;
}

const fileTypes = [["photos", "photos"], ["videos", "videos"], ["archives", "archives"], ["unidentified", "unidentified"]] as const;

const compactHeaders = new Intl.NumberFormat("en", { notation: "compact", maximumFractionDigits: 1 });

function formatHeaderCount(count: number) {
  return count >= 1000 ? compactHeaders.format(count) : count.toLocaleString();
}

function GroupMetadata({ group, providers }: { group: NewsgroupDto | DirectoryGroupEntryDto; providers?: ProviderDto[] | null }) {
  const stats = group.catalog_stats;
  const count = group.estimated_articles;
  const carriers = providers?.filter(p => group.endpoint_ids?.includes(p.endpoint_id));
  return <>
    <div className="group-identity">
      <div className="group-name"><strong>{group.group_name}</strong>
        {group.followed && <span className="badge badge-success">Followed</span>}</div>
      {group.description?.trim() && <p className="group-description">{group.description}</p>}
    </div>
    <div className="group-facts">
      {count != null && <span className="item-count" title={count.toLocaleString() + " headers"}><b>{formatHeaderCount(count)}</b> headers</span>}
      {stats && fileTypes.filter(([key]) => stats[key] > 0).map(([key, label]) =>
        <span key={key} className="item-count"><b>{stats[key].toLocaleString()}</b> {label}</span>)}
      {!!carriers?.length && <span>{carriers.map(p => p.name).join(", ")}</span>}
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
    setPage(null); setError("");
    client.searchGroupDirectory({ ...options, endpoint_id: endpoint, limit: pageSize }).then(result => {
      if (!current) return;
      if (offset > 0 && offset >= result.total) {
        setOptions(value => ({ ...value, offset: Math.max(0, Math.floor((result.total - 1) / pageSize) * pageSize) }));
      } else setPage(result);
    }).catch(reason => { if (current) setError(errorText(reason, "Directory search failed.")); });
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
          await largeCrawl.queue(followed, {}, job => {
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
  return <section className="panel group-directory"><div className="group-toolbar">
    <div className="field-row">
      <label>Provider <select value={endpoint ?? ""} disabled={op.busy} onChange={e => filter({ endpoint_id: e.target.value || undefined })}>
        <option value="">All synced providers</option>
        {providers.map(p => <option key={p.endpoint_id} value={p.endpoint_id}>{p.name}</option>)}</select></label>
      <label>Group pattern (optional) <input value={wildmat} onChange={e => setWildmat(e.target.value)} placeholder="alt.binaries.*" /></label>
      <label className="check-row"><input type="checkbox" checked={descriptions} onChange={e => setDescriptions(e.target.checked)} /> Fetch group descriptions (slower)</label>
      <button disabled={op.busy || !providers.length} onClick={() => op.run(async () => {
        await client.syncGroupDirectory({ endpoint_id: endpoint, wildmat: wildmat.trim() || undefined, include_descriptions: descriptions });
        setRevision(value => value + 1);
      })}>Sync Directory</button>
      {page?.last_synced_utc != null && <small>Last synced {new Date(page.last_synced_utc * 1000).toLocaleString()}</small>}
    </div>
    <div className="field-row">
      <label>Search directory <input type="search" placeholder="Name or description" value={search} onChange={e => setSearch(e.target.value)} /></label>
      <label>Sort by <select value={options.sort} onChange={e => filter({ sort: e.target.value as DirectoryOptions["sort"] })}>
        <option value="estimated_articles_desc">Most headers</option><option value="name_asc">Name A–Z</option>
        <option value="indexed_files_desc">Most indexed files</option></select></label>
      <label className="check-row"><input type="checkbox" checked={!!options.followed_only} onChange={e => filter({ followed_only: e.target.checked })} /> Followed only</label>
      <label className="check-row"><input type="checkbox" checked={!!options.crawled_only} onChange={e => filter({ crawled_only: e.target.checked })} /> Indexed only</label>
    </div></div>
    {op.error && <p role="alert">{op.error}</p>}
    {queued && <div><button onClick={() => onTransfers(queued)}>View job {queued} in Queue</button></div>}
    {error ? <p role="alert">{error} <button onClick={() => setRevision(v => v + 1)}>Retry search</button></p> :
      !page ? <p role="status">Searching directory…</p> : <>
        {page.items.length ? <ul className="member-list">{page.items.map(g => <li className="group-row group-row-compact" key={g.group_name}>
          <GroupMetadata group={g} />
          <div className="row-actions">
            {g.group_id && <button onClick={() => onBrowse(g.group_id!)}>Browse Group</button>}
            <button aria-label={(g.followed ? "Crawl Now " : "Follow & Crawl ") + g.group_name} disabled={op.busy || !providerFor(g)} onClick={() => act(g, true)}>{g.followed ? "Crawl Now" : "Follow & Crawl"}</button>
            <button aria-label={(g.followed ? "Unfollow " : "Follow ") + g.group_name} disabled={op.busy || (!g.group_id && (g.followed || !providerFor(g)))}
              onClick={() => act(g, false)}>{g.followed ? "Unfollow" : "Follow"}</button>
          </div>
          {largeCrawl.pendingGroup === g.group_name && largeCrawl.prompt}
        </li>)}</ul> : <p className="empty-note">No matching directory groups.</p>}
        <nav className="pager" aria-label="Directory pages"><button disabled={offset === 0} onClick={() => filter({ offset: offset - pageSize })}>Prev</button>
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
      .catch(reason => { if (current) setError(errorText(reason, "Could not load the removal plan.")); });
    return () => { current = false; };
  }, [client, group.group_id, attempt]);
  return <Modal className="group-removal" aria-labelledby={title} aria-busy={op.busy} onDismiss={() => { if (!op.busy) close(); }}>
    <h2 id={title}>Remove {group.group_name}?</h2>
    {!plan && !error && <p role="status">Loading removal plan…</p>}
    {plan && <>
      <dl>{[
        ["Exclusive files to delete", plan.exclusive_files], ["Exclusive articles to delete", plan.exclusive_articles],
        ["Sets emptied", plan.emptied_sets], ["Cross-posted files preserved", plan.shared_files_preserved],
        ["Active jobs to cancel", plan.active_jobs], ["Protected files", plan.protected_files],
        ["Bookmarked files", plan.bookmarked_files], ["Local downloads", `${plan.local_copies_count.toLocaleString()} (${formatBytes(plan.local_copies_bytes)})`],
      ].map(([label, count]) => <div key={label}><dt>{label}</dt><dd>{count.toLocaleString()}</dd></div>)}</dl>
      <p className="muted">Cross-posted files and NZB-imported sources in other groups are preserved.</p>
      <label className="check-row"><input type="checkbox" disabled={op.busy} checked={local} onChange={e => setLocal(e.target.checked)} /> Also delete downloaded files on disk</label>
      {plan.local_copies_count > 0 && !local && <p className="muted">Downloaded local copies exist for this group. Check "Also delete downloaded files on disk" to include them in removal.</p>}
      {(plan.protected_files > 0 || plan.bookmarked_files > 0) && <label className="check-row"><input type="checkbox" disabled={op.busy} checked={override}
        onChange={e => setOverride(e.target.checked)} /> Include protected &amp; bookmarked files in group deletion</label>}
    </>}
    {op.busy && <p role="status">Removing group and cleaning catalog…</p>}
    {(error || op.error) && <p role="alert">{error || op.error} {error && <button onClick={() => { setError(""); retry(n => n + 1); }}>Retry</button>}</p>}
    <div className="dialog-actions"><button disabled={op.busy} onClick={close}>Cancel</button>
      <button className="danger-btn" disabled={!plan || op.busy} onClick={() => op.run(async () => {
        const outcome = await client.removeGroup(group.group_id, { confirmed: true, delete_local_copies: local, override_protections: override });
        const failed = outcome.failed_local_paths?.length;
        onRemoved(`Removed ${group.group_name}.` + (failed ? ` ${failed} local downloads could not be deleted.` : ""));
      })}>Confirm removal</button></div>
  </Modal>;
}
