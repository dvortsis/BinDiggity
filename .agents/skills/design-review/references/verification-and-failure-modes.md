# Verification Evidence, Positive Craft Questions, and AI Failure-Mode Catalog

Load this reference when conducting a substantive UI review, verifying a completed screen/product implementation, or compiling a prioritized critique report.

## Evidence statuses, methods, and minimum credibility

Report each applicable check using one of four statuses:

- **`Verified`** — directly supported by sufficient evidence for that claim.
- **`Failed`** — a concrete defect was observed.
- **`Unverified`** — required evidence could not be obtained (tool, environment, data, or authorization unavailable).
- **`Inapplicable`** — the requirement does not apply to this task/screen (give a brief reason when material).

Pair every status with its **evidence method**: `Source/spec inspection`, `Rendered visual observation`, `Interactive runtime exercise`, `Automated test`, `Manual accessibility assessment`, or `Independent source-data reconciliation`.

### Minimum credible evidence mapping

| Claim | Minimum credible evidence | Insufficient substitute |
|---|---|---|
| A CSS rule, token, label, or semantic attribute exists | Source/spec inspection | Assumption from framework defaults |
| Visual balance, hierarchy, clipping, and composition-to-render match | Rendered visual observation (target widths & supported themes) | Reading JSX/CSS alone |
| Text, focus or essential boundary contrast | Measured composited foreground/background pair over actual effective backgrounds (incl. gradients, glass, `backdrop-filter`) in the affected theme and state | Token name, raw transparent `backgroundColor`, or visual estimate |
| Primary workflow completes end-to-end | Interactive runtime exercise or applicable behavioral test | Static button existence |
| Keyboard operation, focus order, focus visibility, restoration | Keyboard exercise or applicable interaction test | `aria-*` / `tabIndex` present in source |
| Screen-reader usability and announcements | Assistive-technology assessment | Automated a11y scanner alone |
| Chart, KPI, or filtered metric accuracy | Independent source-data reconciliation under matching state | Visual plausibility or screenshot |
| Observed defect is resolved | Reinspection at the affected dimensions, states, and interaction path | Editing code without re-checking |

A passing narrow claim cannot establish a broader one. For example, a screenshot can verify a visible recovery button while retry behavior and the announcement remain `Unverified`. Record the missing method or why a check is inapplicable. A defect is `Failed` even if its existence is well documented.

#### Measurement & evidence guardrails

1. **Composited contrast over gradients/blur:** Raw DOM `backgroundColor` often reports `rgba(0,0,0,0)` or flat fallbacks over CSS gradients, glass, or `backdrop-filter`. Verify contrast via composited rendered pixel sampling in each affected theme and state.
2. **Modal/scrim occlusion separation:** When an automated pixel/contrast scan runs while a modal, viewer, or command palette is open, exclude genuinely occluded inactive background nodes behind the backdrop scrim (which generate false-positive contrast failures), verify active foreground text inside the overlay separately, and still verify the underlying page in its normal active state.
3. **Estimated paths vs. executed tests:** Clearly qualify manually estimated click counts or static walkthrough notes as *estimated interaction paths* (an evidence qualification, not a new verification status) unless an automated or interactive test actually executes and asserts every step.
4. **Latency, stability & async claims:** Require recorded idle/busy timing measurements for feedback latency, like-for-like before/after anchor comparisons for docked-inspector stability, and exercised stale, reordered, cancelled, failed, and completed states for async status synchronization.

For analytical work, report each metric and interaction separately. An independently observed mismatch is `Failed` for accuracy and `Known discrepancy` analytically. Missing authoritative data leaves accuracy `Unverified` and reconciliation `Blocked`. Lead with material discrepancies, then critical blocks, partial coverage and all remaining exceptions. Reserve `Validated` for complete reconciliation of every required check. Visual approval cannot change numerical status.

## Five verification modes (side-effect and privacy boundaries)

Match execution strictly to scope and authorization:

1. **`Design-only`:** Inspect mockups, specs, wireframes, or composition hypotheses; list required runtime checks as `Unverified` for implementation.
2. **`Static review`:** Inspect source code, tokens, markup, tests, and schemas without launching or modifying runtime state.
3. **`Local/isolated implementation`:** Render and exercise against local dev servers, synthetic fixtures, or isolated sandboxes.
4. **`Authorized runtime workflow`:** Exercise explicitly permitted flows using approved accounts/test data.
5. **`Restricted production observation`:** Read-only visual/layout observation only; **never** trigger destructive, financial, messaging, purchasing, or irreversible mutations.

Privacy and redaction:
- Prefer synthetic or sanitized fixtures in screenshots, logs, queries, and reports.
- Redact sensitive user identifiers, tokens, private filter values, and restricted row data from evidence outputs.
- Never bypass row-level security, permissions, or access controls to validate behavior.

## Independent rendered observation + five positive craft questions

To defeat confirmation bias during `Composition-to-Render Comparison`, **first** describe the rendered screen purely from what appears on screen (ignoring your original design intent):
1. What visually dominates the opening viewport?
2. What action appears primary?
3. What is the apparent reading order?
4. What competes for attention or looks noisy/redundant?

**Then** compare those observations against the intended task and composition hypothesis, and answer:
1. Can the intended user immediately identify the primary task from the actual composition?
2. Does the first viewport prioritize the information needed to act on it?
3. Does the visual treatment fit the product's character (and established system, when present)?
4. Is every major region justified by meaningful information or interaction?
5. Would this exact layout still look right if swapped with unrelated data from another app? *(Flag generic boilerplate when domain-specific structure would serve users better; standardized patterns remain fine for genuinely standardized workflows.)*

Record the observation before opening the design rationale. Example at a narrow width — “The monthly total fills the first screen. Export is the strongest button. The first open incident appears after scrolling.” Compare that record to a triage task. Move urgent rows and their action ahead of historical totals, then retest with long names, active filters and a short viewport if fixes are authorized.

## Task-sensitive AI failure-mode catalog

| Failure mode | Observable symptom | User consequence | Concrete fix |
|---|---|---|---|
| **Marketing hero in operational workspace** | Large banner/tagline/gradient above a work queue or tool | Pushes primary work below the fold; wastes screen space | Remove hero; open with task heading, primary action, and active queue/workspace |
| **Dashboard replacing a task queue** | Charts and KPI tiles dominate when users need to triage individual items | Slows scanning and hides urgent work | Put prioritized queue/list first; fold aggregate counts into concise tabs or metadata |
| **Badge / pill / tinted-icon-box clutter** | Repeated 3-column icon-in-tinted-box cards, eyebrow labels, decorative pills everywhere | Visual noise flattens real hierarchy and status urgency | Remove decorative badges/boxes; reserve status pills strictly for actionable or meaningful state |
| **Card-itis (box soup)** | Every section, sub-section, and list item wrapped in a bordered card | Heavy chrome, nested double/triple borders, cramped inner width | Replace unnecessary wrappers with whitespace (`layout-spacing`), subtle dividers, or single outer surface |
| **Low-contrast muted hierarchy** | Supporting text, captions, or timestamps faded below readable contrast | Unreadable on bright/low-quality displays; fails WCAG AA | Use compliant muted foreground token (`≥4.5:1` normal text, `≥3:1` large/UI) and use size/weight/space for hierarchy |
| **Disconnected excessive whitespace** | Huge gaps between tightly related labels/inputs or controls/actions | Breaks Gestalt proximity; forces excessive scrolling | Tighten component/group spacing per `layout-spacing`; reserve large gaps for major section breaks |
| **Fabricated KPIs / mock activity / decorative charts** | Invented `+12.5%` trends, placeholder users (`John Doe`, `Acme Corp`), fake sparklines | Erodes user trust and masks missing data contracts | Use real data, explicitly labeled synthetic fixtures, or honest empty/unavailable states |
| **Dead prominent controls** | Visible primary buttons, filters, or menus that do nothing or log stubs | Breaks task completion and destroys trust | Wire real behavior, clearly disable with prerequisite explanation, or remove out-of-scope controls |
| **Hover-only essential actions** | Row edit/delete/context controls invisible until mouse hover | Unreachable on touch, hard to discover on desktop, keyboard traps | Keep key actions visible, accessible via focus-within, or grouped in a persistent overflow menu |
| **Redundant chrome / action clusters** | Same title, nav link, or Save action repeated in header, sidebar, card, and footer | Ambiguous authority and bloated vertical height | Keep one clear location per primary action and unmistakable current navigation state |
| **Unrecoverable truncation** | Crucial names, IDs, amounts, or error messages cut with `...` and no expansion | Users cannot distinguish records or verify exact values | Allow sensible wrapping, full-value detail/popover/drawer, or intentional horizontal scroll |
| **Pretty empty state hiding missing workflow** | Polished illustration masking an unimplemented action or failed fetch | Users get stuck with no recovery path | Distinguish first-use, no-results, no-permission, and error; always offer one concrete recovery/next action |
| **Partial-theme chrome leak** | Top or bottom status bar stays dark inside light mode (still passes WCAG contrast) | Looks unpolished or stuck between themes; blurs active surface hierarchy | Bind every persistent shell region to semantic theme polarity tokens (or explicitly declare intentional inversion in the product DS) |
| **Jittery metric baseline** | Row numbers jump vertically whenever an optional delta (`+14`) appears underneath | Breaks horizontal scanning across dense multi-column rows | Anchor primary values to a shared top or first-baseline track; reserve optional sub-lines below |
| **Conflicting dual-scope progress** | Batch `%` and cumulative `%` sit unlabeled side by side (`49%` vs. `81.5%`) | Appears contradictory and undermines trust in displayed progress | Label and visually separate batch vs. total progress scopes consistently across rows |
| **Orphaned / stuck overlay** | Context menu or submenu stays visible after `Escape`, navigation, or opening a modal | Blocks subsequent views and obscures destructive confirmations | Single overlay owner keyed to stable context/origin; dismiss obsolete menu chains synchronously |
| **Redundant / missing tooltips** | Rounded numbers or disabled buttons lack context; visible text buttons echo their own label | Users cannot verify exact values or disabled reasons; hover noise adds clutter | Map tooltips to supplemental context (exact value, breakdown, status meaning, disabled reason with persistent accessible text) |
| **Stale async footer status** | Footer still reads `"Queued <item>"` after the job already shows finished | Forces manual cross-checking and erodes confidence in real-time feedback | Key footer acknowledgements by operation ID + revision; replace immediately on terminal state without auto-clearing unresolved errors |
| **Unmeasured background lag** | Visible feedback becomes delayed under background work, or responsiveness claims lack idle/busy measurements | Users repeat actions or lose confidence that input registered | Measure initial feedback under representative idle and busy conditions against the applicable budget, provide immediate acknowledgement where feasible, and add action-specific repeated-activation guards |

## Review report structure example

```markdown
### Blocking
- **What:** Action menu inside `.card` (`overflow-hidden`) clips its last two items on mobile (`320px`).
  - **Why:** Prevents deleting or archiving records on narrow viewports.
  - **Evidence:** `Failed` — Rendered visual observation & interactive runtime exercise at `320×568`.
  - **Fix:** Remove `overflow-hidden` from `.card` (apply rounding to inner media only) or render the menu in a portal/top-layer popover.

### Important
- **What:** Muted timestamp text (`#9ca3af` on `#f9fafb`) measures approximately `2.43:1` contrast.
  - **Why:** Below WCAG AA `4.5:1` for body/meta text; hard to scan during incident triage.
  - **Evidence:** `Failed` — Rendered visual observation & computed contrast check.
  - **Fix:** Switch to the product's compliant secondary foreground token (`≥4.5:1` in every supported theme).

### Polish
- **What:** Modal close button sits `20px` from header text on desktop but `12px` on mobile without optical center alignment against heading cap height.
  - **Why:** Slight near-miss alignment softens perceived polish.
  - **Evidence:** `Failed` — Rendered visual observation at `390px` and `1440px`.
  - **Fix:** Center the close control against the heading line box, inspect the visible glyph and preserve focus clearance.

### Substantiated strengths
- *(Only list strengths supported by inspected evidence; omit generic praise.)*

### Highest-leverage change
- *(Single next fix delivering the greatest improvement in user task success, accessibility, or craft.)*

### Unverified / remaining limitations
- *(Explicitly note checks not possible in this session, e.g., screen-reader verification or source-data reconciliation.)*
```
