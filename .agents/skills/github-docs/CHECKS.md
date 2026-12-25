# CHECKS: github-docs

Every code `scripts/lint_docs.py` reports. `FAIL` blocks delivery; `WARN` fails only with `--strict`.
Rules: `references/structure.md`, `references/voice.md`, and `references/screenshots.md`.
Profiles: `simple` (root `README.md`), `standard` (`docs/*.md` topics), `comprehensive` (`docs/README.md` hub + topics), and `user-guide` (opt-in textbook manual). `auto` detects the profile from explicit guide markers or hub sections (never from numbered filenames alone).

| Code | Level | Profiles | Checks |
|---|---|---|---|
| STRUCTURE | FAIL | all | Target exists; `comprehensive` has hub + 2+ topics; `user-guide` has `README.md`, `glossary.md`, `revisions.md`, `index.md`, and 2+ chapters |
| TEXTBOOK_LEAK | FAIL / WARN | `simple`, `standard`, `comprehensive` | Fails on textbook markers (`Chapter N:`, `What you will learn`, `Key takeaways`, `Check your understanding`, `<!-- index:start -->`) or `appendix-a-answers.md`; warns on filename-only `glossary.md`/`revisions.md` unless `--allow-existing` |
| SUBDIR_UNPROCESSED | WARN | `standard`, `comprehensive`, `user-guide` | Reports Markdown files in subdirectories (outside `images/` and `--exclude <dir>`) that were not linted or synced |
| ROOT_LINKS | WARN | `standard`, `comprehensive`, `user-guide` | Warns when parent repo has no `README.md` or it lacks a link (Markdown or HTML `href`) to `docs/` |
| CHAPTER_FILES | FAIL | `user-guide` | Chapter files are numbered `01`, `02`, ... without gaps |
| SECURITY_CHAPTER | FAIL | `user-guide` | A chapter title has "safe" or "secure" |
| SECURITY_TOPIC | FAIL | `comprehensive` | A topic page filename or H1 has "safe" or "secure" |
| TROUBLESHOOTING | FAIL | `comprehensive`, `user-guide` (and any page with a trouble table) | A `Problem · Likely cause · Fix` table exists and every row is complete |
| SETTINGS_REFERENCE | WARN | `user-guide` | A settings reference appendix exists |
| WORKED_EXAMPLE | FAIL | `user-guide` | At least one `[!NOTE]` starting **Worked example** |
| CHECKS | WARN | `user-guide` | At least one chapter has Check your understanding |
| HOME_SECTIONS | FAIL | `comprehensive`, `user-guide` | Home page has required sections and `<!-- contents:start -->` |
| TASK_FINDER | FAIL | `comprehensive`, `user-guide` | An `If you want to · Go to` table links at least 3 topic pages / chapters (or all available if fewer than 3) |
| READING_PATHS | WARN | `user-guide` | Home page has a `**Reading paths.**` note for first-time and returning readers |
| REVISIONS | FAIL | `user-guide` | `revisions.md` has a `Version · Date · Change` table with at least one row |
| INDEX | FAIL | `user-guide` | `index.md` has at least 3 entries |
| SYNC_STALE | FAIL | `standard`, `comprehensive`, `user-guide` | `docs_tool.py sync --profile <tier>` would change nothing |
| ANSWERS | FAIL | `user-guide` | Appendix A answers every chapter's questions, same count, under the chapter's title |
| GLOSSARY_ORDER | FAIL | `user-guide` | Glossary terms are A to Z |
| GLOSSARY_LINK | WARN | `user-guide` | First use of a glossary term links to `glossary.md#term` |
| H1_ONE | FAIL | all | One `#` (or HTML `<h1>`) heading per page |
| HEADING_LEVEL | FAIL | all | Heading levels never skip |
| HEADING_CASE | WARN | all | Headings in sentence case, not Title Case |
| NUMBERING | FAIL | `user-guide` | Chapter H1 is `Chapter N: Title`, `##` headings are `N.M Title`, and figure captions are `*Figure N.M: ...*` |
| OBJECTIVES | FAIL | `user-guide` | `[!NOTE]` **What you will learn** box with 2–6 items before first section (not on Troubleshooting) |
| OBJECTIVE_VERB | FAIL | `user-guide` | Objectives start with an observable verb, not understand or know |
| TAKEAWAYS | FAIL | `user-guide` | `[!TIP]` **Key takeaways** box with 2–6 items after last section (not on Troubleshooting) |
| PLACEHOLDER | FAIL | all | No `WRITE:` or `lorem ipsum` anywhere; no `TODO`, `TBD`, `FIXME` outside fenced code (including in `SHOTLIST.md`) |
| NAV | FAIL | `standard`, `comprehensive`, `user-guide` (when 2+ pages) | Page has navigation markers |
| LINK_BROKEN | FAIL | all | Relative links, repo-root `/...` links, and `#anchors` (preserving underscores) resolve |
| IMG_MISSING | FAIL | all | Referenced images exist |
| IMG_ALT | FAIL | all | Alt text has four or more words (logos and status badges exempt) |
| FIGURE_NONE | FAIL / WARN | all | When 3+ procedures quote UI labels or `--ui` is set, docs have figures or `SHOTLIST.md` (warns when pending rows lack a non-empty `Blocker` column) |
| SCREENSHOT_PREFER | WARN | all | When UI-active docs use SVG illustrations only and zero real captures (`.png`/`.webp`/`.jpg`/`.gif` or non-illustration `.svg`), warns unless every pending row in `SHOTLIST.md` gives a non-empty `Blocker` |
| SCREENSHOT_COUNT | WARN | `simple`, `standard`, `comprehensive` | When `--ui` is set and unique local captures (including root `README.md` captures) + blocked pending `SHOTLIST.md` rows are below the tier target (`1` / `3` / `6`), warns |
| FIGURE_CAPTION | FAIL | `comprehensive`, `user-guide` (and `simple`/`standard` when a caption or illustration is present) | Content figures are followed by an italic `*Figure: ...*` or `*Figure N.M: ...*` caption of 3+ words |
| FIGURE_SOURCE | FAIL | all | Rejects clipart, stock-photo/image/template/art/screenshot, fake-screen/ui/screenshot, and ai-generated/generated-mockup filenames |
| ILLUSTRATION_LABEL | FAIL | all | A screen illustration (`*-illustration.svg` or stamped SVG) carries `Illustration, not a live screenshot` inside the SVG and `Illustration` in its caption |
| ALERT_KIND | FAIL | all | Alerts are `NOTE`, `TIP`, `IMPORTANT`, `WARNING`, or `CAUTION` |
| ALERT_SYNTAX | FAIL | all | `> [!KIND]` stands alone on its line |
| ALERT_DENSITY | WARN | all | Two alerts per section at most, besides textbook boxes |
| UNSAFE_ALTERNATIVE | FAIL | all | A `WARNING`, `CAUTION`, or `**Unsafe:**` that says what not to do also says what to do instead |
| CODE_LANG | FAIL | all | Every code block has a language tag |
| COMMAND_WHERE | FAIL | all | Sentence before a shell command says where to run it |
| SECRET_LITERAL | FAIL | all | Scans prose, code, and table rows for real-looking secrets, URL userinfo credentials, `github_pat_`, `sk-ant-`, `sk-proj-`, `ghp_`, `AKIA`, `xox*`, and private keys (exempts env lookups and `<placeholders>`) |
| VOICE_PADDING | FAIL / WARN | all | No reassurance or padding (fails: don't worry, simply, of course, please note, ...; warns: just, easy, very, in order to, ...) |
| SENTENCE_LONG | WARN | all | Sentences of 25 words or fewer |
| BACKGROUND_LONG | WARN | all | Paragraphs of 70 words or fewer outside `<details>` |
| CHOICE_RECOMMENDED | FAIL | all | Choice table (first header `Option`, `Choice`, `Value`, or `Mode`) has exactly one `(recommended)` row |
| SETTING_RECOMMENDED | FAIL | all | Every setting under a Settings/Fields/Options section has `**Recommended:**`; settings reference table has a value in every row |
| PROCEDURE_STEPS | FAIL / WARN | all | `To ...:` procedure has 2–12 numbered steps (warns over 40 words) |
| PROCEDURE_RESULT | FAIL | all | Procedure has at least one indented `**Result:**` line |
| PROCEDURE_VERB | WARN | all | Steps start with the action |
