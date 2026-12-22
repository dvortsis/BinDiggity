// PRD-011: curated WCAG 2.2 AA theme catalog (15 light + 15 dark) and density modes.

export type DensityMode = "compact" | "comfortable" | "spacious";

export interface ThemeDefinition {
  id: string;
  name: string;
  scheme: "light" | "dark";
  tokens: {
    bg: string;
    surface: string;
    surfaceAlt: string;
    border: string;
    text: string;
    muted: string;
    accent: string;
    accentText: string;
    danger: string;
    success: string;
    warning: string;
  };
}

type Tokens = ThemeDefinition["tokens"];

export const THEME_STATUS_FALLBACKS = {
  light: { success: "#17653C", warning: "#794900" },
  dark: { success: "#81DCAA", warning: "#FFC573" },
} as const;

function theme(
  id: string,
  name: string,
  scheme: "light" | "dark",
  [bg, surface, surfaceAlt, border, text, muted, accent, accentText, danger]: string[],
): ThemeDefinition {
  const tokens: Tokens = { bg, surface, surfaceAlt, border, text, muted, accent, accentText, danger,
    ...THEME_STATUS_FALLBACKS[scheme] };
  return { id, name, scheme, tokens };
}

export const DEFAULT_THEME_ID = "slate-dark";
export const DEFAULT_DENSITY: DensityMode = "comfortable";

// Token order: bg, surface, surfaceAlt, border, text, muted, accent, accentText, danger.
export const THEMES: readonly ThemeDefinition[] = [
  // Dark themes. "slate-dark" mirrors the original :root palette.
  theme("slate-dark", "Slate Dark", "dark", ["#0f1419", "#171f27", "#1f2933", "#323f4b", "#f5f7fa", "#9aa5b1", "#38bec9", "#091417", "#f86a6a"]),
  theme("midnight-ocean", "Midnight Ocean", "dark", ["#0b1622", "#112233", "#18304a", "#2a4a6b", "#e6f1ff", "#a9bcd0", "#4fc3f7", "#04121c", "#ff8a8a"]),
  theme("forest-ink", "Forest Ink", "dark", ["#0e1a14", "#14241c", "#1c3226", "#2f4d3c", "#e8f5ec", "#a8c4b3", "#5fd38d", "#06140c", "#ff8a80"]),
  theme("amber-dusk", "Amber Dusk", "dark", ["#1a140c", "#241c12", "#30261a", "#4a3b28", "#fbf3e6", "#c4b29a", "#f0a742", "#1a1004", "#ff8b7b"]),
  theme("obsidian-copper", "Obsidian Copper", "dark", ["#121212", "#1b1b1b", "#252525", "#3a3a3a", "#f2f2f2", "#ababab", "#e0915a", "#1a0d04", "#ff7f7f"]),
  theme("aubergine-night", "Aubergine Night", "dark", ["#170f1c", "#211629", "#2c1e37", "#453357", "#f4ecfa", "#bfaecd", "#c792ea", "#1a0b24", "#ff8a9b"]),
  theme("graphite-mono", "Graphite Mono", "dark", ["#161718", "#1f2022", "#292b2e", "#3f4246", "#ececec", "#a8acb2", "#9cc4ff", "#0a1220", "#ff8585"]),
  theme("deep-teal", "Deep Teal", "dark", ["#08191a", "#0e2425", "#153133", "#25494c", "#e3f6f5", "#a0c9c7", "#3dd9c5", "#03201c", "#ff8a8a"]),
  theme("nord-frost", "Nord Frost", "dark", ["#1c2028", "#242a33", "#2e3440", "#4c566a", "#eceff4", "#b4bccb", "#88c0d0", "#10202a", "#f59a9a"]),
  theme("crimson-ember", "Crimson Ember", "dark", ["#1a0f10", "#241517", "#301c1f", "#4a2c30", "#f9ecec", "#c8adaf", "#ffa47f", "#1f0c04", "#ff94a6"]),
  theme("solar-night", "Solar Night", "dark", ["#002b36", "#073642", "#0d404d", "#1f5a68", "#eee8d5", "#aabcbc", "#e3b341", "#1c1400", "#ff8f80"]),
  theme("high-contrast-dark", "High Contrast Dark", "dark", ["#000000", "#0a0a0a", "#141414", "#8a8a8a", "#ffffff", "#d6d6d6", "#ffd400", "#000000", "#ff7070"]),
  theme("plum-velvet", "Plum Velvet", "dark", ["#1b1020", "#26172d", "#32203b", "#4d3559", "#f7eefa", "#c4b0cd", "#f08cc5", "#22071a", "#ff9585"]),
  theme("steel-indigo", "Steel Indigo", "dark", ["#11131f", "#181b2b", "#212538", "#363c58", "#eef0ff", "#abb0cd", "#8c9eff", "#0a0f2b", "#ff8a8a"]),
  theme("moss-cavern", "Moss Cavern", "dark", ["#12160e", "#1a2015", "#232b1c", "#3a4630", "#eff3e6", "#b3bca2", "#b5d86a", "#141c05", "#ff8f7f"]),

  // Light themes.
  theme("paper-light", "Paper Light", "light", ["#fafafa", "#ffffff", "#f0f2f4", "#c9ced6", "#1a1d21", "#535b65", "#0b5fc4", "#ffffff", "#b3261e"]),
  theme("warm-ivory", "Warm Ivory", "light", ["#fbf7ef", "#fffdf8", "#f3ecdf", "#d6cab4", "#2a2118", "#5c4f40", "#9a4d00", "#ffffff", "#ad1f1f"]),
  theme("mist-blue", "Mist Blue", "light", ["#f2f6fb", "#ffffff", "#e6edf6", "#bfcde0", "#0f1f33", "#4a5b70", "#1c5cb2", "#ffffff", "#b3261e"]),
  theme("sage-daylight", "Sage Daylight", "light", ["#f3f7f2", "#ffffff", "#e7efe5", "#c2d1be", "#16241a", "#4a5c4e", "#2e6b3e", "#ffffff", "#a8231b"]),
  theme("rose-quartz", "Rose Quartz", "light", ["#fcf5f6", "#ffffff", "#f5e8ea", "#dcc3c8", "#2b1a1e", "#664c51", "#a3324f", "#ffffff", "#a51d1d"]),
  theme("sand-dune", "Sand Dune", "light", ["#f8f3ea", "#fffcf6", "#efe6d6", "#d4c5aa", "#2b2417", "#5f533d", "#875800", "#ffffff", "#a52a1a"]),
  theme("lavender-mist", "Lavender Mist", "light", ["#f6f4fb", "#ffffff", "#ece8f6", "#cbc3e0", "#1e1a2e", "#554d6b", "#5b3fb0", "#ffffff", "#b3261e"]),
  theme("arctic-white", "Arctic White", "light", ["#ffffff", "#ffffff", "#f3f5f7", "#cdd3da", "#111418", "#505861", "#006a8c", "#ffffff", "#b3261e"]),
  theme("citrus-morning", "Citrus Morning", "light", ["#fbfaf0", "#ffffff", "#f2f0dc", "#d3cfa6", "#22200f", "#575334", "#6a5a00", "#ffffff", "#a8231b"]),
  theme("coral-reef", "Coral Reef", "light", ["#fdf6f3", "#ffffff", "#f8e9e3", "#e0c6bb", "#2a1a14", "#654c44", "#ad3a16", "#ffffff", "#9c1520"]),
  theme("ocean-breeze", "Ocean Breeze", "light", ["#f1f8f9", "#ffffff", "#e2f0f2", "#b8d4d8", "#0e2427", "#445e66", "#006b75", "#ffffff", "#ad2419"]),
  theme("high-contrast-light", "High Contrast Light", "light", ["#ffffff", "#ffffff", "#f0f0f0", "#4d4d4d", "#000000", "#333333", "#0039a6", "#ffffff", "#9b0000"]),
  theme("cotton-candy", "Cotton Candy", "light", ["#fdf5fa", "#ffffff", "#f6e6f0", "#ddc1d2", "#2a1424", "#654659", "#a02872", "#ffffff", "#ab2219"]),
  theme("sepia-manuscript", "Sepia Manuscript", "light", ["#f4ecd8", "#faf4e4", "#ebe0c6", "#cbb991", "#2e2414", "#57492f", "#7a3e12", "#ffffff", "#951a0f"]),
  theme("meadow-green", "Meadow Green", "light", ["#f2f9f1", "#ffffff", "#e3f1e1", "#b9d6b4", "#122812", "#445b44", "#1f6b29", "#ffffff", "#a8231b"]),
];

export const DENSITY_PADDING: Record<DensityMode, string> = {
  compact: "0.2rem",
  comfortable: "0.35rem",
  spacious: "0.6rem",
};

export function findTheme(themeId: string): ThemeDefinition {
  return THEMES.find((t) => t.id === themeId) ?? THEMES[0];
}

export function isDensityMode(value: unknown): value is DensityMode {
  return value === "compact" || value === "comfortable" || value === "spacious";
}

export function applyPaletteToDocument(tokens: Tokens, scheme: ThemeDefinition["scheme"],
  paletteId: string, density: DensityMode): void {
  const root = document.documentElement;
  root.style.setProperty("--bg", tokens.bg);
  root.style.setProperty("--surface", tokens.surface);
  root.style.setProperty("--surface-alt", tokens.surfaceAlt);
  root.style.setProperty("--border", tokens.border);
  root.style.setProperty("--control-border", contrastRatio(tokens.border, tokens.surface) >= 3 ? tokens.border : tokens.muted);
  root.style.setProperty("--text", tokens.text);
  root.style.setProperty("--muted", tokens.muted);
  root.style.setProperty("--accent", tokens.accent);
  root.style.setProperty("--accent-text", tokens.accentText);
  root.style.setProperty("--danger", tokens.danger);
  root.style.setProperty("--success", tokens.success);
  root.style.setProperty("--warning", tokens.warning);
  root.style.setProperty("--density-pad", DENSITY_PADDING[density]);
  root.style.colorScheme = scheme;
  root.dataset.theme = paletteId;
  root.dataset.scheme = scheme;
  root.dataset.density = density;
}

export function applyThemeToDocument(themeId: string, density: DensityMode): void {
  const def = findTheme(themeId);
  applyPaletteToDocument(def.tokens, def.scheme, def.id, isDensityMode(density) ? density : DEFAULT_DENSITY);
}

function channel(value: number): number {
  const c = value / 255;
  return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
}

function luminance(hex: string): number {
  const n = parseInt(hex.slice(1), 16);
  return 0.2126 * channel((n >> 16) & 0xff) + 0.7152 * channel((n >> 8) & 0xff) + 0.0722 * channel(n & 0xff);
}

/** WCAG 2.x relative-luminance contrast ratio between two `#rrggbb` colors. */
export function contrastRatio(a: string, b: string): number {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (hi + 0.05) / (lo + 0.05);
}
