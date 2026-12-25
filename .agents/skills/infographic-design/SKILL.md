---
name: "infographic-design"
description: "Chooses when explanatory information belongs in an infographic rather than a quantitative chart, table, prose block, or technical diagram, selects the right information structure, ensures accessible and responsive design, and routes AntV Infographic implementation only when @antv/infographic is used."
---

# Infographic Design

Design explanatory visuals that compress structured information into a clear visual story. The **communication-form and information-structure framework below is library-neutral** — simple explanatory visuals can use semantic HTML/CSS, SVG, or existing components without adding `@antv/infographic`.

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

- **Owns:** deciding infographic vs. chart/table/prose/technical diagram, choosing the information structure, concise visual copy/icon/layout hierarchy, responsive reading order, accessible semantic equivalents, and (conditionally) AntV Infographic implementation.
- **Does not own:** quantitative chart selection (`analytics-chart-selection`), numerical reconciliation (`analytics-validation`), dashboard narrative (`dashboard-storytelling`), Tremor implementation (`data-visualization-design`), or global layout/typography/geometry/icon/motion foundations.

## Step 1 — Is an infographic the right form?

Use an infographic when **structure and narrative** carry more meaning than quantitative position or length: process/workflow, steps, timeline/chronology, customer journey, lifecycle, before/after or conceptual comparison, hierarchy/taxonomy, relationship map, cycle, feature map, nontechnical architecture summary, or metric story supporting a narrative.

Choose a different form when primary intent is:
- quantitative magnitude, trend, distribution, correlation, variance, rank, or part-to-whole → **`analytics-chart-selection`**;
- exact record lookup or dense tabular scanning → **table**;
- simple explanation gaining nothing from spatial structure → **prose**;
- formal engineering/system sequence or exact service dependencies → **Mermaid / technical diagram**;
- interactive node-graph editing → **node-edge editor library** (e.g., React Flow).

For example, show referral steps as a sequence, monthly referral volume as a chart and individual referrals as a table. Roles reporting to a director form a hierarchy. Headcount by role calls for bars. A conversion rate can annotate a process, but comparing stage losses requires cohort-aware analysis.

## Step 2 — Choose one of the eight information structures

| Structure | Use when | Watch out for |
|---|---|---|
| **List** | Peer concepts, features, principles, categories | Don't imply order unless order matters |
| **Sequence** | Ordered process, steps, lifecycle, stages | Make flow direction unmistakable |
| **Timeline** | Elapsed time or chronology is central | Don't fake dates for non-chronological steps |
| **Comparison** | Before/after, Option A vs. B, old vs. new | Keep comparison dimensions parallel |
| **Hierarchy** | Org structure, taxonomy, parent-child decomposition | Avoid deep trees when staged explanation is clearer |
| **Relationship** | How concepts connect rather than sequence | Keep edge meaning explicit |
| **Cycle** | Process genuinely repeats or feeds back | Never force a linear process into a circle for novelty |
| **Matrix / grouped** | Two meaningful dimensions or grouped blocks | Don't use a matrix if a plain list reads faster |

## Step 3 — Visual, responsive, and accessibility essentials

- **Product alignment:** match the project's typography (`typography-ui`), spacing (`layout-spacing`), grids (`layout-grids`), geometry (`component-geometry`), iconography (`iconography-ui`), and semantic color roles. If `minimalist-visual-style` is active, omit gradients, neon, rough/hand-drawn styling, heavy shadows, and 3D effects.
- **Concise copy:** short scannable titles, labels, and descriptions — if a node needs a full paragraph, restructure the visual.
- **Responsive reading order:** never merely shrink a wide graphic until text becomes microscopic; switch horizontal sequences to vertical, reduce parallel columns, preserve unambiguous reading order (`responsive-layout`).
- **Accessible equivalence:** SVG output alone is insufficient. Provide an accessible region name, concise summary, and semantic HTML/text equivalent preserving order, hierarchy, relationships, values, and key annotations.
- **Quantitative claims handoff (mandatory):** whenever an infographic includes **real quantitative values, percentages, deltas, totals, or comparisons** (regardless of template name!), reconcile those figures with **`analytics-validation`** before sign-off.

### Inspect the visual and its equivalent together

Align repeated labels and descriptions to shared edges on the surrounding grid. Use tighter spacing within a stage than between groups. Keep connectors quiet unless the relationship is the message. Label edge direction in words where ambiguous. Review auto-selected icons for meaning and consistent weight, keeping text primary. Format values with units, scope and source context.

At narrow widths move optional annotations below the sequence or split a crowded story into named stages. Check the longest real label and crossings at each transition. Use an ordered list for steps, nested lists for parentage, or labeled source–relation–target rows for a network. Include key annotations and links in reading order. Give interactive elements names and keyboard operation. Avoid duplicate announcements when a static illustration repeats a complete equivalent.

During critique trace the path from the opening concept to the final decision. Flag excessive node count, reversed arrows, false chronology, decorative icons and paragraphs inside nodes. Recommend a simpler form when the spatial arrangement adds no meaning.

## Output when recommending or reviewing an infographic

Include: communication goal · why an infographic beats chart/table/prose/diagram · information structure · recommended representation/template · concise content model · interaction (static/editable/linked) · responsive behavior · accessible equivalent · validation status for any real metrics.

## Decision-triggered reference routing

Consult references and companions non-recursively — load only what the active decision requires; revisit an owner if new evidence or defects change the decision:

| Trigger | Read / Consult | Required result | Fallback when unavailable |
|---|---|---|---|
| Project uses (or requests) `@antv/infographic` | `references/antv-implementation.md` | Version-verified wrapper/one-off render, project theme mapping, sanitized resources, AI render-inspect-revise loop | Implement with semantic HTML/CSS/SVG using project tokens |
| Visual includes real quantitative values or metric claims | `analytics-validation` | Per-claim `Validated`, `Partially validated`, `Blocked` or `Known discrepancy` outcome | Record missing evidence as unverified and block numerical sign-off |
| Primary task is quantitative comparison/trend | `analytics-chart-selection` | Proper analytical chart instead of decorative infographic | Use clear table or bar/line chart |
| Visual is embedded inside an analytical dashboard | `dashboard-storytelling` | Subordinate explanatory role (never replacing analytical charts) | Keep infographic clearly labeled as conceptual context |

## Quality check

Verify clear explanatory goal, infographic beats alternatives, correct information structure, concise scannable copy, product system alignment (and active minimalist constraints), unambiguous reading order across narrow/wide widths, accessible semantic equivalent, `analytics-validation` handoff for any real numbers, and sanitized resources/API verification when AntV is used.
