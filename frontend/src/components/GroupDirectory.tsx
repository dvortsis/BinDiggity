import { useEffect, useId, useState, useMemo } from "react";
import { errorText, type ApiClient } from "../api";
import type { DecimalId, DirectoryGroupEntryDto, DirectorySearchPageDto, NewsgroupDto, ProviderDto } from "../contracts";
import { useOperation } from "./FileDetails";
import { formatUtc } from "./format";
import { GroupHead } from "./GroupHead";
import { GroupNameInput } from "./GroupNameInput";
import { PillSelect } from "./PillSelect";
import { Skeleton } from "./Skeleton";
import { off } from "./tip";

const NO_PROVIDER = "Add a provider first", NOT_CARRIED = "None of your providers in use has this newsgroup";

type DirectoryOptions = Parameters<ApiClient["searchGroupDirectory"]>[0];
const pageSize = 25;

interface Props {
  client: ApiClient;
  /** The providers that are in use. */
  providers: ProviderDto[];
  initialProvider?: DecimalId;
  refresh: () => void;
  onJobChanged: () => void;
  onBrowse: (id: DecimalId) => void;
  onProviders: () => void;
  onStatus: (message: string) => void;
}

/** All newsgroups that the providers have, and adding one by its name. */
export function GroupDirectory({ client, providers, initialProvider, refresh, onJobChanged, onBrowse, onProviders, onStatus }: Props) {
  const [options, setOptions] = useState<DirectoryOptions>({ sort: "estimated_articles_desc", offset: 0 });
  const [search, setSearch] = useState("");
  const [wildmat, setWildmat] = useState("");
  const [descriptions, setDescriptions] = useState(false);
  const [page, setPage] = useState<DirectorySearchPageDto | null>(null);
  const names = useMemo(() => page?.items.map(item => item.group_name) ?? [], [page]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [revision, setRevision] = useState(0);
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
  function act(g: DirectoryGroupEntryDto, crawl: boolean) {
    return op.run(async () => {
      const provider = providerFor(g);
      let id = g.group_id;
      if (!id || (crawl && !g.followed)) {
        if (!provider) throw new Error("Choose an active provider for this group.");
        id = (await client.createGroup({ group_name: g.group_name, endpoint_id: provider, followed: true })).group.group_id;
      } else if (!crawl) await client.setGroupFollowed(id, !g.followed);
      if (crawl) {
        await client.startGroup(id);
        onJobChanged();
      }
      refresh(); setRevision(value => value + 1);
      onStatus(crawl ? `Crawling ${g.group_name}. Its progress is under Your groups.` : `${g.followed ? "Unfollowed" : "Following"} ${g.group_name}.`);
    });
  }
  return <div className="groups-own"><AddByName {...{ client, providers, initialProvider, refresh, onJobChanged, onBrowse, onProviders }} />
  <section className="panel group-directory" aria-label="Find groups">
    <div className="panel-toolbar">
      <label className="directory-search"><span className="visually-hidden">Search all groups</span><input type="search" placeholder="Search by name or description" value={search} onChange={e => setSearch(e.target.value)} /></label>
      {providers.length > 1 && <PillSelect label="Provider" text="Provider" value={endpoint ?? ""} disabled={op.busy} onChange={id => filter({ endpoint_id: id || undefined })}>
        <option value="">All</option>
        {providers.map(p => <option key={p.endpoint_id} value={p.endpoint_id}>{p.name}</option>)}</PillSelect>}
      <PillSelect label="Show" text="Show" value={options.followed_only ? "followed" : options.crawled_only ? "indexed" : "all"}
        onChange={show => filter({ followed_only: show === "followed", crawled_only: show === "indexed" })}>
        <option value="all">All groups</option><option value="followed">Followed</option><option value="indexed">Already crawled</option></PillSelect>
      <PillSelect label="Sort by" text="Sort" value={options.sort} onChange={sort => filter({ sort: sort as DirectoryOptions["sort"] })}>
        <option value="estimated_articles_desc">Most headers</option><option value="name_asc">Name, A–Z</option>
        <option value="indexed_files_desc">Most files in your catalog</option></PillSelect>
    </div>
    <details className="directory-sync" open={page !== null && page.last_synced_utc == null ? true : undefined}>
      <summary>Update the list{page?.last_synced_utc != null && <span className="muted">Last updated {formatUtc(page.last_synced_utc)}</span>}</summary>
      <div className="field-row">
        <label>Only names like (optional)<input value={wildmat} onChange={e => setWildmat(e.target.value)} placeholder="alt.binaries.*" /></label>
        <label className="check-row"><input type="checkbox" checked={descriptions} onChange={e => setDescriptions(e.target.checked)} /> Also load descriptions (slower)</label>
        <button type="button" disabled={op.busy || !providers.length} {...off(!providers.length && NO_PROVIDER)} onClick={() => op.run(async () => {
          await client.syncGroupDirectory({ endpoint_id: endpoint, wildmat: wildmat.trim() || undefined, include_descriptions: descriptions });
          setRevision(value => value + 1);
        })}>{op.busy ? "Updating…" : "Update now"}</button>
        <small>Loads the names of all newsgroups from {endpoint ? providers.find(p => p.endpoint_id === endpoint)?.name : "your providers"}.</small>
      </div></details>
    {op.error && <p role="alert">{op.error}</p>}
    {error ? <p role="alert">{error} <button onClick={() => setRevision(v => v + 1)}>Retry</button></p> :
      !page ? <Skeleton label="Loading groups…" rows={8} /> : <>
        {page.items.length ? <ul className="member-list" aria-busy={loading}>{page.items.map(g => <li className="group-row group-row-compact" key={g.group_name}>
          <GroupHead group={g} among={names} onBrowse={g.group_id ? () => onBrowse(g.group_id!) : undefined} />
          <div className="row-actions">
            <button aria-label={(g.followed ? "Start " : "Follow and start ") + g.group_name} disabled={op.busy || !providerFor(g)} {...off(!providerFor(g) && NOT_CARRIED)} onClick={() => act(g, true)}>{g.followed ? "Start" : "Follow and start"}</button>
            <button type="button" className={g.followed ? "quiet-btn" : undefined} aria-label={(g.followed ? "Unfollow " : "Follow ") + g.group_name} disabled={op.busy || (!g.group_id && (g.followed || !providerFor(g)))} {...off(!g.group_id && !providerFor(g) && NOT_CARRIED)}
              onClick={() => act(g, false)}>{g.followed ? "Unfollow" : "Follow"}</button>
          </div>
        </li>)}</ul> : <p className="empty-note">{page.last_synced_utc == null ? "The names of the newsgroups have not been loaded yet. Press Update now to load them." : "No group matches."}</p>}
        {page.total > pageSize && <nav className="pager" aria-label="Directory pages"><button disabled={offset === 0} {...off(offset === 0 && "This is the first page")} onClick={() => filter({ offset: offset - pageSize })}>Previous</button>
          <span>{`${offset + 1}–${offset + page.items.length} of ${page.total.toLocaleString()}`}</span>
          <button disabled={offset + pageSize >= page.total} {...off(offset + pageSize >= page.total && "This is the last page")} onClick={() => filter({ offset: offset + pageSize })}>Next</button></nav>}
      </>}
  </section></div>;
}

function AddByName({ client, providers, initialProvider, refresh, onJobChanged, onBrowse, onProviders }: Omit<Props, "onStatus">) {
  const id = useId();
  const op = useOperation();
  const [name, setName] = useState("");
  const [nameError, setNameError] = useState("");
  const [chosenProvider, setChosenProvider] = useState(initialProvider);
  const provider = providers.find(p => p.endpoint_id === chosenProvider) ?? providers[0];
  const [added, setAdded] = useState<NewsgroupDto | null>(null);
  const [started, setStarted] = useState(false);
  async function begin(group: NewsgroupDto) {
    await client.startGroup(group.group_id);
    setStarted(true);
    onJobChanged();
  }
  return <section className="panel" aria-labelledby={id}><h2 id={id}>Add a group by name</h2>
    {!providers.length ? <p>Add a provider before you follow a newsgroup. <button type="button" onClick={onProviders}>Provider settings</button></p>
      : <form aria-label="Add and follow a group" onSubmit={e => {
        e.preventDefault();
        const start = ((e.nativeEvent as SubmitEvent).submitter as HTMLButtonElement | null)?.value !== "follow";
        void op.run(async () => {
          const { group } = await client.createGroup({ endpoint_id: provider.endpoint_id, group_name: name.trim(), followed: true });
          // It is there from now on, whatever happens to its start.
          setAdded(group); setStarted(false); setName(""); refresh();
          if (start) await begin(group);
        });
      }}><fieldset className="field-row" disabled={op.busy}>
        <label>Provider<select name="provider" value={provider.endpoint_id} onChange={e => setChosenProvider(e.target.value)}>{providers.map(p => <option key={p.endpoint_id} value={p.endpoint_id}>{p.name}</option>)}</select></label>
        <GroupNameInput client={client} providers={providers} value={name} invalid={!!nameError} describedBy={nameError ? id + "-error" : undefined}
          onInvalid={setNameError} onChange={next => { setName(next); setNameError(""); }}
          onPick={group => { if (!group.endpoint_ids.includes(provider.endpoint_id)) setChosenProvider(group.endpoint_ids.find(id => providers.some(p => p.endpoint_id === id))); }} />
        {nameError && <p id={id + "-error"} role="alert">{nameError}</p>}
        <button className="primary-btn">{op.busy ? "Adding…" : "Follow and start"}</button>
        <button value="follow">Only follow</button></fieldset></form>}
    {added && <p role="status">{started ? "Crawling" : "Following"} {added.group_name}. <span className="row-inline">
      {!started && <button type="button" aria-label={"Start " + added.group_name} disabled={op.busy} onClick={() => op.run(() => begin(added))}>Start</button>}
      <button type="button" onClick={() => onBrowse(added.group_id)}>Browse {added.group_name}</button></span></p>}
    {op.error && <p role="alert">{op.error}</p>}
  </section>;
}
