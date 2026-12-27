---
name: "component-geometry"
description: "Defines component radii, concentric corner math, borders, sizing, control heights, touch and pointer target bounds, containment, and geometry consistency. Use for cards, buttons, dialogs, sheets, tags, fields, banners, and nested components."
---

# Component Geometry

This skill owns component shape and physical sizing. Spacing belongs to `layout-spacing`; color and surface hierarchy belong to `application-interface-design` / the product; typography belongs to `typography-ui`.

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

## Default radius system (fallback when unresolved by levels 1–4)

- `16px`: large containers such as sheets and dialogs.
- `12px`: default medium components such as cards, snack bars, and banners.
- `8px`: medium/small nested components such as buttons and controls.
- `4px`: small components such as tags.

### Canonical pill-geometry rule

Do not use `rounded-full` / full-pill geometry for large containers, cards, or primary action buttons unless the established product language or explicit user request requires it. Reserve pill shapes for controls whose semantics genuinely call for them (e.g., avatars, circular icon buttons, compact status chips when product conventions use pills).

### Concentric nested corner geometry

When a nested surface is **intended to sit concentrically** inside a rounded outer container, derive the inner radius to avoid pinched or awkward corners:

```text
childRadius = max(0, outerRadius - effectiveInset)
effectiveInset = outerBorderThickness + padding + additionalInset
```

For a 16px outer corner, 1px border and 3px padding, the inner edge starts 4px in, so use 12px. Measure from border edge to border edge. With unequal insets derive horizontal and vertical radii separately or choose visibly independent corners. Clip media at its own boundary so focus rings and menus can extend outside the frame.

Apply this only to concentric surfaces (e.g., media frame inside a padded card, inner panel inside a bordered shell). Independent controls such as buttons or tags inside a card do **not** automatically inherit this formula.

## Borders and containment

- When a component uses a border, prefer one clear `1px` solid border using the project's semantic border token.
- Preserve an established borderless or surface-separated product pattern instead of forcing borders everywhere.
- Never stack double/triple borders purely for visual complexity; use dividers only for real structural separation when whitespace is insufficient.
- Use cards for coherent concepts or actions — never as the default wrapper for every section, and avoid deeply nested cards.
- Size dialogs/sheets to their content and task; avoid large empty surfaces and tiny internal scrolling panes.

## Controls and shared geometry

- Keep visible heights consistent across peer controls in the same context, with optically balanced icon and text alignment.
- Prevent width/layout shifts when controls enter loading or busy states.
- Define recurring heights, radii, borders, and size variants once in shared tokens or canonical primitives — extend an existing variant before creating a duplicate primitive.
- **Preview-swatch vs. active-selection disambiguation:** When displaying theme, color, or high-contrast preview swatches, render any strong intrinsic preview border inside an inset preview rectangle. Keep every unselected outer swatch frame uniform (e.g., `1px solid var(--border)`), and reserve the active selection outline and non-color selection indicator (such as a checkmark) for the actual selected state using native checked/selected semantics or the applicable accessible widget state (e.g., `:checked`, `[aria-checked="true"]`, or `[aria-selected="true"]`), keeping keyboard focus visually distinct from selection so an unselected high-contrast sample never mimics the active choice.

## Touch and pointer target bounds

Distinguish accessibility floors from ergonomic touch targets and platform units:

- **WCAG 2.2 SC 2.5.8 (minimum web target):** `24×24` CSS px minimum unless a defined exception applies (sufficient spacing, inline links, equivalent controls, user-agent defaults, or essential layout).
- **Ergonomic touch targets (preferred where touch is plausible):** at least `44×44` CSS px on the web, `44×44pt` on native iOS and `48×48dp` on Android.
- **Hybrid devices:** `pointer: fine` does **not** prove touch input is absent (laptops with touchscreens and tablets with mice expose both). Expand interactive hit bounds transparently around compact visible glyphs when needed rather than bloating dense desktop rows visually.
- **Separation & clearance:** ensure expanded hit areas never overlap adjacent targets and leave clearance for visible `focus-visible` outlines. Measure actual clickable bounds during verification.
- **Focus-ring bounding-box fit:** Prevent `:focus-visible` outlines on programmatic or inline focus targets (such as focusable headings `h1[tabindex="-1"]`, inline action labels, or non-full-width flex children) from stretching across empty horizontal flex space — e.g., constrain them with `inline-size: fit-content; max-inline-size: 100%; flex: 0 1 auto;` where appropriate, while preserving intended full-row/full-width interactive targets (such as menu items or full-bleed buttons) and required target sizes. Keep purely decorative stripes or badges outside the focusable element box.

For the [SC 2.5.8 spacing exception](https://www.w3.org/WAI/WCAG22/Understanding/target-size-minimum.html), center a 24 CSS px diameter circle on each undersized target's bounding box. It must avoid every other target and every other such circle. Two 16px square buttons aligned in a row with a 4px gap fail this test. Enlarge the actual buttons or increase separation. A generic inline display style does not qualify as inline prose. An equivalent control must meet the criterion on the same page. Check author overrides before claiming native sizing, and document any essential or legally required presentation.

Use minimum block size and padding so translated labels and larger text can grow. Compare icon-only and text controls in a mixed toolbar with focus, pending and validation states active.

## Elevation restraint

Semantic surface layering and elevation roles belong to `application-interface-design` (and the project). Avoid combining border + heavy shadow + glow + tinted background on one component without a clear functional reason.

## Review checklist

Verify radius precedence (preserved vs fallback), concentric corners where applicable, canonical pill rule, border restraint, consistent control heights, loading-state width stability, non-overlapping target bounds with WCAG 2.2 / touch compliance, focus clearance, `:focus-visible` outlines hugging intended target bounds without wrapping empty flex space (while preserving full-width interactive targets), unselected preview swatches visually distinct from active selections, and single-source geometry tokens.
