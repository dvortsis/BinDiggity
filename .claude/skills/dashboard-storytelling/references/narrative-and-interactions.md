# Dashboard Archetypes, Narrative Structure, and Interaction Contracts

Load this reference when architecting a dashboard's information order, visual inventory, filter/parameter model, cross-visual interaction map, or reviewing an existing dashboard's story.

This reference is **renderer-neutral** — it specifies narrative and interaction data contracts independently of any charting library.

## Start with audience and decision

Before placing visuals, establish:
- Primary audience (executive, manager, on-call operator, analyst, frontline specialist).
- Core decisions supported and actions available after finding an issue/opportunity.
- What must be seen first vs. what triggers deeper investigation.
- Time horizon and comparison basis.
- Primary mode: monitoring, triage, diagnosis, exploration, communication, or mixed.

Do not design a row-level operational tool as an executive scorecard, or dump raw logs atop an executive readout.

## Five audience-driven dashboard archetypes

Choose the archetype matching the audience and urgency — **do not force an overview-first hierarchy on urgent operational tasks**:

| Archetype | First viewport leads with | Typical next sequence | Best for |
|---|---|---|---|
| **1. Executive / monitoring overview** | Small set of decision-relevant KPIs + target/comparison basis | Primary trend → key drivers → exceptions → detail link | Periodic health checks, board/leadership reviews |
| **2. Operational / exception-first** | Highest-risk breaches, stalled items, or active triage queue | Actionable entity context → immediate trigger/status → trend backdrop | Incident response, SLA triage, clinical/ops desks |
| **3. Investigation & diagnosis** | Focal anomaly/metric + active diagnostic scope | Decomposition/drivers → segment comparisons → correlated events → underlying records | Root-cause analysis, variance reviews |
| **4. Exploration & comparison** | Primary comparison canvas + concise scoped filters/parameters | Peer cohorts → linked cross-highlight/filter views → detail inspection | Self-service BI, cohort/market discovery |
| **5. Task-driven analytical workspace** | The active object/decision workspace with embedded contextual metrics | Side-by-side scenarios/parameters → validation checks → action/export | Capacity planning, budgeting, underwriting, forecasting |

## Broad-to-detail narrative stages (use only what fits)

When an overview-first story applies, sequence questions intentionally:
1. **Where are we now?** (Level 1: orientation & current state — fewest useful KPIs, explicit unit/scope/period/comparison)
2. **How is that changing?** (Level 2: primary trend/movement — normal vs unusual, inflection points)
3. **Are we on target?** (benchmark/threshold context)
4. **What is driving the change?** (Level 3: contribution, ranking, decomposition)
5. **Where is the issue/opportunity concentrated?** (Level 4: segmentation, cohorts, high/low performers)
6. **Which exceptions deserve attention?** (Level 5: breaches, outliers, missing coverage, risk entities)
7. **What detail do I need to act?** (Level 6: precise records, definitions, drill-through paths)

## One-screen vs. progressive dashboard

- **At-a-glance monitoring:** fit the primary story in one screen when practical; prune nonessential panels before adding scroll.
- **Exploratory analytical products:** controlled vertical scrolling is fine when narrative flow stays coherent with clear section transitions; orient the user completely inside the first viewport.

## Dashboard visual inventory

Before implementation, list each proposed visual with:
- question answered & audience need;
- chart type (owned by `analytics-chart-selection`);
- narrative role (primary, supporting, detail);
- filter scope (global vs local);
- interaction role (source/target/none);
- removal test: would decision quality drop if removed?

Keep the clearer visual when two answer the same question. Avoid chart variety for its own sake.

Start the primary question near the reading start (often upper left for LTR), give it room and reduce adjacent chrome. A monitoring view should expose the largest material exception even when records live below the fold. Equal panel sizes suit equal-priority comparisons. For a driver view, separate contribution to change by channel from segment performance today. Rank can differ between the two.

## Infographics inside dashboards

Use `infographic-design` sparingly inside dashboards (e.g., explaining a business operating model or workflow alongside metrics). Never replace quantitative trends, comparisons, distributions, exception lists, or exact lookup tables with decorative infographics.

## Shared analytical context

Keep these consistent across peer visuals — or label any intentional exception explicitly:
- date range & timezone;
- population / cohort;
- aggregation level;
- units & currency;
- inclusion/exclusion rules;
- comparison period;
- forecast / estimate / provisional / actual status.

## Filter and parameter strategy

### Global vs. local filters
- **Global filters** (date range, business unit, region, product family, cohort) govern broad dashboard context — make scope unmistakable and place them at top/shell level.
- **Local filters** affect only one section or visual — place them directly adjacent to what they govern so they never masquerade as global. Local drill-through scopes never mutate global navigation or rail counts; distinguish them explicitly from global filter changes.
- **Defaults:** reflect the normal decision context; avoid defaults that silently hide problems or produce empty views.
- **Filter count:** expose only dimensions users repeatedly need; too many filters turn a dashboard into an intimidating query builder.
- **Active state & reset:** clearly show which filters are active, which visuals are affected, whether a filter came from a control or a visual click, and provide a visible Reset/Clear path.

### Parameters (distinct from filtering)
Use parameters to change the **analytical setup** rather than restricting rows:
- metric/measure or dimension switching;
- scenario / what-if assumptions;
- benchmark / target choice;
- Top N cutoffs or threshold values.

Make parameter scope, current value, and affected titles/units/tooltips explicit. Do not use a parameter when a standard filter expresses the task directly.

## Interaction decision framework and data contract

Specify one explicit behavior per trigger and target pair — **never leave linked behavior ambiguous**:

| Action | Eligible population | Displayed subset / target effect | Use when |
|---|---|---|---|
| **Cross-filter** | Changes to matching records only | Target charts/tables recompute on filtered population | Removing non-matching context clarifies the next question |
| **Cross-highlight** | **Remains intact (full context retained)** | Separately computed matching subset emphasized within whole (recompute subset rates and distinct entity sets independently) | Comparative context against the whole matters |
| **Highlight-only** | Remains intact | Visual emphasis only; zero analytical recalculation | Quick orientation without altering totals/scales |
| **Drill-down** | Changes granularity inside same view | Year→quarter→month, region→market→facility | Hierarchical exploration in place |
| **Drill-through** | Dedicated detail view scoped to selection | Navigates with preserved context, clear back path, and isolated local scope (global nav totals stay bound to global scope) | Summary-to-record/entity investigation |
| **Parameter change** | Analytical definition changes | Metric/scenario/threshold recalculates across scope | Scenario/metric switching |
| **Navigation / external action** | Separate view or external task | Clearly labeled destination | Next task differs materially |

## Interaction map template

Document every nontrivial interactive source:
- **Trigger:** click/select, keyboard activate, hover (non-essential only), menu, control change.
- **Source:** control or visual ID.
- **Selection payload:** normalized field/value emitted (never library-specific event object).
- **Targets:** explicit list of affected visuals/pages.
- **Action:** cross-filter | cross-highlight | highlight-only | drill-down | drill-through | parameter change | update detail | navigate | external link | none.
- **Scope:** visual | section | page | dashboard.
- **Persistence:** transient | retained until cleared | URL/state persisted | saved.
- **Clear behavior:** deselect toggle, reset button, breadcrumb/back, or control reset.
- **Empty behavior:** what renders when zero records match.
- **Stale-response protection:** cancel or ignore out-of-order async results when filters/selections change rapidly (never let an older request overwrite newer state).
- **Keyboard equivalent:** how keyboard-only users achieve the same selection/clear/drill action without pointer hover.

### Worked map for a regional investigation

Select West by click or the equivalent region control. Emit `regionId=west`. Within the current date and permission scope, filter the account table to West, show West against all eligible regions in the trend, and leave the enterprise target unchanged. A side panel can show the active region without changing other queries. Label each affected view and identify the selection source.

Define whether another selection replaces or extends the set (e.g. OR within regions, AND across dimensions). Clear West to retain the current dates and local controls. Reset restores launch defaults. An empty intersection keeps the context and clear affordance visible. Revalidate the selection after upstream changes and prevent targets from re-emitting updates as new user input.

Expose directly manipulated parameters in their controls. Label links by destination, distinguish external tasks and keep critical analysis available without an unexplained exit. Persist only safe, shareable state. On narrow screens put secondary controls later while keeping active context visible.

## Interaction feedback, progressive disclosure, KPIs, and exceptions

- **Visible feedback:** selected mark state (not color alone), active filter chips/indicators, active parameter label, drill breadcrumbs. Never change multiple charts silently.
- **Progressive disclosure:** keep summary and detail from competing visually; use drill-down, drill-through, drawers, expandable rows, or secondary pages.
- **KPI design:** decision-relevant only; explicit units, scope/period, consistent comparison windows, polarity-aware status. Avoid bloated KPI rows.
- **Comparative consistency:** align time ranges, definitions, sorting, naming, scales (disclose when scales differ intentionally), and contextual precision variants.
- **Exceptions before exhaustive detail:** surface Top/Bottom N, threshold breaches, material variance, anomalies, and stale/missing coverage before walls of categories.
- **Control subordination:** keep controls easy to find yet visually subordinate to the analytical story (global context → primary content → section controls → local drill/nav).

## Imperfect data states, accessibility, and responsive storytelling

- **Loading:** reserve final panel dimensions to prevent reflow.
- **Empty:** distinguish no data, filters returned no results, restricted access, and not yet available.
- **Stale:** show last-updated timestamp (with timezone) when freshness matters.
- **Partial:** disclose incomplete coverage/periods explicitly.
- **Partial failure:** isolate failed visuals so surrounding context stays usable, preserving title + recovery action.
- **Accessibility:** keyboard-accessible controls, non-color selected states, no essential info solely in tooltips, accessible names for drill/nav controls, announce major filter/context changes politely where supported.
- **Responsive storytelling:** preserve the archetype's priority order on narrow screens; reflow or re-architect dense panels (e.g., ranked list/table instead of cramped chart) rather than shrinking everything.

## Dashboard review output

When critiquing an existing dashboard, report:
1. **Intended audience, archetype, and decision**
2. **Story currently told** (questions in actual visual reading order)
3. **Gaps** (e.g., status without trend, trend without drivers, urgent queue buried below overview, drivers without actionable detail)
4. **Redundancy** (duplicate visuals answering the same question)
5. **Interaction assessment** (filters, parameters, cross-filter/highlight, drill paths, missing reset/feedback)
6. **Recommended narrative & archetype**
7. **Visual inventory actions** (`keep`, `remove`, `combine`, `add`, `move`, `change interaction` — defer chart-type fixes to `analytics-chart-selection`).

## Further reading

[Power BI visual interactions](https://learn.microsoft.com/en-us/power-bi/create-reports/service-reports-visual-interactions), [drillthrough guidance](https://learn.microsoft.com/en-us/power-bi/guidance/report-drillthrough) and [Tableau parameter actions](https://help.tableau.com/current/pro/desktop/en-us/actions_parameters.htm) illustrate different interaction contracts.
