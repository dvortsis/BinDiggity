# AntV Infographic Implementation Adapter

Load this reference **only** when implementing or customizing an explanatory visual with **`@antv/infographic`**. Do not add `@antv/infographic` to projects that can satisfy a simple explanatory layout cleanly with semantic HTML, CSS, or existing components.

## AntV separation model

AntV Infographic separates:
- **Information structure / data** (items, labels, descriptions, values, times, icons, nodes/relations) from
- **Graphic semantics / design** (template layout, visual tokens, theme).

Verify the installed `@antv/infographic` package version and APIs before implementation.

## Application architecture (proportional investment)

- **Repeated product patterns:** wrap AntV behind a centralized product component (e.g., `<AppInfographic template="process-horizontal" data={data} ariaLabel="..." />`) owning initialization, project theme mapping, typography mapping, icon/resource loading, responsive sizing, accessible fallback, allowed template registry, and safe defaults. Feature code passes structured data only — never raw styling or arbitrary syntax.
- **Lightweight one-off visuals:** when governance, security, and reuse needs are minimal, a direct scoped wrapper/render inside the feature is acceptable — avoid building an elaborate registry solely for a single static graphic.

## Curated template registry and custom templates

When centralizing repeated patterns, expose semantic names describing communication structure rather than raw AntV catalog IDs:
`process-horizontal`, `process-vertical`, `timeline`, `comparison`, `hierarchy`, `sequence`, `cycle`, `relationship`, `feature-map`, `metric-story`.

Use `registerTemplate` centrally when a recurring product pattern needs a stable layout defining structure, item/title treatment, spacing, and icon behavior. Keep copy and page-specific brand styling out of reusable templates.

## Theme discipline and active style constraints

Map the infographic theme to the project's established typography, semantic color tokens (including daisyUI semantic tokens when used), iconography, geometry (`component-geometry`), spacing (`layout-spacing`), and supported theme modes. Never create a competing infographic brand inside the product.

When `minimalist-visual-style` is active:
- No gradients, no hand-drawn/rough stylization, no neon/decorative multicolor palettes, no heavy shadows, no 3D effects, no ornamental backgrounds, and no purely decorative icons.
- Prefer flat SVG shapes, restrained connectors, and strong typography.

## Data modeling and declarative syntax

Prefer structured data fields (`label`, `desc`, `value`, `time`, `icon`, nodes/relations) rather than embedding presentational syntax inside copy strings.

Use AntV's declarative syntax when generating dynamically, authoring via AI, or streaming renders. Keep generation deterministic where possible and validate/sanitize dynamic input so untrusted content cannot inject arbitrary theme or resource configuration.

### Example of a product-side contract

```json
{
  "template": "process-horizontal",
  "items": [
    {"id": "intake", "label": "Receive referral", "desc": "Record the source"},
    {"id": "review", "label": "Check eligibility", "desc": "Confirm required documents"}
  ]
}
```

This is wrapper input. Map the semantic template to a vetted installed template and adapt fields to its schema. Validate unique IDs, relation endpoints, required fields, length limits, finite values and allowed resource keys before rendering. Treat labels as text. Prefer structured options when interpolation could turn a newline in a label into a syntax directive. For streaming, hold incomplete input as a preview and validate the complete model before saving.

Generate a sibling ordered list from the same items. On container resize switch to `process-vertical` if labels collide, preserving order, focus and edits. Update the existing instance or dispose it with its observers before recreating. Check for duplicate SVG IDs across repeated instances. If rendering or icon loading fails, keep the semantic content readable.

## AI-generated infographic loop

1. Infer communication goal.
2. Select information structure.
3. Choose an approved semantic template (or lightweight one-off).
4. Generate structured content (concise labels/descriptions — no paragraph-length nodes).
5. Validate required fields (and run `analytics-validation` if real quantitative claims appear!).
6. Render.
7. Visually inspect rendered output.
8. Revise overflow, hierarchy, spacing, wrapping, or icon choices.
9. Verify the accessible semantic equivalent fallback.

## Editing mode

Enable AntV's editable mode **only** when the product explicitly requires user editing. When enabled, preserve schema validity, constrain templates/themes to approved options where brand consistency matters, and validate output before persistence. Support cancel and recovery, provide labeled keyboard and non-drag controls for rearrangement, and regenerate the accessible equivalent after edits.

## Security and dependency hygiene

Treat infographic syntax, resource URLs, and dynamically loaded SVG assets as **untrusted inputs** whenever they originate outside the application:
- Validate and sanitize remote resources; restrict allowed resource loaders.
- Never load arbitrary third-party SVG URLs directly from user input.
- Pin and review `@antv/infographic` dependency versions using the project's lockfile and security scanning practices.

## References
- AntV Infographic: https://infographic.antv.vision/
- Getting Started: https://infographic.antv.vision/learn/getting-started
- Infographic Syntax: https://infographic.antv.vision/learn/infographic-syntax
- Custom Templates: https://infographic.antv.vision/learn/custom-template
- Theme: https://infographic.antv.vision/learn/theme
- GitHub: https://github.com/antvis/Infographic
