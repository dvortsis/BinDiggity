# BinDiggity Visual UX/UI Review (`2026-12-26`)

Visual UX/UI review of `main` (`43eaefc`) using all 16 repository `ui-design-skills` and [BINDIGGITY_DESIGN_SYSTEM.md](../docs/design/BINDIGGITY_DESIGN_SYSTEM.md). Zero application code was modified. All captures ran against isolated synthetic data (`alt.binaries.test.*` generic groups and harmless sample media) — never touching real catalogs, downloads, or provider accounts.

## Deliverables

1. **[01-EXECUTIVE-SUMMARY.md](01-EXECUTIVE-SUMMARY.md)** — One-page verdict, 1–5 screen scores with reasons, Top 10 fixes, what already works and must not change, skills read, and skill-vs-design-system conflict summary.
2. **[02-RANKED-FINDINGS.md](02-RANKED-FINDINGS.md)** — **26 consolidated real findings** (`5 Blocking`, `16 Important`, `5 Polish`; `8 High`, `14 Medium`, `4 Low`) ordered strictly by `(Frequency × Pain) / Effort`, each with an annotated screenshot, screen/skin/width, skill & principle broken, user impact, merged locations, and concrete value-level fix. Also separates **Matters of Taste** and lists all **Skill vs. Design System Disagreements (`C1–C13`)**.
3. **[03-TOP-5-MOCKUPS.md](03-TOP-5-MOCKUPS.md)** — Before/After mockups (`M01–M05`) for the five biggest visual/UX changes using exact Modern Light design-system tokens.
4. **[04-SHARED-STYLE-PATTERNS.md](04-SHARED-STYLE-PATTERNS.md)** — Patterns to fix once in shared styles/components (`patterns.css`, `layout.css`, `context-menu.css`, `components.css`, shared helpers) instead of screen by screen.
5. **[05-COVERAGE-CHECKLIST.md](05-COVERAGE-CHECKLIST.md)** — Full checked-off matrix across screens, overlays, menus, dialogs, tooltips, notices, states, 5 skins × Light/Dark, widths (`2250`, `1440`, `1024`, `390`, 150% Windows scaling), 5 click-count flows, WCAG AA measurements, motion/CLS, earlier-audit re-verification, and honest **Not Covered / Limitations & Why**.
6. **[scripts/README.md](scripts/README.md)** — Repeatable scripts (`run_ui_review.ps1`, `nntp_review_sim.py`, `seed_review_fixture.py`, `capture_ui_review.mjs`, `capture_flows_and_extras.mjs`, `capture_clean_extras.mjs`, `verify_pixel_contrast.py`, `annotate_findings.py`, `render_mockups.mjs`) so the review can be re-run cleanly.

## Raw Evidence

- `screenshots/annotated/` — 26 annotated PNGs (`F01`–`F26`)
- `mockups/` — 5 Before/After composite PNGs (`M01`–`M05`)
- `raw/telemetry.json`, `raw/telemetry_gap.json`, `raw/telemetry_clean.json`, `raw/pixel_contrast.json` — DOM, contrast, target-size, keyboard, motion/CLS, and context-menu telemetry across 151 captures.
