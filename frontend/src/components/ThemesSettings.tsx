import type { EffectiveLimitsDto, ResourceProfile } from "../contracts";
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
  { key: "prefetch_window", label: "Prefetch window" },
  { key: "batch_size", label: "Batch size" },
  { key: "max_concurrent_downloads", label: "Concurrent downloads" },
];

export function humanizeKey(key: string): string {
  return key.split("_").map((w) => w.charAt(0).toUpperCase() + w.slice(1)).join(" ");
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

export function ThemeSwatch({ theme, selected, onSelect }: { theme: ThemeDefinition; selected: boolean; onSelect: () => void }) {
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
