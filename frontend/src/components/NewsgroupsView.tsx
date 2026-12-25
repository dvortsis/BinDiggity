import { useEffect, useId, useMemo, useRef, useState, type DragEvent } from "react";
import { errorText, type ApiClient } from "../api";
import type { DecimalId, DurableJobDto, NewsgroupDto, ProviderDto } from "../contracts";
import { openMenu } from "./contextMenu";
import { busyGroups, crawlsByGroup, groupCrawlState, type GroupCrawlState } from "./groupCrawlState";
import { GroupDirectory } from "./GroupDirectory";
import { GroupHead } from "./GroupHead";
import { GroupPanel } from "./GroupPanel";
import { GroupRemoval, type RemovalChoice } from "./GroupRemoval";
import { ArrowDownIcon, ArrowUpIcon, ChevronUpIcon, CloseIcon, CompassIcon, PauseIcon, PlayIcon, SlidersIcon, SortIcon, TrashIcon } from "./Icons";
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
  /** Everything in the queue, for the progress of each newsgroup. */
  jobs: DurableJobDto[] | null;
  error: string;
  refresh: () => void;
  onJobChanged: () => void;
  /** Opens the settings of this one. */
  initialGroup?: string;
  /** A provider that was just added, to find newsgroups on. */
  initialProvider?: DecimalId;
  onBrowse: (id: DecimalId) => void;
  onProviders: () => void;
  onSettings: (tab: "Automation" | "Storage") => void;
  onTransfers: (id: DecimalId) => void;
}

const REFRESH_MS = 15_000;
const AT_ONCE = [1, 2, 3, 4, 5, 6, 8, 10, 15, 20];

export function NewsgroupsView({ client, providers, groups, jobs, error, refresh, onJobChanged, initialGroup = "", initialProvider, onBrowse, onProviders, onSettings, onTransfers, onGroupRemoved, onStatus, onUndoNotice }: Props) {
  const [tab, setTab] = useState<"catalog" | "directory">(initialProvider ? "directory" : "catalog");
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
  const [open, setOpen] = useState(initialGroup);
  const [ordering, setOrdering] = useState(false);
  const op = useOperation();
  const { data: schedule, refresh: refreshSchedule, setData: setSchedule } = useResource(() => client.getWorkSchedule());
  const crawls = useMemo(() => crawlsByGroup(jobs), [jobs]);
  const busy = busyGroups(crawls);
  // Read again when a crawl begins or ends, because that is when a newsgroup's own state changes.
  const crawlStates = [...crawls.values()].flat().map(job => job.job_id + job.state).join();
  useEffect(() => {
    if (groups) void refreshSchedule();
    const timer = window.setInterval(() => { if (!document.hidden) void refreshSchedule(); }, REFRESH_MS);
    return () => window.clearInterval(timer);
  }, [refreshSchedule, groups, crawlStates]);

  const active = providers?.filter(p => p.role !== "disabled") ?? [];
  const term = search.trim().toLowerCase();
  const places = new Map(schedule?.crawl_order.map((group, index) => [group, index]));
  // The server lists the followed ones in the order in which it crawls them.
  const sorted = groups && [...groups].sort((a, b) => Number(b.followed) - Number(a.followed) ||
    (places.get(a.group_id) ?? places.size) - (places.get(b.group_id) ?? places.size));
  const followed = sorted?.filter(g => g.followed) ?? [];
  const visible = (ordering ? followed : sorted)?.filter(g => ordering || g.group_name.toLowerCase().includes(term) ||
    g.description?.toLowerCase().includes(term) || g.group_id === term.replace(/^#/, ""));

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
  const [removing, setRemoving] = useState<ReadonlySet<DecimalId>>(new Set());
  async function removeGroup(g: NewsgroupDto, choice: RemovalChoice) {
    setRemove(null);
    setFailure("");
    setRemoving(now => new Set(now).add(g.group_id));
    try {
      const outcome = await client.removeGroup(g.group_id, { confirmed: true, ...choice });
      const failed = outcome.failed_local_paths?.length;
      onJobChanged(); onGroupRemoved?.();
      say(`Removed ${g.group_name}.` + (failed ? ` ${failed} downloaded files could not be deleted.` : ""));
    } catch (error) { setFailure(`${g.group_name}: ${errorText(error, "It was not removed. Try again.")}`); }
    refresh();
    setRemoving(now => new Set([...now].filter(id => id !== g.group_id)));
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
      {tab === "directory" && <GroupDirectory {...{ client, initialProvider, refresh, onJobChanged, onBrowse, onProviders }} providers={active} onStatus={say} />}
    </div>
    <div role="tabpanel" hidden={tab !== "catalog"} id={id + "catalog-panel"} aria-labelledby={id + "catalog"} className="groups-own">
    <section className="panel" aria-label="Your groups">
      {(followed.length > 1 || (groups?.length ?? 0) > 5) && <div className="panel-toolbar group-toolbar">
        {(groups?.length ?? 0) > 5 && !ordering && <label className="group-search field"><span className="visually-hidden">Search groups</span><input type="search" placeholder="Search your groups" value={search} onChange={e => setSearch(e.target.value)} /></label>}
        {followed.length > 1 && <div className="crawl-plan">
          {schedule && !ordering && <label>Groups crawled at once <select value={schedule.schedule.groups_at_once} title="The others wait for their turn. All of them share the connections of your accounts."
            onChange={e => void crawlAtOnce(Number(e.target.value))}>{[...new Set([...AT_ONCE, schedule.schedule.groups_at_once])].sort((a, b) => a - b).map(n => <option key={n} value={n}>{n}</option>)}</select></label>}
          <span className="muted">{places.size ? "From top to bottom." : ordering ? "Move the most important newsgroup to the top." : "They take turns."}</span>
          {places.size > 0 && ordering && <button type="button" onClick={() => void reorder([])}>Take turns instead</button>}
          <button type="button" className={ordering ? "primary-btn" : undefined} aria-pressed={ordering} onClick={() => setOrdering(!ordering)}>
            {ordering ? "Done" : <><SortIcon size={16} />Crawl order…</>}</button></div>}
      </div>}
      {(failure || op.error || orderError) && <p role="alert">{failure || op.error || orderError}</p>}
      {visible && (ordering ? <CrawlOrder groups={followed} onOrder={reorder} />
        : visible.length ? <ul className="member-list">{visible.map(g => {
          if (g.removing || removing.has(g.group_id)) return <li key={g.group_id} className="group-row" aria-busy="true">
            <GroupHead group={g} providers={providers}><div className="group-status"><span role="status">Removing…</span></div></GroupHead></li>;
          const state = groupCrawlState(g, crawls.get(g.group_id) ?? [], schedule, providers, busy);
          const expanded = open === g.group_name;
          const place = places.get(g.group_id);
          const settings = () => setOpen(expanded ? "" : g.group_name);
          return <li key={g.group_id} className="group-row" onContextMenu={event => openMenu(event, () => [
            { label: "Browse", icon: CompassIcon, run: () => onBrowse(g.group_id) },
            (state.active || active.length > 0) && { label: state.active ? "Stop" : "Start", icon: state.active ? PauseIcon : PlayIcon, disabled: toggling.has(g.group_id), run: () => toggle(g, state.active) },
            { label: "Settings", icon: SlidersIcon, checked: expanded, run: settings },
            "separator",
            g.followed && followed.length > 1 && { label: "Crawl first", icon: ArrowUpIcon, disabled: place === 0,
              run: () => reorder([g, ...followed.filter(other => other !== g)].map(other => other.group_id)) },
            "separator",
            { label: g.followed ? "Unfollow" : "Follow", icon: g.followed ? CloseIcon : undefined, run: () => toggleFollow(g) },
            { label: "Remove…", icon: TrashIcon, danger: true, run: () => setRemove(g) },
          ], g.group_name)}>
            <GroupHead group={g} providers={providers} place={place === undefined ? undefined : place + 1} onBrowse={() => onBrowse(g.group_id)}>
              <CrawlStatus state={state} name={g.group_name} /></GroupHead>
            <div className="row-actions">
              {(state.active || active.length > 0) && <button type="button" className="group-toggle" aria-label={(state.active ? "Stop " : g.followed ? "Start " : "Follow and start ") + g.group_name}
                disabled={toggling.has(g.group_id)} onClick={() => void toggle(g, state.active)}>
                {toggling.get(g.group_id) ?? (state.active ? <><PauseIcon size={16} />Stop</> : <><PlayIcon size={16} />{g.followed ? "Start" : "Follow and start"}</>)}</button>}
              <button type="button" className="group-settings" aria-label={`${expanded ? "Close settings" : "Settings"} of ${g.group_name}`} aria-expanded={expanded} onClick={settings}>
                {expanded ? <><ChevronUpIcon size={16} />Close</> : <><SlidersIcon size={16} />Settings</>}</button>
            </div>
            {expanded && <GroupPanel client={client} group={g} providers={active} schedule={schedule} onSchedule={setSchedule} {...{ refresh, onJobChanged, onTransfers, onSettings }}>
              <button type="button" className="quiet-btn" aria-label={(g.followed ? "Unfollow " : "Follow ") + g.group_name} disabled={op.busy}
                onClick={() => void toggleFollow(g)}>{g.followed ? "Unfollow" : "Follow"}</button>
              <button type="button" className="quiet-btn" data-danger aria-label={"Remove " + g.group_name} onClick={event => { event.currentTarget.focus(); setRemove(g); }}>Remove…</button>
            </GroupPanel>}
          </li>;
        })}</ul> : <p className="empty-note">{groups?.length ? "No group matches." : "No groups yet. Find one, or add one by name, on the Find groups tab."}</p>)}
      {groups?.length === 0 && (active.length ? <button className="primary-btn" onClick={() => selectTab("directory")}>Find groups</button>
        : providers && <button className="primary-btn" onClick={onProviders}>Add a provider first</button>)}
    </section>
    </div>
    {remove && <GroupRemoval client={client} group={remove} close={() => setRemove(null)} onRemove={choice => void removeGroup(remove, choice)} />}
    {localUndo.toast}
    {status && <p role="status">{status}</p>}
    </div>;
}

/** All crawls of a newsgroup as one line, with a bar while there is something to measure. */
function CrawlStatus({ state, name }: { state: GroupCrawlState; name: string }) {
  const { progress, found, text, problem, back, covered, waiting } = state;
  const percent = progress?.total ? Math.floor(Math.min(1, progress.done / progress.total) * 100) : null;
  const read = progress && (progress.done > 0 || percent !== null) && (percent === null ? `${progress.done.toLocaleString()} headers`
    : `${percent}%, ${progress.done.toLocaleString()} of ${progress.total!.toLocaleString()} headers`);
  if (!text && !problem && !back && !covered) return null;
  return <div className="group-status">
    {progress && <progress value={percent ?? undefined} max={100} aria-label={`Crawl of ${name}`} />}
    <span>{[text, read].filter(Boolean).join(": ")}{waiting && `, ${waiting}`}</span>
    {found && <span>{found}</span>}
    {problem && <span className="group-problem">{problem}</span>}
    {back && <span>{back}</span>}
    {covered && <span>{covered}</span>}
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
    <span className="group-place">{index + 1}</span><strong>{g.group_name}</strong>
    <span className="row-actions">{([["first", "to the top", 0], ["up", "up", index - 1], ["down", "down", index + 1]] as const).map(([key, label, to]) =>
      <button key={key} type="button" className={key === "first" ? "quiet-btn" : "icon-button"} aria-label={`Move ${g.group_name} ${label}`} title={`Move ${label}`}
        data-move={key}
        disabled={key === "down" ? index === groups.length - 1 : index === 0} onClick={() => { pressed.current = { group: g.group_id, button: key }; move(g.group_id, to); }}>
        {key === "first" ? "To the top" : key === "up" ? <ArrowUpIcon size={16} /> : <ArrowDownIcon size={16} />}</button>)}</span></li>)}</ol>;
}
