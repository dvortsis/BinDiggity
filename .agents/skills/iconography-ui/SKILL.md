---
name: "iconography-ui"
description: "Defines UI icon-family selection, stroke/weight consistency, sizing, optical alignment, RTL mirroring, labeling, emoji policy, and icon accessibility. Use for navigation icons, actions, status symbols, empty states, and icon-system cleanup."
---

# UI Iconography

Use icons as functional symbols, not generic decoration. This skill owns icon-system and canonical emoji decisions.

## Authority and precedence

Apply decisions in this order:

1. Hard constraints: safety, security, privacy, truthful data, and essential functional correctness.
2. Explicit user requirements and applicable accessibility obligations; when a requirement conflicts with accessibility, data clarity, or core operability, surface the conflict explicitly and propose an accessible way to meet the user's goal rather than silently violating either.
3. Task, analytical, and platform requirements necessary to complete the user's goal and preserve meaning.
4. Established coherent product system or explicitly selected design language within the authorized scope, evaluated per subject (`preserve`, `improve within conventions`, `fill unresolved gap`, or `replace under explicit redesign authority`).
5. Canonical subject-owner defaults for decisions still unresolved by levels 1–4.
6. Optional aesthetic refinements consistent with the selected direction.

- **Ownership vs. authority:** Subject ownership determines *which skill resolves an unresolved decision*; precedence determines *what existing constraints that decision must respect*.
- **Explicit style selection:** An explicit user request sets the scope and design direction at level 2; a style skill supplies aesthetic guidance within that authorization.
- **Color ownership:** No skill imposes a product hue palette or forces light/dark mode. Color choices belong to the user, product, or project.

## Family selection and installed-library verification

1. **Preserve the project's existing coherent icon family** (including in daisyUI or component-library apps). Do not introduce a second icon library unnecessarily.
2. **Verify installed dependencies** before importing icons or proposing a new package. If a required symbol is missing, prefer an existing compatible icon or clear text label rather than mixing libraries.
3. **Fallback when no icon system exists (level 5):** prefer **Phosphor Icons** (Bold or Fill weights) or **Radix UI Icons**. Never default to a mixture of icon libraries.

## Consistency

Standardize across the product:
- visual weight and stroke/fill treatment (never mix thin-line and filled icons casually);
- bounding-box size and optical size relative to adjacent text cap height;
- baseline/center alignment and corner/terminal character where practical.

## Usage, discoverability, and accessibility

- Prefer familiar, recognizable symbols; pair ambiguous icons with concise visible text labels.
- Add icons to buttons when they improve recognition, not merely to decorate every action.
- Reserve icon-only buttons for universally understood actions or genuinely constrained contexts — **always** provide an accessible name (`aria-label` or visually hidden text) and, where pointer hover is available, a descriptive tooltip (never rely on tooltips for touch discovery alone).
- Hide purely decorative icons from assistive technology (`aria-hidden="true"`). Functional standalone icons require an accessible name via the icon or its containing control.
- Do not rely on icon color alone to convey meaning or state.
- **Brand-artwork boundary in data results:** Never reuse product logos, wordmarks, mascots, or unrelated brand artwork as generic placeholders for records, attachments, or file types inside search results, data rows, job lists, or media tiles. Use consistent semantic type glyphs from the active icon family paired with concise, readable type labels where differentiation aids scanning (avoiding unnecessary all-caps labels per `typography-ui`). Reserve product brand artwork for shell identity, empty/onboarding states, and About views; legitimate entity or source logos that identify the actual underlying record remain distinct and appropriate.

For repeated row actions, label the button with its scope (e.g. `Edit invoice 1042`) and hide the child SVG from assistive technology to avoid double naming. For a two-state control use a stable name with `aria-pressed` or an action label that changes with the next action. Keep the visible label in the accessible name. Check keyboard focus and hit area on the control, independently of glyph size.

## Directional mirroring (RTL)

- **Mirror** directional icons that signify reading/navigation flow (`back`/`forward` arrows, chevrons, undo/redo where culturally directional, progress indicators, sidebar collapse/expand) in RTL locales.
- **Do not mirror** universal physical/brand objects, clocks, checkmarks, media play/pause controls (unless product standards specify), or symbols with fixed real-world orientation.

Check whether the installed icon component already mirrors before applying a transform. Mirror the glyph alone to keep digits and labels readable.

## Canonical emoji rule

Do **not** use emoji as product-interface icons, headings, markup chrome, or alt text unless the product's established language or an explicit user request calls for them.

## Optical alignment

Evaluate the visible glyph rather than only its CSS box. Account for internal icon padding/whitespace and use `layout-spacing` optical exceptions (`2px`, `6px`) when centering or baseline-aligning icons beside text.

## Review checklist

Verify single icon family, verified dependency availability, consistent weight/size, optical alignment, RTL mirroring, recognizable labeling & icon-only accessible names, decorative hiding, absence of product/unrelated brand logos or mascots used as generic item/file-type placeholders inside results or task rows, and emoji policy compliance.
