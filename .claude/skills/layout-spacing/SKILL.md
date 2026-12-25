---
name: "layout-spacing"
description: "Defines spacing, proximity, whitespace hierarchy, density, and spatial rhythm for modern interfaces. Use when deciding gaps, padding, grouping, section separation, or whether whitespace can replace visual dividers."
---

# Layout Spacing

Use space to communicate relationships, hierarchy, rhythm, and focus. This skill owns spacing and whitespace decisions. Grid structure belongs to `layout-grids`; breakpoint behavior belongs to `responsive-layout`.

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

## Core principles

- Elements in close proximity are perceived as related; increasing distance weakens perceived relationship.
- Repeated spacing patterns imply equal weight and connection.
- Use whitespace to form logical groups **before** adding borders, boxes, or dividers.
- Whitespace is structural, not leftover space — more surrounding whitespace increases visual prominence.
- Dense information can be appropriate, but avoid making the entire screen uniformly dense.
- Keep tightly related controls compact while giving focal regions and major transitions roomy breathing room.

## Default spacing ramp (fallback when unresolved by levels 1–4)

Fluent 2-inspired `4px` base ramp:

`0, 2, 4, 6, 8, 10, 12, 16, 20, 24, 28, 32, 36, 40, 48, 52, 56`

The `2px`, `6px`, and `10px` values are optical exceptions for fine internal alignment (including icons).

### Compact working role map

Prefer this smaller working subset rather than picking arbitrarily across 17 values:

| Role | Typical range | Examples |
|---|---|---|
| Micro / internal | `4–8px` (optical `2px`/`6px`) | Label to its field, icon to text, inline metadata |
| Component / group | `12–16px` | Between field groups, card internal rhythm, sibling controls |
| Region / section | `24–48px` | Major layout sections, page margins, dashboard band separation |

Do not introduce arbitrary off-ramp values when a supported token expresses the same relationship.

For example, try 4px from each label to its field, 12px between fields and 24px before a new section. Put a field error inside its group, closer to the field than to the next label. Use one owner for each gap, typically the parent stack. Check computed distance for doubled margins, wrapper padding and default prose styles before adding a token. In compact mode tighten repeated row padding first, retaining section boundaries and usable hit areas.

## Logical properties and optical adjustment

- Prefer logical CSS spacing properties (`margin-inline`, `padding-inline`, `margin-block`, `padding-block`, `gap`) so layouts mirror cleanly in RTL locales.
- Prefer visual alignment over blindly repeating the same spacer — text and icons often need different offsets because glyph bounding boxes differ.
- Typography metrics, borders, chart geometry, and optical corrections do not have to use spacing-ramp values when another value is functionally correct.

## Density

- Touch-heavy and reading surfaces should generally be roomier than dense productivity or analytics workspaces.
- Dense data regions may stay compact when scanning efficiency benefits; separate dense regions with larger whitespace so hierarchy holds.
- Never increase whitespace so much that related controls feel disconnected or routine tasks require excessive scrolling.

## Review checklist

Verify:
- related elements are closer than unrelated elements;
- whitespace creates visible grouping before adding boxes or dividers;
- repeated patterns follow the compact role map consistently;
- large gaps express intentional hierarchy rather than decoration;
- dense regions are locally dense, not globally overwhelming;
- logical spacing properties support RTL where applicable;
- one-off values are justified by optical or functional needs.
