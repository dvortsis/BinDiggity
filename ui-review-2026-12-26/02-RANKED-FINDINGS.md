# Ranked Visual UX/UI Findings (`F01–F26`)

**Baseline:** `main` @ `43eaefc` · **Date:** `2026-12-26` · **Total real defects:** **26** (`5 Blocking`, `16 Important`, `5 Polish` · `8 High`, `14 Medium`, `4 Low`).

## Scoring Rubric

`Score = (Frequency × Pain) / Effort` (each `1–5`; effort is an estimate from rendered review; **High ≥ 8.0**, **Medium 3.0–7.9**, **Low < 3.0**). `design-review` severity (`Blocking`, `Important`, `Polish`) is tracked independently of arithmetic. Findings below are ordered **strictly descending by score** (ties ordered by severity and breadth).

| Rank | ID | Finding | Score | Priority | Severity |
|---:|---|---|---:|---|---|
| 1 | [F01](#f01) | Opened-part page makes the catalog appear to shrink | 12.5 | High | Blocking |
| 2 | [F02](#f02) | Server-managed `auto_delete` rule appears editable | 10.0 | High | Blocking |
| 3 | [F03](#f03) | Completed downloads keep stale `Queued` message in footer | 10.0 | High | Important |
| 4 | [F07](#f07) | Programmatic H1 focus ring stretches across ~400 px flex width | 10.0 | High | Polish |
| 5 | [F05](#f05) | Local failures blame providers and Offline omits text label | 8.0 | High | Blocking |
| 6 | [F04](#f04) | Green `Completed` pills repeated on all 36 normal crawl rows | 8.0 | High | Important |
| 7 | [F06](#f06) | Groups Standard mixes `24.8M` with `812,400` and repeats zeroes | 8.0 | High | Important |
| 8 | [F08](#f08) | Archive rows and `.nfo` tiles display mascot head artwork | 8.0 | High | Important |
| 9 | [F09](#f09) | Stuck context menu survives Escape/navigation and overlaps dialogs | 6.7 | Medium | Blocking |
| 10 | [F10](#f10) | `18×18 px` checkboxes and `20–21 px` links fall below `24×24 px` | 6.7 | Medium | Important |
| 11 | [F11](#f11) | Docking Details pane squeezes grid 7→6 cols (`CLS = 0.4686`) | 6.7 | Medium | Important |
| 12 | [F12](#f12) | Queue obscures unresolved identity, leaks serde errors, groups Cancelled in Finished | 5.3 | Medium | Important |
| 13 | [F16](#f16) | Storage displays `62.7 MB` vs `21.8 MB` unexplained | 5.0 | Medium | Blocking |
| 14 | [F13](#f13) | Unlabeled view-toggle, viewer, and thumbnail-size controls | 5.0 | Medium | Important |
| 15 | [F14](#f14) | Details pane repeats filename 3× and shows routine status & File ID | 5.0 | Medium | Important |
| 16 | [F15](#f15) | 150% Windows scaling spends ~310 px (37%) on chrome | 5.0 | Medium | Important |
| 17 | [F17](#f17) | Wide 2250 px rows leave 500–1,200 px label-to-control gaps | 4.5 | Medium | Important |
| 18 | [F18](#f18) | 18-item file menu repeats Open variants & crowds shortcut text | 4.0 | Medium | Important |
| 19 | [F21](#f21) | Stacked retention cards reverse Newsgroup & Days field order | 4.0 | Medium | Important |
| 20 | [F19](#f19) | Find groups wraps `46 unidentified` & repeats `Followed`/`Unfollow` | 4.0 | Medium | Polish |
| 21 | [F20](#f20) | Uppercase left-aligned headers sit above numeric columns | 4.0 | Medium | Polish |
| 22 | [F22](#f22) | Compact widths clip Queue tabs & overlap collapsed rail badge | 3.0 | Medium | Important |
| 23 | [F23](#f23) | Sign-in renders dark on fresh launch & exposes raw error text | 2.0 | Low | Important |
| 24 | [F25](#f25) | High Contrast swatches mimic selection while Skin Light is active | 2.0 | Low | Polish |
| 25 | [F26](#f26) | `'90s Retro` duplicates tagline & Home hero displaces active work | 2.0 | Low | Polish |
| 26 | [F24](#f24) | Empty first-run catalog renders full live filter toolbar above setup | 1.5 | Low | Important |

---

## High Priority (`Score ≥ 8.0`)

<a id="f01"></a>
### F01 — Opened-part page makes the catalog appear to shrink
**High · Score: 12.5 (`5 × 5 / 2`) · Blocking**  
**Screen / Skin / Width:** Discover → opened sender Grid · Modern Light · `2250×1260` · Clean fixture  
**Skill & Principle:** `analytics-validation` (scope integrity & truthful aggregation); DS §§3.11, 3.13  
**Evidence:** `Failed` — Interactive runtime exercise & rendered visual observation (`clean-06-opened-part-grid-page.png`)

![F01 Opened-part scope](screenshots/annotated/F01-opened-part-scope.png)

- **Why it matters to this user:** Opening `nordic.collector@test.invalid` drops left-rail counts from `10,209 / 5,081 / 5,075` to `11 / 2 / 1`, making a growing 166M-scale catalog look wiped or destructively filtered.
- **Every affected place:** Left-rail `.rail-count`, category tab counts on opened-part page, `Any sender` pill, repeated sender line on every card. Ordinary Discover also duplicates identical rail and tab counts.
- **Concrete fix:** Bind `.rail-count` exclusively to the parent global catalog scope (`10,209 / 5,081 / 5,075`). Bind opened-part tabs to the scoped query (`11 / 2 / 1`). Add a `14 px` muted subtitle `"Files from this sender"`. Hide `Any sender` and omit the repeated sender line on cards while sender is immutable page scope. Suppress duplicate tab counts when they match the rail scope verbatim.

---

<a id="f02"></a>
### F02 — Server-managed `auto_delete` rule appears editable
**High · Score: 10.0 (`2 × 5 / 1`) · Blocking**  
**Screen / Skin / Width:** Rules & review → Rules · Modern Light · `2250×1260`  
**Skill & Principle:** `application-interface-design` (truthful affordances & consequential actions); DS §5.5  
**Evidence:** `Failed` — Rendered visual observation & spec inspection (`37-rules-modern-light.png`)

![F02 Read-only rules editable](screenshots/annotated/F02-readonly-rules-editable.png)

- **Why it matters to this user:** Showing `Turn off` and `Delete` on a server-managed `auto_delete` policy implies user edit authority that DS §5.5 explicitly designates read-only.
- **Every affected place:** Observed `auto_delete` row (`Delete the download of files whose subject contains "obsolete-temp"`), plus copy on `group_exclude` (`"Group Exclude"`) and singleton group (`"1 rule for one file each"`).
- **Concrete fix:** Gate all rule actions with a shared `isEditableRuleAxis()` helper. For `auto_delete`, `group_exclude`, and unknown axes, remove toggle, delete, author, and add-exception buttons and display `"Managed by server"` in `14 px` muted text with a `16 px` lock icon. Fix wording to `"Exclude group"` and `"1 rule applies to one file"`.

---

<a id="f03"></a>
### F03 — Completed downloads keep stale `Queued` message in footer
**High · Score: 10.0 (`5 × 4 / 2`) · Important**  
**Screen / Skin / Width:** Queue & persistent footer · Modern Light · `2250×1260`  
**Skill & Principle:** `application-interface-design` (immediate feedback & truthful lifecycle state); DS §§3.11, 5.4  
**Evidence:** `Failed` — Interactive runtime exercise & rendered visual observation (`clean-01-queue-real-download.png`)

![F03 Stale Queued footer](screenshots/annotated/F03-stale-queued-footer.png)

- **Why it matters to this user:** The file is visibly finished (`Open` / `Show in folder`), yet the footer still reads `"Queued alpine-spire-vertical-study-39.jpg"`, forcing cross-checking.
- **Every affected place:** Persistent footer live status region (`JobStatusMessage`) after UI-enqueued downloads complete.
- **Concrete fix:** Key transient footer messages by `job_id` + lifecycle revision. Replace `"Queued {filename}"` with `"Downloaded {filename}"` (`16 px` success icon, `#17703E`) immediately on terminal success, clear after `4,000 ms`, and restore the live aggregate queue summary. Cancel superseded timers.

---

<a id="f07"></a>
### F07 — Programmatic H1 focus ring stretches across ~400 px flex width
**High · Score: 10.0 (`5 × 2 / 1`) · Polish**  
**Screen / Skin / Width:** All screens, all 5 skins Light & Dark · Modern Light · `2250×1260`  
**Skill & Principle:** `component-geometry` & `design-review` (focus clearly identifies target); DS §§3.5, 3.9  
**Evidence:** `Failed` — Rendered visual observation & keyboard exercise (`11-discover-photos-grid-modern-light.png`)

![F07 Oversized H1 focus ring](screenshots/annotated/F07-oversized-h1-focus-ring.png)

- **Why it matters to this user:** Every navigation draws a ~`380–400 px` orange outline around empty whitespace beside the page title (and includes `'90s Retro`'s `//////` stripe), looking like an oversized input box.
- **Every affected place:** `.page-header h1` on Home, Discover, Groups, Saved views, Queue, Downloads, Rules & review, Settings, and About across all 5 skins.
- **Concrete fix:** Set `.page-header h1 { inline-size: fit-content; max-inline-size: 100%; flex: 0 1 auto; }` and `.page-header h1:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; border-radius: 4px; }`. Move decorative stripes outside the focusable `<h1>` text box.

---

<a id="f05"></a>
### F05 — Local failures blame providers and Offline omits text label
**High · Score: 8.0 (`4 × 4 / 2`) · Blocking**  
**Screen / Skin / Width:** Downloads → Local copies & global header · Modern Light · `2250×1260` (plus `41-state-offline-mode.png`)  
**Skill & Principle:** `application-interface-design` (actionable errors & non-color status); DS §§3.5, 5.4  
**Evidence:** `Failed` — Rendered visual observation (`36-downloads-local-copies.png`, `41-state-offline-mode.png`)

![F05 Connectivity truth](screenshots/annotated/F05-connectivity-truth.png)

- **Why it matters to this user:** Local catalog/jobs errors send the user troubleshooting healthy Usenet providers, while Offline mode relies on an amber triangle beside `"2 of 3 enabled"` with no text saying `"Offline"`.
- **Every affected place:** Downloads → Local copies failure copy; global header Providers widget in Offline mode (`41-state-offline-mode.png`).
- **Concrete fix:** Map error messages by failed operation: for local reads show `"Couldn't load local downloads. Try again."` with a `32 px` Retry button (mention providers only on confirmed remote failures). In Offline mode render `"Offline · 2 of 3 enabled"` with `16 px` warning icon and `warning` (`#7F4E00`) / high-contrast dark-chrome text. Keep `"Offline"` visible at narrow widths before dropping counts.

---

<a id="f04"></a>
### F04 — Green `Completed` pills repeated on all 36 normal crawl rows
**High · Score: 8.0 (`4 × 2 / 1`) · Important**  
**Screen / Skin / Width:** Groups → All crawls · Modern Light · `2250×1260`  
**Skill & Principle:** `dashboard-storytelling` (exception salience); DS §3.11 (status only when news)  
**Evidence:** `Failed` — Rendered visual observation (`gap-05-groups-all-crawls-populated.png`)

![F04 Crawl completed badges](screenshots/annotated/F04-crawl-completed-badges.png)

- **Why it matters to this user:** When scanning live crawls, 36 bright green `Completed` pills create a wall of noise that hides the paused, waiting, and failed crawls that need action.
- **Every affected place:** Groups → All crawls history and expanded group → Crawls tab.
- **Concrete fix:** Render routine `Completed` rows as plain `14 px` muted (`#535A6E`) text or relative completion time with no pill/background. Reserve pill styling + `16 px` icon (`4 px` gap) exclusively for `Running`, `Waiting`, `Paused`, and `Failed`.

---

<a id="f06"></a>
### F06 — Groups Standard mixes `24.8M` with `812,400` and repeats zeroes
**High · Score: 8.0 (`4 × 2 / 1`) · Important**  
**Screen / Skin / Width:** Groups → Your groups (Standard) · Modern Light · `2250×1260`  
**Skill & Principle:** `analytics-validation` & `typography-ui` (consistent comparison); DS §3.11  
**Evidence:** `Failed` — Rendered visual observation (`30-groups-your-groups-modern-light.png`)

![F06 Group mixed counts and zeroes](screenshots/annotated/F06-group-mixed-counts-zeroes.png)

- **Why it matters to this user:** In `alt.binaries.test.crawl.slow`, `24.8M`, `4.2M`, `812,400`, and `2.1M` mix two scales on one line; empty groups repeat `0` across 3–4 columns, slowing visual scanning of 26+ groups.
- **Every affected place:** Groups Standard rows; shared `CompactCount` usage in Compact, Detailed, and Find groups.
- **Concrete fix:** Apply one `CompactCount` formatter above `1,000` (`24.8M`, `4.2M`, `812.4K`, `2.1M`), exposing exact values on hover/focus/accessible name. Render confirmed zero as muted `—` (`aria-label="0 files"`). Right-align with `font-variant-numeric: tabular-nums`.

---

<a id="f08"></a>
### F08 — Archive rows and `.nfo` tiles display mascot head artwork
**High · Score: 8.0 (`4 × 2 / 1`) · Important**  
**Screen / Skin / Width:** Discover → Archives Details & Unidentified Grid · Modern Light · `2250×1260`  
**Skill & Principle:** `iconography-ui` (semantic differentiation); direct DS §3.10 violation  
**Evidence:** `Failed` — Rendered visual observation & spec inspection (`clean-02-archive-details-passwords.png`, `gap-18-discover-unidentified.png`)

![F08 Mascot in archive results](screenshots/annotated/F08-mascot-in-archive-results.png)

- **Why it matters to this user:** Every `RAR`, `ZIP`, `7Z` row and every `.nfo` tile repeats the gopher mascot head, directly violating DS §3.10 (*"never appear in results, job rows or viewer chrome"*) and making distinct file types look identical.
- **Every affected place:** Archive Details rows (`RAR`, `ZIP`, `7Z`), archive grid placeholders, and `.nfo` tiles in Unidentified Grid (`gap-18-discover-unidentified.png`).
- **Concrete fix:** Replace with a shared non-mascot `FileTypeIcon` resolver: `20×20 px` monochrome glyph in table rows, `32×32 px` glyph on `surfaceAlt` (`#F0F1F6`) tiles, plus uppercase extension label (`12 px` semibold, `muted` `#535A6E`).

---

## Medium Priority (`Score 3.0–7.9`)

<a id="f09"></a>
### F09 — Stuck context menu survives Escape/navigation and overlaps dialogs
**Medium · Score: 6.7 (`4 × 5 / 3`) · Blocking**  
**Screen / Skin / Width:** Discover Details → submenu → Escape → everywhere · Modern Light · `2250×1260`  
**Skill & Principle:** `application-interface-design` (overlay ownership, Escape ordering, focus restoration); DS §§3.2, 3.5, 3.11  
**Evidence:** `Failed` — Interactive runtime exercise & rendered visual observation (`gap-10` through `gap-25`, shown on `gap-22-confirm-empty-cache.png`)

![F09 Stuck context menu overlay](screenshots/annotated/F09-stuck-context-menu-overlay.png)

- **Why it matters to this user:** Right-clicking a file, opening the `"Open in grid view"` submenu, and pressing `Escape` leaves the parent `.panel.context-menu` frozen open across view/tab/route switches and even obscuring the destructive `Empty cache` confirmation box (`gap-22`) and `Queue` error notice (`gap-24`).
- **Every affected place:** Observed persisting over Details, Threaded, Grid, Videos, Archives, Unidentified, Downloads Cache Confirm, Counts panel, Video Viewer, Shortcuts dialog, Queue 500 state, and Session menu.
- **Concrete fix:** Bind `.panel.context-menu` to one `OverlayManager` keyed by `(route, query, view, originItemId)`. Dismiss the entire menu chain synchronously on outside click, route/tab/view change, modal open, or row unmount. Ensure `Escape` closes the topmost menu cleanly without leaving stale `:popover-open` nodes in the DOM.

---

<a id="f10"></a>
### F10 — `18×18 px` checkboxes and `20–21 px` links fall below `24×24 px`
**Medium · Score: 6.7 (`5 × 4 / 3`) · Important**  
**Screen / Skin / Width:** Discover, Settings, Groups, Footer · Modern Light · `2250×1260`  
**Skill & Principle:** `component-geometry` & `application-interface-design` (WCAG 2.2 SC 2.5.8 target size); DS §3.5  
**Evidence:** `Failed` — Automated bounding-box measurement (`38-settings-automation-modern-light.png` & telemetry)

![F10 Small 18px targets](screenshots/annotated/F10-small-18px-targets.png)

- **Why it matters to this user:** Repeated selection and toggle work relies on tiny `18×18 px` inputs and `20–21 px` tall text buttons, demanding excessive pointer precision on a wide desktop monitor.
- **Every affected place:** Discover Grid cards (`28+`) & Select all (`18×18`), Settings → Automation (`15×` `18×18`), Storage (`3×` `18×18`), Providers (`3×` `18×18`), Appearance (`2×` `18×18`), Groups expanded Settings (`2×` `18×18`), `a.footer-item.footer-jobs` (`20 px` high), `.file-title` (`21 px` high), expanded-group `.link-button` (`21 px` high).
- **Concrete fix:** Keep the `18 px` visual checkbox inside a non-overlapping `.checkbox-target` label sized `min-inline-size: 32px; min-block-size: 32px;` (`24×24 px` minimum in dense rows; `44×44 px` under `@media (pointer: coarse)`). Give `.file-title`, `.link-button`, and `.footer-jobs` `display: inline-flex; align-items: center; min-block-size: 24px;` (`32 px` preferred).

---

<a id="f11"></a>
### F11 — Docking Details pane squeezes grid 7→6 cols (`CLS = 0.4686`)
**Medium · Score: 6.7 (`5 × 4 / 3`) · Important**  
**Screen / Skin / Width:** Discover Grid + Details dock · Modern Light · `2250×1260`  
**Skill & Principle:** `motion-ui` & `layout-grids` (positional continuity, CLS ≤ 0.10); DS §§3.11, 5.1  
**Evidence:** `Failed` — Interactive runtime exercise & `PerformanceObserver` CLS measurement (`24-set-inspector-modern-light.png`)

![F11 Inspector dock reflow CLS](screenshots/annotated/F11-inspector-dock-reflow-cls.png)

- **Why it matters to this user:** Opening Details triggers a `0.4686` layout shift (nearly 5× the `0.10` threshold), reflowing 7 columns to 6 and displacing the photos the user was scanning.
- **Every affected place:** Opening and closing the docked Details pane across Grid views.
- **Concrete fix:** At `2250 px`, reserve `minmax(0, 1fr) 480px` with `12 px` gutter keeping 7 columns where card width stays `≥ 192 px`. Otherwise anchor the active file ID + viewport offset before reflow and restore immediately after. Never animate grid-track width. Target active-card shift `≤ 4 px` and `CLS ≤ 0.10`.

---

<a id="f12"></a>
### F12 — Queue obscures unresolved identity, leaks serde errors, groups Cancelled in Finished
**Medium · Score: 5.3 (`4 × 4 / 3`) · Important**  
**Screen / Skin / Width:** Queue (+ Home Recent activity) · Modern Light · `2250×1260`  
**Skill & Principle:** `application-interface-design` (meaningful identity & recoverable errors); DS §5.4  
**Evidence:** `Failed` — Rendered visual observation (`gap-03-queue-populated.png`, `gap-02-home-populated-jobs.png`)

![F12 Queue identity and cancelled](screenshots/annotated/F12-queue-identity-and-cancelled.png)

- **Why it matters to this user:** Cancelled jobs appear inside `Finished` with a `Retry` button, unresolved jobs display only bare `"Download"`, and raw Rust `serde` diagnostics leak directly into red alert boxes. *(Verified: genuine UI-enqueued downloads DO show filename, folder, size, `Open`, and `Show in folder`.)*
- **Every affected place:** Queue `Finished` group, unresolved download rows, error boxes on Queue and Home Recent activity.
- **Concrete fix:** Split terminal sections into `Completed (N)` and `Cancelled (N)`. Label cancelled retry `"Download again"`. Fall back to `"Download · Job #{job_id}"` when no filename resolves. Replace raw parser errors with `"Couldn't read this job's details."` + collapsed `"Technical details"` disclosure.

---

<a id="f16"></a>
### F16 — Storage displays `62.7 MB` vs `21.8 MB` unexplained
**Medium · Score: 5.0 (`2 × 5 / 2`) · Blocking**  
**Screen / Skin / Width:** Settings → Storage · Modern Light · `2250×1260`  
**Skill & Principle:** `analytics-validation` (comparable measures & disclosed scope); DS §5.4  
**Evidence:** `Failed` — Rendered visual observation (`38-settings-storage-modern-light.png`)

![F16 Storage catalog size mismatch](screenshots/annotated/F16-storage-catalog-size-mismatch.png)

- **Why it matters to this user:** On a ~60 GB live catalog, seeing `Catalog: 62.7 MB` beside `Catalog now: 21.8 MB` and `about 21.8 MB now` (a ~3× difference) with zero explanation makes compaction and backup decisions risky.
- **Every affected place:** `Space used`, `Backups`, and `Give space back to the disk` cards on Settings → Storage.
- **Concrete fix:** Add a `14 px` muted scope line directly beneath each figure naming the exact included files and snapshot source (e.g., `"All catalog files incl. WAL & index"` vs `"Main SQLite database file"` — verified from backend, never guessed), or use one shared snapshot if identical.

---

<a id="f13"></a>
### F13 — Unlabeled view-toggle, viewer, and thumbnail-size controls
**Medium · Score: 5.0 (`5 × 3 / 3`) · Important**  
**Screen / Skin / Width:** Discover toolbar, Media Viewer, View options · Modern Light · `2250×1260`  
**Skill & Principle:** `iconography-ui` (discoverability & visible state); DS §§3.5, 3.11  
**Evidence:** `Failed` — Rendered visual observation (`clean-04-view-options-popover.png`, `22-video-player-viewer.png`)

![F13 Unlabeled view controls](screenshots/annotated/F13-unlabeled-view-controls.png)

- **Why it matters to this user:** 4 similar icon-only view toggles (`Grid`, `Gallery`, `Details`, `Threaded`), 4 icon-only viewer controls (slideshow, fullscreen, fit/dock, pop-out), and a thumbnail slider with no current label force trial-and-error.
- **Every affected place:** Discover toolbar (`11`, `clean-04`), Photo/Video Viewer header (`22`, `clean-03`).
- **Concrete fix:** At `≥ 1440 px`, render `16 px` icon + `14 px` visible label (`Grid`, `Gallery`, `Details`, `Threaded`, `Slideshow`, `Fit`, `Open window`), `32 px` min height. Display live slider value output (`"Medium · 224 px"` or exact px) next to `Thumbnail size`.

---

<a id="f14"></a>
### F14 — Details pane repeats filename 3× and shows routine status & File ID
**Medium · Score: 5.0 (`5 × 2 / 2`) · Important**  
**Screen / Skin / Width:** Discover → Details pane · Modern Light · `2250×1260`  
**Skill & Principle:** `application-interface-design` & `typography-ui` (progressive disclosure); DS §3.11  
**Evidence:** `Failed` — Rendered visual observation (`24-set-inspector-modern-light.png`)

![F14 Details pane repetition](screenshots/annotated/F14-details-pane-repetition.png)

- **Why it matters to this user:** Repeats `alpine-spire-vertical-study-39.jpg` in the header, table row, and raw subject; shows routine `Completeness: Complete`, `Availability: Available`, and `File ID: 39`, crowding real actions.
- **Every affected place:** File Details right pane header + metadata table.
- **Concrete fix:** Show filename once as an `18 px` semibold heading. List only Sender, Posted, Size, and Group (`104 px` label column, `12 px` gap). Suppress routine `Complete`/`Available` rows (show exceptions only). Move `File ID` and raw `Subject` into a collapsed `32 px` `"Technical details"` disclosure.

---

<a id="f15"></a>
### F15 — 150% Windows scaling spends ~310 px (37%) on chrome
**Medium · Score: 5.0 (`5 × 3 / 3`) · Important**  
**Screen / Skin / Width:** Discover Grid · Modern Light · `1500×840 @ DPR 1.5` (2250×1260 physical)  
**Skill & Principle:** `responsive-layout` (content priority on shorter heights); DS §§3.1, 3.11  
**Evidence:** `Failed` — Rendered visual observation & viewport measurement (`70-resp-win150-1500x840-discover.png`)

![F15 Win150 chrome height](screenshots/annotated/F15-win150-chrome-height.png)

- **Why it matters to this user:** At 150% Windows scaling, the stacked top bar, page title, tab strip, filter row, and footer leave barely `1.4` rows of photos above the fold.
- **Every affected place:** Shell chrome + Discover header stack when `max-height: 900px`.
- **Concrete fix:** Under `@media (min-width: 1280px) and (max-height: 900px)`, tighten app header to `60 px`, page header to `48 px`, tabs to `40 px`, query row to `44 px`, footer to `32 px`, vertical gaps to `12 px` total (`≤ 236 px` chrome, **`+74 px` recovered**). Keep text/target floors intact.

---

<a id="f17"></a>
### F17 — Wide 2250 px rows leave 500–1,200 px label-to-control gaps
**Medium · Score: 4.5 (`3 × 3 / 2`) · Important**  
**Screen / Skin / Width:** Settings, Groups expanded, Saved views, Rules, Local copies · Modern Light · `2250×1260`  
**Skill & Principle:** `layout-spacing` & `layout-grids` (Gestalt proximity & readable measure); DS §§3.11, 4.2  
**Evidence:** `Failed` — Rendered visual observation (`38-settings-browsing-modern-light.png`, `31-groups-row-expanded-settings.png`, `31c`, `34`, `37`, `gap-06`)

![F17 Wide form proximity gaps](screenshots/annotated/F17-wide-form-proximity-gaps.png)

- **Why it matters to this user:** Full-width `justify-content: space-between` stretches labels and dropdowns/buttons across `2,000 px`, making it hard to trace which control belongs to which label, while progress bars stretch `750–900 px` wide.
- **Every affected place:** `.setting-row` (Settings → Browsing/Automation, Groups expanded Settings), Saved views, Rules rows, `Crawl a part` & `All crawls` progress bars, and `Downloads → Local copies` `Open folder` button (`gap-06`).
- **Concrete fix:** Set `.setting-row` to `display: grid; grid-template-columns: minmax(16rem, 32rem) minmax(12rem, 24rem); gap: 24px; justify-content: start; max-inline-size: 920px;`. Cap `.crawl-progress` at `min(100%, 320px)`. Put `Local copies` path + `Open folder` in `.path-action-row` (`minmax(0, 1fr) auto; gap: 12px; max-inline-size: 960px; overflow-wrap: anywhere;`).

---

<a id="f18"></a>
### F18 — 18-item file menu repeats Open variants & crowds shortcut text
**Medium · Score: 4.0 (`4 × 2 / 2`) · Important**  
**Screen / Skin / Width:** Discover Details right-click menu · Modern Light · `2250×1260`  
**Skill & Principle:** `application-interface-design` (command hierarchy); DS §§3.11–3.13  
**Evidence:** `Failed` — Interactive menu inventory & rendered visual observation (`gap-10-context-menu-details-row.png`)

![F18 Context menu hierarchy](screenshots/annotated/F18-context-menu-hierarchy.png)

- **Why it matters to this user:** Four adjacent `Open` rows plus 14 flat items create a tall menu with crowded inline shortcut text (`Open in the viewerClick`, `Wide navigation[`).
- **Every affected place:** File/set context menu (`.panel.context-menu`), rail menu shortcut spacing.
- **Concrete fix:** Group cleanly to `Preview`, `Open viewer`, `Open in ›` (Grid/Gallery + sender/group/branch), `Download`, `Download with preset…`, `Export NZB`, `Filter ›`, `Select`, `Organize ›`, `Copy ›`, `Remove from catalog…`. Use `.context-menu-item` grid (`minmax(0, 1fr) max-content; column-gap: 16px; min-block-size: 32px;`) and `max-block-size: calc(100dvh - 16px); overflow-y: auto;`.

---

<a id="f21"></a>
### F21 — Stacked retention cards reverse Newsgroup & Days field order
**Medium · Score: 4.0 (`2 × 2 / 1`) · Important**  
**Screen / Skin / Width:** Settings → Storage · Modern Light · `2250×1260`  
**Skill & Principle:** `application-interface-design` (consistency in consequential forms); DS §3.11  
**Evidence:** `Failed` — Rendered visual observation (`38-settings-storage-modern-light.png`)

![F21 Retention reversed field order](screenshots/annotated/F21-retention-reversed-field-order.png)

- **Why it matters to this user:** Reversing field sequence between two stacked deletion cards (`Newsgroup | Keep days` vs `Older than days | Newsgroup`) invites operating on the wrong group or age cutoff.
- **Every affected place:** `Remove old posts automatically` and `Remove old posts now` cards.
- **Concrete fix:** Share a `RetentionScopeFields` component using `grid-template-columns: minmax(16rem, 28rem) 10rem; gap: 16px;` with **Newsgroup first, Days second** in both cards. Restate `"Remove posts older than {days} days from {group}."` inside the confirmation.

---

<a id="f19"></a>
### F19 — Find groups wraps `46 unidentified` & repeats `Followed`/`Unfollow`
**Medium · Score: 4.0 (`4 × 2 / 2`) · Polish**  
**Screen / Skin / Width:** Groups → Find groups · Modern Light · `2250×1260`  
**Skill & Principle:** `layout-grids` & `layout-spacing` (alignment & concise state); DS §3.11  
**Evidence:** `Failed` — Rendered visual observation (`33-groups-find-groups.png`)

![F19 Find groups wrap and dupe](screenshots/annotated/F19-find-groups-wrap-and-dupe.png)

- **Why it matters to this user:** Wrapped counts break row rhythm across a long directory, and a peach `Followed` pill duplicates the adjacent `Unfollow` button.
- **Every affected place:** Groups → Find groups rows; double stacked tab/filter bars in `Groups → Your groups`.
- **Concrete fix:** Use `.group-main { min-inline-size: 0; display: grid; grid-template-columns: minmax(0, 1fr) max-content max-content; column-gap: 16px; }`, add `.group-type-count { white-space: nowrap; font-variant-numeric: tabular-nums; }`, drop the `Followed` pill when `Unfollow` is visible, and separate destination tabs from status filters by `12 px`.

---

<a id="f20"></a>
### F20 — Uppercase left-aligned headers sit above numeric columns
**Medium · Score: 4.0 (`4 × 1 / 1`) · Polish**  
**Screen / Skin / Width:** Downloads → Cache, Settings → Providers, Discover Details · Modern Light · `2250×1260`  
**Skill & Principle:** `typography-ui` & `analytics-validation` (numeric alignment)  
**Evidence:** `Failed` — Rendered visual observation (`36c-downloads-cache.png`, `38-settings-providers-modern-light.png`, `gap-09-discover-details.png`)

![F20 Numeric header alignment](screenshots/annotated/F20-numeric-header-alignment.png)

- **Why it matters to this user:** Left-aligned headers (`ENTRIES`, `USED`, `LIMIT`, `CONNECTIONS`) break quick vertical comparison over numeric data.
- **Every affected place:** Downloads → Cache table, Settings → Providers table, Discover Details numeric columns.
- **Concrete fix:** Add `[data-align="numeric"] { text-align: end; font-variant-numeric: tabular-nums; padding-inline: 12px; }` on both `<th>` and `<td>` for every numeric column.

---

<a id="f22"></a>
### F22 — Compact widths clip Queue tabs & overlap collapsed rail badge
**Medium · Score: 3.0 (`3 × 3 / 3`) · Important**  
**Screen / Skin / Width:** Discover & Queue · Modern Light · `1024×768` & `390×844`  
**Skill & Principle:** `responsive-layout` & `component-geometry` (unobstructed reflow); DS §§3.1, 3.11  
**Evidence:** `Failed` — Rendered visual observation (`70-resp-1024-discover.png`, `70-resp-390-queue.png`)

![F22 Compact width clipping](screenshots/annotated/F22-compact-width-clipping.png)

- **Why it matters to this user:** At `1024 px` the `Rules` badge `1` overlaps the sliders icon, `Group by`/`Sort` form an orphan right-aligned row, and `Providers` hides its count while `Crawl` keeps text. At `390 px`, `Paused` is clipped with a thick scrollbar and the search placeholder ends mid-phrase (`"Search files and"`).
- **Every affected place:** Collapsed rail badge, Discover toolbar at `1024 px`, header widget condensation, Queue tab strip & search input at `390 px`.
- **Concrete fix:** Give collapsed rail icons `.rail-icon-cell { position: relative; inline-size: 40px; block-size: 40px; }` with the `16×16 px` badge anchored `inset-block-start: 2px; inset-inline-end: 2px;`. Left-align wrapped toolbar controls with `gap: 8px` at `960–1279 px`. Shorten search placeholder to `"Search files"` below `480 px`, set `flex: none` + scroll padding `12 px` on Queue tabs, and auto-scroll the active tab into view.

---

## Low Priority (`Score < 3.0`)

<a id="f23"></a>
### F23 — Sign-in renders dark on fresh launch & exposes raw error text
**Low · Score: 2.0 (`1 × 4 / 2`) · Important**  
**Screen / Skin / Width:** Loopback Sign-in · Fresh empty root (no saved preference verified) · `2250×1260`  
**Skill & Principle:** `application-interface-design` (actionable validation & readable error copy); DS §§3.5, 4.2  
**Evidence:** `Failed` — Rendered visual observation (`01b-signin-loopback-error.png`). *Note: capture script labeled the initial navigation `skin-light` without explicitly setting a saved Light preference first; saved Light-preference continuity on AuthGate was not verified.*

![F23 Sign-in error and theme](screenshots/annotated/F23-signin-error-and-theme.png)

- **Why it matters to this user:** First launch displays an unstyled lowercase `"invalid bootstrap nonce"` string with `Try again` stacked below `Unlock`, on a dark surface.
- **Every affected place:** Loopback AuthGate error text, action stack, and default dark surface (`01-signin-loopback-modern-light.png`, `01b-signin-loopback-error.png`).
- **Concrete fix:** Apply saved appearance tokens before rendering the gate once verified. Constrain the card to `max-inline-size: 440px; padding: 24px;`. Replace error copy with `"This sign-in link has expired or is invalid. Try again to request a new one."` (`role="alert"`, `16 px` `#B42318` icon, `14 px` `#B42318` text) linked via `aria-describedby`. Place `Unlock` and `Try again` in one `8 px`-spaced row.

---

<a id="f25"></a>
### F25 — High Contrast swatches mimic selection while Skin Light is active
**Low · Score: 2.0 (`2 × 1 / 1`) · Polish**  
**Screen / Skin / Width:** Settings → Appearance · Modern Light · `2250×1260`  
**Skill & Principle:** `component-geometry` & `iconography-ui` (sample vs selection state)  
**Evidence:** `Failed` — Rendered visual observation (`38-settings-appearance-modern-light.png`)

![F25 High Contrast swatches look selected](screenshots/annotated/F25-high-contrast-swatches-look-selected.png)

- **Why it matters to this user:** Heavy black borders intrinsic to `High Contrast Light` and `High Contrast Dark` resemble active selection rings while `Light` (`skin-light`) is actually selected.
- **Every affected place:** Palette swatch grid in Settings → Appearance.
- **Concrete fix:** Frame intrinsic palette borders inside an inset preview rectangle. Give every unselected outer button `1px solid var(--border)` and only `[aria-checked="true"]` `outline: 2px solid var(--accent); outline-offset: 2px;` plus a `16 px` checkmark.

---

<a id="f26"></a>
### F26 — `'90s Retro` duplicates tagline & Home hero displaces active work
**Low · Score: 2.0 (`2 × 2 / 2`) · Polish**  
**Screen / Skin / Width:** Home · `'90s Retro Light`, Modern, Futuristic · `2250×1260`  
**Skill & Principle:** `application-interface-design` (task hierarchy); DS §§1.1, 3.10, 4.1 & Conflict `C5`  
**Evidence:** `Failed` — Rendered visual observation (`60-skin-retro-90s-light-home.png`, `10-home-rich-modern-light.png`)

![F26 Home retro duplicate tagline](screenshots/annotated/F26-home-retro-duplicate-tagline.png)

- **Why it matters to this user:** `'90s Retro` shows `"No diggity. Just binaries."` twice simultaneously (yellow header pill + Home banner), and populated Home spends `~170 px` on welcome chrome above daily crawl status.
- **Every affected place:** `'90s Retro` header/Home at `≥ 1680 px`, populated Modern/Futuristic Home banner.
- **Concrete fix:** Omit the duplicate tagline inside the Home banner when the `'90s Retro` header tagline is shown (`≥ 1680 px`). On populated Home, compact `.populated-home-banner` to `min-block-size: 88px; padding: 16px;` showing live operational summary; reserve the full hero for first-use.

---

<a id="f24"></a>
### F24 — Empty first-run catalog renders full live filter toolbar above setup
**Low · Score: 1.5 (`1 × 3 / 2`) · Important**  
**Screen / Skin / Width:** Discover (empty root) · Modern Dark · `2250×1260`  
**Skill & Principle:** `application-interface-design` (first-use hierarchy); DS §§1.1, 3.11  
**Evidence:** `Failed` — Rendered visual observation (`gap-01-home-true-empty.png`)

![F24 Empty onboarding toolbar](screenshots/annotated/F24-empty-onboarding-toolbar.png)

- **Why it matters to this user:** Before any provider exists, rendering interactive `Filters`, `Any sender`, `Any age`, `Any size`, `Counts`, `Group by`, `Sort`, and `0` counts competes with `"Connect your first provider"`.
- **Every affected place:** First-run Discover empty state.
- **Concrete fix:** When configured providers == 0 and catalog is empty, hide query/filter controls and render one centered onboarding panel (`max-inline-size: 560px`, `24 px` heading, `16 px` copy, single `40 px` filled `"Connect a provider"` button + secondary `"Import NZB"`).

---

## Matters of Taste

Non-defect preferences kept strictly outside defect totals and rankings:

| Preference | Why excluded / disposition |
|---|---|
| Replace the 5 skins with one minimalist theme | Skins are an explicit owner-approved product feature (`DS §4.1`). |
| Remove neon, gradients, glass, or cassette styling | Preserve each skin's authorized visual language (`C4`). |
| Standardize all panel corners to one radius | Retain skin-specific geometry (`C1`). |
| Replace serif headings or mono telemetry | Valid skin-specific typography (`DS §4.1`). |
| Unify all pill & underline tabs across screens | Valid semantic distinction; only alignment/proximity defects are ranked (`F19`). |
| Remove the `About` mascot because the rail has one | Acceptable mild repetition on an identity-focused destination. |
| Sort `Disabled` provider card last in Data usage | Optional preference; alphabetical order isn't a usability defect. |
| Replace all icon-only buttons with text | Recognizable compact icons are valid with tooltips; only ambiguous icons are in `F13`. |
| Remove the Home welcome banner completely | Authorized branding; only duplicate copy and `~170 px` populated displacement are ranked (`F26`). |
| Show exact unrounded counts everywhere | Compact notation is valid when consistent and exact on hover/focus (`F06`). |
| Change first-run landing destination from Discover to Home | Either can onboard cleanly; `F24` fixes the dead toolbar clutter. |

---

## Skill vs. Design System Disagreements

Complete reconciliation from Turn 1 (`design-review` Authority & Precedence order 1–6: `1` safety/truth → `2` user/a11y → `3` task/platform → `4` DS → `5` skill defaults → `6` optional style):

| ID | Skill + rule | DS section + rule | Winner & recommendation |
|---|---|---|---|
| C1 | `component-geometry` L25–30: default 16/12/8/4 px radii | §4.1: Modern 10/16, Retro 14, Retro-Futuristic 3, Futuristic 12/18, Minimalistic flat | **DS (4 > 5).** Preserve skin geometry; check concentric consistency. |
| C2 | `component-geometry` L51–54: single 1 px solid border | §4.1: Retro 2 px neon glow, Retro-Futuristic 2 px notched, Futuristic glass rims | **DS (4 > 5).** Preserve signature rims; flag only excess clutter. |
| C3 | `layout-spacing` L29–54: whitespace before dividers, 4 px ramp | §§3.11, 4.2: single-line separators, 0.2/0.35/0.6 rem density | **DS (4 > 5).** Preserve density tokens; check proximity (`F17`). |
| C4 | `minimalist-visual-style` L45–50: no gradients/neon/glass | §4.1: Modern gradients, Retro neon, Futuristic glass | **DS (4 > 6).** Apply minimalist rules only to Minimalistic skin. |
| C5 | `application-interface-design` L82: no marketing heroes in tools | §§1.1, 3.10, 4.1: Home banner, rail mascot, Retro tagline | **Task (2–3 > 4).** Keep branding; compact populated Home & avoid duplicates (`F26`). |
| C6 | `iconography-ui` L40–46: label ambiguous icons | §3.11: icon-only Refresh, Compact actions, type icons | **A11y/task (2–3 > 4).** Keep recognizable icons; label ambiguous view/viewer controls (`F13`). |
| C7 | `application-interface-design` visual ref L50–54: 1-col consequential forms | §3.11: 2-col forms when room | **Task (3 > 4).** Keep 2-col for paired fields; check consequential order (`F21`). |
| C8 | `application-interface-design` workflow ref L59–61: confirm count before delete | §3.11: allow delete confirm before count completes | **Safety (1 > 4).** Make unknown scope unmistakable; keep unticked defaults. |
| C9 | `application-interface-design` L67–70: restore focus / outside light-dismiss | §§3.2, 3.5, 3.11: retain typed text in Modal on outside click | **Safety/a11y (1–2).** Protect drafts while unmounting stale menus (`F09`). |
| C10 | `motion-ui` L61–63: pause/stop for auto-motion | §§3.11, 5.1, 5.4: live activity indicators & auto-refresh | **A11y (2 > 4).** Honor `prefers-reduced-motion` while keeping live text. |
| C11 | `analytics-chart-selection` L48–55: accessible chart equivalent | §3.11: 2-min speed sparkline beside 10s average | **Data/a11y (1–3).** Keep sparkline; expose summary/extrema accessibly. |
| C12 | `dashboard-storytelling` L53: stale metrics need timestamp | §5.4: label stale without prescribing timestamp | **Truth/task (1–3).** Add last-success time where staleness guides action. |
| C13 | `responsive-layout` L77–82: single shared interactive DOM tree | §3.11: query controls placed in page bar + collapsed icon menus | **A11y/task (2–3).** Verify zero duplicate focus stops & state preservation. |

**Internal DS discrepancies noted:** §4.1 light rail vs §4.4 dark rail note (use §4.1); §3.10 combined logo vs §4.1 `"No mascot"` for Minimalistic; §1.1 About under Settings vs §5.6 standalone About (live app uses standalone About); §1.1 no throughput vs §3.11 SpeedLine; §3.11 in-place rule refresh vs §5.1 list restart; §5.3 older saved-search scope text vs F-036 resolution.
