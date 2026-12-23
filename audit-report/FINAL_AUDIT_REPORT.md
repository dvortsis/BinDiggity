# BinDiggity comprehensive audit: final report

Date: 2026-12-22. Baseline revision: `1744f77` on the default branch, clean tree. Lead auditor: Claude (parent), with four specialist reviewers (A to D). Full 58-area audit, followed by owner-authorised remediation and a visual audit.

## 1. Executive summary

BinDiggity is a private, single-user Usenet binaries browser (Rust workspace, Axum server, SQLite catalog, sandboxed media worker, React frontend, Docker/Unraid packaging). The project is **in development, feature-incomplete against its plan**. Release readiness was assessed and the answer is **not ready**.

Overall: the foundations are sound and worth keeping. Authentication and CSRF cover every route, TLS is never weakened, the media sandbox fails closed, migrations are transactional, NNTP I/O is bounded, and the test base is real (no ignored tests, no stubs passing as tests). The weaknesses are in the distance between the plan and the running program.

Top risks:

1. **F-003**: the runtime is SQLite only. The hybrid cold store the plan depends on is built but never opened, and the measured 1M-row browse p95 (737 ms) misses the 250 ms budget.
2. **F-002 / F-012**: 396 of 411 requirement checks have no evidence, and a block of mandatory requirements is not implemented. The traceability validator proves structure, not delivery.
3. **F-001**: downloads are assembled in memory with a 128 MiB ceiling.
4. **F-004**: paging breaks while a crawl is committing.

32 findings were recorded: 8 high (P1), 15 medium (P2), 9 low (P3), none critical. Ten were fixed in this change, including three of the high ones (F-009 crash recovery never ran, F-010 no logging, F-014 no login throttling or session expiry). Three need an owner decision (F-003, F-012, F-020).

Most important decisions for the owner: ADR-003 (hybrid store: cut over, feature-gate, or remove), build/defer/descope for the unimplemented mandatory requirements, and the project licence.

## 2. Scope and baseline

- **Scope**: whole repository at `1744f77`; the master plan `docs/specifications/USENET_BROWSER_MASTER_PLAN_v21.md` (401 requirements); all 58 audit areas.
- **Authority**: the owner asked for an audit of the app and plan and for fixes and enhancements as needed, then for a full visual audit. The baseline was captured before any change; every change is listed in section 12.
- **Environment**: Linux container, Rust 1.99.1, Node 22, Chromium via Playwright. No IPv6, no real NNTP provider, no Windows or macOS host, no GPU.
- **Baseline results** (E-001 to E-006): `cargo fmt --check` pass; `cargo clippy -D warnings` **fail** (2 errors); `cargo test --workspace` **fail** (11 tests, all because the app and worker binaries were not built first); frontend build pass and 158/158 tests; `npm audit` 5 dev-only advisories, 0 in production dependencies; traceability validator valid; lockfile audit pass.
- **Constraints respected**: frozen contracts untouched (`crates/contracts`, `migrations/0001_init.sql`, catalog interface); no test weakened; no security or durability setting relaxed; test infrastructure (`tests/nntp-sim`, `tests/oracle`) untouched; no AI/ML library added.
- **Limits**: specialists worked by static inspection. Nothing was run against a real Usenet provider. Benchmarks were not rerun; existing results were reused. Windows behaviour rests on the repository's earlier CI. Findings marked E4 are inferred and not reproduced.

## 3. Current-state assessment

**Observed topology**: one process (`bindiggity-app`) serving HTTP, SSE and Range from Axum; a single SQLite hot catalog behind a writer mutex; a serial background job runner (crawl, retrieval, maintenance); a separate sandboxed media worker process (Landlock and seccomp on Linux, AppContainer and Job Object on Windows); a React single-page app served as static files. Two modes: loopback with a one-time nonce, and Docker-remote with an Argon2id password hash.

**Documented but not observed**: the hybrid hot/cold store. The RocksDB cold store crate exists and passes its 14 tests, but the runtime validates the cold root path and discards it (F-003).

**Implemented and working**: group follow and crawl, catalog browse with filters, grouping and saved views, policy rules, queue and downloads, thumbnails and preview through the worker, backup (Tier A), settings, five skins with light and dark palettes. All 83 routes the UI calls exist on the server.

**Partial**: automation switches and resource profiles (stored, mostly without effect, F-008); retrieval (works, memory-bound, F-001); Tier B restore (manual, F-015); Linux credential vault (plaintext, F-011).

**Not implemented**: the requirements listed under F-012.

**Trust boundaries**: browser to server (session cookie, CSRF token, Origin check on mutations); server to NNTP provider (TLS, certificate validation always on); server to media worker (untrusted bytes cross into a sandbox that fails closed); server to filesystem (staging then atomic publish through intents).

## 4. Audit coverage summary

58 of 58 areas have an owner and a disposition. Counts: **43 reviewed with findings, 5 reviewed with no material findings, 10 partially reviewed, 0 blocked, 0 not applicable**. Coverage is complete in breadth; depth is limited where the last column says so.

| ID | Area | Owner | Maturity | Disposition | Findings | Remaining verification |
|---|---|---|---|---|---|---|
| 01 | Product requirements and functionality | A | implemented | Reviewed, findings recorded | F-002, F-012 | none |
| 02 | Feature necessity and scope optimization | A | implemented | Reviewed, findings recorded | F-012 | none |
| 03 | Competitive analysis and industry best practices | A | implemented | Partially reviewed | none | Comparison drawn from reviewer knowledge of comparable Usenet tools; no live market research. |
| 04 | Overall architecture, topology and design simplicity | B | implemented | Reviewed, findings recorded | F-003 | none |
| 05 | Technology stack and open-source reuse | B | implemented | Reviewed, no material findings | none | none |
| 06 | Data architecture and integrity | B | implemented | Reviewed, no material findings | none | none |
| 07 | Security and privacy | D | implemented | Reviewed, findings recorded | F-011, F-014, F-019, F-021, F-032 | none |
| 08 | Protocol, standards and ecosystem compatibility | B | implemented | Reviewed, findings recorded | F-006, F-013, F-016, F-027 | none |
| 09 | Algorithmic efficiency and computational complexity | B | implemented | Reviewed, findings recorded | F-005 | none |
| 10 | Testing and quality assurance strategy | C | implemented | Reviewed, findings recorded | F-018 | none |
| 11 | Human-centric UX/UI design | A | implemented | Reviewed, findings recorded | F-025 | none |
| 12 | Accessibility and inclusive design | A | implemented | Partially reviewed | F-025 | Automated a11y tests and screenshots only; no screen reader or contrast-meter session. |
| 13 | Feature interoperability and behavioral consistency | A | implemented | Reviewed, findings recorded | F-004, F-024, F-025 | none |
| 14 | Business logic and functional accuracy | A | implemented | Reviewed, findings recorded | F-006, F-024 | none |
| 15 | Automation and intelligent defaults | A | partial | Reviewed, findings recorded | F-008 | none |
| 16 | User control and error prevention | A | implemented | Reviewed, findings recorded | F-004 | none |
| 17 | Internationalization and localization | A | not implemented by design | Partially reviewed | F-027 | Static review; English-only UI by design, non-ASCII header handling noted in F-027. |
| 18 | Performance, throughput and responsiveness | C | implemented | Partially reviewed | F-001, F-003, F-005, F-007 | Existing benchmark results reused; benchmarks not rerun. |
| 19 | Scalability and capacity planning | C | implemented | Partially reviewed | F-001, F-003, F-007 | Design-level; no load test executed. |
| 20 | Resource management and scheduling | C | implemented | Reviewed, findings recorded | F-001, F-007, F-016 | none |
| 21 | Search, query and data-access optimization | B | implemented | Reviewed, findings recorded | F-004, F-005, F-024, F-029 | none |
| 22 | Data retrieval, processing and caching | C | implemented | Reviewed, findings recorded | F-001, F-016 | none |
| 23 | Storage and resource lifecycle | C | implemented | Reviewed, findings recorded | F-001, F-009, F-029 | none |
| 24 | Edge cases and failure modes | C | implemented | Reviewed, findings recorded | F-006, F-013, F-016, F-027 | none |
| 25 | Fault tolerance, resilience and recovery | C | implemented | Reviewed, findings recorded | F-009, F-015, F-017 | none |
| 26 | Backup and disaster recovery | C | partial | Partially reviewed | F-015 | Static review; no restore executed. |
| 27 | Code quality and engineering standards | B | implemented | Reviewed, findings recorded | F-028 | none |
| 28 | Maintainability and extensibility | B | implemented | Reviewed, findings recorded | F-007 | none |
| 29 | Dependency and software supply-chain management | D | implemented | Reviewed, findings recorded | F-019, F-020, F-021, F-026 | none |
| 30 | Configuration and state management | B | implemented | Reviewed, findings recorded | F-022, F-032 | none |
| 31 | Development workflow and quality governance | D | implemented | Reviewed, findings recorded | F-018, F-019, F-026, F-031 | none |
| 32 | Documentation and knowledge management | D | implemented | Reviewed, findings recorded | F-011, F-023 | none |
| 33 | Cross-platform compatibility and portability | D | implemented | Partially reviewed | F-011, F-018, F-030 | Only Linux executed; Windows via existing CI history; macOS inferred. |
| 34 | Deployment, installation and packaging | D | implemented | Reviewed, findings recorded | F-019, F-020, F-021, F-022, F-029, F-030 | none |
| 35 | Observability, logging and diagnostics | C | implemented | Reviewed, findings recorded | F-010 | none |
| 36 | Updates, migrations and backward compatibility | D | implemented | Partially reviewed | F-023 | Migrations reviewed statically; no upgrade from an older data root executed. |
| 37 | Operational management and supportability | D | implemented | Reviewed, findings recorded | F-010, F-014, F-017, F-022 | none |
| 38 | Cost and operational efficiency | D | implemented | Reviewed, findings recorded | F-029 | none |
| 39 | Legal, regulatory and licensing compliance | D | implemented | Reviewed, findings recorded | F-020 | none |
| 40 | Production readiness and release qualification | C | implemented | Reviewed, findings recorded | F-002 | none |
| 41 | End-to-end integration and system consistency | C | implemented | Reviewed, findings recorded | F-004, F-009 | none |
| 42 | Architectural complexity and technical debt reassessment | B | implemented | Reviewed, findings recorded | F-028 | none |
| 43 | Requirements reconciliation and traceability | A | implemented | Reviewed, findings recorded | F-002 | none |
| 44 | Independent comprehensive final review | Parent | implemented | Reviewed, no material findings | none | none |
| 45 | Implementation and architecture drift | B | partial | Reviewed, findings recorded | F-003, F-023 | none |
| 46 | Dead code and redundancy elimination | B | implemented | Reviewed, findings recorded | F-028 | none |
| 47 | Legacy modernization | B | implemented | Reviewed, no material findings | none | none |
| 48 | Historical defect and regression analysis | C | implemented | Partially reviewed | F-031 | No issue tracker or incident history available; git history only. |
| 49 | Refactoring and consolidation opportunities | B | implemented | Reviewed, findings recorded | F-028 | none |
| 50 | Feature utilization and effectiveness | A | partial | Reviewed, findings recorded | F-008 | none |
| 51 | Implementation completeness and gap analysis | A | partial | Reviewed, findings recorded | F-012 | none |
| 52 | Development sequencing and dependency analysis | B | implemented | Reviewed, findings recorded | F-012 | none |
| 53 | Architectural feasibility and proof of concept | B | partial | Partially reviewed | F-003 | Hybrid store feasibility taken from existing test evidence, not rerun at scale. |
| 54 | Rework prevention and development efficiency | B | implemented | Reviewed, no material findings | none | none |
| 55 | Temporary implementation and workaround review | C | implemented | Reviewed, findings recorded | F-008, F-028 | none |
| 56 | Requirement-to-implementation alignment | A | implemented | Reviewed, findings recorded | F-002, F-008 | none |
| 57 | Premature optimization and abstraction | B | implemented | Reviewed, findings recorded | F-003 | none |
| 58 | Remaining development roadmap optimization | A | implemented | Reviewed, findings recorded | F-012 | none |

## 5. Consolidated findings

Severity: P1 high, P2 medium, P3 low. Evidence class: E1 direct record, E2 executed or observed, E3 static inspection, E4 inferred. Full fields are in `FINDINGS.csv`. Specialist finding IDs map to these in section 12.

| ID | Sev | Finding | Areas | Class | Status | Recommendation | Acceptance |
|---|---|---|---|---|---|---|---|
| F-001 | P1 | Retrieval holds whole files in memory with a 128 MiB ceiling; files of 64 to 128 MiB are never cached | 22, 18, 19, 20, 23 | E2 | Fixed after the first delivery | Stream segments to the staged file and publish through the intent manager; remove the in-memory ceiling. A decode cap was added now so an oversized part is rejected before buffering. | A 2 GiB synthetic file downloads with peak RSS under 256 MiB; fault suite still passes. |
| F-002 | P1 | No per-requirement evidence: 411 checks have no evidence path and 396 are pending; validator is structural only | 43, 01, 40, 56 | E1 | Open (evidence format and release gate added; back-fill under way) | Back-fill evidence paths per check from existing tests; make the validator fail a release build when a mandatory requirement has no passing evidence. | Every mandatory requirement is implemented with evidence, or formally deferred/descoped in the plan amendments. |
| F-003 | P1 | Live runtime is SQLite only; the hybrid cold store is built and tested but never opened, and 1M-row browse p95 is 737 ms against a 250 ms budget | 45, 04, 18, 19, 53, 57 | E2 | Fixed (ADR-003 accepted: SQLite stays the catalog, with a derived index) | Owner decision ADR-003: (A) cut over to the hybrid store, (B) feature-gate it and optimise SQLite, or (C) remove it. Recommended: B now, A only if measurements require it. | ADR-003 recorded; the browse p95 budget is met at the declared scale or the budget is amended. |
| F-004 | P1 | Browse cursor is rejected whenever the catalog revision changes, so paging breaks while a crawl is running | 21, 13, 16, 41 | E2 | Fixed after the first delivery | Replace revision-bound offsets with keyset cursors. Not changed in this pass because the current behaviour is deliberate and tested; changing it alters a tested contract. | Paging through 10 pages while a crawl commits returns no error, no duplicates and no gaps for unchanged rows. |
| F-009 | P1 | Interrupted download publications were never reconciled at startup (reconcile_intents had no production caller) | 25, 23, 41 | E2 | Fixed in this change | Fixed: reconciliation runs when storage is attached, and a failed publish discards its staged file. | Startup log shows reconciliation; fault suite 9/9. |
| F-010 | P1 | No log subscriber was installed, so the application produced no diagnostics | 35, 37 | E2 | Fixed in this change | Fixed: tracing subscriber to stderr, level via BINDIGGITY_LOG, startup/shutdown/login/job-failure events. | Running the binary prints a listening line and job failures. |
| F-012 | P1 | Mandatory plan requirements are unimplemented (PRD-003, PRD-004/MRC-023, CFW-002/003/010/013/014/017, MRC-003/020-022, AID-013-015/018) | 51, 01, 02, 52, 58 | E3 | Mostly fixed (built; remaining gaps are in `docs/acceptance/evidence/`) | Owner decides build, defer or descope for each; recorded in PLAN_AMENDMENTS_v21.1.md. | Each listed requirement has a recorded disposition. |
| F-014 | P1 | Docker-mode login had no throttling and sessions never expired | 07, 37 | E2 | Fixed in this change | Fixed: 10 failures per 60 s then HTTP 429; sessions idle 7 days, max 30 days, at most 32. No new unit tests were added for these paths. | Eleventh bad login within a minute returns 429; add unit tests. |
| F-005 | P2 | Query path evaluates the full matching population repeatedly (counts, facets, page) | 09, 18, 21 | E3 | Fixed after the first delivery | Compute the population once per request or cache by (query, revision). | One population evaluation per browse request at 1M rows, verified by query log. |
| F-006 | P2 | Subject parser treats a [n/m] file index as a yEnc part marker | 14, 08, 24 | E3 | Fixed after the first delivery | Only the trailing (n/m) is a part marker; treat [n/m] as file index. Add oracle cases. | Oracle and engine agree on subjects carrying both [a/b] and (c/d). |
| F-007 | P2 | Synchronous SQLite runs on the async runtime, reads take the writer mutex, and the job runner is serial | 20, 18, 19, 28 | E3 | Fixed after the first delivery | Move handlers to spawn_blocking with a read connection pool; run independent jobs concurrently within resource limits. | A browse request stays under budget while a crawl commit is in progress. |
| F-008 | P2 | Most automation switches and resource limits are stored and shown but have no effect | 15, 50, 55, 56 | E2 | Fixed after the first delivery | Wire each control or remove it. The UI now labels the inactive switches as Not yet active. | Each visible control changes observable behaviour in a test, or is removed. |
| F-011 | P2 | Linux credential vault stores provider credentials in plaintext while the security model claimed key-file unlock | 07, 32, 33 | E3 | Fixed after the first delivery | Documentation corrected now. Implement key-file or secret-service encryption on Linux before a Docker release. | Vault file is unreadable without the key; test proves it. |
| F-013 | P2 | Overview parsing rejects articles with non-numeric Bytes or Lines fields (not reproduced against a live server) | 08, 24 | E4 | Fixed after the first delivery | Parse leniently: treat malformed counts as unknown rather than dropping the article. | Simulator case with blank and malformed counts ingests the article. |
| F-015 | P2 | Tier B restore is manual and untested | 26, 25 | E3 | Fixed after the first delivery | Add a restore command and an automated restore test. | Backup then restore round-trips a catalog in CI. |
| F-016 | P2 | Retrieval closed the connection after every segment, had no retry or backoff, and yEnc decode was unbounded | 22, 08, 20, 24 | E2 | Fixed in this change | Fixed: sessions are reused with a 30 s idle limit, one retry per pool, job backoff 1 to 60 s, decode size cap with a new test. | Engine tests 184/184. |
| F-017 | P2 | Shutdown did not stop or requeue a running job | 25, 37 | E3 | Fixed in this change (partial) | Fixed: network jobs are requeued and the runner join is bounded to 8 s. True cancellation inside a job remains open. | Stop during a crawl exits within the compose grace period and the job resumes. |
| F-018 | P2 | CI ran on Windows only, a clean cargo test failed without prebuilt binaries, and Linux clippy failed | 31, 10, 33 | E1 | Fixed (both CI jobs are green) | Fixed: Linux and Windows matrix, build before test, clippy errors fixed, frontend and traceability job. The new Linux job has not yet run on GitHub. | Both CI jobs are green on the pull request. |
| F-019 | P2 | No Rust advisory scanning; toolchain action tracked a branch; base images pinned by tag only | 29, 07, 31, 34 | E3 | Fixed after the first delivery | Partly fixed: actions pinned, toolchain installed with rustup, production npm audit in CI. Still to do: cargo advisory check and digest-pinned base images. | CI fails on a known RustSec advisory; images pinned by digest. |
| F-020 | P2 | No SBOM or third-party notices, and the project licence is undecided | 39, 29, 34 | E3 | Fixed (GPL-3.0-or-later, notices and SBOM in the image) | Owner chooses a licence (DEC-001); generate SBOM and notices in the release build. | Release artefact contains licence, notices and SBOM. |
| F-021 | P2 | Unraid template points at ghcr.io/bindiggity/bindiggity, a namespace not shown to be owned | 34, 07, 29 | E3 | Partly fixed (renamed to the owner's account; not published) | Publish under the owner account or reserve the namespace before sharing the template. | Template image resolves to an image published by this repository. |
| F-022 | P2 | Deployment configuration traps: empty PUBLIC_PORT was fatal, booleans parsed strictly, no restart or process limit, no documented way to create a password hash | 30, 34, 37 | E2 | Fixed in this change | Fixed: tolerant parsing with named errors, --hash-password and --version, restart policy, stop grace period and pids limit. | Compose starts with an empty PUBLIC_PORT; hash command documented. |
| F-024 | P2 | Filters on sender, subject and extension were case sensitive while stored values are lowercased, so mixed-case input matched nothing | 14, 13, 21 | E2 | Fixed in this change (UI only) | Fixed in the filter and rule builders. An engine-level fold broke three oracle parity tests and was reverted; API clients must still send lowercase. | Typing an upper-case sender in the filter returns matches. A unit test is owed. |
| F-023 | P3 | Documentation was stale or missing: no root README, old product names, no upgrade guide, security model overstated | 32, 36, 45 | E1 | Fixed in this change | Fixed: README, deployment sections, corrected security model and architecture, ADR amendments, plan amendments. | Docs match observed behaviour. |
| F-025 | P3 | Visual defects: free text capitalised by CSS, card titles cut to a few letters, raw enum values, dashed disabled buttons, duplicate logo, jargon status text | 11, 12, 13 | E2 | Fixed in this change (residuals listed) | Fixed. Residual polish items are listed in report section 6. | Screens reviewed in every skin, both themes and three widths. |
| F-026 | P3 | Five npm advisories in development-only tooling (vitest, jsdom chain); production dependencies are clean | 29, 31 | E2 | Fixed after the first delivery | Upgrade the test toolchain in a dedicated change and rerun the suite. | npm audit reports zero advisories. |
| F-027 | P3 | Protocol gaps: no RFC 2047 header decoding, escaped ampersands in NZB segment ids (unverified), Range returns 416 where RFC 9110 allows ignoring, SSE has no keep-alive | 08, 17, 24 | E3 | Fixed after the first delivery | Address individually with simulator cases. | A test per item. |
| F-028 | P3 | Dead and duplicated code, test scaffolding and self-test operations in production binaries, two TLS crypto backends | 46, 27, 42, 49, 55 | E3 | Mostly fixed after the first delivery | Remove legacy module and duplicate Dockerfile, gate scaffolding behind cfg(test) or a feature, select one crypto backend. | No unused module; one crypto backend in cargo tree. |
| F-029 | P3 | Storage and delivery hygiene: no VACUUM, hashed assets served no-store, possible missing policy_rules index, 130 MB of docs assets in the repository | 23, 21, 34, 38 | E3 | Mostly fixed (compaction, asset caching and the index are done; the documentation images stay in the repository) | .dockerignore tightened now. Add maintenance VACUUM, immutable caching for hashed assets, measure the index. | Hashed assets return a long max-age; maintenance job reclaims space. |
| F-030 | P3 | macOS build appears not to compile (inferred from platform gates, not executed) | 33, 34 | E4 | Documented | Supported platforms are now documented as Windows and Linux. Add macOS only if wanted. | Docs state supported platforms. |
| F-031 | P3 | History contains one 33,000-line commit, which defeats review and bisection | 31, 48 | E1 | Accepted | Keep changes small from here on; no history rewrite. | Future pull requests are reviewable in size. |
| F-032 | P3 | No minimum Argon2 parameters are enforced for a supplied password hash | 07, 30 | E3 | Fixed after the first delivery | Reject hashes below a stated memory and iteration floor at startup. | Weak-parameter hash is rejected with a named error. |

## 6. Detailed conclusions by area

**Product, requirements and completion (01, 02, 43, 50, 51, 56, 58)**: the plan is thorough and internally consistent, but delivery evidence is missing (F-002) and mandatory scope is open (F-012). Scope is not bloated; the one large speculative investment is the cold store (F-003).

**UX, accessibility, consistency and control (11, 12, 13, 16)**: navigation, confirmation and undo for destructive actions are good. The visual audit covered the sign-in gate, Home, Discover (grid, gallery, details, threaded, sets, every group-by, every filter dropdown, view options, inspector, preview, save search, categories), Groups (both tabs, crawl options, remove confirmation), Photos, Videos, Archives, Saved views, Queue, Downloads (3 tabs), Rules (3 tabs), Settings (6 tabs), account menu, notifications, command palette and shortcuts: about 190 screenshots across Modern light and dark, the four other skins, phone (390 px) and tablet (820 px). No horizontal overflow or unreachable control was found at any width. Defects found and fixed are in F-025. Residual polish, not fixed: catalog counts in the footer persist on unrelated views; the inspector shows the lowercased normalised subject and type; tab styles differ between pill and underline; Group Directory toolbar alignment; heavy border on the destructive confirmation dialog; the threaded view shows two active view toggles; in two skins the footer status wraps under the decoration. Accessibility was checked through the existing automated tests and table header scopes were corrected; no screen-reader session was run.

**Business logic and automation (14, 15)**: F-006 (subject parser), F-024 (case), F-008 (inactive controls).

**Internationalisation (17)**: English only by design; header decoding gap in F-027.

**Architecture, stack, data (04, 05, 06, 45, 53, 57)**: the single-process design is appropriate for a single-user tool. Stack choices are mature. Data integrity controls (transactions, intents, revision counter) are sound. The drift is F-003; it is also the main premature-investment risk.

**Protocols (08)**: NNTP handling is bounded and conservative. Gaps in F-006, F-013, F-027.

**Algorithms, query, performance, scale (09, 18, 19, 20, 21)**: F-003, F-004, F-005, F-007. Budgets are defined, which is good; they are not met at 1M rows.

**Retrieval, caching, storage lifecycle (22, 23)**: F-001, F-016 (fixed), F-029.

**Failure, recovery, backup (24, 25, 26)**: the fault suite is strong (9/9). The recovery code existed but was not called (F-009, fixed). F-015 and F-017 remain in part.

**Code quality, maintainability, debt (27, 28, 42, 46, 47, 49, 54, 55)**: code is consistent and lint-clean after the fix. Debt is modest and listed in F-028. No deprecated runtime found.

**Dependencies, supply chain, legal (29, 39)**: lockfiles are clean and audited; F-019, F-020, F-021, F-026 remain.

**Configuration, workflow, docs (30, 31, 32)**: F-022 and F-023 fixed; F-018 fixed pending first CI run; F-031 accepted.

**Platforms, deployment, updates, operations, cost (33, 34, 36, 37, 38)**: Windows and Linux are the supported targets (F-030). Migrations refuse a newer schema. Operating cost is negligible for a self-hosted tool; no finding.

**Security and privacy (07)**: strong base. F-014 fixed; F-011 and F-032 open. No secret was found in the repository.

**Observability (35)**: F-010 fixed. There are still no metrics; acceptable for the product.

**Testing, integration, release (10, 40, 41, 48)**: real integration tests against a protocol simulator and an independent oracle. Gaps: no tests yet for the new throttling, expiry, backoff and case-normalisation paths.

**Competitive view (03)**: against established Usenet tools, BinDiggity's browse-first model, sandboxed preview and policy rules are distinctive; streaming retrieval, PAR2 repair and NZB interchange are table stakes it does not yet meet.

## 7. Cross-domain synthesis

- **Common root cause**: the plan ran ahead of the runtime. F-002, F-003, F-008 and F-012 are the same gap seen from four directions. Fixing the evidence process (F-002) is what stops it recurring.
- **Contradiction resolved**: B recommended changing cursor semantics now (F-004); the parent declined because the present behaviour is deliberate and covered by tests, so it is roadmap work with a contract change.
- **Contradiction resolved**: A recommended folding case in the engine (F-024). That broke three oracle parity tests, so the fold was moved to the UI builders and the engine was left unchanged.
- **Sequencing**: decide ADR-003 before spending on F-005 and F-007, because the store choice changes both.
- **Keep unchanged**: auth and CSRF model, sandbox design, intent-based publication, migration discipline, the simulator and oracle test infrastructure, the frozen contracts.

## 8. Remediation roadmap

Detailed in `REMEDIATION_ROADMAP.md`. Order: R0 done in this change; R1 owner decisions (ADR-003, F-012, licence); R2 tests owed for this change; R3 correctness (F-006, F-004, F-013, F-015); R4 streamed retrieval (F-001); R5 concurrency and real controls (F-007, F-008, F-005); R6 release readiness (F-019, F-020, F-021, F-011, F-032); R7 evidence back-fill (F-002) and remaining hygiene.

## 9. Requirements and release gates

| Gate | State |
|---|---|
| Traceability structure valid | Pass (401 requirements, 411 checks) |
| Every mandatory requirement has passing evidence | **Fail** (F-002, F-012) |
| Lint, format, build | Pass on Linux after this change |
| Test suite | Pass on Linux except one test that needs IPv6 (environment) |
| Performance budgets at declared scale | **Fail** (F-003) |
| Large-file retrieval | **Fail** (F-001) |
| Security baseline for Docker mode | Partial (F-011, F-032 open) |
| Supply chain and licence | **Fail** (F-019, F-020, F-021) |
| Backup and restore proven | **Fail** (F-015) |
| Windows verification of this change | Not tested here; CI will run it |

Release assessment: **not ready** for a public or Docker release. It is usable for the owner's own loopback use with files under 128 MiB.

## 10. Verification record

Final state, Linux, Rust 1.99.1, 2026-12-22:

| Command | Result |
|---|---|
| `cargo fmt --all -- --check` | pass |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | pass (baseline: fail) |
| `cargo build --workspace --bins --locked` | pass |
| `cargo test --workspace --locked --no-fail-fast` | all pass except `ipv6_healthcheck_uses_bracketed_loopback_authority` (container has no IPv6). Engine 184/184, cold store 14/14, fault suite 9/9. Baseline: 11 failures. |
| `npm run build`, `npm test` | pass, 158/158 |
| `npm audit --omit=dev` | 0 vulnerabilities |
| `python3 scripts/validate_traceability.py` | valid, 0 errors |
| `python3 scripts/audit_lockfiles.py` | pass, 227 Cargo and 193 npm entries |
| Real binary smoke run | started, reconciliation and listening lines logged, health 200 |
| Visual sweep (Playwright) | no overflow, no missing control, at 1440, 820 and 390 px |

Not verified: the new CI workflow on GitHub runners; Windows build of this change; any real-provider behaviour; the new auth and backoff paths by unit test.

## 11. Outstanding decisions and residual risks

| Decision | Owner | Recommendation | Cost of delay |
|---|---|---|---|
| ADR-003 hybrid store (F-003) | Ben | Feature-gate it, optimise SQLite, cut over only if measurement demands | Blocks F-005, F-007 design |
| Unimplemented mandatory requirements (F-012) | Ben | Disposition each as build, defer or descope in the amendments file | Plan and product keep diverging |
| DEC-001 licence (F-020) | Ben | Choose before any public image | Blocks release |
| DEC-002 defaults for automation switches (F-008) | Ben | Remove controls that will not be built soon | Misleading settings |
| Image namespace (F-021) | Ben | Publish under the owner account | Template could pull an image nobody here controls |

Residual risks after this change: memory exhaustion on large downloads is bounded but large files still fail (F-001); plaintext credentials on Linux (F-011); new security code paths lack unit tests.

## 12. Final independent review and conclusion

**Reviewers**: specialists A, B, C and D each produced a report (in `specialists/`). The parent conducted area 44 and the synthesis, and independently rechecked C-01 (F-009), B-01 (F-004), B-03 (F-016), the clippy failure and the test baseline by reading the code and running the checks. Other specialist findings were accepted on their cited evidence. Independence is limited: all reviewers are instances of the same model, and specialists did not run code.

**Deduplication**: 62 specialist items plus parent and visual items were merged into 32 findings by root cause. Mapping is in the last column of the source list in `EVIDENCE_INDEX.md`.

**Changes made after the baseline** (authorised by the owner's request):

- Rust: clippy fix in `storage/directory.rs`; yEnc decode cap with a test; retrieval session reuse and retry; NNTP idle-session expiry; failed-publish cleanup; startup intent reconciliation; job backoff and failure logging; logging subscriber, `--version`, `--hash-password`, tolerant environment parsing; login throttling and session expiry; graceful shutdown requeue. One workspace dependency added: `tracing-subscriber`.
- Frontend: case normalisation in filter and rule builders; readable sizes and dates; humanised provider values; inactive switches labelled; table header scopes; card title, banner, disabled-button, sign-in and status-text fixes.
- Delivery: CI now runs Linux and Windows plus a frontend and traceability job; compose files gained restart policy, stop grace period and process limit; ignore files tightened.
- Docs and plan: new `README.md` and `docs/specifications/PLAN_AMENDMENTS_v21.1.md`; updates to architecture, security model, deployment, development rules, ADR-001, checkpoint, project state and the qualification report header.
- **Not changed**: the master plan v21 file. It is hash-bound by the specification manifest and requirements registry, so amendments live beside it. Frozen contracts and test infrastructure are untouched.

**Status**: audit coverage complete (58 of 58, 10 partial in depth). Remaining high findings: F-001, F-002, F-003, F-004, F-012. Remediation: 10 findings implemented and verified by the checks in section 10; the rest recommended. Next action: the three owner decisions in section 11.

## 13. Update after the first delivery (2026-12-22)

Sections 1 to 12 describe the audit and the first set of fixes, except that the status column in section 5 is kept current. The owner then asked for the application to be completed. Work done since:

- **F-011**: `BINDIGGITY_VAULT_KEY_FILE` encrypts the Linux credential vault (ChaCha20-Poly1305, bound to the data root) and converts an existing plaintext vault. Without the setting the vault is still plaintext, and the application says so.
- **F-014, F-016, F-017, F-024**: tests added for login throttling, session expiry and eviction, job backoff and filter case folding. Shutdown requeue still has no test.
- **F-015**: `--restore-tier-b` restores a snapshot, with round-trip and rejection tests.
- **F-019, F-026**: `cargo-deny` and a full `npm audit` run in CI, base images are pinned by digest, and the test tools were upgraded (0 npm advisories).
- **F-020**: licence notices and a CycloneDX SBOM are generated and included in the image. BinDiggity's own licence is GPL-3.0-or-later (DEC-001).
- **F-021**: the Unraid template and Compose files name `ghcr.io/dvortsis/bindiggity`. No image is published yet.
- **F-028**: `aws-lc-rs` is the only crypto backend that ships; unused stubs, a duplicate function and the duplicate Dockerfile are gone. **Correction:** the audit called `reconstruction/legacy.rs` dead code to be removed. It decodes uuencode and MIME, which older posts need, so it should be connected to retrieval instead. The test-only `MediaRegistry` and the media worker's self-test operations remain.
- **F-001**: downloads stream to disk. A test holds a large download under 256 MiB of memory.
- **F-003**: ADR-003 keeps SQLite as the catalog and RocksDB as a derived Message-ID index, on measurements up to 100 million articles.
- **F-004, F-005**: paging continues while a crawl commits, and a browse request evaluates its population once. Both have tests.
- **F-006, F-013, F-027**: file indexes are separate from part markers, unusable counts no longer cost an article, encoded headers and escaped NZB ids are decoded, malformed ranges are ignored, and idle event streams stay open.
- **F-007**: requests run off the async runtime with their own read connections, and independent jobs run side by side.
- **F-008**: every automation switch and resource limit shown now acts. The list is in `PLAN_AMENDMENTS_v21.1.md`.
- **F-012**: the listed requirements are built. Most are still marked partial, with the gap named, in `docs/acceptance/evidence/`.
- **F-029**: hashed UI assets are cached, the catalog can be compacted from Settings, and `policy_rules` has an index on its target.
- **New, found by CI on Linux**: blocking a file saved the block before it stopped running streams, so on a slow disk the file played on past the 64 KiB limit. The stream now stops first.
- **F-032**: a supplied password hash below 19456 KiB or 2 iterations is refused at startup.
- **F-002**: `docs/acceptance/evidence/` links requirements to tests, and the validator fails if a link breaks. `--release` fails until every mandatory requirement is met.
- **New, found by CI on Windows**: private storage failed to open from an elevated administrator account, because Windows gave new files to the Administrators group. New files are now owned by the user; the ownership check itself is unchanged.
