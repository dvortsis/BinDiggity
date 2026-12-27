---
name: "responsive-layout"
description: "Defines responsive and adaptive layout behavior, breakpoints, container-aware composition, viewport sizing, and the techniques reposition, resize, reflow, show/hide, and re-architect. Use for mobile, tablet, desktop, resize, and cross-window behavior."
---

# Responsive Layout

Design for available space without treating responsive design as "shrink the desktop screen." This skill owns breakpoint, viewport-sizing, and adaptation behavior. Grid structure belongs to `layout-grids`; spatial values belong to `layout-spacing`.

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

## Principles

- Preserve task completion and access to essential information at every supported size.
- Use **viewport breakpoints** for page-level composition and **CSS container queries (`@container`)** for reusable regions whose layout depends on received space rather than full viewport width.
- Breakpoints express where the *composition* needs to change, not assumed device identities.
- Never shrink text or controls below readable/accessible sizes merely to preserve a desktop layout.

## Breakpoints and framework reconciliation

When the project **already has a breakpoint system** (e.g., Tailwind CSS default `sm: 40rem/640px`, `md: 48rem/768px`, `lg: 64rem/1024px`, `xl: 80rem/1280px`, `2xl: 96rem/1536px`, or custom theme tokens):
- Inspect the actual project configuration first.
- Use the project's real breakpoints and **never blindly equate framework names with Fluent ranges** or mix two competing scales.
- Distinguish viewport breakpoint tokens from container-query size tokens (`@sm`, `@md`, etc. use their own independent scale).

When the project has **no breakpoint system**, use these Fluent 2-inspired fallback ranges:
- `small`: `320–479px`
- `medium`: `480–639px`
- `large`: `640–1023px`
- `x-large`: `1024–1365px`
- `xx-large`: `1366–1919px`
- `xxx-large`: `1920px+`

Treat range ends as illustrative whole pixels. Use a narrow default and ascending minimums to avoid fractional-width gaps. The rem-to-pixel examples assume a 16px initial font. If the product's `md` starts at 48rem, a 42rem pane inside a wide viewport can still need its narrow layout.

```css
.results { container-type: inline-size; }
.result-row { display: grid; gap: var(--space-group); }
@container (min-width: 42rem) {
  .result-row { grid-template-columns: minmax(0, 1fr) auto; }
}
```

Put containment on a parent whose width comes from layout. Query descendants and choose the switch point by fitting actual content, actions and gaps. Without query support the stacked base remains usable.

## Five responsive techniques (responsive, adaptive, or hybrid)

- **Reposition:** move elements to preserve reading order, balance, and action proximity.
- **Resize:** adjust dimensions and margins while keeping readable line lengths and avoiding empty oversized panels.
- **Reflow:** change arrangement (e.g., single column to grid, side panel below main region).
- **Show / hide:** reduce only genuinely secondary density — never hide essential actions or use hiding to dodge layout problems.
- **Re-architect:** switch composition when stacking breaks down (e.g., desktop master-detail → focused list-to-detail flow; persistent sidebar → contextual drawer).

## Viewport sizing (`svh` / `dvh`) and height constraints

- Prefer natural document flow over viewport-locked shells.
- When viewport height is genuinely required (full-screen editors, drawers, app shells), choose intentionally instead of blindly replacing `100vh`:
  - Use **`svh`** (small viewport height) when height stability matters and mobile browser chrome shifts would cause disruptive jumps.
  - Use **`dvh`** (dynamic viewport height) when following the dynamic browser viewport matters more than layout stability (e.g., bottom-anchored composer).
- Account for **short-height landscape viewports**, **mobile virtual keyboards**, **safe areas (`env(safe-area-inset-*)`)**, and **split-screen / embedded panes**.
- **Desktop OS DPI scaling (`125%–150%`) and short-height chrome budgets:** Test desktop-width, short-height effective CSS viewports produced by OS display scaling (e.g., `1500×840` at `150%` scaling on a `2250×1260` monitor, or `1280×720` laptops; measure the actual usable CSS viewport because browser and OS chrome reduce it further, using representative heights `≤ 900px` without mandating a fixed breakpoint). As an illustrative diagnostic trigger, when stacked persistent chrome (top bar, page header, tab strip, filter row, status footer) consumes more than `~28–30%` of usable viewport height and crowds primary working content, tighten vertical chrome padding/heights proportionally while preserving readable text sizes and applicable target-size requirements and ergonomic touch guidance from `component-geometry`.

## Overflow, RTL, and state continuity

- Zero accidental horizontal page scroll; intentional contained horizontal scroll is acceptable for dense tables or categorical charts when clearly accessible.
- Avoid nested scroll traps (scrolling inside a short scrolling pane inside a scrolling page).
- Support RTL via logical CSS properties (`inline-start`/`inline-end`, `margin-inline`, `padding-inline`).
- **State and focus continuity:** treat adaptation as a presentation change over **one shared source of state**. Do not render duplicate hidden mobile and desktop DOM trees with separate state or duplicate IDs; preserve drafts, active filters, selections, focus, and scroll position across breakpoint transitions.

When a pane becomes modal, move focus inside only if it opens and release background inertness when returning to a persistent pane. If a focused element disappears, move focus to the equivalent action or its trigger. Restore a list by stable record ID plus offset when row heights change. Do not assume `dvh` accounts for a software keyboard. Test the last field and save action with the keyboard open.

## Validation

Test **just below, at, and just above** actual layout transition widths, representative narrow-to-wide sizes (`320px`–`1920px+` where supported), short heights, desktop OS display scaling (e.g., `125%–150%` yielding `~840px` effective height, confirming stacked chrome leaves adequate room for primary content, tested separately from browser zoom and text scaling), zoom (`200%`), long labels/localization, unbreakable strings, empty content, and active editing/selection states across resize.
