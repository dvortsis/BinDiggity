---
name: "layout-grids"
description: "Defines structural grids, columns, gutters, margins, regions, alignment, content widths, and asymmetrical composition. Use when structuring pages, dashboards, editorial layouts, or major screen regions."
---

# Layout Grids

Use a structural grid to create coherent placement, hierarchy, and predictable alignment. This skill owns grid structure and alignment. Spacing values belong to `layout-spacing`; breakpoint behavior belongs to `responsive-layout`.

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

## Grid anatomy and intrinsic alternatives

A grid is built from **columns** (placement fields), **gutters** (negative space between columns), **margins** (outer space around the grid), and **regions** (meaningful groupings of columns, rows, or modules).

Prefer the **simplest structural layout** that solves the task:
- **Normal flow / stack / cluster:** ideal for single-column prose, settings, forms, and action rows — do not force a 12-column grid where simple flex/flow works better.
- **Intrinsic CSS grids (`auto-fit` / `minmax()`):** ideal for repeatable content tiles when items share importance and adapt naturally to container width.
- **Sidebar / split shell:** ideal for navigation + workspace or master-detail layouts.
- **`12-column` grid (fallback when unresolved by levels 1–4):** general-purpose default when dividing cleanly into halves, thirds, quarters, and sixths. Never replace an established product grid merely to standardize on 12 columns.

Use fixed, fluid, or hybrid behavior according to content and task. Prefer available container width over assumed device identity for reusable regions.

For equal-priority tiles, `grid-template-columns: repeat(auto-fit, minmax(min(100%, 18rem), 1fr))` lets a single tile fit below its preferred width. Derive that minimum from the longest useful content. For a split view, budget the minimum usable list width + gutter + detail width **inside** shell padding. When it no longer fits, switch composition before either pane loses its primary action.

## Track overflow and reading order

- Prevent intrinsic-minimum blowout on grid tracks and flex children using `minmax(0, 1fr)` and `min-inline-size: 0` (`min-width: 0`) where long strings, URLs, code, or tables could push a track wider than its parent.
- Give shrinking content a destination, such as `overflow-wrap: anywhere` on a URL or a local `overflow-x: auto` table wrapper. Avoid masking overflow on the whole region — that clips focus rings, tooltips, and essential content.
- Keep **DOM reading order aligned with visual grid order** so keyboard tabbing and screen-reader traversal make sense; avoid visual CSS reordering (`order`, `row-reverse`, negative positioning) that contradicts logical sequence.

## Grid types, regions, and hierarchy

- **Column grid:** default for general application/web layouts aligning regions to shared vertical fields.
- **Baseline grid:** useful when multiple text columns or repeated rows need strong vertical rhythm.
- **Manuscript grid:** reading-heavy content — one constrained primary text column surrounded by margins.
- **Modular grid:** intersecting rows and columns for dashboards and dense structured modules.

Use position, space and scale to express importance. A critical status may need one compact line above a much larger working table. Avoid dashboards or screens made of equal-sized panels when the information is not equally important.

## Alignment, content width, and asymmetry

- Align repeated elements to shared edges, columns, baselines, and planes.
- Text normally shares a consistent leading edge in reading direction; images/icons may center optically relative to irregular boxes.
- Near-miss alignment is a defect: elements align intentionally or differ intentionally.
- Never stretch prose, forms, or settings rows merely because the viewport is wide; let dense tables and analytics use available width when task efficiency benefits.
- Asymmetry is welcome when it improves hierarchy, provided every region aligns cleanly to the underlying grid. Keep nested grids minimal and intentional.
- **Metric-cell baseline stability:** In tabular or repeated multi-column rows where some numeric cells carry an optional secondary line (delta like `+14`, trend tag, or secondary unit) and sibling cells do not, never vertically center the cell contents as a unit — vertical centering shifts the primary number upward whenever a sub-line appears. Anchor all primary numbers in the row to one shared top or first-baseline track, placing optional sub-lines in a dedicated secondary slot directly below while still allowing natural growth under wrapping, localization, and zoom.
- **Docked side-panel / inspector stability:** When toggling a persistent docked detail pane beside a multi-column grid or list, size the grid track and dock gutter intentionally so column count does not collapse unexpectedly when minimum item widths still fit. Avoid animating grid-track widths when it causes disruptive continuous reflow (see `motion-ui`). Preserve positional continuity across open/close transitions by restoring the active record's ID and viewport offset (`responsive-layout`) and checking both page-level layout stability (illustrative target `CLS ≤ 0.10`) and direct local visual displacement of the active item against a defined viewport anchor (e.g., `≤ 4 CSS px` between settled states, excluding deliberate scroll-into-view).

## Review checklist

Verify:
- simplest suitable layout structure was chosen (intrinsic/flow vs column/modular);
- columns, gutters, margins, and regions align without near-miss edges;
- grid tracks use `minmax(0, 1fr)` / `min-inline-size: 0` where overflow risk exists without blind clipping;
- visual order matches DOM/keyboard reading order;
- important regions receive proportional area and content widths fit the task;
- primary numbers remain on a shared horizontal baseline regardless of optional sibling sub-lines;
- toggling a docked inspector preserves positional continuity (page-level `CLS` and direct active-item anchor displacement);
- nested grids are necessary and understandable.
