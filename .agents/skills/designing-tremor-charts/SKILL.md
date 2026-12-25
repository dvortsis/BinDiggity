---
name: designing-tremor-charts
description: Legacy compatibility redirect for explicit requests naming designing-tremor-charts. Route current analytics and Tremor work to analytics-chart-selection, dashboard-storytelling, data-visualization-design, and analytics-validation.
---

# Designing Tremor Charts — Legacy Compatibility Redirect

This skill is a **legacy compatibility redirect**. Its former chart-selection, storytelling, Tremor implementation, and validation guidance was split into canonical, single-owner skills under `ui-design-skills`. Do **not** apply independent chart or styling defaults from this file.

## Canonical replacements

When installed, route work directly to:

- **`analytics-chart-selection`** — analytical intent, chart-type selection/critique, qualified baselines, axes, labels, legends, tooltips, CVD-safe encodings, missing-data honesty, contextual precision, and downsampling eligibility.
- **`dashboard-storytelling`** — audience-matched dashboard archetypes, narrative order, filters/parameters, and cross-filter/cross-highlight/drill interaction contracts.
- **`data-visualization-design`** — version-verified Tremor implementation (Tremor Raw or `@tremor/react` v3), separate filter/highlight/emphasis paths, states, and accessibility implementation.
- **`analytics-validation`** — independent source-data reconciliation, cross-visual consistency, interaction/downsampling tests, and redacted reporting.
- **Explanatory non-quantitative visuals:** `infographic-design`.
- **Review / QA:** `design-review`.

## Fallback when replacements are unavailable

If the canonical replacement skills are not installed in the current environment, note briefly that `designing-tremor-charts` is a retired redirect, then proceed cleanly without blocking the user's request: verify the installed charting package version and APIs first, match the visual form honestly to the analytical question, preserve meaningful baselines/nulls/units, separate highlighting from filtering, verify values independently against authoritative data where available, and keep existing project theme tokens intact.
