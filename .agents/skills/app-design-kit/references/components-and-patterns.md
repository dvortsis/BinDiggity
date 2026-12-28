# Components, APIs, and Porting Map

Import public components, hooks, types, icons, and helpers from `src/ui` (`ui/index.ts`).

> **Internal-only modules (not re-exported by `ui/index.ts`):**
> - `rowEntries` → `import { rowEntries } from "./ui/components/rowEntries";`
> - `useRuleDrag` → `import { useRuleDrag } from "./ui/components/ruleDrag";`
> - `textField`, `textFieldEntries`, `selectionEntry`, `linkEntries` → `import { ... } from "./ui/components/editMenu";`

## Which part to use for what

| Need | Use | Do not use |
|---|---|---|
| Main action of an area | `.primary-btn` (max once per area) | Two filled buttons side by side |
| Other actions | `button`, `.quiet-btn`, `.link-button`, `.icon-button` (`aria-label` + `title`) | Icon button without accessible name |
| Action with variants | `.split-button` | Dialog asking which variant |
| One of many values in a bar | `PillSelect` | Bare `<select>` beside pills |
| 2–5 views of the same list | `.segmented-control` with `aria-pressed` | Tabs |
| Different content in one area | `SectionTabs` | Segmented control |
| Several settings behind a button | Native `popover="auto"` + `.panel.browse-popover` | Modal dialog |
| Searchable long choice list | `.picker` inside a popover | `<select>` with hundreds of rows |
| Active applied filters | `.filter-chips` with `.chip` or `.chip-pair` | Hidden filters |
| State pill | `.state-pill[data-state]` (`running`, `queued`, `paused`, `failed`, `succeeded`) | Colored dot alone |
| Something needing attention | `.badge` (`-accent`, `-warning`, `-success`, `-info`) | Badge on every row |
| Plain fact with icon | `.tag` | Badge |
| Progress | `ProgressBar` inside `.meter` (with share + count) | Spinner |
| Smoothed throughput / speed | `useSpeed` + `SpeedLine` + `steadyNumber()` | Raw flickering number |
| Long colliding path/name | `PathName` inside `PathNamesContext` | Ellipsis that makes two names equal |
| Optional explanation | `Hint` `(i)` button | Paragraph or hiding a warning inside `(i)` |
| Inline confirmation | `ConfirmButton` (replaces buttons in place) | `window.confirm()`, or modal for one row |
| Form dialog | `Modal` with `.app-dialog` | Full page for 3 fields |
| Post-action Undo | `useUndoNotice` (8 s toast) | Confirmation dialog for reversible changes |
| Waiting states | `Skeleton`, `Working`, `WorkingBar`, `ReadStatus` | Full-page blocking spinner |
| Thousands of rows | `LongList` (virtualizes > 120 items) | Rendering thousands of DOM rows |
| Background work | `Tray` + `TrayRow` (above bottom bar) | Blocking modal |
| User-defined ordering | `.order-list` with drag + Up/Down buttons | Drag only |
| Typing with suggestions | `SuggestField` | Huge `<select>` or exact-match-only field |
| Rule/filter/automation builder | `RuleBuilder` | Rows of dropdowns or custom DSL text |
| Multi-row Clear or Delete | `MarkBox` + `.queue-selection` | Row-only buttons |

## Key component contracts

### `AppShell` (`ui/components/AppShell.tsx`)
Required props:
- `brand: Brand`
- `sections: readonly Section<Id>[]` (`id`, `label`, `title?`, `subtitle`, `icon`, `group`, `shortcut?`, `count?`, `attention?`, `countTip?`)
- `section: Id`, `onSectionChange: (id: Id) => void`, `onAppearance: () => void`
- `appearance: AppearancePreferences`, `onAppearanceChange: (patch: Partial<AppearancePreferences>) => void` (spread from `useAppearance()`)
- `account: { label: string; detail?: string; onSignOut?: () => void }`
- `search: { placeholder: string; value: string; recent?: readonly string[]; onSearch: (text: string) => void }`
- `status: string`, `children: ReactNode`

Optional props: `widgets` (≤ 2 `StatusWidget`), `switches` (`Switch[]`), `footer`, `resultStatus`, `commands` (`PaletteCommand[]`), `shortcuts` (`ShortcutGroups`), `pageMenu`, `refresh` (`{ run, busy }`), `opened` (`OpenedHead`), `pageAside`, `toolbar`, `topTools`, `toolbarCollapsed`, `onToolbarCollapsedChange`, `scrollKey`, `notice`, `inspector`, `inspectorOpen`, `onInspectorChange`, `tray`, `overlays`.

**Self-mounted hosts:** `AppShell` mounts `ContextMenuHost`, `Tooltips`, and `useSingleOpening` automatically. Never mount them a second time inside `AppShell`.

### `AppearanceSettings` (`ui/components/AppearanceSettings.tsx`)
Takes `AppearanceProps` (`appearance`, `onAppearanceChange`). Renders Skin gallery (5 preview cards in their own colors), Colors (`skin-light`/`skin-dark` + 15 light + 15 dark `PaletteSwatch`), Display (Density, Text size, Type icons, Item counts), and Reset button. Every change saves immediately — no Save button.

### `LongList<T>` (`ui/components/LongList.tsx`)
Virtualized renderer (draws whole list ≤ 120 items; windows into 40-item blocks above 120):
- `kind: string` (shares measured row height cache per list type)
- `table?: boolean` (renders `<tbody>` when `true`)
- `items: readonly T[]`, `itemKey: (item: T) => string`, `isWide?: (item: T) => boolean`
- `render: (item: T, index: number) => ReactNode`
- `pinned: number` (index of active row — always rendered so keyboard focus is never lost)
- `onNear?: (first: number, last: number) => void`, `className?`, `style?`

### `ConfirmButton` (`ui/components/ConfirmButton.tsx`)
`target`, `label`, `confirmLabel?`, `busyLabel?`, `ariaLabel?`, `description?`, `onReview?`, `onConfirm`, `disabled?`, `why?`, `busy?`, `variant?: "danger" | "default" | "quiet"`. Automatically escapes on `Esc`, cancels other armed buttons via `ui:confirm`, restores focus, and guards against double submit.

### Context menus, confirmations, and `off()`
- `openMenu(event, entries, label)` — attach to `onContextMenu`. Routes to the mounted `ContextMenuHost`; note that `ContextMenuHost` replaces the browser's default menu globally, supplying custom edit entries (`textFieldEntries` from `editMenu.ts`) for text fields and links.
- `openMenuBelow(event)` — dispatches a bubbling `contextmenu` event just below the clicked button; requires an enclosing `onContextMenu` handler on the row/card or a page menu registered via `usePageMenu`.
- `rowEntries(target: Element, copy?: MenuEntries)` *(internal module `./ui/components/rowEntries`)* — reads real buttons/checkboxes/selects inside the nearest row (`li, tbody tr, [role='treeitem'], article`) so menus always mirror row buttons.
- `ask(question: Question)` — opens the host confirmation modal (`{ title: string; text: ReactNode; action: string; danger?: boolean; run: () => void | Promise<unknown> }`).
- `off(...reasons)` — returns `{ "data-why": firstReason, "aria-description": firstReason }` (or `{}` when enabled). It does **not** set `title`; `Tooltips` reads `data-why` automatically.
- **Note on `…` suffix with `confirm`:** `ContextMenuHost` automatically appends `…` to any `MenuAction` that has a `confirm` property (`contextMenu.tsx:302`), so write `label: "Delete"` (not `"Delete…"`).

```tsx
const whyBusy = busy && "Wait for the current task to finish";
const deleteQuestion = `Delete ${item.name}? This cannot be undone.`;
const deleteConfirm = {
  title: `Delete ${item.name}?`,
  text: deleteQuestion,
  action: "Delete",
  danger: true,
  run: () => del(item),
};
<li
  onContextMenu={e => openMenu(e, [
    { label: "Open", run: () => open(item) },
    "separator",
    { label: "Delete", danger: true, disabled: busy, why: whyBusy, confirm: deleteConfirm },
  ], item.name)}
>
  <button type="button" onClick={() => open(item)}>Open</button>
  <ConfirmButton label="Delete…" confirmLabel="Delete" target={item.id} description={deleteQuestion} disabled={busy} why={whyBusy} onConfirm={deleteConfirm.run} />
  <button type="button" className="icon-button" aria-label="More actions" aria-haspopup="menu" onClick={openMenuBelow}><MoreIcon size={16} /></button>
</li>
```

### `RuleBuilder` (`ui/components/RuleBuilder.tsx`, `ruleModel.ts`, `ruleParts.ts`, `ruleDrag.tsx`)
Three-step visual builder (**When** → **Then** → **Except**). Completely domain-agnostic:
- `fields: RuleFields` — record of `{ label, noun, icon?, input: "text"|"choice"|"number"|"date", ops?, choices?, units?, placeholder?, hint?, missing?, suggest? }`
- `palette: RulePalette` — `readonly { title, fields, more? }[]`
- `actions: readonly RuleAction[]` — `{ id, label, help, icon, danger?: (count) => { warning, question, confirmLabel } | null }`
- `noun: [one, many]`, `example: string`
- `work: RuleWork` (`{ key: number; id: string | null; saved: RuleDraft; draft: RuleDraft }`, created via `newWork(saved, id?)`; keep in a `ref` **above** the page so navigating away does not lose unsaved edits), `onDraft`, `onSave`, `onClose`
- `count?: (root: Group, signal: AbortSignal) => Promise<RuleMatches>` (debounced 600 ms with `AbortController`)
- `search?: (typed: string, signal: AbortSignal) => Promise<readonly RuleException[]>` (omitting hides "Except")
- Validation / rejected saves: `checkRule(fields, node)` throws `RuleError(message, nodeId)` pointing at the incomplete part; `isChanged(work)` ignores transient numeric part IDs when comparing `saved` vs `draft`.

Data model rules:
- Groups: `all` (AND), `any` (OR), `none` (NOR); nestable arbitrarily.
- Operators (`Op`): `is`, `is_not`, `contains`, `not_contains`, `at_least`, `at_most`, `known`, `unknown`.
- `RuleDraft` (`{ action, root, enabled, exceptions }`) is plain JSON-serializable data. Always hydrate stored rules via `copyOf(root)` so node IDs are unique while editing.
- Client-side evaluation: `fits(fields, root, read)`. Servers must translate groups and all 8 `Op` values themselves.
- Display saved rules with `wordsOf(fields, root)` + `<Sentence words={...} />` + `asText(words)`.
- If a stored rule contains an unknown field/op, display it **read-only** — never open it with silently dropped parts.

### Formatting, tips, and utilities
- `formatBytes(bytes)`, `shortCount(n)` (`161.1K` — put exact value in `title`), `plural(n, one, many?)`, `formatTime(ms)`, `relativeAge(ms)`
- `tip(...lines)` — structured multi-line tooltip (`[label, value]` pairs + sentences) rendered by `Tooltips`
- `off(...reasons)` — spreads `data-why` and `aria-description` (not `title`) onto disabled or `aria-disabled` controls; `Tooltips` displays `data-why` automatically
- `steadyNumber(rate)` — 3 significant digits for live speed readouts
- `useStored(key, parse)`, `parseSize(raw)` — resilient `localStorage` hook
- `errorText(err, fallback)` — safe unknown-error extractor

### Data tables, tiles, forms, icons
- **Tables:** `.table-scroll.panel > table.data-table`. Left-align text, right-align `.numeric` columns with `tabular-nums`. Drop least-important columns first on narrow canvas widths; show all columns in the details panel.
- **Collages:** `.collage` (`data-count="1..4"`, `data-extra`) renders first item large and shows `+N` overflow.
- **Media frames:** always reserve `aspect-ratio` before loading. Items without images get a typed icon tile, never a brand picture.
- **Forms:** `.form-grid` (label above, `.field-hint` below linked with `aria-describedby`), `.setting-rows` (instant-save rows: description left, control right). Inline errors set `aria-invalid`, preserve typed text, validate on submit first, then while correcting.
- **Icons (`Icons.tsx`):** 20 px viewBox, 1.6 px stroke, `currentColor`, created with `icon("SVG path data")`. One icon = one meaning app-wide. **No emoji as icons.**

## Porting to non-React web frameworks (`--mode css-only`)

The 12 stylesheets in `assets/ui/styles/` only require the exact class names, `data-*` attributes, and ARIA attributes (`aria-pressed`, `aria-selected`, `aria-current`, `aria-expanded`). Import `styles/index.css` **once** before app CSS, and apply persisted appearance tokens to `<html>` **before** first paint (e.g., an inline `<script>` in `<head>` or root bootstrap before mounting Vue/Svelte).

> Note: `audit_kit.py --mode css-only` verifies CSS files, import order, `tokens.json` contrast, and app source heuristics, **not** non-React entry initialization — verify pre-paint loading manually.

Port parity checklist (reference the TypeScript files inside `assets/ui/`):
1. `skins.ts` + `palettes.ts` — `resolvePaletteTokens`, `loadAppearancePreferences` (per-key fallback), `applyAppearanceToDocument`, and `control-border` 3:1 fallback.
2. `interaction.tsx` — focus restoration, `<dialog>` modal trap/dismiss (`Modal`), `ignoreKey`, `useSingleOpening`.
3. `contextMenu.tsx` + `editMenu.ts` + `rowEntries.tsx` — single host with clean unmount teardown; note the host **suppresses browser menus globally** and supplies custom edit entries (`textFieldEntries`) for text fields and links.
4. `Tooltips.tsx` + `tip.ts` — pointer + focus custom tooltips styled per skin, restoring original `title` attributes on teardown/unmount.
5. `LongList.tsx` — block windowing keeping active/focused row mounted (`pinned`), capture-phase `scroll` listener for nested scrollers (`main`), `resize` listener / layout re-measurement, and row height caching.
6. `SuggestField.tsx` — keyboard-navigable autocomplete popup.
7. `ruleModel.ts` + `ruleDrag.tsx` — only if the app needs rules/filters/automation.
