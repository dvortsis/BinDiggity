---
name: "analytics-validation"
description: "Validates dashboards, charts, and quantitative infographics against authoritative source data and one another by independently calculating expected values, exercising filters and visual interactions, verifying downsampling and security boundaries, and reporting redacted expected-versus-actual outcomes."
compatibility: "Use for BI, analytics dashboards, data apps, and quantitative infographics. Requires access to the underlying source or semantic model for full reconciliation; unavailable source access still permits honest partial or visual-only review."
---

# Analytics Validation

Validate analytical products as testable systems, never as screenshots. A value is not correct because it "looks right."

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

## Core validation loop

For every important metric, visual, or quantitative infographic claim:
1. Identify the exact analytical state (global/local filters, selections, parameters, drill level, date range, timezone, role/security scope).
2. Calculate the expected value **independently** from the authoritative source/model (SQL, DAX, Python, direct API, or validated fixture — never reusing chart rendering logic).
3. Reproduce the exact same state in the interface.
4. Capture the displayed value and compare at the aligned grain, unit, and rounding rule (exact equality for counts/IDs/integers; explicit tolerance only for float/rate/display rounding).
5. Classify any mismatch layer before editing code (source/freshness, definition, grain, timezone, join fan-out, null handling, hidden filter, parameter, interaction, stale cache/request, rounding, rendering).
6. Repeat after meaningful interactions (filters, multi-filter intersections, cross-filter, cross-highlight, parameters, drill-down, drill-through, reset, reload).

## Key distinctions to enforce

- **Default baseline vs. unrestricted state:** validate the documented default launch state first (recording every active default filter/parameter/freshness timestamp); separately reconcile an unrestricted comparison query when checking whether defaults hide records.
- **Cross-filter vs. cross-highlight:** verify cross-filter restricts eligible population (e.g., `100` → `30`), while cross-highlight retains the full base population (`100`) with the selected subset (`30`) emphasized — and recomputes distinct entities from eligible keys and rates from subset denominators (e.g., `9/30 = 30.0%`, not `9/100`).
- **Highlight-only:** confirm only visual emphasis changes. Totals, scales, filtered rows and selection-independent targets must stay unchanged.
- **Downsampling & data reduction:** confirm KPIs/totals match the full authoritative population (not sampled marks), check extrema/gap survival, and verify material approximation is labeled.
- **Privacy & safe execution:** use synthetic/sanitized fixtures and authorized test roles; never bypass RLS/security controls or trigger destructive production mutations; redact PII, tokens, private filter values, and restricted records from logs, queries, and screenshots.

## Per-check outcomes and aggregate summary rule

Assign an outcome **per metric, interaction, or scenario**:
- **`Validated`** — expected and displayed reconcile within contract/tolerance under verified state.
- **`Partially validated`** — explicitly named subset verified; remaining checks listed.
- **`Blocked`** — authoritative source, definition, or access unavailable.
- **`Known discrepancy`** — observed mismatch remains (including explicitly accepted release exceptions; acceptance never converts a mismatch into `Validated`).

**Aggregate dashboard summary order:** (1) lead with material `Known discrepancy` items → (2) list `Blocked` critical checks → (3) report `Partially validated` coverage → (4) claim full `Validated` status **only** when every required check reconciles. Include noncritical exceptions and remaining untested scope as well. (Unavailable source access still allows an honest visual-only review in `design-review`.)

## Decision-triggered reference routing

Consult references and companions non-recursively — load only what the active decision requires; revisit an owner if new evidence or defects change the decision:

| Trigger | Read / Consult | Required result | Fallback when unavailable |
|---|---|---|---|
| Building metric contracts, validation matrices, chart/filter/highlight/drill/reset/edge/freshness/security/downsampling tests, golden cases, mismatch triage, or redacted reports | `references/validation-scenarios.md` | Reproducible expected-vs-actual matrix, triaged root cause, and redacted finding format | Apply the 6-step validation loop and per-check outcome rules inline above |
| Intended interaction specification is unclear | `dashboard-storytelling` | Confirmed interaction type & scope before asserting pass/fail | Mark interaction expectation `Blocked` until clarified |
| Reviewing visual craft alongside correctness | `design-review` | Separated visual findings vs. analytical outcomes | Keep numerical correctness strictly separate from visual polish |

## Sign-off checklist

Verify known metric contracts, reconciled default baseline (and unrestricted delta when relevant), reconciled critical visuals and same-metric consistency, working filters/multi-filters, verified click/cross-filter/cross-highlight (incl. non-additive rates), parameter updates, preserved drill context, clean reset with no hidden leftover state, honest empty/null/stale/downsampled states, safe redacted evidence, and explicit disclosure of every `Blocked` or `Known discrepancy` item.
