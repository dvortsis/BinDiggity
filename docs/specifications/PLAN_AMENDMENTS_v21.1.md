# Master plan amendments and current status (v21.1)

**Date:** 2026-12-22 | **Applies to:** [USENET_BROWSER_MASTER_PLAN_v21.md](USENET_BROWSER_MASTER_PLAN_v21.md) | **Source:** [comprehensive audit](../../audit-report/FINAL_AUDIT_REPORT.md) at commit `1744f77`

The v21 plan is kept byte-identical because `docs/requirements/registry.yaml` is bound to its SHA-256. This file is the place where the plan is corrected, where its real implementation status is recorded and where the remaining roadmap lives. Where this file and v21 differ, this file wins until a v22 plan folds the changes in. Finding IDs (`F-nnn`) refer to the audit report.

## 1. Status of the plan

v21's header says "not yet implemented or qualified". That is out of date in one direction, and the later "Qualified" and "Stages 1–4 Complete" labels are out of date in the other. The accurate statement is:

- **Implemented and exercised by automated tests:** private storage root, SQLite catalog and its migrations, provider CRUD and credential vault, TLS NNTP client, header crawl, yEnc reconstruction, grouping, query and browse (four content tabs, four projections), policies (hide, block, protect, purge), sandboxed thumbnails, Range delivery with revocation, managed downloads, NZB import and export, archive listing, Tier A and Tier B backup, authentication for loopback and Docker modes, hardened container.
- **Implemented as libraries but not connected to the running application:** the hybrid RocksDB cold store (§2), `retrieve_verified_range`, the endpoint circuit breaker, resource-profile limits and seven of the nine automation switches (§4).
- **Not implemented:** see §5.
- **Qualification:** no requirement has recorded per-requirement evidence. All 411 acceptance checks in `test_matrix.yaml` have `evidence_path: null` and 396 are `pending`; `validate_traceability.py` checks structure only (F-002). "Qualified" in `QUALIFICATION_REPORT.md` means "the phase gate suites passed and an independent review approved", not "each requirement was verified". Do not describe a requirement as verified until its matrix row carries an evidence path.

## 2. Hybrid cold store: decided by measurement (ADR-003)

SQLite stays the only authoritative catalog, and RocksDB holds a derived Message-ID index. At 10 million synthetic articles browse p95 is 117 ms and thread expansion 45 ms, against budgets of 250 ms and 300 ms (ADR-002). The hybrid store is not connected to the application. Its remaining advantage is disk space, about a third of SQLite's. Figures, limits and the conditions for reopening the decision are in [ADR-003](../decisions/ADR-003-sqlite-catalog-with-derived-rocksdb-index.md).

## 3. Corrections to the plan text

| Plan location | Correction |
|---|---|
| §3, §13.1, §17.1 (Tauri 2 / WebView2 shell, detached windows) | Not implemented. `crates/desktop` is a launcher; the UI opens in the user's browser. The WebView2 request-filter controls in §13.1 therefore do not exist. Stays planned. |
| §16.1 dependency inventory | See the amendments table in [ADR-001](../decisions/ADR-001-foundation-and-dependencies.md): custom NNTP client (not `nntp-rs`), RocksDB added, `tracing-subscriber` added, no Radix/TanStack/Playwright/axe-core. |
| §11.4, §11.8 (streamed, article-aware retrieval) | Retrieval is whole-file in memory with a 128 MiB ceiling (`MAX_IN_MEMORY_RETRIEVE_BYTES`). Larger files cannot be previewed or downloaded. Streamed retrieval to the staging file is roadmap item R4. Each segment's decoded size is now capped independently of what the article declares. |
| §10.2, §10.7 (resource coordinator, adaptive automation) | The job runner executes one job at a time. Profile limits and most automation switches are stored and displayed but have no effect (§4). |
| §13.1 line 719 (login rate limit), line 725 (session expiration) | Now implemented: 10 failed password logins per minute across all clients, then `429`; password sessions expire after 7 days idle or 30 days total, at most 32 kept. These values are provisional and fall under DEC-002. |
| §13.2 (credentials at rest) | Encrypted with DPAPI on Windows only. On Linux and Docker the vault is plaintext inside the owner-only root. An encrypted key file is roadmap item R6. |
| §17.2 (observability) | Before this audit no log subscriber was installed and every event was dropped. Structured logs now go to stderr (`BINDIGGITY_LOG`). Subjects, filenames, message-IDs and credentials must stay out of log fields (SEC-009). |
| §9.5 (pagination consistency) | File pages and threads continue from the last row shown, so a running crawl does not disturb them (F-004 resolved). A change of hide or block rules still returns to page 1. Pages of sets use an offset and still restart when the catalog changes. |
| §15.3 (restore) | Tier A restore is implemented. Tier B (full snapshot) restore is `bindiggity-app --restore-tier-b`, run while the application is stopped; there is no retention. A daily Tier A backup can be turned on; Tier B is manual. |
| §18 (verification) | CI ran on Windows only, so the Linux sandbox, container filesystem checks and all `cfg(unix)` code were never compiled or tested automatically; Linux `clippy -D warnings` was failing. CI now runs both platforms and builds the binaries the suites need. |

## 4. Controls that are shown but do nothing

Resolved (F-008): the resource profile's connection, batch and concurrent-download limits now apply without a restart, and these switches act:

- **Auto backup** writes one Tier A backup a day. Old backups are never deleted automatically.
- **Auto maintenance** checkpoints and optimizes the catalog once a day while no job is running.
- **Auto delete on block** deletes the downloaded copy when a file becomes blocked by a user action.
- **Auto extract** lists the contents of a downloaded archive. It never unpacks, because the plan rules out automatic extraction.
- **Optional automation** is the master switch for all automatic work.
- **Auto crawl** scans followed groups for new posts, every 5 to 60 minutes depending on how much is posted.
- **Auto prefetch** loads the next files of the current view, within the profile's prefetch limit, when nothing that was asked for is waiting.

No switch is marked "Not yet active" any more.

## 5. Mandatory requirements with no implementation

Sampled by the audit; the list is not exhaustive and each needs a build, defer or descope decision from the owner. None is recorded as deferred in the registry today.

| Requirement | Gap |
|---|---|
| PRD-003, PRD-004, MRC-003, MRC-020–023, AID-013–015, AID-018 | Built. Remaining gaps are listed in `docs/acceptance/evidence/browsing-and-media.yaml` |
| CFW-002, CFW-003, CFW-010, CFW-013, CFW-014, CFW-017 | Built. Remaining gaps are listed in `docs/acceptance/evidence/accounts-watches-and-presets.yaml` |
| DEP-016 | No SBOM or third-party notices |
| SEC (plan §17.3) | No release pipeline, signing or update mechanism |

## 6. Remaining roadmap

Ordered by dependency. "Done" items were completed with the audit.

**R0. Make the plan true (done).** This file, corrected AGENTS/ARCHITECTURE/SECURITY/ADR-001/DEVELOPMENT_RULES, a root README, an accurate checkpoint.

**R1. Operability and safety fixes (done).** Download crash recovery at startup, logging, NNTP session reuse, per-segment size cap, retry backoff, graceful shutdown re-queue, login throttling, session expiry, case-insensitive sender/subject/extension predicates, Linux CI, `--hash-password`, `--version`.

**R2. Owner decisions.** DEC-001 licence. DEC-002 defaults (now including session and throttle values). Build, defer or descope each row in §5. These gate everything below.

**R3. Correctness before scale.**
1. Subject parser: stop treating a `[n/m]` file index as a yEnc part marker (F-006). Needs independently written fixtures.
2. Done, except for pages of sets: keyset browse cursors so paging survives a running crawl (F-004).
3. Lenient overview rows: tolerate empty or non-numeric `Bytes`/`Lines` (F-013). Confirm against a real provider first.
4. Done: Tier B restore command with round-trip and rejection tests (F-015).

**R4. Retrieval.** Stream segments to the staging file instead of memory, removing the 128 MiB ceiling; bounded parallel segment fetch; cache or stream files between 64 and 128 MiB instead of re-downloading per Range request.

**R5. Concurrency.** Done: HTTP handlers run off the async runtime and pure reads use the reader pool. Run crawl and download jobs concurrently under the resource profile, which also makes §4's limits real. Add a persisted `not_before` time for job retries.

**R6. Release readiness.** Advisory scanning in CI (`cargo deny check advisories`), digest-pinned base images, SBOM and notices, image publishing under an owned namespace (the Unraid template currently points at `ghcr.io/bindiggity/bindiggity`, which this project does not demonstrably own), encrypted credential vault on Linux, upgrade and rollback procedure with a pre-migration backup, Argon2 parameter floor, removal of self-test operations from the production worker.

**R7. Evidence.** Back-fill `evidence_path` for each requirement as it is verified and make `validate_traceability.py` fail when a requirement marked verified has none. Real browser accessibility run (Playwright + axe-core). The externally blocked items in `blockers.json` (real provider, endurance hardware, signing keys, human usability cohort) stay as they are.

## 7. Release gate

Not ready for release. Blocking: R2 decisions, R3 item 1, R4 ceiling removal or an explicit documented limit accepted by the owner, R6 licence and image namespace, and R7 evidence for whatever scope the release claims.
