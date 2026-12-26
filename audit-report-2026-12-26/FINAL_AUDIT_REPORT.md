# Final audit report

## Audit summary
- Scope: full
- Selected IDs: 01-58
- Coverage: partial
- Release assessment: not_ready
- Review independence: limited
- Validation limits: Structural checks only. These do not certify factual accuracy, investigation depth, reviewer independence, release readiness, or spreadsheet safety; Rust workspace tests were blocked by Windows host paging/PDB limits, frontend Vitest had 72 failures on Node v26.15.1, and local cargo-deny plus external/runtime environments were unavailable.
- Code changes: none

## Executive summary

BinDiggity is a private, single-user Usenet binaries browser (Rust workspace, Axum HTTP/SSE/Range server, SQLite authoritative catalog with a derived RocksDB `message-index`, OS-sandboxed media/FFmpeg workers, React/TypeScript/Vite UI, Windows `wry`/`tao`/WebView2 shell, and Docker/Unraid/Linux/Windows packaging). At commit `3e36ea4` (2026-12-26, 1,032 files changed since the 2026-12-22 audit at `1744f77`), the application is **in active pre-release development**. Release readiness is **`not_ready`**.

Foundations improved substantially since December 22: ADR-003 keeps SQLite authoritative with a derived RocksDB `message-index`; streamed resumable downloads, PAR2 repair, background WAL checkpointing, reader pooling, Argon2id parameter floors, login throttling, session expiry, optional Linux ChaCha20-Poly1305 vault encryption, SHA-pinned CI actions, digest-pinned Docker bases, and SBOM/notice generation are implemented. No `P0` catastrophic defect was confirmed on available evidence.

This full 58-area audit — extended with four targeted Claude Code Opus 5.6 blind-spot deep-dives and peer Disproof Gate cross-checks — recorded **85 unique reconciled findings**: **0 P0, 17 P1, 36 P2, 26 P3, and 6 P4** (**64 mandatory** release-path findings and **21 planned** non-blocking optimizations/enhancements). The initial Codex Wave 1–5 baseline recorded 49 findings (`F-001`–`F-049`); the deep-dive addendum added 36 unique findings (`F-050`–`F-085`, merging `A-F-021` + `B-F-025` into `F-058`).

### Top risks by pillar

- **Stability & data integrity (P1):** Interrupted Tier B restore removes live WAL/SHM sidecars before database rename (`F-001`), Tier B restore can reuse a divergent-lineage `message-index` (`F-002`), trigger-bypass `GROUPS_OF_SEGMENT` writes candidate metadata instead of destination `files` metadata (`F-003`), multibyte whitespace panics `find_part_marker` (`F-004`), resumed/legacy/concurrent downloads bypass the 256 MiB free-space reserve (`F-010`), and Windows NSIS/Linux installer cleanup can recursively delete custom data roots inside program-owned trees (`F-016`).
- **Performance & scalability (P1):** Aggregate query admission spawns native OS threads before the 2/3-slot gate and retains individually oversized newest cache entries (`F-005`), high-cardinality tallies silently drop singleton buckets above 1M keys while reporting exactness (`F-006`), cached thread branch pagination crosses reordered snapshots on cache eviction (`F-007`), large NZB import/export buffers full documents without aggregate byte admission (`F-008`), and PAR2 dense-matrix solving allocates ~2 GiB matrix + ~4 GiB `rust-par2` inversion workspace outside the stripe budget (`F-009`).
- **Security, privacy & consent (P1/P2):** Unchecked disk-deletion option in category blocking still triggers `auto_delete_on_block` (`F-012`), `eligible_members` omits predicate visibility rules and scoped exceptions (`F-013`), NZB export lacks final session/policy revalidation and saves password-bearing XML before disclosure (`F-014`), personal blocking races with final download/PAR2 publication (`F-015`), Windows exFAT exception exposes shell nonce and WebView2 profile (`F-038`), default Linux templates leave provider vault plaintext and Unraid passes admin hash via env (`F-039`), global login throttling allows remote admin lockout (`F-040`), `file_opener.rs` releases the validated handle before `ShellExecute` (`F-042`), and error paths log managed paths/filenames while log rotation loses byte accounting (`F-045`, promoted P3/planned → P2/before_release).
- **Qualification & release governance (P1):** Baseline verification is blocked by Windows paging-file exhaustion (`os error 1455`) and MSVC `LNK1140` PDB limits plus 72/545 frontend Vitest failures (`F-011`); `release.yml` publishes images without requiring full CI or `validate_traceability.py --release` (`F-017`); 303 of 396 mandatory requirements lack recorded evidence and **8 of 32 declared `met` claims** warrant reopening to `partial` (adjusted view: `24 met / 69 partial / 303 none`), while `CFW-006` (PAR2) is shipped yet marked `par2_repair_shipped: false`.

### Key decision

**Hold public release (`not_ready`).** Retain ADR-003 (SQLite-authoritative catalog + derived RocksDB `message-index`) provisionally rather than reopening the two-authority hybrid store, and prioritize restoring runnable baseline verification, closing the immediate safety/consent/durability P1s, bounding resource admission, and reconciling acceptance evidence.

## Scope and baseline

- **Repository / branch / baseline:** `dvortsis/BinDiggity`, branch `main`, HEAD `3e36ea499d30600b1af85a6b314b1fdb1e3bb08e` (fast-forwarded from `90d4f29` before auditing; 1,032 files changed vs prior 2026-12-22 audit baseline `1744f77`).
- **Pre-existing dirty state:** Untracked `debug.log` and `frontend/debug.log` only; untouched throughout and excluded from staging.
- **Scope:** Full 58-area audit (`01`–`58`), read-only inspection with **zero application, configuration, dependency, test, or doc edits**.
- **Output destination:** New directory `audit-report-2026-12-26/` (prior `audit-report/` preserved untouched as historical reference).
- **Environment:** Windows 11 x86-64, Rust `1.99.1`, Node `v26.15.1`, Python `3.15.3`.
- **Orchestration & model accounts:** Lead auditor Parent (Gemini Neon High) orchestrated four headless read-only Codex specialists (`A`, `B`, `C`, `D`, `--mode readonly --effort high`) across Waves 1–5 (`dvortsis` primary profile, one authorized switch to a single authorized secondary Codex profile for Phase 3–4, restored to `dvortsis` for Phase 5 Area `58`). After `dvortsis` exhausted its window again during the follow-up deep-dive phase, per explicit user direction ("Finish remaining work with Claude Code"), four targeted blind-spot deep-dives and four peer Disproof Gate cross-checks were completed via headless read-only Claude Code (`claude-opus-5-6`, `--effort high`). Zero nested delegation occurred.
- **Exclusions & unavailable checks:** No live NNTP provider access, no Linux `cfg(unix)` / Landlock / seccomp execution, no physical exFAT volume or power-loss fault injection, no local `cargo-deny`, no live browser/Playwright/axe-core/screen-reader session, no live Unraid server, no remote GitHub branch-protection or PR approval history, no GHCR registry ownership/digest check, no Authenticode signing keys, no final packaged binary legal review, no production utilization telemetry, and no live competitive market research (`E-050`, `E-051`, `E-052`).

## Current-state assessment

### Observed runtime topology (`E-008`, `E-040`, `E-042`, `E-043`)

- **Launchers:** `bindiggity-app` (console, Docker, Linux service, browser) and `BinDiggity.exe` (Windows `wry`/`tao`/WebView2 shell sharing the same loopback HTTP server).
- **API & auth layer:** Axum server (`crates/server`) with `Host`/`Origin`/CSRF checks, 128-permit blocking-handler admission (`off_runtime`), Argon2id password verifier floor (19,456 KiB / 2 iters), 10/60s global login failure throttle, 7-day idle / 30-day max Docker sessions (cap 32), loopback single-use bootstrap nonce, `__Host-bindiggity_session` (Docker) / `bindiggity_session` (loopback), SSE event bus, and RFC 9110 Range delivery.
- **Data tier:** Single SQLite database (`catalog/catalog.db`, WAL, `synchronous=FULL`, `foreign_keys=ON`, `trusted_schema=OFF`, migrations `0001`–`0009` and `0012`–`0018`, max schema 18) with pooled readers, ordered writer mutex (`lock_after_others`), background `PASSIVE` WAL checkpoint thread, and manual `VACUUM INTO` compaction. A **derived RocksDB `message-index`** (`catalog/message-index`) IS active in production crawl/NZB paths for Message-ID lookup (rebuilt when owner mismatch or high-water > sequence). The separate two-authority hybrid RocksDB cold store (`HybridCoordinator`, `catalog/hybrid_*`) remains compiled as a library/benchmark only per ADR-003.
- **Network & jobs:** Decoupled header crawl pipeline (1–16 fetch workers per crawl, 256-row parse chunks, ordered writer batches up to 25k rows), 1–20 concurrent groups, TLS 1.2/1.3 cert/hostname verification, lenient overview parsing, streamed resumable downloads, PAR2 repair (`rust-par2`), NZB import/export (192 MiB / 100k files / 2M segs), header-only archive listing (7z container entry only), retention pruning, and Tier A/B backups.
- **Untrusted media boundary:** Separate `bindiggity-media-worker` and typed `video-job` FFmpeg execution under OS confinement (Linux `Landlock` + arch-checked `seccomp-bpf` + `RLIMIT_*` + `PR_SET_PDEATHSIG` via persistent `worker-spawner`; Windows `CREATE_SUSPENDED` + capability-free `AppContainer` + `JobObject` + 5-var env + handle allowlist).

### Component maturity

- **Sound & substantially matured:** Auth/CSRF/Argon2id/cookie controls, TLS verification, OS media sandboxes, checked yEnc decoding, SQLite durability settings, decoupled crawl pipeline, manual compaction, independent query oracle and NNTP simulator, and SHA/digest-pinned CI/Docker bases.
- **Implemented with material defects/risks:** Tier B restore swap & `message-index` identity, `GROUPS_OF_SEGMENT` fast-path projection, subject parser UTF-8 boundary, aggregate admission & tally completeness, thread branch continuation, NZB buffering & export auth/disclosure, PAR2 matrix admission, resumed download free-space reserve, category block deletion consent, `eligible_members` policy parity, block vs publish ordering, installer overlap guards, and `release.yml` gate enforcement.
- **Unverified / externally gated:** Full Rust test suite on Windows host, Linux runtime suites, 72 failing frontend tests on Node 26, 303/396 mandatory requirement evidence entries, live provider tuning/soak, 1B-article storage endurance, WebView2 network trace, physical exFAT, signing, GHCR publishing, and artifact-level license review.

### Delta vs 2026-12-22 audit (`1744f77`, `E-047`)

- **Substantially addressed since `1744f77`:** `F-001` (streamed downloads), `F-003` (ADR-003 topology + active `message-index`), `F-006` (prefix `[n/m]` separation), `F-009` (startup intent recovery wired), `F-010` (tracing + rotation installed), `F-013` (lenient `Bytes`/`Lines`), `F-014` (throttle/expiry/cap), `F-015` (Tier B restore CLI), `F-016` (session reuse/decode caps/retries), `F-017` (shutdown requeue), `F-018` (Linux+Windows CI matrix), `F-019` (SHA/digest pins + cargo-deny in CI), `F-020` (GPL-3.0-or-later + SBOM), `F-021` (matching GHCR image name), `F-022` (env validation/precedence), `F-024` (shared filter normalization), `F-026` (0 npm advisories), `F-027` (RFC 2047/XML entities/Range/SSE keepalive), `F-029` (compaction/policy target index/immutable assets), `F-030` (explicit x86-64 support matrix), `F-032` (Argon2id floor).
- **Partially addressed / reopened:** `F-002` (evidence infra exists; 303 mandatory reqs still `none` and 8 `met` reopened), `F-004` (file keysets fixed; branch offset fallback remains `F-007`), `F-005` (shared aggregation added; admission/1M tally remain `F-005`/`F-006`), `F-007` (readers/offload/checkpoints added; checkpoint race & Range auth remain `F-023`/`F-029`), `F-008` (all 11 switches wired; `auto_delete_on_block` consent bug `F-012`), `F-011` (optional Linux vault key file added; default remains plaintext `F-039`), `F-012` (most features built; gaps/flags drift `F-037`), `F-023` (docs drifted again `F-037`), `F-025` (styles improved; rendered a11y unverified `F-049`), `F-028` (`legacy.rs` confirmed active; `api.rs`/`repository.rs` still large).

## Audit coverage summary

All **58 of 58** catalog areas (`01`–`58`) are assigned, applicable, and reconciled against the Phase 0 Pre-Review Substantive Obligation Map in [AUDIT_COVERAGE.csv](AUDIT_COVERAGE.csv).

- **Counts by disposition:** `36 reviewed_findings`, `22 partial`, `0 reviewed_clear`, `0 blocked`, `0 not_applicable`.
- **Counts by maturity:** `32 mixed`, `21 partial`, `2 implemented_unverified`, `2 blocked`, `1 unknown`.
- **Aggregate Coverage:** `partial` (22 areas carry explicit `E5` unavailable checks or bounded static/runtime verification limits).
- **Ownership:** Specialist A (15 areas: `01,02,03,11,12,13,14,15,16,17,43,50,51,56,58`), Specialist B (18 areas: `04,05,06,08,09,21,27,28,30,42,45,46,47,49,52,53,54,57`), Specialist C (14 areas: `10,18,19,20,22,23,24,25,26,35,40,41,48,55`), Specialist D (11 areas: `07,29,31,32,33,34,36,37,38,39,44`).
- **Obligation map delta:** All 58 Phase 0 obligations were carried forward; Phase 3 added Area `42` (consolidation) and Area `43` (family-by-family traceability + `CFW-006` flag mismatch + 8 reopened `met` claims); Phase 4 promoted `F-045` (`P3`/`planned` → `P2`/`before_release`), refined `F-002` requirement mapping, strengthened `F-009` (+4 GiB `rust-par2` inversion workspace), and narrowed `F-004`, `F-005`, `F-007`, `F-008`, `F-011`, `F-027`, `F-029`, `F-040`, `F-041`, `F-044`, and `F-045`. No obligation was retrospectively removed.

## Consolidated findings

Full structured records, requirement links, evidence IDs, and acceptance criteria live in [FINDINGS.csv](FINDINGS.csv). Totals: **0 P0, 17 P1, 36 P2, 26 P3, 6 P4** (**85 unique findings**; **64 mandatory**, **21 planned**).

### P1 — High (17 findings)

| ID | Primary | Type | Disposition | Summary |
|---|---|---|---|---|
| `F-001` | 26 | defect | fix_now | Interrupted Tier B restore removes live WAL/SHM before database rename (`lifecycle.rs:692-732`); no startup recovery for `replaced-catalog-*`. |
| `F-002` | 06 | defect | before_dependency | Tier B restore does not rotate `message_index_owner`, allowing divergent same-lineage histories to reuse stale `message-index` (`message_index.rs:105-120`). |
| `F-003` | 06 | defect | before_dependency | Trigger-bypass `GROUPS_OF_SEGMENT` inserts incoming candidate `kind`/`post_date_utc` instead of destination `files` row (`crawl_ingest.rs:43-64,505-516`). |
| `F-004` | 27 | defect | fix_now | `find_part_marker` increments UTF-8 byte offset by 1 after `rfind(char::is_whitespace)` (`crawl.rs:279`); panics on multibyte whitespace (task-isolated in principal callers). |
| `F-005` | 19 | design_risk | before_dependency | `aggregate.rs:395-408` spawns native OS threads pre-admission; 64-entry / 256 MiB soft cache limits allow oversized newest entry and unbudgeted working memory. |
| `F-006` | 09 | defect | before_release | `grouped.rs:582-584` drops all singleton buckets above 1M keys (`MAX_DISTINCT`) without signaling incomplete results. |
| `F-007` | 21 | defect | before_release | Cached thread branch pagination applies old offset to a newer list if original snapshot was evicted (`threaded.rs:641-657`). |
| `F-008` | 22 | design_risk | before_release | NZB import/export buffers full documents (192/193 MiB) under the 128-handler semaphore with no aggregate byte budget (theoretical ~24 GiB arithmetic bound). |
| `F-009` | 08 | design_risk | before_release | PAR2 `choose_rows` allocates dense matrix (~2 GiB max) plus ~4 GiB `rust-par2` inversion workspace at 32,768 missing blocks before stripe budget (`solve.rs:84-109`). |
| `F-010` | 23 | defect | fix_now | `Sink::store` checks `free_limit` only when `state.size` is `None`; resumed stages, legacy appends, and concurrent transfers bypass the 256 MiB reserve (`assemble.rs:82-104`). |
| `F-011` | 40 | blocker | fix_now | Baseline qualification blocked: Windows error 1455/`LNK1140` on `cargo test`, 72/545 Vitest failures (Node 26 `localStorage`), and 303/396 mandatory reqs lacking evidence. |
| `F-012` | 16 | defect | fix_now | Unchecked disk-deletion checkbox in `CategoryDialogs.tsx:114` omits `delete_local_copies`, triggering `cleanup.finish` (`api.rs:2826-2834`) when `auto_delete_on_block` is on. |
| `F-013` | 13 | security_privacy_risk | fix_now | `eligible_members` (`read.rs:475-504`) filters only direct file/membership/set rules, omitting predicate rules and scoped exceptions. |
| `F-014` | 16 | security_privacy_risk | fix_now | `export_nzb` (`api.rs:3131-3142`) lacks final session/policy revalidation before returning XML; UI auto-saves password-bearing XML before disclosing inclusion. |
| `F-015` | 24 | security_privacy_risk | fix_now | `block_file_handler`/`BlockCleanup` snapshot copies before persistence without sharing download/PAR2 transition locks; final publish lacks lock-fenced recheck (`automation.rs:212-258`). |
| `F-016` | 34 | defect | fix_now | Windows NSIS (`ui/`, `third-party/`) and Linux (`install.sh`, `bindiggity`) recursive cleanup lacks disjointness check against custom data roots (`bootstrap.rs:236-282`). |
| `F-017` | 31 | validation_gap | before_release | `release.yml` publishes GHCR image before draft release without requiring exact-commit CI or `validate_traceability.py --release` (which also ignores enabled conditionals). |

### P2 — Medium (28 findings)

- **Protocols & NZB:** `F-018` (quadratic bare-`&` lookahead), `F-019` (NZB export lacks import byte/segment cap parity).
- **Performance & scalability (planned optimizations):** `F-020` (crawl family matching / `Vec::insert(0)` and regrouping amplification, `planned`), `F-021` (grouped-list linear `.position()`, `planned`), `F-031` (SSE lazy Vec pruning & no connection cap, `planned`).
- **Config, catalog & recovery:** `F-022` (Tier A restore bypasses typed settings validation), `F-023` (WAL checkpoint double-clear teardown race), `F-024` (SQLite VFS `ContainedFile` `Vec<u8>` alignment guarantee), `F-025` (`group_removal::resume` clears marker on any `group_epochs` error), `F-026` (`reconcile_intents` aborts loop on single unexpected error).
- **Media, concurrency & jobs:** `F-027` (still/prefetch byte overshoot before validation), `F-028` (cancelled still future drops semaphore permit while `spawn_blocking` continues), `F-029` (production Range/playback bypass 250 ms timed authorizer; delayed thumbnail lacks final session check), `F-030` (`JobStore::list` materializes full history on active/shutdown paths).
- **UX, consistency & docs:** `F-032` (group-removal checkbox conflates local copies with explicit protection & misreports unlink failure), `F-033` (threaded off-top refresh retains stale leaf list while displaying fresh count), `F-034` (unbounded `"soon"`/pending loops & missing `file_blocked` SSE handler), `F-035` (`SameSource` uses first-article/any-overlap proxy), `F-036` (saved searches omit phrase/branch/group refinements), `F-037` (amendments/DATA_MODEL/SECURITY_MODEL/DEPLOYMENT/README & PAR2 flag drift from runtime).
- **Security, operations, supply chain & privacy:** `F-038` (Windows exFAT exception covers shell nonce and WebView2 profile), `F-039` (default Linux templates leave vault plaintext & Unraid passes admin hash via env), `F-040` (global login throttle DoS; existing sessions stay usable), `F-041` (20s container stop grace vs ~30s sequential shutdown + 503 migration healthcheck), `F-042` (`file_opener.rs` handle-release-before-`ShellExecute` TOCTOU), `F-043` (floating apt/MSYS2 inputs, FFmpeg cache key, Caddy tag), `F-044` (artifact-level licensing/static-link SBOM/source review), `F-045` (managed paths/filenames in diagnostic logs + log rotation byte-accounting bug; **promoted from P3/planned → P2/before_release in Phase 4**).

### P3 — Low (4 findings)

- `F-046` (`before_dependency`): Frozen `crates/contracts/src/query.rs` additive changes (+62 lines, `Matches`) lack recorded approval reference and round-trip compatibility fixtures.
- `F-047` (`planned`): NZB import falls back to Windows-1252 for all non-UTF-8 input without honoring declared non-Western encodings.
- `F-048` (`before_release`): React duplicate-key warnings (`301`, `302`) in `App.test.tsx` (plausible `RulesReviewView` + reused fixture attribution `E4`).
- `F-049` (`before_release`): Live browser/WebView2 WCAG 2.2 AA accessibility and centralized deterministic `localStorage` test setup unverified.

### P4 — Informational / low-likelihood hardening (6 findings, deep-dive addendum)

- `F-069` (`planned`): Aggregate waiter can decrement replacement run's `waiters` counter and wrap in release (panic in debug).
- `F-073` (`planned`): Crash-leftover plaintext `runtime/.providers-*.tmp` vault temp files survive enabling encryption.
- `F-075` (`planned`): Confined Windows workers share one persistent writable AppContainer profile folder (`BinDiggity.MediaWorker`, live ACL verified `E1`).
- `F-076` (`planned`): `BinDiggity.exe` second start fails silently after 5s to stderr; `--quit` can return 0 early when process handle cannot be opened.
- `F-079` (`planned`): Idle detached viewer does not notice a permanently closed event stream after HTTP 401/outage (adjusted P3→P4, `resync_required` dropped per `D→A`).
- `F-085` (`planned`): Prefetch scope outlives its viewer and ignores its `generation` field.

### Deep-dive blind-spot findings (`F-050`–`F-085`, Claude Code Opus 5.6 addendum)

Four targeted read-only deep-dives (`A`–`D`) plus four peer Disproof Gate cross-checks (`A→B`, `B→C`, `C→D`, `D→A`) added **36 unique findings** (0 P0, 0 P1, 8 P2, 22 P3, 6 P4; 19 mandatory, 17 planned; `A-F-021` + `B-F-025` merged into `F-058`). Full specialist narratives are in [specialists/deep-dive-A.md](specialists/deep-dive-A.md), [specialists/deep-dive-B.md](specialists/deep-dive-B.md), [specialists/deep-dive-C.md](specialists/deep-dive-C.md), and [specialists/deep-dive-D.md](specialists/deep-dive-D.md).

| ID | Sev. | Disposition | Source | Summary |
|---|---|---|---|---|
| `F-050` | P2 | fix_now | `B-F-017` | Crafted RAR5 header chain causes infinite loop in `inspect_rar5` (~60–197 B; pins blocking-pool thread; adjusted P1→P2 per `A→B`). |
| `F-051` | P2 | before_release | `B-F-018` | ~488+ enabled predicate rules exceed SQLite's 1,000 expression depth (`tests.join(" OR ")`), breaking all file lists. |
| `F-052` | P3 | before_release | `B-F-019` | Archive passwords outlive files under `WithoutTriggers` removal/retention; rejoin drops password link (P2→P3 per `A→B`). |
| `F-053` | P2 | before_release | `B-F-020` | Manual prune (`PRUNE_RANGES_SQL`) marks `partial`/`unresolved` ranges as `pruned`, suppressing retry/recrawl. |
| `F-054` | P2 | before_release | `B-F-021` | Runtime RocksDB `message-index` corruption (`state()`/`find()`/`add()`) blocks ingestion instead of triggering rebuild. |
| `F-055` | P2 | before_release | `B-F-022` | Manual prune holds writer lock for preview and runs full FTS rebuild after any deletion `> 0` (narrowed per `A→B`). |
| `F-056` | P3 | planned | `B-F-023` | `message-index` catch-up runs 50k batches inside caller's `IMMEDIATE` write tx without yield/progress/cancel. |
| `F-057` | P3 | before_release | `B-F-024` | Newsgroup-scoped watches leave `honor=false`, missing NZB-only files. |
| `F-058` | P3 | before_release | `B-F-025`+`A-F-021` | Manual prune leaves `source_observation`/`membership` rules & exceptions while `location_id` lacks a monotonic floor. |
| `F-059` | P3 | planned | `B-F-026` | Posted-size cache can retain a stale size when `segment_id` is reused before next list request. |
| `F-060` | P3 | planned | `B-F-027` | `scope_new_count` (no `created_revision` index) and `provider_contribution_stats` scan whole tables. |
| `F-061` | P2 | before_release | `C-F-016` | Deleting copies BLAKE3-hashes all copies while holding global locks (twice on Unix; stalls running downloads). |
| `F-062` | P3 | before_release | `C-F-017` | Job whose end-state write fails twice stays `running`, blocking maintenance/backups until cleared (P2→P3 per `B→C`). |
| `F-063` | P3 | before_release | `C-F-018` | Catalog `finish` failure turns finished file into false `ExternalFileConflict` on same-session retry (P2→P3 per `B→C`). |
| `F-064` | P3 | planned | `C-F-019` | Crawl can delete its own expired leases (>600s without renewal + claim before commit) and fail permanently. |
| `F-065` | P3 | planned | `C-F-020` | `publish_stage` discards `partial` resume record on transient `staging` failures (`?` can mask original error). |
| `F-066` | P3 | planned | `C-F-021` | Long-lived background loops (`scheduler`, `prefetch`, `watch_connections`, full backup) are unsupervised. |
| `F-067` | P3 | planned | `C-F-022` | Console/Docker shutdown has unbounded waits before (`requeue_for_shutdown`) and after runtime-drop timeouts. |
| `F-068` | P3 | planned | `C-F-023` | Compaction `hold` can miss an in-progress claim or just-claimed grouping job. |
| `F-069` | P4 | planned | `C-F-024` | Aggregate waiter can decrement replacement run's counter and wrap in release (panic in debug). |
| `F-070` | P2 | before_release | `D-F-015` | Slow unauthenticated bodies on 13 older JSON routes exhaust 128 `HANDLERS` permits (no body timeout; Caddy/Unraid exposed). |
| `F-071` | P3 | fix_now | `D-F-016` | `GET /files/{id}/sets` omits predicate/source rules and exceptions (sibling of `F-013`; title/count/position only). |
| `F-072` | P3 | before_release | `D-F-017` | Linux FFmpeg `TOOL` seccomp allows `SYS_prlimit64` without `arg0==0` (same-UID DoS; not a sandbox escape). |
| `F-073` | P4 | planned | `D-F-018` | Crash-leftover plaintext `runtime/.providers-*.tmp` vault temp files survive enabling encryption. |
| `F-074` | P3 | planned | `D-F-019` | Loopback `bindiggity_session` shared across `127.0.0.1` ports in browser mode (incl. native Linux; excl. WebView2). |
| `F-075` | P4 | planned | `D-F-020` | Windows workers share one persistent writable AppContainer profile folder (live ACL verified `E1`). |
| `F-076` | P4 | planned | `D-F-021` | `BinDiggity.exe` second start fails silently after 5s to stderr; `--quit` can return 0 early. |
| `F-077` | P3 | before_release | `A-F-013` | Automatic downloads discard name+extension to `file_{id}.bin` instead of calling `safe_name` (P2→P3 per `D→A`). |
| `F-078` | P2 | before_release | `A-F-014` | `add_exception` accepts ineffective rule/exception pairs and unverified targets (`auto_delete_on_block` risk). |
| `F-079` | P4 | planned | `A-F-015` | Idle detached viewer ignores permanently closed SSE stream (P3→P4, `resync_required` dropped per `D→A`). |
| `F-080` | P3 | before_release | `A-F-016` | Abandoned seek still takes over playback (`MediaPlayer.tsx` buffered branch skips `seekGeneration`). |
| `F-081` | P3 | before_release | `A-F-017` | Recovery from cut-off stream leaves video paused (`pause` fires before `ended`; 0-byte read treated as EOF). |
| `F-082` | P3 | before_release | `A-F-018` | Inline preview drawer keeps playing under viewer; converted streams evict each other. |
| `F-083` | P3 | planned | `A-F-019` | Watches on a set or set tag miss files that join later (no `watch_dirty_files` trigger for `set_members`/`sets`). |
| `F-084` | P3 | planned | `A-F-020` | Watch evaluation starves later watches (name order) and 120s `seed` blocks sequential upkeep/shutdown. |
| `F-085` | P4 | planned | `A-F-022` | Prefetch scope outlives viewer and ignores `generation` field. |

**Areas examined and confirmed clean during deep-dives:** Exhaustive `/api/v1` HTTP route audit found zero routes missing session or CSRF checks (`E-090`). Confirmed clean: SQL injection (`IN` binding via JSON), FTS5 sync on insert/rename/delete, `wire.rs`/`xzver.rs`/`yenc.rs`/`extent.rs`/`legacy.rs`, ZIP/TAR/RAR4/7z parsers, `message-index` collision verification and crash ordering, `unsafe` code outside `F-024`/`E-073` (`vfs_x_open`), `block_in_place` / lock-order / no std Mutex across `.await`, `worker_broker` pipe kill-before-join, `video_tools_windows` scratch slots, `ntfs_hardlink`/`pio`/`windows_acl`, Linux/Windows sandbox launchers, vault ChaCha20-Poly1305 crypto, typed FFmpeg args, image decompression caps, and frontend XSS/same-origin `BroadcastChannel` handling.

## Detailed audit conclusions by area

Each area's exact owner, maturity, disposition, evidence IDs, finding links, and limitations are tabulated in [AUDIT_COVERAGE.csv](AUDIT_COVERAGE.csv). Highlights across the eight tiers:

- **Tier 1 — Foundations (`01`–`10`):** Core architecture (`04`) and stack (`05`) are sound under ADR-003 (SQLite + derived `message-index`; `legacy.rs` confirmed active; OS sandboxes justified). Primary weaknesses sit in data integrity (`06`: `F-002`, `F-003`, `F-023`), security/privacy (`07`: `F-038`–`F-040`, `F-042`, `F-045`), protocol/PAR2/NZB bounds (`08`: `F-009`, `F-018`, `F-019`), algorithmic exactness/complexity (`09`: `F-006`, `F-020`), and blocked runtime tests (`10`: `F-011`).
- **Tier 2 — Product & UX (`11`–`17`):** Strong foundation (virtualized lists, native dialogs, masked-input copy prevention, shared filter normalization, all 11 automation switches wired), but critical semantic gaps remain in destructive consent (`16`: `F-012`, `F-014`, `F-032`), policy parity (`13`: `F-013`, `F-033`), pending-state recovery (`11`: `F-034`, `F-048`), duplicate identity (`14`: `F-035`), live accessibility (`12`: `F-049`), and non-UTF-8 NZB decoding (`17`: `F-047`).
- **Tier 3 — Performance, Scalability & Reliability (`18`–`26`):** Decoupled crawling, reader pooling, streaming downloads, background WAL checkpoints, and compaction are major advances. Key gaps are pre-admission aggregate threads (`19`: `F-005`, `F-030`, `F-031`), cancelled still permits & non-timed production Range auth (`20`: `F-028`, `F-029`), branch offset drift (`21`: `F-007`), NZB buffering & still/prefetch overshoot (`22`: `F-008`, `F-027`), resumed download reserve (`23`: `F-010`), block/publish races (`24`: `F-015`), recovery error isolation (`25`: `F-025`, `F-026`), and Tier B WAL swap safety (`26`: `F-001`).
- **Tier 4 — Engineering & Maintainability (`27`–`32`):** Clippy passes with `-D warnings` and edition 2024 lints; issues are `find_part_marker` UTF-8 panic (`27`: `F-004`), VFS alignment (`27`: `F-024`), Tier A settings validation (`30`: `F-022`), native input provenance (`29`: `F-043`), `release.yml` gating (`31`: `F-017`, `F-046`), and doc lag (`32`: `F-037`).
- **Tier 5 — Deployment & Operations (`33`–`40`):** Hardened non-root containers, SHA/digest-pinned CI/Docker bases, and GPL-3.0-or-later licensing are strong. Risks are installer subtree overlaps (`34`: `F-016`), container stop-grace/healthcheck mismatch (`37`: `F-041`), filename logging & rotation accounting (`35`: `F-045`), artifact-level license review (`39`: `F-044`), and blocked release qualification (`40`: `F-011`).
- **Tier 6 — Holistic Synthesis (`41`–`44`):** Area `42` concluded the highest-value debt reduction is consolidating duplicated authority/lifecycle/completion logic while retaining ADR-003. Area `43` reconciled all 401 requirements and challenged 8 of 32 mandatory `met` claims plus `CFW-006`. Area `44` independently challenged all 17 P1s, severities (`0` P0 retained), `not_ready`, roadmap ordering, and promoted `F-045`.
- **Tier 7 — Existing Implementation (`45`–`50`):** `legacy.rs` is active; hybrid store remains library/benchmark only; `SCHMOOZE_*` shims have valid migration callers; doc drift is concentrated in `F-037`; recent PRs (#70–#81) have focused regression commits; production telemetry is unavailable (`50`: `unknown`).
- **Tier 8 — Unfinished Builds (`51`–`58`):** 303 `none` entries reflect mostly unrecorded evidence rather than 303 unbuilt features (e.g., all 54 `FIC` reqs lack evidence entries). Windows linking blocks feedback (`54`: `F-011`). Area `58` delivered the shortest credible 12-package roadmap (`WP-001`–`WP-012`).

## Cross-domain synthesis

Six structural root causes explain most of the 85 findings:

1. **Duplicated policy evaluation:** Browse queries, `eligible_members` (`F-013`), `export_nzb` (`F-014`), `block_file_handler`/`BlockCleanup` (`F-012`, `F-015`), and Range/playback/thumbnails (`F-029`) each enforce slightly different subsets of predicate, exception, session, and timing rules. Consolidating onto one canonical policy/authorization boundary removes multiple P1s together.
2. **Duplicated projection maintenance:** `file_groups` is updated both by migration 0014 SQLite triggers and manually by trigger-bypass `crawl_ingest.rs`/`rejoin.rs` (`F-003`), creating silent metadata drift.
3. **Inconsistent database replacement guarantees:** Manual compaction (`compact.rs`) tracks interrupted state files and rolls back cleanly; Tier B restore (`lifecycle.rs`) removes live WAL/SHM before rename without state (`F-001`) and omits `message_index_owner` rotation (`F-002`).
4. **Count-based instead of resource-weighted admission:** Multiple subsystems cap request counts or buffer floors without capping pre-admission threads (`F-005`), aggregate NZB bytes (`F-008`), PAR2 dense matrices (`F-009`), resumed/concurrent download reserves (`F-010`), or blocking decode permit lifetimes (`F-028`).
5. **Divergent completion, retry, and documentation ledgers:** `PLAN_AMENDMENTS_v21.1.md`, `DATA_MODEL.md`, `SECURITY_MODEL.md`, `DEPLOYMENT.md`, `README.md`, `test_matrix.yaml` (`par2_repair_shipped: false`), and frontend pending loops (`F-034`, `F-037`, `F-017`) evolved independently from runtime code.
6. **Duplicate cleanup, filter, and lifecycle paths without shared contracts:** Manual prune vs automatic `group_removal` (`F-052`, `F-053`, `F-055`, `F-058`), `eligible_members` vs `sets_of_file` (`F-013`, `F-071`), `automatic_destinations` vs `presets::safe_name` (`F-077`), `App.tsx` vs `DetachedViewer.tsx` (`F-079`), and in-handler vs middleware authentication (`F-070`) repeatedly diverge on edge cases.

**Protections worth retaining:** SQLite `WAL` + `synchronous=FULL` + `foreign_keys=ON` + `trusted_schema=OFF` (verified on normal connections), OS-sandboxed `media-worker` and FFmpeg confinement (`E-040`), `Host`/`Origin`/CSRF + Argon2id floor + `__Host-` cookies (`E-034`), TLS 1.2/1.3 cert/hostname validation, checked yEnc decoding, decoupled crawl pipeline, independent query oracle & NNTP simulator, and ADR-003 (reopen only on measured latency, disk, or catalog-throughput triggers).

## Prioritized remediation and development roadmap

Complete work packages, exact prerequisites, external gates, effort ratings, and acceptance criteria are in [REMEDIATION_ROADMAP.md](REMEDIATION_ROADMAP.md). All **64 mandatory findings** are assigned uniquely once across `WP-001`–`WP-013` (with `WP-013` inserted ahead of final release-authorization package `WP-012`) (with `WP-005` being the early fail-closed `release.yml` gate; code fixes in `WP-002`/`WP-003` may begin in parallel with `WP-001`, while *verified closure* depends on `WP-001`):

1. **WP-001 (Immediate, L):** Restore runnable Windows/Linux tests, Node/localStorage frontend setup, and `cargo-deny` (`F-011`).
2. **WP-002 (Immediate, L):** Parser panic, crafted RAR5 loop, destructive block consent, `eligible_members`/`sets_of_file` parity, NZB export auth/password disclosure, block/publish race (`F-004, F-012, F-013, F-014, F-015, F-050, F-071`).
3. **WP-003 (Immediate, XL):** Tier B restore atomicity, download 256 MiB reserve, installer overlap guards (`F-001, F-010, F-016`).
4. **WP-004 (Foundation, M):** `message-index` owner token rotation and corruption rebuild, `GROUPS_OF_SEGMENT` metadata, `query.rs` approval/compat (`F-002, F-003, F-046, F-054`).
5. **WP-005 (Early Gate, M):** Fail-closed `release.yml` requiring exact-commit CI + `--release` incl. enabled conditionals (`F-017`).
6. **WP-006 (Ledger, M):** Reconcile amendments, docs, rollback binary instructions, and `par2_repair_shipped` (`F-037`).
7. **WP-007 (Admission, L):** Pre-admission aggregate worker pool/queue/memory cap (`F-005`).
8. **WP-008 (Scale & Interchange, XL):** 1M-key tally completeness, branch snapshot generations, NZB streaming/admission/cap parity, bare-`&` scan, PAR2 matrix admission (`F-006, F-007, F-008, F-009, F-018, F-019`).
9. **WP-009 (Reliability, Concurrency & Naming, XL):** Tier A typed validation, checkpoint generation retirement, VFS alignment, `group_removal` error persistence, `reconcile_intents` isolation, still/prefetch bounds, permit lifetime, 250 ms Range/playback/thumbnail auth, bounded `JobStore` queries, off-lock copy hashing, unwritten job-end retry, same-session publish recovery, `safe_name` automatic downloads (`F-022`–`F-030, F-061`–`F-063, F-077`).
10. **WP-010 (UX, Viewer & A11y, L):** Group-removal protection reasons, threaded off-top selection, pending loops + `file_blocked` SSE, duplicate `SameSource`, saved-search envelope, duplicate-key triage, live WCAG 2.2 AA, seek/stream-EOF/preview continuity (`F-032`–`F-036, F-048, F-049, F-080`–`F-082`).
11. **WP-011 (Security, Ops & Supply Chain, XL):** exFAT runtime state separation, Linux vault-key/secret-file templates, 13-route pre-body auth + body timeouts, `SYS_prlimit64` `arg0==0` seccomp filter, login throttle availability, container stop grace/readiness, `file_opener.rs` identity, native build provenance, artifact-level license review, diagnostic path redaction/rotation (`F-038`–`F-045, F-070, F-072`).
12. **WP-013 (Catalog Query, Prune, Password, Exception & Watch Correctness, L):** Balanced OR tree, password orphan cleanup/rejoin, prune processed-only ranges/reader preview/>3x FTS/structural rules, `add_exception` validation, and NZB watch groups (`F-051, F-052, F-053, F-055, F-057, F-058, F-078`).
13. **WP-012 (Final Release Qualification, XL):** Close adjusted mandatory/enabled-conditional evidence backlog, run external gates (live provider, 1M–100M+ mixed-load/ADR-003 benchmarks, signing, GHCR, Unraid, `DEC-002` owner sign-off), and authorize release via `WP-005`.

**Planned non-blocking backlog (21 findings):** `F-020`, `F-021`, `F-031`, `F-047`, plus deep-dive items `F-056`, `F-059`, `F-060`, `F-064`, `F-065`, `F-066`, `F-067`, `F-068`, `F-069`, `F-073`, `F-074`, `F-075`, `F-076`, `F-079`, `F-083`, `F-084`, `F-085`.

## Requirements and release gates

Baseline `validate_traceability.py` passed structurally (`401` requirements, `411` checks, `0` errors; `396` mandatory + `5` conditional: `QA-019`, `MRC-025`, `CFW-006`, `CFW-018`, `CFW-020`). All `401` registry `evidence_paths` are empty and all `411` matrix `evidence_path` values are `null`.

| Gate / Family | Baseline status | Audit outcome |
|---|---|---|
| Mandatory evidence inventory (`396`) | `32 met / 61 partial / 303 none` | **Fail** — 364 lack full recorded evidence; **8 `met` reopened** (`DAT-001`, `DAT-022`, `SEC-014`, `SEC-018`, `SEC-020`, `SEC-008`, `DEP-016`, `CFW-013`) → adjusted audit view **`24 met / 69 partial / 303 none`** (372 lacking full evidence). |
| Narrower `met` review (`SEC-007`, `DEP-005`, `DEP-018`) | `met` | **Untested/follow-up** — delayed thumbnail session check, artifact-level license completeness, and upgrade-regression mapping need explicit evidence. |
| Conditional `CFW-006` (`par2_repair_shipped`) | `false` / `met` in evidence | **Fail (contradiction)** — shipped in engine/API/UI; must activate & include in `--release` gate or remove from build. |
| Other conditionals (`QA-019`, `MRC-025`, `CFW-018`, `CFW-020`) | `false` | **Justified exclusion** — no shipped capability identified. |
| `CFW-021` (external handoff) | Mandatory, `none` | **Fail / partial** — NZB fallback exists (affected by `F-014`); direct SABnzbd/NZBGet connector optional and absent. |
| Rust & frontend exact-commit test gates | Blocked / Failing | **Fail** — Windows `os error 1455`/`LNK1140`; Node 26 72/545 Vitest failures. |
| Supply chain, signing & GHCR image | Partial / Unpublished | **Untested / pending** — local `cargo-deny` unavailable; Windows binaries unsigned; GHCR image unpublished. |
| Accessibility & external soak | Pending / `blocked_external_env` | **Untested** — no live Playwright/axe-core, real provider soak, or 1B-article endurance rig. |

**Release assessment:** `not_ready` (demonstrated failures of mandatory gates plus unresolved evidence).

## Verification record

All commands executed by Parent on Windows 11 x86-64 at `3e36ea4` (read-only; zero tracked files changed):

| Command | Tool versions | Exit | Result |
|---|---|---|---|
| `python -B scripts/validate_traceability.py` | Python 3.15.3 | 0 | PASS — 401 reqs, 411 checks, 0 errors; 396 mandatory: 32 met, 61 partial, 303 none (`E-001`). |
| `python -B scripts/audit_lockfiles.py` | Python 3.15.3 | 0 | PASS — 407 Cargo packages, 167 npm entries; 0 banned AI/copyleft deps (`E-002`). |
| `cargo fmt --check` | Rust 1.99.1 | 0 | PASS (`E-003`). |
| `cargo build --workspace --bins` | Rust 1.99.1 | 0 | PASS (`E-003`). |
| `cargo clippy --workspace --all-targets -- -D warnings` | Rust 1.99.1 | 0 | PASS (`E-003`). |
| `cargo test --workspace --no-fail-fast` | Rust 1.99.1 / MSVC | 101 | FAIL — `os error 1455` paging file too small during parallel compile (`E-004`). |
| `cargo test --workspace --no-fail-fast --jobs 1` | Rust 1.99.1 / MSVC | 101 | FAIL — `LINK : fatal error LNK1140` PDB limit linking `video_stills` (`E-004`). |
| `cargo deny --version` | Cargo | 101 | Not installed locally (`E-006`). |
| `npm --prefix frontend run build` | Node v26.15.1 | 0 | PASS (`E-005`). |
| `npm --prefix frontend run test` | Node v26.15.1 | 1 | FAIL — 9 failed / 31 passed files (72 failed / 473 passed); `localStorage` undefined warning; duplicate keys `301`/`302` (`E-005`). |
| `npm --prefix frontend audit --omit=dev --json` / `--json` | Node v26.15.1 | 0 | PASS — 0 prod, 0 dev vulnerabilities (`E-005`). |

Trusted structural report validation (`validate_report.py --scope full`) is executed after artifact generation using the trusted skill installation outside the repository. Structural validation cannot verify factual accuracy, depth, or reviewer independence.

## Outstanding decisions and residual risks

### Owner decisions required

1. **`DEC-002` operational defaults** (login throttle, session expiries, caches, scan cadence, backup retention).
2. **Block deletion consent (`F-012`):** Whether global `auto_delete_on_block` may override an unchecked per-action deletion checkbox (recommended: explicit keep wins).
3. **Archive-password export (`F-014`):** Default include/omit policy for shared archive passwords in exported NZBs.
4. **Group removal (`F-032`):** Whether ordinary retained disk files stay managed after group removal.
5. **PAR2 release scope (`F-037`):** Ship and qualify `CFW-006` (`par2_repair_shipped: true`) or remove from release builds.
6. **Saved searches (`F-036`):** Expand envelope to include phrase/branch/group or formally narrow scope.
7. **Legacy NZB encodings (`F-047`) & backup encryption (`F-039`):** Supported charset list and whether off-volume encrypted backup is a product feature or operator duty.
8. **Hybrid store (`ADR-003`):** Reconfirm deferral unless mixed-load measurements trigger reopening criteria.

### Residual risks & external gates

- **Unverified runtime behavior:** All findings grounded in static inspection (`E2`) require regression reproduction once `WP-001` restores executable Windows/Linux suites.
- **Scale & endurance:** ADR-003 documents 100M synthetic articles (~400 B/article; cold filtered counts 209–287 s); 1B-article scale, `message-index` rebuild time on huge DBs, and sustained 15+ connection live crawls remain unmeasured (`E-046`, `E-050`).
- **Platform & security:** WebView2 network switches (`msOneAuthWAM`), physical exFAT removal/cross-account access, live Unraid deployment, Linux Landlock/seccomp runtime verification, and artifact-level GPL/LGPL corresponding-source legal review remain pending (`E-050`–`E-052`).

## Final independent review and conclusion

- **Actual reviewers:** Three distinct model families participated: Parent (Gemini Neon High), four headless read-only Codex specialists (`A`, `B`, `C`, `D`) across Waves 1–5 (`dvortsis` primary profile, one authorized switch to a single authorized secondary Codex profile for Phase 3–4, restored to `dvortsis` for Phase 5 Area `58`), and four headless read-only Claude Code Opus 5.6 specialists (`A`–`D`) for the targeted deep-dives and Disproof Gate cross-checks (sessions logged in [specialists/cross-check.md](specialists/cross-check.md)).
- **Phase 4 claim-level cross-check:** `A→B` (`6 confirmed`, `2 narrowed`; `F-009` strengthened with +4 GiB `rust-par2` inversion workspace; `F-002` mapped to `DAT-001/013/022`), `B→C` (`6 confirmed`, `4 narrowed`; lock-order assurance narrowed), `C→D` (`6 confirmed`, `4 narrowed`; Linux/Windows sandbox and Host/Origin/CSRF assurances confirmed), `D` Area `44` (independently challenged all 17 P1s, severities, Parent baseline claims, and Area 43; recommended `F-045` promotion to `P2`/`before_release`), and Parent directly verified all P1 source locations and `A`'s consequential claims (`A-F-001`–`007`). Zero findings were withdrawn.
- **Deep-dive Disproof Gate (Claude Code `claude-opus-5-6`):** `A→B` adjusted `B-F-017` (`P1→P2`, blocking pool not async worker) and `B-F-019` (`P2→P3`), narrowed `B-F-022`, confirmed `B-F-018`/`B-F-020`/`B-F-021`; `B→C` adjusted `C-F-017` (`P2→P3`) and `C-F-018` (`P2→P3`), narrowed `C-F-020`, confirmed `C-F-016`/`C-F-019`; `C→D` narrowed `D-F-017` and `D-F-019`, confirmed `D-F-015`/`D-F-016`; `D→A` adjusted `A-F-013` (`P2→P3`) and `A-F-015` (`P3→P4`, dropping `resync_required`), narrowed `A-F-014`, confirmed `A-F-021` (merged with `B-F-025` into `F-058`). Zero findings withdrawn.
- **Independence limitation (`limited`):** Three distinct model families (Gemini, Codex, Claude Code) substantially strengthen static triangulation, but each wave's four specialists share one model family, D self-reinspected D-origin claims in Area `44` (mitigated by `C→D`), and runtime/external verification was unavailable.
- **Final delta check:** All 58 Phase 0 obligations reconciled; no P0 or unexamined material contradiction emerged after Phase 4; `F-045` promotion and narrowed claim wording applied consistently across all five artifacts.
- **Code changes:** `none` (only new directory `audit-report-2026-12-26/` added and pushed as requested; pre-existing `debug.log` and `frontend/debug.log` untouched and excluded).
- **Next action:** Execute `WP-001` alongside code work on `WP-002`, `WP-003`, and `WP-005`, record owner decisions, and rerun exact-revision release qualification before lifting the `not_ready` hold.
