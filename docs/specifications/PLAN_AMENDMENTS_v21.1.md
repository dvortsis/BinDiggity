# Master plan amendments and current status (v21.1)

**Date:** 2026-12-22 | **Applies to:** [USENET_BROWSER_MASTER_PLAN_v21.md](USENET_BROWSER_MASTER_PLAN_v21.md) | **Source:** [comprehensive audit](../../audit-report/FINAL_AUDIT_REPORT.md) at commit `1744f77`

The v21 plan is kept byte-identical because `docs/requirements/registry.yaml` is bound to its SHA-256. This file is the place where the plan is corrected, where its real implementation status is recorded and where the remaining roadmap lives. Where this file and v21 differ, this file wins until a v22 plan folds the changes in. Finding IDs (`F-nnn`) refer to the audit report.

## 1. Status of the plan

v21's header says "not yet implemented or qualified". That is out of date in one direction, and the later "Qualified" and "Stages 1–4 Complete" labels are out of date in the other. The accurate statement is:

- **Implemented and exercised by automated tests:** private storage root, SQLite catalog and migrations 1–9, provider CRUD and credential vault, TLS NNTP client, header crawl, yEnc reconstruction, grouping, query and browse (four content tabs, four projections), policies (hide, block, protect, purge), sandboxed thumbnails, Range delivery with revocation, managed downloads, NZB import and export, archive listing, Tier A and Tier B backup, authentication for loopback and Docker modes, hardened container.
- **Implemented as libraries but not connected to the running application:** the hybrid RocksDB cold store (§2), `retrieve_verified_range`, the endpoint circuit breaker, resource-profile limits and seven of the nine automation switches (§4).
- **Not implemented:** see §5.
- **Qualification:** no requirement has recorded per-requirement evidence. All 411 acceptance checks in `test_matrix.yaml` have `evidence_path: null` and 396 are `pending`; `validate_traceability.py` checks structure only (F-002). "Qualified" in `QUALIFICATION_REPORT.md` means "the phase gate suites passed and an independent review approved", not "each requirement was verified". Do not describe a requirement as verified until its matrix row carries an evidence path.

## 2. Hybrid cold store: decision required (ADR-003)

The "unlimited articles" work added about 10k lines and a static RocksDB build (`crates/cold-store`, `catalog/hybrid_*`). The shipped binary validates `BINDIGGITY_COLD_ROOT` and then opens the SQLite-only catalog. v21 never mentions RocksDB and no requirement or ADR covers it (F-003).

The project's own 1M-article benchmark shows why it matters: on the live SQLite path browse p95 is 737 ms and thread expansion 1,435 ms, against budgets of 250 ms and 300 ms (ADR-002). The hybrid path measured about 2 ms but only inside a benchmark harness.

The owner must choose one before further storage work:

| Option | Consequence |
|---|---|
| **A. Commit to the cutover** | Rewrite the SQL read paths that join article-level tables, wire `HybridCoordinator` into crawl and browse, connect matched backup, re-run the 1M benchmark through the HTTP API. Large. Unblocks the scale claims. |
| **B. Park it behind a default-off cargo feature** (recommended until A is scheduled) | Shipped binary drops RocksDB, builds in a fraction of the time, and the documented ceiling becomes "about 100k files per browse population". Remove `BINDIGGITY_COLD_ROOT` from templates. Small. |
| C. Leave as is | Every build and image carries an unused database engine, and templates expose a setting that does nothing. Not recommended. |

Until then: the milestone is "hybrid store built and benchmarked; runtime cutover not started", and work on query performance (F-005) or stored yEnc ranges should wait, because both have hybrid-side equivalents and would be done twice.

## 3. Corrections to the plan text

| Plan location | Correction |
|---|---|
| §3, §13.1, §17.1 (Tauri 2 / WebView2 shell, detached windows) | Not implemented. `crates/desktop` is a launcher; the UI opens in the user's browser. The WebView2 request-filter controls in §13.1 therefore do not exist. Stays planned. |
| §16.1 dependency inventory | See the amendments table in [ADR-001](../decisions/ADR-001-foundation-and-dependencies.md): custom NNTP client (not `nntp-rs`), RocksDB added, `tracing-subscriber` added, no Radix/TanStack/Playwright/axe-core. |
| §11.4, §11.8 (streamed, article-aware retrieval) | Implemented (F-001). Segments stream to the staging file with parallel pipelined fetches; there is no file-size ceiling beyond free disk space. An interrupted download keeps its verified parts (migration 12), re-checks them on resume and fetches only what is missing. Range requests on files that are not downloaded fetch only the articles they touch. A 2 GiB synthetic file downloads with 99 MiB peak memory (`crates/engine/tests/large_download_memory.rs`). |
| §11.8 CFW-006, §16.1 (PAR2 repair) | Adopted with `rust-par2`, on explicit request only. The application verifies blocks, fetches the smallest sufficient recovery volumes and publishes only a file whose checksum matches the recovery set. A damaged finished copy is never changed; the repaired file is saved next to it as `name.repaired.ext`. |
| §7 (NZB interchange) | Documents up to 192 MiB, 100,000 files and 2,000,000 segments. Bare ampersands and non-UTF-8 encodings are accepted; DTDs and external entities are never resolved. An incomplete export needs an explicit choice. |
| §11, §18 (SABnzbd/NZBGet handoff, CFW-021) | Conditional and not built. NZB export is the fallback. |
| §10.2, §10.7 (resource coordinator, adaptive automation) | The job runner executes one job at a time. Profile limits and most automation switches are stored and displayed but have no effect (§4). |
| §13.1 line 719 (login rate limit), line 725 (session expiration) | Now implemented: 10 failed password logins per minute across all clients, then `429`; password sessions expire after 7 days idle or 30 days total, at most 32 kept. These values are provisional and fall under DEC-002. |
| §13.2 (credentials at rest) | Encrypted with DPAPI on Windows only. On Linux and Docker the vault is plaintext inside the owner-only root. An encrypted key file is roadmap item R6. |
| §17.2 (observability) | Before this audit no log subscriber was installed and every event was dropped. Structured logs now go to stderr (`BINDIGGITY_LOG`). Subjects, filenames, message-IDs and credentials must stay out of log fields (SEC-009). |
| §9.5 (pagination consistency) | Browse cursors are offset-based and are rejected when the catalog revision changes. While a crawl is committing, paging past page 1 keeps resetting to page 1 (F-004). Keyset cursors are roadmap item R3. |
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

**R2. Owner decisions.** DEC-001 licence. DEC-002 defaults (now including session and throttle values). ADR-003 hybrid store (§2). Build, defer or descope each row in §5. These gate everything below.

**R3. Correctness before scale.**
1. Subject parser: stop treating a `[n/m]` file index as a yEnc part marker (F-006). Needs independently written fixtures.
2. Keyset browse cursors so paging survives a running crawl (F-004).
3. Lenient overview rows: tolerate empty or non-numeric `Bytes`/`Lines` (F-013). Confirm against a real provider first.
4. Done: Tier B restore command with round-trip and rejection tests (F-015).

**R4. Retrieval (done).** Streamed staging, parallel segment fetch, resume, ranged reads of large files, PAR2 repair and large NZB documents; see §3.

**R5. Concurrency.** Move synchronous SQLite and filesystem work in HTTP handlers onto `spawn_blocking`; stop pure reads taking the writer mutex; run crawl and download jobs concurrently under the resource profile, which also makes §4's limits real. Add a persisted `not_before` time for job retries.

**R6. Release readiness.** Advisory scanning in CI (`cargo deny check advisories`), digest-pinned base images, SBOM and notices, image publishing under an owned namespace (the Unraid template currently points at `ghcr.io/bindiggity/bindiggity`, which this project does not demonstrably own), encrypted credential vault on Linux, upgrade and rollback procedure with a pre-migration backup, Argon2 parameter floor, removal of self-test operations from the production worker.

**R7. Evidence.** Back-fill `evidence_path` for each requirement as it is verified and make `validate_traceability.py` fail when a requirement marked verified has none. Real browser accessibility run (Playwright + axe-core). The externally blocked items in `blockers.json` (real provider, endurance hardware, signing keys, human usability cohort) stay as they are.

## 7. Release gate

Not ready for release. Blocking: R2 decisions, R3 items 1–2, R6 licence and image namespace, and R7 evidence for whatever scope the release claims.
