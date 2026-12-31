import { createContext, useContext, useEffect, useId, useState } from "react";
import type { ApiClient } from "../api";
import type { ProviderDto, QueueAutoClearRule, QueueAutoClearSettings, UsenetQolSettings } from "../contracts";
import { useOperation } from "./FileDetails";
import { ReadStatus, useResource } from "./WorkspacePanels";

/** One full-document PUT across the four tabs. Only publish the normalized response. */
export function useUsenetSettings(client: ApiClient, enabled: boolean) {
  const supported = enabled && typeof client.getUsenetQolSettings === "function";
  const resource = useResource(async () => {
    const data = await client.getUsenetQolSettings();
    if (!data?.clutter_hygiene || !data.provider_routing || !data.disk_and_io || !data.archive_trap_warnings ||
      !data.volume_gap_detection || !data.propagation_delay || !data.par2_deobfuscation) throw new Error("Usenet settings unavailable.");
    return data;
  }, false);
  const { refresh, setData } = resource;
  useEffect(() => {
    if (!supported) return;
    // Let Strict Mode finish its mount check before issuing the initial read.
    let current = true;
    queueMicrotask(() => { if (current) void refresh(); });
    return () => { current = false; };
  }, [supported, refresh, client]);
  const op = useOperation();
  const [saved, setSaved] = useState("");
  const [revision, setRevision] = useState(0);
  function submit(title: string, update: () => Promise<UsenetQolSettings>) {
    setSaved("");
    void op.run(async () => {
      const confirmed = await update();
      setData(confirmed);
      setRevision(n => n + 1);
      setSaved(title);
    });
  }
  const save = (title: string, settings: UsenetQolSettings) => submit(title, () => client.updateUsenetQolSettings(settings));
  const saveRule = typeof client.updateQueueAutoClear === "function"
    ? (queue: Queue, rule: QueueAutoClearRule) => submit("Queue auto-clear", () => client.updateQueueAutoClear(queue, rule))
    : undefined;
  return { ...resource, supported, save, saveRule, saved, revision, saving: op.busy, saveError: op.error };
}
export type UsenetState = ReturnType<typeof useUsenetSettings>;

export const QueueSettingsContext = createContext<UsenetState | undefined>(undefined);

export function queueRules(settings: UsenetQolSettings): QueueAutoClearSettings {
  const rule: QueueAutoClearRule = { mode: "never", after_minutes: 60, include_failed: false };
  return settings.queue_auto_clear ?? { downloads: rule, jobs: { ...rule } };
}

type Queue = keyof QueueAutoClearSettings;
function RuleFields({ queue, rule, change }: { queue: Queue; rule: QueueAutoClearRule; change: (rule: QueueAutoClearRule) => void }) {
  const id = useId();
  return <div className="row-inline" role="group" aria-labelledby={id + "-title"}>
    <strong id={id + "-title"}>{queue === "downloads" ? "Downloads queue" : "Jobs queue"}</strong>
    <label>Auto-clear <select value={rule.mode} onChange={e => change({ ...rule, mode: e.target.value as QueueAutoClearRule["mode"] })}>
      <option value="never">Never</option><option value="on_restart">On restart</option>
      <option value="immediately">Immediately</option><option value="after_duration">After a set time</option>
    </select></label>
    {rule.mode === "after_duration" && <label htmlFor={id + "-minutes"}>Minutes <input id={id + "-minutes"} type="number" required min={1} max={43200} list={id}
      defaultValue={rule.after_minutes} onChange={e => { if (e.target.validity.valid) change({ ...rule, after_minutes: e.target.valueAsNumber }); }} />
      <datalist id={id}>{[5, 15, 60, 360, 1440, 10080].map(minutes => <option key={minutes} value={minutes} />)}</datalist></label>}
    <label htmlFor={id + "-failed"}><input id={id + "-failed"} type="checkbox" checked={rule.include_failed} onChange={e => change({ ...rule, include_failed: e.target.checked })} /> Also auto-clear failed items</label>
  </div>;
}

const queueHelp = <small>Auto-clear removes only queue history. It never deletes downloaded files or stops active jobs.</small>;

export function QueueAutoClear({ queue }: { queue: Queue }) {
  const state = useContext(QueueSettingsContext);
  if (!state?.data) return null;
  return <details><summary>Auto-clear</summary>
    <InlineRule key={state.revision} queue={queue} state={state} settings={state.data} />
    {state.saveError && <p role="alert">{state.saveError}</p>}
  </details>;
}

function InlineRule({ queue, state, settings }: { queue: Queue; state: UsenetState; settings: UsenetQolSettings }) {
  const rules = queueRules(settings);
  const [rule, change] = useState(rules[queue]);
  return <form onSubmit={e => {
    e.preventDefault();
    if (state.saveRule) state.saveRule(queue, rule);
    else state.save("Queue auto-clear", { ...settings, queue_auto_clear: { ...rules, [queue]: rule } });
  }}>
    <RuleFields {...{ queue, rule, change }} />
    {queueHelp}
    <button disabled={state.saving || state.pending || state.stale}>Save auto-clear</button>
  </form>;
}

const titles = {
  Providers: "Provider routing",
  Browsing: "Clutter filter and warnings",
  Automation: "Propagation and filenames",
  Storage: "Free space and background I/O",
};

type PanelProps = { tab: keyof typeof titles; qol?: UsenetState; providers?: ProviderDto[] };

export function UsenetPanel({ tab, qol, providers = [] }: PanelProps) {
  if (!qol?.supported) return null;
  const title = titles[tab];
  return <section className="panel" aria-label={title}><h2>{title}</h2>
    <ReadStatus {...qol} loading={!qol.data && !qol.error} retry={qol.refresh} />
    {qol.data && <SettingsForm key={qol.revision + JSON.stringify(qol.data)} tab={tab} providers={providers} settings={qol.data} state={qol} />}
    {qol.saveError && <p role="alert">{qol.saveError}</p>}
  </section>;
}

function SettingsForm({ tab, settings, providers, state }: {
  tab: PanelProps["tab"]; settings: UsenetQolSettings; providers: ProviderDto[]; state: UsenetState;
}) {
  const [rules, setRules] = useState(() => queueRules(settings));
  const [dirty, setDirty] = useState(false);
  const title = titles[tab];
  const { provider_routing: routing, propagation_delay: delay, archive_trap_warnings: traps,
    clutter_hygiene: clutter, disk_and_io: disk } = settings;
  const prefix = useId();
  const id = (name: string) => prefix + "-" + name;
  const toggle = (label: string, name: string, checked: boolean, help?: string) =>
    <label className="check-row" htmlFor={id(name)}><input id={id(name)} aria-describedby={help && id(help)} type="checkbox" name={name} defaultChecked={checked} /> {label}</label>;
  const number = (label: string, name: string, value: number | null, min: number, max: number, provider?: string) =>
    <label htmlFor={id(name)}>{label}<input id={id(name)} aria-describedby={provider === undefined ? undefined : id("routing-help")} type="number" name={name} min={min} max={max} step={1} required={provider === undefined}
      aria-label={provider === undefined ? undefined : label + " for " + provider} defaultValue={value ?? ""} /></label>;
  const extensions = (label: string, name: string, list: string[]) =>
    <div className="field wide"><label htmlFor={id(name)}>{label}</label>
      <input id={id(name)} type="text" name={name} aria-describedby={id(name + "-help")} defaultValue={list.join(", ")} />
      <small id={id(name + "-help")}>Up to 100 extensions without dots, separated by commas or spaces.</small></div>;

  function submit(data: FormData) {
    const checked = (key: string) => data.has(key);
    const count = (key: string) => Number(data.get(key));
    const list = (key: string) => String(data.get(key)).split(/[,\s]+/).filter(Boolean);
    const next = { ...settings };
    if (tab === "Providers") {
      const overrides = { ...routing.overrides };
      for (const { endpoint_id: id } of providers) {
        const priority = data.get("priority-" + id) ? count("priority-" + id) : null;
        const max_retention_days = data.get("retention-" + id) ? count("retention-" + id) : null;
        if (priority === null && max_retention_days === null) delete overrides[id];
        else overrides[id] = { priority, max_retention_days };
      }
      next.provider_routing = { ...routing, priority_tiers_enabled: checked("tiers"), retention_skip_enabled: checked("skip"), overrides };
    } else if (tab === "Browsing") {
      next.clutter_hygiene = { ...clutter, enabled: checked("clutter"), hide_tiny_files: checked("tiny"),
        tiny_file_max_bytes: count("bytes"), hide_companion_junk: checked("companions"), companion_extensions: list("extensions"),
        hide_crosspost_floods: checked("floods"), max_crosspost_groups: count("groups") };
      next.archive_trap_warnings = { ...traps, enabled: checked("traps"), dangerous_extensions: list("dangerous") };
      next.volume_gap_detection = { enabled: checked("gaps") };
    } else if (tab === "Automation") {
      next.queue_auto_clear = rules;
      next.propagation_delay = { ...delay, enabled: checked("delay"), min_post_age_minutes: count("age"),
        retry_window_minutes: count("window"), retry_delay_minutes: count("retry") };
      next.par2_deobfuscation = { enabled: checked("par2") };
    } else {
      next.disk_and_io = { ...disk, custom_free_space_enabled: checked("floor"), min_free_download_mib: count("download"),
        min_free_crawl_mib: count("crawl"), background_io_priority_enabled: checked("background") };
    }
    state.save(title, next);
  }

  return <form onChange={() => setDirty(true)} onSubmit={e => { e.preventDefault(); submit(new FormData(e.currentTarget)); }}>
    <fieldset className="provider-fields" disabled={state.saving || state.pending || state.stale}>
      <legend className="visually-hidden">{title}</legend>
      {tab === "Providers" && <>
        {toggle("Use provider priority tiers", "tiers", routing.priority_tiers_enabled)}
        {toggle("Skip providers beyond their retention", "skip", routing.retention_skip_enabled)}
        <small id={id("routing-help")}>Lower numbers go first. Leave a field blank to use the provider default.</small>
        {providers.map(({ endpoint_id: id, name }) => <div className="form-grid" key={id}>
          <h3 className="field-wide">{name}</h3>
          {number("Priority (0–99)", "priority-" + id, routing.overrides[id]?.priority ?? null, 0, 99, name)}
          {number("Max retention (days)", "retention-" + id, routing.overrides[id]?.max_retention_days ?? null, 1, 10000, name)}
        </div>)}
      </>}
      {tab === "Browsing" && <>
        {toggle("Enable clutter filter", "clutter", clutter.enabled, "clutter-help")}
        <small id={id("clutter-help")}>Choose what to hide. You can turn the filter off temporarily in Browse under Filters.</small>
        {toggle("Hide tiny files", "tiny", clutter.hide_tiny_files)}
        {number("Maximum tiny file size (bytes)", "bytes", clutter.tiny_file_max_bytes, 1, 1073741824)}
        {toggle("Hide companion files", "companions", clutter.hide_companion_junk)}
        {extensions("Companion extensions", "extensions", clutter.companion_extensions)}
        {toggle("Hide crosspost floods", "floods", clutter.hide_crosspost_floods)}
        {number("Maximum crosspost groups", "groups", clutter.max_crosspost_groups, 2, 50)}
        <h3>Warnings</h3>
        {toggle("Warn about archive traps", "traps", traps.enabled)}
        {extensions("Dangerous extensions", "dangerous", traps.dangerous_extensions)}
        {toggle("Warn about missing volumes in sets", "gaps", settings.volume_gap_detection.enabled)}
      </>}
      {tab === "Automation" && <>
        <h3>Queue auto-clear</h3>
        {queueHelp}
        {(["downloads", "jobs"] as const).map(queue => <RuleFields key={queue} queue={queue} rule={rules[queue]}
          change={rule => setRules({ ...rules, [queue]: rule })} />)}
        {toggle("Enable propagation delay", "delay", delay.enabled, "delay-help")}
        <small id={id("delay-help")}>Wait for new posts to reach providers before downloading. Retry missing articles within the window.</small>
        {number("Minimum post age (minutes)", "age", delay.min_post_age_minutes, 0, 1440)}
        {number("Retry window (minutes)", "window", delay.retry_window_minutes, 1, 1440)}
        {number("Retry delay (minutes)", "retry", delay.retry_delay_minutes, 1, 240)}
        {toggle("Use PAR2 to restore scrambled filenames for non-archive files", "par2", settings.par2_deobfuscation.enabled)}
      </>}
      {tab === "Storage" && <>
        {toggle("Use custom free space limits", "floor", disk.custom_free_space_enabled)}
        {number("Pause downloads below (MiB)", "download", disk.min_free_download_mib, 256, 1048576)}
        {number("Pause crawls below (MiB)", "crawl", disk.min_free_crawl_mib, 512, 1048576)}
        {toggle("Use background I/O priority on Windows", "background", disk.background_io_priority_enabled)}
      </>}
      <div className="form-actions"><button className="primary-btn" type="submit" disabled={!dirty}>Save {tab === "Providers" ? "provider" : tab.toLowerCase()} settings</button>
        <span role="status">{state.saving ? "Saving…" : !dirty && state.saved === title ? "Saved" : ""}</span></div>
    </fieldset>
  </form>;
}
