---
name: "theming-and-skins"
description: "Designs, implements, and audits selectable appearance systems, visual skins, curated palettes, theme switching, and theme-specific shell or artwork behavior. Use when these decisions are in scope. Preserve existing single-axis systems and avoid introducing skin architecture for isolated color or contrast fixes."
---

# Theming and Skins

Build and audit selectable multi-skin and multi-palette appearance systems so every supported combination stays cohesive, preserves layout and usability, and remains maintainable as themes grow — without forcing a skin layer onto single-theme or single-mode apps.

## Authority and precedence

Apply decisions in this order:

1. Hard constraints: safety, security, privacy, truthful data, and essential functional correctness.
2. Explicit user requirements and applicable accessibility obligations; when a requirement conflicts with accessibility, data clarity, or core operability, surface the conflict explicitly and propose an accessible way to meet the user's goal rather than silently violating either.
3. Task, analytical, and platform requirements necessary to complete the user's goal and preserve meaning.
4. Established coherent product system or explicitly selected design language within the authorized scope, evaluated per subject (`preserve`, `improve within conventions`, `fill unresolved gap`, or `replace under explicit redesign authority`).
5. Canonical subject-owner defaults for decisions still unresolved by levels 1–4.
6. Optional aesthetic refinements consistent with the selected direction.

- **Ownership vs. authority:** Subject ownership determines *which skill resolves an unresolved decision*; precedence determines *what existing constraints that decision must respect*.
- **Explicit style selection:** An explicit user request sets the scope and design direction at level 2; a style skill supplies aesthetic guidance within that authorization.
- **Color ownership:** No skill imposes a product hue palette or forces light/dark mode. Color choices belong to the user, product, or project.

## Scope and companion owners (do not redefine here)

Defer peer decisions to their canonical owners:
- `application-interface-design`: universal semantic color roles, single-theme polarity baseline, and greenfield initialization.
- `component-geometry`: radii, concentric corner math, target bounds (and SC 2.5.8 exceptions), and base swatch/selection geometry.
- `iconography-ui`: icon family consistency and keeping product or unrelated brand artwork out of data rows.
- `material-design-3-ui`: Material color roles and adaptive conventions when Material Design 3 is established.
- `minimalist-visual-style`: optional editorial-minimalist aesthetic when active.
- `design-review`: general verification statuses and evidence methodology.

## Two-axis architecture (Skin × Palette/Mode)

Keep **structure/character** strictly orthogonal to **color/polarity** **when both axes exist** so adding a new skin or palette does not trigger combinatorial CSS overrides. Single-axis products remain valid and should not invent an artificial skin layer.

| Axis | Owns | Examples |
|---|---|---|
| **Skin** (personality & geometry) | Typography roles, corner radii, border/divider style, elevation/blur/glass treatment, surface texture, decorative flourishes, density feel | Flat vs. rounded elevated vs. translucent glass vs. geometric bevels |
| **Palette / Mode** (color & polarity) | Semantic surface, canvas, text, muted, border, accent, and status hues plus explicit Light vs. Dark polarity | Light default, Dark default, High-Contrast Light/Dark, curated accent palettes |

- Avoid hard-coded colors inside skin geometry definitions and avoid hard-coded radii/spacing inside palette definitions.
- Map components strictly to semantic role tokens (e.g., `--canvas`, `--surface`, `--surface-alt`, `--text`, `--muted`, `--border`, `--accent`, `--accent-text`, `--focus`, `--success`, `--warning`, `--danger`, plus dedicated chrome tokens when justified).
- Declare supported Skin × Palette/Mode combinations explicitly and resolve unsupported or unavailable combinations cleanly to a documented fallback.

## Shell chrome polarity contract

High contrast does **not** prove correct theme polarity — a dark footer bar inside light mode can exceed `15:1` contrast while breaking coherence. Declare and verify explicit polarity for every persistent shell region across supported Skin × Mode combinations:

| Region | Light mode default | Dark mode default | Exception rule |
|---|---|---|---|
| **Top bar / app header** | Light surface | Dark surface | Inverted dark header allowed **only** if explicitly declared in the product design system with dedicated high-contrast foreground tokens |
| **Navigation rail / sidebar** | Light surface | Dark surface | Stay consistent with top/bottom chrome hierarchy; avoid accidental split polarity |
| **Main canvas & cards** | Light canvas / raised surface | Dark canvas / raised surface | Never leak opposite-mode surfaces or hardcoded white/black fills |
| **Bottom status bar / footer** | Light surface | Dark surface | Follow active mode unless explicitly specified and justified |
| **Popovers, menus & dialogs** | Light surface | Dark surface | Inherit active polarity including backdrop scrims and borders |
| **Sign-in / auth / startup gate** | Active saved preference (or declared default) | Active saved preference (or declared default) | Restore saved skin/mode tokens before first paint via the product's authorized preference mechanism and safe fallback |

- Keep chrome polarity declarations in one central source of truth rather than duplicating conflicting rules across stylesheets or docs.

## Token discipline and layout invariance

- **Contain signature chrome:** Express distinctive skin treatments (thick rims, notched corners, subtle glass, glow accents) on designated outer shells, headers, or featured panels — never let decorative treatments crowd dense table rows, checkboxes, or inline inputs.
- **Zero layout breakage across skins:** Switching skins must never introduce horizontal page overflow, clipped labels, hidden actions, or regressions against `component-geometry` target bounds and concentric corner math (account for thicker borders via `box-sizing: border-box`).

## Artwork and brand blending across skins

- **Transparent cutouts & theme-aware vectors:** Ship logos, illustrations, and decorative marks as transparent-alpha assets or SVG tokens so they blend cleanly onto light, dark, gradient, textured, and high-contrast surfaces without opaque square boxes or jagged halos.
- **Skin-aware optional ornament:** Allow restrained skins to hide decorative illustrations, textures, or flourishes cleanly via skin flags rather than awkward forced contrast hacks.
- **No duplicate shell copy:** If a skin displays a tagline or decorative motto inside the persistent header at wide widths, omit repeating it inside the page hero/banner.
- Defer generic data-row brand-artwork restrictions to `iconography-ui`.

## Skin and palette picker UX

- **Preview swatches & active selection:** Follow `component-geometry` for inset previews and uniform unselected outer frames. Ensure the selected appearance has an unmistakable non-color indicator distinct from both preview styling and keyboard focus.
- **Live, lossless switching:** Update the interface immediately while preserving current route, scroll position, selection, active settings tab, focus, and unsaved drafts. If a product deliberately requires a reload or restart, communicate that clearly and protect user work first.
- **Clear naming & grouping:** Separate *Skin*, *Mode (Light/Dark/System)*, and *Palette* controls where independently supported so users clearly see which axis each control changes.

## Accessibility, composited contrast, and forced colors

- **Composited contrast checks:** Verify WCAG AA (`≥ 4.5:1` normal text, `≥ 3:1` large text and essential UI boundaries) using composited rendered pixels over gradients, glass, `backdrop-filter`, and textures — never solely raw token pairs or DOM `backgroundColor`. Exclude genuinely occluded inactive background nodes behind open modal scrims while verifying active overlay foreground separately and underlying content in its active state.
- **Unmistakable focus:** Ensure `:focus-visible` outlines (e.g., `≥ 2 px` outline fallback when unresolved by the product system, verified for actual visibility and contrast) remain distinct from every skin's decorative glows, borders, and accents.
- **Forced colors & reduced transparency:** Support `@media (forced-colors: active)` with real CSS border/outline fallbacks (never box-shadow-only rings), and provide opaque readable surfaces under `@media (prefers-reduced-transparency: reduce)` for glass/blur skins.

## Supported combinations and testing matrix

Separate **appearance contract coverage** from **rendered workflow coverage** so risk-based testing never overstates coverage:

- **Appearance contract coverage:** Verify resolved semantic foreground/background pairs and material state differences across every supported Skin × Palette/Mode combination, deduplicating demonstrably equivalent combinations.
- **Rendered workflow coverage (4-tier matrix):**
  1. **Default / primary skin (supported modes, e.g., Light & Dark):** full sweep across screens, overlays, dialogs, auth gates, forms, error states, breakpoints, and keyboard paths.
  2. **Secondary skins (supported modes):** representative core-screen sweep (home/overview, browse/list, dense table/management, active queue/status, settings/picker), escalating whenever a skin changes geometry, transparency/backgrounds, contrast, controls, or behavior.
  3. **High-contrast palettes & `forced-colors: active`:** verify selection indicators, dividers, disabled states, and focus rings remain unambiguous.
  4. **Picker & persistence check:** toggle skins and supported modes mid-session (verify live update and preserved state), then reload to confirm saved preference restores before first paint.

Report untested combinations and unverified states explicitly using `design-review` status semantics.

## Review checklist

Verify single-axis vs. two-axis fit (no unnecessary skin layer), orthogonal Skin × Palette tokens, declared fallback for unsupported combinations, centralized shell polarity contract (including bottom status bar and auth gate), pre-paint restoration, layout/overflow/target invariance across skins, clean transparent artwork blending, skin-aware ornament restraint, inset swatch previews distinct from active selection, lossless switching (or protected reload), composited WCAG AA contrast across combinations, unmistakable focus, `forced-colors` and reduced-transparency fallbacks, and honest reporting of covered vs. untested combinations.
