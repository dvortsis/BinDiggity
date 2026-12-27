---
name: "application-interface-design"
description: "Framework-neutral entry point for designing, implementing, and redesigning people-centric application interfaces: task-first composition, navigation, forms and recovery, tables/lists, overlays and focus, universal states, semantic color/surface discipline, accessibility, content integrity, and evidence-based verification. Supports Tailwind CSS/daisyUI via a bundled adapter."
compatibility: "Framework-neutral core. Loads references/tailwind-daisyui.md only when Tailwind CSS or daisyUI is present or requested."
---

# Application Interface Design

Create people-centric, modern, resilient application interfaces that work on the first user-facing pass — optimizing comprehension, task completion, and visual craft rather than decoration or boilerplate.

This is the **coordinating entry skill** for application UI creation and substantive redesign. It contains enough universal guardrails to work cleanly even when companion skills are not installed.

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

## Choose an execution mode first

Scale effort proportionally to the task — never run a full redesign ceremony for a tiny fix:

| Mode | When to use | Workflow required |
|---|---|---|
| **Focused adjustment** | Small isolated edit (spacing, label, icon, single control, bug fix) | Inspect affected context → consult relevant owner → implement → verify affected states/regressions |
| **Screen or workflow** | New screen, feature workflow, or meaningful single-screen redesign | Run the full 7-step design-first workflow below |
| **Product / multi-screen redesign** | Multi-screen app, shell/IA overhaul, or new design system foundation | 7-step workflow + cross-screen IA, navigation continuity, shared primitive governance, and multi-screen journey checks |

## Seven-step design-first workflow (Screen / Product modes)

1. **Understand the product, user & task:** inspect repo stack, package versions, tokens, existing components, and representative screens. Identify the user role, situation/urgency, primary task, and most costly error. Disclose material assumptions without turning routine requests into questionnaires.
2. **Define interaction & recovery architecture:** map destinations vs. actions vs. view switches, immediate vs. transactional saves, validation/error recovery, undo vs. confirmation, overlay modality, and edge/empty/permission/offline states.
3. **Form a concise Testable Composition Hypothesis (internal):** before coding, write down:
   - user, situation, primary action, and costly error;
   - exact first-impression element dominating the opening viewport;
   - illustrative next 2–3 reading/interaction destinations (fewer for simple screens);
   - spatial priority (which region gets space, which stays subordinate, and why);
   - density tied to task frequency and input conditions;
   - product character grounded in brand/content/audience evidence;
   - purposeful craft details *where warranted* (conditional — never a decorative quota);
   - plausible competing distraction worth omitting (optional — not an artificial requirement);
   - observable success check for rendered inspection.
4. **Resolve the design system per subject:** classify each subject (`preserve`, `improve within conventions`, `fill unresolved gap`, or `replace under explicit redesign authority`) and map semantic color/surface roles (never assume an uncustomized starter template is a coherent brand).
5. **Implement real workflows & complete states:** reuse canonical primitives, keep markup semantic, wire real working controls, and build complete states using realistic domain-appropriate copy.
6. **Observe, compare, correct & reinspect (`Composition-to-Render Comparison`):** where runtime/browser tools are available and safe, render representative states/widths/themes; **first** describe what the rendered UI actually emphasizes, which action looks primary, what reading order appears, and what competes for attention — **then** compare against your hypothesis and user task. Exercise primary journey, keyboard/focus, and failure recovery; fix material defects and reinspect before delivering.
7. **Report proportionately:** state what changed, what was verified (with evidence method), material assumptions, and any unverified checks or limitations.

For a substantive screen, make the success check falsifiable. For example, a dispatcher should see the oldest overdue job, its assignee and the next action together before historical totals. Check both a crowded queue and a no-match state at narrow and wide widths. Adjust emphasis, grouping or order when the rendered result contradicts the task.

## Inline universal guardrails (standalone baseline)

### Modal vs. nonmodal focus contracts

Never apply blanket focus trapping to every overlay:

| Overlay pattern | Background | Focus & dismissal contract |
|---|---|---|
| **Modal dialog / modal drawer** | Inert | Set initial focus inside, contain focus, dismiss on `Escape` (when safe), restore focus to trigger |
| **Persistent nonmodal pane** | Interactive | Do **not** trap focus; keep logical tab flow between pane and main page |
| **Anchored popover / disclosure** | Reachable | No trap. Auto popovers support Escape and light dismissal. Preserve new outside focus. Inline disclosures toggle in place. |
| **Menu (`role="menu"`)** | Triggered list | Arrow-key roving focus, `Enter`/`Space` activate, `Escape` closes and returns to trigger |
| **Tooltip** | Non-blocking | Show on hover **and** focus-visible; supplemental context only (avoid merely repeating an already visible, untruncated label); dismiss on `Escape` without moving focus; hoverable and viewport-clamped; never hold essential instructions or interactive controls |

### Universal state & recovery model

Cover relevant states distinctly: `loading` (reserved dimensions, no jarring jump), `first-use empty` (value + next action), `no filter results` (active filters + Clear), `no permission` (why + next step), `error` (what/why/recovery, preserving user input), `success` (near-trigger or non-blocking confirmation), `disabled` (explain prerequisites when unclear), `dirty/unsaved` protection, and `uncertain/timeout` (check status before blind retry).

### Universal content integrity & anti-AI-slop rules

These apply to **every** interface (not only minimalist ones):
- Use supplied content or clearly labeled synthetic fixtures for previews. Keep generic filler, fabricated activity and invented KPI deltas out of production. Preserve legitimate records and show honest unavailable states.
- Avoid AI-copy clichés (`Elevate`, `Seamless`, `Unleash`, `Next-Gen`, `Game-changer`, `Delve`); write specific, outcome-oriented labels (`Save changes`, not `Submit`).
- Do not insert a marketing hero or decorative KPI row into an operational workspace, wrap every section in a bordered card, scatter decorative badges/tinted icon boxes, hide essential actions behind hover only, or ship dead prominent controls.
- Keep visible labels on form fields (placeholders are hints, not labels) and never communicate status or selection through color alone.
- **Operational copy audit (`> 1`-line prose prompt):** During design or review of operational interfaces, inspect explanatory UI copy spanning more than roughly one line at a working width (without penalizing localized label wraps) and assign one explicit disposition:
  1. **Keep** — words are genuinely clearest (always preserve destructive/data-loss warnings, legal/safety notices, recovery guidance, and accessibility instructions in plain words).
  2. **Shorten** — tighter, scannable wording without losing meaning.
  3. **Replace with compact visual** — swap repetitive sentence patterns for an equally clear, accessible icon, tag, number, progress bar, mini-table, or diagram (never cryptic icons).
  4. **Move to supplemental detail** — move genuinely optional depth into a tooltip or expandable disclosure.
  5. **Remove** — eliminate narration that merely repeats adjacent headings, controls, or obvious state.

### Semantic color, surface & theme discipline (palette-agnostic)

Use semantic roles (`canvas`, `surface`, `foreground`, `muted`, `border`, `focus`, `primary/secondary/destructive action`, `status`) and verify WCAG AA contrast (`4.5:1` normal text, `3:1` large/essential UI) independently in **every** supported light/dark theme. When starting truly greenfield with no palette: reuse supplied brand assets → else framework/platform semantic defaults → else provisional accessible system-derived semantic roles (no invented brand hues or forced theme mode) → disclose missing identity if material → bespoke palette only if delegated.

- **Shell-wide theme/mode polarity consistency:** Contrast checks alone do not catch mode-polarity leaks (e.g., a dark footer bar inside light mode can exceed `15:1` contrast while breaking coherence). Audit every persistent shell region independently in every supported theme/mode — top bar, navigation rail, main canvas, cards, bottom status bar, popovers, menus, dialogs, and sign-in/auth gates. Any intentionally inverted chrome region must be explicitly declared and justified in the product design system and independently accessible.

## Decision-triggered routing & non-recursive consultation

Consult each relevant owner when its decision becomes applicable. Reuse resolved decisions and avoid recursive or redundant loading. **Revisit an owner** when new evidence, changed scope, or an observed defect materially changes the decision.

| Trigger | Read / Consult | Required result | Standalone fallback |
|---|---|---|---|
| Navigation, consequential forms, 7-state recovery, async operations, dense tables/lists, tooltips, or detailed overlay keyboard behavior | `references/workflows-and-patterns.md` | Complete interaction, recovery, selection-scope, and keyboard spec | Apply modal/state guardrails inline above |
| WCAG 2.2 criteria, `dvh`/`svh`, `min-inline-size: 0`, popover clipping, `z-index`, sticky focus offset, RTL, state continuity, or performance | `references/accessibility-and-resilience.md` | Resilient DOM/CSS, accessible widgets, single source of state | Semantic HTML, logical properties, no blind `overflow: hidden` |
| New screen/redesign needing visual direction, paired archetypes, semantic color/surface layering, or shared component architecture | `references/visual-direction-and-components.md` | Testable hypothesis, per-subject classification, canonical primitive reuse | Keep single primary focal area, semantic roles, minimal primitives |
| Project uses or requests Tailwind CSS / daisyUI | `references/tailwind-daisyui.md` | Independently verified version syntax, semantic tokens, clean extraction | Inspect `package.json`/CSS config and use project semantic tokens |
| Spacing/density, grid/alignment, responsive adaptation, type, radii/targets, icons, or motion | `layout-spacing`, `layout-grids`, `responsive-layout`, `typography-ui`, `component-geometry`, `iconography-ui`, `motion-ui` | Unresolved defaults resolved by canonical owner without overriding level 4 | Preserve coherent project conventions; keep clean alignment/readability |
| Explicit editorial-minimalist style request or greenfield minimalist choice | `minimalist-visual-style` | Flat, quiet, no-gradient editorial aesthetic | Keep calm hierarchy without adding gradients/ornament |
| Project uses/requests Material Design 3 | `material-design-3-ui` | M3 owns Material visual/component/adaptive conventions | Follow project M3 tokens and platform conventions |
| Explicit work on multiple visual skins, curated palettes, selectable appearance systems, theme pickers, or multi-theme chrome polarity | `theming-and-skins` | Orthogonal skin × palette/mode model (when applicable), explicit shell polarity contract, artwork blending, picker UX, and theme coverage matrix | Keep the lightweight shell-wide Light/Dark polarity rule inline |
| Quantitative charts, dashboards, or explanatory infographics | `analytics-chart-selection`, `dashboard-storytelling`, `infographic-design` | Right visual form, archetype, interaction contract, and validation handoff | Honest tables/simple charts/semantic HTML; mark metrics `Unverified` |
| Tremor implementation or any quantitative claim | `data-visualization-design` for Tremor, `analytics-validation` for figures | Local API checks where applicable and independent reconciliation | Retain installed renderer and withhold analytical sign-off without evidence |
| Substantive review or final QA sign-off | `design-review` | Independent rendered observation + evidence-backed findings | Run the completion gate below honestly |

## Evidence-based completion gate

Report material checks using 4 statuses — **`Verified`**, **`Failed`**, **`Unverified`**, **`Inapplicable`** — paired with evidence method (`Source/spec inspection`, `Rendered visual observation`, `Interactive runtime exercise`, `Automated test`, `Manual accessibility assessment`, `Independent source-data reconciliation`). Respect side-effect and privacy boundaries (`Design-only`, `Static review`, `Local/isolated`, `Authorized runtime`, `Restricted production` — never trigger irreversible production actions or leak sensitive data).

Match the method to the claim. Source proves declarations, rendered inspection establishes visual hierarchy, interaction tests establish the exercised behavior and assistive technology verifies actual announcements. Separate analytical outcomes from visual checks. Reinspect fixes in their original failing states.

If browser/runtime tools are unavailable, deliver authorized code honestly as: *Implementation completed; verification partial; specific runtime checks unverified.*
