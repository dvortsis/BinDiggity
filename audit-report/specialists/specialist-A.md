# Specialist A report — product, UX, logic, traceability and roadmap

## 1. Baseline and scope

- **Baseline:** `/home/user/BinDiggity`, branch `claude/project-thread-x3qs1z` at commit `1744f77`, clean tree. Audit AUD-2026-12-22.
- **Execution mode:** Active development / late pre-release.
- **Assigned IDs:** 01, 02, 03, 11, 12, 13, 14, 15, 16, 17, 43, 50, 51, 56, 58.
- **Scope inspected:**
  - Frontend: `frontend/src/App.tsx`, `api.ts`, `contracts.ts` (default AST), all files in `components/` except `NewsgroupsView.tsx`, `ThreadedBrowseView.tsx`, `CategoryFacetsPanel.tsx`, `SavedViewsPanel.tsx` (those four were grepped for destructive-action handling only), CSS focus/motion rules.
  - Server: router in `crates/server/src/api.rs:180-312`, `lib.rs`, the job runner in `worker.rs:380-680`.
  - Engine: `grouping/mod.rs` (whole), `query/expr.rs` (whole), `query/mod.rs:1-200`, `jobs/crawl.rs:55-145`, `catalog/ingest.rs:195-225`, `catalog/repository.rs:1590-1695`, `policies/mod.rs:225-290`, `jobs/coordinator.rs:15-35`.
  - Plan and claims: `docs/orchestration/*`, `docs/acceptance/*`, `docs/requirements/registry.yaml`, `AGENTS.md`, `docs/{ARCHITECTURE,DATA_MODEL,DEPLOYMENT,PRODUCT_REQUIREMENTS}.md`, ADR-002.
- **Exclusions:** `policies/mod.rs` beyond the permission resolver, `nzb/`, `archives/`, `reconstruction/` internals (not read in depth; no findings claimed there). Security, storage and performance internals belong to specialists B, C and D.
- **Commands:** read-only `grep`, `sed`, `wc`, `git log`, and `python3` for YAML/JSON parsing. No cargo, npm, docker or network use.
- **Parent evidence used:** `/tmp/audit/trace.log` (traceability valid 401/411), `/tmp/audit/fe_test.log` (158/158). `/tmp/audit/test.log` was still compiling when read, so I have no Rust test results.
- **Evidence classes:** all findings are E2 (verified static) unless marked. Nothing was executed, so nothing is E1.

## 2. Summary

The UI is wired to real endpoints: every route in `frontend/src/api.ts` exists in the server router, and destructive actions are consistently confirmed or undoable. The main problems are in the claims and in three pieces of logic.

1. **Completion claims are not traceable.** All 411 acceptance checks have `evidence_path: null`; 396 are `pending` and none is `passed`. The "Qualified" label rests on phase gate suites, not on per-requirement verification (A-01).
2. **Several mandatory requirements have no implementation and are not listed as deferred** (A-02).
3. **The shipped runtime is SQLite-only.** The checkpoint's own benchmark puts that path at 736.9 ms browse p95 at 1M articles, against the ADR-002 budget of 250 ms (A-03).
4. **Three logic defects are demonstrable by reading code:** subject part-marker conflation (A-04), case-sensitive predicates against lowercased stored values (A-05), and settings that are stored but never consumed (A-06).

## 3. Coverage matrix

| ID | Area | Applicability | Maturity | Disposition | Evidence | Findings |
|---|---|---|---|---|---|---|
| 01 | Product requirements | Applicable | Implemented in part | Reviewed, findings recorded | E-01, E-02, E-05 | A-01, A-02 |
| 02 | Feature necessity and scope | Applicable | Implemented | Reviewed, findings recorded | E-08, E-03 | A-06, A-03 |
| 03 | Competitive practice | Applicable | Design level | Partially reviewed (no web research; compared against the spec's own competitor scenarios, CFW-025) | E-05 | A-02, A-04 |
| 11 | UX/UI | Applicable | Implemented | Reviewed, findings recorded (static only; no browser run) | E-12, E-13 | A-09 |
| 12 | Accessibility | Applicable | Implemented | Partially reviewed (static source review; no browser, axe or screen-reader run; human AT cohort is a known blocker) | E-12 | A-11 |
| 13 | Feature interoperability | Applicable | Implemented | Reviewed, findings recorded | E-06, E-07, E-08 | A-04, A-05, A-06 |
| 14 | Business logic accuracy | Applicable | Implemented | Partially reviewed (grouping, query expressions, subject parsing, permission resolver; not NZB, archives or reconstruction internals) | E-06, E-07 | A-04, A-05 |
| 15 | Automation and defaults | Applicable | Partly placeholder | Reviewed, findings recorded | E-08 | A-06 |
| 16 | User control and error prevention | Applicable | Implemented | Reviewed, no material findings | E-13 | — (see positive assurances) |
| 17 | Internationalization | Applicable in part (single-user English UI; no localization requirement in the registry) | Implemented | Reviewed, findings recorded | E-07, E-11 | A-05, A-10 |
| 43 | Requirements traceability | Applicable | Structural only | Reviewed, findings recorded | E-01, E-02, E-09 | A-01, A-07 |
| 50 | Feature effectiveness | Applicable | Pre-release, no usage data | Partially reviewed (intended effectiveness only; production use unverified) | E-08, E-07 | A-05, A-06 |
| 51 | Completeness and gaps | Applicable | Implemented in part | Reviewed, findings recorded | E-04, E-05, E-08 | A-02, A-03, A-06 |
| 56 | Requirement-to-implementation alignment | Applicable | Implemented in part | Reviewed, findings recorded | E-03, E-05, E-06 | A-02, A-03, A-04 |
| 58 | Remaining roadmap | Applicable | Plan stale | Reviewed, findings recorded | E-09, E-10 | A-07, A-08; roadmap in section 6 |

## 4. Findings

### A-01: "Qualified" status has no per-requirement evidence; all 411 acceptance checks are unlinked
- **Primary audit ID / related IDs:** 43 / 01, 56, 58.
- **Type / severity / confidence / evidence class:** Validation gap / High (P1) / high / E2.
- **Affected requirements, components, maturity:** all 401 requirements; `docs/acceptance/test_matrix.yaml`, `docs/requirements/registry.yaml`, `scripts/validate_traceability.py`, `QUALIFICATION_REPORT.md`, `checkpoint.md`.
- **Observed condition:**
  - `test_matrix.yaml`: 411 of 411 checks have `evidence_path: null`. Status counts are 396 `pending`, 10 `blocked_external_env`, 5 `deferred_conditional`, 0 `passed`.
  - `registry.yaml`: 396 requirements are `verification_status: specified`, 5 are `deferred_conditional`, 0 are `verified`. All 401 have `evidence_paths: []`.
  - The validator passes because it checks structure only. It enforces `passed` checks only when a requirement is already marked `verified` (`scripts/validate_traceability.py:84-86`), and none is.
  - `QUALIFICATION_REPORT.md:4-5` says "Status: Qualified" and cites "401 unique requirements, 411 acceptance matrix checks, 0 consistency errors". `project_state.json` says `current_phase: phase-6-complete-production-qualified` and `verified_phase1_smoke: 18`, which contradicts the registry's zero.
  - Only 26 distinct requirement IDs appear anywhere in `crates/`, `frontend/src/` or `tests/` (0 for ALG, QA, DEP, MRC and CFW).
- **Expected condition and source:** `AGENTS.md` names the registry and matrix as the traceability authority. A "qualified" requirement should have a passed check with an evidence path.
- **Evidence:** E-01, E-02.
- **Impact:** nobody can tell from the authority files which of the 396 mandatory requirements are implemented or tested. A-02 shows that some are not. Release decisions rest on a label the data does not support.
- **Root cause:** the matrix was generated in Phase 0 and never updated; the gate validates shape, not status.
- **Simplest recommended remedy:**
  1. Reword the status in `QUALIFICATION_REPORT.md`, `checkpoint.md` and `project_state.json` to "phase gates passed; per-requirement verification pending".
  2. Make `validate_traceability.py` print counts by status and add a `--release` mode that fails while any mandatory check is `pending`.
  3. Back-fill the matrix family by family: set `status: passed` and `evidence_path` (test file and test name) where a test asserts the behaviour; add a `not_implemented` status for the rest.
- **Alternatives:** keep the matrix as a pure index and maintain a separate ledger. That splits the authority and is not recommended.
- **Dependencies / effort:** step 1 XS, step 2 S, step 3 L (401 rows, needs a person who knows the tests).
- **Acceptance criteria:** validator output shows passed/pending/not-implemented counts; no document says "Qualified" while mandatory checks are pending; a sample of 20 `passed` rows each resolves to a test that asserts the behaviour.
- **Recommended disposition:** steps 1 and 2 fix now; step 3 before release.
- **Limitations:** I did not assess which requirements the phase gate suites do cover; that is step 3.

### A-02: Mandatory requirements with no implementation are not recorded as deferred
- **Primary audit ID / related IDs:** 51 / 01, 03, 56, 43.
- **Type / severity / confidence / evidence class:** Unexpected gap / High (P1) / medium (absence shown by keyword search plus reading the relevant UI and server files) / E2.
- **Affected requirements:** see table. All are `applicability: mandatory` in the registry.
- **Observed condition:** `QUALIFICATION_REPORT.md:49-59` and `checkpoint.md` "Deferred Items" list only QA-019, MRC-025, CFW-006, CFW-018, CFW-020, the Tauri shell, signing, Playwright and endurance runs. These are not listed, and I found no implementation:

| Requirement | What it asks | What exists |
|---|---|---|
| PRD-004, MRC-023 | Docked preview, expanded viewer, detached window or tab, full screen | Modal viewer only. No `requestFullscreen`, `window.open` or detach anywhere in `frontend/src` |
| PRD-003 | Multi-key sorting, independently configured | The UI edits `sort_keys[0]` only (`BrowseQueryControls.tsx:104-105`). The server accepts a list |
| PRD-010 | Native Windows installation | No installer; `packaging/windows/` holds only a README. Only the Tauri shell is listed as deferred |
| CFW-002 | Per-account usage limits, allowance, reset date | No `allowance` or usage-limit code in `crates/` or `frontend/src` |
| CFW-003 | Bounded provider connection and capability test | No test endpoint in the router (`api.rs:180-312`) and no UI control |
| CFW-010 | Opt-in watch on saved searches | No watch code |
| CFW-013 | Duplicate and repost status overlays | No duplicate or repost fields in DTOs or UI |
| CFW-014 | Width, height, duration, codec fields in the shared registry | `AttributeKey` has 11 keys, none media-specific (`crates/contracts/src/query.rs:82-94`) |
| CFW-017 | Destination and bandwidth presets | A free-text relative path only (`FileDetails.tsx`); no preset or bandwidth code |
| MRC-003 | Deterministic prefetch (next two, previous one) | `prefetch_window` is stored and shown but never read by retrieval (see A-06) |
| MRC-020 to MRC-022 | Seek planner, buffer control, FFmpeg remux/transcode | No `ffmpeg`/`ffprobe` reference in `crates/`; video is direct play over Range |
| AID-013 to AID-015, AID-018 | Adaptive connection envelope, feedback controller, crawl cadence of 5–60 minutes, quiet hours | No scheduler, cadence or hysteresis code; crawls start only when the user enqueues them |

- **Expected condition and source:** the registry marks these mandatory for phases 2 to 5, which are claimed complete.
- **Evidence:** E-05.
- **Impact:** the product works for manual browse, crawl, preview and download. It lacks the automatic incremental update, prefetch, video seek handling and account-limit protection the plan calls mandatory. The larger harm is that the gap is invisible in the plan.
- **Root cause:** phase gates tested a vertical slice per phase; nothing reconciled the full requirement list (A-01).
- **Simplest recommended remedy:** add a gap ledger to the matrix (status `not_implemented` with a target milestone) for each row above, and have the owner decide per row: build, defer or descope. Two rows are cheap enough to close now:
  - Full screen: add a "Full screen" button in `MediaViewerDialog.tsx` that calls `requestFullscreen()` on the `.media-stage` element (XS).
  - Multi-key sort: add an "Add sort key" row in the sort popover of `BrowseQueryControls.tsx` that appends to `ast.sort_keys` (S).
- **Dependencies / effort:** ledger S; the full build-out is XL and needs owner prioritisation (DEC-002 covers several defaults involved).
- **Acceptance criteria:** every mandatory requirement is `passed`, `not_implemented` with a milestone, or `deferred` with an owner decision.
- **Recommended disposition:** ledger fix now; build or descope is a decision required.
- **Limitations:** the table is a sample, not a census. Absence was established by search terms and by reading the relevant UI and router; a differently named implementation could have been missed.

### A-03: The "Unlimited Articles" milestone is complete only as an engine library; the shipped runtime misses the 1M browse budget
- **Primary audit ID / related IDs:** 56 / 51, 58, 02.
- **Type / severity / confidence / evidence class:** Planned work with an unsupported completion claim / High (P1) for the release claim / high / E2 for the wiring, E3 for the benchmark numbers (taken from the checkpoint, not rerun).
- **Affected components:** `crates/server`, `crates/desktop/src/main.rs`, `crates/engine/src/catalog/hybrid_*`, `crates/cold-store`, packaging, Storage settings UI.
- **Observed condition:**
  - `crates/desktop/src/main.rs:138-140` validates `BINDIGGITY_COLD_ROOT`, binds the result to `_storage_roots` and discards it. Line 158 opens `SqliteCatalog` only. No file in `crates/server/src` or `crates/desktop/src` references `ColdStore` or `HybridCoordinator`.
  - `docs/ARCHITECTURE.md:16` and `docs/DEPLOYMENT.md:39,116` disclose this. `checkpoint.md` lists it under deferred items. So the deferral is documented.
  - `checkpoint.md` line 3 still titles the milestone "Unlimited Articles … Stages 1–4 Complete".
  - The checkpoint's own 1M benchmark gives the shipped SQLite path a browse p95 of 736.9 ms and thread expand p95 of 1,434.5 ms. `ADR-002:20` sets "Indexed browse query (1M rows): p95 < 250 ms warm". Only the unwired hybrid path (1.93 ms) meets it.
  - Docker images precreate `UsenetCold`, and Compose and the Unraid template offer the cold mount, but nothing is written there.
  - The Storage tab offers "Create Tier B Backup (SQLite)" (`StorageBackupPanel.tsx:193`), which is correct today and must change at cutover.
- **Expected condition and source:** ADR-002 budgets; master plan PRD-012.
- **Impact:** a user who crawls past roughly 1M articles gets the slow path the milestone was meant to remove. Storage is 542.8 bytes per article on that path, so 100M articles is about 54 GB of SQLite. Operators may provision a cold volume that stays empty.
- **Root cause:** stages 1–4 built and tested the hybrid store in isolation; the integration step was deferred.
- **Simplest recommended remedy:**
  1. Retitle the milestone "engine stages 1–4 complete; runtime cutover pending" and state the SQLite-path limits in `DEPLOYMENT.md` next to the cold-root section.
  2. Register the cutover as explicit tasks (section 6): wire `HybridCoordinator` behind a startup flag; move crawl commit to it; port the read paths that join `file_segments` and `article_locations` in SQL (`query/mod.rs` `GROUP_SOURCES` and `PREDICATE_CANDIDATES`); switch the Tier B button to `create_matched_tier_b_backup`; add an in-place migration or a documented re-crawl.
- **Alternatives:** ship SQLite-only with a documented ceiling near 1M articles and drop "unlimited" from the release. That is cheaper and honest, but abandons the milestone's purpose.
- **Dependencies / effort:** step 1 XS. Cutover L to XL; the read-path port is the long pole.
- **Acceptance criteria:** the live binary opens the hybrid store; the 1M benchmark run through the server meets ADR-002; the Tier B button produces a matched backup that restores.
- **Recommended disposition:** step 1 fix now; cutover before any release that claims large-catalog support.
- **Limitations:** benchmark figures are the project's own and were not reproduced.

### A-04: Subject parser treats a `[n/m]` file index as a yEnc part marker
- **Primary audit ID / related IDs:** 14 / 13, 56, 03.
- **Type / severity / confidence / evidence class:** Defect / Medium (P2) / medium-high / E2.
- **Affected requirements and components:** PRD-002, AID-004; `crates/engine/src/jobs/crawl.rs:87-131`, `crates/engine/src/grouping/mod.rs:134-146`, `crates/engine/src/catalog/repository.rs:1601`.
- **Observed condition:**
  - `parse_part_marker` (`crawl.rs:87-96`) accepts both `[p/n]` and `(p/n)`. `parse_binary_subject` applies every such token in order, so the last one wins, and drops them all from `base_subject` (`crawl.rs:113-126`).
  - On Usenet, `[03/50]` normally means file 3 of 50 and `(1/5)` means segment 1 of 5. For `Trip [03/50] - "img03.jpg" yEnc (1/5)` the result is right by accident, because the parenthesised token comes last.
  - For `Trip [03/50] - "img03.jpg" yEnc` (no segment counter), the file is recorded as part 3 of a 50-part file. `known_bytes` is then withheld (`repository.rs:1681-1683`) and the file can never become complete.
  - For subjects with no filename token, such as `Trip [03/50] yEnc`, all 50 posts share one `base_subject` and the multipart matcher (`MATCH_MULTIPART_SUBJECT`, `repository.rs:1639-1642`) merges them into one logical file.
  - Because the index token is stripped, `normalized_subject` never ends with `[i/t]`. `subject_sequence` (`grouping/mod.rs:134-146`) requires that suffix, so the `GroupKey::Subject` profile cannot fire for crawled files. The unit test passes only because it feeds raw subjects (`grouping/tests.rs:122-125`).
- **Expected condition and source:** PRD-002 ("distinguish binary segments from archive volumes and media set positions"); AID-004 evidence ladder includes subject patterns.
- **Evidence:** E-06. No reproduction was run; the reasoning follows the code path line by line.
- **Impact:** photo sets posted with a file index and no segment counter are shown as permanently incomplete or merged; subject-based set discovery is dead for crawled data. Exposure depends on poster conventions.
- **Root cause:** one marker grammar is used for two different meanings.
- **Simplest recommended remedy:**
  1. In `parse_binary_subject`, take the part number from the last `(p/n)` token. Treat `[i/t]` as a part marker only when no `(p/n)` token exists **and** it is the final token after the filename or `yEnc` (this keeps the existing test at `jobs/tests.rs:126` passing).
  2. When a `(p/n)` token exists, keep `[i/t]` in `base_subject`.
  3. In `subject_sequence`, find the last `[i/t]` token anywhere in the subject and build the title from the text before it.
- **Alternatives:** store the file index in a new column. Cleaner, but needs a migration.
- **Dependencies / risk / effort:** changes `normalized_subject` for newly crawled files, so in-flight multipart files matched by subject may split across the change; acceptable before release. NZB import calls the same parser (`nzb/mod.rs:381-385,550`) and needs the same tests. Effort S to M.
- **Acceptance criteria:** unit tests for the three subjects above give (file 3/50, part 1/5), (single part), and 50 separate files; a crawl-ingest test shows a `Subject` set formed from `[i/t]` subjects with distinct filenames.
- **Recommended disposition:** fix before release.
- **Limitations:** rule 1 is still a heuristic for a bare trailing `[p/n]`. The lazy-singleton path (`lazy_singleton.rs:192-201`) uses the same parser and was not traced.

### A-05: Text predicates are case-sensitive against values stored in lowercase
- **Primary audit ID / related IDs:** 14 / 13, 17, 50.
- **Type / severity / confidence / evidence class:** Defect / Medium (P2) / high / E2.
- **Affected requirements and components:** PRD-003, PRD-008; `crates/engine/src/query/expr.rs:46-55`, `crates/engine/src/catalog/ingest.rs:216-224`, `frontend/src/components/BrowseQueryControls.tsx:176,208`, `RulesReviewView.tsx:70`.
- **Observed condition:**
  - Ingest stores `normalized_subject`, `normalized_sender` and `extension` in lowercase (`ingest.rs:216-224`; `repository.rs:1601-1602`).
  - The compiler binds the user's value unchanged and compares with `instr(col, ?) > 0` or `col = ?` (`expr.rs:46-55`). SQLite `instr` and `=` are case-sensitive. No caller lowercases the value (no `to_lowercase` in `api.rs`, `query/` or `policies/mod.rs`).
  - The UI passes the typed text as is: Filters "Contains" (`BrowseQueryControls.tsx:176`), "Sender name" (`:208`), and the rule author for Sender, Subject and Extension (`RulesReviewView.tsx:70`).
- **Expected condition:** a filter or rule on a normalized field should match regardless of the case the user types. The rule summary does say "(case-sensitive)", but it cannot tell the user that only lowercase can ever match.
- **Evidence:** E-07.
- **Impact:** filtering by sender "Alice" returns nothing. A hide or block rule on sender "SpamBot" or extension "JPG" silently matches no file, so the user believes content is suppressed when it is not.
- **Root cause:** normalization is applied on write and not on the compared value.
- **Simplest recommended remedy:** in `Compiler::predicate` (`expr.rs`), lowercase the bound value when the field is `Sender`, `Subject` or `Extension` (and strip a leading `.` for `Extension`). One change covers browse, facets, threads and policy predicates, because all go through this compiler. Then drop "(case-sensitive)" from the rule summary for those fields.
- **Alternatives:** lowercase in the frontend only. That leaves the API and restored Tier A rules inconsistent.
- **Dependencies / risk / effort:** the independent oracle in `tests/oracle` must apply the same rule or parity tests will fail; it is owned separately from the implementation. `Filename` keeps its case and stays case-sensitive unless the owner decides otherwise. Effort S.
- **Acceptance criteria:** a query test shows `sender contains "ALICE"` matches a file ingested from "Alice <a@example.test>"; a policy test shows a hide rule on extension ".JPG" hides a `.jpg` file.
- **Recommended disposition:** fix before release.
- **Limitations:** stored predicate rules written in mixed case before the fix start matching afterwards; that is the intended effect but changes behaviour for existing rules.

### A-06: Resource profile limits, seven automation switches and the `auto_delete` axis are stored but have no effect; the job runner is serial
- **Primary audit ID / related IDs:** 15 / 02, 13, 50, 51.
- **Type / severity / confidence / evidence class:** Unexpected gap (non-functional controls) / Medium (P2) / high for the switches and limits, medium for user impact / E2.
- **Affected requirements and components:** AID-009 to AID-018, PRD-005, PRD-006, MRC-003; `crates/engine/src/jobs/coordinator.rs:15-25`, `crates/server/src/worker.rs:380-441`, `crates/engine/src/policies/mod.rs:285`, `frontend/src/components/SettingsView.tsx:99-119`, `RulesReviewView.tsx` (axis list).
- **Observed condition:**
  - `KNOWN_SWITCHES` has nine keys (`coordinator.rs:15-25`). Only `offline_mode` and `pause_all` are read by runtime code (`coordinator.rs:295-300`, `worker.rs:406-410`, `api.rs:2808`). `optional_automation`, `auto_crawl`, `auto_prefetch`, `auto_maintenance`, `auto_backup` and `auto_extract` appear only in the list and in tests. Settings → Automation renders all nine as working toggles.
  - `auto_delete_on_block` is read once to compute `FilePermissions.auto_delete_allowed` (`policies/mod.rs:268-285`). No code outside that module and its tests reads the field. The Rules screen lets the user create `auto_delete` rules.
  - The effective limits (`max_connections_per_provider`, `prefetch_window`, `batch_size`, `max_concurrent_downloads`) are validated and saved (`api.rs:2749-2784`) and never read by the worker, crawl or retrieval code.
  - The job runner claims one job and awaits it before claiming the next (`worker.rs:382-441`). A long header crawl therefore blocks every queued download and every other group's crawl. Fetch concurrency exists inside one crawl only.
- **Expected condition and source:** a control shown as active should change behaviour or be labelled as not yet active.
- **Evidence:** E-08.
- **Impact:** users tune settings that do nothing. "Max concurrent downloads" suggests parallel downloads that cannot happen. An `auto_delete` rule gives a false sense that cleanup will occur (the safe direction, but still wrong).
- **Root cause:** the settings schema and UI were built ahead of the scheduler.
- **Simplest recommended remedy (now):**
  1. In the Automation tab, show the seven inert switches as disabled with the note "Not active in this version", or hide them. Do the same for the custom limit fields, or label the profile "advisory".
  2. Remove `auto_delete` from the axis list in the rule author until an executor exists (keep display of existing rules).
- **Later:** let the runner execute one crawl and up to `max_concurrent_downloads` downloads concurrently, bounded by the provider pool permits that already exist (`storage/credentials.rs:315-333`).
- **Dependencies / effort:** UI labelling S. Concurrent runner M, and it touches the cancellation ordering at `worker.rs:425-437`, so it needs specialist C's review.
- **Acceptance criteria:** no enabled control lacks a runtime reader; a test shows a download job starting while a crawl job is running.
- **Recommended disposition:** UI labelling fix now; runner concurrency before release.
- **Limitations:** I did not trace whether media preview retrieval is also delayed by a running crawl; preview goes through `MediaCoordinator`, not the job queue, so probably not.

### A-07: Orchestration documents are stale and contradict each other
- **Primary audit ID / related IDs:** 58 / 43.
- **Type / severity / confidence / evidence class:** Defect (documentation and plan state) / Medium (P2) / high / E2.
- **Observed condition:**
  - `checkpoint.md:3` says the work is "uncommitted" on a working tree atop `c3b0e99`. It is committed as `1744f77` and the tree is clean.
  - `project_state.json`: `last_verified_commit: 35c87b2`, `current_phase: phase-6-complete-production-qualified`, `updated_at: 2026-12-14`. It has no entry for the Unlimited Articles stages, and `active_tasks`, `ready_tasks` and `blocked_tasks` are all empty although the cutover is open.
  - Builder policy conflicts: `project_state.json` says `primary_builder: codex` and "never substitute builder"; `checkpoint.md:4` says Claude Code is the builder and Codex must not be used; `AGENTS.md` says Codex subagents and Antigravity.
  - `task_registry.json` ends at Phase 6. Five cited requirement IDs do not exist in the registry: `MED-001` to `MED-004` and `API-001` (cited by 9 tasks).
  - `dependencies.json` covers Phase 0 only.
  - `blockers.json` lists DEC-002 as blocking "phase-5", which is marked complete.
  - `AGENTS.md:13,15` and `ADR-001:38` describe a Tauri 2 desktop crate and a frontend using Radix, TanStack, Playwright and axe-core. `frontend/package.json` has only React, Vite and Vitest; `crates/desktop/Cargo.toml` has no Tauri dependency. `tests/fixtures` and `tests/integration` are empty.
  - `QUALIFICATION_REPORT.md` reports 70 frontend tests and 200 Cargo packages; the current figures are 158 and 221.
- **Impact:** the next agent or contributor following these files will use the wrong builder policy, the wrong baseline and a task list with nothing left to do.
- **Simplest recommended remedy:** one pass that (a) updates `checkpoint.md` and `project_state.json` to commit `1744f77` and one builder policy; (b) adds the stage 1–4 tasks and the open tasks from section 6 to `task_registry.json` and `dependencies.json`; (c) replaces `MED-*` and `API-001` with real IDs (`MRC-*`, `SEC-*`); (d) moves DEC-002 to "release"; (e) corrects the stack lines in `AGENTS.md` and marks the ADR-001 row as "planned, not adopted"; (f) heads `QUALIFICATION_REPORT.md` as a historical record of `35c87b2`.
- **Effort:** S.
- **Acceptance criteria:** a script check that every requirement ID in `task_registry.json` exists in the registry; commit hashes in the three state files match `git log`.
- **Recommended disposition:** fix now.

### A-08: Leftover "schmooze" names in current documents
- **Primary audit ID / related IDs:** 58 / 43.
- **Type / severity / confidence / evidence class:** Defect (documentation) / Low (P3) / high / E2.
- **Observed condition:** 56 matches repo-wide. Most are intentional and should stay: the `SCHMOOZE_*` environment fallbacks (`crates/desktop/src/main.rs`, both Compose files, documented in `DEPLOYMENT.md:67-69`), the legacy root marker (`private_root.rs:36`), legacy localStorage keys (`skins.ts:138-139`), and tests that assert the old name is gone. The first-line comments in `migrations/0001`–`0004` are in frozen files. Stale ones:
  - `docs/acceptance/QUALIFICATION_REPORT.md:16,32,40,53`: `schmooze-app`, `schmooze-media-worker`, `__Host-schmoozenet_session`, `SCHMOOZE_ADMIN_PASSWORD_HASH_FILE`. The real cookie is `__Host-bindiggity_session` (`crates/server/src/auth.rs:13`).
  - `docs/orchestration/task_registry.json:236` (`schmooze-app`) and `project_state.json:186` (`/app/schmooze-media-worker`).
  - `docs/decisions/ADR-001-foundation-and-dependencies.md:7` ("Build **schmoozeNET**").
  - `scripts/extract_requirements.py:2` docstring.
- **User-visible UI:** none found. `frontend/src` shows "BinDiggity" throughout.
- **Simplest recommended remedy:** replace the names in the five files above; leave migrations and compatibility fallbacks alone.
- **Effort:** XS.
- **Recommended disposition:** fix now, together with A-07.

### A-09: Inconsistent value formatting and two fragile UI behaviours
- **Primary audit ID / related IDs:** 11 / 17, 13.
- **Type / severity / confidence / evidence class:** Defect (minor) / Low (P3) / high / E2.
- **Observed condition:**
  - Sizes are shown as raw byte counts in the file metadata list (`FileDetails.tsx:58`), the cache statistics table (`TransfersView.tsx:102`) and the local-copy subtitle, while every other screen uses `formatBytes`.
  - "Posted" uses `toUTCString()` (`FileDetails.tsx:59`); the set inspector, job rows and backups use local time.
  - Job and copy state pills show the raw enum value (`TransfersView.tsx`, "queued", "cancelled"), except "succeeded", which is mapped to "Completed".
  - NZB export builds a `data:` URL from the whole document (`WorkflowViews.tsx:197`, `InspectorDrawer.tsx:205`, `BrowseView.tsx:379`). Large exports double in size through `encodeURIComponent` and can fail in browsers that cap data URLs.
  - The provider form allows "Max connections" of 0 (`ProvidersPanel.tsx:146`). The pool builder skips such a provider without notice (`storage/credentials.rs:315-317`), so it looks enabled and does nothing.
- **Simplest recommended remedy:** use `formatBytes` and one date helper in the three places; title-case state labels; create the download with `URL.createObjectURL(new Blob([xml], {type: "application/x-nzb"}))` and revoke it after the click; set the form minimum to 1 (the server may keep accepting 0 for the "disabled in use" path).
- **Effort:** S.
- **Recommended disposition:** fix now.
- **Limitations:** the data-URL limit was not reproduced; it is browser dependent (E4 for that item).

### A-10: Overview headers are decoded as lossy UTF-8 with no charset or encoded-word handling
- **Primary audit ID / related IDs:** 17 / 14.
- **Type / severity / confidence / evidence class:** Unexpected gap / Low (P3) / medium / E2.
- **Observed condition:** subject, date and sender bytes go through `String::from_utf8_lossy` (`crates/engine/src/jobs/crawl.rs:277-291`). There is no RFC 2047 encoded-word decoding and no legacy charset fallback in `crates/engine/src` (no `encoding_rs`, no `=?` handling). The master plan lists RFC 2045–2049 as relevant (line 136) and names `encoding_rs` as the intended library (line 927).
- **Impact:** Latin-1 or other 8-bit subjects and senders display with U+FFFD replacement characters and cannot be searched by their real text; encoded-word senders display raw (`=?UTF-8?B?…?=`). Raw bytes are still kept for retrieval, so no data is lost.
- **Simplest recommended remedy:** on ingest, when a header is not valid UTF-8, decode it as Windows-1252 for display; decode RFC 2047 encoded-words in subject and sender. Keep the raw bytes as the canonical value.
- **Dependencies / effort:** adds `encoding_rs` (permissive licence, already named in the plan). Effort S to M. Needs fixtures in `tests/nntp-sim`.
- **Recommended disposition:** planned; before release if non-English groups are a target.

### A-11: Column headers without `scope` in three data tables; accessibility checks are static only
- **Primary audit ID / related IDs:** 12.
- **Type / severity / confidence / evidence class:** Defect (minor) plus Validation gap / Low (P3) / high / E2.
- **Observed condition:** the backup receipts table (`StorageBackupPanel.tsx:202`), archive members table (`WorkflowViews.tsx:30`) and NZB preview table (`WorkflowViews.tsx:164`) use `<th>` without `scope="col"`, unlike the providers and cache tables. No axe or Playwright run exists (`frontend/package.json` has neither), so the 48 accessibility tests are jsdom assertions only. The qualification report already lists the browser run as deferred.
- **Simplest recommended remedy:** add `scope="col"` in the three tables (XS). Add `@axe-core/playwright` smoke tests for the eleven workspace sections when the browser gate is scheduled.
- **Recommended disposition:** `scope` fix now; browser audit planned (existing deferred item; human AT review is a known external blocker).

## 5. Positive assurances

- **UI-to-API wiring is complete.** All 83 distinct method and path pairs called in `frontend/src/api.ts:137-618` have a matching route and method (compared by script, zero missing) in `crates/server/src/api.rs:182-308`, including `/api/v1/events` (used at `App.tsx:332`) and the media and thumbnail URLs. I found no dead or placeholder button; the only inert controls are those in A-06.
- **Destructive actions are guarded.** Block, purge metadata, delete local copy, cancel job, purge cache, delete rule, delete saved search, bookmark and scope, split set, reject member, restore Tier A, execute prune, remove provider, category delete and group removal all go through `ConfirmButton` or a plan-then-confirm step. Hide and unfollow offer Undo (`UndoToast.tsx`). The prune plan is discarded when the catalog revision changes (`StorageBackupPanel.tsx:171`).
- **Dialog and focus handling is careful.** Native `<dialog>` with focus restore (`interaction.tsx:48-83`), inert background under overlays (`AppShell.tsx`), a skip link, heading focus on navigation, `aria-live` status in the footer, Escape handling that respects popovers, a switch to turn off single-character shortcuts (WCAG 2.1.4), and `prefers-reduced-motion` and `forced-colors` rules (`styles/tokens.css:109-117`). Focus outlines removed on inner inputs are replaced by `:focus-within` outlines on the wrapper (`styles/workspace.css:17,129`).
- **Loading, empty and error states exist on every panel read** (`ReadStatus`, "Showing last successful reading" fallbacks, session-expiry handling through the client proxy at `App.tsx:262-279`).
- **Grouping is conservative.** Oversized blocks are deferred, not truncated; locked membership and rejections survive regrouping; explicit collection IDs never mix with weaker keys (`grouping/mod.rs:148-285`).
- **Three-valued logic is preserved in the compiler** (`expr.rs:108-128`): set gates keep UNKNOWN distinct from FALSE.
- **The hybrid deferral is disclosed** in `ARCHITECTURE.md:16`, `DEPLOYMENT.md:39,116` and the checkpoint. A-03 concerns the milestone title and the missing performance caveat, not concealment.
- **Scope restraint:** the conditional features (PAR2 repair, watched inbox, ZIP export, spam classifier, QSV) are flagged off and listed. I have no removal proposals under ID 02.

## 6. Shortest credible remaining roadmap (ID 58)

**Step 0 — make the plan true (XS to S, no code risk).** A-07, A-08, A-01 steps 1 and 2, A-03 step 1.

**Step 1 — low-risk defect fixes (S each).** A-05 (predicate case), A-06 UI labelling, A-09, A-11 `scope`, full-screen button and multi-key sort from A-02.

**Step 2 — logic fix needing independent tests (S to M).** A-04 subject parser and grouping, with oracle and simulator fixtures written by someone other than the implementer, per `AGENTS.md`.

**Step 3 — owner decisions.** DEC-001 (licence), DEC-002 (defaults), and for each row of A-02: build, defer or descope. Decide whether the first release claims large catalogs (hybrid cutover) or documents a SQLite ceiling.

**Step 4 — mandatory before a release that claims the plan's scope.**
1. Hybrid runtime cutover (A-03 step 2), then rerun the 1M benchmark through the server.
2. Concurrent job runner (A-06 later part).
3. Matrix back-fill (A-01 step 3) with `not_implemented` rows scheduled or descoped.
4. Browser accessibility run (Playwright and axe).

**Experiments, not commitments:** adaptive controller and crawl cadence (AID-013 to AID-015) should start as a fixed-interval recrawl behind `auto_crawl`, measured before any adaptive logic is built.

**Externally blocked (unchanged):** real provider credentials, endurance hardware, signing keys, human AT cohort.

**Optional:** A-10 header charset decoding; destination presets; SABnzbd/NZBGet handoff.

## 7. Cross-domain dependencies

- **Specialist C (concurrency, jobs):** the serial runner and the cancellation ordering at `worker.rs:425-437` constrain the A-06 runner change.
- **Specialist B (storage, performance):** A-03 benchmark numbers and the cutover's backup and migration path.
- **Specialist D / parent (docs, release):** A-07 and A-08 overlap any documentation audit.
- **Independent test owners:** A-04 and A-05 both change behaviour that `tests/oracle` mirrors.

## 8. Blockers and limits

- No browser, cargo or npm execution was permitted, so UI behaviour, accessibility and the logic defects are verified by reading code only.
- `/tmp/audit/test.log` was incomplete (still compiling) when read; I cite no Rust test results.
- No web research was done for ID 03; competitive comparison is limited to the conventions the spec itself references.

## 9. Evidence index

| ID | Evidence |
|---|---|
| E-01 | `docs/acceptance/test_matrix.yaml`: `grep "evidence_path:" \| sort \| uniq -c` → 411 `null`; status counts 396 pending / 10 blocked_external_env / 5 deferred_conditional |
| E-02 | `docs/requirements/registry.yaml`: 396 `specified`, 5 `deferred_conditional`, 401 `evidence_paths: []`; `scripts/validate_traceability.py:64-86`; `/tmp/audit/trace.log` |
| E-03 | `crates/desktop/src/main.rs:136-160`; `crates/server/src/lib.rs:26-41`; grep for `ColdStore\|HybridCoordinator` in `crates/server/src` and `crates/desktop/src` → none; `docs/orchestration/checkpoint.md` benchmark table and deferred list; `docs/decisions/ADR-002*.md:20` |
| E-04 | `docs/ARCHITECTURE.md:16`; `docs/DEPLOYMENT.md:25,39,116` |
| E-05 | Case-insensitive grep over `crates/**/*.rs` and `frontend/src` (tests excluded) for `allowance`, `sabnzbd\|nzbget`, `ffmpeg\|ffprobe`, `quiet_hours`, `cadence\|hysteresis`, `requestFullscreen\|window.open\|detach`, `duplicate_of\|repost` → no implementation hits; `crates/contracts/src/query.rs:82-94`; `frontend/src/components/BrowseQueryControls.tsx:104-105`; router `api.rs:180-312` |
| E-06 | `crates/engine/src/jobs/crawl.rs:87-142`; `crates/engine/src/catalog/repository.rs:1600-1692`; `crates/engine/src/grouping/mod.rs:134-146`; `crates/engine/src/grouping/tests.rs:121-125`; `crates/engine/src/jobs/tests.rs:126-132` |
| E-07 | `crates/engine/src/query/expr.rs:46-66`; `crates/engine/src/catalog/ingest.rs:216-224`; `frontend/src/components/BrowseQueryControls.tsx:176,208`; `frontend/src/components/RulesReviewView.tsx:70` |
| E-08 | `crates/engine/src/jobs/coordinator.rs:15-25,295-300`; per-switch grep across `crates/`; `crates/engine/src/policies/mod.rs:268-285`; `crates/server/src/worker.rs:380-441`; `crates/server/src/api.rs:2749-2784`; `frontend/src/components/SettingsView.tsx:99-119` |
| E-09 | `docs/orchestration/project_state.json`, `task_registry.json` (python check: 5 invalid IDs of 99 cited), `blockers.json`, `dependencies.json`, `checkpoint.md:3-4`; `git log --oneline` |
| E-10 | `AGENTS.md:13,15`; `docs/decisions/ADR-001*.md:38`; `frontend/package.json`; `crates/desktop/Cargo.toml` |
| E-11 | `crates/engine/src/jobs/crawl.rs:277-291`; master plan lines 136, 927 |
| E-12 | `frontend/src/components/interaction.tsx`, `AppShell.tsx`, `ConfirmButton.tsx`, `UndoToast.tsx`, `CommandPalette.tsx`, `ShortcutsDialog.tsx`; `frontend/src/styles/tokens.css:109-117`, `workspace.css:17-20,129-134`, `layout.css:154,172` |
| E-13 | `ConfirmButton` uses in `FileDetails.tsx`, `TransfersView.tsx`, `RulesReviewView.tsx`, `SavedViewsPanel.tsx:78-136`, `StorageBackupPanel.tsx:176-240`, `ProvidersPanel.tsx`, `CategoryFacetsPanel.tsx:76,134`, `NewsgroupsView.tsx:130-133,348-372` |
| E-14 | Route comparison: `frontend/src/api.ts:137-618` against `crates/server/src/api.rs:182-308` |
