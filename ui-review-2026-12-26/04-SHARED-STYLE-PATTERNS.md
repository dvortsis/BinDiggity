# Shared-Style Patterns to Fix Once

Fixing these shared classes, tokens, and UI primitives once eliminates **all 26 findings** systematically across every screen and skin — avoiding brittle per-screen overrides.

| Shared class / token / component | File area | Findings resolved | Concrete rule / spec |
|---|---|---|---|
| `.page-header h1` & `:focus-visible` | `layout.css` | F07 | `inline-size: fit-content; max-inline-size: 100%; flex: 0 1 auto;` + `outline: 2px solid var(--accent); outline-offset: 2px;`. Move decorative stripes outside `<h1>`. |
| `.checkbox-target` | `patterns.css` / `components.css` | F10 | Wrap `18 px` checkbox inside `display: inline-grid; place-items: center; min-inline-size: 32px; min-block-size: 32px;` (`24×24 px` dense min; `44×44 px` `@media (pointer: coarse)`). |
| `.file-title`, `.link-button`, `.footer-jobs` | `components.css` / `layout.css` | F10 | `display: inline-flex; align-items: center; min-block-size: 24px;` (`32 px` preferred where space allows). |
| `.setting-row` | `patterns.css` | F17, F21 | Replace full-width `space-between` with `display: grid; grid-template-columns: minmax(16rem, 32rem) minmax(12rem, 24rem); gap: 24px; justify-content: start; max-inline-size: 920px;`. Stack 1-col below `768 px`. |
| `.path-action-row` | `patterns.css` | F17 | `display: grid; grid-template-columns: minmax(0, 1fr) auto; gap: 12px; max-inline-size: 960px;` + `overflow-wrap: anywhere` on path text. |
| `.crawl-progress` | `patterns.css` | F04, F17 | `inline-size: min(100%, 320px); block-size: 6px;` with paired textual progress label. |
| `.group-main` & `.group-type-count` | `patterns.css` | F06, F19 | `.group-main { min-inline-size: 0; display: grid; grid-template-columns: minmax(0, 1fr) max-content max-content; column-gap: 16px; }`. `.group-type-count { white-space: nowrap; font-variant-numeric: tabular-nums; }`. |
| `[data-align="numeric"]` | `patterns.css` / `components.css` | F06, F20 | `text-align: end; font-variant-numeric: tabular-nums; padding-inline: 12px;` applied equally to `<th>` and `<td>`. |
| `.rail-icon-cell` | `layout.css` | F22 | `position: relative; inline-size: 40px; block-size: 40px;` with `16×16 px` badge anchored `inset-block-start: 2px; inset-inline-end: 2px;`. |
| `.panel.context-menu` & `.context-menu-item` | `context-menu.css` | F09, F18 | `max-block-size: calc(100dvh - 16px); overflow-y: auto;`. Item grid: `grid-template-columns: minmax(0, 1fr) max-content; column-gap: 16px; min-block-size: 32px;`. |
| Short-viewport chrome query | `layout.css` | F15 | `@media (min-width: 1280px) and (max-height: 900px)`: header `60 px`, page header `48 px`, tabs `40 px`, query row `44 px`, footer `32 px` (`≤ 236 px` total). |
| `.palette-swatch[aria-checked="true"]` | `components.css` | F25 | Unselected outer border `1px solid var(--border)` (intrinsic colors inset). Selected adds `outline: 2px solid var(--accent); outline-offset: 2px;` + `16 px` checkmark. |
| `.populated-home-banner` | `home.css` | F26 | `min-block-size: 88px; padding: 16px;`. Omit duplicate `'90s Retro` tagline when header shows it (`≥ 1680 px`). |
| `OverlayManager` | shared context menu host | F09 | Single owner keyed by `(route, query, view, originItemId)`. Clear entire menu chain synchronously on Escape, outside click, navigation, tab/view switch, or modal open. |
| `FileTypeIcon` | shared media/row icon | F08 | Non-mascot glyphs: `20 px` row, `32 px` tile on `surfaceAlt`, `12 px` uppercase extension label. Zero mascot artwork inside results. |
| `CompactCount` & `CatalogCounts` | shared count/rail helpers | F01, F06 | One `K/M` formatter (`812.4K`, `24.8M`, `—` for zero, exact value accessible). Keep global rail counts isolated from opened-part query counts. |
| `StatusIndicator` | shared status badge | F04, F05, F12, F14 | Routine states (`Completed`, `Complete`, `Available`) use plain `14 px` muted text or omit. Pills/icons reserved for `Running`, `Waiting`, `Paused`, `Failed`, `Incomplete`, `Unavailable`, `Offline`. |
| `JobStatusMessage` & `OperationError` | shared footer/error helpers | F03, F05, F12, F23 | Key footer acks by `job_id` + revision (`4 s` expiry). Map errors by operation; tuck raw diagnostics inside `Technical details`. |
| `RulePermissions` | shared rules row | F02 | `isEditableRuleAxis()` hides edit/delete/exception actions on `auto_delete`, `group_exclude`, and unknown axes; shows `"Managed by server"` + lock icon. |
| `RetentionScopeFields` | Storage retention cards | F21 | Always **Newsgroup first, Days second** (`minmax(16rem, 28rem) 10rem; gap: 16px;`). |
| `StorageMeasure` | Storage cards | F16 | Always pair value + unit + explicit scope line from a verified snapshot. |
| `ViewModeSelector` & `InspectorLayout` | Discover toolbar / drawer | F11, F13, F14 | Visible `14 px` labels at `≥ 1440 px` + live slider readout. Anchor active card on dock toggle (`480 px` dock, `12 px` gutter, `CLS ≤ 0.10`). |
| `FirstRunOnboarding` | empty-state / Discover | F24 | When configured providers == 0 and catalog is empty, suppress query/filter toolbar and center one `max-inline-size: 560px` onboarding panel (`24 px` heading, `16 px` copy, `40 px` filled `"Connect a provider"` + secondary `"Import NZB"`). |
