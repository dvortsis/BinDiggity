# Analytical Validation Scenarios, Procedures, and Reporting

Load this reference when building metric contracts, creating validation matrices, reconciling charts/KPIs/tables, testing filters/cross-filter/cross-highlight/parameters/drills/resets/downsampling, automating checks, triaging mismatches, or writing validation reports.

## Validation hierarchy

Validate in strict order — a later layer cannot compensate for an earlier failure:
1. Source/model correctness
2. Metric/calculation correctness
3. Filter-context correctness
4. Visual rendering correctness
5. Cross-visual consistency
6. Interaction correctness
7. Reset/state persistence correctness
8. Edge-case, freshness, security, and data-reduction behavior

## Establish the source of truth

Identify the authoritative source per metric (database query, warehouse table, semantic model, dbt model, governed metric layer, API response, trusted export, or validated fixture). Record: source name, table/model, grain, measure definition, aggregation, filters, timezone, date logic, null treatment, duplicate handling, distinct-count logic, currency/unit conversions, row-level security/access scope, and freshness timestamp. If the authoritative definition is ambiguous, **validation of that metric is `Blocked`** until resolved.

## Metric contract fields

Record for every important metric: Metric name, Business definition, Numerator, Denominator, Aggregation, Grain, Date field, Date window, Comparison period, Filter exclusions, Null handling, Distinctness rule, Rounding/display precision, Expected unit, and Source/model.

Common conflations to catch: row count vs distinct entity count; simple row average vs weighted average; `%` vs percentage-point (`pp`) change; period total vs rolling total; calendar vs fiscal month; event date vs posting date; current snapshot vs cumulative history.

## Validation matrix

| ID | Visual / metric | Analytical state | Source calculation | Expected | Displayed | Tolerance | Outcome | Evidence (redacted) |
|---|---|---|---|---:|---:|---:|---|---|
| H1 | Conversion rate | West highlighted, all eligible | 20/100 base, 9/30 West | 20%, 30% | 20%, 9% | Exact | Known discrepancy | Synthetic fixture, selection H1 |

Write cases before acting. Save a sanitized query or reproducible formula, source snapshot/version and observation time. For H1 the subset uses the wrong denominator. The difference is −21 pp (−70% relative to expected). A zero expected value makes relative error undefined.

Always record full context affecting the result: global filters, local filters, visual selection, parameter values, drill level, user/security role, date range, and page/view.

## Independent expected values, grain, and tolerances

- Compute expectations directly from the authoritative source (SQL, DAX, Python/Pandas, direct API call, or deterministic fixture calculation) — **never** by reusing the chart's rendering/transformation logic.
- Align grain, filters, time boundaries/timezone, inclusion/exclusion rules, units, and rounding before declaring a mismatch.
- Use **exact equality** for counts, integer totals, IDs, and categorical membership.
- Use explicit tolerances only for floating-point math, rates, currency conversions, or documented display rounding; separate **calculation tolerance** from **display rounding** (e.g., `0.123456` → `12.35%` matches a 2-decimal contract). Never widen tolerances to hide real bugs.

## Default baseline vs. unrestricted comparison state

Clearly distinguish two separate control states:
- **Default baseline state:** reset the dashboard to its documented launch defaults (recording every active default filter, date window, parameter default, and freshness timestamp). Validate KPIs, primary charts, and supporting tables against source under those exact defaults.
- **Unrestricted comparison state:** when verifying whether default filters unintentionally hide records or distort totals, separately run an unrestricted (no-default-filter) query within the authorized security scope and reconcile the delta between default baseline and unrestricted total.

If the baseline fails, keep the failure visible. Continue independent diagnostics, but mark dependent checks blocked where the expected state cannot be established. For monthly local-time totals, convert timestamps before grouping and use a half-open interval from local month start to next month start. Probe both sides of the cut, including a daylight-saving transition where applicable.

## Validating charts against source data

- **Aggregated charts:** sample first, middle, last, largest, smallest, zero, null/missing, and unusual outlier marks. Reconstruct each mark's exact filter context in source and compare rendered geometry, axis/label formatting, and tooltip value.
- **Time series:** check chronological ordering, boundary dates, incomplete current period, missing dates, timezone/date truncation (e.g., UTC vs local), rolling windows, forecast vs actual boundaries, and period-over-period comparisons.
- **Stacked / part-to-whole:** validate segment values, total, segment sum vs total, percentage denominator, hidden/suppressed categories, and `"Other"` bucket logic.
- **Rates and percentages:** validate numerator and denominator separately before checking the ratio.
- **Distinct counts:** check join duplication and grain explicitly — fan-out bugs often surface only under joins or filters.

## Cross-visual consistency

Reconcile identical metrics under identical context across: KPI total vs chart total, chart total vs table total, same metric across pages, same time period across visuals, same segment across chart types, tooltip vs data label, selected subset vs downstream total, and summary card vs detail records. Document intentional differences (different date field, denominator, Top N, hidden category, aggregation, security scope, visual-level filter, comparison basis). Unexplained differences are defects.

## Filter and interaction validation

### Filter controls
Record baseline → apply single representative value → verify intended targets AND confirm non-target visuals stay unchanged for local filters → test multi-select, select-all/clear, realistic **combined multi-filter** intersections, zero-result state, and reset/default.

### Click / select actions
Using the `dashboard-storytelling` interaction map, record source visual, emitted field/value, intended targets, intended action (`cross-filter`, `cross-highlight`, `highlight-only`, `parameter change`, `drill-down`, `drill-through`, `detail update`, `navigation`, `external destination`, `none`), calculate expected targets independently, interact, check affected AND unaffected visuals, clear selection, and confirm restoration.

### Cross-filter validation
- Targets reflect **only** matching records and compose cleanly with existing global/local filters.
- Excluded categories vanish/empty as designed; tooltips and tables reconcile to filtered subset.
- Test many matches, single entity, and zero matches when possible.
- Clearing restores prior state.

### Cross-highlight validation (including deterministic regression case)
- **Full context remains intact** where intended; selected subset is visually distinguishable (not color alone).
- **Mandatory deterministic test case (additive):** Given a base population total of `100` where the selected segment accounts for `30`:
  - **Cross-filter** must show `30` (context restricted to matching records).
  - **Cross-highlight** must retain base total `100` with `30` emphasized.
- **Mandatory non-additive rate test case:** Given base `100` records with `20` conversions (`20.0%` rate) and selected segment of `30` records with `9` conversions (`30.0%` rate): cross-highlight must keep base `20.0%` (`20/100`) intact and display the subset rate as `30.0%` (`9/30`) — never `9/100` (`9.0%`) unless explicitly labeled as contribution-to-total rate.

### Highlight-only, distinct counts and navigation

- Highlight-only leaves the domain, rows, totals and other analytical state unchanged. Check keyboard selection, visible emphasis and clearing. During cross-highlight, an empty subset leaves the base visible and its subset rate undefined.
- If A contains IDs {1,2} and B contains {2,3}, the distinct parent is 3, each child is 2 and the union stays 3. Repeating a joined row must leave these counts unchanged. Recompute from eligible keys at each grain.
- For a detail panel verify the active entity, including a change of selection while a request is pending. For navigation inspect the intended destination, inherited scope and return state. Check external targets without performing unapproved actions.

### Parameters and metric switches
Enumerate allowed values → compute expected results for representative states → verify **titles, labels, units, axes, tooltips, and precision update with the active metric** → check filter preservation/reset and unsupported combinations.

### Drill-down and drill-through
- **Drill-down:** validate parent total, drill one branch, calculate children independently, reconcile sum where additive (do **not** force child sum == parent for non-additive distinct counts/ratios), verify breadcrumbs/level, drill back up and confirm restoration.
- **Drill-through:** capture selected context, navigate, confirm destination inherits intended context (and does not leak unintended filters), reconcile destination KPIs/rows, navigate back and verify source state restored.

### Reset, persistence, and hidden/implicit state
Test deselection, Reset Filters, page navigation, browser reload, back/forward, and bookmarks/saved state. Reset must return to documented baseline with **no hidden leftover state**. Actively inspect for visual-level filters, page-level filters, global filters, hidden slicers, URL/query params, default parameters, cached selections, security filters, hidden exclusions, Top N cutoffs, `"Other"` buckets, and default date windows.

## Edge, freshness, security, and downsampling validation

- **Empty, null & edge states:** zero matches, all nulls, true zero, negatives, single record, single category, duplicates, boundary/future dates, incomplete period, huge values, long labels, suppressed values, stale data. Never silently convert `null` → `0`, unavailable comparison → `0%`, missing period → connected line, or failed query → valid-looking number.
- **Freshness:** compare displayed last-updated timestamp (and timezone) against authoritative refresh time; verify the expected partition actually arrived and partial refreshes are labeled. Compare the same snapshot before attributing a difference to calculation logic.
- **Security context:** test authorized synthetic/test roles only (never bypass RLS/security controls); calculate separate expected totals for each role and confirm inaccessible rows never affect totals, drill-through/detail views do not leak restricted rows, and caches do not cross user contexts.
- **Downsampling & data reduction:** when visual marks are aggregated, sampled, or virtualized:
  - Verify KPI/summary totals reconcile to the **full authoritative population**, not downsampled points.
  - Check whether key extrema/peaks, threshold breaches, and temporal gaps survived reduction.
  - Confirm material approximation is clearly labeled and exact inspection path reconciles.

## Browser automation, Tremor/React checks, test layers, and golden cases

- **Browser/UI automation:** open → wait stable → reset baseline → capture displayed values → perform one explicit action → wait settled → capture actual → compare against independent expectations → reset → log. Use semantic selectors/test IDs, never fragile coordinates or screenshot-only checks.
- **Framework/React checks:** verify callback payloads, target-only propagation, pre-render data transformation, tooltip-to-data parity, memoization not pinning stale filters, async race guards (`AbortController`/request token), and loading states not flashing stale figures as current.
- **Automated test layers:**
  - *Unit tests:* metric formulas, formatters, date windows, filter predicates, parameter transforms.
  - *Data/query tests:* grain, uniqueness, null constraints, accepted values, relationship integrity, known aggregate fixtures.
  - *Component tests:* active filter/selection state, labels/units, emitted interactions.
  - *End-to-end tests:* representative filter/cross-filter/cross-highlight/parameter/drill/reset journeys.
- **Golden cases:** maintain deterministic fixtures for baseline/default, common segment, edge segment, date boundary, empty result, distinct-count-sensitive join, multi-filter intersection, and click-action (cross-filter vs cross-highlight).

Separate calculation, state transformation, display formatting and rendering in tests. Exercise broad row coverage at the query layer and representative journeys in the browser. For a race test, select A then B, deliver B first and A last, then verify labels, figures, pending state and errors still belong to B. Repeat with reset while A is pending.

## Mismatch triage layers

Classify before editing code: (1) source data/freshness, (2) metric definition, (3) aggregation/grain, (4) date/timezone, (5) join duplication, (6) null handling, (7) hidden filter, (8) parameter state, (9) interaction state, (10) stale frontend request/cache, (11) display rounding only, (12) actual rendering defect.

## Per-check outcomes, aggregate summary, severity, and redacted reporting

### Per-check outcomes
- **`Validated`** — expected and displayed reconcile within defined tolerance/contract under verified state.
- **`Partially validated`** — defined subset verified; remaining checks explicitly listed.
- **`Blocked`** — required authoritative source/definition/access unavailable.
- **`Known discrepancy`** — observed mismatch remains (including explicitly accepted release exceptions — acceptance never converts a mismatch into `Validated`).

### Aggregate dashboard summary rule
1. Lead with any material **`Known discrepancy`** (showing accepted exceptions explicitly).
2. Next report **`Blocked`** critical checks.
3. Then report **`Partially validated`** coverage.
4. Claim overall **`Validated`** only when every required check reconciles.

### Redacted report fields (per material/failed finding)
`State (redacted)` · `Expected` · `Actual` · `Difference (abs/rel)` · `Source calculation (sanitized)` · `Likely layer` · `Evidence (redacted screenshots/logs — no real PII, secrets, or restricted rows)` · `Outcome` · `Recommended fix`.

### Severity
- **Blocking:** materially incorrect data, security leak, or interaction yielding misleading analytical results.
- **Important:** inconsistent values, broken filter scope, stale state, wrong drill context, or significant rounding/unit defect.
- **Polish:** minor presentation discrepancy that does not alter interpretation.

### Sign-off criteria
Full analytical sign-off requires: known metric definitions, reconciled baseline, reconciled critical charts, same-metric cross-visual reconciliation, working global/local filters, verified click/cross-filter/cross-highlight actions, correct parameter switches, preserved drill context, clean reset, honest empty/null/stale/downsampled states, and reconciliation of **every required check**. Report remaining discrepancies, blocks and partial coverage even when noncritical. A release exception is a separate decision and cannot confer full validation. (Unavailable source access still permits an honest *visual-only* review via `design-review`.)

## Authoritative references
- Power BI visual interactions: https://learn.microsoft.com/en-us/power-bi/create-reports/service-reports-visual-interactions
- Power BI filters: https://learn.microsoft.com/en-us/power-bi/create-reports/power-bi-report-add-filter
- Power BI DAX query view: https://learn.microsoft.com/en-us/power-bi/transform-model/dax-query-view
- Tableau filter actions: https://help.tableau.com/current/pro/desktop/en-us/actions_filter.htm
- Tableau dashboard actions: https://help.tableau.com/current/pro/desktop/en-us/actions_dashboards.htm
- Tableau View Underlying Data: https://help.tableau.com/current/pro/desktop/en-us/inspectdata_viewdata.htm
