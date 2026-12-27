---
name: "analytics-chart-selection"
description: "Selects and critiques analytical chart types based on the question, data shape, and intended message, specifying renderer-neutral chart craft (axes, baselines, labels, legends, tooltips, encodings, formatting, downsampling eligibility, and responsive behavior)."
---

# Analytics Chart Selection

Choose the visualization that answers the analytical question most clearly and honestly. This skill is **100% implementation-neutral** — it does not own library syntax or framework props.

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

- **Owns:** inferring analytical intent, chart vs. table vs. infographic routing, chart-type selection/critique, axes, baselines, sorting, labels, legends, tooltip content, annotations, formatting contract, CVD-safe encoding rules, missing-data honesty, downsampling analytical eligibility, and responsive chart meaning.
- **Does not own:** dashboard narrative/interactions (`dashboard-storytelling`), Tremor implementation (`data-visualization-design`), source-data reconciliation (`analytics-validation`), explanatory infographics (`infographic-design`), or product color hues.

## Core workflow

1. **Infer intent from data or existing chart:** identify dimensions, measures, data types, cardinality, missing/zero/negative/outlier values, and measure semantics (total, rate, average, median, distinct count, target, forecast). Note when intent is provisional — never treat provisional intent as an authoritative metric definition.
2. **Route the right communication form:**
   - Quantitative trend, magnitude, comparison, correlation, distribution, conversion, or variance → analytical chart.
   - Exact record lookup or multi-attribute scanning → structured table.
   - Explanatory process, sequence, hierarchy, lifecycle, or concept map → `infographic-design`.
3. **Classify the task and pick the simplest honest form:** KPI/current state, trend over time, category comparison/ranking, part-to-whole, relationship/correlation, distribution, progress/threshold, ordered conversion/funnel, discrete status across sequence, mixed measures/actual+rate, exception detection, or exact lookup.
4. **Apply core analytical integrity rules:**
   - **Qualified magnitude zero baseline:** Use a meaningful zero baseline whenever bar length or filled area encodes absolute magnitude. For ranges, intervals, differences, uncertainty bands, or another explicitly defined reference, use the analytically correct baseline and communicate the reference clearly. Never truncate magnitude encodings in a way that exaggerates differences.
   - **Unequal periods:** normalize or explicitly disclose unequal reporting durations (e.g., partial current month vs. full prior month).
   - **Polarity awareness:** never assume "up" is good (churn, latency, error rate, cost, readmissions); pair directional indicators with explicit semantic meaning and text.
   - **Encodings & CVD safety:** match categorical, sequential magnitude, diverging, and semantic status scales to data semantics; keep series identity consistent across related charts; pair color with non-color cues.
   - **Missing data & precision:** never silently convert nulls to `0` or bridge gaps undisclosed; distinguish `%` from percentage points (`pp`); share one metric contract across surfaces with intentional documented precision variants.
   - **Downsampling eligibility:** define extrema/gaps/thresholds that must survive reduction and separate sampled display from full-population KPIs/totals.

## Renderer-neutral implementation handoff checklist

Any implementation — whether Tremor, Recharts, Visx, ECharts, Vega, D3, or custom SVG — must preserve:
- numeric data kept numeric until presentation formatting;
- honest null/missing/zero/suppressed/incomplete-period representation;
- parity between rendered mark geometry, labels, tooltips, and summary values;
- accessible chart region name, concise key-takeaway summary, and structured exact-value equivalent (table or text list);
- contextual error state keeping title/context visible with a recovery action (never fake zeros);
- responsive adaptation preserving interpretation without shrunk unreadable text;
- non-hover access to essential values for keyboard and touch users;
- for real-time or streaming sparklines: a fixed sample cadence, mild smoothing that never hides a stall, a steady scale (hysteresis), redraws without flashes, and a readout computed from the same window as the plotted endpoint;
- for progress with two scopes (current batch and cumulative total): visually separate, unmistakably labeled figures on every row.

Record the field-to-encoding map, aggregation, domain, order, interaction scope and fallback representation. Keep the installed renderer when it can express the specification. After implementation reconcile marks with source calculations, labels and tooltips with marks, totals with peer KPIs/tables, and selected states with independently computed subsets. Use `design-review` for rendered QA separately.

## Decision-triggered reference routing

Consult references and companions non-recursively — load only what the active decision requires; revisit an owner if new evidence or defects change the decision:

| Trigger | Read / Consult | Required result | Fallback when unavailable |
|---|---|---|---|
| Selecting/critiquing a chart, configuring axes/labels/legends/tooltips/annotations/formatting, a live sparkline, dual-scope progress, or reviewing an existing chart | `references/chart-selection-and-craft.md` | Defensible chart choice, full safeguard compliance, and structured critique output | Apply core workflow and handoff checklist inline above |
| Multi-chart dashboard narrative, filters, parameters, or linked interactions | `dashboard-storytelling` | Archetype, reading order, and interaction data contract | Keep one question per visual and label shared scope clearly |
| Implementing in Tremor | `data-visualization-design` | Version-verified Tremor implementation honoring this spec | Follow the renderer-neutral handoff checklist above |
| Reconciling marks/totals to source data | `analytics-validation` | Independent calculation & reconciliation outcomes | State explicitly that numerical accuracy is `Unverified` |
| Explaining a non-quantitative workflow/hierarchy | `infographic-design` | Appropriate explanatory structure | Use semantic HTML list/steps or prose |

## Quality check

Verify explicit analytical question, perceptually honest chart form, qualified baselines, intentional sorting & chronological ordering, clear units/aggregation/period, polarity clarity, CVD-safe non-color cues, missing-data honesty, contextual precision parity, accessible exact-value equivalent, downsampling truth, responsive readability, and handoff to implementation and `analytics-validation`.
