# Chart Selection Matrix, Analytical Craft, and Review Format

Load this reference when selecting or critiquing a specific visualization, designing axes/labels/legends/tooltips/annotations/formatting, planning data reduction/downsampling, or reviewing an existing chart.

This reference is **implementation-neutral** — it specifies analytical intent, visual encoding, and craft requirements independently of any charting library.

## Inferring analytical intent

### From raw data
1. Identify dimensions and measures.
2. Identify data types: categorical, ordinal, temporal, quantitative, geospatial, hierarchical.
3. Check cardinality, missing values, zeros, negatives, outliers, sparsity, and sample size.
4. Identify whether measures are totals, rates, percentages, ratios, medians, averages, distinct counts, targets, forecasts, or estimates.
5. Determine the likely analytical question (note ambiguity explicitly when provisional — never conflate provisional intent with authoritative metric calculation).
6. Choose the simplest chart that accurately answers that question.

### From an existing chart
1. Read the title, subtitle, axes, legend, labels, filters, reference lines, and annotations.
2. Inspect the fields mapped to position, length, area, line, size, and category.
3. Infer the intended question.
4. Check whether the current chart actually answers that question without distortion.
5. Check whether a simpler or more perceptually accurate form improves speed and accuracy.
6. Preserve the current chart if it already fits well — never change chart type merely for variety.

## Analytical task taxonomy

- **Current state / KPI:** What is the current value and how does it compare with a target or prior period?
- **Trend:** How has a measure changed across an ordered sequence, usually time?
- **Comparison / ranking:** Which categories are larger, smaller, highest, lowest, or materially different?
- **Composition / part-to-whole:** What contributes to a total, and how does composition change?
- **Relationship / correlation:** How do two quantitative measures vary together?
- **Distribution:** What is the shape, spread, concentration, or outlier structure?
- **Progress / threshold:** How far is a measure from a bounded target or threshold?
- **Conversion / process:** How does a cohort progress through ordered stages?
- **Status / sequence:** When or how often did states occur over a sequence?
- **Exact lookup:** What are the precise values for specific records or categories?
- **Exception detection:** Which observations materially deviate from expectations, targets, or peers?

## Complete chart-selection matrix

| Task | Preferred form | Use when / key rules | Avoid when |
|---|---|---|---|
| **Current state / KPI** | Headline value + context (+ optional sparkline or bounded progress bar) | Include explicit period/scope and one meaningful comparison basis. Never show a delta without naming its basis. | Using a progress bar for an unbounded metric with no defined target/limit; decorative gauges. |
| **Trend over time** | Line chart; area chart only when magnitude/cumulative weight matters; sparkline for compact secondary context | Prefer line over bars for continuous trajectory. Use bars for discrete period comparisons (e.g., monthly actual vs target, few annual totals). | Connecting unordered categories with a line; opaque overlapping areas. |
| **Category comparison / ranking** | Bar chart (horizontal for long names, many categories, or ranking; vertical for few short natural-order labels) | Sort by measure for rank questions; preserve natural order for ordinal categories. | Using a map when geography is not analytically important; rotating long labels instead of flipping horizontal. |
| **Part-to-whole** | Stacked bar (multi-category), percent stacked bar (different totals), stacked area (composition over ordered time), donut (very few parts, rough share at one point) | Prefer sorted bar chart when exact comparison between parts matters. | Multiple donuts side by side for cross-category comparison; high-cardinality slices. |
| **Relationship / correlation** | Scatter plot (optional point size for a 3rd quantitative measure when readable) | Never infer causation from correlation. | When time order is primary (use line chart or small multiples). |
| **Distribution** | Histogram (explicit consistent bins), box plot, strip/dot plot, density plot, or summary table | If the installed library lacks the exact form, use a carefully binned bar chart, custom underlying renderer, or summary table — never an unrelated chart. | Disguising arbitrary categories as a histogram/distribution. |
| **Progress / threshold** | Progress bar, segmented category bar, marker bar, or delta bar | Requires a meaningful bounded target, threshold, range, or variance baseline. | Unbounded metrics with no defined target/threshold. |
| **Funnel / ordered conversion** | Funnel chart | Stages must be sequential and represent a cohort progressing with meaningful conversion loss. Show stage values and conversion/drop-off context. | Unrelated categories masquerading as a funnel (use bar chart). |
| **Status across sequence** | Discrete status tracker / timeline strip | When state occurrence across ordered intervals matters more than exact magnitude. | Exact magnitude comparison. |
| **Mixed measures / actual + rate** | Combo chart (bar + line) | Only when both encodings answer one coherent question. Avoid dual y-axes by default; use a second axis only when units/scales differ and aligned small multiples cannot show the relationship more honestly. | Unrelated measures jammed together for space savings. |
| **Exact lookup** | Structured table | Users need exact values, many fields, record-level detail, or row scanning. | Replacing a table with a decorative chart. |
| **Exception detection** | Sorted deviations from a named threshold, highlighted breaches or a prioritized table | Include direction, duration and a path to records. | Hiding rare failures in averages or a Top N by volume. |

## Decisions the matrix cannot settle on its own

- **Trajectory or period total?** Plot daily latency at elapsed-time positions, leaving a gap for an outage. Compare quarterly shipment totals with discrete bars. Equally spaced categories misstate elapsed time for irregular dates.
- **Composition or rank?** Check for mutually exclusive parts and a meaningful whole. Label totals beside normalized shares. Overlapping cohorts, negative shares or an undefined denominator need another encoding. For a funnel distinguish 60 of 80 advancing from 60 of 100 entering.
- **Distribution or category?** Declare bin edges and inclusion rules, e.g. `[0,10)` then `[10,20)`. Keep bins identical across cohorts, count boundary values once and include the final maximum. With unequal widths use density so area encodes frequency.
- **Two axes?** First try aligned separate plots. Retain a second axis only if the combined view improves the decision. Identify both scales, units and series directly. Avoid aligning unrelated peaks through domain choices.
- **Small differences?** A shift from 20% to 25% is +5 pp or +25% relative. With a zero prior rate the relative change is undefined. Use the absolute change or mark the comparison unavailable.
- **Dual-scope progress?** Never place two unlabeled or ambiguously labeled percentages side by side on one row (e.g., current-batch `49%` next to cumulative `81.5%`). Visually separate the scopes, label numerator, denominator, scope, and reset semantics clearly (e.g., `Batch: 49%` vs. `Total: 81.5%`), keep scope semantics consistent across rows, and state explicitly when a total is unavailable rather than omitting it silently or manufacturing a percentage for an unbounded total.

## Chart hierarchy and internal order

Each chart should answer **one primary analytical question**:
1. Title (measure/question — or stable insight headline when known, e.g., `Readmission rate remains above target`).
2. Concise subtitle/context (date range, population, aggregation, comparison basis, important filter context, unequal-period notice if applicable).
3. Optional headline value or summary.
4. Plot area.
5. Source, definition, approximation/sampling note, or footnote when needed.

For changing filters, prefer `Readmission rate versus target` over a fixed claim. Recompute insight headlines and accessible summaries on every scope change, including empty states. Keep period and unit visible even if ticks disappear.

Place chart-specific controls near the chart they affect. Give primary charts more spatial weight than secondary ones; avoid equal-sized card walls when analytical importance differs.

## Restored analytical safeguards (core integrity rules)

1. **Qualified magnitude zero baseline:** Use a meaningful zero baseline whenever bar length or filled area encodes absolute magnitude. For ranges, intervals, differences, uncertainty bands, or another explicitly defined reference, use the analytically correct baseline and communicate the reference clearly. Never truncate magnitude encodings in a way that exaggerates differences.
2. **Unequal reporting periods:** Never compare periods of unequal duration (e.g., partial current month vs full prior month, 28-day vs 31-day window) without normalization (such as daily average/run rate) or an explicit visual/text disclosure.
3. **Polarity awareness ("up" is not inherently good):** Increasing error rates, churn, latency, cost, or readmissions are negative outcomes. Pair directional indicators (`+` / `−`, arrow) with explicit semantic meaning and text rather than assuming higher equals favorable.
4. **Color encodings (CVD-safe, no rainbow palettes):**
   - **Categorical:** limited distinct hues; keep the **same series identity/color** consistently across related charts in the same view/report.
   - **Sequential magnitude:** single-hue or perceptually ordered scale progressing logically from low to high.
   - **Diverging:** balanced two-hue scale around a meaningful midpoint (e.g., zero, target, average).
   - **Semantic status:** reserve success/warning/error colors strictly for true evaluative meaning.
   - Never rely on color alone — pair with direct labels, line styles, markers, patterns, or clear text legends for color-vision deficiency (CVD) safety.
5. **Accessible chart names, takeaways & structured equivalents:** Give every chart region an accessible name, a concise summary of the key takeaway, and an accessible structured data table or exact-value equivalent when users need precise figures.
6. **Contextual error & recovery states:** Preserve chart title and context on failure, explain what failed without displaying fake zeros, and provide a recovery action (e.g., retry or adjust filters).
7. **Contextual precision variants:** Share **one underlying metric contract** (value, unit, rounding logic, locale) across axis, headline, tooltip, and detail table, while permitting intentional display variants (e.g., compact axis ticks `$2M` vs exact tooltip/table `$2,143,820`) when documented and consistent inside each surface. Never mix `$2.1M`, `$2,100,000`, and `$2.10 million` side by side on the same comparison surface.

## Axes, ticks, gridlines, labels, legends, tooltips, and annotations

- **Quantitative axes:** Apply the qualified magnitude zero baseline rule above. For line/scatter charts, non-zero domains are legitimate when revealing meaningful variation without implying false magnitude; align domains across charts intended for direct side-by-side comparison.
- **Axis titles & units:** Show units (`$M`, `%`, `days`, `visits`) clearly without repeating information already unmistakable in the title.
- **Category labels:** Reduce tick density before shrinking text. Prefer horizontal bars over rotated labels. Use start/end-only ticks on dense ordered axes only when intermediate labels are unneeded.
- **Gridlines:** Sparse and subtle, solely to aid estimation; preserve zero or target reference lines when analytically meaningful.
- **Data labels:** Optional — use when exact values matter, marks are few, labeling eliminates a separate legend, or highlighting endpoints/targets/extrema/exceptions. Avoid overlapping labels or duplicating identical values across axis, label, and tooltip unnecessarily.
- **Legends & direct labels:** Prefer direct labeling for few series when uncluttered. Otherwise match legend order to visual/tooltip order, use plain-language labels (not raw database column names), and place legends along the natural reading path. Simplify charts requiring lengthy legend explanations. Use a scrollable legend only when the series really must coexist, and keep every item keyboard reachable.
- **Tooltip design:** Header (full category/date, especially when axis abbreviates), series/metric name, formatted value + unit, and comparison/delta/target/sample size when helpful. Use tabular numerals, consistent ordering, distinguish `%` change from percentage-point (`pp`) change, and never hide essential meaning *only* behind hover (touch and keyboard users need an alternative).
- **Number formatting:** Minimum precision needed for the decision (no false precision), consistent decimals for comparable values, locale-aware formatting, unambiguous compact notation, and explicit `%` vs `pp`.
- **Annotations & reference lines:** Mark material events, targets, thresholds, policy changes, outliers, and forecast boundaries sparingly. Explain **why** a change matters rather than restating the plotted number.

## Missing data

Never silently convert missing observations to `0`. Do not connect across nulls unless continuity is analytically justified — disclose interpolation/gap-bridging explicitly. Distinguish:
- true zero;
- missing / unobserved;
- not applicable;
- suppressed (privacy/small-cell);
- incomplete period.

## Streaming and frequently updated sparklines

When plotting live throughput, rate, or utilization in a compact sparkline beside a numeric readout:

- **Sampling vs. event time:** Use a fixed, documented sample cadence for regular-interval metrics. For irregular event streams, preserve truthful elapsed-time positions or use documented resampling — never fabricate observations across gaps or let arrival jitter create false spikes.
- **Smoothing vs. responsiveness:** Pair any mild smoothing (e.g., short moving window or EMA) with explicit disclosure and immediate detection of genuine slowdowns, stalls, gaps, or drops to zero — never smooth away an outage for tens of seconds.
- **Y-axis scale hysteresis:** Avoid tightly auto-scaling on every tick (which makes steady traffic bounce vertically). Hold a stable ceiling with controlled step-up and delayed step-down hysteresis so minor fluctuations remain calm without hiding real range changes.
- **Steady redraw cadence:** Update cleanly without full SVG remount flashes or shifting container width (`tabular-nums` on adjacent readouts).
- **Readout-to-line parity:** Compute the displayed numeric readout beside the sparkline from the same window, aggregation, and unit as the plotted endpoint — or label differing windows explicitly (e.g., `"10s avg"` beside a `"2 min"` line).

## Downsampling and data-reduction analytical eligibility

Before aggregating, sampling, or truncating large series for readability or performance:
- Define which analytical properties **must survive** reduction (e.g., short-lived peaks/extrema, SLA breaches, threshold crossings, true temporal gaps, rare exception categories).
- Never drop temporal gaps or silently blend missing periods into connected slopes.
- Separate **sampled/downsampled display** from **full-population calculations** (KPIs, totals, averages, and rates must reflect the authoritative population, not the downsampled points).
- Label any visual approximation or bucketing clearly when material, and preserve a path to exact unreduced inspection (drill/detail/table).

## Responsive chart behavior

Do not merely shrink a desktop chart until labels collide. At narrow widths consider: fewer ticks, shorter labels, legend relocation, direct labels, stacked summary content, a ranked list/table, or switching chart form. Intentional contained horizontal scrolling is acceptable for dense categorical charts when it preserves readable labels.

## Existing-chart review output

When reviewing an existing chart, structure feedback as:
- **Intended question:** what the chart appears to answer.
- **Current chart:** chart type and key encodings.
- **Assessment:** `Keep` | `Keep with formatting changes` | `Change chart type`.
- **Rationale:** analytical/perceptual reason (not aesthetic preference).
- **Recommended chart:** replacement and why (if changing).
- **Craft changes:** only relevant fixes to axes, baselines, sorting, labels, tooltip, legend, annotation, reference lines, encodings, or formatting.

## Further reading

[Tableau chart choice](https://help.tableau.com/current/pro/desktop/en-us/what_chart_example.htm) and [Power BI dashboard design](https://learn.microsoft.com/en-us/power-bi/create-reports/service-dashboards-design-tips) give additional examples.
