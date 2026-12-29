import { useEffect, useId, useState, type CSSProperties } from "react";
import type { ApiClient } from "../api";
import type { AutomationSwitchDto, EffectiveLimitsDto, NewsgroupDto, ProfileSettingsDto, ProviderDto, ProviderStatsDto, ResourceProfile } from "../contracts";
import { defaultAppearancePreferences, FONT_SCALES, resolvePaletteTokens, SKINS, type AppearancePreferences, type FontScale } from "../skins";
import { UsenetPanel, useUsenetSettings, type UsenetState } from "./UsenetSettings";
import { AccountsPanel } from "./AccountsPanel";
import { BrowsingSettings } from "./BrowsingSettings";
import type { ClickActions } from "./clickActions";
import type { DefaultViews } from "./views";
import { ContentChecksSettings, IDENTIFY_SWITCH } from "./ContentChecks";
import { ProvidersPanel } from "./ProvidersPanel";
import { RefreshIcon } from "./Icons";
import { PlaybackPanel } from "./PlaybackPanel";
import { SchedulePanel } from "./SchedulePanel";
import { ShortcutReference } from "./ShortcutsDialog";
import { formatUtc } from "./format";
import { StorageBackupPanel } from "./StorageBackupPanel";
import { DARK_THEMES, LIGHT_THEMES, LIMIT_FIELDS, RESOURCE_PROFILES, ThemeSwatch, humanizeKey, switchLabel } from "./ThemesSettings";
import { useOperation } from "./FileDetails";
import { inventoryResponse, ReadStatus, SectionTabs, useResource } from "./WorkspacePanels";
import { off } from "./tip";

const tabs = ["Appearance", "Browsing", "Providers", "Automation", "Storage", "Shortcuts"] as const;
export type SettingsTab = typeof tabs[number];
interface AppearanceProps {
  appearance: AppearancePreferences;
  onAppearanceChange: (patch: Partial<AppearancePreferences>) => void;
}
function Appearance({ appearance, onAppearanceChange: change }: AppearanceProps) {
  const scheme = resolvePaletteTokens(appearance.skin, appearance.palette).scheme;
  return <div className="settings-stack"><section className="panel"><h2>Skin</h2>
    <div className="skin-gallery" data-scheme={scheme}>{SKINS.map(skin => {
      const t = skin[scheme];
      const style = { "--surface": t.surface, "--surface-alt": t.surfaceAlt, "--border": t.border, "--accent": t.accent, "--bg": t.bg } as CSSProperties;
      return <button className="skin-card" key={skin.id} aria-pressed={appearance.skin === skin.id} onClick={() => change({ skin: skin.id })}>
        <span aria-hidden="true" className="skin-preview-mini" data-skin={skin.id} style={style}>
          <span className="mini-rail"/><span className="mini-header"/><span className="mini-results"><i/><i/><i/></span>
        </span><strong>{skin.name}</strong></button>;
    })}</div></section>
    <section className="panel"><h2>Colors</h2><p className="panel-lead">Use the skin's own colors, or pick a palette for every skin.</p>
      <h3>The skin's own colors</h3><div className="row-inline">{(["skin-light", "skin-dark"] as const).map(palette =>
      <button key={palette} aria-pressed={appearance.palette === palette} onClick={() => change({ palette })}>
        {palette === "skin-light" ? "Light" : "Dark"}</button>)}</div>
      {([["Light", LIGHT_THEMES], ["Dark", DARK_THEMES]] as const).map(([label, themes]) => <section key={label}>
        <h3>{label} palettes</h3><div className="theme-gallery">{themes.map(t => <ThemeSwatch key={t.id} theme={t}
          selected={appearance.palette === t.id} onSelect={() => change({ palette: t.id })} />)}</div></section>)}</section>
    <section className="panel"><h2>Display</h2><div className="field-row"><label>Density <select value={appearance.density}
      onChange={e => change({ density: e.target.value as AppearancePreferences["density"] })}>
      {["compact", "comfortable", "spacious"].map(d => <option key={d} value={d}>{humanizeKey(d)}</option>)}</select></label>
      <label>Text size <select value={appearance.fontScale} onChange={e => change({ fontScale: e.target.value as FontScale })}>
        {Object.keys(FONT_SCALES).map(s => <option key={s} value={s}>{s}%</option>)}</select></label>
      <label className="check-row"><input type="checkbox" checked={appearance.showFileTypeIcons} onChange={e => change({ showFileTypeIcons: e.target.checked })}/> File type icons</label>
      <label className="check-row"><input type="checkbox" checked={appearance.showItemCounts} onChange={e => change({ showItemCounts: e.target.checked })}/> Item counts in the navigation</label>
    </div></section>
    <div className="row-inline"><button type="button" onClick={() => change(defaultAppearancePreferences())}>Reset all appearance settings</button></div>
  </div>;
}

const LIMIT_BOUNDS: Record<keyof EffectiveLimitsDto, readonly [number, number]> = {
  max_connections_per_provider: [1, 16],
  prefetch_window: [0, 32],
  batch_size: [1, 25000],
  max_concurrent_downloads: [1, 16],
};

function limitDraft(limits: EffectiveLimitsDto) {
  return Object.fromEntries(LIMIT_FIELDS.map(({key}) => [key, String(limits[key])]));
}

function ProfileForm({ confirmed, save }: {
  confirmed: ProfileSettingsDto;
  save: (p: ResourceProfile, limits: EffectiveLimitsDto | null) => Promise<ProfileSettingsDto>;
}) {
  const hintId = useId();
  const [profile, setProfile] = useState(confirmed.profile_name);
  const [limits, setLimits] = useState(() => limitDraft(confirmed.effective_limits));
  const op = useOperation();
  const valid = LIMIT_FIELDS.every(({key}) => {
    const [min, max] = LIMIT_BOUNDS[key];
    const value = Number(limits[key]);
    return /^\d+$/.test(limits[key]) && Number.isSafeInteger(value) && value >= min && value <= max;
  });
  const changed = profile !== confirmed.profile_name || (profile === "custom" && LIMIT_FIELDS.some(({key}) => limits[key] !== String(confirmed.effective_limits[key])));
  return <><p className="panel-lead">How much BinDiggity does at once.</p>
    <form onSubmit={e => {
      e.preventDefault();
      if (profile === "custom" && !valid) return;
      void op.run(async () => {
        const customLimits = profile === "custom"
          ? Object.fromEntries(LIMIT_FIELDS.map(({key}) => [key, Number(limits[key])])) as unknown as EffectiveLimitsDto
          : null;
        const saved = await save(profile, customLimits);
        setProfile(saved.profile_name);
        setLimits(limitDraft(saved.effective_limits));
      });
    }}>
      <fieldset className="provider-fields" disabled={op.busy}><label>Profile<select value={profile} onChange={e => setProfile(e.target.value as ResourceProfile)}>
        {RESOURCE_PROFILES.map(p => <option key={p.id} value={p.id}>{p.label}</option>)}</select></label>
        {profile === "custom" && LIMIT_FIELDS.map(({key, label}) => {
          const [min, max] = LIMIT_BOUNDS[key];
          const id = `${hintId}-${key}`;
          return <div key={key} className="field"><label>{label}<input type="number" step="1" min={min} max={max}
            aria-describedby={id} required value={limits[key]} onChange={e => setLimits({ ...limits, [key]: e.target.value })}/></label>
            <small id={id} className="muted">Allowed range: {min}–{max}</small></div>;
        })}
        {changed && <button className="primary-btn" disabled={profile === "custom" && !valid} {...off(profile === "custom" && !valid && "A limit is outside of its allowed range")}>Apply profile</button>}</fieldset></form>
    {profile !== "custom" && <dl className="stat-grid" aria-label="Limits now">{LIMIT_FIELDS.map(({key, label}) => <div className="stat-row" key={key}><dt>{label}</dt><dd>{confirmed.effective_limits[key].toLocaleString()}</dd></div>)}</dl>}
    {changed && profile !== "custom" && <p className="muted">These are the limits of the {humanizeKey(confirmed.profile_name).toLowerCase()} profile. They change when you apply.</p>}
    {op.error && <p role="alert">{op.error}</p>}</>;
}

/** What each switch does. */
const SWITCH_EFFECTS: Record<string, string> = {
  offline_mode: "Stops all contact with providers.",
  pause_all: "Pauses crawls, downloads and watch checks.",
  optional_automation: "The main switch for everything below, automatic refresh and backups.",
  auto_crawl: "Looks for new posts in the newsgroups you follow.",
  auto_prefetch: "Only when nothing you asked for is waiting.",
  auto_maintenance: "Checks the database and keeps it fast. Runs while no job is running.",
  auto_delete_on_block: "When you block a file, its downloaded copy is deleted too. Protected files are kept.",
  auto_extract: "Nothing is unpacked.",
};

/** The order of the automatic work, the most used first. */
const ORDER = ["auto_prefetch", "auto_extract", "auto_delete_on_block", "auto_maintenance"];
const MASTER_SWITCH = "optional_automation";

function SwitchRow({ item, disabled, onSwitch }: { item: AutomationSwitchDto; disabled: boolean; onSwitch: (key: string, enabled: boolean) => void }) {
  const id = "switch-" + item.switch_key;
  return <li className="setting" title={"Changed " + formatUtc(item.updated_at_utc)}>
    <input id={id} type="checkbox" checked={item.enabled} disabled={disabled} aria-describedby={id + "-effect"}
      onChange={e => onSwitch(item.switch_key, e.target.checked)} />
    <label htmlFor={id}>{switchLabel(item.switch_key)}</label>
    <small id={id + "-effect"}>{SWITCH_EFFECTS[item.switch_key]}</small></li>;
}

type Switches = ReturnType<typeof useResource<{switches: AutomationSwitchDto[]}>>;
/** These have their own controls: backups under Storage, Pause all beside the other pauses, and automatic refresh and the checks of scrambled files with their settings. */
const SHOWN_ELSEWHERE = ["auto_crawl", IDENTIFY_SWITCH, "pause_all", "auto_backup", "auto_backup_full", "auto_backup_cleanup"];
function Automation({ client, qol, providers, switches, pendingSwitch, onSwitch, setTab, onGroups, onJobs }: {
  client: ApiClient; qol?: UsenetState; providers: Providers; switches: Switches; pendingSwitch: string | null; onSwitch: (key: string, enabled: boolean) => void;
  setTab: (tab: SettingsTab) => void; onGroups: () => void; onJobs?: () => void;
}) {
  const profile = useResource(async () => {
    const result = await client.getProfileSettings();
    if (!RESOURCE_PROFILES.some(p => p.id === result?.profile_name) || !LIMIT_FIELDS.every(({key}) =>
      Number.isFinite(result.effective_limits?.[key]))) throw new Error("Resource profile unavailable.");
    return result;
  });
  const rows = new Map(switches.data?.switches.map(s => [s.switch_key, s]));
  const row = (s: AutomationSwitchDto) => <SwitchRow key={s.switch_key} item={s} disabled={pendingSwitch !== null} onSwitch={onSwitch} />;
  const master = rows.get(MASTER_SWITCH);
  const refresh = rows.get("auto_crawl");
  const dependents = [...rows.values()].filter(s => s.switch_key.startsWith("auto_") && !SHOWN_ELSEWHERE.includes(s.switch_key))
    .sort((a, b) => (ORDER.indexOf(a.switch_key) + 1 || 99) - (ORDER.indexOf(b.switch_key) + 1 || 99));
  const general = [...rows.values()].filter(s => s !== master && !dependents.includes(s) && !SHOWN_ELSEWHERE.includes(s.switch_key));
  return <div className="section-columns"><div className="panel-column">
    <section className="panel"><h2>What runs by itself</h2><ReadStatus {...switches} loading={!switches.data && !switches.error} retry={switches.refresh}/>
    {rows.size === 0 && switches.data && <p className="empty-note">No switches were reported.</p>}
    {rows.size > 0 && <ul className="member-list">{general.map(row)}
      {master && row(master)}{dependents.length > 0 && <li className="switch-dependents" data-off={master && !master.enabled || undefined}>
        <ul className="member-list" aria-label="Automatic work">{dependents.map(row)}</ul></li>}</ul>}
    <p className="panel-footer muted">Automatic backups are set up under <button type="button" className="link-button" onClick={() => setTab("Storage")}>Storage</button>.</p></section>
    {typeof client.getContentChecks === "function" && <ContentChecksSettings client={client} item={rows.get(IDENTIFY_SWITCH)} off={pendingSwitch !== null} onSwitch={onSwitch} onJobs={onJobs} />}
    <UsenetPanel tab="Automation" qol={qol}/>
    <PlaybackPanel client={client}/>
    <section className="panel"><h2>Resource profile</h2>
    <ReadStatus {...profile} loading={!profile.data && !profile.error} retry={profile.refresh} />
    {profile.data && <ProfileForm confirmed={profile.data} save={async (profile_name, custom_limits) => {
      const saved = await client.updateProfileSettings({ profile_name, custom_limits });
      profile.setData(saved);
      return saved;
    }} />}</section></div>
    <div className="panel-column"><SchedulePanel client={client} providers={providers.data?.providers ?? []} refreshSwitch={refresh && row(refresh)}
      switchState={[...rows.values()].map(s => s.switch_key + s.enabled).join()} onSwitchesChanged={() => void switches.refresh()} onGroups={onGroups}/></div></div>;
}

/** While the posts are counted for the first time, the page asks this often how far that is. */
const COUNTING_MS = 3_000;
/** Posts are read in ranges of article numbers. */
const PROVIDER_COLUMNS = [
  ["Posts found", "Posts in the catalog that this provider has"],
  ["Open ranges", "Ranges of article numbers that are not read to their end yet"],
  ["Ranges with errors", "Ranges that could not be read"],
  ["Ranges cleaned up", "Ranges whose posts were removed from the catalog"],
  ["Numbering periods", "One for each newsgroup, and another each time the provider starts to count its posts again"],
] as const;

type Providers = ReturnType<typeof useResource<{providers: ProviderDto[]}>>;
function Providers({ client, qol, providers, onProviderCreated, usageRevision }: {
  client: ApiClient; qol?: UsenetState; providers: Providers; onProviderCreated?: (id: string) => void; usageRevision?: number;
}) {
  const stats = useResource(() => inventoryResponse(client.listProviderStats(), "providers"));
  const { refresh } = stats;
  const counting = stats.data?.counting;
  useEffect(() => {
    if (!counting) return;
    const timer = setInterval(() => { if (!document.hidden) void refresh(); }, COUNTING_MS);
    return () => clearInterval(timer);
  }, [!counting, refresh]);
  const posts = counting && `Counting, ${Math.floor(100 * counting.done / counting.total)}%`;
  const records = new Map(stats.data?.providers.map(row => [row.endpoint_id, row]));
  const endpoints = new Map<string, ProviderDto | ProviderStatsDto>(records);
  for (const provider of providers.data?.providers ?? []) endpoints.set(provider.endpoint_id, provider);
  return <><ReadStatus {...providers} loading={!providers.data && !providers.error} retry={providers.refresh}/>
    <ProvidersPanel client={client} providers={providers.data?.providers ?? []} onCreated={onProviderCreated} onChanged={async () => {
      await Promise.all([providers.refresh(), stats.refresh()]);
    }}/>
    <UsenetPanel tab="Providers" qol={qol} providers={providers.data?.providers} />
    <AccountsPanel client={client} revision={JSON.stringify([usageRevision, providers.data?.providers])} />
    {(endpoints.size > 0 || stats.error) && <section className="panel"><div className="panel-heading"><h2>What each provider added</h2>
      <button className="icon-button" aria-label="Refresh activity" title="Refresh" disabled={stats.pending && !counting} onClick={stats.refresh}><RefreshIcon size={16} /></button></div>
      <ReadStatus {...stats} loading={!stats.data && !stats.error} retry={stats.refresh} />
      {!endpoints.size && (stats.data || stats.error) && <p>Statistics unavailable.</p>}
      {!!endpoints.size && <div className="table-scroll"><table className="data-table" aria-label="Provider contribution"><thead><tr>
        <th scope="col">Provider</th>{PROVIDER_COLUMNS.map(([name, meaning]) => <th key={name} scope="col" className="numeric" title={meaning}>{name}</th>)}
      </tr></thead><tbody>{[...endpoints.values()].map(p => {
        const s = records.get(p.endpoint_id);
        const values = s && [s.location_count, s.unscanned_or_partial_ranges, s.unresolved_ranges, s.pruned_ranges, s.epoch_count];
        return <tr key={p.endpoint_id}><th scope="row">{p.name}</th>
          {values?.some(Number.isFinite) ? values.map((v,i) => <td key={i} className="numeric">{Number.isFinite(v) ? v?.toLocaleString() : i === 0 && posts || "Unknown"}</td>) :
            <td colSpan={5}>Statistics unavailable.</td>}</tr>;
      })}</tbody></table></div>}</section>}</>;
}

interface SettingsProps extends AppearanceProps {
  qol?: UsenetState;
  /** Opens the newsgroups, where each has its own settings. */
  onGroups: () => void;
  /** Opens the page with the progress of the checks of scrambled files. */
  onJobs?: () => void;
  clicks: ClickActions;
  onClicksChange: (clicks: ClickActions) => void;
  views: DefaultViews;
  onViewsChange: (views: DefaultViews) => void;
  onProviderCreated?: (id: string) => void;
  /** Changes when the server reports new usage. */
  usageRevision?: number;
  client: ApiClient; tab: SettingsTab; setTab: (tab: SettingsTab) => void; providers: Providers; switches: Switches;
  pendingSwitch: string | null; onSwitch: (key: string, enabled: boolean) => void;
  groups: NewsgroupDto[]; onCatalogChanged: () => void;
}
export function SettingsView(props: SettingsProps) {
  const { tab, setTab } = props;
  const local = useUsenetSettings(props.client, !props.qol);
  const qol = props.qol ?? local;
  return <SectionTabs label="Settings" tabs={tabs} value={tab} change={setTab}>
    {tab === "Appearance" && <Appearance {...props}/>}
    {tab === "Browsing" && <BrowsingSettings client={props.client} qol={qol} clicks={props.clicks} onChange={props.onClicksChange} views={props.views} onViewsChange={props.onViewsChange} />}
    {tab === "Providers" && <Providers {...props} qol={qol}/>}
    {tab === "Automation" && <Automation {...props} qol={qol}/>}
    {tab === "Storage" && <StorageBackupPanel {...props} qol={qol}/>}
    {tab === "Shortcuts" && <section className="panel"><h2>Keyboard shortcuts</h2><ShortcutReference /></section>}
  </SectionTabs>;
}
