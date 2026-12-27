---
name: "motion-ui"
description: "Defines UI motion duration, easing, entrance behavior, staggering, interruption, performance, reduced-motion support, and interaction animation. Use for transitions, hover/active feedback, modal motion, and animation polish."
---

# UI Motion

Motion explains change, hierarchy, or continuity without delaying work. This skill owns motion behavior and animation safety.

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

## Durations and easing (fallback when unresolved by levels 1–4)

- Routine UI transitions: ~`150–250ms`.
- Larger state or entrance transitions: ~`300–500ms`.
- Avoid slower motion unless the interaction genuinely requires it.
- Prefer **ease-out** for entering elements and **ease-in** for exiting elements; reserve linear easing for continuous motion where constant velocity is intentional (e.g., progress sweep, spinner).

## Immediate content availability and staggering

**Never delay access to meaningful content or essential interaction for an entrance animation.**

- Keep meaningful content **immediately available in the DOM** — do **not** use delayed DOM mounting as a visual stagger/reveal mechanism (delayed mounting risks layout shift, altered keyboard order, broken find-in-page, and delayed screen-reader discovery).
- Never leave mounted controls **visually invisible yet keyboard-focusable** while awaiting a reveal delay.
- When presentation-only staggering helps scan order (e.g., CSS/WAAPI animation on already-mounted non-critical visuals):
  - keep initial/fallback visibility safe if animation fails or is disabled;
  - use small steps (e.g., ~`40–80ms`) with a **bounded cumulative total delay** (avoid long cascades on long lists);
  - never withhold critical information, navigation, primary actions, or required form controls.
  - for example, cap a decorative sequence with `min(index, 3) × 50ms` so the last delay stays at 150ms even for 100 rows. Remove delays under reduced motion.
- Reserve **delayed mounting** strictly for genuine functional needs: lazy loading, virtualization, or deferred data acquisition — paired with reserved dimensions (no CLS) and accessibility checks.

## Interruption, cancellation, and state feedback

- Transitions must handle rapid toggling, repeated clicks, and cancellation cleanly (interrupt in place rather than queuing stuck animations).
- Hover, `focus-visible`, active (e.g., subtle `scale(0.98)` when appropriate), loading, and state transitions should reinforce state changes cleanly.
- Do **not** reanimate an entire dashboard, list, or page after minor filter, sort, edit, or background refresh updates.
- **Active-progress motion vs. distinct static states:** Subtle continuous animation (such as a low-contrast shimmer or barber-pole sweep) is justified on progress bars **only while work is genuinely moving** (actively transferring bytes, ingesting records, or advancing a counter). All non-moving states must remain completely still and be visually distinct from one another without relying on color alone:
  - **Active / running:** subtle moving indicator + live numeric progress/rate.
  - **Paused:** static bar, distinct neutral/amber pattern or pause icon + `"Paused"` label.
  - **Stopped:** static bar, muted unfilled/partial track + stop marker + `"Stopped"` label.
  - **Stalled (supposed to run, zero progress):** static bar with warning indicator/icon + elapsed stall duration + `"Stalled"` label.
  - **Completed:** static solid bar (or quiet muted text row where routine completion needs no emphasis).
- **Animation performance verification:** Limit active progress motion strictly to GPU-composited properties (`transform`, `opacity`), stop animations cleanly when rows leave the viewport or transition out of active state, and measure frame timing/CPU overhead with many concurrent active rows to confirm the animation does not slow scrolling or input responsiveness. Under `prefers-reduced-motion: reduce`, render a static progress track with clear active status text and icon.

Update expanded/selected state and focus with the logical action. On close, prevent interaction with an exiting visual copy. Cancel obsolete completion handlers if the user reopens it. Avoid making cleanup, navigation or focus restoration depend solely on `transitionend`, which may never fire after cancellation or with zero duration. Test open → close → reopen while tabbing and repeat with motion disabled.

## Performance

- Prefer GPU-composited `transform` and `opacity` properties.
- Avoid animating layout-triggering properties (`top`, `left`, `width`, `height`) when an equivalent transform works.
- Prevent layout shift and expensive reflow; apply `will-change` sparingly and only while actively animating.

## Reduced motion and motion safety

- Honor `prefers-reduced-motion: reduce` with an immediate or substantially reduced variant that preserves meaning and full functionality.
- Provide pause, stop or hide controls for applicable automatic movement, and a way to control nonessential auto-updates. Preserve progress text when removing a spinner.
- Avoid gratuitous continuous motion, scroll-jacking, parallax, or decorative "look alive" loops without a clear task or communication benefit.
- *(Note: aesthetic prohibitions such as no gradients belong to active visual-style skills like `minimalist-visual-style`, not motion safety.)*

## Review checklist

Verify purpose, duration/easing coherence, immediate content availability (no delayed-mount reveal or invisible focusable controls), capped stagger delay, clean interruption, no reanimation on routine updates, `prefers-reduced-motion` parity, compositor performance, and absence of gratuitous continuous motion.
Verify active-only progress motion stops immediately on pause/stop/stall/complete, non-moving states look distinct without color alone, reduced motion stays clear, and concurrent animated bars show negligible frame/CPU cost.
