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

> **Controlling release rule:** Publication requires qualifying substantive CI results or approved equivalent-tree provenance, verified candidate and artifact identity, successful applicable traceability checks, closure of all 70 mandatory findings (each satisfying its full `FINDINGS.csv` acceptance criterion, not only abbreviated roadmap summaries), qualification of enabled conditional capabilities, recorded resolution of external gates, and final `WP-012` authorization bound to that candidate and artifact digest. Successful draft creation must precede GHCR publication. Declared evidence status alone does not authorize publication.

This full 58-area audit — extended with four targeted Claude Code Opus 5.6 blind-spot deep-dives, peer Disproof Gate cross-checks, and a 3-round Codex review/validation pass — records **86 unique reconciled findings**: **0 P0, 17 P1, 37 P2, 26 P3, and 6 P4** (**70 mandatory** release-path findings and **16 planned** non-blocking optimizations/enhancements).

| Qualification indicator | Current repository state | Audit interpretation |
|---|---|---|
| Mandatory evidence inventory (`396`) | `32 met / 61 partial / 303 none` | **364** lack full declared evidence; **10 `met` challenged for reopening** → adjusted audit judgment **`22 met / 71 partial / 303 none`** (**374** incomplete). |
| Acceptance matrix (`411` checks) | `396 pending / 10 blocked_external_env / 5 deferred_conditional / 0 passed` | **No acceptance-matrix check is recorded as passed** (406 mandatory + 5 deferred conditional; 407 applicable if PAR2 alone is enabled); absence of evidence (`none`) is distinct from unimplemented code. |
| Conditional `CFW-006` (`par2_repair_shipped`) | `false` flag / `met` declared evidence | **Contradiction** — shipped in engine/API/UI; tracked outside mandatory `396` arithmetic. |
| Reconciled findings (`86`) | `0 P0 / 17 P1 / 37 P2 / 26 P3 / 6 P4` | `11 fix_now / 5 before_dependency / 54 before_release` (**70 mandatory**), `16 planned`. |

### Top risks by pillar

- **Stability, durability & data integrity:** Interrupted Tier B restore removes live WAL/SHM sidecars before rename (`F-001`), divergent-history `message-index` reuse (`F-002`) and runtime SST corruption blocking ingestion (`F-054`), trigger-bypass `GROUPS_OF_SEGMENT` metadata drift (`F-003`), multibyte whitespace panic (`F-004`), crafted RAR5 infinite loop (`F-050`, `fix_now`), downloads bypassing the 256 MiB reserve (`F-010`), installer recursive cleanup lacking data-root disjointness (`F-016`), manual prune marking unfinished ranges `pruned` and stripping only `logical_file` rules (`F-053`, `F-058`), and collection `new_since_reviewed_count` ignoring AST predicates with no upper boundary (`F-086`).
- **Performance, concurrency & scalability (P1/P2):** Pre-admission aggregate OS threads and oversized newest-entry retention (`F-005`), silent singleton bucket drops above 1M keys (`F-006`), thread branch offset drift after cache eviction (`F-007`), unweighted 128-permit NZB full-document buffering (`F-008`), PAR2 solver **~8 GiB peak simultaneous matrix allocations** (2 GiB equations + 4 GiB augmented + 2 GiB inverse) plus separate **~256 MiB `MIN_STRIPE` floor** (`F-009`), more than 488 simple predicate rules in the model exceeding SQLite depth 1,000 (`F-051`), manual prune holding writer lock with full FTS rebuild on any deletion `> 0` (`F-055`), and copy deletion BLAKE3-hashing all copies under global locks (`F-061`).
- **Security, privacy & consent:** Unchecked block dialog triggering `auto_delete_on_block` (`F-012`, `CategoryDialogs.tsx:116`, defaulted `bool`), `eligible_members` (`F-013`) and `sets_of_file` (`F-071`) omitting predicate/source rules and exceptions, `add_exception` accepting ineffective pairs (`F-078`), NZB export lacking final revalidation/disclosure (`F-014`), block/publish races (`F-015`), 13 older JSON routes taking `HANDLERS` permits pre-body with no body timeout (`F-070`), `SYS_prlimit64` lacking `arg0==0` filter (`F-072`), Windows exFAT shell/WebView2 exposure (`F-038`), default plaintext vault / Unraid env admin hash (`F-039`), leftover `.providers-*.tmp` (`F-073`), browser-mode loopback cookie sharing (`F-074`), global login throttle (`F-040`), `file_opener.rs` handle release (`F-042`), diagnostic path logging/rotation (`F-045`), and native component license manifests bypassing approval policy (`F-044`).
- **Qualification & release governance (P1):** Blocked Windows `cargo test` (`os error 1455` / `LNK1140`) and 72/545 frontend Vitest failures (`F-011`); `release.yml` publishing without requiring executed CI or release traceability, `ci.yml` equivalent-tree skipping, and `validate_traceability.py` skipping enabled conditional evidence / allowing `pending` checks on `specified` reqs (`F-017`).

### Key decision

**Hold public release (`not_ready`).** Retain ADR-003 (SQLite-authoritative catalog + derived RocksDB `message-index`) provisionally rather than reopening the two-authority hybrid store. Prioritize restoring runnable baseline verification, closing immediate safety/consent/durability/parser defects, reconciling the release gate and reopening ledger, and executing applicable matrix checks on candidate artifacts.

## Scope and baseline

- **Repository / branch / baseline:** `dvortsis/BinDiggity`, branch `main`, code baseline `3e36ea499d30600b1af85a6b314b1fdb1e3bb08e` (1,032 files changed vs historical 2026-12-22 audit `1744f77`; report commits `2fa2329` and `0cbb85d` modify only `audit-report-2026-12-26/`).
- **Pre-existing dirty state:** Untracked `debug.log` and `frontend/debug.log` only; untouched throughout and excluded from staging.
- **Scope:** Full 58-area audit (`01`–`58`), read-only inspection with **zero application, configuration, dependency, test, or doc edits**.
- **Output destination:** `audit-report-2026-12-26/` (`audit-report/` preserved untouched as historical reference).
- **Environment:** Windows 11 x86-64, Rust `1.99.1`, Node `v26.15.1`, Python `3.15.3`.
- **Orchestration & model families:** Parent (Gemini Neon High) orchestrated (1) four headless read-only Codex specialists (`A`–`D`) across Waves 1–5 (`dvortsis` primary profile, one authorized switch to a single authorized secondary Codex profile for Phases 3–4, restored to `dvortsis` for Area `58`), (2) four headless read-only Claude Code Opus 5.6 deep-dives and peer Disproof Gate cross-checks (`F-050`–`F-085`), and (3) a 3-round collaborative review/validation pass with Codex (`dvortsis`) that added `F-086`/`E-091`, refined `E-092`, updated severities/dispositions/evidence precision, and reconciled all five artifacts. Zero nested delegation occurred.
- **Exclusions & unavailable checks:** No live NNTP provider access, no Linux `cfg(unix)` / Landlock / seccomp execution, no physical exFAT volume or power-loss fault injection, no local `cargo-deny`, no live browser/Playwright/axe-core/screen-reader session, no live Unraid server, no Linux ARM64 testing (`docs/DEPLOYMENT.md:204`), no remote GitHub branch-protection or PR approval history, no live GHCR registry check, no Authenticode/Cosign signing keys, no final packaged binary legal review, no production utilization telemetry, and no live competitive market research (`E-050`, `E-051`, `E-052`).

## Current-state assessment

### Observed runtime topology (`E-008`, `E-040`, `E-042`, `E-043`, `E-090`)

- **Launchers:** `bindiggity-app` (console, Docker, Linux service, browser) and `BinDiggity.exe` (Windows `wry`/`tao`/WebView2 shell sharing the same loopback HTTP server).
- **API & auth layer:** Axum server (`crates/server`) with `Host`/`Origin`/CSRF checks, 128-permit blocking-handler admission (`off_runtime`), Argon2id verifier floor (19,456 KiB / 2 iters), 10/60s global login failure throttle, 7-day idle / 30-day max Docker sessions (cap 32), loopback single-use bootstrap nonce (handed to WebView2 via `shell/mod.rs:213-233`), `__Host-bindiggity_session` (Docker) / `bindiggity_session` (loopback), SSE event bus, and RFC 9110 Range delivery.
- **Data tier:** Single SQLite database (`catalog/catalog.db`, WAL, `synchronous=FULL`, `foreign_keys=ON`, `trusted_schema=OFF`, 16 migrations: `0001`–`0009` and `0012`–`0018`, max schema 18) with pooled readers, ordered writer mutex (`lock_after_others`), background `PASSIVE` WAL checkpoint thread, and manual `VACUUM INTO` compaction. Derived RocksDB `message-index` (`catalog/message-index`) is active in production crawl/NZB paths. Two-authority hybrid cold store (`HybridCoordinator`, `catalog/hybrid_*`) remains library/benchmark only per ADR-003.
- **Network & jobs:** Decoupled header crawl pipeline (1–16 fetch workers/crawl, 256-row parse chunks, ordered writer batches up to 25k rows), 1–20 concurrent groups, TLS 1.2/1.3 verification, lenient overview parsing, streamed resumable downloads, PAR2 repair (`rust-par2`), NZB import/preview (192 MiB / 100k files / 2M segs; export enforces file-count cap without equivalent byte/segment ceilings, `F-019`), header-only archive listing, retention pruning, and Tier A/B backups.
- **Untrusted media boundary:** Separate `bindiggity-media-worker` and typed `video-job` FFmpeg execution under OS confinement (Linux `Landlock` + arch-checked `seccomp-bpf` + `RLIMIT_*` + `PR_SET_PDEATHSIG`; Windows `CREATE_SUSPENDED` + capability-free `AppContainer` + `JobObject` + 5-var env + handle allowlist).

### Component maturity

- **Sound & substantially matured:** Auth/CSRF/Argon2id/cookie controls, TLS verification, OS media sandboxes (with `F-072`/`F-075` hardening items), checked yEnc decoding, SQLite durability settings, decoupled crawl pipeline, manual compaction, independent query oracle & NNTP simulator, and SHA/digest-pinned CI/Docker bases.
- **Implemented with material defects/risks:** Tier B restore swap & `message-index` identity/recovery, `GROUPS_OF_SEGMENT` metadata, subject parser UTF-8 boundary, RAR5 header parsing, aggregate admission & tally completeness, thread branch continuation, NZB buffering & export auth/disclosure, PAR2 matrix/stripe admission, resumed download reserve, category block consent, `eligible_members`/`sets_of_file` parity, `add_exception` validation, predicate OR depth, manual prune semantics/locking, lock-held copy hashing, 13-route pre-body auth, collection `new_since_reviewed_count`, watch coverage/fairness, bounded shutdown, and `release.yml` gate enforcement.
- **Unverified / externally gated:** Full Rust test suite on Windows host, Linux runtime suites, ARM64 builds, 72 failing frontend tests on Node 26, 303/396 mandatory requirement evidence entries, all 411 acceptance matrix checks (`0 passed`), live provider tuning/soak, 1B-article / 7-day endurance, physical power-loss testing, WebView2 network trace, physical exFAT, signing, GHCR registry verification, and artifact-level legal review.

### Delta vs 2026-12-22 audit (`1744f77`, `E-047`)

- **Substantially addressed since `1744f77`:** `F-001` (streamed downloads), `F-003` (ADR-003 topology + active `message-index`), `F-006` (prefix `[n/m]` separation), `F-009` (startup intent recovery wired), `F-010` (tracing + rotation installed), `F-013` (lenient `Bytes`/`Lines`), `F-014` (throttle/expiry/cap), `F-015` (Tier B restore CLI), `F-016` (session reuse/decode caps/retries), `F-017` (shutdown requeue), `F-018` (Linux+Windows CI matrix), `F-019` (SHA/digest pins + cargo-deny in CI), `F-020` (GPL-3.0-or-later + SBOM), `F-021` (matching GHCR image name), `F-022` (env validation/precedence), `F-024` (shared filter normalization), `F-026` (0 npm advisories), `F-027` (RFC 2047/XML entities/Range/SSE keepalive), `F-029` (compaction/policy target index/immutable assets), `F-030` (explicit x86-64 support matrix), `F-032` (Argon2id floor).
- **Partially addressed / reopened:** `F-002` (evidence infra exists; 303 mandatory reqs `none`, 10 `met` challenged), `F-004` (file keysets fixed; branch offset fallback `F-007`), `F-005` (shared aggregation added; admission/1M tally `F-005`/`F-006`), `F-007` (readers/offload/checkpoints added; checkpoint race & Range auth `F-023`/`F-029`), `F-008` (all 11 switches wired; `auto_delete_on_block` consent bug `F-012`), `F-011` (optional Linux vault key file added; default remains plaintext `F-039`), `F-012` (most features built; gaps/flags drift `F-037`), `F-023` (docs drifted again `F-037`), `F-025` (styles improved; rendered a11y unverified `F-049`), `F-028` (`legacy.rs` confirmed active; `api.rs`/`repository.rs` still large).

## Audit coverage summary

All **58 of 58** catalog areas (`01`–`58`) are assigned, applicable, and reconciled in [AUDIT_COVERAGE.csv](AUDIT_COVERAGE.csv).

- **Counts by disposition:** `36 reviewed_findings`, `22 partial`, `0 reviewed_clear`, `0 blocked`, `0 not_applicable`.
- **Counts by maturity:** `32 mixed`, `21 partial`, `2 implemented_unverified`, `2 blocked`, `1 unknown`.
- **Aggregate Coverage:** `partial` (22 areas carry explicit `E5` unavailable checks or bounded static/runtime verification limits).
- **Ownership:** Specialist A (15 areas: `01,02,03,11,12,13,14,15,16,17,43,50,51,56,58`), Specialist B (18 areas: `04,05,06,08,09,21,27,28,30,42,45,46,47,49,52,53,54,57`), Specialist C (14 areas: `10,18,19,20,22,23,24,25,26,35,40,41,48,55`), Specialist D (11 areas: `07,29,31,32,33,34,36,37,38,39,44`).
- **Evidence index:** `E-001`–`E-092` (92 records; 41 capped Wave 1–5 headings replaced with readable titles, `E-002`/`E-009`/`E-015`/`E-017`/`E-022`/`E-037`/`E-042`/`E-045`/`E-061`/`E-064`/`E-069`/`E-072`/`E-079`/`E-088` corrected, `E-091` and `E-092` added).

## Consolidated findings

Full structured records, requirement links, evidence IDs, and acceptance criteria live in [FINDINGS.csv](FINDINGS.csv). Totals: **0 P0, 17 P1, 37 P2, 26 P3, 6 P4** (**86 unique findings**; **70 mandatory**, **16 planned**).

### P1 — High (17 findings; all mandatory)

| ID | Primary | Type | Disposition | Summary |
|---|---|---|---|---|
| `F-001` | 26 | defect | fix_now | Interrupted Tier B restore removes live WAL/SHM before database rename (`lifecycle.rs:692-732`); no startup recovery for `replaced-catalog-*`. |
| `F-002` | 06 | defect | before_dependency | Tier B restore does not rotate `message_index_owner`, allowing divergent same-lineage histories to reuse stale `message-index` (`message_index.rs:105-120`). |
| `F-003` | 06 | defect | before_dependency | Trigger-bypass `GROUPS_OF_SEGMENT` inserts incoming candidate `kind`/`post_date_utc` instead of destination `files` row (`crawl_ingest.rs:43-64,505-516`; trigger at `0014_scale_catalog.sql:129-138`). |
| `F-004` | 27 | defect | fix_now | `find_part_marker` increments UTF-8 byte offset by 1 after `rfind(char::is_whitespace)` (`crawl.rs:279`); panics on multibyte whitespace (task-isolated in principal callers). |
| `F-005` | 19 | design_risk | before_dependency | `aggregate.rs:395-408` spawns native OS threads pre-admission; 64-entry / 256 MiB soft cache limits allow oversized newest entry and unbudgeted working memory. |
| `F-006` | 09 | defect | before_release | `grouped.rs:582-584` drops all singleton buckets above 1M keys (`MAX_DISTINCT`) without signaling incomplete results. |
| `F-007` | 21 | defect | before_release | Cached thread branch pagination applies old offset to a newer list if original snapshot was evicted (`threaded.rs:641-657`). |
| `F-008` | 22 | design_risk | before_release | NZB import/preview buffers full documents (192/193 MiB) under the 128-handler semaphore with no aggregate byte budget (~24 GiB arithmetic bound for concurrent admitted import/preview bodies, not export or total-process RSS; export lacks equivalent byte/segment ceilings per `F-019`). |
| `F-009` | 08 | design_risk | before_release | PAR2 solver allocates up to **~8 GiB simultaneous matrices** (2 GiB equations + 4 GiB `aug` + 2 GiB inverse at 32,768 missing blocks) plus separate **~256 MiB `MIN_STRIPE` floor** outside nominal 128 MiB budget (`solve.rs:18-21,97-104,152-167,194`; `matrix.rs:102,155`). |
| `F-010` | 23 | defect | fix_now | `Sink::store` checks `free_limit` only when `state.size` is `None`; resumed stages, legacy appends, and concurrent transfers bypass the 256 MiB reserve (`assemble.rs:82-104`). |
| `F-011` | 40 | blocker | fix_now | Baseline qualification blocked: Windows error 1455/`LNK1140` on `cargo test`, 72/545 Vitest failures (Node 26 `localStorage`), and 303/396 mandatory reqs lacking evidence. |
| `F-012` | 16 | defect | fix_now | Unchecked disk-deletion checkbox (`CategoryDialogs.tsx:116`) omits `delete_local_copies` (defaulted `bool`, `policies/mod.rs:380-382`), so omission or explicit `false` triggers `cleanup.finish` (`api.rs:2826-2834`) when `auto_delete_on_block` is on. |
| `F-013` | 13 | security_privacy_risk | fix_now | `eligible_members` (`read.rs:475-504`) filters only direct file/membership/set rules, omitting predicate rules and scoped exceptions. |
| `F-014` | 16 | security_privacy_risk | fix_now | `export_nzb` (`api.rs:3131-3142`) lacks final session/policy revalidation before returning XML; UI auto-saves password-bearing XML before disclosing inclusion. |
| `F-015` | 24 | security_privacy_risk | fix_now | `block_file_handler`/`BlockCleanup` snapshot copies before persistence without sharing download/PAR2 transition locks; final publish lacks lock-fenced recheck (`automation.rs:212-258`). |
| `F-016` | 34 | defect | fix_now | Windows NSIS (`ui/`, `third-party/`) and Linux (`install.sh`, `bindiggity`) recursive cleanup lacks disjointness check against custom data roots (`bootstrap.rs:236-282`). |
| `F-017` | 31 | validation_gap | before_release | `release.yml` publishes GHCR image before draft release without requiring executed CI (note `ci.yml:30-62` equivalent-tree skip) or `--release` gate (`validate_traceability.py:110-146` checks mandatory evidence only; allows `pending` checks on `specified` reqs). |

### P2 — Medium (37 findings: 28 Wave 1–5 + 8 deep-dive addendum + 1 Codex R1)

- **Wave 1–5 (28):** `F-018` (quadratic bare-`&` lookahead), `F-019` (NZB export lacks import byte/segment cap parity), `F-020` (`planned`, crawl family matching / `Vec::insert(0)`), `F-021` (`planned`, grouped-list linear `.position()`), `F-022` (Tier A restore bypasses typed settings validation), `F-023` (WAL checkpoint double-clear teardown race), `F-024` (SQLite VFS `ContainedFile` `Vec<u8>` alignment guarantee), `F-025` (`group_removal::resume` clears marker on any `group_epochs` error), `F-026` (`reconcile_intents` aborts loop on single unexpected error), `F-027` (still/prefetch byte overshoot before validation), `F-028` (cancelled still future drops semaphore permit while `spawn_blocking` continues), `F-029` (Range/playback bypass 250 ms timed authorizer; delayed thumbnail lacks final session check), `F-030` (`JobStore::list` materializes full history), `F-031` (`planned`, SSE lazy Vec pruning & no cap), `F-032` (group-removal checkbox conflates local copies with explicit protection & misreports unlink failure), `F-033` (threaded off-top refresh retains stale leaf list), `F-034` (unbounded `"soon"`/pending loops & missing `file_blocked` SSE handler), `F-035` (`SameSource` proxy), `F-036` (saved searches omit phrase/branch/group refinements), `F-037` (amendments/DATA_MODEL/SECURITY_MODEL/DEPLOYMENT/README/stale `SEC-001` handover gap & PAR2 flag drift), `F-038` (exFAT exception covers shell nonce and WebView2 profile), `F-039` (default Linux templates leave vault plaintext; Unraid passes admin hash via env, Compose uses secret file), `F-040` (global login throttle DoS), `F-041` (20s container stop grace vs ~30s sequential timed waits + `F-067` unbounded waits; 503 migration readiness), `F-042` (`file_opener.rs` handle-release-before-`ShellExecute` TOCTOU), `F-043` (floating apt/MSYS2 inputs, FFmpeg cache key, Caddy tag), `F-044` (artifact-level licensing/SBOM/source review + `--extra` native manifests bypass license approval policy), `F-045` (managed paths/filenames in error logs + rotation byte accounting; promoted P3→P2 in Phase 4).
- **Deep-dive addendum (8):** `F-050` (`fix_now`, crafted RAR5 infinite loop on blocking pool), `F-051` (large predicate rule sets, modeled `>488` simple rules, exceed SQLite depth 1,000), `F-053` (manual prune marks `partial`/`unresolved` ranges `pruned`), `F-054` (runtime RocksDB `message-index` corruption blocks ingestion), `F-055` (manual prune holds writer lock for preview & runs full FTS rebuild for any deletion `> 0`), `F-061` (copy deletion BLAKE3-hashes all copies under global locks, twice on Unix), `F-070` (11 protected + 2 session-establishing older JSON routes take `HANDLERS` permits pre-body with no body timeout), `F-078` (`add_exception` accepts ineffective pairs & unverified targets).
- **Codex Round 1 addition (1):** `F-086` (`CFW-012`, `before_release`, collection `new_since_reviewed_count` ignores stored `QueryAst` scope/predicates & `mark_virtual_scope_reviewed` lacks upper boundary; confirmed checkpoint defects are distinct from unverified undo/backfill/disclosure obligations).

### P3 — Low (26 findings: 4 Wave 1–5 + 22 deep-dive addendum)

- **Wave 1–5 (4):** `F-046` (`before_dependency`, frozen `query.rs` additive changes lack recorded approval/compat fixtures), `F-047` (`planned`, NZB Windows-1252 fallback), `F-048` (`before_release`, `App.test.tsx` duplicate-key warnings `301`/`302`), `F-049` (`before_release`, `E5`, live browser/WebView2 WCAG 2.2 AA rendered accessibility unverified; test-runner setup owned by `F-011`).
- **Deep-dive addendum (22 — 15 mandatory, 7 planned):**
  - *Mandatory (`before_release` / `fix_now`):* `F-052` (archive passwords outlive `WithoutTriggers` removal; rejoin drops link), `F-057` (newsgroup-scoped watches miss NZB-only files), `F-058` (merged `B-F-025`+`A-F-021`, manual prune leaves `source_observation`/`membership` rules & exceptions), `F-062` (double-failed job end-state write stays `running`), `F-063` (catalog `finish` error causes false `ExternalFileConflict` on same-session retry), `F-067` (promoted `before_release`, unbounded console/Docker shutdown waits — prerequisite of `F-041`), `F-071` (`fix_now`, `sets_of_file` omits predicate/source rules and exceptions), `F-072` (`TOOL` seccomp `SYS_prlimit64` lacks `arg0==0` — same-UID DoS), `F-074` (promoted `before_release`, browser-mode loopback cookie shared across `127.0.0.1` ports), `F-077` (`automatic_destinations` discards name+extension to `file_{id}.bin`), `F-080` (abandoned seek takes over playback), `F-081` (cut-off stream recovery stays paused), `F-082` (inline preview keeps playing under viewer), `F-083` (promoted `before_release`, watches on set/set-tag miss later joins), `F-084` (promoted `before_release`, watch starvation & 120s seed delay upkeep/dirty-cursor cleanup). *(Total P3: 18 mandatory, 8 planned = 26.)*
  - *Planned:* `F-056` (`message-index` catch-up batches inside write tx/preview lock), `F-059` (posted-size cache `segment_id` reuse), `F-060` (inferred `scope_new_count`/`provider_contribution_stats` range scans pending `EXPLAIN`), `F-064` (crawl deletes own expired leases), `F-065` (`publish_stage` discards resume record on transient `staging` error), `F-066` (unsupervised background loops & poisoned scheduler mutex; tick errors caught at `scheduler.rs:118-132`), `F-068` (compaction `hold` race windows).

### P4 — Informational / low-likelihood hardening (6 findings: 1 mandatory, 5 planned)

- `F-069` (`planned`): Aggregate waiter can decrement replacement run's `waiters` counter and wrap in release (panic in debug).
- `F-073` (`before_release`, promoted per Round 2): Crash-leftover plaintext `runtime/.providers-*.tmp` vault temp files survive enabling encryption (`WP-011`).
- `F-075` (`planned`, `E2` with `E-088` `E1` host ACL + `E-092`): Windows workers share one persistent writable AppContainer profile folder (`BinDiggity.MediaWorker`).
- `F-076` (`planned`): `BinDiggity.exe` second start fails silently after 5s to stderr; `--quit` can return 0 early when process handle cannot be opened.
- `F-079` (`planned`): Idle detached viewer does not notice a permanently closed event stream after HTTP 401/outage (`resync_required` dropped per `D→A`).
- `F-085` (`planned`): Prefetch scope outlives its viewer and ignores its `generation` field.

### Provenance & review status of addendum (`F-050`–`F-086`)

Full Claude Code Opus 5.6 deep-dive reports live in [specialists/deep-dive-A.md](specialists/deep-dive-A.md), [specialists/deep-dive-B.md](specialists/deep-dive-B.md), [specialists/deep-dive-C.md](specialists/deep-dive-C.md), and [specialists/deep-dive-D.md](specialists/deep-dive-D.md); complete mapping and Disproof Gate verdicts live in [specialists/id-mapping.md](specialists/id-mapping.md) and [specialists/cross-check.md](specialists/cross-check.md).

- **Original deep-dive peer-reviewed (19 of 36):** `F-050`–`F-055` (`A→B`), `F-061`–`F-065` (`B→C`), `F-070`–`F-072`, `F-074` (`C→D`), `F-077`–`F-079`, `F-058` (`D→A`, confirming `A-F-021` contribution).
- **Original deep-dive self-reviewed only (17 of 36):** `F-056`, `F-057`, `F-059`, `F-060`, `F-066`–`F-069`, `F-073`, `F-075`, `F-076`, `F-080`–`F-085`. *(Note: during the 3-round Codex review, `F-056`, `F-057`, `F-060`, `F-066`, `F-067`, `F-073`, `F-075`, `F-083`, `F-084` were additionally inspected in source, and `F-086` was added by Codex Round 1 and independently verified verbatim by Parent.)*

**Inspected paths without new defects (bounded static assurance):** Within inspected code at `3e36ea4` (runtime tests/probes not executed), the `/api/v1` route audit (`E-090`) found session and write `Origin`+CSRF checks on authenticated routes (public `health`, `bootstrap`, and `login` enforce intentionally distinct boundaries at `api.rs:539-548,581-622`), SQL values are bound (`IN` via JSON), FTS5 stays synced on insert/rename/delete, `wire.rs`/`xzver.rs`/`yenc.rs`/`extent.rs`/`legacy.rs` and ZIP/TAR/RAR4/7z parsers showed no `F-050`-style loop, `message-index` verifies hash collisions, `unsafe` outside `F-024`/`E-073` showed no new defect, lock ordering showed no deadlock cycle in read paths, `worker_broker` kills before pipe join, `video_tools_windows` caps 4 scratch slots, vault crypto uses ChaCha20-Poly1305 with fresh nonces, FFmpeg args are typed, and frontend rendering showed no `dangerouslySetInnerHTML`. `probe.rs`, `playback.rs`, and full runtime/fault behavior remain outside this static statement.

## Detailed audit conclusions by area

Exact owner, maturity, disposition, evidence IDs, finding links, and limitations for all 58 areas live in [AUDIT_COVERAGE.csv](AUDIT_COVERAGE.csv).

- **Tier 1 — Foundations (`01`–`10`):** Core architecture (`04`) and stack (`05`) remain sound under ADR-003. Key weaknesses sit in data integrity (`06`: `F-002, F-003, F-023, F-051, F-052, F-053, F-054, F-058`), security/privacy (`07`: `F-038`–`F-040, F-042, F-045, F-070`–`F-075`), protocol/PAR2/NZB bounds (`08`: `F-009, F-018, F-019`), algorithmic complexity/exactness (`09`: `F-006, F-020, F-055, F-056, F-060`), and blocked runtime tests (`10`: `F-011`).
- **Tier 2 — Product & UX (`11`–`17`):** Strong baseline, but critical defects sit in destructive consent (`16`: `F-012, F-014, F-032, F-078`), policy parity (`13`: `F-013, F-033`), domain accuracy (`14`: `F-035, F-083, F-086`), viewer/pending continuity (`11`: `F-034, F-048, F-082`), live accessibility (`12`: `F-049`), and non-UTF-8 NZB decoding (`17`: `F-047`).
- **Tier 3 — Performance, Scalability & Reliability (`18`–`26`):** Major gaps are shutdown waits (`18`: `F-067`), pre-admission aggregate threads & watch starvation (`19`: `F-005, F-030, F-031, F-084`), copy-hash lock holds / permit lifetime / Range auth / playback seek & EOF (`20`: `F-028, F-029, F-061, F-064, F-068, F-080, F-081, F-085`), branch offset drift & NZB watch scope (`21`: `F-007, F-057, F-069`), NZB buffering & `publish_stage` (`22`: `F-008, F-027, F-065`), download reserve (`23`: `F-010`), block/publish races, stuck jobs, loops & naming (`24`: `F-015, F-062, F-066, F-077`), recovery isolation (`25`: `F-025, F-026, F-063`), and Tier B WAL swap safety (`26`: `F-001`).
- **Tier 4 — Engineering & Maintainability (`27`–`32`):** Issues are `find_part_marker` panic (`27`: `F-004`), RAR5 infinite loop (`27`: `F-050`), VFS alignment (`27`: `F-024`), Tier A settings validation (`30`: `F-022`), native input provenance (`29`: `F-043`), `release.yml`/`ci.yml`/validator gating (`31`: `F-017, F-046`), and doc/evidence-gap lag (`32`: `F-037`).
- **Tier 5 — Deployment & Operations (`33`–`40`):** Risks are installer overlaps (`34`: `F-016`), container stop-grace/readiness (`37`: `F-041`), filename logging & rotation accounting (`35`: `F-045`), artifact-level license review & native approval policy (`39`: `F-044`), Windows single-instance / `--quit` diagnostics (`39`: `F-076`), and blocked release qualification (`40`: `F-011`).
- **Tier 6 — Holistic Synthesis (`41`–`44`):** Area `42` retains ADR-003; Area `43` challenges **10 of 32** mandatory `met` claims plus `CFW-006` and flags `F-086` (`CFW-012`); Area `44` reflects multi-family static triangulation (Gemini + Codex + Claude Code).
- **Tier 7 — Existing Implementation (`45`–`50`):** `legacy.rs` active; hybrid store library/benchmark only; doc drift in `F-037`; production telemetry unavailable (`50`: `unknown`).
- **Tier 8 — Unfinished Builds (`51`–`58`):** 303 `none` entries reflect mostly unrecorded evidence rather than unbuilt features. Area `58` defines the **13-package roadmap (`WP-001`–`WP-013`, with `WP-013` ahead of `WP-012`)**.

## Cross-domain synthesis

Six structural root causes explain most of the 86 findings:

1. **Duplicated policy evaluation:** Browse queries, `eligible_members` (`F-013`), `sets_of_file` (`F-071`), `export_nzb` (`F-014`), `block_file_handler`/`BlockCleanup` (`F-012`, `F-015`), `add_exception` (`F-078`), `scope_new_count` (`F-086`), and Range/playback/thumbnails (`F-029`, `SEC-007`) each enforce different subsets of predicate, exception, session, and timing rules.
2. **Duplicated projection maintenance:** `file_groups` is updated both by migration 0014 SQLite triggers (`0014_scale_catalog.sql:129-138`) and trigger-bypass `crawl_ingest.rs`/`rejoin.rs` (`F-003`).
3. **Inconsistent database replacement guarantees:** Manual compaction tracks interrupted state files and rolls back cleanly; Tier B restore (`lifecycle.rs`) removes live WAL/SHM before rename without state (`F-001`), omits `message_index_owner` rotation (`F-002`), and `message-index` does not rebuild on runtime read corruption (`F-054`).
4. **Count-based instead of resource-weighted admission:** Multiple subsystems lack resource-weighted admission or timeouts: pre-admission threads (`F-005`), aggregate NZB bytes (`F-008`), PAR2 simultaneous matrices (`F-009`), resumed/concurrent download reserves (`F-010`), blocking decode permit lifetimes (`F-028`), premature `HANDLERS` permit acquisition (existing cap 128) with no body timeout (`F-070`), and watch backlog fairness (`F-084`).
5. **Divergent completion, retry, and documentation ledgers:** `PLAN_AMENDMENTS_v21.1.md`, `DATA_MODEL.md`, `SECURITY_MODEL.md`, `DEPLOYMENT.md`, `README.md`, `security-and-dependencies.yaml:12`, `test_matrix.yaml` (`par2_repair_shipped: false`), `release.yml`/`ci.yml`/`validate_traceability.py`, and frontend pending loops (`F-034`, `F-037`, `F-017`) evolved independently from runtime code.
6. **Duplicate cleanup, filter, and lifecycle paths without shared contracts:** Manual prune vs automatic `group_removal` (`F-052`, `F-053`, `F-055`, `F-058`), `automatic_destinations` vs `presets::safe_name` (`F-077`), `App.tsx` vs `DetachedViewer.tsx` (`F-079`), and in-handler vs middleware authentication (`F-070`) repeatedly diverge on edge cases.

**Protections worth retaining:** SQLite `WAL` + `synchronous=FULL` + `foreign_keys=ON` + `trusted_schema=OFF`, OS-sandboxed `media-worker` and FFmpeg confinement (`E-040`), `Host`/`Origin`/CSRF + Argon2id floor + `__Host-` cookies (`E-034`), TLS 1.2/1.3 cert/hostname validation, checked yEnc decoding, decoupled crawl pipeline, independent query oracle & NNTP simulator, and ADR-003.

## Prioritized remediation and development roadmap

Complete work packages, exact prerequisites, external gates, effort ratings, and acceptance criteria are in [REMEDIATION_ROADMAP.md](REMEDIATION_ROADMAP.md). All **70 mandatory findings** are assigned uniquely once across **13 work packages (`WP-001`–`WP-013`, with `WP-013` inserted ahead of final release-authorization `WP-012`)**:

1. **WP-001 (Immediate, L):** Restore runnable Windows/Linux tests, classify all 72 frontend failures, and run `cargo-deny` (`F-011`).
2. **WP-002 (Immediate, XL):** Parser panic, RAR5 loop, explicit block consent, `eligible_members`/`sets_of_file` parity, NZB export auth/disclosure, block/publish race (`F-004, F-012, F-013, F-014, F-015, F-050, F-071`).
3. **WP-003 (Immediate, XL):** Tier B restore atomicity, download 256 MiB reserve, installer overlap guards (`F-001, F-010, F-016`).
4. **WP-004 (Foundation, L):** `message-index` owner token rotation & SST corruption rebuild, `GROUPS_OF_SEGMENT` metadata, `query.rs` approval/compat (`F-002, F-003, F-046, F-054`).
5. **WP-005 (Early Gate, M):** Fail-closed `release.yml` gate requiring substantive CI or approved equivalent-tree provenance, artifact binding, mandatory + activated-conditional qualification, and failure on skipped/pending/blocked checks (`F-017`).
6. **WP-006 (Ledger, M; prereq `WP-004` for closure, start scope/docs immediately):** Reconcile amendments, docs, stale `SEC-001` gap, rollback instructions, and `par2_repair_shipped` (`F-037`).
7. **WP-007 (Admission, L):** Pre-admission aggregate worker pool/queue/numeric memory caps (`F-005`).
8. **WP-008 (Scale & Interchange, XL):** 1M-key tally completeness, branch snapshot generations, NZB streaming/admission/cap parity, bare-`&` scan, PAR2 ~8 GiB matrix + `MIN_STRIPE` admission (`F-006, F-007, F-008, F-009, F-018, F-019`).
9. **WP-009 (Reliability, Concurrency & Naming, XL; 3 internal milestones):** Recovery (`F-022, F-025, F-026, F-063`), Concurrency & locks (`F-023, F-024, F-030, F-061, F-062`), Media auth & naming (`F-027, F-028, F-029, F-077`).
10. **WP-010 (UX, Viewer & A11y, XL):** Group-removal protection reasons, threaded off-top selection, pending loops + `file_blocked` SSE, duplicate `SameSource`, saved-search envelope, seek/EOF/preview continuity, duplicate-key triage, rendered WCAG 2.2 AA (`F-032`–`F-036, F-048, F-049, F-080`–`F-082`).
11. **WP-011 (Security, Shutdown, Ops & Supply Chain, XL):** exFAT separation, vault-key templates + `.providers-*.tmp` cleanup, loopback cookie isolation, 11 protected pre-body auth + 2 bounded session-establishing routes, `SYS_prlimit64` filter, login throttle availability, bounded shutdown (`F-067` before `F-041`), `file_opener.rs` identity, native provenance, native license-approval policy + legal review, diagnostic path redaction/rotation (`F-038`–`F-045, F-067, F-070, F-072`–`F-074`).
12. **WP-013 (Catalog Query, Prune, Exceptions, Watches & Collections, XL):** Balanced OR tree, password orphan cleanup/rejoin, prune processed-only ranges/reader preview/`removed * 3 > remaining` FTS/structural rules, `add_exception` validation, NZB/set/fair watches, and `CFW-012` collection count/checkpoint correctness (`F-051, F-052, F-053, F-055, F-057, F-058, F-078, F-083, F-084, F-086`).
13. **WP-012 (Final Release Qualification, XL):** Account for all 411 matrix rows, execute and pass every applicable check including all ten external checks, document each justified conditional deferral, satisfy ADR-002 1B-scale/7-day endurance & `blockers.json` gates, and issue candidate/digest-bound authorization consumed by `WP-005`.

**Planned non-blocking backlog (16 findings):** `F-020`, `F-021`, `F-031`, `F-047`, `F-056`, `F-059`, `F-060`, `F-064`, `F-065`, `F-066`, `F-068`, `F-069`, `F-075`, `F-076`, `F-079`, `F-085`.

## Requirements and release gates

Baseline `validate_traceability.py` passed structurally (`401` reqs, `411` checks, `0` errors; `396` mandatory + `5` conditional: `QA-019`, `MRC-025`, `CFW-006`, `CFW-018`, `CFW-020`). All `401` registry `evidence_paths` are empty and all `411` matrix `evidence_path` values are `null`. **Matrix status:** `396 pending / 10 blocked_external_env / 5 deferred_conditional / 0 passed`.

### Reopening ledger (10 of 32 mandatory `met` claims challenged)

> Note: The adjusted **`22 met / 71 partial / 303 none`** figure is an **audit judgment**, not an updated repository status.

| Req | Original evidence | Contradicting finding(s) | Missing proof / control | Closure WP |
|---|---|---|---|---|
| `DAT-001` | `storage-and-browsing.yaml` | `F-002`, `F-054` | Divergent restore token rotation & SST corruption rebuild tests | `WP-004` |
| `DAT-022` | `storage-and-browsing.yaml` | `F-001`, `F-022`, `F-023`, `F-025`, `F-026`, `F-052`, `F-062`, `F-063` | Fault-injected restore, Tier A validation, checkpoint/removal/intent/job-end recovery | `WP-003`, `WP-009`, `WP-013` |
| `SEC-007` | `security-and-dependencies.yaml:29-34` | `F-029` | Delayed thumbnail delivery omits session check (`api.rs:1219,1257,3110-3120`); production Range bypasses 250 ms timer | `WP-009` |
| `SEC-008` | `security-and-dependencies.yaml` | `F-014`, `F-029` | Final export/stream revocation revalidation | `WP-002`, `WP-009` |
| `SEC-014` | `security-and-dependencies.yaml` | `F-004`, `F-008`, `F-009`, `F-018`, `F-050`, `F-070`, `F-072` | UTF-8 subject, RAR5 loop, NZB/PAR2 admission, pre-body timeouts, `prlimit64` filter | `WP-002`, `WP-008`, `WP-011` |
| `SEC-018` | `security-and-dependencies.yaml` | `F-012` | Explicit keep vs `auto_delete_on_block` consent matrix | `WP-002` |
| `SEC-020` | `security-and-dependencies.yaml` | `F-012`, `F-013`, `F-071` | Shared predicate/exception parity across `eligible_members` & `sets_of_file` | `WP-002` |
| `DEP-005` | `security-and-dependencies.yaml:128-131` | `F-044` | `--extra` native manifests bypass license-approval policy (`generate_third_party.py:103-126`) | `WP-011` |
| `DEP-016` | `security-and-dependencies.yaml` | `F-037`, `F-043`, `F-044` | Artifact-level static-link SBOM & provenance completeness | `WP-006`, `WP-011` |
| `CFW-013` | `accounts-watches-and-presets.yaml:38-46` | `F-035` | Exact-source canonical segment composition vs proxy overlap | `WP-010` |

**Retained with explicit follow-up (8 other intersecting mandatory `met` reqs):** `DAT-002` (local article numbering separate from `F-003`), `NNT-017` (yEnc/extent bounds separate from `F-004`), `SEC-005` (auth required pre-query; `F-040`/`F-070`/`F-074` require follow-up), `SEC-006` (Host/Origin enforced; `F-074` browser isolation follow-up), `SEC-015` (containment enforced; `F-024` alignment & `E-088` ACL follow-up), `DEP-004` (project GPL-3.0-or-later declared; third-party notices in `F-044`), `DEP-015` (Cargo/npm lockfiles present; native provenance in `F-043`), `DEP-018` (CI regression exists; `F-017` publication bypasses gate; confirm whether dedicated dependency-upgrade suite is required).

### Release-gate table (including 10 `blocked_external_env` matrix checks & `blockers.json`)

| Gate | Status | Named deliverable / blocker |
|---|---|---|
| Mandatory evidence & matrix (`396` / `411`) | **Fail** | `0 passed` matrix checks; close 70 mandatory findings and record exact-revision pass evidence. |
| Conditional `CFW-006` (`par2_repair_shipped`) | **Fail (contradiction)** | Enable flag + pass active checks, or exclude PAR2 from release build. |
| External matrix checks (`10 blocked_external_env`) | **Blocked** | Execute and archive passes for `AID-037`, `CFW-029`, `EFM-035`, `QA-004`, `QA-017`, `QA-022`, `QA-023`, `SRL-013`, `SRL-015`, `SRL-035`. |
| Scale & endurance (`ADR-002:3-8`, `PRD-012`) | **Blocked** | Local <=1M qualification plus dedicated 1B-article multi-TB NVMe / 7-day endurance & physical power-loss rig (`blockers.json`). |
| Real NNTP & hardware (`blockers.json`) | **Blocked** | Paid NNTP provider soak; live SuperGreen Unraid host & Intel Quick Sync `/dev/dri/renderD*`; Linux ARM64 untested (`DEPLOYMENT.md:204`). |
| Signing, GHCR & legal (`blockers.json`) | **Blocked / Unverified** | Authenticode & Cosign production keys; live GHCR check (repo docs `docker-compose.yml:3` mark image not published yet); counsel legal review. |
| Accessibility & usability (`F-049`, `blockers.json`) | **Blocked** | Human usability cohort + live browser/WebView2 Playwright/axe-core + manual AT/screen-reader reports. |

**Release assessment:** `not_ready`.

## Verification record

Commands and observations recorded below (baseline `3e36ea4` Parent runs, separately attributed Claude Code Deep-Dive D host ACL observation, and post-edit trusted report validation; zero application files changed):

| Command | Tool versions | Observer | Exit | Result |
|---|---|---|---|---|
| `python -B scripts/validate_traceability.py` | Python 3.15.3 | Parent | 0 | PASS — 401 reqs, 411 checks, 0 errors; 396 mandatory: 32 met, 61 partial, 303 none (`E-001`). |
| `python -B scripts/audit_lockfiles.py` | Python 3.15.3 | Parent | 0 | PASS — printed `407` distinct Cargo package names (`431` `Cargo.lock` package records) and `167` npm entries; 0 banned AI/copyleft deps (`E-002`). |
| `cargo fmt --check` | Rust 1.99.1 | Parent | 0 | PASS (`E-003`). |
| `cargo build --workspace --bins` | Rust 1.99.1 | Parent | 0 | PASS (`E-003`). |
| `cargo clippy --workspace --all-targets -- -D warnings` | Rust 1.99.1 | Parent | 0 | PASS (`E-003`). |
| `cargo test --workspace --no-fail-fast` | Rust 1.99.1 / MSVC | Parent | 101 | FAIL — `os error 1455` paging file too small during parallel compile (`E-004`). |
| `cargo test --workspace --no-fail-fast --jobs 1` | Rust 1.99.1 / MSVC | Parent | 101 | FAIL — `LINK : fatal error LNK1140` PDB limit linking `video_stills` (`E-004`). |
| `cargo deny --version` | Cargo | Parent | 101 | Not installed locally (`E-006`). |
| `npm --prefix frontend run build` | Node v26.15.1 | Parent | 0 | PASS (`E-005`). |
| `npm --prefix frontend run test` | Node v26.15.1 | Parent | 1 | FAIL — 9 failed / 31 passed files (72 failed / 473 passed); `localStorage` undefined warning; duplicate keys `301`/`302` (`E-005`). |
| `npm --prefix frontend audit --omit=dev --json` / `--json` | Node v26.15.1 | Parent | 0 | PASS — 0 prod, 0 dev vulnerabilities (`E-005`). |
| Read-only host ACL query (`BinDiggity.MediaWorker`) | Windows 11 x86-64 | Claude Code Deep-Dive D | n/a | Observed persistent AppContainer profile folder granting full inherited access to container SID; confined write not tested; exact command string not archived verbatim (`E-088`). |
| `validate_report.py --scope full` (trusted external copy) | Python 3.15.3 | Parent | 0 | PASS — `Report structure valid.` (structural checks only). |

## Outstanding decisions and residual risks

### Owner decisions required

1. **`DEC-002` operational defaults** (login throttle, session expiries, caches, scan cadence, backup retention).
2. **Block deletion consent (`F-012`):** Confirm explicit keep wins over `auto_delete_on_block`.
3. **Archive-password export (`F-014`):** Default include/omit policy for shared archive passwords in exported NZBs.
4. **Group removal (`F-032`):** Whether ordinary retained disk files stay managed after group removal.
5. **PAR2 release scope (`F-037`):** Ship and qualify `CFW-006` (`par2_repair_shipped: true`) or remove from release builds.
6. **Saved searches (`F-036`):** Expand envelope to include phrase/branch/group or formally narrow scope.
7. **Exception pairing (`F-078`):** Refuse unsupported rule/exception pairs or implement full cross-kind support (incl. `membership` on `real_set` in browse).
8. **Watches & collections (`F-057`, `F-083`, `F-086`):** Confirm supported watch scopes (NZB/set/set-tag), `HomeView` overlapping-collection counting semantics, and `CFW-012` undo/backfill scope.
9. **Legacy NZB encodings (`F-047`) & backup encryption (`F-039`, `F-073`):** Supported charset list and operator-vs-product encrypted backup expectations.
10. **Hybrid store (`ADR-003`):** Reconfirm deferral unless mixed-load measurements trigger reopening criteria.

### Residual risks & external gates

- **Unverified runtime behavior:** Findings grounded in static inspection (`E2`) require regression reproduction once `WP-001` restores executable Windows/Linux suites.
- **Scale & endurance:** ADR-003 documents 100M synthetic articles (~400 B/article; cold filtered counts 209–287 s); ADR-002 limits local qualification to <=1M scale. 1B-article scale, `message-index` rebuild time on huge DBs, and 7-day / 15+ connection live crawls remain blocked (`E-046`, `E-050`).
- **Platform, security & legal:** WebView2 network switches (`msOneAuthWAM`), physical exFAT removal/cross-account access, confined Windows worker profile writes (`F-075`), Linux ARM64 (`DEPLOYMENT.md:204`), live Unraid deployment, Linux Landlock/seccomp runtime verification, and artifact-level GPL/LGPL corresponding-source legal review remain pending (`E-050`–`E-052`).

## Final independent review and conclusion

- **Actual reviewers:** Three distinct model families participated: Parent (Gemini Neon High), four headless read-only Codex specialists (`A`–`D`) across Waves 1–5 (`dvortsis` primary profile, one authorized switch to a single authorized secondary Codex profile for Phases 3–4, restored to `dvortsis` for Area `58`), four headless read-only Claude Code Opus 5.6 specialists (`A`–`D`) for the targeted deep-dives and Disproof Gate cross-checks, and a 3-round collaborative Codex (`dvortsis`) review/validation pass (full sessions and outcomes in [specialists/cross-check.md](specialists/cross-check.md)).
- **Key collaborative review changes:** Added `F-086`/`E-091` (`CFW-012`), corrected `F-009` peak PAR2 arithmetic to **8 GiB + `MIN_STRIPE` floor**, expanded `F-017` (`ci.yml` skip + `validate_traceability.py` gaps), reversed `F-041`→`F-067` (preventing a cycle when aligning closure order), promoted `F-067`, `F-073`, `F-074`, `F-083`, `F-084` to `before_release`, reopened `SEC-007` and `DEP-005` (`10` total reopened `met` claims → `22/71/303`), corrected `E-002` (`431` `Cargo.lock` records / `407` names), `F-012` (`CategoryDialogs.tsx:116`, defaulted `bool`), `F-039` (Compose secret file vs Unraid env), `F-049` (`E5`), `F-075` (`E2` + `E-092`), `E-009`, `E-042`, `E-061`, `E-064`, `E-069`, `E-072`, `E-079`, and replaced all 41 capped `E-007`–`E-049` headings.
- **Independence limitation (`limited`):** Multi-family static triangulation (Gemini, Codex, Claude Code) strengthens confidence substantially, but each specialist wave shared one model family, D self-reinspected D-origin claims in Area `44` (mitigated by `C→D`), 17 of 36 original deep-dive additions were self-reviewed only, and runtime/external verification was unavailable.
- **Code changes:** `none` (only `audit-report-2026-12-26/` modified; pre-existing `debug.log` and `frontend/debug.log` untouched and excluded).
- **Next action:** Execute `WP-001` alongside code work on `WP-002`, `WP-003`, `WP-005`, and independent `WP-006` scope/doc tasks, resolve owner decisions, and execute exact-revision matrix checks before lifting the `not_ready` hold.
