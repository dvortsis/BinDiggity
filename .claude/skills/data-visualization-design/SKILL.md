---
name: "data-visualization-design"
description: "Implements analytical visualizations with Tremor (Tremor Raw or @tremor/react v3), React, Tailwind CSS, and daisyUI after chart intent and interaction contracts are established. Owns Tremor API verification, data plumbing, callbacks, states, accessibility implementation, downsampling preservation, and performance."
compatibility: "Intended for React projects using Tremor and Tailwind CSS, optionally with daisyUI. Verify the installed Tremor generation and APIs before editing."
---

# Data Visualization Design

Implement trustworthy analytical visualizations in **Tremor**. This skill is the canonical **Tremor implementation layer** — it does not independently select chart types (`analytics-chart-selection`) or dashboard stories (`dashboard-storytelling`).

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

## Core implementation contract

For a non-Tremor project keep its renderer and transfer the chart owner's data, interaction, accessibility and validation requirements. For another Tremor release, inspect the local source or types before adapting either example.

1. **Verify installed Tremor generation first:** inspect whether the repo uses **Tremor Raw** (copy-paste components) or **`@tremor/react` v3** (npm package), and verify exact component names, prop contracts, callback shapes, and Tailwind/daisyUI setup before editing.
2. **Preserve data honesty:** keep stored numeric values numeric; format only for presentation via a shared formatter derived from the metric contract; never silently drop nulls or convert missing values to `0`; never sort chronological strings lexically when it breaks time order.
3. **Never substitute an incorrect chart:** if the installed Tremor version lacks the selected visual (e.g., box plot, custom histogram), implement it with the underlying chart library, a properly binned bar chart, or an accessible summary table approved by `analytics-chart-selection`.
4. **Implement the three linked-selection paths distinctly** (never collapse highlighting into filtering!):
   - **Cross-filter:** normalize selection into a filter predicate and recompute target queries/data using *only* matching records.
   - **Cross-highlight:** **keep the full eligible base population intact** and compute the matching subset separately — recomputing rates and weighted averages from their components and counting distinct entities within each set — displaying both total context and emphasized subset with non-color cues.
   - **Highlight-only:** keep analytical data arrays untouched; toggle visual emphasis only.
5. **Preserve analytical truth during data reduction:** when aggregating/sampling/virtualizing large series, preserve extrema, threshold crossings, and true temporal gaps (`null` breaks); compute KPIs/totals from the full authoritative population; label material approximation and offer exact inspection.
6. **States, accessibility & motion:** reserve final chart dimensions during loading; implement distinct `loading`, `no data`, `no filter matches`, `error` (title + recovery), `partial`, `stale`, and `unavailable comparison` states; provide labelled region, concise key takeaway, accessible exact-value table/equivalent, and keyboard operation; override library animation defaults when needed to respect `motion-ui` and `prefers-reduced-motion`.
7. **Validation hooks & privacy caution:** separate pure calculations/transforms/formatters from rendering; expose stable semantic selectors/test IDs; guard async requests (`AbortController` / request token) against stale overwrites; expose only **sanitized, non-sensitive** context in dev/test attributes or logs (never raw PII, RLS tokens, or restricted payloads).

## Decision-triggered reference routing

Consult references and companions non-recursively — load only what the active decision requires; revisit an owner if new evidence or defects change the decision:

| Trigger | Read / Consult | Required result | Fallback when unavailable |
|---|---|---|---|
| Mapping Tremor Raw vs. `@tremor/react` v3 props, callbacks, `chartUtils`, cross-filter/cross-highlight code contracts, containers, or generation-labeled docs | `references/tremor-implementation.md` | Version-verified Tremor implementation honoring the 3 distinct selection paths | Inspect installed Tremor source/types directly and follow core contract above |
| Analytical chart choice, axes, labels, formatting, or encoding safety | `analytics-chart-selection` | Honest chart & craft specification | Keep existing sound encodings and do not fabricate baselines |
| Dashboard narrative, filter scope, or interaction map | `dashboard-storytelling` | Explicit interaction targets & clear/reset behavior | Normalize selection state explicitly and provide a visible Reset control |
| Reconciling plotted values, filters, highlights, drills, or downsampling | `analytics-validation` | Independently verified per-check outcomes | Flag analytical correctness `Unverified` |

Test the same selected key through pointer and keyboard paths, clear it and repeat after a metric switch. Check null payloads, zero-valued keys, out-of-order responses and an empty subset. A correct hover label cannot establish selection behavior.

## Quality check

Verify installed Tremor APIs matched, chart matches `analytics-chart-selection`, data transforms preserve nulls/time/numeric types, tooltip/label/geometry parity holds, cross-filter vs. cross-highlight vs. highlight-only are distinct, downsampling preserves extrema/gaps & full-population totals, states/accessibility/reduced-motion/themes work, async race guards & privacy redaction hold, and handoff to `analytics-validation` is ready.
