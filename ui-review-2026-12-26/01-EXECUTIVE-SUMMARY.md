# BinDiggity UX/UI Review — Executive Summary

**Baseline:** `main` @ `43eaefc` · **Date:** `2026-12-26` · **Evidence:** 151 Chrome captures on isolated synthetic data (`alt.binaries.test.*`, 166M-scale counts) · **Context:** Windows, `2250 px` wide, live crawls. Zero app code modified.

## Verdict: **3 / 5** — Capable daily app held back by trust and containment defects

BinDiggity supports short browse-to-action paths, preserves selection across navigation, passes verified non-occluded pixel contrast (`5.03:1`–`17.12:1`), and blends mascot cutouts cleanly across all 5 skins with zero page overflow. Key blockers undermine **trust in displayed state**: opening a sender shrinks global rail counts, a context menu stays stuck across `Escape`/navigation/modals, finished downloads say `Queued` in the footer, Storage shows `62.7 MB` vs `21.8 MB` unexplained, and `auto_delete` rules appear editable.

## Screen Scores (`1–5`)

| Screen | Score | Reason |
|---|---:|---|
| Sign-in | **2/5** | Raw `invalid bootstrap nonce` unstyled; dark on fresh launch (`F23`). Docker unverified. |
| Home | **4/5** | Clear activity; ~170 px hero displaces work, Retro repeats tagline (`F26`). |
| Browse / Discover | **3/5** | Fast workflows; 18 px targets, unlabeled icons, mascot on archives/NFO (`F01`, `F08`, `F10`, `F13`). |
| Opened-part page | **2/5** | Shrinks global rail counts (`10,209 → 11`), repeats sender (`F01`). |
| Preview & Viewer | **2.5/5** | Dock CLS `0.4686`, 3× filename (`F11`, `F14`), unlabeled viewer icons (`F13`). |
| Groups | **3/5** | Good menus; 36 green `Completed` pills, mixed `K/M`/raw counts (`F04`, `F06`, `F19`). |
| Saved views | **4/5** | Clean structure; wide `2250 px` row gaps (`F17`). |
| Queue | **2/5** | `Cancelled` under `Finished`, bare `Download`/serde errors, stale footer (`F03`, `F12`). |
| Downloads | **3/5** | Clean Local copies; local errors blame providers, wide gaps (`F05`, `F17`, `F20`). |
| Rules & review | **2/5** | Server-managed `auto_delete` exposes `Turn off`/`Delete` (`F02`). |
| Settings | **3/5** | Strong skin cards; Storage mismatch, reversed retention, 18 px checks (`F10`, `F16`, `F21`, `F25`). |
| About | **4/5** | Honest provenance; shares full-width H1 focus ring (`F07`). |

## Top 10 Fixes

1. Keep global rail counts unchanged on opened-part pages; drop repeated sender/`Any sender` (`F01`).
2. Unmount `.panel.context-menu` on submenu `Escape`, route/tab change, or modal open (`F09`).
3. Make server-managed `auto_delete` rules read-only per DS §5.5 (`F02`).
4. Clear stale footer `Queued` on completion; split `Cancelled` from `Completed`; hide raw errors (`F03`, `F12`).
5. Stop blaming providers for local errors; add explicit `Offline` text (`F05`).
6. Reconcile Storage `62.7 MB` vs `21.8 MB` and retention field order (`F16`, `F21`).
7. Raise targets to `≥ 24×24 px` (`32 px` preferred) on checkboxes, titles, links, footer (`F10`).
8. Stabilize Details dock (`CLS ≤ 0.10`); tighten 150% scaling chrome to `236 px` (`F11`, `F15`).
9. Strip 36 routine `Completed` pills; unify `K/M` counts; align numeric headers; fix wrap (`F04`, `F06`, `F19`, `F20`).
10. Replace mascot on Archives/NFO; label view/viewer icons; trim Details repetition (`F08`, `F13`, `F14`).

## Must Not Change

- Preserved selection on `Discover → Groups → Discover` and short interaction paths (est. 2–3 clicks).
- Real UI-enqueued download metadata (`Open`, `Show in folder`) and `Queue · Stale` on HTTP 500.
- Verified active-state contrast (`5.03:1`–`17.12:1`), `2 px` focus outlines, clean mascot cutouts, zero overflow/console errors.

## 16 Skills Read & Skill-vs-DS Summary

`design-review` · `application-interface-design` · `layout-spacing` · `layout-grids` · `responsive-layout` · `typography-ui` · `component-geometry` · `iconography-ui` · `motion-ui` · `minimalist-visual-style` · `material-design-3-ui` · `dashboard-storytelling` · `analytics-chart-selection` · `analytics-validation` · `data-visualization-design` · `infographic-design`.

**Conflicts (`C1–C13`, full table in [02-RANKED-FINDINGS.md](02-RANKED-FINDINGS.md#skill-vs-design-system-disagreements)):** DS governs skin geometry, borders, glass, and density (`C1–C4`); safety, accessibility, and truthful data override DS on hero displacement (`C5`), ambiguous icons (`C6`), destructive scope (`C8`), drafts/focus (`C9`), motion (`C10`), and chart/stale disclosures (`C11–C13`).
