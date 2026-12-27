# Top 5 Before/After Mockups (`M01–M05`)

All five **After** mockups are rendered using exact `BINDIGGITY_DESIGN_SYSTEM.md` §4.3 **Modern Light** semantic tokens:

`bg #F2F3F8` · `surface #FFFFFF` · `surfaceAlt #F0F1F6` · `border #858A9C` · `text #161B30` · `muted #535A6E` · `accent #BA5A10` · `accentText #FFFFFF` · `danger #B42318` · `success #17703E` · `warning #7F4E00`.

Every mockup uses `16 px` panel radii, `10 px` control radii, `1 px` borders, `2 px` focus outlines (`2 px` offset), `32 px` preferred desktop targets, and `tabular-nums`.

---

## M01 — Opened sender page with preserved global rail counts (`F01, F07, F10, F13`)

![M01 Before vs After](mockups/M01-before-after.png)

- **Before (`clean-06-opened-part-grid-page.png`):** Opening `nordic.collector@test.invalid` drops left-rail counts to `11 / 2 / 1`, duplicates them in the tabs, repeats the sender name on every card, keeps the `Any sender` filter pill active, and draws a full-width focus box on `<h1>`.
- **After:** Global rail stays locked to catalog totals (`10,209 / 5,081 / 5,075`). Tabs show local sender totals (`11 / 2 / 1`) under `"Files from this sender"`. Redundant `Any sender` pill and repeated card sender line are removed. Labeled `Grid / Gallery / Details / Threaded` toggles sit at `32 px` height; `<h1>` focus ring hugs only the text.

---

## M02 — Stable 7-column grid with concise docked Details pane (`F10, F11, F13, F14`)

![M02 Before vs After](mockups/M02-before-after.png)

- **Before (`24-set-inspector-modern-light.png`):** Opening Details squeezes the grid from 7 columns to 6 (`CLS = 0.4686`), repeats the filename 3×, shows routine `Complete` / `Available` rows, and puts raw `File ID` and `Subject` in the primary table.
- **After (`2250×1260 @ DPR 1`):** Grid retains all **7 columns** (`~206 px` per card, `12 px` gaps) beside the **`480 px` dock** (`12 px` gutter) — target `CLS ≤ 0.10`. Filename renders once (`18 px` semibold). Action row presents one filled `Download` button (`38 px`), `Open viewer`, and overflow. Routine statuses vanish; `File ID` and raw subject move into a collapsed `Technical details` disclosure.

---

## M03 — 150% Windows scaling (`1500×840 @ DPR 1.5`) recovers `+74 px` height (`F10, F13, F15, F22`)

![M03 Before vs After](mockups/M03-before-after.png)

- **Before (`70-resp-win150-1500x840-discover.png`):** Header, title, tabs, filter bar, and footer consume `~310 px` (`37%` of effective `840 px` height), leaving only `~1.4` photo rows visible.
- **After (`1500×840 @ DPR 1.5`, proposed target):** Compact chrome budget (`60 px` header + `48 px` page header + `40 px` tabs + `44 px` query row + `32 px` footer + `12 px` top grid padding = **`236 px`, `28.1%` of `840 px` height**), leaving **`604 px`** for results. Secondary controls consolidate into `View options: Grid · Medium` while keeping search, scope, sender, sort, and targets `≥ 32 px`. Targets **`+74 px`** recovered height vs the `~310 px` baseline (**`2` full rows + partial 3rd row visible** above the fold vs `~1.4` before).

---

## M04 — Exception-first `All crawls` table (`F04, F06, F17, F19, F20`)

![M04 Before vs After](mockups/M04-before-after.png)

- **Before (`gap-05-groups-all-crawls-populated.png`):** 36 bright green `Completed` pills drown out paused/failed crawls; progress bars stretch `750–900 px` wide; mixed `K/M` and raw digits slow scanning.
- **After:** Only `Paused` and `Failed` wear semantic pills/icons (`warning` / `danger`). Routine `Completed` rows use calm `muted` text (`#535A6E`), progress tracks cap at `320 px` (`6 px` height), numeric headers right-align with `tabular-nums`, and consistent `K/M` notation (`42.1K`, `12.1K`, `—` for zero) speeds triage.

---

## M05 — Trustworthy `Queue` feedback & clear terminal states (`F03, F05, F09, F12, F17`)

![M05 Before vs After](mockups/M05-before-after.png)

- **Before (`clean-01-queue-real-download.png`, `gap-03-queue-populated.png`):** Footer remains stuck on `"Queued alpine-spire-vertical-study-39.jpg"` after completion; `Cancelled` sits under `Finished` with `Retry`; unresolved rows say bare `"Download"` and leak raw Rust `serde` errors; Offline omits text.
- **After:** Terminal sections separate `Completed (2)` from `Cancelled (1)` (`Download again`). Unresolved jobs show `Download · Job #8` with plain-language error + collapsed `Technical details`. Header reads `Offline · 2 of 3 enabled` explicitly when offline. Footer updates immediately to `✓ Downloaded alpine-spire-vertical-study-39.jpg`.
