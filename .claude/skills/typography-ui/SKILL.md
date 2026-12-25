---
name: "typography-ui"
description: "Defines typography decisions: font roles, optical sizing, availability and fallback metrics, type scale, line-height, measure, tracking, numerals, wrapping, and scaling. Use for font systems, type hierarchy, and text-legibility polish."
---

# UI Typography

Typography is a primary visual-structure tool. This skill owns font, optical-sizing, type-scale, and text-legibility decisions.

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

## Font selection and optical sizing

1. **Preserve a coherent established product typeface** (level 4) unless the authorized scope asks to modernize or replace it. Do not silently hijack an existing brand's typography — and never treat an existing product using `Inter`, `Roboto`, or `Open Sans` as defective.
2. **Platform-native typography:** on native/Apple-aligned interfaces, rely on the platform system UI font stack with variable optical sizing (Apple's modern SF Pro family handles optical sizing dynamically; do not hardcode a display-only face across cross-platform web body copy).
3. **Unresolved web projects (level 5 illustrative defaults):** prefer intentionally chosen, locally available or approved web fonts — not unconsidered boilerplate defaults. Strong illustrative candidates:
   - **Primary sans-serif (body, UI controls, labels, nav, buttons):** `Geist Sans`, `Switzer`, `Helvetica Neue`, or a platform-appropriate `system-ui` fallback stack.
   - **Editorial serif (hero headings, editorial statements, quotes when stylistically appropriate):** `Lyon Text`, `Newsreader`, `Playfair Display`, or `Instrument Serif`.
   - **Monospace (code, shortcuts, IDs, metadata):** `Geist Mono`, `SF Mono`, or `JetBrains Mono`.
4. **Verify font availability and licensing:** never assume a font name is installed on Windows/Linux/Android, and never add or distribute external/licensed font assets without approval. Check the actual loaded font in rendered output.
5. **Fallback metrics & multilingual coverage:** configure clean fallbacks with compatible metrics/weights to avoid CLS during font swap, and verify script/character-set coverage (diacritics, CJK, RTL, Cyrillic) for the product's locales.

For a variable face with an `opsz` axis, start with `font-optical-sizing: auto`. Check the computed family and the font actually rendering representative glyphs and weights. Compare fallback-only and loaded states for wrap changes, clipped accents and jumping totals. Use measured `size-adjust` and ascent/descent overrides on fallback faces only when needed. Avoid forcing Latin tracking and measure on connected scripts or CJK.

## Type hierarchy, line-height, measure, and tracking

- **Scale:** keep it restrained — typically `5–7` distinct steps with clear semantic roles. Prefer size, weight, spacing, and placement before ornamental effects; reserve bold for meaningful emphasis.
- **Line-height:** display and large headings ~`1.0–1.2`; body text ~`1.4–1.6`; dense controls/labels tighter only when readability stays strong.
- **Measure:** body prose ~`45–75` characters per line; never stretch reading text across wide viewports. Dense tables and structured workspaces are not prose.
- **Tracking:** tighten large display text subtly (~`-0.02em` to `-0.04em`) only when the chosen face supports it visually; small labels/caps may loosen slightly; keep body tracking neutral.

Use relative font sizes and unitless line heights where appropriate. Let heading levels express document structure independently of visual size. Inspect one realistic row containing a title, timestamp, negative amount and status. If metadata competes with the title, adjust weight and grouping before reducing legibility.

## Numerals, wrapping, and overflow recovery

- Use **tabular numerals** (`font-variant-numeric: tabular-nums`) for aligned metrics, financial columns, timers, and comparable values when supported.
- Use `text-wrap: balance` on concise headings and `text-wrap: pretty` on body paragraphs **where browser support fits** to reduce widows and awkward wrapping.
- Avoid uppercase paragraphs and novelty typography that slows scanning.
- Handle long unbreakable values (URLs, IDs, hashes) with deliberate wrapping or accessible expansion — never clip silently.
- Verify legibility at `200%` zoom, user font scaling, and `320px` narrow widths.

## Review checklist

Verify font precedence (preserved vs intentionally changed), actual loaded font & optical sizing, approved sourcing, fallback metrics/CLS, multilingual coverage, scale clarity, line-height, measure, tracking, tabular numerals, wrapping, overflow recovery, and zoom legibility.
