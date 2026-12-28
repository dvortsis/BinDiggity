# Upgrading from Earlier Kit Versions

## Receipt-based upgrade (`.app-design-kit.json`)

When the app was installed using `scripts/scaffold_kit.py`, it contains a `.app-design-kit.json` receipt recording `sourceRevision`, `mode`, `prefix`, and per-file SHA-256 hashes.

Run a dry-run first:

```bash
python -B scripts/scaffold_kit.py --upgrade --dest /path/to/app/src/ui --dry-run
```

Then apply once the plan looks clean:

```bash
python -B scripts/scaffold_kit.py --upgrade --dest /path/to/app/src/ui
```

How 3-way reconciliation works:
- **Unchanged upstream & locally modified:** kept untouched (`skippedLocalEdit`).
- **Deleted locally & unchanged upstream:** kept deleted (`skippedDeleted`).
- **Changed upstream & unmodified locally:** backed up to `.app-design-kit-backup-<id>/` beside `src/ui`, then updated atomically.
- **Changed both locally and upstream (conflict):** untouched, reported in `conflicts`, exits non-zero, and aborts before writing **any** file. To establish the new baseline after manually merging a conflicted file while keeping your local edits, rerun with `--resolve <rel-path>` (repeatable):
  ```bash
  python -B scripts/scaffold_kit.py --upgrade --dest /path/to/app/src/ui --resolve components/Tray.tsx
  ```
  This leaves your merged file untouched on disk and records the new upstream hash in `.app-design-kit.json`, so future upgrades will not repeat the conflict.
- **Changed `--prefix`:** refused during `--upgrade` because changing `STORAGE_PREFIX` orphans saved user preferences in `localStorage`. Non-React upgrades also reject `--prefix`.

## Source revision history

### Revision `2026-12-27` (second version; upstream `package.json` still `1.0.0`)

Use the source revision date and checksums in `assets/kit-manifest.json` — do **not** infer an upstream `2.0.0` version number.

For an app upgrading from the first version:

| Area | Files to take | Follow-up app changes |
|---|---|---|
| **Bottom-aligned entity rows** | `"A list of entities"` section in `ui/styles/patterns.css` | Order each row as `.entity-identity`, `.entity-about`, `.entity-status`, `.entity-counts`, `.row-actions`. Use an empty `.meter[data-none]` placeholder where no active bar exists, and render a state line on every row |
| **Taking-away vocabulary** | Verb table in [principles-and-wording.md](principles-and-wording.md) | Replace `"Discard"` everywhere and rename `"Clear selection"` → `"Deselect all"` |
| **Bulk Clear vs. Delete** | `.queue-selection` in `ui/styles/patterns.css` | Follow the Queue blueprint in [page-blueprints.md](page-blueprints.md) and [behavior-and-states.md](behavior-and-states.md) |
| **Rule builder (optional)** | `RuleBuilder.tsx`, `RuleFlow.tsx`, `ruleModel.ts`, `ruleParts.ts`, `ruleDrag.tsx`, `SuggestField.tsx`, new icons in `Icons.tsx`, and the last two sections of `patterns.css` | Only needed if the app provides rules, filters, or automation |
| **Filter chips spacing** | `.filter-chips .link-button` in `ui/styles/workspace.css` | Gives `"Clear all"` breathing room beside applied filter chips |

Skins, palettes, tokens, and `AppShell` did not break compatibility between the first and second versions.

## Legacy untracked installations (no `.app-design-kit.json`)

Do **not** blindly run `--force` over a customized `src/ui/`:
1. Run `python -B scripts/scaffold_kit.py --mode react --prefix <existing-prefix> --dest <temp-dir>` to materialize a clean target copy.
2. Diff `<app>/src/ui` against `<temp-dir>` to identify local edits (especially `STORAGE_PREFIX`, brand accent in `skins.ts`, custom palettes, and added icons).
3. Merge upstream changes manually, preserving `STORAGE_PREFIX` and custom additions.
4. Once reconciled, optionally copy the verified receipt or keep future upgrades tracked.
5. Run `check_contrast.py`, `audit_kit.py`, your app's TypeScript build (`tsc --noEmit`), and the rendered checklist in [acceptance-checklist.md](acceptance-checklist.md).
