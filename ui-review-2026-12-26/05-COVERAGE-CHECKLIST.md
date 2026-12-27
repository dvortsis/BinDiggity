# Coverage Checklist & Verification Limitations

**Baseline:** `main` @ `43eaefc` · **Date:** `2026-12-26` · **Captures:** `151` total (`117` primary + `28` gap-fill + `6` clean extras).  
**Safety:** Isolated scratch roots under `%TEMP%\bindiggity-ui-review-2026-12-26\`, generic `alt.binaries.test.*` groups only. Zero real catalogs, downloads, or provider accounts touched.

## 1. Screens

| Screen | Status | Evidence / Note |
|---|---|---|
| Sign-in (Loopback + validation error) | ✅ Covered | `01-signin-loopback-modern-light`, `01b-signin-loopback-error` |
| Sign-in (Docker mode) | ⚠️ Not covered | `localhost:18913` health check timed out in headless pass |
| Home (rich populated & empty attempt) | ✅ Covered | `10-home-rich-modern-light`, `gap-02-home-populated-jobs`, `50-home-modern-dark`, `60-skin-*` |
| Discover — Grid (Photos, Videos, Unidentified) | ✅ Covered | `11`, `gap-14`, `gap-18`, `51`, `60-skin-*`, `clean-05` |
| Discover — Gallery | ✅ Covered | `gap-08-discover-gallery` |
| Discover — Details (Photos, Archives) | ✅ Covered | `gap-09-discover-details`, `gap-17`, `clean-02-archive-details-passwords` |
| Discover — Threaded | ✅ Covered | `gap-12-discover-threaded` (stale menu visible — documented in `F09`) |
| Discover — Grouped | ✅ Covered | `gap-13-discover-grouped-sender` (sender grouping exercised) |
| Opened-part page (from right-click menu) | ✅ Covered | `clean-06-opened-part-grid-page` (`nordic.collector@test.invalid`) |
| Preview pane (File Details) | ✅ Covered | `24-set-inspector-modern-light` |
| Set Inspector (46-member `+42` mosaic) | ⚠️ Not covered | 5 sets seeded; `Sets` toggle not reached inside automated script |
| Media Viewer (Photo) | ✅ Covered | `22-video-player-viewer` / `27-photo-viewer-modal` |
| Media Viewer (Video player — real moving playback) | ⚠️ Partial | Opened both `.avi` (`gap-15`) and `.webm` (`clean-03`); host lacks bundled FFmpeg, Chrome showed honest `"Not supported"` state |
| Groups — Your groups (Compact, Standard, Detailed) | ✅ Covered | `30`, `gap-04b`, `gap-04c`, `52`, `60-skin-*` |
| Groups — Expanded row (Settings, Crawls, Crawl a part) | ✅ Covered | `31`, `31b`, `31c` |
| Groups — All crawls | ✅ Covered | `32`, `gap-05-groups-all-crawls-populated` |
| Groups — Find groups | ✅ Covered | `33-groups-find-groups` |
| Saved views (Saved searches, Collections, Bookmarks, Watches) | ✅ Covered | `34-saved-views-modern-light` |
| Queue (real UI download, Paused, Failed, Completed, Cancelled) | ✅ Covered | `35`, `gap-03`, `clean-01-queue-real-download`, `53`, `60-skin-*` |
| Downloads — Local copies, NZB, Cache | ✅ Covered | `36`, `36b`, `36c`, `gap-06`, `54` |
| Rules & review (Rules, Hidden files, Decision history) | ✅ Covered | `37`, `37b`, `37c`, `55` |
| Settings — Appearance, Browsing, Providers, Automation, Storage, Shortcuts | ✅ Covered | `38-settings-*-modern-light`, `56-settings-modern-dark` |
| About | ✅ Covered | `39-about-modern-light`, `57-about-modern-dark` |

## 2. Overlays, Menus, Dialogs, Tooltips, Forms, Notices & Row Above Footer

| Surface | Status | Evidence / Note |
|---|---|---|
| Command Palette (`Ctrl+K`) | ✅ Covered | `28-command-palette` |
| Session menu & Activity popover | ✅ Covered | `gap-20-header-session-menu`, `28b`, `28c` |
| View options popover | ✅ Covered | `clean-04-view-options-popover` |
| Counts / facets panel | ✅ Covered | `gap-23-discover-counts-facets` |
| Right-click menus (file, set, group, header logo, rail, footer) | ✅ Covered | Exact menus recorded in `telemetry.json` & `gap-10`, `30b` |
| Shortcuts dialog (`?` / menu) | ✅ Covered | `gap-21-shortcuts-dialog` |
| Confirmation box (Empty cache) | ✅ Covered | `gap-22-confirm-empty-cache` |
| Forms (Add group, Rules, Storage retention, Sign-in) | ✅ Covered | `33`, `37`, `38-settings-storage`, `01b` |
| Notices (Undo clear selection toast, HTTP 500 stale banner, Offline) | ✅ Covered | `27b-undo-clear-selection`, `gap-24`, `41` |
| Tooltip hover | ✅ Covered | `gap-07-tooltip-hover-view-btn` |
| Sustained `Tray` / `TrayRow` above footer | ⚠️ Partial | Multi-select bar + `JumpButtons` + `Undo clear selection` above footer verified (`26`, `27b-undo-clear-selection`); long-running `Export NZB` tray row finished too fast to capture |

## 3. States

| State | Status | Evidence |
|---|---|---|
| `empty` | ✅ Covered | `02b–02g`, `gap-01-home-true-empty` |
| `loading` | ✅ Covered | `40-state-loading-skeleton` (1.8 s Fetch delay) |
| `partly loaded` | ✅ Covered | Live crawl advancing `82 → 10,209` photos + `about` counts (`11`–`24`) |
| `crawling` | ✅ Covered | Live TLS NNTP ingest running during captures (`11`–`40`) |
| `finished` | ✅ Covered | `clean-01` (`alpine-spire-vertical-study-39.jpg`), `gap-05` (`36 Completed`) |
| `error` | ✅ Covered | `01b`, `36`, `gap-03`, `gap-24` (simulated HTTP 500) |
| `offline` | ✅ Covered | `41-state-offline-mode` |
| `disabled` | ✅ Covered | `38-settings-providers` (Disabled provider), `38-settings-automation` (FFmpeg unavailable) |
| `selected` | ✅ Covered | `26-discover-multiselect-bar` (`99 selected`) |
| `hover` | ✅ Covered | `gap-07`, `24` (card action icons on hover) |
| `keyboard focus` | ✅ Covered | `80-keyboard-focus-visible` (12 Tab stops, `2 px` accent outlines) |

## 4. Skins & Palettes

| Skin | Light | Dark | Screens reviewed |
|---|---|---|---|
| Modern | ✅ | ✅ | All screens (`01`–`57`) |
| '90s Retro | ✅ | ✅ | Home, Discover, Groups, Queue (`60-skin-retro-90s-*`) |
| Minimalistic | ✅ | ✅ | Home, Discover, Groups, Queue (`60-skin-minimalistic-*`) |
| Retro-Futuristic | ✅ | ✅ | Home, Discover, Groups, Queue (`60-skin-retro-futuristic-*`) |
| Futuristic | ✅ | ✅ | Home, Discover, Groups, Queue (`60-skin-futuristic-*`) |
| Remaining 30 curated palettes (160 total combos) | ⚠️ Not covered | ⚠️ Not covered | Swatches visually checked in `38-settings-appearance`; not individually rendered |

## 5. Responsive Widths & Windows Scaling

| Width / Scaling | Status | Overflow | Notes |
|---|---|---:|---|
| `2250×1260 @ DPR 1` | ✅ | `0` | Primary review desktop |
| `1440×900 @ DPR 1` | ✅ | `0` | Home, Discover, Groups, Queue |
| `1024×768 @ DPR 1` | ✅ | `0` | Caught `F22` badge overlap & orphan toolbar wrap |
| `390×844 @ DPR 2` | ✅ | `0` | Caught `F22` Queue `Paused` clip & search placeholder cut (`70-resp-390-queue.png`) |
| `1500×840 @ DPR 1.5` (150% Win scaling) | ✅ | `0` | Caught `F15` `37%` chrome height (`~1.4` rows visible) |
| `2250×1260 @ DPR 1.5` | ✅ | `0` | Crisp DPR 1.5 scaling check |
| `320 CSS px` reflow / `200%` zoom | ⚠️ Not covered | — | Outside prompt's required width set (`2250/1440/1024/390`) |

## 6. Five Owner Flows & State Continuity

*Note: The 5 flow click counts below are **estimated interaction paths** observed across individual captures (recorded as literal notes in `capture_flows_and_extras.mjs`, not programmatically timed/executed end-to-end). Only the nav round-trip continuity row (`Discover → Groups → Discover`) was executed programmatically.*

| Flow | Est. clicks | Verification | Path | Continuity / Result |
|---|---:|---|---|---|
| Add a group by name | **3** | Estimated path | `Groups → Find groups → Follow and start` | Single-step follow & crawl observed in `33` |
| Find files by sender | **3** | Estimated path | `Discover → Any sender → type/pick/Enter` | Sender filter observed in `gap-13` / `clean-06` |
| Preview photo | **2** | Estimated path | `Discover → click card` | Opens modal (`27`); `Escape` closes |
| Download file | **2** | Estimated path | `Discover → hover Download` (`3` via viewer) | Real download verified in `clean-01` |
| Clean up (Hide + Undo) | **2** | Estimated path | `Details/Viewer → Hide → Undo toast` | `Undo clear selection` captured (`27b-undo-clear-selection`) |
| Nav round-trip (`Discover → Groups → Discover`) | — | **Executed in script** | Checkbox selection + scroll | Selection preserved (`1 → 1`) |

## 7. Motion / CLS & Measured Contrast

- **`home-to-discover`:** `CLS = 0.0000`, rAF gaps `[75, 50] ms` (PASS).
- **`inspector-toggle` (2250 px docked Details):** **`CLS = 0.4686`** (`F11` FAIL — 7→6 col reflow).
- **Interior-pixel WCAG AA contrast (`raw/pixel_contrast.json`: `746` total checks, `723` non-occluded PASS, `23` backdrop-occluded false positives):**
  - Modern Light `.rail-label` / `.rail-count` / `.primary-btn`: `5.06:1` / `5.06:1` / `5.03:1` (PASS)
  - Modern Dark `.rail-count` / `.primary-btn`: `9.09:1` / `9.73:1` (PASS)
  - Futuristic Light header (`Providers`/`Crawl`/`Local session`): `13.68–15.34:1` (PASS)
  - Futuristic Light/Dark active rail: `9.47:1` (PASS)
  - '90s Retro Light/Dark rail: `15.91–17.12:1` (PASS)
  - Minimalistic Light/Dark & Retro-Futuristic Light/Dark: `0` DOM/pixel failures (PASS)
  - **23 recorded failures disposition (unverified inside modal surfaces):** `22-video-player-viewer` (`7`), `27-photo-viewer-modal` (`7`), and `28-command-palette` (`9`) all sampled dimmed background page text (`#161b30` / `#535a6e` against `#393b44`–`#3b3d46` scrim behind the open overlay, `ratio 1.53–1.60`). These are **backdrop-occlusion false positives**, not live foreground failures; interior text contrast *inside* those open overlays remains **not covered** by pixel sampling.

## 8. Earlier-Audit Re-Verification Summary

- **Fixed / settled (NOT repeated):** Transparent mascot cutouts (zero dark square boxes across all 5 skins), subtle `1 px` destructive confirmation border (`gap-22`), `Include`/`Exclude` filter labels, `Queue · Stale` retention on HTTP 500 (`gap-24`), zero horizontal page overflow, zero console errors, zero broken `<img>` tags.
- **Still visibly present:** `F-049` (manual menus/dialogs/viewer uncovered `F09` stuck context menu & `F10` `18×18 px` targets); Original §6 (double tab/filter bar style mix on Groups, `Find groups` wrapped count, raw lowercased subject in Details pane).

## 9. Not Covered / Honest Limitations & Why

- **True 166M-post catalog on encrypted exFAT:** Review used isolated synthetic roots (~10–25K live ingested files + 166M-scale display counts) per prompt safety rule; real latency/lock behavior was audited separately in `audit-report-2026-12-26-daily-use/`.
- **Real WebView2 window (`BinDiggity.exe`) & screen reader (NVDA/Narrator) & `forced-colors: active`:** Automated Chrome CDP cannot drive NVDA announcements or WebView2 native titlebar/tray chrome.
- **Docker Sign-in Gate:** Health check on `http://localhost:18913` timed out in the automated pass.
- **Real moving video playback:** Host lacks bundled `ffmpeg.exe`; WebM/AVI both displayed the honest unsupported fallback.
- **46-member Set Inspector (`+42` mosaic) & sustained `TrayRow` export bar:** Not captured in this pass.
- **30 curated palettes (160 total skin×palette combos):** Checked as swatches only.
- **Open overlay interiors (pixel contrast) & Sign-in saved Light preference:** Pixel sampling checked occluded background text behind `22-video-player-viewer`, `27-photo-viewer-modal`, and `28-command-palette` (23 false positives); contrast inside those open overlays and Sign-in behavior with an explicitly saved Light preference were not verified.
- **Synthetic `durable_jobs` fixture rows:** Seeded download rows initially included a `filename` key rejected by Rust deserialization (`gap-03`); re-verified live UI-enqueued download (`clean-01`) so genuine download rows are NOT misattributed as a defect.
