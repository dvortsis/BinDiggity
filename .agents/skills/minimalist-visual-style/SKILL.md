---
name: "minimalist-visual-style"
description: "Applies an optional utilitarian editorial-minimalist aesthetic (flat surfaces, quiet chrome, no gradients, restrained composition) when explicitly requested or deliberately chosen as the greenfield visual direction. Do not auto-apply solely for generic 'clean' or 'modern' wording."
---

# Minimalist Visual Style

Apply a calm, editorial, utilitarian aesthetic **when explicitly requested or deliberately selected as the greenfield visual direction**. Do not force this aesthetic onto unrelated branded products or auto-apply it simply because a prompt says "clean" or "modern."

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

## Companion owners (do not redefine here)

Defer technical decisions to their canonical owners:
- `layout-spacing` (spacing ramp & density)
- `layout-grids` (grid mechanics & alignment)
- `responsive-layout` (breakpoints & adaptation)
- `typography-ui` (type roles, optical sizing, scale)
- `component-geometry` (radii, borders, pill rule, target bounds)
- `iconography-ui` (icon family & canonical emoji rule)
- `motion-ui` (timing, easing, reduced motion)
- `application-interface-design` (universal anti-slop copy, realistic data, workflows, semantic color/surface discipline)

## Positive editorial craft principles

- Favor document-like, editorial clarity and decisive scale contrast over generic SaaS ornamentation.
- Let typography, whitespace, alignment, and crisp shared edges carry visual hierarchy.
- Use quiet, flat, restrained surfaces so user content and primary actions remain dominant.
- Use asymmetrical grid-aligned compositions when hierarchy benefits from unequal weight (`layout-grids`), avoiding uniform card walls where items differ in importance.
- Group meaningfully with whitespace and subtle hairlines rather than wrapping every section in a card.

## Style-specific negative constraints (when this aesthetic is active)

- **Do not use gradients** (surface, text, button, or background depth gradients).
- Do not use neon accents, glowing borders, or 3D glassmorphism.
- Avoid heavy drop shadows; keep only restrained product elevation where depth aids clarity.
- Defer pill-button restrictions to `component-geometry` and emoji restrictions to `iconography-ui`.
- *(Universal rules banning fake KPIs, `John Doe`/`Acme Corp`/`Lorem Ipsum`, and AI-copy clichés live in `application-interface-design` so they govern ALL interfaces, not just minimalist ones.)*

## Worked reduction

For a review queue, place the queue name and count on one leading edge, align due dates down a shared column and give the selected record a clear marker plus text. Remove repeated icon boxes and nested panels. Keep the deadline, row action, keyboard focus ring and error explanation visible. For a publication index, lead with the most recent title and a purposeful crop, then align supporting dates and bylines. Avoid giving every entry a cover treatment.

## Imagery

- Use imagery only when it serves comprehension, context, hierarchy, or product expression.
- Prefer purposeful, cleanly cropped photography or coherent illustration sets — never decorative background filler behind empty sections.

## Execution

1. Confirm this aesthetic is authorized by the user or deliberately selected for an unstyled/greenfield screen.
2. Defer spatial, grid, responsive, typography, geometry, icon, and motion decisions to their canonical owners.
3. Use project-defined semantic color roles only (`application-interface-design`).
4. Strip ornamentation that fails to improve comprehension or product character.
5. Inspect the first viewport at working and narrow widths. Name what draws the eye first, what follows and which controls still read as interactive. Restore cues or density if removing decoration made the next action harder to find.
