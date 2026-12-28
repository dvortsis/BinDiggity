---
name: "app-design-kit"
description: "Apply, migrate, upgrade, port, or audit the standalone five-skin, 30-palette React 19 and CSS app design kit (`AppShell`, `AppearanceSettings`, `LongList`, `RuleBuilder`, `contextMenu`, `Tooltips`, `tokens.json`). Use when explicitly asked to build or migrate an app with this design kit, when an app contains a verified `.app-design-kit.json` receipt, to scaffold/upgrade its `src/ui` bundle, to port its CSS/tokens to Vue/Svelte/HTML/native, or to audit kit compliance. Explicit kit requests and verified receipts take precedence over generic stack exclusions; do not trigger for generic UI design, Tailwind/daisyUI, or Material Design requests."
compatibility: "Python 3.10+ (stdlib only) for bundled scripts; React 19 + TypeScript for bundled `assets/ui/` components."
metadata:
  version: "1.0.0"
  updated: "2026-12-27"
---

# App Design Kit

A self-contained, repeatable UI/UX kit bundling the exact **56-file `ui/` source** (React 19 + TypeScript + plain CSS), `tokens.json`, a pinned checksum manifest (`assets/kit-manifest.json`, source revision `2026-12-27`; upstream `package.json` remains `1.0.0`), zero-dependency Python 3.10+ tooling, and detailed implementation references.

**The kit is the authority on how things look and behave. The target application is the authority on what things are.** Never invent counts, progress, states, users, or data, and never copy placeholder names (`Your App`), logos, or fake data into an app.

## Scope & separation from other skills

- **Standalone skill** — lives under `skills/app-design-kit/`, completely separate from `ui-design-skills` and `material-design-3-ui`.
- **When to activate:** user asks to use/apply/scaffold/migrate/upgrade/port/audit this specific design kit, or the target project contains a verified `.app-design-kit.json` receipt.
- **When NOT to activate:** generic greenfield UI design, generic Tailwind/daisyUI apps, design critiques without this kit (`ui-design-skills`), or Material Design 3 requests (`material-design-3-ui`). Explicit kit requests (including migrating a Tailwind/MUI app *to* this kit) and verified `.app-design-kit.json` receipts take precedence over generic stack exclusions.
- **If explicitly combined** with `ui-design-skills` (for example `design-review` or `analytics-validation`), keep this kit's tokens, skin architecture, geometry, wording, and interaction contracts authoritative unless the user overrides them.
- **Source license note:** the original `design-kit.zip` contains no `LICENSE` file. Establish redistribution provenance before publishing derived archives externally (absence of a license file alone does not prove redistribution is permitted or prohibited).

## Choose your path

| Target app | Action | Script mode |
|---|---|---|
| **New React 19 app (or React without a UI library)** | Copy full `assets/ui/` to `src/ui/`, set a unique `STORAGE_PREFIX`, build pages from `references/page-blueprints.md` | `--mode react --prefix <app-id>` |
| **React app with an existing UI library (MUI, shadcn, etc.)** | Copy `assets/ui/` to `src/ui/`, isolate routes/global CSS first (see migration note below), migrate one full page at a time, remove legacy library only when unused. Never mix two button sets on one page | `--mode react --prefix <app-id>` |
| **Non-React web app (Vue, Svelte, server-side HTML)** | Copy `assets/ui/styles/` + `tokens.json` unchanged; rebuild components with identical markup, class names, `data-*` and ARIA attributes; port `skins.ts` and `palettes.ts` logic verbatim | `--mode css-only` |
| **Native app (no web view)** | Copy `tokens.json` and read the full CSS token table (`tokens.css` variables are NOT all in `tokens.json`); preserve sizes, spacing, order, contrast, and behavior | `--mode tokens-only` |
| **App already using an earlier version of this kit** | Read [references/upgrades.md](references/upgrades.md). Use `--upgrade` when `.app-design-kit.json` exists; otherwise diff manually | `--upgrade` |

> **Global CSS & `<html>` state warning during incremental migrations:** `styles/tokens.css`, `styles/components.css`, and `styles/final.css` style bare HTML elements (`body`, `a`, `button`, `input`, `select`, `textarea`), and `useAppearance()` writes inline CSS variables and `data-*` attributes onto `<html>` with no unmount cleanup. A **separate document/entry boundary** is the safest incremental migration path. In a shared SPA, scope stylesheet lifecycle, restore prior `<html>` attributes/variables when leaving migrated routes, and regression-test **migrated → legacy → migrated** navigation. During partial migrations, pass `--scope <migrated-dir>` to `audit_kit.py` (final acceptance still requires a full unscoped audit plus manual verification of zero mixed button sets per page).

## Repeatable 8-step workflow

1. **Map the app before writing code.** Write down:
   - Sections in rail order (grouped: daily work, running work, settings)
   - The nouns and verbs (consistent across every page)
   - Long-running background work (if any) and what can be lost for good
   - Brand assets (see [references/skins-palettes-branding.md](references/skins-palettes-branding.md): `logos.dark`, `logos.light`, `mark.dark`, `mark.light`, optional `railArt` and `tagline`)
   - Page type for each section using [references/layout-and-page-types.md](references/layout-and-page-types.md)
2. **Scaffold the kit** with `scripts/scaffold_kit.py` (supports `--dry-run` first; paths below are relative to this skill directory):
   - **React 19:**
     ```bash
     python -B scripts/scaffold_kit.py --mode react --prefix myapp --dest /path/to/app/src/ui
     ```
     Use a short unique `--prefix` (never `"app"`). This sets `STORAGE_PREFIX` in `skins.ts` (also read by `ShortcutsDialog.tsx`) and writes `.app-design-kit.json`.
   - **Non-React web (CSS + tokens):**
     ```bash
     python -B scripts/scaffold_kit.py --mode css-only --dest /path/to/app/src/ui
     ```
   - **Native (tokens only):**
     ```bash
     python -B scripts/scaffold_kit.py --mode tokens-only --dest /path/to/app/design-tokens
     ```
3. **Import styles once & apply appearance before first render** (React / CSS-only):
   - Import `styles/index.css` **once**, before any app CSS. Keep its exact 11-file import order.
   - In React, call `applyAppearanceToDocument(loadAppearancePreferences())` **before** `createRoot(...).render(...)` so the page never flashes in the wrong colors.
   - In native apps, translate `tokens.json` plus the structural tokens from `references/skins-palettes-branding.md` (`tokens.css` table).
4. **Build the frame** (`AppShell` in React — see [references/page-blueprints.md](references/page-blueprints.md); for CSS-only Vue/Svelte/HTML ports, replicate the exact shell DOM structure, `data-*` attributes, and pre-paint appearance bootstrap described in [references/components-and-patterns.md](references/components-and-patterns.md)). Optional props (`widgets`, `switches`, `tray`, `inspector`, `toolbar`, `topTools`, `pageAside`, `opened`, `notice`) are omitted when unused.
   - `AppShell` mounts `ContextMenuHost`, `Tooltips`, and `useSingleOpening` itself — **never mount them again inside `AppShell`**. Standalone pages without `AppShell` (e.g., sign-in) must mount them if they need menus/tooltips/double-click protection.
5. **Add the Appearance page** (`AppearanceSettings` in React, or equivalent controls bound to ported `skins.ts`/`palettes.ts` logic in CSS-only apps). Check all 5 skins in light and dark *now*, while there is little to fix.
6. **Build the most important page first**, completely — including loading, slow, empty, no-match, error, stale-error, and offline states — then build the remaining pages.
7. **Wire full behavior**: keyboard shortcuts (`Ctrl+K`, `/`, `?`, `Alt+1..9`, `[`, `r`, `i`, `t`, `Esc`), right-click menus (`openMenu` / `rowEntries`), tooltips (`tip()` / `off()`), inline confirmation (`ConfirmButton`), undo toasts (`useUndoNotice`), and URL/state persistence.
8. **Verify** with the mode-appropriate Python checks below plus the rendered/manual checklist in [references/acceptance-checklist.md](references/acceptance-checklist.md):
   ```bash
   # React 19 (add --require-baseline to verify all 5 skins, 30 palettes, density, fontScale):
   python -B scripts/check_contrast.py --ui-dir /path/to/app/src/ui --require-baseline
   python -B scripts/audit_kit.py --app /path/to/app --ui-dir /path/to/app/src/ui --mode react

   # Non-React web (css-only):
   python -B scripts/check_contrast.py --tokens /path/to/app/src/ui/tokens.json --require-baseline
   python -B scripts/audit_kit.py --app /path/to/app --ui-dir /path/to/app/src/ui --mode css-only

   # Native (tokens-only):
   python -B scripts/check_contrast.py --tokens /path/to/app/design-tokens/tokens.json --require-baseline
   python -B scripts/audit_kit.py --app /path/to/app --ui-dir /path/to/app/design-tokens --mode tokens-only
   ```

## Non-negotiable invariants

1. **One component tree for all skins.** Never write `if (skin === ...)` or skin-ID checks in a component. Skins are CSS only.
2. **Colors come from tokens** (`var(--accent)`, `var(--surface)`, etc.). No hardcoded hex/rgb/hsl colors in components or page CSS. Documented exceptions: skin-art in `styles/skins.css` and `styles/home.css`, and text sitting directly over a photo/picture.
3. **Any palette works with any skin.** Test new styles in both a light and a dark palette, and confirm top bar, rail, and bottom bar share the palette polarity.
4. **Reuse kit classes before writing new ones.** New reusable patterns belong in shared stylesheets, not one-off page styles.
5. **Keep `styles/index.css` import order exact** (`tokens` → `layout` → `components` → `workspace` → `tiles` → `tree` → `patterns` → `context-menu` → `home` → `skins` → `final`).
6. **Page layouts use `@container canvas`**, not window media queries; only the outer frame follows the viewport.
7. **Keyboard, naming, and focus parity.** Every control is reachable and operable by keyboard, has an accessible name, shows focus, and returns focus after dialogs, menus, and removals.
8. **Never invent data or silently lose work.** Follow the authoritative action table in [references/behavior-and-states.md](references/behavior-and-states.md): Undo beats asking for reversible actions, *but* ask before deleting for good, stopping running work during Clear, or starting costly bulk operations.

## Target-app snippet (`CLAUDE.md` / `AGENTS.md`)

Paste the matching snippet into the target application's agent instructions:

**React 19 (`--mode react`):**
```markdown
## UI
- The design system is in `src/ui` (components) and `src/ui/styles` (CSS). Keep `styles/index.css` import order exact.
- Skins are CSS only. Components never check which skin is active. Colors come only from tokens (except documented skin art in `skins.css`/`home.css`).
- Page layouts use `@container canvas`. Check 320, 390, 768, 1440×800, and 2250 px, in light and dark palettes.
- `Delete` erases for good, `Remove` takes one item out, `Clear` empties a list (files stay), `Deselect` unticks. Never use "Discard".
- Undo beats asking for reversible changes. Confirm before irreversible deletion, clearing running/unfinished work, or costly bulk operations.
- Every number, state, and progress bar shows something the app actually knows.
```

**Non-React web / Native (`--mode css-only` / `--mode tokens-only`):** replace the first bullet with `Design tokens live in design-tokens/tokens.json (or src/ui/styles/ + tokens.json for web ports); preserve the kit class names, data-* attributes, ARIA states, wording rules, and confirmation matrix.`

## Progressive-disclosure references

Load only what the current task needs:

| Need | Reference |
|---|---|
| Core principles, priority order, wording rules, taking-away verb table | [references/principles-and-wording.md](references/principles-and-wording.md) |
| Frame anatomy, breakpoints, `@container canvas`, spacing, 8 page types | [references/layout-and-page-types.md](references/layout-and-page-types.md) |
| 5 skins, 30 palettes, 11 color tokens + full `tokens.css` variables (native!), branding/logos, adding skins/palettes | [references/skins-palettes-branding.md](references/skins-palettes-branding.md) |
| Parts decision table, `RuleBuilder` API, `LongList`, data/forms/icons, non-React porting map | [references/components-and-patterns.md](references/components-and-patterns.md) |
| Keyboard map, mouse/touch, menus, tooltips, action confirmations, bulk Clear/Delete, DnD, loading timeline, progress/speed, focus, motion | [references/behavior-and-states.md](references/behavior-and-states.md) |
| Sanitized React wiring blueprints (`main`, `App`, `Home`, `Results`, `Entities`, `Rules`, `Queue`, `List+Form`, `Settings`, `Parts`/`SignIn`) | [references/page-blueprints.md](references/page-blueprints.md) |
| Upgrading from earlier kit versions (`CHANGES.md`, 3-way receipt upgrades, legacy adoption) | [references/upgrades.md](references/upgrades.md) |
| Full static + manual/rendered acceptance checklist and report template | [references/acceptance-checklist.md](references/acceptance-checklist.md) |

## Bundled scripts (stdlib Python 3.10+)

- `scripts/scaffold_kit.py` — install (`--mode react|css-only|tokens-only`), `--dry-run`, `--force` (with backup), or `--upgrade` (3-way receipt-based upgrade preserving local edits and intentional deletions).
- `scripts/check_contrast.py` — WCAG 2.x contrast checker for `skins.ts`+`palettes.ts` or `tokens.json` (8 text pairs ≥ 4.5:1, control border ≥ 3.0:1). Also exports `tokens.json` via `--export-tokens PATH` with zero Node/Vite dependency.
- `scripts/audit_kit.py` — static acceptance gate checking `STORAGE_PREFIX`, CSS import order, pre-render init, hardcoded colors, skin-ID branching, `"Discard"` wording, leftover `"Your App"`/sample references, and contrast. Prints pending manual/rendered checks explicitly.

All bundled scripts support `--json` for machine-readable output. Note that static audits cannot prove rendered layout, keyboard operability, real-data integrity, forced colors, or 100 ms responsiveness.
