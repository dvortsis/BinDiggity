# Behavior, Interactions, and States

## Keyboard map

| Key | Action | Scope |
|---|---|---|
| `Ctrl+K` (Mac: `Cmd+K`) | Command palette (pages, commands, skins, search) | Frame (`AppShell`) |
| `/` | Focus search input | Frame |
| `Alt+1`..`Alt+9` | Navigate to section (in order of `shortcut: true`) | Frame |
| `[` | Collapse or expand navigation rail | Frame |
| `r`, `i`, `t` | Refresh, toggle details panel, collapse/expand page menu bar | Frame |
| `?` | Open shortcuts reference dialog | Frame |
| `j`, `k`, Arrows, `Home`, `End` | Move active item in list/grid/tree | Page |
| `Enter` / `Space` | Open active item | Page |
| `x`, `Ctrl+A` | Toggle selection on active item, select all visible | Page |
| `Ctrl+Z`, `Ctrl+Y` (Mac: `⌘Z`, `⇧⌘Z`) | Undo / Redo in `RuleBuilder` | Builder |
| `Esc` | Close **only** the topmost layer | Both |

Rules:
- Single-key shortcuts do nothing while typing in editable elements and can be toggled off (`useSingleKeyShortcuts()`, persisted at `${STORAGE_PREFIX}.singleKeyShortcuts`).
- `ignoreKey()` skips keys paired with `Cmd` on macOS — handle `Cmd` explicitly when adding custom `Ctrl`-based shortcuts.
- A list is a **single Tab stop**: `tabIndex={0}` on the active row, `-1` on all other rows; arrow keys move inside.
- A **docked** details panel is part of the page, so `Esc` leaves it open. When it overlays the page, `Esc` closes it.

## Mouse and touch

- Single click inspects an item in the details panel; double click opens it.
- `Shift+click` selects a range (call `event.preventDefault()` on `onMouseDown` when `shiftKey` to avoid text highlighting); `Ctrl/Cmd+click` toggles one item.
- Double-clicking an opener button counts as one click (`useSingleOpening`, mounted by `AppShell`).
- Every hover-revealed action also lives in the row's right-click menu and stays visible on touch and keyboard focus.
- Clicking outside a dialog closes it *unless* the user has typed unsaved text (`keepTyped`).

## Right-click menus & tooltips

- Open row/card menus with `openMenu(event, entries, label)`; open button-triggered menus (`More actions`) with `openMenuBelow`.
- Use `rowEntries(target, copy?)` (internal module `./ui/components/rowEntries`) to derive menu entries from real row buttons/checkboxes/selects so buttons and menus never disagree.
- Menu order: **Open**, main actions, separator, select & copy, separator, clear, delete.
- Disabled entries remain visible and explain **why** (`disabled: true, why: "..."`). Irrelevant entries are omitted (`false` / `null` / `undefined`, cleaned by `tidy()`).
- Text fields and links keep their native/edit entries via `editMenu.ts` because `ContextMenuHost` replaces the browser's default menu globally.
- Write tooltips with `title={tip("Heading", ["Label", value], "Optional note.")}`. Tooltips add information (full name, exact count, shortcut) and never repeat the label or hold essential instructions.
- Disabled controls always explain why: `disabled {...off(!name && "Enter a name first")}` (sets `data-why` + `aria-description`, read by `Tooltips`).

## Action confirmation matrix (authoritative)

> **Note:** Upstream `START-HERE.md`'s short `CLAUDE.md` snippet abbreviates this as "Ask only before something is lost for good." **This table from `docs/behavior.md` is authoritative.**

| Kind of action | Example | Required UX |
|---|---|---|
| Reversible by the same control | Pause, toggle switch | Act immediately, no confirmation, no toast |
| Undoable | Hide item, clear finished list entry | Act immediately + 8 s Undo toast (`useUndoNotice`) |
| Undoable, **but stops running work** | Clear a running task from list | Confirm first (say what stops and that no file is deleted), then offer Undo |
| Costs time or space, loses nothing | Copy 640 items (34 GB) | Confirm once in place of buttons with count and size |
| **Lost for good** | Delete files permanently | `ConfirmButton` inline on a row, or `ask()` from a menu. Name what, how many, and total size. Action button reads `"Delete 3 files"`, never `"OK"` |

Controls react immediately when pressed and prevent double-submission while in flight.

## Clearing vs. deleting many (Queue pattern)

Never merge Clear and Delete into one action:
- **Clear from list** removes entries and explicitly states files stay.
- **Delete…** erases underlying files too and always asks with counts and sizes.
- Top-level `"Clear or delete all"` menu offers: clear ended only, clear all, separator, delete all (`…`).
- Per-row checkbox + header `MarkBox` (none/some/all) + `Shift+click` range selection. Selection actions (`.queue-selection`) replace filters in place so rows never jump. `"Deselect all"` leaves selection.
- Selection operates strictly on currently listed (filtered) rows; hidden rows drop out of the count.

## Drag, keyboard, and touch reordering (`useRuleDrag`)

- Pointer movement becomes a drag after **5 px** so clicks remain clicks.
- Mouse can drag anywhere on a part; touch drags **only from its handle** so page scrolling continues to work.
- Items don't reorder until drop: the dragged item fades, its label follows the pointer, and a drop line indicates placement (near a group edge targets outside the group). Edge proximity auto-scrolls.
- `Esc` cancels the drag and restores original positions.
- Keyboard parity: `ArrowUp`/`ArrowDown` on handle move items into/out of groups; `Delete` removes; `"…"` menu mirrors every move; clicking a palette part appends it.
- Full Undo/Redo (`Ctrl+Z` / `Ctrl+Y`, plus buttons), coalescing typing one word into one step, keeping focus on the edited part.

## Loading timeline

| Elapsed | UI behavior |
|---|---|
| `0 ms` | Control reacts immediately. Existing rows stay slightly muted |
| `150 ms` | Show `Skeleton` placeholders if there are no rows yet |
| `300 ms` | Clear stale old rows if replacing a query so they aren't mistaken for new results |
| `3 s` | Show `Working` explaining what is loading and elapsed time |

- Refreshes keep current rows and show only a top `WorkingBar`.
- If a refetch fails while data is shown, keep old rows and show `<ReadStatus error={...} loading={false} stale retry={...} />` above them.
- New incoming rows never push content down while someone reads; show a `.new-rows` button (`"12 new"`).
- Always abort superseded requests (`AbortController`) and discard late responses.

## Progress, speed, tray, and dialogs

- **Only running work animates.** Paused, stalled, failed, waiting, and stopped states stand still and are distinguishable without color (`ProgressBar` `state` prop).
- **Dual-scope progress:** when an entity has both a lifetime total and a current run, render two named meters (e.g., `"Source 65%"` and `"This sync 36%"`) — never one bar that jumps backward.
- **Unknown total:** show no percentage.
- **Completed bar:** display `"All"` (or remove it).
- **Speed (`useSpeed` / `SpeedLine`):** smoothed over a rolling window, 3 significant digits (`steadyNumber()`), immediately zero when stopped; chart scale steps cleanly so steady rates look steady.
- **Background work:** use `<Tray>` + `<TrayRow>` above the bottom bar with a `Cancel` action.
- **Unsaved work:** keep `RuleWork` above the page so switching sections doesn't lose edits; closing with changes offers `"Go back to it"` via `useUndoNotice`.
- **`Modal`:** built on native `<dialog>` — traps focus, closes top-only on `Esc`, restores focus to invoker (or sensible fallback). One modal at a time. Confirmations inside a dialog replace its action buttons.
- **After deleting/removing a row:** move focus to the next row, not back to the top of the page.

## Messages, persistence, and motion

- **Messages:** pass the last result to `AppShell`'s `status` prop (live region + bottom bar + bell activity log). Use the toast strictly for Undo. Persistent issues stay inline where they belong, or in `AppShell`'s `notice` slot when app-wide.
- **Persistence:**
  - Across visits (`localStorage` under `STORAGE_PREFIX`): skin, palette, density, text size, details panel width, list view, thumbnail size, collapsed menu bar. *(Inherited upstream note: `AppShell.tsx:150` currently keeps `railPreference` in React `useState("auto")`, so rail override resets on reload unless the app swaps it to `useStored(\`${STORAGE_PREFIX}.rail\`, ...)`.)*
  - Current visit: per-list scroll position (`useScrollPlace`).
  - URL / address: current page, search, filters (for Back button and shareable links).
- **Motion:** `120–200 ms`, `ease-out`, animating only `opacity` and `transform`. Nothing slides in on initial page open. Under `prefers-reduced-motion: reduce`, all motion stops while all information remains.
