# Acceptance Checklist and Report Template

Test with real data, plus **none (0)**, **one (1)**, **thousands**, and **very long names**.

## Part A — Automated static checks (stdlib Python 3.10+, heuristic)

Run from the skill directory (or pass absolute paths to scripts):

```bash
# React 19:
python -B scripts/check_contrast.py --ui-dir /path/to/app/src/ui --require-baseline
python -B scripts/audit_kit.py --app /path/to/app --ui-dir /path/to/app/src/ui --mode react

# Non-React web (css-only):
python -B scripts/check_contrast.py --tokens /path/to/app/src/ui/tokens.json --require-baseline
python -B scripts/audit_kit.py --app /path/to/app --ui-dir /path/to/app/src/ui --mode css-only

# Native (tokens-only):
python -B scripts/check_contrast.py --tokens /path/to/app/design-tokens/tokens.json --require-baseline
python -B scripts/audit_kit.py --app /path/to/app --ui-dir /path/to/app/design-tokens --mode tokens-only
```

Heuristic static checks verify:
- [ ] Expected kit files exist for the active mode (fails if no kit is found).
- [ ] `STORAGE_PREFIX` is set to a unique app ID (not `"app"`, React mode).
- [ ] `styles/index.css` preserves exact 11-file import order (React & CSS-only).
- [ ] Each React render entry calls `applyAppearanceToDocument(...)` before render and imports `styles/index.css` before app CSS (pass `--entry` if auto-detection misses a custom entry).
- [ ] No double-mounting of `<ContextMenuHost` or `<Tooltips` in a component rendering `<AppShell`.
- [ ] Locally modified/added files inside `src/ui/` are audited (only verified upstream manifest files are exempt).
- [ ] No hardcoded hex/rgb/hsl colors in app files outside exact allowlisted token/skin-art files.
- [ ] No skin-ID branching in app components (`===`, reversed equality, `case`).
- [ ] No `"Discard"` in UI string literals / JSX text (JS identifier names like `discardDraft` are allowed).
- [ ] No leftover `"Your App"` or sample asset references.
- [ ] All 40 color sets pass 8 text pairs ≥ 4.5:1 and control border fallback ≥ 3.0:1.

> **Important:** Static checks **never** prove visual layout, keyboard focus, screen-reader behavior, forced colors, data truthfulness, or 100 ms responsiveness.

## Part B — Manual / rendered verification

### Skins
- [ ] All 5 skins, each in light and dark, on every page. Plus 2 of the 30 curated palettes applied to a skin that is not theirs.
- [ ] Top bar, rail, and bottom bar are all light in light palettes, and the logo is readable on both light and dark bars.
- [ ] Changing skin keeps the current page, scroll position, selection, and typed text.
- [ ] Reloading keeps appearance choices with zero flash of wrong colors.

### Layout
- [ ] `320`, `390`, `768`, `1440 × 800`, and `2250 px`, with details panel open and closed: no sideways scrolling, clipping, or overlaps.
- [ ] Text size `125%` + density `Spacious` on the fullest page.
- [ ] Aligned numbers use `tabular-nums`. Nothing shifts while loading or counting.
- [ ] Entity rows keep the name on its own first line and align everything else on the bottom line — including immediately after Start and Stop.

### Use & keyboard
- [ ] Primary task of each page is completable without a mouse, with visible focus at all times.
- [ ] `Ctrl+K`, `/`, `?`, `Alt+number`, and `Esc` work on every page.
- [ ] Every row and card has a right-click menu matching its row buttons.
- [ ] Every disabled control states why it is disabled.
- [ ] All taking-away verbs match [principles-and-wording.md](principles-and-wording.md); `"Discard"` does not appear anywhere.
- [ ] Draggable items also move via keyboard and touch handle; `Esc` cancels a drag.
- [ ] Actions follow the confirmation/Undo matrix in [behavior-and-states.md](behavior-and-states.md) (including confirming when clearing running work).
- [ ] Focus returns properly after every dialog, menu, and row removal.

### States & data honesty
- [ ] Loading, slow (3 s), empty, no-match, error, stale-error (error while old rows stay), and offline states verified on every page that fetches data.
- [ ] Zero fabricated numbers, percentages, or states.

### Accessibility & speed
- [ ] Automated check (e.g., axe) finds zero violations on each page in one light and one dark skin.
- [ ] `prefers-reduced-motion: reduce` and `forced-colors: active` (Windows High Contrast) both remain legible and usable.
- [ ] Clicks respond visibly within `100 ms`, even in the longest list while background work runs.

### Cleanup
- [ ] Zero remnants of placeholder brand, logo, sections, or data.
- [ ] Unused CSS rules inside `src/ui/styles/` may stay — do not prune before the app is finished.

## Completion report template

When finishing an app integration or upgrade, report concisely:
1. **Mode & revision:** `react` / `css-only` / `tokens-only` / `upgrade`, `sourceRevision`, `STORAGE_PREFIX`.
2. **Checked & passed:** static audit/contrast outputs + exact pages, skins, palettes, viewports, and states actually exercised.
3. **Kit additions/edits:** any new shared classes, icons, palettes, or deviations from upstream `assets/ui/`.
4. **Still open / unverified:** anything not rendered, not browser-tested (e.g., Safari/Firefox), or awaiting real data/brand assets.
