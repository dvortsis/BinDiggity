import { useEffect, useId, useMemo, useRef, useState, type DragEvent } from "react";
import { errorText, isHandedOver, type ApiClient } from "../api";
import type { DecimalId, DurableJobDto, NewsgroupDto, ProviderDto } from "../contracts";
import { openMenu } from "./contextMenu";
import { busyGroups, crawlOf, crawlsByGroup, groupCrawlState, inFilter, type GroupFilter } from "./groupCrawlState";
import { GroupDirectory } from "./GroupDirectory";
import { GroupPanel, type GroupTab } from "./GroupPanel";
import { GROUP_DETAIL, GroupRow, type GroupDetail } from "./GroupRow";
import { GroupRemoval, type RemovalChoice } from "./GroupRemoval";
import { ArrowDownIcon, ArrowUpIcon, CalendarIcon, ChevronUpIcon, ClockIcon, CloseIcon, CompassIcon, ExternalIcon, PlayIcon, RefreshIcon, SlidersIcon, SortIcon, StopIcon, TrashIcon } from "./Icons";
import { isDownloadJob, JobList } from "./JobList";
import { PillSelect } from "./PillSelect";
import { useStored } from "./stored";
import { useUndoNotice, type UndoNotice } from "./UndoToast";
import { useOperation } from "./FileDetails";
import { ReadStatus, useResource } from "./WorkspacePanels";
import { GroupName } from "./GroupName";
import { off, tip } from "./tip";

interface Props {
  onGroupRemoved?: () => void;
  onStatus?: (msg: string) => void;
  onUndoNotice?: (notice: UndoNotice) => void;
  client: ApiClient;
  providers: ProviderDto[] | null;
  groups: NewsgroupDto[] | null;
  /** All jobs, for the crawls of each newsgroup. */
  jobs: DurableJobDto[] | null;
  jobsError?: string;
  jobsStale?: boolean;
  jobsBusy?: boolean;
  reconcileJob?: (job: DurableJobDto) => void;
  /** Shows this crawl in the list of all crawls. */
  focusJob?: DecimalId | null;
  error: string;
  refresh: () => void;
  onJobChanged: () => void;
  /** Opens the settings of this one. */
  initialGroup?: string;
  /** A provider that was just added, to find newsgroups on. */
  initialProvider?: DecimalId;
  onBrowse: (id: DecimalId) => void;
  onBrowseNewTab?: (id: DecimalId) => void;
  onProviders: () => void;
  onSettings: (tab: "Automation" | "Storage") => void;
}

const NO_CRAWLS: readonly DurableJobDto[] = [];
const REFRESH_MS = 15_000;
const FILES_MS = 5_000;
const AT_ONCE = [1, 2, 3, 4, 5, 6, 8, 10, 15, 20];
const TABS = ["catalog", "crawls", "directory"] as const;
type Tab = typeof TABS[number];
const TAB_NAMES: Record<Tab, string> = { catalog: "Your groups", crawls: "All crawls", directory: "Find groups" };
const FILTERS: ReadonlyArray<[GroupFilter, string]> = [["all", "All"], ["crawling", "Crawling"], ["waiting", "Waiting"], ["stopped", "Stopped"], ["attention", "Problems"]];
const SORTS = { order: "Crawl order", name: "Name", files: "Most files" } as const;
type Sort = keyof typeof SORTS;
const noop = () => {};

export function NewsgroupsView({ client, providers, groups: listed, jobs, error, refresh, onJobChanged, jobsError = "", jobsStale = false, jobsBusy = false, reconcileJob = noop, focusJob = null, initialGroup = "", initialProvider, onBrowse, onBrowseNewTab, onProviders, onSettings, onGroupRemoved, onStatus, onUndoNotice }: Props) {
  const [tab, setTab] = useState<Tab>(initialProvider ? "directory" : focusJob ? "crawls" : "catalog");
  useEffect(() => { if (focusJob) setTab("crawls"); }, [focusJob]);
  const id = useId();
  const tabs = useRef<HTMLDivElement>(null);
  function selectTab(next: Tab) {
    setTab(next);
    tabs.current?.querySelectorAll<HTMLButtonElement>("[role=tab]")[TABS.indexOf(next)].focus();
  }
  const localUndo = useUndoNotice();
  const [status, setStatus] = useState("");
  const [remove, setRemove] = useState<NewsgroupDto | null>(null);
  const [search, setSearch] = useState("");
  const [filter, setFilter] = useState<GroupFilter>("all");
  const [sort, setSort] = useStored<Sort>("bindiggity.groupSort", stored => stored && stored in SORTS ? stored as Sort : "order");
  const [detail, setDetail] = useStored<GroupDetail>("bindiggity.groupDetail", stored => stored && stored in GROUP_DETAIL ? stored as GroupDetail : "standard");
  /** The newsgroup whose panel is open, and what it shows. */
  const [open, setOpen] = useState<{ name: string; tab: GroupTab; job?: DecimalId } | null>(initialGroup ? { name: initialGroup, tab: "Settings" } : null);
  const [ordering, setOrdering] = useState(false);
  const op = useOperation();
  /** Removed here just now, and still in the list that was read before. */
  const [removed, setRemoved] = useState<ReadonlySet<DecimalId>>(new Set());
  const keep = (id: DecimalId) => setRemoved(now => new Set([...now].filter(other => other !== id)));
  const groups = useMemo(() => listed && listed.filter(g => !removed.has(g.group_id)), [listed, removed]);
  // The next list says itself what is gone. One that comes back has a reason for it.
  useEffect(() => { for (const id of removed) if (!listed?.some(g => g.group_id === id && !g.removal_error)) keep(id); }, [listed]);
  const { data: schedule, error: scheduleError, pending: readingSchedule, refresh: refreshSchedule, setData: setSchedule } = useResource(() => client.getWorkSchedule());
  const crawls = useMemo(() => crawlsByGroup(jobs), [jobs]);
  const busy = busyGroups(crawls);
  // Read again when a crawl begins or ends, because that is when a newsgroup's own state changes.
  const crawlStates = useMemo(() => [...crawls.values()].flat().map(job => job.job_id + job.state).join(), [crawls]);
  useEffect(() => {
    if (groups) void refreshSchedule();
    const timer = window.setInterval(() => { if (!document.hidden) void refreshSchedule(); }, REFRESH_MS);
    return () => window.clearInterval(timer);
  }, [refreshSchedule, groups, crawlStates]);

  // The number of files grows while a crawl runs.
  const latestRefresh = useRef(refresh);
  latestRefresh.current = refresh;
  useEffect(() => {
    if (!busy) return;
    const timer = window.setInterval(() => { if (!document.hidden) latestRefresh.current(); }, FILES_MS);
    return () => window.clearInterval(timer);
  }, [busy > 0]);

  const active = providers?.filter(p => p.role !== "disabled") ?? [];
  const term = search.trim().toLowerCase();
  const places = new Map(schedule?.crawl_order.filter(id => groups?.some(g => g.group_id === id)).map((group, index) => [group, index]));
  // The server lists the followed ones in the order in which it crawls them.
  const inOrder = groups && [...groups].sort((a, b) => Number(b.followed) - Number(a.followed) ||
    (places.get(a.group_id) ?? places.size) - (places.get(b.group_id) ?? places.size));
  const sorted = inOrder && (sort === "order" ? inOrder : [...inOrder].sort((a, b) => Number(b.followed) - Number(a.followed) ||
    (sort === "files" ? (b.catalog_stats?.total_files ?? 0) - (a.catalog_stats?.total_files ?? 0) : 0) || a.group_name.localeCompare(b.group_name)));
  const followed = inOrder?.filter(g => g.followed) ?? [];
  const states = useMemo(() => new Map(groups?.map(g => [g.group_id, groupCrawlState(g, crawls.get(g.group_id) ?? [], schedule, providers, busy)])),
    [groups, crawls, schedule, providers, busy]);
  const visible = sorted?.filter(g => inFilter(states.get(g.group_id)!, filter) && (g.group_name.toLowerCase().includes(term) ||
    g.description?.toLowerCase().includes(term) || g.group_id === term.replace(/^#/, "")));
  /** The provider that a crawl reads from: each one numbers its posts in its own way. */
  const endpoints = useMemo(() => new Map(schedule?.groups.flatMap(g => g.sources.map(source => [source.epoch_id, source.endpoint_id] as const))), [schedule]);
  const providerOf = (job: DurableJobDto) => providers?.find(p => p.endpoint_id === endpoints.get(crawlOf(job).epoch_id ?? null))?.name;

  const say = onStatus ?? setStatus;
  // During a crawl the answer can take some seconds. The button says what it is doing, and those of the other newsgroups go on working.
  const [toggling, setToggling] = useState<ReadonlyMap<DecimalId, "Stopping…" | "Starting…">>(new Map());
  const [failure, setFailure] = useState("");
  async function toggle(g: NewsgroupDto, stopping: boolean) {
    if (toggling.has(g.group_id)) return;
    setFailure("");
    setToggling(now => new Map(now).set(g.group_id, stopping ? "Stopping…" : "Starting…"));
    try { await startOrStop(g, stopping); }
    catch (error) { setFailure(`${g.group_name}: ${errorText(error, stopping ? "It was not stopped. Try again." : "It was not started. Try again.")}`); }
    finally { setToggling(now => { const rest = new Map(now); rest.delete(g.group_id); return rest; }); }
  }
  async function startOrStop(g: NewsgroupDto, stopping: boolean) {
    if (stopping) setSchedule(await client.pauseWork({ scope: "group", id: g.group_id }, null));
    else {
      if (!g.followed) { await client.setGroupFollowed(g.group_id, true); refresh(); }
      setSchedule(await client.startGroup(g.group_id));
    }
    onJobChanged();
  }
  const [retrying, setRetrying] = useState<DecimalId | null>(null);
  async function retry(g: NewsgroupDto) {
    setFailure("");
    setRetrying(g.group_id);
    try { for (const job of states.get(g.group_id)!.failed) reconcileJob((await client.retryJob(job.job_id)).job); }
    catch (error) { setFailure(`${g.group_name}: ${errorText(error, "The crawl could not be started again.")}`); }
    finally { setRetrying(null); onJobChanged(); }
  }
  async function removeGroup(g: NewsgroupDto, choice: RemovalChoice) {
    setRemove(null);
    setFailure("");
    setRemoved(now => new Set(now).add(g.group_id));
    try {
      const outcome = await client.removeGroup(g.group_id, { confirmed: true, ...choice });
      onJobChanged(); onGroupRemoved?.();
      // What takes longer shows its progress above the footer, and says there how it ended.
      if (!isHandedOver(outcome)) {
        const failed = outcome.failed_local_paths?.length;
        say(`Removed ${g.group_name}.` + (failed ? ` ${failed} downloaded files could not be deleted.` : ""));
        if (failed) keep(g.group_id);
      }
    } catch (error) {
      keep(g.group_id);
      setFailure(`${g.group_name}: ${errorText(error, "It was not removed. Try again.")}`);
    }
    refresh();
  }
  async function crawlAtOnce(count: number) {
    if (!schedule) return;
    setFailure("");
    setSchedule({ ...schedule, schedule: { ...schedule.schedule, groups_at_once: count } });
    try { setSchedule(await client.updateGroupsAtOnce(count)); onJobChanged(); }
    catch (error) { setFailure(errorText(error, "The number of groups was not saved. Try again.")); void refreshSchedule(); }
  }
  const toggleFollow = (g: NewsgroupDto) => op.run(async () => {
    await client.setGroupFollowed(g.group_id, !g.followed);
    if (g.followed) (onUndoNotice ?? localUndo.onUndoNotice)({ message: `Unfollowed ${g.group_name}.`, onUndo: async () => {
      await client.setGroupFollowed(g.group_id, true);
      refresh();
    } });
    refresh();
  });
  // The list moves at once. While an order is being saved only the newest one waits, so that several moves in a row need no pause.
  const nextOrder = useRef<DecimalId[] | null>(null);
  const savingOrder = useRef(false);
  const [orderError, setOrderError] = useState("");
  async function reorder(ids: DecimalId[]) {
    if (!schedule) return;
    setSchedule({ ...schedule, crawl_order: ids });
    setOrderError("");
    nextOrder.current = ids;
    if (savingOrder.current) return;
    savingOrder.current = true;
    try {
      while (nextOrder.current) {
        const saving = nextOrder.current;
        nextOrder.current = null;
        const saved = await client.updateCrawlOrder(saving);
        if (!nextOrder.current) setSchedule(saved);
      }
    } catch (error) {
      nextOrder.current = null;
      setOrderError(errorText(error, "The crawl order was not saved. Try again."));
      void refreshSchedule();
    } finally { savingOrder.current = false; }
  }

  return <div className="groups-view">
    <ReadStatus error={error} retry={refresh} loading={!providers || !groups} />
    <div role="tablist" aria-label="Newsgroups" className="tablist section-tabs" ref={tabs} onKeyDown={event => {
      if (event.ctrlKey || event.shiftKey || event.altKey || event.metaKey) return;
      const at = TABS.indexOf(tab);
      const to = ({ ArrowLeft: at - 1, ArrowRight: at + 1, Home: 0, End: TABS.length - 1 } as Record<string, number>)[event.key];
      if (to === undefined) return;
      event.preventDefault();
      selectTab(TABS[(to + TABS.length) % TABS.length]);
    }}>
      {TABS.map(key => <button key={key} id={id + key} role="tab" aria-selected={tab === key} tabIndex={tab === key ? 0 : -1}
        aria-controls={id + key + "-panel"} onClick={() => selectTab(key)}>{TAB_NAMES[key]}</button>)}
    </div>
    <div role="tabpanel" hidden={tab !== "directory"} id={id + "directory-panel"} aria-labelledby={id + "directory"}>
      {tab === "directory" && <GroupDirectory {...{ client, initialProvider, refresh, onJobChanged, onBrowse, onProviders }} providers={active} onStatus={say} />}
    </div>
    <div role="tabpanel" hidden={tab !== "crawls"} id={id + "crawls-panel"} aria-labelledby={id + "crawls"}>
      {tab === "crawls" && <JobList {...{ client, focusJob, providerOf }} label="All crawls" jobs={jobs && jobs.filter(job => !isDownloadJob(job))} error={jobsError} stale={jobsStale}
        busy={jobsBusy} refresh={onJobChanged} reconcile={reconcileJob} status={say} empty="Nothing has been crawled yet. Follow a newsgroup on the Find groups tab to begin." />}
    </div>
    <div role="tabpanel" hidden={tab !== "catalog"} id={id + "catalog-panel"} aria-labelledby={id + "catalog"} className="groups-own">
    <section className="panel" aria-label="Your groups">
      {ordering ? <div className="queue-filters"><p className="muted">Move the most important newsgroup to the top. When a place is free, the first one that waits gets it.</p>
        <div className="toolbar-end">{places.size > 0 && <button type="button" onClick={() => void reorder([])}>Take turns instead</button>}
          <button type="button" className="primary-btn" aria-pressed={true} onClick={() => setOrdering(false)}>Done</button></div></div>
        : (groups?.length ?? 0) > 1 && <div className="queue-filters">
          <div className="segmented-control" role="group" aria-label="Show groups">{FILTERS.map(([key, label]) => {
            const count = [...states.values()].filter(state => inFilter(state, key)).length;
            return <button type="button" key={key} aria-pressed={filter === key} onClick={() => setFilter(key)}>{label}<span className="tab-count" data-zero={!count || undefined}>{count}</span></button>;
          })}</div>
          <div className="toolbar-end">
            {groups!.length > 5 && <label className="group-search"><span className="visually-hidden">Search groups</span><input type="search" placeholder="Search your groups" value={search} onChange={e => setSearch(e.target.value)} /></label>}
            <PillSelect label="Sort groups" text="Sort" value={sort} onChange={value => setSort(value as Sort)}>{Object.entries(SORTS).map(([key, label]) => <option key={key} value={key}>{label}</option>)}</PillSelect>
            <PillSelect label="How much each group shows" text="View" value={detail} onChange={value => setDetail(value as GroupDetail)}>{Object.entries(GROUP_DETAIL).map(([key, label]) => <option key={key} value={key}>{label}</option>)}</PillSelect>
            {schedule && followed.length > 1 && <PillSelect label="Groups crawled at once" text="At once" value={schedule.schedule.groups_at_once} onChange={value => void crawlAtOnce(Number(value))}>
              {[...new Set([...AT_ONCE, schedule.schedule.groups_at_once])].sort((a, b) => a - b).map(n => <option key={n} value={n}>{n}</option>)}</PillSelect>}
            {followed.length > 1 && <button type="button" className="order-button" title={tip("Set the crawl order", places.size ? "Groups are crawled from top to bottom" : "Groups take turns until you put them in order")} onClick={() => setOrdering(true)}><SortIcon size={16} /><span>Set order…</span></button>}
          </div></div>}
      {scheduleError && <ReadStatus error={scheduleError} retry={() => void refreshSchedule()} loading={false} stale={!!schedule} pending={readingSchedule} />}
      {(failure || op.error || orderError) && <p role="alert">{failure || op.error || orderError}</p>}
      {ordering ? <CrawlOrder groups={followed} onOrder={reorder} />
        : visible && (visible.length ? <ul className="member-list group-list" data-detail={detail}>{visible.map(g => {
          const state = states.get(g.group_id)!;
          const shown = open?.name === g.group_name ? open : null;
          const place = places.get(g.group_id);
          const settings = () => setOpen(shown ? null : { name: g.group_name, tab: "Settings" });
          return <li key={g.group_id} className="group-item" data-open={!!shown || undefined} onContextMenu={event => openMenu(event, () => [
            { label: "Browse", icon: CompassIcon, run: () => onBrowse(g.group_id) },
            onBrowseNewTab && { label: "Browse in new tab", icon: ExternalIcon, run: () => onBrowseNewTab(g.group_id) },
            (state.active || active.length > 0) && { label: state.active ? "Stop" : "Start", icon: state.active ? StopIcon : PlayIcon, disabled: toggling.has(g.group_id), run: () => toggle(g, state.active) },
            state.failed.length > 0 && { label: "Try the failed crawl again", icon: RefreshIcon, run: () => retry(g) },
            { label: "Settings", icon: SlidersIcon, checked: shown?.tab === "Settings", run: () => setOpen({ name: g.group_name, tab: "Settings" }) },
            { label: "Crawls", icon: ClockIcon, checked: shown?.tab === "Crawls", run: () => setOpen({ name: g.group_name, tab: "Crawls" }) },
            active.length > 0 && { label: "Crawl a part…", icon: CalendarIcon, checked: shown?.tab === "Crawl a part", run: () => setOpen({ name: g.group_name, tab: "Crawl a part" }) },
            "separator",
            g.followed && followed.length > 1 && { label: "Crawl first", icon: ArrowUpIcon, disabled: place === 0, why: "It is the first one already",
              run: () => reorder([g, ...followed.filter(other => other !== g)].map(other => other.group_id)) },
            "separator",
            { label: g.followed ? "Unfollow" : "Follow", icon: g.followed ? CloseIcon : undefined, run: () => toggleFollow(g) },
            { label: "Remove…", icon: TrashIcon, danger: true, run: () => setRemove(g) },
          ], g.group_name)}>
            <GroupRow group={g} providers={providers} place={place === undefined ? undefined : place + 1} state={state} crawls={crawls.get(g.group_id) ?? NO_CRAWLS} detail={detail} plan={schedule?.groups.find(plan => plan.group_id === g.group_id)} onBrowse={() => onBrowse(g.group_id)}
              onRetry={() => void retry(g)} retrying={retrying === g.group_id}>
              {(state.active || active.length > 0) && <button type="button" className="group-toggle" aria-label={(state.active ? "Stop " : g.followed ? "Start " : "Follow and start ") + g.group_name}
                title={state.active ? "Stops all crawls of this group until you start it again" : "Crawls this group from all of its accounts"} disabled={toggling.has(g.group_id)} onClick={() => void toggle(g, state.active)}>
                {state.active ? <StopIcon size={16} /> : <PlayIcon size={16} />}<span>{toggling.get(g.group_id) ?? (state.active ? "Stop" : g.followed ? "Start" : "Follow and start")}</span></button>}
              <button type="button" className="group-settings" aria-label={`${shown ? "Close settings" : "Settings"} of ${g.group_name}`} aria-expanded={!!shown} title={shown ? "Close" : "Settings"} onClick={settings}>
                {shown ? <ChevronUpIcon size={16} /> : <SlidersIcon size={16} />}<span>{shown ? "Close" : "Settings"}</span></button>
            </GroupRow>
            {shown && <GroupPanel client={client} group={g} providers={active} schedule={schedule} scheduleError={scheduleError} onSchedule={setSchedule} {...{ refresh, onJobChanged, onSettings, providerOf, reconcileJob }}
              onStatus={say} tab={shown.tab} onTab={(tab, job) => setOpen({ name: g.group_name, tab, job })} focusJob={shown.job} crawls={crawls.get(g.group_id) ?? []} onAllCrawls={() => selectTab("crawls")}>
              <button type="button" className="quiet-btn" aria-label={(g.followed ? "Unfollow " : "Follow ") + g.group_name} disabled={op.busy}
                onClick={() => void toggleFollow(g)}>{g.followed ? "Unfollow" : "Follow"}</button>
              <button type="button" className="quiet-btn" data-danger aria-label={"Remove " + g.group_name} onClick={event => { event.currentTarget.focus(); setRemove(g); }}>Remove…</button>
            </GroupPanel>}
          </li>;
        })}</ul> : groups?.length ? <div className="empty-note"><p>No group matches.</p><button type="button" onClick={() => { setFilter("all"); setSearch(""); }}>Show all</button></div>
          : <p className="empty-note">No groups yet. Find one, or add one by name, on the Find groups tab.</p>)}
      {groups?.length === 0 && (active.length ? <button className="primary-btn" onClick={() => selectTab("directory")}>Find groups</button>
        : providers && <button className="primary-btn" onClick={onProviders}>Add a provider first</button>)}
    </section>
    </div>
    {remove && <GroupRemoval client={client} group={remove} close={() => setRemove(null)} onRemove={choice => void removeGroup(remove, choice)} />}
    {localUndo.toast}
    {status && <p role="status">{status}</p>}
    </div>;
}

/** The followed newsgroups to put in order, by dragging or with the buttons. Each move is saved at once. */
function CrawlOrder({ groups, onOrder }: { groups: NewsgroupDto[]; onOrder: (ids: DecimalId[]) => void }) {
  const [dragged, setDragged] = useState<DecimalId | null>(null);
  const [over, setOver] = useState<DecimalId | null>(null);
  const list = useRef<HTMLOListElement>(null);
  const pressed = useRef<{ group: DecimalId; button: string } | null>(null);
  useEffect(() => {
    // The row that moves takes the focus away from its button.
    if (!pressed.current) return;
    const row = list.current?.querySelector(`[data-group="${pressed.current.group}"]`);
    (row?.querySelector<HTMLButtonElement>(`[data-move="${pressed.current.button}"]:not(:disabled)`)
      ?? row?.querySelector<HTMLButtonElement>("button:not(:disabled)"))?.focus();
    pressed.current = null;
  }, [groups]);
  function move(group: DecimalId, to: number) {
    const ids = groups.map(g => g.group_id).filter(other => other !== group);
    ids.splice(to, 0, group);
    onOrder(ids);
  }
  const drop = (event: DragEvent, to: number) => {
    event.preventDefault();
    if (dragged && groups[to].group_id !== dragged) move(dragged, to);
    setDragged(null); setOver(null);
  };
  return <ol className="member-list order-list" ref={list} aria-label="Crawl order">{groups.map((g, index) => <li key={g.group_id} data-group={g.group_id} draggable
    data-dragged={dragged === g.group_id || undefined} data-over={(over === g.group_id && dragged !== g.group_id) || undefined}
    onDragStart={event => { setDragged(g.group_id); event.dataTransfer.effectAllowed = "move"; event.dataTransfer.setData("text/plain", g.group_name); }}
    onDragEnd={() => { setDragged(null); setOver(null); }}
    onDragOver={event => { if (dragged) { event.preventDefault(); setOver(g.group_id); } }} onDrop={event => drop(event, index)}>
    <span className="group-place">{index + 1}</span><strong><GroupName name={g.group_name} /></strong>
    <span className="row-actions">{([["first", "to the top", 0], ["up", "up", index - 1], ["down", "down", index + 1]] as const).map(([key, label, to]) =>
      <button key={key} type="button" className={key === "first" ? "quiet-btn" : "icon-button"} aria-label={`Move ${g.group_name} ${label}`} title={`Move ${label}`}
        data-move={key}
        disabled={key === "down" ? index === groups.length - 1 : index === 0} {...off(key === "down" ? index === groups.length - 1 && "Already at the bottom" : index === 0 && "Already at the top")} onClick={() => { pressed.current = { group: g.group_id, button: key }; move(g.group_id, to); }}>
        {key === "first" ? "To the top" : key === "up" ? <ArrowUpIcon size={16} /> : <ArrowDownIcon size={16} />}</button>)}</span></li>)}</ol>;
}
