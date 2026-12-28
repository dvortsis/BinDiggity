import type { EffectiveLimitsDto, ResourceProfile } from "../contracts";
import { CheckIcon } from "./Icons";
import { type ThemeDefinition, THEMES } from "../themes";

export const RESOURCE_PROFILES: { id: ResourceProfile; label: string }[] = [
  { id: "balanced", label: "Balanced" },
  { id: "browsing", label: "Browsing" },
  { id: "crawl", label: "Crawl" },
  { id: "download", label: "Download" },
  { id: "background", label: "Background" },
  { id: "custom", label: "Custom" },
];

export const LIMIT_FIELDS: { key: keyof EffectiveLimitsDto; label: string }[] = [
  { key: "max_connections_per_provider", label: "Connections per provider" },
  { key: "prefetch_window", label: "Files loaded ahead" },
  { key: "batch_size", label: "Headers per request" },
  { key: "max_concurrent_downloads", label: "Downloads at once" },
];

export function humanizeKey(key: string): string {
  return key.split("_").map((w) => w.charAt(0).toUpperCase() + w.slice(1)).join(" ");
}

/** What each automation switch is called wherever it is shown. */
const SWITCH_LABELS: Record<string, string> = {
  offline_mode: "Offline mode",
  pause_all: "Pause all",
  optional_automation: "Automatic work",
  auto_crawl: "Automatic refresh",
  auto_prefetch: "Load the next files while you browse",
  auto_backup: "Back up settings every day",
  auto_backup_full: "Back up the full catalog every week",
  auto_backup_cleanup: "Delete old automatic backups",
  auto_maintenance: "Tidy the catalog database every day",
  auto_delete_on_block: "Delete downloads of blocked files",
  auto_identify: "Identify scrambled files",
  auto_extract: "List the contents of downloaded archives",
};
export const switchLabel = (key: string) => SWITCH_LABELS[key] ?? humanizeKey(key);

export const LIGHT_THEMES = THEMES.filter((t) => t.scheme === "light");
export const DARK_THEMES = THEMES.filter((t) => t.scheme === "dark");

/** `<optgroup>`s listing all themes, grouped Light / Dark. */
export function ThemeOptions() {
  return (
    <>
      <optgroup label="Light palettes">
        {LIGHT_THEMES.map((t) => <option key={t.id} value={t.id}>{t.name}</option>)}
      </optgroup>
      <optgroup label="Dark palettes">
        {DARK_THEMES.map((t) => <option key={t.id} value={t.id}>{t.name}</option>)}
      </optgroup>
    </>
  );
}

export function ThemeSwatch({ theme, selected, onSelect }: { theme: ThemeDefinition; selected: boolean; onSelect: () => void }) {
  const { tokens } = theme;
  return (
    <button type="button" className="theme-swatch" aria-pressed={selected} onClick={onSelect}
      style={{ background: tokens.surface, color: tokens.text }}>
      {selected && <CheckIcon size={16} />}
      <span className="swatch-chips" aria-hidden="true">
        {[tokens.bg, tokens.surfaceAlt, tokens.accent, tokens.muted, tokens.danger].map((c, i) => (
          <span key={i} style={{ background: c }} />
        ))}
      </span>
      {theme.name}
    </button>
  );
}
