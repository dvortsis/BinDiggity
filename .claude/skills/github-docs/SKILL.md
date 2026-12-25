---
name: github-docs
description: Writes complexity-appropriate GitHub Markdown documentation for a repository (root README.md, focused docs/*.md topic pages, or a full docs/ hub) grounded in actual project files, with ample real screenshots captured or reused whenever available or runnable. Does NOT create a separate chaptered user's guide unless explicitly asked; supports an opt-in textbook user-guide profile when requested. Scales detail to app complexity (simple, standard, comprehensive, user-guide) and enforces structure, calm voice, safe defaults, secrets hygiene, and visual evidence with a lint gate. Use for GitHub READMEs, docs folders, setup or deployment docs, and configuration/troubleshooting guides. Not for API reference generators, Word/PDF documents, slides, or Confluence pages.
version: 2.0.0
---

# GitHub Docs

Write clear, accurate, repo-native GitHub Markdown grounded in the project's actual files and real screenshots.

**Default rule — no separate user's guide unless asked:** Produce repository documentation (`README.md` plus focused `docs/*.md` topic pages only as complexity warrants). Do **not** create a separate chaptered user's guide (`01-*.md`, `Chapter N:`, `What you will learn`, `Key takeaways`, `Check your understanding`, `appendix-a-answers.md`, `glossary.md`, `revisions.md`, or `index.md`) unless the user explicitly asks for a separate user's guide.

## 0. Preflight (first, before any other work)

Run `python -B scripts/preflight.py` (or `python3 -B`) from this skill's folder (the folder containing this `SKILL.md`). Always pass `-B` so `__pycache__` is never written. On `READY`, continue. If it fails or is missing, stop and say once: "The github-docs skill loaded without its supporting files. Please attach `github-docs.zip` to this chat, or ask the agent owner to re-upload it as a .zip." Never hand-write, approximate, or skip a script.

## 1. Pick the right complexity tier

Run `discover.py` (Step 2), inspect the codebase, and pick the **smallest tier that serves the app completely** (`references/structure.md`):

| Profile | When to use it | Output |
|---|---|---|
| `simple` | Small CLI, single-purpose library/script, or minimal single-screen app | Root `README.md` only (+ `assets/` screenshots if visual). No `docs/` folder. |
| `standard` | Typical web/desktop/API/self-hosted app with moderate config and 1–2 install paths | Strong root `README.md` + only needed `docs/*.md` topics (e.g., `installation.md`, `configuration.md`, `security.md`, `troubleshooting.md`). No `Chapter N:`, quizzes, glossary, or index. |
| `comprehensive` | Multi-service platform, complex self-hosted/NAS/enterprise app, or broad deployment matrix | Root `README.md` entry + `docs/README.md` hub (task finder + contents) + modular topic pages (architecture, install, configuration/settings, security, operations, troubleshooting). |
| `user-guide` | **Opt-in only** for an explicit user's guide or textbook manual | Full chaptered guide (`01-*.md`, objectives, takeaways, check questions + Appendix A, Appendix B, glossary, revisions, index). |

## Workflow

1. **Frame.** Read `references/audience.md` and `references/voice.md` once. Confirm the app name, version, install methods, and audience. Infer what you can from the repo; ask once, in one line, for true blockers.
2. **Facts.** Run `python -B scripts/discover.py --project <repo> --out <temp-dir>/setup.facts.md` (write `setup.facts.md` outside the skill folder and repo unless requested). It suggests a complexity profile (verify against the codebase — don't follow the heuristic blindly), detects existing screenshots, runnable preview/capture scripts, ports, paths, env vars, masked secrets, Unraid/Compose/Dockerfile/installer facts, settings source files, `CONCEPTS`, and `OPEN` questions. Every fact in the docs must trace to `setup.facts.md`, a file you read, or the user. Never invent a label, button, default, or behavior.
3. **Scaffold (optional for new docs).**
   - `simple`: `python -B scripts/docs_tool.py new <repo> --profile simple --title "<App>" --app "<App>"`
   - `standard`: `python -B scripts/docs_tool.py new <repo>/docs --profile standard --app "<App>" --topics "Installation;Configuration;Security;Troubleshooting"`
   - `comprehensive`: `python -B scripts/docs_tool.py new <repo>/docs --profile comprehensive --title "<App> documentation" --app "<App>" --topics "Architecture;Installation;Configuration;Security;Operations;Troubleshooting"`
   - `user-guide`: `python -B scripts/docs_tool.py new <repo>/docs --profile user-guide --title "<App> setup guide" --app "<App>" --chapters "Before you start;Install <App>;..."`
   - `new` never overwrites existing files; edit existing docs in place instead.
4. **Screenshots (real captures first).** Read `references/screenshots.md` once whenever the app has a UI or rich TUI:
   - Reuse and verify existing up-to-date captures in the repo or user attachments.
   - Actively capture **ample real screenshots** whenever you can start or render the app (browser tool, Playwright, Puppeteer, headless Chromium, Storybook, desktop capture, or terminal renderer). Target `simple`: 1–2, `standard`: 3–6+, `comprehensive`: 6–12+. Seed realistic synthetic data, redact any secrets/PII, visually inspect every image, and stop temporary servers afterward.
   - Fall back to `docs/images/SHOTLIST.md`, Mermaid diagrams, or source-gated stamped SVGs (`docs_tool.py figure ...-illustration.svg --source "<file:line>" --field "<Label>=<Value>|<Note>"`) **only** when live capture is genuinely impossible (hardware/NAS-only UI, missing private credentials, no display/browser runtime). Always stamp illustrations `Illustration, not a live screenshot`.
5. **Write.** Replace every `WRITE:` marker. Use the three-part pattern where readers make choices or configure settings: do, why (one sentence), safe default. Put recommended options first; pair every warning or unsafe option with its safe alternative. Explain only concepts `discover.py` listed (`references/concepts.md`). Keep headings sentence case, sentences concise, and paragraphs short.
   - For `user-guide` only: follow the full textbook pattern in `assets/example/project/docs/` (task finder, `**Reading paths.**`, objectives, check questions, Appendix A/B, glossary, revisions, `<!-- index: term -->` markers).
6. **Sync.** For multi-file `docs/` (`standard`, `comprehensive`, `user-guide`), run `python -B scripts/docs_tool.py sync <repo>/docs --profile <tier>` after every edit to update contents (when present), navigation footers, chapter/figure numbering (in `user-guide`), fixed links, and index (when present).
7. **Lint.** Run `python -B scripts/lint_docs.py <target> --profile <tier> [--ui] [--exclude <dir>] [--allow-existing] --strict` (`<target>` is `<repo>/README.md` for `simple`, or `<repo>/docs` for multi-file tiers; pass `--ui` whenever the app has a visual or TUI interface — `discover.py` only hints; `--exclude` ignores nested folders like `adr/`; `--allow-existing` permits pre-existing `glossary.md`/`revisions.md`). Fix until `0 failed`; record legitimate capture blockers in `SHOTLIST.md` with a non-empty `Blocker` column to clear screenshot warnings. For multi-file tiers, also lint root `<repo>/README.md` with `--profile simple`. Check codes in `CHECKS.md`.
8. **Deliver.** For `standard` / `comprehensive` / `user-guide`, ensure root `README.md` cleanly links to `docs/` (for `standard`/`comprehensive`, root `README.md` remains the crisp primary entry point, not a bare stub). Reply in at most 6 lines: chosen complexity profile and why, files created/updated, real screenshots captured (vs. any pending in `SHOTLIST.md` with blocker reason), open questions, and `LINT: n checks, 0 failed, w warnings`. Do not paste full docs into chat; do not commit or push unless asked.

## Revisions

Edit pages in place, re-run `discover.py` when app behavior/settings change, run `sync` (for `docs/`) and `lint_docs.py --strict`. Add a row to `revisions.md` only in the `user-guide` profile (or if the repo already maintains one).

## Rules

- Match depth to app complexity — never pad a simple app with multi-page docs, and never cram a multi-service platform into one wall-of-text README.
- Every command names where to run it and uses a language tag; `<placeholders>` are explained right after; no real keys, tokens, or passwords anywhere.
- Every setting shows **Recommended:**; choice tables have exactly one `(recommended)` row; unsafe options name the safe alternative in the same place.
- Safe defaults: never port-forward a web UI (use a VPN for remote access), allow firewall rules on private networks only, keep Defender exclusions limited to the data folder, leave UPnP off unless required, map and back up the data folder, and replace default passwords first.
- Sentence-case headings, second person, present tense, active voice, sentences ≤ 25 words, paragraphs ≤ 70 words outside `<details>`.

## Never

Create a separate user's guide unless explicitly asked; fabricate screenshots or pass illustrations off as live captures; leave `WRITE:`/`TODO`/`TBD`/`FIXME`; reassure or pad ("don't worry", "simply", "easy", "please note"); lecture; invent labels, defaults, or behavior; warn without naming what to do instead; include real secrets; recommend disabling a firewall/antivirus, forwarding a web UI port, or using a router DMZ; deliver with a FAIL.
