# Layout and Page Types

## Outer frame anatomy (`AppShell`)

```text
┌──────────────────────────────────────────────────────────────┐
│ logo │ search (Ctrl+K)   │ status widgets │ account │ bell   │ top bar, 68 px ('90s skin: 104)
├──────┼───────────────────────────────────────┬───────────────┤
│ rail │ title, subtitle          page tools   │ details panel │
│ 232  │ tabs / menu bar                       │ 340 to 420    │
│  or  │ ─────────────────────────────────     │               │
│  72  │ canvas (the only thing that scrolls)  │               │
├──────┴───────────────────────────────────────┴───────────────┤
│ rows for background work (only while there is some)          │
├──────────────────────────────────────────────────────────────┤
│ short facts · switches                                       │ bottom bar, 40 px
└──────────────────────────────────────────────────────────────┘
```

- **Top bar:** logo, search, at most **two** status widgets, account menu, recent-activity bell. When a page's menu bar is collapsed (`t`), its icon menus move into `.top-tools` here.
- **Rail:** sections in numeric `group` buckets separated by thin lines (typically: `0` daily work, `1` running/automation work, `2` settings). A filled badge circle (`attention: true`) asks for attention; a plain count reports quantity only.
- **Canvas:** `<main>` scrolls, not `window`. On pages with a `toolbar`, the title and menu bar stay visible while results scroll.
- **Details panel (`inspector`):** opens beside the list on wide viewports and overlays below the breakpoint. Drag-resizable (`ResizeHandle`), width persisted via `${STORAGE_PREFIX}.paneWidth`.
- **Bottom bar:** short `.footer-item` facts on the left, global app `switches` on the right, latest `status` message at the end.
- **One polarity rule:** in a light palette, top bar, rail, and bottom bar are all light. In a dark palette, all three are dark. This holds across all five skins.

## Viewport breakpoints (outer frame)

Exact media queries used in `AppShell.tsx`:

| Condition | What changes |
|---|---|
| `width < 768px` | Rail becomes a drawer; details panel overlays; widgets show ring only; bottom bar folds into "Summary" |
| `768px <= width < 1200px` | Rail auto-collapses to icons (72 px). User toggle overrides for the session *(upstream `AppShell.tsx:150` uses `useState("auto")`, not `localStorage` — persist with `useStored` if reload retention is required)* |
| `width >= 1200px` | Rail is open (232 px) |
| `width >= 1440px` (or `>= 1240px` with collapsed rail) | Details panel docks beside the page (`inspectorOverlay = false`). Below that, it overlays from the side |
| `width >= 1280px` and `height <= 900px` | Short-window mode: lower top bar, no subtitle, tabs sit on the title line |
| `width >= ~1700px` | Labels appear beside toolbar icons (`.wide-label`) |

**Mandatory widths to check:** `320`, `390`, `768`, `1440 × 800`, and `2250 px`. A page must never scroll sideways — only a table (`.table-scroll`), tab row, or filter row may scroll horizontally inside its own box.

**Container queries inside pages:** pages must use `@container canvas (width < ...)` (e.g., `48rem`, `60rem`), **not** `@media (width < ...)`, because the collapsible rail and dockable details panel change canvas width while the viewport stays constant.

## The 8 canonical page types

Choose one before inventing a new layout:

| Page type | Best for | Reference blueprint | Primary classes |
|---|---|---|---|
| **Home** | What is new, running, and needs attention | `Home` | `.home-page`, `.home-hero`, `.next-step`, `.live-panel`, `.home-cards`, `.home-columns` |
| **Results** | Many similar items to find, compare, and act on | `Library` | `.page-toolbar`, `.browse-results`, `LongList`, `.bulk-bar`, `.inspector-drawer` |
| **Entities** | A few to a few hundred things with state and inline settings | `Sources` | `.entity-list`, `.entity-item`, `.entity-main`, `.entity-identity`, `.entity-about`, `.entity-status`, `.entity-counts`, `.row-actions`, `.meter`, `.entity-panel` |
| **Rules** | Automation assembled from movable condition/group parts | `Rules` | `RuleBuilder`, `.rule-card`, `.rule-head` |
| **Queue** | Ordered work: running, next, ended | `Tasks` | `.queue-status`, `.queue-filters`, `.queue-selection`, `.queue-list`, `.queue-section`, `.job-row` |
| **List with a form** | Short user-curated lists + modal creation | `Saved` | `.section-columns`, `.panel-main`, `.member-list`, `.inventory-row`, `.app-dialog` |
| **Settings** | Configured-once options, Appearance, Account, Shortcuts | `Settings` | vertical `SectionTabs`, `.panel`, `.setting-rows`, `.form-grid` |
| **Sign-in** | Pre-frame authentication gate | `SignIn` | `.auth-gate`, `.auth-layout`, `.auth-picture`, `.auth-actions` |

### Key structural rules per page type

- **Home:** order is (1) `.home-hero` (one-line headline, one sentence, two buttons, transparent SVG/art so each skin draws its own backdrop), (2) `.next-step` (only when something needs the user), (3) `.live-panel` (running work + `SpeedLine`), (4) `.home-cards` (three summary cards), (5) `.home-columns` (recent activity + secondary stats). Omit any block with nothing to say.
- **Results:**
  - Row 1: `.tablist.section-tabs` for item kind with `.tab-count`.
  - Row 2: `.toolbar-row.filter-row` — filters left, grouping & sort right (`.toolbar-end`).
  - Row 3 (only when constrained): `.filter-chips` with removable chips + `Clear all`.
  - Views (`grid`, `gallery`, `details`/list, `tree`) share selection, active item, and keyboard navigation. Only offer views suited to the items.
  - Group headings carry a `MarkBox`, expand/collapse toggle, name, count, and optional open-as-page button.
  - Selecting items shows `.bulk-bar` along the lower edge without shifting layout.
- **Entities (v2 row structure, `2026-12-27`):**
  - Name occupies its own first line (`.entity-identity`).
  - Everything else aligns on the bottom line in columns: `.entity-about`, `.entity-status`, `.entity-counts`, `.row-actions`.
  - Nothing shifts when work starts/stops: reserve empty bars with `.meter[data-none]`, always render a status line, and reserve space for `+N` fresh counts above totals.
  - Up to 5 counts fit on one line; narrower widths wrap as 3 + 2, never 4 + 1.
  - Inline settings expand beneath the row in `.entity-panel` (never a separate page). Offer `Compact`, `Standard`, `Detailed` view modes via `data-detail`.
- **Rules:** list of human-readable sentences (`Sentence` / `wordsOf`) with `Edit`, `Turn off`/`Turn on`, `Delete`. Opening `New rule` or `Edit` replaces the list with `RuleBuilder` and preserves unsaved `RuleWork` above the page.
- **Queue:** grouped into `Now` (`running`), `Next` (`queued`, `paused`), `Ended` (`failed`, `done`). Selection actions (`.queue-selection`) replace `.queue-filters` in place so rows never shift.

## Spacing, targets, corners, typography

| Category | Exact kit tokens / rules |
|---|---|
| Spacing ramp | `--space-1: 4px`, `--space-2: 8px`, `--space-3: 12px`, `--space-4: 16px`, `--space-6: 24px`, `--space-8: 32px`. Use less space inside a group than between groups |
| Row padding | Always `var(--density-pad)` (`compact: 0.2rem`, `comfortable: 0.35rem`, `spacious: 0.6rem`) — never hardcode |
| Control heights | Minimum `max(36px, 1.75em)` for standard controls; `28px` floor for compact controls; `44px` on `pointer: coarse` touch devices |
| Radii | `--control-radius` for controls, `--panel-radius` for panels (concentric rule: inner radius ≤ outer radius) |
| Type scale | `1rem` body, `.875rem` secondary, `.8125rem` small. Never below `12px`. All aligned numbers use `font-variant-numeric: tabular-nums` |
| Scaling | Use `rem` so `--font-scale` (`90%`, `100%`, `112%`, `125%`) scales the entire interface cleanly |
