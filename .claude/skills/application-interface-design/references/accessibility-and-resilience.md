# Accessibility, Modern CSS/DOM Resilience, State Continuity, and Performance

Load this reference when implementing interactive widgets, responsive shells, overlays, sticky chrome, RTL/localization, complex layouts, or performance-sensitive views.

## Operational WCAG 2.2 baseline

Use semantic HTML before ARIA (`<button>`, `<a href>`, `<label>`, `<fieldset>/<legend>`, `<main>`, `<nav>`, `<header>`, `<table>`/`<th scope>`).

Apply these frequently missed WCAG 2.2 criteria:

- **2.4.11 Focus Not Obscured (Minimum):** When a control receives keyboard focus, it must not be completely hidden behind sticky headers, sticky footers, cookie banners, floating toolbars, or open drawers. Use `scroll-margin-block-start` / `scroll-padding-block-start` and verify by tabbing through the rendered page.
- **2.5.7 Dragging Movements:** For author-controlled dragging provide a single-pointer non-dragging alternative unless dragging is essential. Keyboard support alone does not satisfy this requirement. Offer equivalent controls (e.g., move up/down buttons, menu action, direct numeric input).
- **2.5.8 Target Size (Minimum):** Interactive targets meet `24×24` CSS px minimum unless a defined exception applies (spacing, inline text link, equivalent control, user-agent default, or essential layout). Treat `44×44` CSS px (web), `44×44pt` (native iOS) and `48×48dp` (Android) as preferred ergonomic touch targets via `component-geometry`.
- **3.3.7 Redundant Entry:** Do not force users to re-type information already supplied in the same multi-step process; prefill or allow selection. Exceptions include essential repetition, security and previously supplied data that is no longer valid.
- **3.3.8 Accessible Authentication (Minimum):** Check each authentication step, including one-time codes. Allow paste, autofill and password managers. Provide a path without recall, transcription or puzzle solving, or assistance that completes the task. When relying on the narrower object-recognition or personal-content exceptions, verify the [actual criterion](https://www.w3.org/WAI/WCAG22/Understanding/accessible-authentication-minimum.html).

Additional operational checks:

- **Composite widgets & roving tabindex:** Preserve native behavior first. For custom tabs, menus, toolbars and trees, implement the pattern's entry, exit, selection and arrow-key movement (`roving tabindex` or `aria-activedescendant`) matching standard W3C APG patterns.
- **Live regions (`aria-live`):** Assign one clear owner for announcing async status updates, filter result counts, and validation messages (`polite` for non-urgent updates, `assertive` / `role="alert"` sparingly for urgent errors). Avoid duplicate announcements from stacked toasts and inline banners. Mount an empty status container before updating its text, outside any region still marked busy. Announce the settled result after rapid changes.
- **Distinct visual states:** Hover, `focus-visible`, selected, active/pressed, and disabled must each be clearly distinguishable without relying on color alone.
- **High contrast & forced colors:** Avoid removing native outlines or borders in ways that collapse under `forced-colors: active` (Windows High Contrast) or `prefers-contrast: more`. Use real CSS borders/outlines (`outline: 2px solid transparent` fallback where box-shadow rings vanish in forced colors).
- **Text scaling & zoom:** Test 200% text resizing separately from reflow at 320 CSS px width (e.g. 1280px at 400% zoom) or 256 CSS px height for horizontal reading flow. Contain two-dimensional scrolling to parts that genuinely require it. Test user overrides together where applicable, including 1.5× line height, 2× paragraph spacing, 0.12em letter spacing and 0.16em word spacing. Check for clipped labels or lost actions.
- **Automated vs. manual testing:** Static scanners can flag missing labels and some contrast defects. Exercise keyboard paths in a browser and check actual announcements with assistive technology.

## Qualified modern CSS and DOM failure traps

Apply each technique where its applicability condition holds — never as a blind find-and-replace.

### Viewport units (`100vh` vs. `svh` / `dvh`)

- Prefer natural document flow over locking pages to full viewport height.
- When a layout genuinely needs viewport-bound height (app shells, full-screen sheets, split panes):
  - Choose `svh` (small viewport height) when stability matters and resizing during browser chrome collapse would cause disruptive jumps.
  - Choose `dvh` (dynamic viewport height) when tracking changes in browser chrome matters more than height stability (e.g., bottom-anchored composer inside mobile browser chrome).
  - Never blindly substitute `100dvh` for every `100vh`; test short landscape heights, mobile virtual keyboards, `env(safe-area-inset-*)`, zoom, and internal scroll containers.

### Flex and grid intrinsic-minimum overflow blowout

- Flex/grid items can retain a content-based automatic minimum and a bare `1fr` track has an automatic minimum, so a long URL, email, code block, or wide table can blow out the entire container.
- Fix at the track/item boundary using `min-inline-size: 0` (`min-width: 0`) on flex/grid children that should shrink, and `minmax(0, 1fr)` for equal-fraction grid tracks.
- Never apply `overflow: hidden` blindly to silence blowout — that silently clips focus rings, tooltips, and essential content.

### Anchored overlay clipping

- Do not place dropdowns, tooltips, popovers, or combobox lists inside ancestors with `overflow: hidden` or `overflow: auto` that clip them.
- Use native top-layer `<dialog>` / Popover API, portals rendered outside clipping ancestors, or collision-aware positioning when supported by the project stack.

### Stacking context and `z-index` discipline

- Avoid arbitrary values (`z-[9999]`, `z-50` everywhere).
- Define a small semantic layer scale once in theme tokens (e.g., `base`, `sticky`, `popover/dropdown`, `overlay/drawer`, `modal`, `toast`) and remember that `transform`, `opacity < 1`, `filter`, and `isolation: isolate` create new stacking contexts that trap children.

### Sticky header and anchor clearance

- Account for actual sticky header and footer heights with `scroll-padding-block-start` and `scroll-padding-block-end` on the scroller. Reserve `scroll-margin-block-start` for extra target clearance. Applying the full offset twice creates a double gap. Recheck after wrapping and zoom.
- For a bounded shell use `grid-template-rows: auto minmax(0, 1fr) auto` and `min-block-size: 0; overflow: auto` on its central pane. If header and footer consume the viewport, return to document flow. Test Tab and Shift+Tab through both edges.

### Native HTML primitives

- Prefer native `<dialog>` (for modal dialogs), Popover API (`popover` attribute), `inert` (for disabling background trees behind custom modals/drawers), and `<details>/<summary>` (for simple disclosures) when browser targets and existing project primitives allow them.
- Open a modal with `showModal()`. The `open` attribute alone and `show()` are nonmodal. A popover enters the top layer without making the rest of the page inert. Keep a dialog's portaled controls inside its active subtree. Positioning alone cannot escape an ancestor clip or a modal inert boundary.
- Do not mix a custom JS focus trap with native modal `<dialog>` in ways that break `Escape` or screen-reader virtual cursors.

### Internationalization, RTL, and long content

- Use logical CSS properties (`margin-inline`, `padding-inline`, `inset-inline-start`, `inset-inline-end`, `border-inline-start`, `text-align: start`) so layouts mirror cleanly in RTL locales.
- Test long translated labels (+30–40% expansion), unbreakable strings (hashes, IDs, URLs, long compound words), and large numbers.
- Never truncate names, codes, or critical values silently without a recovery path (wrapping, tooltip/title *plus* accessible detail/expansion, or full-value view).

## Responsive state continuity

- Treat responsive adaptation (reposition, resize, reflow, show/hide, re-architect) as a presentation change over **one shared source of state**.
- Do **not** render duplicate hidden mobile and desktop DOM trees for the same interactive form, drawer, or filter panel — duplicate trees split state, break form submission, create duplicate IDs, and confuse assistive technology.
- Preserve drafts, keyboard focus, active selection, applied filters, and scroll position when the viewport resizes across a breakpoint or switches between split and single-view flows.

## Proportional performance and perceived responsiveness

- **Input & interaction latency budget (`≤ 100 ms` illustrative initial-feedback target) & load testing:** Target initial visible acknowledgement (destination switch, active pressed state, menu/dialog/panel open, or layout-matched skeleton reserving final dimensions) within `≤ 100 ms` from input — measured separately from operation completion or final data render, both **idle** and **under realistic active background work** (e.g., live sync, indexing, bulk imports). Record action, workload, environment, idle vs. busy timing, and delta for any surface exceeding target. Debounce expensive live search/filtering without stalling text input.
- **Action-specific repeated-activation protection:** Test rapid repeated pointer and keyboard activation (including double-clicks and repeated `Enter`) under representative load across forms, navigation triggers, menu openers, modal triggers, and row actions. Prevent unintended duplicate mutations, stacked dialogs, duplicate navigation entries, and conflicting pending work while preserving intentional toggles and repeated actions. Avoid blanket debounce timers that add latency or swallow legitimate keyboard input, and pair UI guards with operation-level idempotency (`references/workflows-and-patterns.md`) for consequential mutations.
- **Layout stability (CLS):** reserve dimensions for images, embeds, skeletons, async panels, and inline validation slots so content does not jump while users read or click.
- **Asset & font discipline:** load only needed weights/assets, size images intentionally with explicit aspect ratios, and avoid adding heavy dependencies when existing platform or framework capabilities solve the task.
- **Background refresh:** keep existing readable content visible during silent refreshes with a subtle status indicator rather than flashing blank skeletons over data the user is already reading.
