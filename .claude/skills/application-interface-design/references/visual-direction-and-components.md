# Visual Direction, Paired Archetypes, Semantic Color/Surface Discipline, and Component Architecture

Load this reference when building a new screen/product, establishing visual direction or greenfield color/surface roles, performing a substantive redesign, or creating/consolidating shared UI components.

## Testable composition hypothesis

Generic briefs like *"clean, modern, premium dashboard with strong typography"* permit any boilerplate layout. Before writing UI code for a substantive screen, write a concise internal hypothesis that directly constrains what gets built:

| Field | Specificity required |
|---|---|
| **User, situation & costly error** | Who is using this, under what time/environment pressure, and what mistake hurts most? |
| **First-impression element** | The exact datum, status, or control that must dominate the opening viewport. |
| **Next 2–3 destinations** | Illustrative reading/interaction path (simple screens may need fewer). |
| **Spatial priority & rationale** | Which region gets the most space, which stays subordinate, and why. |
| **Density** | Match visible information/control density to task frequency and input conditions. |
| **Product character** | Derived from brand, content, audience, and existing product evidence — not generic SaaS styling. |
| **Purposeful craft (conditional)** | Note specific scale, optical, alignment, or interaction craft *where warranted* — never as a decorative quota. |
| **Plausible omission (optional)** | A competing element worth leaving out because it distracts from the task (not an artificial requirement to invent rejected elements). |
| **Observable success check** | Concrete visual/behavioral cue you will inspect in the rendered interface. |

### Weak vs. strong example

- **Weak:** *"Create a premium incident-management dashboard with clean hierarchy and good balance."* (Permits a welcome banner, 4 KPI cards, a decorative line chart, and a buried queue.)
- **Strong:** *"An on-call engineer must identify and acknowledge the highest-severity unresolved incident under pressure; missing a P1 SLA is the costly error. Open directly with the prioritized queue showing severity, elapsed time, affected service, and owner together. Put Acknowledge adjacent to the selected incident, keep investigation timeline in a secondary detail pane, and collapse historical trends. Omit a welcome header and decorative KPI row. Success: rendered opening viewport leads unambiguously with actionable unresolved incidents."*

Test the strong example with a long service name, an unassigned incident and a second lower-severity row. At desktop width look for severity → elapsed time → owner → action on a shared scan line. At phone width keep the incident identity and urgency together ahead of trends. If summary counts attract attention first or the action looks attached to the next row, change the hierarchy and inspect again.

## Six paired archetypes (transferable reasoning, not rigid templates)

Use these to reason about *why* a structure fits or fails — never copy a pattern blindly onto unrelated content.

### 1. Dense operational worklist / incident queue
- **Generic AI default:** Sidebar + hero greeting + 4 identical KPI cards + decorative chart + cramped table below the fold.
- **People-centric craft upgrade:** Queue dominates the first viewport; high-signal columns aligned cleanly with tabular numerals; inline triage/selection; summary counts live subtly in filter tabs or header metadata.
- **Applies when:** Users triage, scan, or act on prioritized items repeatedly.
- **Counterexample:** Executive monthly review where aggregate trend truly precedes individual records.

### 2. Record detail / inspection view
- **Generic AI default:** Long vertical wall of equal bordered cards with every field styled identically.
- **People-centric craft upgrade:** Clear identity/status header with primary action, concise key facts strip, primary content/activity area occupying ~2/3 width (or manuscript measure for prose), supporting metadata grouped cleanly via whitespace and hairline dividers.
- **Applies when:** Users understand and act on one entity (ticket, patient, order, contract).
- **Counterexample:** Simple editable 4-field entity better handled in a compact drawer or inline editor.

### 3. Settings & preferences
- **Generic AI default:** Multi-column grid of toggles inside thick cards with ambiguous Save buttons that may or may not govern adjacent toggles.
- **People-centric craft upgrade:** Scannable constrained measure, grouped rows with clear descriptions, explicit distinction between instant-apply toggles and transactional Save sections, dangerous actions isolated at bottom with specific consequences.
- **Applies when:** Low-frequency configuration where accuracy and clarity beat density.
- **Counterexample:** Real-time audio/studio control panel requiring simultaneous live sliders.

### 4. Consequential form / multi-step workflow
- **Generic AI default:** Two-column field grid with unclear tab order, placeholder-as-label, generic `Submit` button, and modal dialogs for multi-step editing.
- **People-centric craft upgrade:** Single-column flow (pair short tightly linked fields only when natural, e.g., city/postal), visible labels, progressive disclosure for advanced options, inline validation + error summary, draft preservation, outcome-oriented CTA (`Create deployment`, not `Submit`).
- **Applies when:** Errors carry financial, compliance, operational, or data-loss cost.
- **Counterexample:** Quick high-frequency filter bar where compact horizontal inline inputs speed scanning.

### 5. Analytical dashboard / decision view
- **Generic AI default:** Equal 2×2 grid of colorful charts with no stated question, redundant legends, and missing comparison periods.
- **People-centric craft upgrade:** Audience-matched archetype (`dashboard-storytelling`), unequal panel spans reflecting importance, consistent period/filter context, direct labels where clear, exceptions and action paths wired cleanly.
- **Applies when:** Users monitor status, diagnose drivers, or compare cohorts.
- **Counterexample:** Single-purpose lookup task better solved by a searchable table.

### 6. Onboarding & empty states
- **Generic AI default:** Giant cartoon illustration + vague `"Nothing here yet!"` copy + decorative badge.
- **People-centric craft upgrade:** Honest differentiation between **first use** (explain value + one primary creation/import CTA), **no filter results** (show active filters + Clear filters), and **no permission / error** (state why + recovery path). Keep copy concise and calm.
- **Applies when:** Views lack records due to lifecycle, filters, access, or failure.
- **Counterexample:** Do not hide a broken API or unbuilt feature behind a pretty empty state.

## Palette-agnostic semantic color, surface, and theme discipline

No skill imposes brand hues or forces light/dark mode. Regardless of the project's chosen palette, maintain these structural craft rules:

- **Semantic roles first:** Define and consume functional tokens for `canvas/background`, `surface` (base, subtle, elevated), `foreground` (primary, secondary/muted), `border` (subtle, strong), `focus`, `primary action`, `secondary action`, `destructive action`, and `status` (`info`, `success`, `warning`, `error`).
- **Restrained emphasis:** Reserve strong accent treatment for primary actions, active selection, focus indicators, and focal data — not every badge, heading, or icon box. Avoid rigid aesthetic formulas like mandatory `60/30/10` ratios; let task hierarchy govern emphasis.
- **Independent light and dark verification:** Do not invert luminance blindly. In dark themes, cards often separate via subtle surface-value steps and crisp low-opacity borders rather than heavy shadows; check translucency/glass surfaces against their actual worst-case scrolling background.
- **State differentiation:** Hover, active, selected, focused, and disabled states must be distinguishable in *every* supported theme, with non-color cues (icon, text, border/weight, indicator shape) for status and selection.
- **Contrast discipline:** Target WCAG AA minimum contrast (`4.5:1` normal text, `3:1` large text and essential UI/focus/graphic boundaries) measured in actual rendered contexts (including muted text, placeholders and overlays).

### Surface and state check

Start with one reading plane. Introduce a surface change for a persistent region, a boundary for adjacent controls or an elevated layer for temporary overlap. For example, keep queue rows on one plane, indicate the current row with a marker plus selection state, and reserve overlay elevation for its action menu. Keyboard focus must remain visible on that selected row even when the menu closes.

Record foreground/background pairs for canvas text, subtle metadata, action labels, destructive states and floating content. Measure composited colors after opacity and overlays, including hover, selected + focus and validation errors. Large text means at least 18pt regular or 14pt bold (about 24px or 18.67px). Do not round a failing ratio up. Inactive controls are exempt from minimum contrast, though legible disabled labels still help. Keep explanatory text outside the disabled treatment. Verify essential indicators against adjacent colors and in forced colors.

### Five-step greenfield initialization sequence

When starting a project with no defined brand palette:

1. Reuse any supplied brand assets, guidelines, or existing semantic tokens.
2. Otherwise use the selected platform or framework's built-in accessible semantic defaults.
3. If neither exists, establish provisional, accessible system-derived semantic neutral roles without inventing permanent brand hues or imposing light/dark mode.
4. Surface the absence of product identity explicitly when it materially limits brand expression or requested outcomes.
5. Create a bespoke permanent color palette **only** when the user explicitly delegates that decision.

Note: An uncustomized starter kit from a component library is **not** automatically a coherent branded product — check evidence below before treating default starter styling as sacred.

## Per-subject brownfield classification

Evaluate existing products **per design subject** (spacing, grid, responsiveness, typography, geometry, icons, motion, color/surfaces, components) rather than all-or-nothing.

Evidence of an established coherent system includes: documented guidelines/tokens, semantic token definitions, reused primitives across screens, deliberate product-specific conventions, and platform mandates.

Classify each subject into one of four actions:
- **`preserve`** — coherent, accessible, and serving the task well.
- **`improve within conventions`** — right direction, weak craft/execution (e.g., contrast, alignment, wrapping, states).
- **`fill unresolved gap`** — missing or inconsistent decision; apply the canonical subject owner's defaults.
- **`replace under explicit redesign authority`** — authorized scope explicitly asks to modernize or rebrand this subject.

## Component architecture and reuse

Optimize for the smallest coherent component system that makes app-wide UI changes safe and fast.

- Audit the existing component layer before creating anything. Reuse or extend a suitable primitive rather than adding a near-duplicate.
- Put broadly reused appearance and interaction behavior in the application's established UI component layer. If the repository has a shared design-system package, place product-agnostic primitives there only when its ownership, consumers, and release model support the change.
- Keep page-specific compositions close to the feature. Promote them only after a stable pattern appears in multiple places or centralization provides a clear maintenance benefit.
- Prefer a small component with explicit variants, slots, or composition over several components that differ only in classes, size, icon placement, or minor markup.
- Centralize visual decisions in semantic tokens, theme configuration, component variants, and shared primitives. Avoid repeating long utility-class recipes across pages when a single change should update the whole app.
- Use one canonical primitive for each common role, such as button, field, card, dialog, banner, badge, and empty state. Consolidate competing implementations when it can be done safely within scope.
- Keep component APIs narrow and semantic. Do not expose arbitrary styling knobs merely to accommodate one screen; prefer composition and well-named variants.
- Preserve accessibility, behavior, and state handling inside the shared primitive so consumers do not reimplement them.
- Avoid premature abstraction. Similar-looking elements with different semantics or behavior do not have to share a component.
- Do not create pass-through wrappers that add no meaningful behavior, policy, or stable styling contract.
- When modifying a repeated pattern, update its canonical primitive or token first and migrate consumers when practical instead of applying page-by-page patches.
- Prefer composition, slots, and small focused primitives over a universal component with many unrelated boolean props.
- Separate reusable behavior and semantics from feature-specific data fetching, permissions, routing, and business rules.
- Keep dependency direction one-way: feature components may consume shared UI primitives; shared primitives must not depend on feature modules.
- Use semantic variant names such as `primary`, `danger`, `compact`, or `quiet` rather than page names or raw visual descriptions that leak implementation details.
- Keep variants finite and intentional. If every consumer requires a unique variant, reconsider the primitive boundary or the underlying token system.
- Preserve native HTML behavior and support refs, names, IDs, form attributes, keyboard input, and assistive technology when wrapping native controls.
- Treat responsive behavior as part of the component contract only when it is intrinsic to that component. Keep page-layout decisions with the page or layout primitive.
- Add or update focused tests and usage examples for shared primitives when the repository already maintains them, especially for keyboard behavior, state transitions, and variants.
- Make breaking shared-component changes deliberately: inspect consumers, preserve compatibility when inexpensive, and migrate all affected call sites within the authorized scope.

Before adding a new reusable component, answer:

1. Does an existing primitive or variant already cover this need?
2. Will centralizing it remove meaningful duplication or enable a likely app-wide change?
3. Is its API based on stable semantics rather than the needs of one page?
4. Can the existing component count be reduced by extending or consolidating instead?

Do not optimize for the lowest possible file count. Optimize for the fewest clear, stable concepts: enough reuse for global consistency, enough locality for feature code to remain understandable.
