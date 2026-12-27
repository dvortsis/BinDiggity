---
name: "design-review"
description: "Runs an evidence-based, prioritized senior UI/UX critique across composition, hierarchy, spacing, grids, responsiveness, typography, geometry, iconography, motion, accessibility, states, content, data visualization, and product visual-system consistency. Separates review-only from authorized fixes."
---

# Design Review

Run a specific, evidence-backed craft and usability critique — never a generic checklist dump or unverified approval.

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

## Evaluate against the effective system (no duplicated numeric authority)

Review the **effective system** resolved by the product and the applicable canonical owners (`layout-spacing`, `layout-grids`, `responsive-layout`, `typography-ui`, `component-geometry`, `iconography-ui`, `motion-ui`, `application-interface-design`, plus `analytics-chart-selection` / `dashboard-storytelling` / `data-visualization-design` / `analytics-validation` / `infographic-design` / `minimalist-visual-style` / `theming-and-skins` / `material-design-3-ui` when applicable). Do **not** penalize a coherent, accessible product system merely for differing from fallback defaults.

## Independent rendered observation first (`Composition-to-Render Comparison`)

When rendered output is available, defeat confirmation bias by observing **before** comparing against the stated design intent:
1. State what visually dominates the opening viewport, which action appears primary, what reading order emerges, and what competes for attention.
2. Compare those observations against the user's real task and intended composition.
3. Answer the five positive craft questions using visible evidence.

   1. Can the intended user recognize the task and next action?
   2. Does the opening viewport show the information needed to act?
   3. Which choices express the product's character and conventions?
   4. What decision, action or orientation does each major region support?
   5. Would swapping in unrelated content expose a generic structure that obscures this task? Standard layouts are appropriate when the task is standard.

Repeat at representative widths and states. For example, if a summary dominates a triage screen and the first overdue incident is outside the viewport, record the mismatch even when the source places the queue first in the main region. Without a render mark the visual comparison `Unverified`.

## Evidence statuses, methods, and verification modes

Assign every material finding/check one of four statuses:
- **`Verified`** — supported by sufficient evidence for the claim.
- **`Failed`** — concrete defect observed.
- **`Unverified`** — required evidence unavailable (tool, environment, data, or permission).
- **`Inapplicable`** — does not apply (state reason when material).

Pair each status with its **evidence method**: `Source/spec inspection`, `Rendered visual observation`, `Interactive runtime exercise`, `Automated test`, `Manual accessibility assessment`, or `Independent source-data reconciliation`. Respect minimum credibility (e.g., source inspection alone cannot mark rendered balance, keyboard operation, or chart accuracy `Verified`).

Minimum evidence depends on the claim. Inspect declarations in source, composition in a render, journeys and focus transitions in a runtime or equivalent behavioral test, announcements with assistive technology and metrics against independent source calculations. Record state, viewport, theme or input method when relevant. For missing evidence name the method still needed. One screenshot supports only the visible state.

Match execution to one of 5 **verification modes**: `Design-only`, `Static review`, `Local/isolated implementation`, `Authorized runtime workflow`, `Restricted production observation`. Never execute destructive/irreversible production actions or expose sensitive records/identifiers/screenshots (use synthetic/sanitized fixtures and redaction).

## Core review dimensions

- **Task clarity, hierarchy & AI failure modes:** focal point, scan order, action emphasis, task-fit archetype, `> 1`-line operational copy audit, absence of card-itis, badge clutter, fake metrics, dead controls, or marketing heroes inside operational tools.
- **Layout, spacing, grids & responsiveness:** grouping/rhythm, alignment (no near-miss edges), metric-cell baseline alignment, docked-inspector stability, intrinsic/track overflow, no accidental page scroll, intentional contained dense scroll, breakpoint boundaries, scaled desktop short-height viewports (`125%–150%`), RTL/long content, state continuity across resize.
- **Typography, geometry, icons & motion:** effective system coherence, loaded fonts/optical sizing, measure/wrapping/numerals, cross-surface rounding parity, radii/concentric corners/pill rule, hit target bounds & focus clearance, focus-ring fit & preview-swatch disambiguation, single icon family & RTL mirroring, immediate content availability (no delayed-mount reveals), active-only progress motion vs. distinct static states & concurrent frame cost, interruption & reduced motion.
- **Color, contrast & accessibility:** shell-wide light/dark mode polarity across every persistent chrome region (including bottom status bar and auth gates), supported themes checked independently (`≥4.5:1` normal text, `≥3:1` large/essential UI), non-color status cues, modal vs. nonmodal focus contracts, overlay lifecycle across submenu `Escape`, tab/view/route switches, and modal opening, WCAG 2.2 (`2.4.11`, `2.5.7`, `2.5.8`, `3.3.7`, `3.3.8`), zoom/text scaling, `forced-colors`, honest automated-vs-manual limits.
- **States, content & workflows:** loading, first-use/no-results/no-permission empty, error recovery preserving input & error-layer attribution, dirty/uncertain states, async footer status sync, terminal-state separation, tooltip usefulness/clamping, idle/busy initial-feedback latency against the applicable performance budget & action-specific repeated-activation safety, realistic copy, outcome-oriented CTAs.
- **Analytical charts, dashboards, infographics & correctness:** defer craft rules to owners (including streaming sparkline steadiness with scale hysteresis and readout-to-line parity, dual-scope progress disambiguation, and scoped drill-through count isolation). **Do not infer numerical accuracy from appearance.** Keep `analytics-validation` outcomes alongside UI evidence. Report material `Known discrepancy` items first, then critical `Blocked` checks, then `Partially validated` coverage. Include other exceptions and remaining gaps. Claim overall `Validated` only when every required check reconciles. Accepted discrepancies remain discrepancies. Missing source evidence permits a visual-only review.

## Report format

Rank by impact on the task. A blocked journey, data loss or misleading decision is Blocking. Recoverable friction or a major accessibility obstacle is Important unless it prevents completion. Reserve Polish for details that leave meaning and operation intact.

Group findings by severity (`Blocking`, `Important`, `Polish`), leading with what matters most. For each finding give **What**, **Why**, **Evidence** (status + method), and **Fix** (concrete value/token/action).

End with:
- **Substantiated strengths** — list **only** strengths supported by direct evidence (no mandatory quota or generic praise).
- **Highest-leverage change** — the single highest-impact next fix.
- **Unverified / remaining limitations** — honest disclosure of checks not performed or tools unavailable (e.g., *Implementation completed; verification partial; assistive-technology check unverified*).

## Review-only vs. authorized fixes

Default to review-only unless asked to apply changes. When authorized to fix: apply clear, safe defects directly (spacing, contrast, focus, labels, semantic structure, radius consistency, reduced motion, clipping, broken states), keep subjective/structural redesigns as recommendations unless authorized, and **reinspect** every fixed issue before marking it `Verified`.

## Decision-triggered reference routing

Consult references and companions non-recursively — load only what the active decision requires; revisit an owner if new evidence or defects change the decision:

| Trigger | Read / Consult | Required result | Fallback when unavailable |
|---|---|---|---|
| Full critique, evidence matrix, 5 positive craft questions, AI failure-mode catalog, or report formatting example | `references/verification-and-failure-modes.md` | Minimum-credibility evidence mapping and concrete symptom→fix report | Apply statuses, methods, and report format inline above |
| Checking specific subject rules or analytical correctness | Relevant owner (`layout-spacing` … `analytics-validation`, `material-design-3-ui`) | Findings grounded in effective system authority | Flag unconsulted specialist rules honestly |
| Reviewing selectable visual skins, curated palettes, theme switching, or skin-specific chrome/artwork | `theming-and-skins` | Appearance contract coverage, skin × mode polarity matrix, composited contrast across themes, layout invariance, and swatch-selection checks | Evaluate each supported theme independently for polarity and composited contrast |

## Provenance

Refactored from the supplied `superfuture-design-review` skill (originally crediting https://crit.officialjp.com).
