---
name: "dashboard-storytelling"
description: "Designs analytical dashboards as coherent decision stories using audience-matched archetypes (overview, exception-first, investigation, exploration, task-driven) and defines renderer-neutral filter, parameter, cross-filter, cross-highlight, drill-down, drill-through, and navigation contracts."
---

# Dashboard Storytelling

Design dashboards that guide a specific audience to a sound decision rather than assembling unrelated charts. This skill is **renderer-neutral** — it owns narrative architecture and interaction data contracts, not charting library callbacks or APIs.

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

## Ownership boundaries

- **Owns:** audience/decision framing, dashboard archetype selection, narrative sequence, visual inventory, shared analytical context, global vs. local filter strategy, parameters, cross-filter/cross-highlight/highlight-only/drill/navigation interaction contracts, progressive disclosure, feedback/reset semantics, and keyboard-equivalent selection requirements.
- **Does not own:** individual chart types/axes/tooltips (`analytics-chart-selection`), explanatory infographics (`infographic-design`), Tremor implementation (`data-visualization-design`), source-data reconciliation (`analytics-validation`), or structural layout/spacing (`layout-grids`, `layout-spacing`, `responsive-layout`).

## Choose the audience-matched archetype first

Never force an executive overview-first layout onto urgent operational triage. Pick the archetype that matches the user's real urgency and decision:

1. **Executive / monitoring overview** — headline KPIs + target/comparison → trend → drivers → exceptions → detail link.
2. **Operational / exception-first** — highest-risk breaches or active triage queue first → entity context → immediate action → trend backdrop.
3. **Investigation & diagnosis** — focal anomaly + active scope → decomposition/drivers → segments → correlated events → records.
4. **Exploration & comparison** — primary comparison canvas + concise scoped filters/parameters → linked views → detail inspection.
5. **Task-driven analytical workspace** — active decision workspace with embedded contextual metrics → scenario/parameter checks → action/export.

## Core principles

- **Visual inventory before building:** every panel must answer one distinct decision-relevant question; remove redundant charts rather than filling grid slots.
- **Shared analytical context:** keep date range, timezone, population, aggregation, units, exclusions, comparison period, and actual/forecast status consistent — label any intentional exception clearly.
- **Filters vs. parameters:** global filters restrict broad context (top/shell); local filters affect one section/visual (adjacent); parameters change the *analytical setup* (metric switch, scenario, threshold, Top N). Keep active state unmistakable and provide a clear Reset path.
- **Renderer-neutral interaction contract (never ambiguous):**
  - **Cross-filter:** changes the eligible population on targets.
  - **Cross-highlight:** **retains the full base population** and emphasizes a separately computed matching subset (recomputing rates from the subset denominator and distinct counts from its entity keys).
  - **Highlight-only:** visual emphasis only; zero recalculation.
  - **Drill-down:** changes hierarchy granularity in place.
  - **Drill-through:** navigates to a scoped detail view with a clear back path. Drilling into a local subset (e.g., one owner, sender, tag, or project) must **never mutate global navigation or rail totals** — keep global navigation counts bound to global scope (noting live data refreshes may legitimately update global counts), display scoped counts inside the opened view's header/tabs, hide redundant filter controls for the locked dimension, and avoid repeating that locked dimension on every child item unless items are individually shared, exported, or virtualized out of context. Distinguish explicit global filter changes from local drill-through.
- **Exception-first status suppression:** In operational/exception-first views, emphasize actionable exceptions and active state changes rather than attaching loud colored status pills to every routine healthy/completed row (which drowns out failures and stalls). Keep routine terminal success quiet and calm (accessible muted text, or omitted only when unambiguous) while preserving emphasis for active, waiting, paused, stalled, failed, offline, or follow-up-required states.
- **Map each trigger to each target:** record field/key, scope, action, unaffected peers, persistence, empty behavior and how to clear it. Separate inspection, detail-panel updates and navigation. Clearing a mark preserves unrelated filters. Reset restores documented defaults.
- **Async & keyboard reliability:** specify stale-response protection (older requests must never overwrite newer filter/selection state) and keyboard-equivalent selection/clear/drill paths (no hover-only interaction).
- **Imperfect states:** design loading (reserved dimensions), empty (no data / no filter match / restricted / unavailable), stale (freshness timestamp + timezone), partial coverage, and isolated panel error recovery.

## Decision-triggered reference routing

Consult references and companions non-recursively — load only what the active decision requires; revisit an owner if new evidence or defects change the decision:

| Trigger | Read / Consult | Required result | Fallback when unavailable |
|---|---|---|---|
| Planning narrative sequence, visual inventory, filters/parameters, interaction map, or reviewing an existing dashboard | `references/narrative-and-interactions.md` | Archetype, documented interaction map, control scope, and review output | Apply archetype and interaction contract rules inline above |
| Choosing or critiquing individual visualizations | `analytics-chart-selection` | Honest chart choice and renderer-neutral craft spec | Keep simplest perceptually accurate form with explicit units/period |
| Implementing interactive charts in Tremor | `data-visualization-design` | Version-verified callbacks wired to distinct filter/highlight/emphasis paths | Keep selection state normalized, visible, resettable, and keyboard-operable |
| Adding an explanatory workflow/context visual | `infographic-design` | Purposeful non-quantitative context graphic | Use concise structured prose or semantic list |
| Verifying numbers, filters, highlights, drills, and resets | `analytics-validation` | Independently reconciled per-check outcomes | Mark analytical correctness `Unverified` explicitly |

Hand the map to `analytics-validation` with the baseline, intended targets and unaffected peers. Require independently calculated results after selection, drill, parameter change and reset. A responsive control alone proves only that it received input.

## Quality check

Verify audience and archetype match, first viewport prioritizes the right information, distinct question per panel, shared context (or labeled exception), clear global vs. local filter scope, parameter vs. filter distinction, explicit interaction contract (especially cross-highlight retaining base population), drill-through pages preserving global navigation scope counts (reconciling unaffected peers against the same snapshot and global filter state) without repeating locked dimensions unnecessarily, routine terminal success rows not drowning out exceptions, visible/resettable active state, keyboard-equivalent interaction, stale-response guard, responsive priority preservation, and handoff to `analytics-validation`.
