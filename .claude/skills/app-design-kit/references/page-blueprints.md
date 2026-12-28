# Sanitized Page Blueprints (React 19)

Minimal wiring skeletons distilled from the upstream kit architecture. Replace all section names, nouns, icons, and handlers with the target application's real domain data and state.

## 0. Minimal React 19 starter contract

When starting from a blank directory, match the upstream toolchain contract before wiring `src/ui`:
- Dependencies: `react` and `react-dom` `^19.0.0`.
- Dev dependencies: `typescript` (`>=5.7`), `@types/react` and `@types/react-dom` `^19.0.0`, Vite (or another bundler supporting side-effect CSS imports and SVG asset imports).
- `tsconfig.json`: `"target": "ES2024"`, `"lib": ["ES2024", "DOM", "DOM.Iterable"]`, `"moduleResolution": "bundler"`, `"jsx": "react-jsx"`, `"strict": true`, `"types": ["vite/client"]` (do **not** enable `erasableSyntaxOnly` because `RuleError` in `ruleModel.ts:86` uses a constructor parameter property).
- `index.html`: `<div id="root"></div>` and `<script type="module" src="/src/main.tsx"></script>`.
- `src/app.css`: optional empty file for app-specific shared rules (imported *after* `./ui/styles/index.css`).
- Brand SVGs: either place files under `public/brand/` (for `/brand/*.svg` URLs) or import them via ES imports (`import logoDark from "./brand/logo-dark.svg"`).

## 1. Entry point (`src/main.tsx`)

```tsx
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { applyAppearanceToDocument, loadAppearancePreferences } from "./ui";
import "./ui/styles/index.css"; // Once, BEFORE any app CSS
import "./app.css";
import { App } from "./App";

// Apply before first render so there is no color flash.
applyAppearanceToDocument(loadAppearancePreferences());

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
```

## 2. Shell wiring (`src/App.tsx`)

```tsx
import { useMemo, useRef, useState } from "react";
import {
  AppearanceSettings, AppShell, GridIcon, HomeIcon, SettingsIcon, useAppearance, useUndoNotice,
  type Brand, type RuleWork, type Section,
} from "./ui";

// Replace with your app's real SVG/image imports (transparent background, dark & light sets).
const BRAND: Brand = {
  name: "Acme Workspace",
  logos: {
    dark: { default: { src: "/brand/logo-dark.svg", width: 226, height: 66 } },
    light: { default: { src: "/brand/logo-light.svg", width: 226, height: 66 } },
  },
  mark: { dark: "/brand/mark-dark.svg", light: "/brand/mark-light.svg" },
};

type PageId = "home" | "items" | "settings";

export function App({ userEmail, onSignOut }: { userEmail?: string; onSignOut?: () => void }) {
  const looks = useAppearance();
  const [page, setPage] = useState<PageId>("home");
  const [status, setStatus] = useState("");
  const [phrase, setPhrase] = useState("");
  const ruleDesk = useRef<RuleWork | null>(null);
  const { onUndoNotice, toast } = useUndoNotice();

  const sections: readonly Section<PageId>[] = useMemo(() => [
    { id: "home", label: "Home", subtitle: "Summary and active work.", icon: HomeIcon, group: 0, shortcut: true },
    { id: "items", label: "Items", subtitle: "Find, compare, and act on items.", icon: GridIcon, group: 0, shortcut: true },
    // group 0: daily work, group 1: automation/queues, group 2: settings
    { id: "settings", label: "Settings", subtitle: "Appearance and preferences.", icon: SettingsIcon, group: 2, shortcut: true },
  ], []);

  return (
    <AppShell
      {...looks}
      brand={BRAND}
      sections={sections}
      section={page}
      onSectionChange={setPage}
      onAppearance={() => setPage("settings")}
      account={{ label: "Account", detail: userEmail, onSignOut }}
      search={{ placeholder: "Search items", value: phrase, onSearch: (q) => { setPhrase(q); setPage("items"); } }}
      status={status}
      overlays={toast}
    >
      {page === "settings" ? (
        <AppearanceSettings {...looks} />
      ) : (
        <section className="panel">
          <h2>{page === "home" ? "Home" : "Items"}</h2>
          <p className="muted">Replace with your {page} page component.</p>
        </section>
      )}
    </AppShell>
  );
}
// Wire ruleDesk (RefObject<RuleWork | null>), onUndoNotice, and setStatus into page components as needed.
```

Do **not** mount `ContextMenuHost`, `Tooltips`, or `useSingleOpening` inside `AppShell`.

## 3. Home blueprint

```tsx
<div className="home-page">
  <section className="home-hero" aria-labelledby="hero-title">
    <div className="hero-copy">
      <h2 id="hero-title">One concise headline.</h2>
      <p>One sentence explaining the primary workflows.</p>
      <div className="row-inline hero-actions">
        <button type="button" className="primary-btn" onClick={openMain}>Primary action</button>
        <button type="button" onClick={openSecondary}>Secondary action</button>
      </div>
    </div>
    {/* Transparent SVG/art with className="hero-art" — skin supplies backdrop */}
  </section>

  {needsAttention && (
    <div className="next-step" role="note">
      <ZapIcon /><p>{attentionMessage}</p>
      <button type="button" className="primary-btn" onClick={handleAttention}>Inspect</button>
    </div>
  )}

  {activeWork.length > 0 && (
    <section className="panel live-panel" aria-label="Active work">
      <div className="panel-heading"><h2>Active work</h2></div>
      <dl className="live-figures">...</dl>
      <ul className="live-rows">...</ul>
    </section>
  )}

  <div className="home-cards">{/* Up to 3 .home-card summaries */}</div>
  <div className="home-columns">{/* Recent activity .panel + secondary stats .panel */}</div>
</div>
```

## 4. Results blueprint (virtualized multi-view list)

Plug into `AppShell` via `toolbar`, `topTools`, `pageAside`, `inspector`, `inspectorOpen`, `onInspectorChange`, `opened`, `scrollKey`, `resultStatus`, `shortcuts`, and `pageMenu`:
- Persist `view`, `thumbnailSize`, `toolbarCollapsed`, and `previewHeight` with `useStored(`${STORAGE_PREFIX}.<key>`, parse)`.
- **Important (`LongList.tsx`):** `LongList` does **not** attach React `key` props itself — your `render` callback must return **one** keyed root element matching the container:
  - Grid/gallery (`table={false}`): `<LongList kind={view} items={entries} itemKey={keyOf} isWide={isHeading} pinned={activeIndex} render={entry => <article key={keyOf(entry)} className="result-card">{entry.name}</article>} />`
  - Table (`table={true}`): wrap inside `<div className="table-scroll panel"><table className="data-table"><thead>...</thead><LongList kind="details" table items={entries} itemKey={keyOf} isWide={isHeading} pinned={activeIndex} render={entry => <tr key={keyOf(entry)}><td>{entry.name}</td></tr>} /></table></div>`
- Render `.bulk-bar` when `selected.size > 0`.
- Render `<aside className="inspector-drawer" aria-label="Details" tabIndex={-1}>` with `.drawer-header`, `.preview-stage`, `<ResizeHandle orientation="horizontal" ... />`, `.inspector-actions`, and `SectionTabs`.
- Handle empty/filtered states with `.browse-state` (offer `Clear filters` when constrained).
- When `toolbarCollapsed` is `true`, move filter/sort/view controls into `.top-tools > .icon-menus` using `IconMenu` + `MenuChoices`.

## 5. Entities blueprint (v2 bottom-aligned rows)

```tsx
// Application-defined Meter wrapper (not exported by src/ui):
// Handles unknown/zero totals without NaN% or false "All", and preserves real ProgressState.
function Meter({ name, done, total, state }: { name: string; done: number; total: number | null; state: ProgressState }) {
  const known = total !== null && total > 0;
  const share = known ? Math.max(0, Math.min(100, Math.floor((done / total) * 100))) : null;
  const complete = known && done >= total;
  return (
    <div className="meter">
      <span className="meter-name" aria-hidden="true">{name}</span>
      <ProgressBar value={known ? done : undefined} max={known ? total : undefined} state={state} label={name} />
      <b className="meter-share" aria-hidden="true">{!known ? "–" : complete ? "All" : `${share}%`}</b>
      <span className="meter-count" aria-hidden="true">{known ? <>{shortCount(done)} <i>of</i> {shortCount(total)}</> : shortCount(done)}</span>
      <span className="visually-hidden">{known ? `${name}: ${share}%, ${done} of ${total}.` : `${name}: ${done} processed, total unknown.`}</span>
    </div>
  );
}
```

```tsx
<section className="panel" aria-label="Entities">
  <div className="queue-filters">
    <div className="segmented-control" role="group" aria-label="Filter">{/* tabs */}</div>
    <div className="toolbar-end">
      <label className="list-search"><span className="visually-hidden">Search</span><input type="search" ... /></label>
      <PillSelect label="Detail level" text="View" value={detail} onChange={setDetail}>
        <option value="compact">Compact</option>
        <option value="standard">Standard</option>
        <option value="detailed">Detailed</option>
      </PillSelect>
    </div>
  </div>
  <PathNamesContext value={entities.map(e => e.name)}>
    <ul className="member-list entity-list" data-detail={detail}>
      {entities.map(entity => {
        const busy = entity.state === "running";
        const isOpen = openId === entity.id;
        return (
          <li key={entity.id} className="entity-item" data-open={isOpen || undefined}>
            <div className="entity-main">
              <div className="entity-identity">{/* Name on its own first line */}</div>
              {detail !== "compact" && <div className="entity-about">{/* description / origin */}</div>}
              <div className="entity-status">
                <p className="entity-now">{/* .tag or .state-pill */}</p>
                <div className="entity-meters">
                  {entity.step
                    ? <Meter name="This run" done={entity.step[0]} total={entity.step[1]} state={entity.progressState} />
                    : <div className="meter" data-none="" aria-hidden="true"><span className="meter-name">This run</span><span className="progress" /><b className="meter-share">–</b></div>}
                </div>
                {entity.error && <p className="entity-problem">...</p>}
              </div>
              <ul className="entity-counts">{/* up to 5 counts; reserve +N line */}</ul>
              <div className="row-actions">{/* Start/Stop + Settings aria-expanded={isOpen} */}</div>
            </div>
            {isOpen && <div className="entity-panel">{/* inline SectionTabs + .setting-rows + ConfirmButton */}</div>}
          </li>
        );
      })}
    </ul>
  </PathNamesContext>
</section>
```

## 6. Queue blueprint (Clear vs. Delete separation)

- Top `.panel.queue-status` with `.queue-figures` (`.queue-speed` + `SpeedLine`, `<dl>` metrics) and `.toolbar-row` (`.split-button` Pause/Resume, concurrency `PillSelect`, `"Clear or delete all"` menu button).
- List `.panel` with `.queue-filters`: `MarkBox` on the left, then swap **in place** between `.segmented-control` + `.list-search` (no selection) and `.queue-selection` (`N selected`, `Pause`, `Clear from list`, `Delete…`, `Deselect all`).
- Group rows under `<li className="queue-section"><h2>{label} <span className="tab-count">{count}</span></h2></li>` for `Now`, `Next`, `Ended`.
- Show `"Completed"` as plain text (`className="job-state muted"`), never a colored badge.

## 7. Rules blueprint

- Hold `ruleDesk = useRef<RuleWork | null>(null)` **above** the page component (e.g., in `App.tsx`) so switching sections keeps unsaved edits.
- Mirror ref and React state through a single `show(next)` helper so Cancel, Save, and Undo always keep UI and ref in sync:
  ```tsx
  const [work, setWork] = useState<RuleWork | null>(desk.current);
  const show = (next: RuleWork | null) => { desk.current = next; setWork(next); };
  const close = () => {
    const left = desk.current;
    show(null);
    if (left && isChanged(left)) {
      onUndoNotice({
        message: left.id ? "Changes were not saved." : "The new rule was not saved.",
        undoLabel: "Go back to it",
        onUndo: () => { show(left); onReturn(); },
      });
    }
  };
  ```
- Clear `show(null)` inside `onSave` **only after** persistence succeeds. Always pass `key={work.key}` so switching directly between rules resets `RuleBuilder`'s internal reducer and undo history cleanly:
  ```tsx
  if (work) {
    return (
      <RuleBuilder
        key={work.key}
        fields={FIELDS}
        palette={PALETTE}
        actions={ACTIONS}
        noun={["item", "items"]}
        example="500 MB, 2024, a name"
        work={work}
        count={count}
        search={search}
        onDraft={draft => { desk.current = { ...work, draft }; }}
        onClose={close}
        onSave={async draft => { await persist(work.id, draft); show(null); }}
      />
    );
  }
  // Opening a new rule: show(newWork({ action: "hide", root: newGroup(), enabled: true, exceptions: [] }));
  ```
- Hydrate stored rules via `copyOf(rule.root) as Group`. Render rule list items as `.rule-card` with `<Sentence words={wordsOf(FIELDS, rule.root)} />`.

## 8. List-with-form, Settings, Parts, and standalone Sign-in

- **List + Form:** `.section-columns` with `.panel.panel-main` (`.member-list`, `.inventory-row`, `ConfirmButton`) and creation via `<Modal className="app-dialog" onDismiss={...}>`.
- **Settings:** controlled vertical `SectionTabs`:
  ```tsx
  const [tab, setTab] = useState<"Appearance" | "Account" | "Shortcuts">("Appearance");
  <SectionTabs vertical label="Settings" tabs={["Appearance", "Account", "Shortcuts"] as const} value={tab} change={setTab}>
    {tab === "Appearance" ? <AppearanceSettings {...looks} />
      : tab === "Account" ? <section className="panel"><h2>Account</h2></section>
      : <section className="panel"><h2>Keyboard shortcuts</h2><ShortcutReference groups={{ Everywhere: [["Ctrl+K", "Search or run a command"]] }} /></section>}
  </SectionTabs>
  ```
- **Parts (small reusable controls):**
  - Searchable picker popover: `<section popover="auto" id={picker} className="panel browse-popover picker-popover"><form className="picker"><div className="picker-search"><input type="search" ... /><button type="submit" className="icon-button" aria-label="Search"><SearchIcon size={16} /></button></div><div className="picker-choices" role="group"><button type="button" className="picker-choice" popoverTarget={picker} popoverTargetAction="hide">...</button></div></form></section>`.
  - Reorderable list: `<ol className="member-list order-list">` with `draggable`, `data-dragged`, `data-over`, `.entity-place`, and Up/Down `.icon-button` controls inside `.row-actions` using `off()`.
  - Multi-item collage: `<div className="collage" data-count={Math.min(4, count)} data-extra={extra || undefined}>...{extra > 0 && <span className="cover-extra">+{extra}</span>}</div>`.
  - Inline bulk confirmation: `<div className="bulk-question"><p role="status">Copy 640 items (34 GB)?</p><button type="button" className="primary-btn">Copy</button><button type="button">Cancel</button></div>`.
- **Standalone Sign-in (outside `AppShell`):** `.auth-gate.auth-layout.panel` with `.auth-picture`, `<form>`, `aria-invalid` + `aria-describedby` + `role="alert"`. Mount `ContextMenuHost`, `Tooltips`, and `useSingleOpening` if the standalone screen uses menus/tooltips.
