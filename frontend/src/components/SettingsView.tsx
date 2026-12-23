import { useId, useState, type CSSProperties } from "react";
import type { ApiClient } from "../api";
import type { AutomationSwitchDto, EffectiveLimitsDto, NewsgroupDto, ProfileSettingsDto, ProviderDto, ProviderStatsDto, ResourceProfile } from "../contracts";
import { defaultAppearancePreferences, FONT_SCALES, resolvePaletteTokens, SKINS, type AppearancePreferences, type FontScale } from "../skins";
import { AccountsPanel } from "./AccountsPanel";
import { ProvidersPanel } from "./ProvidersPanel";
import { RefreshIcon } from "./Icons";
import { PlaybackPanel } from "./PlaybackPanel";
import { SchedulePanel } from "./SchedulePanel";
import { ShortcutReference } from "./ShortcutsDialog";
import { formatUtc } from "./format";
import { StorageBackupPanel } from "./StorageBackupPanel";
import { DARK_THEMES, LIGHT_THEMES, LIMIT_FIELDS, RESOURCE_PROFILES, ThemeSwatch, humanizeKey } from "./ThemesSettings";
import { useOperation } from "./FileDetails";
import { inventoryResponse, ReadStatus, SectionTabs, useResource } from "./WorkspacePanels";

const tabs = ["Appearance", "Providers", "Automation", "Storage", "Shortcuts", "About"] as const;
export type SettingsTab = typeof tabs[number];
interface AppearanceProps {
  appearance: AppearancePreferences;
  onAppearanceChange: (patch: Partial<AppearancePreferences>) => void;
}
function Appearance({ appearance, onAppearanceChange: change }: AppearanceProps) {
  const scheme = resolvePaletteTokens(appearance.skin, appearance.palette).scheme;
  return <div className="settings-stack"><section className="panel"><h2>Skin</h2>
    <div className="skin-gallery">{SKINS.map(skin => {
      const t = skin[scheme];
      const style = { "--surface": t.surface, "--surface-alt": t.surfaceAlt, "--border": t.border, "--accent": t.accent, "--bg": t.bg } as CSSProperties;
      return <button className="skin-card" key={skin.id} aria-pressed={appearance.skin === skin.id} onClick={() => change({ skin: skin.id })}>
        <span aria-hidden="true" className="skin-preview-mini" data-skin={skin.id} style={style}>
          <span className="mini-rail"/><span className="mini-header"/><span className="mini-results"><i/><i/><i/></span>
        </span><strong>{skin.name}</strong></button>;
    })}</div></section>
    <section className="panel"><h2>Palette</h2><div className="row-inline">{(["skin-light", "skin-dark"] as const).map(palette =>
      <button key={palette} aria-pressed={appearance.palette === palette} onClick={() => change({ palette })}>
        {palette === "skin-light" ? "Skin Light" : "Skin Dark"}</button>)}</div>
      {([["Light", LIGHT_THEMES], ["Dark", DARK_THEMES]] as const).map(([label, themes]) => <section key={label}>
        <h3>{label} ({themes.length})</h3><div className="theme-gallery">{themes.map(t => <ThemeSwatch key={t.id} theme={t}
          selected={appearance.palette === t.id} onSelect={() => change({ palette: t.id })} />)}</div></section>)}</section>
    <section className="panel"><h2>Display</h2><div className="field-row"><label>Density <select value={appearance.density}
      onChange={e => change({ density: e.target.value as AppearancePreferences["density"] })}>
      {["compact", "comfortable", "spacious"].map(d => <option key={d} value={d}>{humanizeKey(d)}</option>)}</select></label>
      <label>Font Size <select value={appearance.fontScale} onChange={e => change({ fontScale: e.target.value as FontScale })}>
        {Object.keys(FONT_SCALES).map(s => <option key={s} value={s}>{s}%</option>)}</select></label>
      <label className="check-row"><input type="checkbox" checked={appearance.showFileTypeIcons} onChange={e => change({ showFileTypeIcons: e.target.checked })}/> Show file type icons</label>
      <label className="check-row"><input type="checkbox" checked={appearance.showItemCounts} onChange={e => change({ showItemCounts: e.target.checked })}/> Show item counts</label>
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
  return <><p>Current profile · <strong>{humanizeKey(confirmed.profile_name)}</strong></p>
    <dl className="stat-grid">{LIMIT_FIELDS.map(({key, label}) => <div className="stat-row" key={key}><dt>{label}</dt><dd>{confirmed.effective_limits[key]}</dd></div>)}</dl>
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
      <fieldset className="provider-fields" disabled={op.busy}><label>Resource profile<select value={profile} onChange={e => setProfile(e.target.value as ResourceProfile)}>
        {RESOURCE_PROFILES.map(p => <option key={p.id} value={p.id}>{p.label}</option>)}</select></label>
        {profile === "custom" && LIMIT_FIELDS.map(({key, label}) => {
          const [min, max] = LIMIT_BOUNDS[key];
          const id = `${hintId}-${key}`;
          return <div key={key} className="field"><label>{label}<input type="number" step="1" min={min} max={max}
            aria-describedby={id} required value={limits[key]} onChange={e => setLimits({ ...limits, [key]: e.target.value })}/></label>
            <small id={id} className="muted">Allowed range: {min}–{max}</small></div>;
        })}
        <button disabled={profile === "custom" && !valid}>Apply Profile</button></fieldset></form>
    {op.error && <p role="alert">{op.error}</p>}</>;
}

/** What each switch does. */
const SWITCH_EFFECTS: Record<string, string> = {
  offline_mode: "Stops all contact with providers.",
  pause_all: "Pauses all jobs and watch checks.",
  optional_automation: "Master switch for the automatic work below. Off stops all of it.",
  auto_crawl: "Scans the groups you follow for new posts, more often where more is posted.",
  auto_prefetch: "Loads the next few files while you browse, when nothing you asked for is waiting.",
  auto_backup: "Backs up your settings, rules and saved searches once a day.",
  auto_backup_full: "Makes a full copy of the catalog once a week, while no job is running. Each is as large as the catalog.",
  auto_backup_cleanup: "Removes old automatic backups once newer ones are in place. Choose how many to keep under Storage.",
  auto_maintenance: "Tidies the catalog database once a day while no job is running.",
  auto_delete_on_block: "Deletes the downloaded copy when you block a file.",
  auto_extract: "Lists the contents of each downloaded archive. Nothing is unpacked.",
};

const MASTER_SWITCH = "optional_automation";

function SwitchRow({ item, disabled, onSwitch }: { item: AutomationSwitchDto; disabled: boolean; onSwitch: (key: string, enabled: boolean) => void }) {
  const id = "switch-" + item.switch_key;
  return <li className="setting" title={"Changed " + formatUtc(item.updated_at_utc)}>
    <input id={id} type="checkbox" checked={item.enabled} disabled={disabled} aria-describedby={id + "-effect"}
      onChange={e => onSwitch(item.switch_key, e.target.checked)} />
    <label htmlFor={id}>{humanizeKey(item.switch_key)}</label>
    <small id={id + "-effect"}>{SWITCH_EFFECTS[item.switch_key]}</small></li>;
}

type Switches = ReturnType<typeof useResource<{switches: AutomationSwitchDto[]}>>;
function Automation({ client, providers, switches, pendingSwitch, onSwitch }: {
  client: ApiClient; providers: Providers; switches: Switches; pendingSwitch: string | null; onSwitch: (key: string, enabled: boolean) => void;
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
  const dependents = [...rows.values()].filter(s => s.switch_key.startsWith("auto_"));
  const general = [...rows.values()].filter(s => s !== master && !dependents.includes(s));
  return <div className="section-columns"><div className="panel-column">
    <section className="panel"><h2>Automation Switches</h2><ReadStatus {...switches} loading={!switches.data && !switches.error} retry={switches.refresh}/>
    {rows.size === 0 && switches.data && <p className="empty-note">No automation switches reported.</p>}
    {rows.size > 0 && <ul className="member-list">{general.map(row)}
      {master && row(master)}{dependents.length > 0 && <li className="switch-dependents" data-off={master && !master.enabled || undefined}>
        <ul className="member-list" aria-label="Automatic work">{dependents.map(row)}</ul></li>}</ul>}</section>
    <PlaybackPanel client={client}/>
    <section className="panel"><h2>Resource Profile</h2>
    <ReadStatus {...profile} loading={!profile.data && !profile.error} retry={profile.refresh} />
    {profile.data && <ProfileForm confirmed={profile.data} save={async (profile_name, custom_limits) => {
      const saved = await client.updateProfileSettings({ profile_name, custom_limits });
      profile.setData(saved);
      return saved;
    }} />}</section></div>
    <div className="panel-column"><SchedulePanel client={client} providers={providers.data?.providers ?? []} onSwitchesChanged={() => void switches.refresh()}/></div></div>;
}

type Providers = ReturnType<typeof useResource<{providers: ProviderDto[]}>>;
function Providers({ client, providers, onProviderCreated, usageRevision }: {
  client: ApiClient; providers: Providers; onProviderCreated?: (id: string) => void; usageRevision?: number;
}) {
  const stats = useResource(() => inventoryResponse(client.listProviderStats(), "providers"));
  const records = new Map(stats.data?.providers.map(row => [row.endpoint_id, row]));
  const endpoints = new Map<string, ProviderDto | ProviderStatsDto>(records);
  for (const provider of providers.data?.providers ?? []) endpoints.set(provider.endpoint_id, provider);
  return <><ReadStatus {...providers} loading={!providers.data && !providers.error} retry={providers.refresh}/>
    <ProvidersPanel client={client} providers={providers.data?.providers ?? []} onCreated={onProviderCreated} onChanged={async () => {
      await Promise.all([providers.refresh(), stats.refresh()]);
    }}/>
    <AccountsPanel client={client} revision={JSON.stringify([usageRevision, providers.data?.providers])} />
    {(endpoints.size > 0 || stats.error) && <section className="panel"><div className="panel-heading"><h2>Provider Contribution</h2>
      <button disabled={stats.pending} onClick={stats.refresh}><RefreshIcon size={16} />Refresh Activity</button></div>
      <p className="panel-lead">What each provider has added to your catalog, and which ranges are still open.</p>
      <ReadStatus {...stats} loading={!stats.data && !stats.error} retry={stats.refresh} />
      {!endpoints.size && (stats.data || stats.error) && <p>Statistics unavailable.</p>}
      {!!endpoints.size && <div className="table-scroll"><table className="data-table" aria-label="Provider contribution"><thead><tr>
        {["Provider", "Endpoint", "Role", "Max connections", "Epochs", "Locations", "Unscanned/partial", "Unresolved", "Pruned"].map(s => <th key={s} scope="col">{s}</th>)}
      </tr></thead><tbody>{[...endpoints.values()].map(p => {
        const s = records.get(p.endpoint_id);
        const values = s && [s.epoch_count, s.location_count, s.unscanned_or_partial_ranges, s.unresolved_ranges, s.pruned_ranges];
        return <tr key={p.endpoint_id}><th scope="row">{p.name}</th><td>{p.host}:{p.port}</td><td>{humanizeKey(p.role)}</td><td>{p.max_connections}</td>
          {values?.some(Number.isFinite) ? values.map((v,i) => <td key={i}>{Number.isFinite(v) ? v : "Unavailable"}</td>) :
            <td colSpan={5}>Statistics unavailable.</td>}</tr>;
      })}</tbody></table></div>}</section>}</>;
}

interface SettingsProps extends AppearanceProps {
  onProviderCreated?: (id: string) => void;
  /** Changes when the server reports new usage. */
  usageRevision?: number;
  client: ApiClient; tab: SettingsTab; setTab: (tab: SettingsTab) => void; providers: Providers; switches: Switches;
  pendingSwitch: string | null; onSwitch: (key: string, enabled: boolean) => void;
  groups: NewsgroupDto[]; catalogRevision?: number; onCatalogChanged: () => void;
}
export function SettingsView(props: SettingsProps) {
  const { tab, setTab, appearance } = props;
  const retro = appearance.skin === "retro-90s" || appearance.skin === "retro-futuristic";
  return <SectionTabs label="Settings" tabs={tabs} value={tab} change={setTab}>
    {tab === "Appearance" && <Appearance {...props}/>}
    {tab === "Providers" && <Providers {...props}/>}
    {tab === "Automation" && <Automation {...props}/>}
    {tab === "Storage" && <StorageBackupPanel {...props}/>}
    {tab === "Shortcuts" && <section className="panel"><h2>Keyboard shortcuts</h2><ShortcutReference /></section>}
    {tab === "About" && <section className="panel about-panel"><img src="/branding/logos/about-logo.webp" alt="" />
      <div><h2>BinDiggity</h2><p><em>No diggity. Just binaries.</em></p>
      <p>BinDiggity keeps your catalog, preferences and downloads in your private data directory.
        The runtime uses no AI or machine learning libraries, models or services.</p>
      </div></section>}
  </SectionTabs>;
}
