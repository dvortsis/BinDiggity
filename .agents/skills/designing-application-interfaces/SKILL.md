---
name: designing-application-interfaces
description: Legacy compatibility redirect for explicit requests naming designing-application-interfaces. Route current application UI work to application-interface-design and the canonical ui-design-skills foundations.
---

# Designing Application Interfaces — Legacy Compatibility Redirect

This skill is a **legacy compatibility redirect**. Its former standalone design rules were decomposed into canonical, single-owner skills under `ui-design-skills`. Do **not** apply independent design defaults from this file.

## Canonical replacements

When installed, route work directly to:

- **`application-interface-design`** — coordinating entry workflow, navigation, forms/recovery, tables/lists, overlays/focus, universal states, semantic color/surface discipline, accessibility, content integrity, Tailwind/daisyUI adapter, and evidence-based completion gate.
- **Subject foundations (consult as needed):** `layout-spacing`, `layout-grids`, `responsive-layout`, `typography-ui`, `component-geometry`, `iconography-ui`, `motion-ui`.
- **Optional aesthetic layer (only when explicitly requested or chosen for greenfield):** `minimalist-visual-style`.
- **Review / QA:** `design-review`.
- **Material Design 3 projects:** `material-design-3-ui`.

## Fallback when replacements are unavailable

If the canonical replacement skills are not installed in the current environment, note briefly that `designing-application-interfaces` is a retired redirect, then proceed cleanly without blocking the user's request: inspect and preserve the project's existing design system and semantic tokens, keep semantic HTML/keyboard/contrast/focus accessibility intact, handle loading/empty/error states honestly, and verify rendered behavior where tools permit. Do not invent competing typography, geometry, spacing, or palette defaults.
