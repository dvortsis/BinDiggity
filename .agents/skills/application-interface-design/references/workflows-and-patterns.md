# Workflows, Navigation, Forms, Tables, and Overlays

Load this reference when designing or changing navigation, multi-step or consequential forms, data-dense tables/lists, or interactive overlays.

## Navigation and information architecture

- Distinguish three different controls and never style or wire them interchangeably:
  - **Destinations** (links) move to a URL or view users can bookmark, open in a new tab, or return to via Back.
  - **View switches** (tabs, segmented controls) toggle between peer projections of the same subject without masquerading as unrelated top-level pages.
  - **Actions** (buttons) change state, open a workflow, or trigger work.
- Separate **global navigation** (persistent top-level destinations), **local navigation** (sections inside one workspace), **contextual navigation** (links inside a record or table row), and **hierarchical navigation** (breadcrumbs, parent/child paths).
- Preserve browser semantics:
  - Keep URLs meaningful for primary destinations, active filters, sort order, and selected record when shareability or back/forward navigation matters. Exclude secrets, sensitive search terms and restricted identifiers. Recheck authorization on deep links.
  - Restore scroll position, active selection, and unsaved draft state appropriately when navigating back from a detail view.
  - Guard unsaved changes before navigating away only when meaningful edits would otherwise be lost; prefer reliable autosave or draft recovery when the workflow allows it.
- Reflect permissions cleanly: hide or disable destinations the user cannot access according to product policy, and show an explicit no-permission state with an appropriate next step if a deep link targets a restricted route.
- On narrow viewports, turn desktop master-detail views into focused list → detail flows with clear back navigation and preserved list scroll/filter state.

## Consequential forms and recovery

- Decide explicitly whether changes are **immediate** (toggle, filter, sort — reflect immediately with clear feedback and undo when consequential) or **transactional** (save/commit button — batch edits until explicit confirmation). Never mix both silently on the same screen without labeling which controls save automatically.
- Choose **validation timing by error type**:
  - Format or constraint hints while typing only when helpful (do not scold users before they finish an email or URL).
  - Field-level validation on blur or after the user leaves the field.
  - Cross-field and server validation on submit (plus async uniqueness checks debounced without blocking input).
  - Re-validate previously invalid fields as the user fixes them so errors clear immediately.
- On failed submission:
  - Preserve safe draft values. Respect security and retention limits for secrets or payment details. Identify fields that must be re-entered and explain why.
  - Show a concise **submission error summary** near the top or action bar linking directly to invalid fields, and move focus to the summary or first invalid field.
  - State what failed, why when known, and the concrete next step to recover.
- Protect against real-world failures:
  - **Network failure / retry:** retry reads and confirmed failures safely. A lost response after sending a mutation belongs in the uncertain state.
  - **Duplicate submission:** disable or guard repeated submit triggers without changing button width/layout.
  - **Concurrent edits / stale versions:** detect version conflicts when supported, preserve the user's draft, and explain how to review or reapply changes rather than silently overwriting someone else's work.
  - **Partial success (multi-record or batch ops):** show exactly which items succeeded, which failed, why, and a retry scoped to the failed items only.
  - **Timeout / uncertain outcome:** do not blindly tell users to re-submit a payment, charge, email, or irreversible mutation; explain the status is unconfirmed and direct them to check status before retrying.
- **Undo vs. confirmation:** prefer immediate action with Undo for reversible routine actions (archiving, removing a tag, dismissing). Reserve modal confirmation for irreversible or high-impact destructive actions, naming the exact affected object and consequence.
- Support browser conveniences: correct `type`, `inputMode`, `name`, `autocomplete`, paste support (never block paste in passwords or codes), and password-manager compatibility.
- **Consistent field order across peer consequential forms:** When stacked or adjacent forms perform similar high-impact actions (e.g., automatic vs. immediate retention or deletion), keep identical field order, column geometry, and units across both forms to prevent costly misentries.

Guard both Enter and button activation through one submit handler. Reuse the operation's idempotency key on safe retries when supported. If edits can continue during a save, associate the response with the submitted revision and keep newer changes dirty. Discard outdated validation results when the field value changes.

### Seven-state transactional transition table

| State | Visible feedback | Allowed actions | Accessibility announcement | Recovery / exit |
|---|---|---|---|---|
| `idle` | Clean current values, clear primary action | Edit, cancel, navigate | Standard labels and descriptions | — |
| `edited` / `dirty` | Subtle unsaved indicator when transactional | Save/submit, revert/discard | Label or status reflects unsaved state | Revert restores last saved values; warn before destructive leave |
| `submitting` | In-place progress (fixed control width) | Prevent duplicate submit; cancel only if safely supported | `aria-busy` / polite status ("Saving…") | Transition to `succeeded`, `invalid`, `failed`, or `uncertain` |
| `succeeded` | Confirmation near trigger or non-blocking toast; clear dirty state | Continue, undo if reversible | Polite `aria-live` confirmation | Return to `idle` with persisted data visible |
| `invalid` | Error summary + inline field errors linked with `aria-describedby` | Edit fields, resubmit | Focus summary or first invalid field; `aria-invalid="true"` | Errors clear as fields become valid |
| `failed` | Preserved inputs + actionable error banner explaining what/why/next step | Retry, edit, cancel | Alert / polite error announcement | Retry re-runs without losing draft |
| `uncertain` | Clear warning that outcome could not be confirmed (no blind retry) | Check status / refresh record, contact support if needed | Alert announcement explaining check-first step | Reconcile against authoritative state before repeating mutation |

### Long-running operations, terminal states, and policy affordances

Distinguish a form's immediate submission outcome from any subsequent background operation lifecycle (an accepted request can still fail later):

- **Async status synchronization:** Key transient footer/status-bar acknowledgements (e.g., `"Queued <item>"`) by operation/job ID plus lifecycle revision so terminal transitions replace stale in-progress text immediately and clear on a bounded timer — never staying stuck on `"Queued"` after completion, and never auto-clearing unresolved errors or the only recovery instructions.
- **Terminal-state separation:** Never group distinct terminal outcomes (such as `Completed` and `Cancelled`) under one heading with identical recovery buttons; separate sections clearly and label actions accurately (e.g., `"Run again"` vs. `"Retry"` for user-cancelled jobs).
- **Error-layer attribution & redacted technical disclosure:** Attribute failures strictly to the failing layer — never blame remote servers or networks for local read, storage, or serialization errors. Replace raw parser/stack diagnostics with plain recovery copy plus a collapsed `"Technical details"` disclosure whose contents still redact secrets and sensitive values.
- **Read-only / system-managed policy affordances:** Never render editable toggles, delete buttons, or override actions on read-only or system-managed rules/policies; clearly indicate read-only status (e.g., lock icon + `"Managed by system"`). UI affordances reflect authorization rather than replacing server-side enforcement.

## Data-dense tables and lists

- Use tables for genuinely tabular record comparison across shared attributes; use lists or compact cards for heterogeneous content where shared columns do not help scanning.
- Keep column alignment consistent: text aligned to reading start, numeric/currency values right-aligned (end-aligned) with tabular numerals and explicit units, status/icons aligned consistently.
- Expose accessible sorting: put a real button in each sortable header and set `aria-sort="ascending"` or `aria-sort="descending"` only on the currently sorted header, and show sort direction clearly with an icon + semantic state (not color alone).
- Make **selection semantics explicit** when bulk actions exist:
  - Distinguish **selected on current page** from **select all matching results across pages** (never silently apply a bulk delete or export to 500 records when the user checked 25 visible rows, or vice versa).
  - Show a contextual bulk-action bar with exact selected count and a clear deselect action. On scope change, recompute membership or clear the selection visibly. Reconfirm the affected count before a destructive action.
- Preserve search, active filters, sort order, and page position across detail-view round-trips when users are triaging a queue.
- Display accurate pagination and result counts (e.g., `Showing 26–50 of 312 matching records`), and distinguish **no records exist yet** from **filters returned no results** (with a one-click Clear filters action).
- **First-run empty-state toolbar suppression:** On first use when zero underlying records or data sources exist, suppress non-functional query, filter, sort, and facet toolbars (and uninformative rows of zeros) so the single primary setup action owns the viewport cleanly. Preserve filter controls and clear recovery paths whenever filters, permissions, errors, or loading explain an empty result.
- **Quiet routine status presentation:** In operational lists and history views, use readable, accessible status text for routine terminal success rather than loud repeated colored pills that obscure exceptions; omit status chrome only when unambiguous, and preserve clear distinctions among success, cancellation, failure, and follow-up-required states.
- Inline editing: clear Edit/Save/Cancel keyboard contract (in single-line editors `Enter` can commit outside IME composition, `Escape` reverts without closing parent drawer/modal unintentionally), visible dirty/error state per cell, never trap focus inside a grid unexpectedly.
- Sticky headers and pinned columns: verify opaque/elevated surface backgrounds so scrolled content does not bleed through, and set `scroll-margin-block-start` so keyboard focus is never hidden behind sticky bars.
- Virtualization: only add when measured row counts require it, and preserve keyboard navigation, find-in-page expectations where feasible, or provide an accessible export/detail alternative when DOM rows are recycled.
- Mobile / narrow widths: choose intentionally between contained horizontal scrolling (keeping header context and row identity pinned or visible), prioritizing key columns with detail drill-in, or transforming into structured comparison rows that preserve labels alongside values.

## Overlays and keyboard mechanics

| Pattern | Modality & background | Initial focus | Keyboard & dismissal | Focus restoration |
|---|---|---|---|---|
| **Modal dialog** | Interrupts workflow; background inert | First logical control, least destructive action or static heading with `tabindex="-1"` | Focus contained inside; `Escape` dismisses (unless genuinely blocking safety choice); explicit primary/cancel buttons | Return focus to the invoking trigger (or logical successor if trigger was deleted) |
| **Modal drawer / sheet** | Focused contextual workflow; background inert | First heading or primary input | Same containment and `Escape` behavior as modal dialog; never trap long unrelated navigation | Return focus to invoking trigger |
| **Persistent nonmodal pane** | Coexists with main page; background stays interactive | Usually stays on trigger or moves only on explicit action | Do **not** trap focus; tab order moves cleanly between pane and main content | Keep focus logical if collapsed |
| **Auto popover** | Background reachable | Trigger or first appropriate control | Escape or light dismiss, no trap | Restore on keyboard dismissal, respect a new pointer focus target |
| **Inline disclosure** | Part of page flow | Stays on button or summary | Enter/Space toggles, no trap or required outside dismissal | If collapsing over focus, return it to the toggle |
| **Menu (action menu)** | Action list triggered by a button (`role="menu"` only for true menus) | First enabled menu item (or last on ArrowUp) | Roving focus with `ArrowUp`/`ArrowDown`/`Home`/`End`; `Enter`/`Space` activates; `Escape` closes | Return focus to menu button |
| **Tooltip** | Brief supplemental label only (never essential instructions or interactive controls) | Trigger keeps focus | Appears on hover **and** focus-visible; `Escape` dismisses without moving focus | Focus never leaves trigger |

Name dialogs with their visible heading. For custom disclosures keep `aria-expanded` synchronized and reference the controlled region by a unique ID. Close the innermost popup first on Escape. Keep hover content dismissible, hoverable and persistent while needed, with `aria-describedby` for a supplemental tooltip. Use a disclosure with links for ordinary navigation. A true menu needs arrow navigation, a Tab exit and an explicit menu button.

**Overlay lifecycle ownership:** Manage floating action menus, context menus, and nested submenus through a single overlay owner keyed to stable origin/context identity (e.g., `(route, activeView, originRecordId)`). Pressing `Escape` in a submenu closes cleanly and restores submenu trigger focus without freezing parent menus; outside clicks, route/tab/view switches, opening a modal/confirmation dialog, or unmounting the origin item synchronously dismiss obsolete menu chains (preserving legitimate nested overlays and restoring focus sensibly if the origin trigger disappears).

### Tooltips

- **Content usefulness:** Add concise tooltips where helpful for rounded/compact figures (exact value), totals (component breakdown), shortened identifiers (full string), status badges/icons (meaning), icon-only controls (action name, alongside accessible name), and disabled controls (reason/prerequisite — pairing with persistent visible or adjacent accessible text because natively disabled controls often cannot receive keyboard focus). Respect privacy, permissions, and small-cell suppression rules in exact-value breakdowns.
- **Avoid redundancy & overload:** Remove or enrich tooltips that merely echo an already visible, untruncated text label verbatim. Keep format plain and scannable (short `label → value` rows, not paragraphs); use a disclosure/popover for interactive breakdowns, and never rely on tooltips as the sole location for essential instructions or warnings.
- **Keyboard & geometry:** Show on hover and `:focus-visible`, dismiss on `Escape` without moving focus, remain hoverable over the tooltip surface, and clamp within viewport bounds (keeping clipping/portal rules in `references/accessibility-and-resilience.md`).
