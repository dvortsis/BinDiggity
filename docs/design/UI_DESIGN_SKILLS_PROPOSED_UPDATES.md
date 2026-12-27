# Proposed Updates to Global UI-Design Skills (Project-Agnostic)

This document consolidates every **project-agnostic** rule gap uncovered across two rounds of real-world interface audits:

1. **Interactive polish criteria:** multi-line metric alignment and rounding parity, shell light/dark mode polarity, dual-scope progress clarity, hierarchical identifier shortening, tooltip content quality, active progress motion vs. static states, `≤ 100 ms` responsiveness under load, streaming sparkline stability, and `> 1`-line prose auditing.
2. **Prior UX/UI audit findings & verification lessons:** scoped drill-through count isolation, exception-first status suppression, overlay lifecycle ownership, async footer/terminal-state accuracy, error-layer attribution, read-only policy affordances, form field-order consistency, first-run toolbar suppression, docked-panel layout stability, focus-ring bounding-box fit, swatch vs. selection disambiguation, desktop DPI scaling chrome budgets, brand-artwork boundaries, and contrast/journey measurement guardrails.

All rules below are written generically so they can be merged directly into the shared skills library with **zero** product-, protocol-, or domain-specific assumptions.

---

## 1. Summary Matrix

| # | Proposed rule | Target skill | Target file | Source gap |
|---:|---|---|---|---|
| 1 | Hierarchical / dot-delimited identifier shortening & collision handling | `typography-ui` | `SKILL.md` | Polish #4 |
| 2 | Cross-surface number & rounding parity | `typography-ui` | `SKILL.md` | Polish #1 |
| 3 | Metric-cell baseline stability (optional sub-lines never shift primary figures) | `layout-grids` | `SKILL.md` | Polish #1 |
| 4 | Docked side-panel / inspector layout stability (`CLS ≤ 0.10`) | `layout-grids` | `SKILL.md` | Prior audit |
| 5 | Desktop OS DPI scaling (`125%–150%`) & short-height vertical chrome budgets | `responsive-layout` | `SKILL.md` | Prior audit |
| 6 | Focus-ring bounding-box fit (`fit-content`, accents outside focusable box) | `component-geometry` | `SKILL.md` | Prior audit |
| 7 | Preview-swatch vs. active-selection disambiguation | `component-geometry` | `SKILL.md` | Prior audit |
| 8 | Brand-artwork boundary inside data results | `iconography-ui` | `SKILL.md` | Prior audit |
| 9 | Active-progress motion vs. distinct static states & frame-cost checks | `motion-ui` | `SKILL.md` | Polish #6 |
| 10 | Real-time / streaming sparklines (cadence, smoothing, hysteresis, parity) | `analytics-chart-selection` | `SKILL.md` & `references/chart-selection-and-craft.md` | Polish #8 |
| 11 | Dual-scope progress disambiguation (batch vs. cumulative totals) | `analytics-chart-selection` | `references/chart-selection-and-craft.md` | Polish #3 |
| 12 | Scoped drill-through count isolation (global rail vs. local view) | `dashboard-storytelling` | `SKILL.md` | Prior audit |
| 13 | Exception-first status suppression (muted routine states) | `dashboard-storytelling` | `SKILL.md` | Prior audit |
| 14 | Shell-wide theme/mode polarity consistency | `application-interface-design` | `SKILL.md` | Polish #2 |
| 15 | Tooltip content-quality, keyboard access & viewport clamping audit | `application-interface-design` | `SKILL.md` & `references/workflows-and-patterns.md` | Polish #5 |
| 16 | Prose-to-visual compression (`> 1`-line text audit, 5 dispositions) | `application-interface-design` | `SKILL.md` | Polish Part 2 |
| 17 | Overlay lifecycle ownership (submenu Escape, route/tab/modal dismissal) | `application-interface-design` | `references/workflows-and-patterns.md` | Prior audit |
| 18 | Async status sync, terminal-state separation, error attribution & read-only policies | `application-interface-design` | `references/workflows-and-patterns.md` | Prior audit |
| 19 | Consequential form field-order consistency & first-run toolbar suppression | `application-interface-design` | `references/workflows-and-patterns.md` | Prior audit |
| 20 | Interaction latency budget (`≤ 100 ms` under load) & double-click idempotency | `application-interface-design` | `references/accessibility-and-resilience.md` | Polish #7 |
| 21 | Review failure modes & measurement/evidence guardrails | `design-review` | `SKILL.md` & `references/verification-and-failure-modes.md` | Both audits |

---

## 2. Drop-In Skill Additions

Each block below is phrased to slot directly into the named skill file without duplicating rules that already exist.

### 2.1 `typography-ui` (`SKILL.md`)

**Add under *Numerals, wrapping, and overflow recovery*:**

- **Hierarchical / dot-delimited identifier shortening:** In dense single-line rows, tables, and compact headers where wrapping breaks scan rhythm, never wrap multi-segment dotted identifiers (e.g., `com.example.analytics.reports`). Shorten leading segments progressively as width tightens while keeping the final distinguishing segment readable:
  1. Full identifier: `com.example.analytics.reports`
  2. Abbreviate oldest/prefix segments to initials: `c.e.analytics.reports`
  3. Abbreviate further segments if needed: `c.e.a.reports`
  4. Apply middle-ellipsis only if the final segment itself exceeds available width.
  - Always expose the full identifier in a keyboard-accessible tooltip (`hover` + `focus-visible`) and detail view.
  - Define an explicit collision rule: when two shortened identifiers in the same visible list render identically (e.g., `com.alpha.service.events` and `com.beta.service.events` both becoming `c.s.events`), keep the shortest differentiating prefix segment intact or append a concise disambiguator so no two distinct items appear identical.
  - Apply the same shortening helper everywhere that identifier class appears across the product.
- **Cross-surface number & rounding parity:** Use one shared formatting rule for comparable counts across sibling live surfaces (rows, column headers, summary strips, and status bars). If a row displays `+161.1K` while a footer shows `161,112`, either align both to the same rounding precision or document the intentional variant explicitly and expose the exact unrounded integer in a tooltip and detail view on every compact figure.

**Add to *Review checklist*:**

- Verify progressive prefix shortening + collision disambiguation on long dotted identifiers (with full value accessible), and cross-surface rounding parity between rows, totals, and status bars.

---

### 2.2 `layout-grids` (`SKILL.md`)

**Add under *Alignment, content width, and asymmetry*:**

- **Metric-cell baseline stability:** In tabular or repeated multi-column rows where some numeric cells carry an optional second line (delta like `+14`, trend tag, or secondary unit) and sibling cells do not, never vertically center the cell contents as a unit — vertical centering shifts the primary number upward whenever a sub-line appears. Anchor all primary numbers in the row to one shared top or first-baseline grid track, placing optional sub-lines in a dedicated secondary slot directly below.
- **Docked side-panel / inspector stability:** When toggling a persistent docked detail pane beside a multi-column grid or list, size the grid track and dock gutter intentionally so column count does not collapse unexpectedly when minimum item widths still fit. Record and restore the active record's ID and viewport offset across open/close transitions to keep cumulative layout shift minimal (target `CLS ≤ 0.10`, active-item shift `≤ 4 px`). Never animate grid-track widths.

**Add to *Review checklist*:**

- Verify primary numbers stay on a shared horizontal baseline regardless of whether sibling cells include optional sub-lines.
- Verify toggling a docked inspector preserves positional continuity (`CLS ≤ 0.10`).

---

### 2.3 `responsive-layout` (`SKILL.md`)

**Add under *Viewport sizing (`svh` / `dvh`) and height constraints*:**

- **Desktop OS DPI scaling (`125%–150%`) and short-height chrome budgets:** Test desktop-width, short-height effective CSS viewports produced by OS display scaling (e.g., `1500×840` at `150%` scaling on a `2250×1260` monitor, or `1280×720` laptops). When stacked persistent chrome (top bar, page header, tab strip, filter row, status footer) consumes more than ~`28–30%` of viewport height at `max-height: 900px`, tighten vertical chrome padding/heights proportionally while preserving readable text sizes and `≥ 24–32 px` interactive target bounds so meaningful working content remains immediately visible above the fold.

**Add to *Validation*:**

- Include scaled desktop short-height viewports (e.g., `150%` DPI scaling yielding `~840 px` effective height) and confirm stacked chrome leaves adequate room for primary content.

---

### 2.4 `component-geometry` (`SKILL.md`)

**Add under *Touch and pointer target bounds*:**

- **Focus-ring bounding-box fit:** Constrain programmatic and keyboard focus targets (such as focusable page headings `h1[tabindex="-1"]`, inline action labels, or flex children) to `inline-size: fit-content; max-inline-size: 100%; flex: 0 1 auto;` so `:focus-visible` outlines hug the meaningful text or control rather than stretching across hundreds of pixels of empty horizontal flex space. Keep purely decorative stripes or badges outside the focusable element box.

**Add under *Controls and shared geometry*:**

- **Preview-swatch vs. active-selection disambiguation:** When displaying theme/color/high-contrast preview swatches, render any strong intrinsic preview border inside an inset preview rectangle. Keep every unselected outer swatch frame uniform (e.g., `1px solid var(--border)`), reserving the bold accent outline and checkmark/indicator strictly for `[aria-checked="true"]` / `[aria-selected="true"]` so an unselected high-contrast sample never mimics the active choice.

**Add to *Review checklist*:**

- Verify `:focus-visible` rings hug text/control bounds without wrapping empty flex space, and verify unselected preview swatches cannot be mistaken for active selections.

---

### 2.5 `iconography-ui` (`SKILL.md`)

**Add under *Usage, discoverability, and accessibility*:**

- **Brand-artwork boundary in data results:** Never reuse brand logos, wordmarks, or mascot artwork as generic placeholders for items, attachments, or file types inside search results, data rows, job lists, or media tiles. Use consistent semantic type glyphs from the active icon family paired with concise uppercase type/extension labels where differentiation aids scanning. Reserve brand artwork strictly for shell identity, empty/onboarding states, and About views.

**Add to *Review checklist*:**

- Verify brand logos and mascots do not appear as repeated item/file-type placeholders inside results or task rows.

---

### 2.6 `motion-ui` (`SKILL.md`)

**Add under *Interruption, cancellation, and state feedback*:**

- **Active-progress motion vs. distinct static states:** Subtle continuous animation (such as a low-contrast shimmer or barber-pole sweep) is justified on progress bars **only while work is genuinely moving** (actively transferring bytes, ingesting records, or advancing a counter). All non-moving states must remain completely still and be visually distinct from one another without relying on color alone:
  - **Active / running:** subtle moving indicator + live numeric progress/rate.
  - **Paused:** static bar, distinct neutral/amber pattern or pause icon + `"Paused"` label.
  - **Stopped:** static bar, muted unfilled/partial track + stop marker + `"Stopped"` label.
  - **Stalled (supposed to run, zero progress):** static bar with warning indicator/icon + elapsed stall duration + `"Stalled"` label.
  - **Completed:** static solid bar (or quiet muted text row where routine completion needs no emphasis).
- **Animation performance verification:** Limit active progress motion strictly to GPU-composited properties (`transform`, `opacity`), stop animations cleanly when rows leave the viewport or transition out of active state, and measure frame timing/CPU overhead with many concurrent active rows to confirm the animation does not slow scrolling or input responsiveness. Under `prefers-reduced-motion: reduce`, render a static progress track with clear active status text and icon.

**Add to *Review checklist*:**

- Verify active-only progress motion stops immediately on pause/stop/stall/complete, non-moving states look distinct without color alone, reduced motion stays clear, and concurrent animated bars show negligible frame/CPU cost.

---

### 2.7 `analytics-chart-selection` (`SKILL.md` & `references/chart-selection-and-craft.md`)

**Add to `SKILL.md` (under *Renderer-neutral implementation handoff checklist*) and expand in `references/chart-selection-and-craft.md`:**

- **Real-time / streaming sparklines:** When plotting live throughput, rate, or utilization in a compact sparkline beside a numeric readout:
  - **Sampling interval:** use a fixed, documented sample cadence (avoid irregular arrival jitter producing false spikes).
  - **Smoothing vs. responsiveness:** pair mild smoothing (e.g., short moving window or EMA tuned to show steady trend) with immediate detection of genuine slowdowns, stalls, or drops to zero — never smooth away an outage for tens of seconds.
  - **Y-axis scale hysteresis:** avoid auto-scaling tightly on every tick (which makes steady traffic bounce vertically). Hold a stable ceiling with controlled step-up and delayed step-down (hysteresis) so small fluctuations remain calm.
  - **Steady redraw cadence:** update cleanly without full SVG remount flashes or shifting container width (`tabular-nums` on adjacent readout).
  - **Readout-to-line parity:** compute the displayed numeric value beside the sparkline from the same window/unit as the plotted endpoint (or explicitly label the window if different, e.g., `"10s avg"` beside a `"2 min"` line).
- **Dual-scope progress disambiguation:** Never place two unlabeled or ambiguously labeled percentages next to each other on one row (e.g., current-batch completion `49%` alongside cumulative/whole-record completion `81.5%`). Visually separate the two scopes, give each an unmistakable concise label (`Batch: 49%` vs. `Total: 81.5%`, or primary total bar + compact current-run indicator), and keep scope semantics consistent across every row (never omitting total progress on some rows without stating why it is unavailable).

---

### 2.8 `dashboard-storytelling` (`SKILL.md`)

**Add under *Core principles*:**

- **Scoped drill-through count isolation:** Drilling from a global view into a scoped subset (e.g., one sender, owner, tag, or project) must **never mutate global navigation or rail totals**. Keep global navigation counts bound to the global catalog scope, show scoped counts exclusively inside the opened view's header/tabs, hide redundant filter controls for the dimension already locked by page scope, and omit repeating that locked dimension on every child card/row.
- **Exception-first status suppression:** In operational lists and history views, do not attach loud colored status pills to every routine healthy/completed row (which drowns out failures and stalls). Render routine terminal success as calm muted text (or omit when redundant) and reserve semantic pills + icons strictly for active, waiting, paused, stalled, failed, or offline states.

**Add to *Quality check*:**

- Verify drill-through pages leave global navigation counts untouched and do not repeat the locked scope dimension on every child item; verify routine success rows do not drown out exceptions.

---

### 2.9 `application-interface-design` (`SKILL.md`, `references/workflows-and-patterns.md`, `references/accessibility-and-resilience.md`)

#### A. Add to `SKILL.md` (under *Semantic color, surface & theme discipline*)

- **Shell-wide theme/mode polarity consistency:** Contrast checks alone do not catch mode-polarity bugs — a dark footer bar sitting inside a light theme can pass `> 15:1` contrast while looking broken. Audit every persistent shell region independently in **every** supported theme and light/dark mode: top bar, navigation rail, main canvas, cards, **bottom status bar**, popovers, menus, dialogs, and sign-in/auth gates. Any intentionally inverted chrome region (e.g., a permanent dark header for brand identity) must be explicitly declared and justified in the product's design system; unannounced dark chrome in light mode (or bright flashes in dark mode) is a defect.

#### B. Add to `SKILL.md` (under *Universal content integrity & anti-AI-slop rules*)

- **Prose-to-visual compression (`> 1`-line text audit):** During design or review of operational interfaces, inspect every block of prose longer than roughly one line (help text, status descriptions, empty states, warnings, dialogs, settings explanations) and assign one explicit disposition:
  1. **Keep** — words are genuinely the clearest form (always keep destructive/data-loss warnings in plain words).
  2. **Shorten** — provide tighter, scannable wording without losing meaning.
  3. **Replace with compact visual** — swap repetitive sentence patterns for a clear icon, tag, number, progress bar, mini-table, or diagram (never swap clear words for cryptic icons users must guess).
  4. **Move to tooltip or expandable detail** — keep primary rows clean while preserving depth on demand.
  5. **Remove** — eliminate redundant narration that repeats adjacent headings, controls, or obvious state.

#### C. Add to `references/workflows-and-patterns.md` (new *Tooltips* subsection under *Overlays and keyboard mechanics*)

- **Tooltip content-quality & placement audit:** Verify every tooltip meets **both** interaction mechanics and content usefulness:
  - **Missing tooltips:** add concise tooltips on rounded/compact numbers (showing exact value), totals (showing component breakdown), shortened identifiers (showing full string), status badges/icons (explaining meaning), icon-only controls (naming action), and disabled controls (stating why disabled / what prerequisite unlocks them).
  - **Useless / redundant tooltips:** remove or enrich tooltips that merely echo a visible text label verbatim.
  - **Format & tone:** use plain language and short scannable rows (label → value) rather than paragraphs. Never use tooltips as the only location for essential instructions or warnings.
  - **Keyboard & geometry:** trigger on both pointer hover and `:focus-visible`, dismiss cleanly on `Escape` without stealing focus, remain hoverable when pointer moves over the tooltip, and clamp within viewport bounds so edges never clip.

#### D. Add to `references/workflows-and-patterns.md` (under *Overlays and keyboard mechanics*)

- **Overlay lifecycle ownership:** Manage floating action menus, context menus, and nested submenus through a single overlay owner keyed to `(route, activeView, originRecordId)`. Pressing `Escape` in a submenu must close cleanly without leaving parent menus frozen in the DOM; outside clicks, route/tab/view switches, opening a modal/confirmation dialog, or unmounting the origin item must synchronously dismiss the entire menu chain so stale popups never obscure subsequent screens or destructive dialogs.

#### E. Add to `references/workflows-and-patterns.md` (under *Consequential forms and recovery* & *Data-dense tables and lists*)

- **Async status synchronization:** Key transient footer/status-bar acknowledgements (e.g., `"Queued <item>"`) by task/job ID plus lifecycle revision so terminal transitions immediately replace stale in-progress text (e.g., `"Completed <item>"`) and clear on a bounded timer, never remaining stuck on `"Queued"` after completion.
- **Terminal-state separation:** Never group distinct terminal outcomes (such as `Completed` and `Cancelled`) under one heading with identical recovery buttons. Separate sections clearly and label actions accurately (e.g., `"Run again"` / `"Download again"` rather than `"Retry"` for user-cancelled jobs).
- **Error-layer attribution & technical disclosure:** Attribute failures strictly to the failing layer — never blame remote servers or network connections for local read, storage, or serialization errors. Replace raw parser/stack diagnostics with plain recovery copy plus a collapsed `"Technical details"` disclosure.
- **Read-only / system-managed policy affordances:** Never render editable toggles, delete buttons, or override actions on system-managed or read-only rules/policies. Clearly indicate read-only status (e.g., lock icon + `"Managed by system"`).
- **Consistent field order across peer consequential forms:** When stacked or adjacent forms perform similar high-impact actions (e.g., automatic vs. immediate deletion/retention), keep identical field order, column geometry, and units across both forms to prevent costly misentries.
- **First-run empty-state toolbar suppression:** When zero data sources or records exist on first run, suppress non-functional query, filter, sort, and facet toolbars (and rows of zeros) so the single primary setup action owns the viewport cleanly.

#### F. Add to `references/accessibility-and-resilience.md` (under *Proportional performance and perceived responsiveness*)

- **Interaction latency budget (`≤ 100 ms`) & load testing:** Target visible feedback (destination switch, active pressed state, menu/dialog/panel open, or layout-matched skeleton reserving final dimensions) within **`≤ 100 ms`** from input — measured both **idle** and **during realistic active background work** (e.g., live sync, indexing, or bulk imports). Record every surface exceeding `100 ms` with its idle vs. busy delta.
- **General double-click / double-activation idempotency:** Guard not only form submissions, but also navigation actions, menu openers, modal triggers, and row action buttons against rapid repeated clicks/Enters so double-clicking never queues duplicate jobs, toggles a panel immediately shut, or triggers duplicate mutations.

---

### 2.10 `design-review` (`SKILL.md` & `references/verification-and-failure-modes.md`)

#### A. Add to `SKILL.md` (under *Core review dimensions*)

- Check **shell-wide light/dark mode polarity** across every chrome region (top bar, rail, **bottom status bar**, overlays, auth gates).
- Check **metric-cell baseline alignment** and **cross-surface rounding parity** on live counts.
- Check **active-only progress motion** vs. distinct static states (`paused`, `stopped`, `stalled`, `completed`) and **streaming sparkline steadiness** (scale hysteresis, readout-to-line parity).
- Check **tooltip usefulness** (missing, label-echoing, verbose, keyboard/viewport safety) and run a **`> 1`-line prose audit** on dense screens.
- Check **interaction latency (`≤ 100 ms` idle and under background load)** and **double-click safety**.
- Check **overlay lifecycle** across submenu `Escape`, tab/view switches, route changes, and modal opening.

#### B. Add to `references/verification-and-failure-modes.md` (new rows in *Task-sensitive AI failure-mode catalog*)

| Failure mode | Observable symptom | User consequence | Concrete fix |
|---|---|---|---|
| **Partial-theme chrome leak** | Top or bottom status bar stays dark inside light mode (still passes WCAG contrast) | Looks unpolished or stuck between themes; blurs active surface hierarchy | Bind every persistent shell region to semantic theme polarity tokens (or explicitly document intentional inversion in the DS) |
| **Jittery metric baseline** | Row numbers jump vertically whenever an optional delta (`+14`) appears underneath | Breaks horizontal scanning across dense multi-column rows | Align primary values to a shared top/first-baseline track; reserve optional sub-lines below |
| **Conflicting dual-scope progress** | Batch `%` and cumulative `%` sit unlabelled side by side (`49%` vs. `81.5%`) | Appears contradictory and undermines trust in displayed progress | Label and visually separate batch vs. total progress scopes consistently on every row |
| **Orphaned / stuck overlay** | Context menu or submenu stays visible after `Escape`, navigation, or opening a modal | Blocks subsequent views and obscures destructive confirmations | Single overlay owner keyed to route/view/item; dismiss entire menu chain synchronously |
| **Redundant / missing tooltips** | Rounded numbers or disabled buttons have no tooltip; text buttons echo their own label | Users can't verify exact values or disabled reasons; hover noise adds clutter | Map each tooltip to context (exact value, breakdown, status meaning, action outcome, disabled reason) |
| **Stale async footer status** | Footer still reads `"Queued <item>"` after the job already shows finished | Forces manual cross-checking and erodes confidence in real-time feedback | Key footer acknowledgements by job ID + revision and update immediately on terminal state |
| **Unmeasured background lag** | Screen switches or menus stall past `100 ms` when background jobs run | Users double-click and accidentally trigger duplicate actions or close panels | Measure idle + busy latency; show feedback/skeleton within `100 ms`; guard repeated activation |

#### C. Add to `references/verification-and-failure-modes.md` (new subsection under *Minimum credible evidence mapping*)

- **Measurement & evidence guardrails:**
  1. **Composited contrast over gradients/blur:** Raw DOM `backgroundColor` often reports transparent (`rgba(0,0,0,0)`) or flat fallbacks over CSS gradients, glass, or `backdrop-filter`. Verify contrast via composited rendered pixel sampling in each affected theme and state.
  2. **Modal/scrim occlusion separation:** When an automated pixel/contrast scan runs while a modal, viewer, or command palette is open, exclude dimmed background-page nodes occluded behind the backdrop scrim (they generate false-positive `~1.5:1` failures) and measure foreground text **inside** the open overlay separately.
  3. **Estimated paths vs. executed tests:** Never record manually estimated click counts or static walkthrough notes as programmatically executed end-to-end journey tests. Label them explicitly as *estimated interaction paths* unless an automated/interactive test actually executes and asserts every step.

---

## 3. Keep Out of Global Skills (Product Design System Only)

To keep the global skills reusable across every repository, the following belong strictly in each project's own design system (not in global skills):

- Product brand names, mascots, taglines, and signature visual skins/palettes (e.g., retro/neon/glass border styles and corner radii).
- Domain-specific terminology, protocol names, or entity names (e.g., specific record types, server concepts, or archive formats).
- Exact screen layouts, copy strings, and product-specific column/row specs.

---

## 4. Rollout Checklist (When Ready to Apply)

- [ ] Review and approve which rows from Section 1 to merge into the global skills library.
- [ ] Apply edits to `.agents/skills/<skill>/...` (and mirror identically to `.claude/skills/<skill>/...` if the repo maintains both copies).
- [ ] Confirm zero project-specific terms were introduced into any edited skill file.
