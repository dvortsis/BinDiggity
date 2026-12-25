# Tremor Implementation Adapter

Load this reference when implementing or updating visualizations with **Tremor Raw** (copy-paste components) or **`@tremor/react` v3** (npm package). Always verify the exact generation and prop contracts present in the target repository before editing.

## Verify installed Tremor generation and APIs

Tremor APIs differ materially across generations:
- **Tremor Raw (copy-paste):** components live in the repository (often `src/components/ui` or `src/components/tremor`), customized directly with Tailwind utilities and shared `chartUtils`. Docs: https://www.tremor.so/docs
- **`@tremor/react` v3 (npm package):** imported from `@tremor/react`; includes components whose docs live under `https://npm.tremor.so/docs/visualizations/...` (for example, ScatterChart and FunnelChart).

Before coding:
1. Inspect `package.json` and existing chart components/wrappers/formatters.
2. Verify exact component names, prop contracts, callback shapes, and Tailwind/daisyUI setup.
3. Reuse existing project chart wrappers, formatters, hooks, and color utilities.
4. Never copy examples from one Tremor generation into the other without adapting them.

## Mapping selected visualizations into Tremor

Do not choose the chart type here — implement what `analytics-chart-selection` specified. Common components (verify availability in installed generation):
- `LineChart`, `BarChart`, `AreaChart`, `DonutChart`, `ComboChart`, `ScatterChart`, `FunnelChart`
- Spark chart variants (`SparkLineChart`, `SparkBarChart`, `SparkAreaChart`)
- Bounded data bars (`ProgressBar`, `CategoryBar`, `MarkerBar`, `DeltaBar`)
- `Tracker` (discrete status across intervals)

If the selected chart (e.g., box plot, histogram with custom bins, density plot) is not supported natively in the installed Tremor version, **do not substitute an analytically incorrect chart** — build a carefully binned `BarChart`, use the underlying charting library (e.g., Recharts/Visx), or render an accessible table/summary approved by `analytics-chart-selection`.

## Data contract, transformation, and formatting

Before binding props, record the index/category key, stable series IDs and order, units, aggregation grain, sort and timezone, zero/null/negative semantics, actual vs estimate/forecast flags, comparison baseline, target/threshold and effective filter scope. Check for duplicate index keys before pivoting. Keep a raw date/key for sorting and selection alongside its localized display label.

- Keep stored numeric values numeric; apply display formatting separately (never pre-format numbers into strings before passing to chart data arrays).
- Transform source data once (memoize expensive derivations); do not mutate source data in place; do not sort chronological strings lexically when that breaks time order.
- Preserve meaning: never silently drop nulls or convert missing values to `0`; distinguish `0`, `null`, N/A, suppressed, and incomplete periods.
- Test with representative edge data: zeros, nulls, negatives, spikes, long labels, empty ranges, multiple series, and large values.
- Use one shared formatter utility (`Intl.NumberFormat` / date formatter) derived from the metric contract across axes, tooltips, KPIs, labels, and tables (permitting documented contextual precision variants such as compact axis ticks vs exact tooltip/table values).

## Axes, tooltips, and legends

Apply only props verified in the installed Tremor component. Common generation-dependent props include:
- Axes: `showXAxis`, `showYAxis`, `xAxisLabel`, `yAxisLabel`, `yAxisWidth`, `startEndOnly`, `tickGap`, `intervalType`, `minValue`, `maxValue`, `autoMinValue`, `allowDecimals`. Do not hide an axis merely for aesthetics if it removes interpretation context.
- Tooltips: verify whether `customTooltip` renders content and `tooltipCallback` reports inspection state. Keep transient hover separate from persisted selection. Keep tooltips concise, tabular-aligned, stable in series order, correctly formatted, and free of embedded business logic. Never place essential meaning exclusively behind hover.
- Legends: `showLegend`, `legendPosition`, `enableLegendSlider`. Enable legend sliders only when many series genuinely require them.

## Interaction events: cross-filter vs. cross-highlight vs. highlight-only

Tremor does **not** supply an automatic BI semantic interaction engine. Map `onValueChange` (or the installed component's equivalent callback) into explicit, normalized analytical state with **three distinct data paths**:

### 1. Cross-filter (eligible population changes)
- Capture source mark selection and normalize it into an explicit filter predicate (e.g., `{ region: "West" }`).
- Recompute target queries/data transformations using **only matching records**.
- Show the active filter visibly with a clear deselect/reset control.
- Clear or revalidate dependent selections when upstream global filters change so stale impossible states cannot persist.

### 2. Cross-highlight (base population preserved)
- Keep the **full eligible base population** intact in target charts (`totalSeries` / `baseRows`).
- Compute the **matching highlighted subset separately** (`highlightedSeries` / `selectedRows`) under the same base filters plus the active selection.
- **Non-additive metrics:** for rates, percentages or weighted averages, recompute the subset numerator and denominator independently — never divide or subtract naive rounded aggregates or treat a subset rate as an additive slice of the whole.
- Render both the full context (muted/baseline encoding) and the highlighted subset (focal encoding) with explicit tooltip values showing both subset and total context (plus non-color differentiation).

### 3. Highlight-only (visual emphasis only)
- Keep all analytical data arrays untouched.
- Toggle visual emphasis (opacity, stroke weight, active ring/outline) strictly on matching marks or legend series.
- Do not change totals, axis domains, or underlying calculations.

### Event and query example

Inspect an actual selection, clear event and legend click in the installed component. Map them to stable keys or an explicit clear action. A series ID and a category ID can describe different dimensions. Ignore unrecognized payloads. Provide equivalent keyboard controls or a selectable detail table feeding the same state handler.

Illustrative adapter logic for a single region, independent of the installed callback signature:

```ts
const base = rows.filter(matchesScope) // authorized rows + global and local filters
const subset = regionId == null ? base : base.filter(row => row.regionId === regionId)
const series = aggregateByPeriod(mode === "filter" ? subset : base)
const overlay = mode === "highlight" && regionId != null
  ? aggregateByPeriod(subset) : null
```

For remote sources apply predicates before server aggregation. Never filter a page of records to estimate the population. Join overlay to base by period key, retain base-only periods and distinguish empty selections from zero conversions. Compare rates as separate marks on a common domain. Stacking a 30% subset rate on a 20% overall rate would imply a fictitious 50%. Count distinct IDs afresh within each set. Clear selection without losing unrelated filters and invalidate impossible keys after scope changes.

Keep selected state outside transient tooltip renderers. Route only to named targets and avoid circular updates. Include all effective inputs in query and memoization keys. Commit paired results only for the same scope and request revision.

## Performance and rendering stability

Profile dense views during resize and selection. Keep deterministic series order, stable React keys derived from data IDs and fixed identity-to-token mappings when a series disappears. Debounce expensive queries while reflecting input immediately. Prefer pagination or virtualization for exact rows. For dense lines, split at gaps, retain first, last, minimum, maximum and required crossings per bucket in time order, then compare against unreduced data. Fall back to detail if reduction cannot preserve the decision.

## Downsampling and data-reduction preservation

When aggregating, sampling, or virtualizing large mark counts:
- Preserve extrema (peaks/troughs), threshold crossings, and **true temporal gaps** (`null` breaks) rather than naive uniform thinning that erases spikes.
- Keep KPI cards, summary totals, and rates computed from the **full authoritative population**, never from the visually downsampled array.
- Label any visual approximation or bucketing clearly and offer a drill/table path for exact inspection.

## Chart containers, themes, colors, and motion

- Use project semantic tokens and `component-geometry` radii (e.g., for daisyUI/Tailwind, a restrained container such as `<section className="card rounded-xl border border-base-300 bg-base-100 shadow-sm"><div className="card-body">...</div></section>` — adapting to the product's established card convention without wrapping every tiny metric separately).
- Do not define a custom chart palette here — reuse centralized `chartUtils` / project tokens so the same series retains the same visual encoding across related charts. Verify Tremor color prop compatibility (named Tailwind palette vs CSS custom property) in every supported theme.
- Honor `motion-ui`: override `showAnimation` / `animationDuration` defaults when they conflict with project timing or `prefers-reduced-motion`, and avoid reanimating the whole dashboard on minor filter changes.

## Responsive, loading, states, and accessibility

- Provide explicit responsive heights, fewer ticks / relocated legends at narrow widths, alternate ranked list/table when clearer, or contained horizontal scrolling for dense categorical charts — never shrink text below readability.
- Reserve final chart dimensions during loading to prevent layout shift.
- Implement distinct states: `loading`, `no data`, `no filter matches`, `error` (preserve title + recovery action), `partial coverage`, `stale data`, and `unavailable comparison` (never display `0%` when no prior period exists).
- Accessibility: labelled chart region, concise key-takeaway summary, accessible exact-value table/equivalent, keyboard-operable controls, non-color differentiation, and explicit selected-state text.

## Validation hooks and privacy caution

Make charts testable by `analytics-validation`:
- Separate pure calculation functions, filter/highlight state transforms, formatters, and chart rendering so each layer can be unit-tested.
- Expose stable `data-testid` or semantic selectors on KPI values and chart containers, and keep filter/parameter/selection state explicit.
- Guard async fetches with request IDs or `AbortController` so stale responses cannot overwrite newer filter/selection states, and avoid displaying previous values as current during loading.
- **Privacy/redaction caution:** only expose sanitized, non-sensitive analytical context in dev/test attributes or diagnostic logs — never leak raw user identifiers, row-level security tokens, or restricted record payloads into the DOM or console.

## Generation-labeled references

- Tremor Raw / current docs: https://www.tremor.so/docs
- Tremor visualizations: https://www.tremor.so/docs/visualizations
- Tremor Bar / Line / Area / Donut / Combo: https://www.tremor.so/docs/visualizations/bar-chart, https://www.tremor.so/docs/visualizations/line-chart, https://www.tremor.so/docs/visualizations/area-chart, https://www.tremor.so/docs/visualizations/donut-chart, https://www.tremor.so/docs/visualizations/combo-chart
- Tremor `chartUtils`: https://www.tremor.so/docs/utilities/chartUtils
- `@tremor/react` (npm/v3) Scatter Chart: https://npm.tremor.so/docs/visualizations/scatter-chart
- `@tremor/react` (npm/v3) Funnel Chart: https://npm.tremor.so/docs/visualizations/funnel-chart
