# BinDiggity UI/UX Review Scripts

Repeatable scripts used to produce the `2026-12-26` visual UX/UI review on isolated synthetic data (`alt.binaries.test.*` only — zero real catalogs, downloads, or provider accounts).

## Files

| Script | Purpose |
|---|---|
| `run_ui_review.ps1` | End-to-end orchestrator (init isolated roots → start TLS NNTP sim → seed → capture → pixel contrast → annotate → mockups → clean teardown). |
| `nntp_review_sim.py` | Dual-provider TLS NNTP simulator serving 26 generic `alt.binaries.test.*` groups, varied-aspect sample JPGs, GIF, WebM, MJPEG AVI, ZIP, and NFO. |
| `seed_review_fixture.py` | Seeds schema-v21 synthetic rich catalog (long names, 166M-scale group counts, 26 groups, 74 photos, 12 videos, 8 archives w/ encrypted members & passwords, 6 unidentified, 5 sets, 4 local copies, 13 jobs, rules, saved views, backup receipts). Refuses any path that does not contain `bindiggity-ui-review`. |
| `capture_ui_review.mjs` | Primary Chrome CDP runner (117 screenshots across screens, Modern Light/Dark, all 4 other skins Light/Dark, 2250/1440/1024/390 px + 150% Windows scaling, keyboard focus, motion/CLS, DOM contrast/target/overflow telemetry). |
| `capture_flows_and_extras.mjs` | Supplemental pass (28 screenshots: empty Discover, populated Home/Queue/All crawls/Local copies, Compact/Detailed Groups, Gallery/Details/Threaded/Videos/Archives/Unidentified, Video Player, Session menu, Shortcuts dialog, Confirm Empty cache, Counts panel, simulated 500 error, 5 click-count flows). |
| `capture_clean_extras.mjs` | Clean pass without triggering the submenu context-menu bug (real UI-enqueued Download, clean Archives, WebM viewer, View options popover, copy badges, opened-part page from right-click menu). |
| `verify_pixel_contrast.py` | Pillow pixel-sampling WCAG AA contrast verifier for gradients, glass, and translucent surfaces. |
| `annotate_findings.py` | Draws crisp callout rectangles, numbered labels, and top caption bars onto every finding screenshot (`annotations_spec.json`). |
| `render_mockups.mjs` | Renders the 5 Before/After HTML/CSS mockups following `BINDIGGITY_DESIGN_SYSTEM.md` Modern Light tokens via headless Chrome + Pillow composites. |

## Prerequisites
- Built release binaries: `target/release/bindiggity-app.exe` and `target/release/bindiggity-media-worker.exe`
- Built frontend: `frontend/dist`
- Node 22+, Python 3.11+ (`Pillow`, `numpy`, `cryptography`), Google Chrome

## Run
```powershell
pwsh -File ui-review-2026-12-26/scripts/run_ui_review.ps1
```
