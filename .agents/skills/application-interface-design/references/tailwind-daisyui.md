# Tailwind CSS and daisyUI Adapter

Load this reference **only** when the project uses (or explicitly requests) Tailwind CSS and/or daisyUI. Do not introduce Tailwind or daisyUI into projects that use a different styling system.

## Verify installed versions independently

Tailwind CSS and daisyUI evolve independently. Never assume a fixed version pairing or paste syntax from a different major release.

Before editing:
1. Check `package.json` / lockfile for the exact installed `tailwindcss` version and `daisyui` version (and plugin configuration).
2. Inspect CSS entry files (e.g., `@import "tailwindcss"`, `@plugin "daisyui"`, or `tailwind.config.*` for older setups) to see configured themes, prefix, custom tokens, and breakpoints.
3. Verify component class names and modifiers against the installed daisyUI version's actual contract before using them.

## Semantic tokens and themes

- Prefer daisyUI semantic tokens (`base-100`, `base-200`, `base-300`, `base-content`, `primary`, `primary-content`, `secondary`, `accent`, `neutral`, `info`, `success`, `warning`, `error`) over hard-coded color utilities (`bg-white`, `text-gray-500`, `bg-blue-600`).
- Validate **every theme configured in the project** (do not invent or force a light or dark theme that the product does not support).
- Do not assume a semantic token carries identical luminance contrast across themes; verify rendered contrast on primary, muted, bordered, and overlay surfaces.
- Keep component radii, control heights, and borders aligned with the project's theme config and `component-geometry` fallback rules.

Pair surface and content tokens, e.g. `bg-primary text-primary-content` for a primary action. Keep complete utility names in a static variant map instead of constructing `bg-${tone}` dynamically. Verify the production build emits them. Inspect computed styles for plugin specificity, scoped themes, prefixes and portal hosts outside `data-theme`. A modal rendered under the document body may otherwise inherit the wrong tokens.

For a Tailwind-only project use its own semantic aliases and primitives. Where configured, `min-w-0` on a shrinking item and `overflow-x-auto` on a nested table wrapper solve different problems. Inspect both the page and local scroll widths at the actual breakpoint.

## Composition and extraction discipline

- Prefer daisyUI primitives (`btn`, `input`, `select`, `textarea`, `card`, `drawer`, `modal`, `menu`, `table`, `badge`, `alert`, `tooltip`) when they satisfy accessibility and interaction semantics; extend cleanly with Tailwind utilities rather than rebuilding them from scratch.
- Do not substitute styling classes for real HTML/ARIA behavior (e.g., where supported, use `<dialog class="modal">` opened with `showModal()` and real `<button>` elements over styled `<div>`s).
- Watch daisyUI / Tailwind clipping interactions: check `overflow` on `.card`, `.drawer-content`, and `.table` wrappers before placing dropdowns, popovers, or tooltips inside them.
- Avoid long repeated utility strings scattered across feature pages — extract stable, semantic React/framework primitives or theme-level component variants once a pattern repeats meaningfully.
- Use responsive modifiers (`sm:`, `md:`, `lg:`, `xl:`, `2xl:`) and container queries (`@container`, `@sm:`, `@md:` when supported) deliberately based on actual composition transitions, not mechanically on every property.
- Inspect the project's actual breakpoint definitions rather than equating Tailwind names directly to Fluent or arbitrary pixel ranges.
