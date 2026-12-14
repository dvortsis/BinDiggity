import { useCallback, useEffect, useState } from "react";
import { type ApiClient, arrayField, errorText } from "../api";
import type {
  AutomationSwitchDto,
  DecisionEvidenceDto,
  EffectiveLimitsDto,
  PolicyAxis,
  PolicyExceptionDto,
  PolicyRuleDto,
  ProfileSettingsDto,
  ProviderStatsDto,
  ResourceProfile,
} from "../contracts";
import { type DensityMode, type ThemeDefinition, THEMES } from "../themes";
import { formatUtc } from "./StorageBackupPanel";

export const RESOURCE_PROFILES: { id: ResourceProfile; label: string }[] = [
  { id: "balanced", label: "Balanced" },
  { id: "browsing", label: "Browsing" },
  { id: "crawl", label: "Crawl" },
  { id: "download", label: "Download" },
  { id: "background", label: "Background" },
  { id: "custom", label: "Custom" },
];

const LIMIT_FIELDS: { key: keyof EffectiveLimitsDto; label: string }[] = [
  { key: "max_connections_per_provider", label: "Connections per provider" },
  { key: "prefetch_window", label: "Prefetch window" },
  { key: "batch_size", label: "Batch size" },
  { key: "max_concurrent_downloads", label: "Concurrent downloads" },
];

const DENSITIES: { id: DensityMode; label: string }[] = [
  { id: "compact", label: "Compact" },
  { id: "comfortable", label: "Comfortable" },
  { id: "spacious", label: "Spacious" },
];

export function humanizeKey(key: string): string {
  return key.split("_").map((w) => w.charAt(0).toUpperCase() + w.slice(1)).join(" ");
}

function isProfile(value: unknown): value is ProfileSettingsDto {
  const v = value as Partial<ProfileSettingsDto> | null;
  return !!v && typeof v.profile_name === "string" && !!v.effective_limits
    && typeof v.effective_limits.batch_size === "number";
}

export const LIGHT_THEMES = THEMES.filter((t) => t.scheme === "light");
export const DARK_THEMES = THEMES.filter((t) => t.scheme === "dark");

/** `<optgroup>`s listing all themes, grouped Light / Dark. */
export function ThemeOptions() {
  return (
    <>
      <optgroup label={`Light (${LIGHT_THEMES.length})`}>
        {LIGHT_THEMES.map((t) => <option key={t.id} value={t.id}>{t.name}</option>)}
      </optgroup>
      <optgroup label={`Dark (${DARK_THEMES.length})`}>
        {DARK_THEMES.map((t) => <option key={t.id} value={t.id}>{t.name}</option>)}
      </optgroup>
    </>
  );
}

function ThemeSwatch({ theme, selected, onSelect }: { theme: ThemeDefinition; selected: boolean; onSelect: () => void }) {
  const { tokens } = theme;
  return (
    <button type="button" className="theme-swatch" aria-pressed={selected} onClick={onSelect}
      style={{ background: tokens.surface, color: tokens.text, borderColor: selected ? tokens.accent : tokens.border }}>
      <span className="swatch-chips" aria-hidden="true">
        {[tokens.bg, tokens.surfaceAlt, tokens.accent, tokens.muted, tokens.danger].map((c, i) => (
          <span key={i} style={{ background: c }} />
        ))}
      </span>
      {theme.name}
    </button>
  );
}

export interface ThemesSettingsProps {
  client: ApiClient;
  themeId: string;
  density: DensityMode;
  onThemeChange: (themeId: string) => void;
  onDensityChange: (density: DensityMode) => void;
  switches: AutomationSwitchDto[];
  onToggleSwitch: (switchKey: string, enabled: boolean) => void;
}

/** Appearance, resource profile, automation switches, provider stats, and decision evidence. */
export function ThemesSettings({
  client, themeId, density, onThemeChange, onDensityChange, switches, onToggleSwitch,
}: ThemesSettingsProps) {
  const [profile, setProfile] = useState<ProfileSettingsDto | null>(null);
  const [customLimits, setCustomLimits] = useState<Record<keyof EffectiveLimitsDto, string> | null>(null);
  const [providerStats, setProviderStats] = useState<ProviderStatsDto[]>([]);
  const [evidence, setEvidence] = useState<DecisionEvidenceDto[]>([]);
  const [message, setMessage] = useState("");

  const applyProfile = (next: ProfileSettingsDto) => {
    setProfile(next);
    const source = next.custom_limits ?? next.effective_limits;
    setCustomLimits(
      Object.fromEntries(LIMIT_FIELDS.map(({ key }) => [key, String(source[key])])) as unknown as Record<keyof EffectiveLimitsDto, string>,
    );
  };

  const reload = useCallback(async () => {
    const [p, s, e] = await Promise.allSettled([
      client.getProfileSettings(),
      client.listProviderStats(),
      client.listDecisionEvidence(),
    ]);
    if (p.status === "fulfilled" && isProfile(p.value)) applyProfile(p.value);
    if (s.status === "fulfilled") setProviderStats(arrayField<ProviderStatsDto>(s.value, "providers"));
    if (e.status === "fulfilled") setEvidence(arrayField<DecisionEvidenceDto>(e.value, "events"));
  }, [client]);

  useEffect(() => {
    void reload();
  }, [reload]);

  const saveProfile = async (profileName: ResourceProfile, limits: EffectiveLimitsDto | null) => {
    try {
      const res = await client.updateProfileSettings({ profile_name: profileName, custom_limits: limits });
      if (isProfile(res)) applyProfile(res);
      setMessage(`Resource profile set to ${humanizeKey(profileName)}`);
      await reload();
    } catch (err) {
      setMessage(`Error: ${errorText(err, "Profile update failed")}`);
    }
  };

  const parsedCustom = customLimits && LIMIT_FIELDS.every(({ key }) => /^\d+$/.test(customLimits[key]) && Number(customLimits[key]) > 0)
    ? (Object.fromEntries(LIMIT_FIELDS.map(({ key }) => [key, Number(customLimits[key])])) as unknown as EffectiveLimitsDto)
    : null;

  return (
    <div className="section-columns">
      <p className="status-banner section-message" aria-live="polite">{message}</p>

      <section className="panel section-wide" aria-labelledby="appearance-heading">
        <h2 id="appearance-heading">Appearance</h2>
        <label>
          Density{" "}
          <select aria-label="Density" value={density} onChange={(e) => onDensityChange(e.target.value as DensityMode)}>
            {DENSITIES.map((d) => <option key={d.id} value={d.id}>{d.label}</option>)}
          </select>
        </label>
        {([["Light themes", LIGHT_THEMES], ["Dark themes", DARK_THEMES]] as const).map(([label, list]) => (
          <div key={label} role="group" aria-label={label}>
            <h3>{label} ({list.length})</h3>
            <div className="theme-gallery">
              {list.map((t) => (
                <ThemeSwatch key={t.id} theme={t} selected={t.id === themeId} onSelect={() => onThemeChange(t.id)} />
              ))}
            </div>
          </div>
        ))}
      </section>

      <section className="panel" aria-labelledby="profile-heading">
        <h2 id="profile-heading">Resource Profile</h2>
        <label>
          Profile{" "}
          <select aria-label="Resource profile" value={profile?.profile_name ?? "balanced"}
            onChange={(e) => {
              const next = e.target.value as ResourceProfile;
              if (next === "custom") {
                setProfile((prev) => (prev ? { ...prev, profile_name: "custom" } : prev));
                if (parsedCustom) void saveProfile("custom", parsedCustom);
              } else {
                void saveProfile(next, null);
              }
            }}>
            {RESOURCE_PROFILES.map((p) => <option key={p.id} value={p.id}>{p.label}</option>)}
          </select>
        </label>
        {profile ? (
          <dl className="stat-grid" aria-label="Effective limits">
            {LIMIT_FIELDS.map(({ key, label }) => (
              <div key={key} className="stat-row">
                <dt>{label}</dt><dd>{profile.effective_limits[key]}</dd>
              </div>
            ))}
          </dl>
        ) : (
          <p className="status-banner">Effective limits unavailable.</p>
        )}
        {profile?.profile_name === "custom" && customLimits && (
          <form onSubmit={(e) => {
            e.preventDefault();
            if (parsedCustom) void saveProfile("custom", parsedCustom);
          }}>
            {LIMIT_FIELDS.map(({ key, label }) => (
              <label key={key} className="stacked-label">
                {label}
                <input type="number" min={1} value={customLimits[key]}
                  onChange={(e) => setCustomLimits({ ...customLimits, [key]: e.target.value })} />
              </label>
            ))}
            <button type="submit" className="primary-btn" disabled={!parsedCustom}>Save Custom Limits</button>
          </form>
        )}
      </section>

      <section className="panel" aria-labelledby="automation-heading">
        <h2 id="automation-heading">Automation Switches</h2>
        {switches.length === 0 ? <p className="status-banner">No automation switches reported.</p> : (
          <ul className="member-list">
            {switches.map((s) => (
              <li key={s.switch_key}>
                <label className="row-inline">
                  <input type="checkbox" checked={s.enabled}
                    onChange={(e) => onToggleSwitch(s.switch_key, e.target.checked)} />
                  {humanizeKey(s.switch_key)}
                </label>
              </li>
            ))}
          </ul>
        )}
      </section>

      <section className="panel section-wide" aria-labelledby="provider-stats-heading">
        <div className="row-inline">
          <h2 id="provider-stats-heading" className="grow">Provider Contribution</h2>
          <button type="button" onClick={() => void reload()}>Refresh Activity</button>
        </div>
        {providerStats.length === 0 ? <p className="status-banner">No provider statistics.</p> : (
          <table className="data-table" aria-label="Provider contribution">
            <thead>
              <tr><th>Provider</th><th>Role</th><th>Conns</th><th>Epochs</th><th>Locations</th><th>Unscanned/partial</th><th>Unresolved</th><th>Pruned</th></tr>
            </thead>
            <tbody>
              {providerStats.map((p) => (
                <tr key={p.endpoint_id}>
                  <td>{p.name} <small className="status-banner">{p.host}:{p.port}</small></td>
                  <td>{p.role}</td>
                  <td>{p.max_connections}</td>
                  <td>{p.epoch_count}</td>
                  <td>{p.location_count.toLocaleString()}</td>
                  <td>{p.unscanned_or_partial_ranges}</td>
                  <td>{p.unresolved_ranges}</td>
                  <td>{p.pruned_ranges}</td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </section>

      <section className="panel section-wide" aria-labelledby="evidence-heading">
        <h2 id="evidence-heading">Recent Decision Evidence</h2>
        {evidence.length === 0 ? <p className="status-banner">No recorded decisions.</p> : (
          <ol className="job-list" aria-label="Decision evidence log">
            {evidence.map((ev) => (
              <li key={ev.event_id}>
                <small className="status-banner">{formatUtc(ev.recorded_at_utc)} · v{ev.policy_version}</small>{" "}
                <strong>{ev.trigger}</strong>{ev.scope_id ? ` [${ev.scope_id}]` : ""}: {ev.reason}
              </li>
            ))}
          </ol>
        )}
      </section>
    </div>
  );
}

const POLICY_AXES: { id: PolicyAxis; label: string }[] = [
  { id: "hide", label: "Hide" },
  { id: "block", label: "Block" },
  { id: "protect", label: "Protect" },
];

const RULE_TARGET_KINDS = ["logical_file", "real_set", "sender", "group", "predicate"] as const;
const EXCEPTION_TARGET_KINDS = ["logical_file", "membership", "real_set", "source_observation"] as const;

function RuleExceptionForm({ rule, onAdd }: { rule: PolicyRuleDto; onAdd: (kind: string, id: string) => void }) {
  const [kind, setKind] = useState<string>(EXCEPTION_TARGET_KINDS[0]);
  const [targetId, setTargetId] = useState("");
  const valid = /^\d+$/.test(targetId.trim());
  return (
    <form className="row-inline" onSubmit={(e) => {
      e.preventDefault();
      if (!valid) return;
      onAdd(kind, targetId.trim());
      setTargetId("");
    }}>
      <select aria-label={`Exception target kind for rule ${rule.rule_id}`} value={kind} onChange={(e) => setKind(e.target.value)}>
        {EXCEPTION_TARGET_KINDS.map((k) => <option key={k} value={k}>{humanizeKey(k)}</option>)}
      </select>
      <input aria-label={`Exception target ID for rule ${rule.rule_id}`} type="text" inputMode="numeric"
        value={targetId} onChange={(e) => setTargetId(e.target.value)} placeholder="Target ID" />
      <button type="submit" disabled={!valid}>Add Exception</button>
    </form>
  );
}

/** Policy rule authoring, enable/disable toggling, and per-target exceptions. */
export function PoliciesPanel({ client, onPoliciesChanged }: { client: ApiClient; onPoliciesChanged: () => void }) {
  const [rules, setRules] = useState<PolicyRuleDto[]>([]);
  const [exceptions, setExceptions] = useState<PolicyExceptionDto[]>([]);
  const [axis, setAxis] = useState<PolicyAxis>("hide");
  const [targetKind, setTargetKind] = useState<string>("sender");
  const [targetId, setTargetId] = useState("");
  const [predicate, setPredicate] = useState("");
  const [message, setMessage] = useState("");

  const reload = useCallback(async () => {
    try {
      const res = await client.listPolicies();
      setRules(arrayField<PolicyRuleDto>(res, "rules"));
      setExceptions(arrayField<PolicyExceptionDto>(res, "exceptions"));
    } catch {
      // Leave the previous listing in place; mutations report their own errors.
    }
  }, [client]);

  useEffect(() => {
    void reload();
  }, [reload]);

  const run = async (action: () => Promise<unknown>, success: string, failure: string) => {
    try {
      await action();
      setMessage(success);
      await reload();
      onPoliciesChanged();
    } catch (err) {
      setMessage(`Error: ${errorText(err, failure)}`);
    }
  };

  const trimmedId = targetId.trim();
  const idValid = trimmedId === "" || /^\d+$/.test(trimmedId);
  const needsId = targetKind === "logical_file" || targetKind === "real_set";

  const createRule = () => {
    let predicateJson: string | null = null;
    if (predicate.trim()) {
      try {
        predicateJson = JSON.stringify(JSON.parse(predicate));
      } catch {
        setMessage("Error: predicate must be valid JSON");
        return;
      }
    }
    if (needsId && !trimmedId) {
      setMessage("Error: a target ID is required for this target kind");
      return;
    }
    void run(
      () => client.createPolicy({ axis, target_kind: targetKind, target_id: trimmedId || null, predicate_json: predicateJson, enabled: true }),
      `Created ${axis} rule`,
      "Create rule failed",
    ).then(() => {
      setTargetId("");
      setPredicate("");
    });
  };

  return (
    <div className="section-columns">
      <p className="status-banner section-message" aria-live="polite">{message}</p>

      <section className="panel" aria-labelledby="policy-author-heading">
        <h2 id="policy-author-heading">Author Policy Rule</h2>
        <div role="group" aria-label="Policy axis" className="row-inline">
          {POLICY_AXES.map((a) => (
            <button key={a.id} type="button" aria-pressed={axis === a.id}
              className={a.id === "block" ? "danger-btn" : undefined} onClick={() => setAxis(a.id)}>
              {a.label}
            </button>
          ))}
        </div>
        <label className="stacked-label">
          Target kind
          <select aria-label="Rule target kind" value={targetKind} onChange={(e) => setTargetKind(e.target.value)}>
            {RULE_TARGET_KINDS.map((k) => <option key={k} value={k}>{humanizeKey(k)}</option>)}
          </select>
        </label>
        <label className="stacked-label">
          Target ID {needsId ? "(required)" : "(optional)"}
          <input aria-label="Rule target ID" type="text" inputMode="numeric" value={targetId}
            aria-invalid={!idValid} onChange={(e) => setTargetId(e.target.value)} />
        </label>
        <label className="stacked-label">
          Predicate JSON (optional)
          <textarea aria-label="Rule predicate JSON" rows={3} value={predicate}
            onChange={(e) => setPredicate(e.target.value)} placeholder='{"op":"contains","field":"sender","value":"spam"}' />
        </label>
        <button type="button" className="primary-btn" disabled={!idValid} onClick={createRule}>Create Rule</button>
      </section>

      <section className="panel section-wide" aria-labelledby="policy-rules-heading">
        <h2 id="policy-rules-heading">Policy Rules</h2>
        {rules.length === 0 ? <p className="status-banner">No policy rules.</p> : (
          <ul className="member-list">
            {rules.map((r) => {
              const ruleExceptions = exceptions.filter((x) => x.rule_id === r.rule_id);
              return (
                <li key={r.rule_id} className="rule-card">
                  <div className="row-inline">
                    <span className={`badge axis-${r.axis}`}>{r.axis}</span>
                    <span className="grow">
                      #{r.rule_id} {humanizeKey(r.target_kind)}{r.target_id !== null ? ` ${r.target_id}` : ""}
                      {r.predicate_json ? <code> {r.predicate_json}</code> : null}
                      <small className="status-banner"> · rev {r.rule_revision}</small>
                    </span>
                    <button type="button" aria-pressed={r.enabled} aria-label={`Rule ${r.rule_id} enabled`}
                      onClick={() => void run(() => client.togglePolicy(r.rule_id, !r.enabled),
                        `${r.enabled ? "Disabled" : "Enabled"} rule ${r.rule_id}`, "Toggle failed")}>
                      {r.enabled ? "Enabled" : "Disabled"}
                    </button>
                  </div>
                  {ruleExceptions.length > 0 && (
                    <ul className="exception-list" aria-label={`Exceptions for rule ${r.rule_id}`}>
                      {ruleExceptions.map((x) => (
                        <li key={x.exception_id}>Except {humanizeKey(x.target_kind)} {x.target_id}</li>
                      ))}
                    </ul>
                  )}
                  <RuleExceptionForm rule={r} onAdd={(kind, id) => void run(
                    () => client.addPolicyException(r.rule_id, kind, id),
                    `Added exception to rule ${r.rule_id}`,
                    "Add exception failed",
                  )} />
                </li>
              );
            })}
          </ul>
        )}
      </section>
    </div>
  );
}
