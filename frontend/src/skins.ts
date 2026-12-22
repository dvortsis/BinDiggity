import { DEFAULT_DENSITY, THEMES, applyPaletteToDocument, isDensityMode } from "./themes";
import type { DensityMode, ThemeDefinition } from "./themes";

export type SkinId = "modern" | "retro-90s" | "minimalistic" | "retro-futuristic" | "futuristic";
export type FontScale = "90" | "100" | "112" | "125";
export const FONT_SCALES: Record<FontScale, number> = { "90": 0.9, "100": 1, "112": 1.12, "125": 1.25 };
export type PaletteChoice = "skin-light" | "skin-dark" | string;

export interface AppearancePreferences {
  skin: SkinId;
  palette: PaletteChoice;
  density: DensityMode;
  fontScale: FontScale;
  showFileTypeIcons: boolean;
  showItemCounts: boolean;
}

type Tokens = ThemeDefinition["tokens"];
type Scheme = ThemeDefinition["scheme"];

export interface SkinDefinition {
  id: SkinId;
  name: string;
  tagline: string;
  description: string;
  inspiration: string;
  light: Tokens;
  dark: Tokens;
}

export const SKINS: readonly SkinDefinition[] = [
  {
    id: "modern", name: "Modern", tagline: "Clean, refined and focused",
    description: "A navy frame, soft white cards and a confident orange accent keep the media in front.",
    inspiration: "Linear, Raycast, Apple Photos",
    light: {
      bg: "#F2F3F8", surface: "#FFFFFF", surfaceAlt: "#F0F1F6", border: "#858A9C",
      text: "#161B30", muted: "#535A6E", accent: "#BA5A10", accentText: "#FFFFFF",
      danger: "#B42318", success: "#17703E", warning: "#7F4E00",
    },
    dark: {
      bg: "#0E1222", surface: "#171C30", surfaceAlt: "#20263D", border: "#6F7690",
      text: "#F3F4FA", muted: "#B4B9CC", accent: "#FF9A3D", accentText: "#1A1206",
      danger: "#FF8F8F", success: "#6FDB9C", warning: "#FFC46B",
    },
  },
  {
    id: "retro-90s", name: "'90s Retro", tagline: "Neon arcade synthwave",
    description: "A synthwave banner, neon-rimmed panels and chunky italic headings.",
    inspiration: "Arcade cabinets and synthwave posters",
    light: {
      bg: "#F3EEFF", surface: "#FFFFFF", surfaceAlt: "#ECE4FF", border: "#7F74B0",
      text: "#1B1240", muted: "#4E4478", accent: "#A3107A", accentText: "#FFFFFF",
      danger: "#B0143C", success: "#13703C", warning: "#7A4D00",
    },
    dark: {
      bg: "#0A0B26", surface: "#121442", surfaceAlt: "#1B1E55", border: "#7C82D6",
      text: "#F5F6FF", muted: "#BEC2F0", accent: "#22E4FF", accentText: "#05121C",
      danger: "#FF7AA2", success: "#5CFFA0", warning: "#FFD23F",
    },
  },
  {
    id: "minimalistic", name: "Minimalistic", tagline: "Space and a single line",
    description: "Flat panels, fine rules and generous spacing separate each group.",
    inspiration: "Things 3, Notion, Swiss editorial grids",
    light: {
      bg: "#FAFAF8", surface: "#FFFFFF", surfaceAlt: "#F0F0EC", border: "#777771",
      text: "#20201D", muted: "#53534D", accent: "#30302D", accentText: "#FFFFFF",
      danger: "#992F32", success: "#35603F", warning: "#705119",
    },
    dark: {
      bg: "#151514", surface: "#1E1E1C", surfaceAlt: "#292926", border: "#83837B",
      text: "#F4F4EF", muted: "#BABAB1", accent: "#DDDDD6", accentText: "#20201D",
      danger: "#F39EA1", success: "#AACCAF", warning: "#E4C787",
    },
  },
  {
    id: "retro-futuristic", name: "Retro-Futuristic", tagline: "A cassette-era instrument panel",
    description: "Notched frames, mono readouts and segmented switches recall physical instruments.",
    inspiration: "Teenage Engineering and cassette futurism",
    light: {
      bg: "#E8E6D9", surface: "#F6F3E5", surfaceAlt: "#E2DFC9", border: "#69766E",
      text: "#202B27", muted: "#465A50", accent: "#005C58", accentText: "#FFFFFF",
      danger: "#992E20", success: "#225D38", warning: "#714500",
    },
    dark: {
      bg: "#101917", surface: "#192420", surfaceAlt: "#25332D", border: "#748B7F",
      text: "#E7F3DF", muted: "#B0C6B9", accent: "#F5BE5A", accentText: "#211B0E",
      danger: "#FF9A80", success: "#78E0B4", warning: "#F8CA70",
    },
  },
  {
    id: "futuristic", name: "Futuristic", tagline: "Glass around a solid core",
    description: "Luminous rims and floating panels give the workspace depth.",
    inspiration: "Arc and spatial glass interfaces",
    light: {
      bg: "#F2F4FF", surface: "#FBFCFF", surfaceAlt: "#E8EDFC", border: "#757D99",
      text: "#202541", muted: "#505A79", accent: "#4F459D", accentText: "#FFFFFF",
      danger: "#A02A49", success: "#176250", warning: "#795019",
    },
    dark: {
      bg: "#101126", surface: "#1B2039", surfaceAlt: "#292E4B", border: "#8590AE",
      text: "#F3F2FF", muted: "#C2C8E9", accent: "#B2ADFF", accentText: "#19162F",
      danger: "#FF96B0", success: "#84DECA", warning: "#F8CA87",
    },
  },
];

function systemPalette(): "skin-light" | "skin-dark" {
  return typeof window !== "undefined" && window.matchMedia?.("(prefers-color-scheme: light)").matches
    ? "skin-light" : "skin-dark";
}

export function defaultAppearancePreferences(): AppearancePreferences {
  return {
    skin: "modern", palette: systemPalette(), density: DEFAULT_DENSITY, fontScale: "100",
    showFileTypeIcons: true, showItemCounts: true,
  };
}

export function resolvePaletteTokens(skinId: SkinId, palette: PaletteChoice): Tokens & { scheme: Scheme; paletteId: string } {
  const curated = THEMES.find(theme => theme.id === palette);
  if (curated) return { ...curated.tokens, scheme: curated.scheme, paletteId: curated.id };

  const skin = SKINS.find(skin => skin.id === skinId) ?? SKINS[0];
  const relative = palette === "skin-light" || palette === "skin-dark" ? palette : systemPalette();
  const scheme = relative === "skin-light" ? "light" : "dark";
  return { ...skin[scheme], scheme, paletteId: `${skin.id}-${scheme}` };
}

export function loadAppearancePreferences(): AppearancePreferences {
  const defaults = defaultAppearancePreferences();
  try {
    const storage = window.localStorage;
    const skinId = storage.getItem("bindiggity.skin");
    const skin = SKINS.find(skin => skin.id === skinId);
    const palette = storage.getItem("bindiggity.palette") ?? storage.getItem("bindiggity.theme")
      ?? storage.getItem("schmoozenet.theme");
    const density = storage.getItem("bindiggity.density") ?? storage.getItem("schmoozenet.density");
    const scale = storage.getItem("bindiggity.fontScale");
    return {
      skin: skin?.id ?? defaults.skin,
      palette: palette && (palette === "skin-light" || palette === "skin-dark" || THEMES.some(t => t.id === palette))
        ? palette : defaults.palette,
      density: isDensityMode(density) ? density : defaults.density,
      fontScale: scale && Object.hasOwn(FONT_SCALES, scale) ? scale as FontScale : defaults.fontScale,
      showFileTypeIcons: storage.getItem("bindiggity.showFileTypeIcons") !== "false",
      showItemCounts: storage.getItem("bindiggity.showItemCounts") !== "false",
    };
  } catch {
    return defaults;
  }
}

export function saveAppearancePreferences(prefs: AppearancePreferences): void {
  try {
    for (const key of ["skin", "palette", "density", "fontScale", "showFileTypeIcons", "showItemCounts"] as const) {
      window.localStorage.setItem(`bindiggity.${key}`, String(prefs[key]));
    }
    // Phase 2's curated-theme picker also persisted this key.
    if (THEMES.some(t => t.id === prefs.palette)) window.localStorage.setItem("bindiggity.theme", prefs.palette);
  } catch {
    // The session keeps its preferences when storage is unavailable.
  }
}

export function applyAppearanceToDocument(prefs: AppearancePreferences): void {
  const palette = resolvePaletteTokens(prefs.skin, prefs.palette);
  applyPaletteToDocument(palette, palette.scheme, palette.paletteId, prefs.density);
  const root = document.documentElement;
  root.dataset.skin = prefs.skin;
  root.dataset.palette = prefs.palette;
  root.dataset.fontScale = prefs.fontScale;
  root.dataset.fileTypeIcons = String(prefs.showFileTypeIcons);
  root.dataset.itemCounts = String(prefs.showItemCounts);
  root.style.setProperty("--font-scale", String(FONT_SCALES[prefs.fontScale]));
}
