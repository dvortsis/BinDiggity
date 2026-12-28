# Skins, Palettes, Branding, and Native Tokens

Two independent appearance axes plus four display options — every skin works with every palette (10 skin-owned sets + 30 curated palettes = **40 validated color sets**):

| Choice | Controls | `<html>` attributes / vars | `localStorage` key (`STORAGE_PREFIX`) |
|---|---|---|---|
| **Skin (5)** | Shape, corners, shadows, trim, headings, frame art | `data-skin` | `<prefix>.skin` |
| **Palette** | `skin-light`, `skin-dark`, or one of 30 curated IDs | `data-theme`, `data-scheme`, `data-palette`, inline CSS color vars | `<prefix>.palette` |
| **Density (3)** | Row padding | `data-density`, `--density-pad` | `<prefix>.density` |
| **Text size (4)** | All `rem` sizes | `data-font-scale`, `--font-scale` (`0.9`, `1`, `1.12`, `1.25`) | `<prefix>.fontScale` |
| **Type icons** | Show/hide `.type-icon` | `data-type-icons` | `<prefix>.showTypeIcons` |
| **Item counts** | Show/hide `.tab-count` | `data-item-counts` | `<prefix>.showItemCounts` |

Additional persisted keys: `<prefix>.singleKeyShortcuts` (`ShortcutsDialog.tsx`), `<prefix>.paneWidth` (`AppShell.tsx`), and app-chosen view/size/collapse keys (`useStored`).

Changes apply immediately without remounting. Each `localStorage` key falls back independently so one corrupted value never breaks the others.

**Anti-flash rule:** call `applyAppearanceToDocument(loadAppearancePreferences())` **before** the first React render (`createRoot(...).render(...)`).

## The 5 skins (source of truth: `ui/styles/skins.css`)

| Property | `modern` | `retro-90s` | `minimalistic` | `retro-futuristic` | `futuristic` |
|---|---|---|---|---|---|
| Concept | Clean and focused | Neon arcade synthwave | Editorial, one thin line | Front of a cassette deck | Glass over deep space |
| Control / panel radius | `8 / 12 px` | `10 / 14 px` | `2 / 0 px` | `3 / 3 px` | `12 / 18 px` |
| Headings (CSS verified) | Heavy **italic** sans (`850`) | Heavy italic | Serif | Capitals, wide tracking | Medium sans, small caps in panels |
| Panels | Thin line, soft shadow | Glowing 2 px line | No box, top line only | Hard 2 px line, cut corner, tab | Soft shadow, rim of light |
| Active rail item | Filled accent | Filled, glowing | Left edge line only | Filled, red edge + lamp | Gradient pill |
| Top bar | Plain (`68 px`) | Sun + neon grid (`104 px`) | Plain | Dashed edge + 4 stripes | Stars + glow |
| Progress bar | Solid | Cyan to pink | Thin grey | Segmented | Gradient |
| Logo slot used | `default` | `retro` | `default` | `retro` | `word` (with `railArt`), else `default` |

> **Doc discrepancy note:** upstream `docs/skins.md` summarizes `modern` headings as "Bold sans", while `ui/styles/skins.css` actually sets `--heading-style: italic; --heading-weight: 850;`. Treat `ui/styles/skins.css` as the source of truth (or adjust those two variables consciously if non-italic headings are desired).

## The 11 palette color tokens

| Token | CSS variable | Role |
|---|---|---|
| `bg` | `--bg` | Canvas background |
| `surface` | `--surface` | Panels, cards, inputs |
| `surfaceAlt` | `--surface-alt` | Hover states, wells, bar tracks |
| `border` | `--border` | Lines and frames |
| `text` | `--text` | Primary text |
| `muted` | `--muted` | Secondary text |
| `accent` | `--accent` | Main action, selection, links |
| `accentText` | `--accent-text` | Foreground text on `--accent` |
| `danger` | `--danger` | Destructive / error meaning only |
| `success` | `--success` | Success meaning only |
| `warning` | `--warning` | Warning meaning only |

**Auto-derived tokens (never set in a palette object):**
`--border-soft`, `--accent-soft`, `--accent-soft-text`, `--accent-fill`, `--success-soft`, `--warning-soft`, `--danger-soft`, and `--control-border` (automatically falls back from `--border` to `--muted` if `contrastRatio(border, surface) < 3`).

## Summary of structural & derived tokens (`tokens.css`)

`assets/tokens.json` contains **only** `skins`, `palettes`, `density`, and `fontScale`. Native (non-webview) apps must also translate the structural and derived defaults from `assets/ui/styles/tokens.css` (summary below — read `assets/ui/styles/tokens.css` directly for exact declarations):

| Token | Default value | Purpose |
|---|---|---|
| `--font-sans` | `system-ui, -apple-system, "Segoe UI", sans-serif` | Body & UI font stack |
| `--font-mono` | `ui-monospace, "Cascadia Mono", Consolas, monospace` | Code, kbd, pre |
| `--space-1`..`--space-8` | `4, 8, 12, 16, 24, 32 px` | Spacing scale (`--space-5`/`7` omitted) |
| `--control-radius` / `--panel-radius` / `--canvas-radius` | `8px` / `12px` / `0px` (overridden per skin) | Geometry |
| `--panel-pad` | `max(var(--space-3), calc(2 * var(--density-pad)))` | Panel interior padding |
| `--panel-shadow` / `--card-shadow` / `--card-shadow-hover` | `none` (overridden per skin) | Elevation |
| `--heading-style` / `--heading-weight` | `normal` / `750` (overridden per skin; `modern` uses `italic` / `850`) | Heading defaults |
| `--border-soft` / `--accent-soft` / `--accent-soft-text` | `color-mix(border 34%, surface)` / `accent 11%` / `accent 72% + text` | Derived mixes |
| `--success-soft` / `--warning-soft` / `--danger-soft` | `12%` / `13%` / `11%` mixed into `surface` | Status tint mixes |
| `--header-height` | `68px` (`104px` in `retro-90s`) | Top bar height |
| `--brand-logo-height` | `58px` (`62px` modern, `44px` minimalistic, `94px` retro-90s) | Logo display height |
| `--z-chrome` / `--z-drawer` / `--z-modal` / `--z-toast` / `--z-skip` | `1 / 10 / 20 / 30 / 40` | Stacking layers |
| `--chrome-*`, `--rail-active-*`, `--search-*`, `--footer-*` | Derived from palette; overridden per skin | Outer frame polarity & chrome |

## Contrast contract (40 color sets)

- **8 text pairs ≥ 4.5:1** (unrounded WCAG 2.x): `text/bg`, `text/surface`, `text/surfaceAlt`, `muted/surface`, `accentText/accent`, `danger/surface`, `success/surface`, `warning/surface`.
- **Control border ≥ 3.0:1:** `max(contrast(border, surface), contrast(muted, surface)) >= 3.0`.
- Verify after **any** color edit with:
  ```bash
  python -B scripts/check_contrast.py --ui-dir src/ui
  ```
  (Zero Node/Vite dependency. Matches upstream `tools/check-contrast.mjs` exactly.)
- Verified baseline: all 40 bundled color sets pass with 0 faults (lowest text ratio ≈ 4.61).

## Adding your brand (`Brand` prop on `AppShell`)

```ts
const BRAND: Brand = {
  name: "Acme Workspace",
  logos: {
    dark:  { default: { src: logoDark, width: 226, height: 66 }, retro: {...}, word: {...} },
    light: { default: { src: logoLight, width: 226, height: 66 }, retro: {...}, word: {...} },
  },
  mark: { dark: markDark, light: markLight },   // square mark for collapsed rail & phones
  railArt: { src: art, width: 200, height: 120 }, // optional; shown in Futuristic & Modern
  tagline: ["Primary line.", "Quieter second line."], // optional; '90s skin wide windows only
};
```

- Only `logos.dark.default`, `logos.light.default`, and `mark.dark`/`mark.light` are required.
- Recolor logos properly for dark vs. light bars — never wrap a logo in a white box or stroke.
- Transparent background, SVG preferred (or 2× raster).
- To apply your product's brand accent to the default `modern` skin, edit `accent` and `accentText` in `modern.light` and `modern.dark` in `src/ui/skins.ts`, then run `check_contrast.py` (and `--export-tokens` if you ship `tokens.json`).

## Adding a palette

1. Add one `palette("id", "Display Name", "light" | "dark", [bg, surface, surfaceAlt, border, text, muted, accent, accentText, danger])` entry to `PALETTES` in `src/ui/palettes.ts` (`success` and `warning` come from `STATUS_FALLBACKS[scheme]`).
2. Run `python -B scripts/check_contrast.py --ui-dir src/ui` (and `--export-tokens src/ui/tokens.json` if used).

## Adding a skin

1. Add the skin ID to `SkinId` and add its `{ id, name, tagline, description, inspiration, light, dark }` entry to `SKINS` in `src/ui/skins.ts`.
2. Add `:root[data-skin="<id>"]` (or `[data-skin="<id>"]`) rules in `src/ui/styles/skins.css` (radii, shadows, `--heading-*`, `--chrome-*`).
3. Keep decorative pseudo-elements `pointer-events: none` and behind content (`z-index: -1` with `isolation: isolate`).
4. Add its banner block in `src/ui/styles/home.css`.
5. Add light-palette chrome overrides in the "light colors" section of `skins.css` so the three bars stay light in light palettes.
6. Verify: selected vs. focus states are distinguishable, the Settings preview card matches the skin, `forced-colors: active` works, and target sizes did not shrink.

**A skin may never:** move or hide a control, change a label, change semantic color meaning, or require a branch inside a component.
