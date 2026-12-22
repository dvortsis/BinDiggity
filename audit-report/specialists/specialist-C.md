# Specialist C report — BinDiggity comprehensive audit (AUD-2026-12-22)

## 1. Baseline, mode, scope

- **Baseline:** `/home/user/BinDiggity`, commit `1744f77` (branch `claude/project-thread-x3qs1z` == `main`), clean tree.
- **Execution mode:** Active development / late pre-release. Read-only audit; the only file written is this report.
- **Assigned IDs:** 10, 18, 19, 20, 22, 23, 24, 25, 26, 35, 40, 41, 48, 55.
- **Scope inspected (opened and read):**
  `crates/desktop/src/{main.rs,lib.rs,worker_broker.rs,worker_linux.rs,worker_tests.rs(part)}`,
  `crates/server/src/{lib.rs,sse.rs,range.rs,static_ui.rs,worker.rs}`, `crates/server/src/api.rs` (router, AppState, health, query entry, media, thumbnail, downloads, jobs enqueue, groups, directory sync, storage/backup/maintenance, switches, profile, auth middleware, policy sync),
  `crates/engine/src/retrieval/mod.rs`, `media/mod.rs` (1–480), `downloads/mod.rs`, `nntp/{mod.rs(pool, client, errors, block),wire.rs}`, `reconstruction/yenc.rs` (decoder), `jobs/{mod.rs(claim/fail/reconcile),coordinator.rs(profile, switches, breaker),crawl.rs(session/run/writer)}`,
  `storage/{intents.rs,lifecycle.rs(Tier A/B, tests),credentials.rs(build_provider_pools)}`, `storage/hybrid_backup.rs` (API surface only), `catalog/{repository.rs(open, lock, reader pool, checkpoint),maintenance.rs(run_maintenance)}`,
  `crates/media-worker/src/main.rs` (entry), `.github/workflows/ci.yml`, `Dockerfile`, `docker-compose.yml`, `rust-toolchain.toml`, `tests/` tree, `docs/DEPLOYMENT.md` (backup/restore, pause), `docs/orchestration/checkpoint.md`, `docs/acceptance/{QUALIFICATION_REPORT.md,test_matrix.yaml}`, `docs/decisions/ADR-002` (budgets), `scripts/validate_traceability.py`, master plan §19 budget lines (1127–1138), line 984 (observability), `git log` (55 commits, read-only).
- **Exclusions / not reviewed in depth:** `catalog/hybrid_*.rs`, `lazy_singleton.rs`, `lookup_tickets.rs`, `published_cut.rs`, `crates/cold-store` (not wired into the production binary — see C-13/C-15; only wiring was verified), `policies/mod.rs`, `nzb`, `archives`, Windows-only code paths (`worker_windows.rs`, `windows_acl.rs`, `bootstrap.rs`), frontend internals beyond SSE/job/thumbnail wiring, individual test bodies beyond sampling. Auth/CSRF/sandbox internals belong to specialists B/D.
- **Commands run (all read-only):** `cat/sed/grep/find/wc`, `git log --oneline`, `git show --stat HEAD` (no cargo/npm/docker, per packet).
- **Parent-collected evidence used (not run by me):** `/tmp/audit/fmt.log` (`FMT_RC=0`), `fe_test.log` (158/158), `trace.log` (401/411 structural), and `/tmp/audit/test.log` (`cargo test --workspace`, Linux container, completed 03:01 UTC, **`TEST_RC=101`**). Result by target: cold-store 14/14, contracts 3/3, engine lib 183/183, `phase1_unlimited_gate` 4/4, `phase6_qualification_suite` 7/7, `unlimited_articles_fault_suite` 9/9, media-worker 1/1, nntp-sim 2/2, oracle 1/1, server lib 4/4, phase2 4/4, phase3 1/1, phase5 11/11, `phase6_static_ui_gate` 2/2, phase7 4/4 — **passed**; **11 failed**: desktop lib 4 of 6 (`worker_broker::tests::*`), `phase1_vertical_gate` 1 of 2, `phase4_media_downloads_gate` 1 of 3, `phase6_e2e_provider_auth_gate` 4 of 7, `phase6_revocation_and_race_gate` 1 of 2. Every failure is the same cause — a missing prebuilt binary (`missing …/target/debug/bindiggity-app|bindiggity-media-worker: run cargo build --workspace --bins`, or `Os { code: 2, NotFound }` on spawn) — see **C-21**. `clippy.log` was still compiling at report time (no result).

## 2. Summary

The engine's lower layers are careful (bounded NNTP wire I/O with timeouts, leased/crash-safe crawl writer, fsync+link publication, online-backup-API snapshots, sandbox worker with deadline+kill+reap). The weaknesses are concentrated at the **integration/operational layer of the production binary**:

1. The download intent journal's recovery routine is **never called outside tests**, and the publish error path leaves staged files behind (C-01).
2. **No logging backend exists** — `tracing` macros go nowhere, three `eprintln!` calls are the whole operational log (C-02).
3. Retrieval is **whole-file-in-RAM with a hard 128 MiB ceiling for both preview and download**, tears down the NNTP connection after every segment, fetches segments serially, and has no concurrency/byte admission control (C-03, C-04, C-05).
4. The job runner is **strictly serial**; the resource-profile limits, 6 of 9 automation switches and the circuit breaker are stored and displayed but **consumed by nothing** (C-06).
5. Transient failures retry **immediately with no backoff**; graceful shutdown does not stop a running job (C-07, C-08).
6. Almost every HTTP handler runs blocking SQLite / fsync / directory walks **on the async runtime** (C-09).
7. QA evidence: CI is Windows-only (Linux sandbox + Docker image never run in CI); the acceptance matrix has **396/411 checks `pending` with `evidence_path: null`** while the report says "Qualified"; the live SQLite path misses the plan's own p95 budgets in the project's own 1M benchmark (C-10, C-11, C-12).

8. **Parent-run `cargo test --workspace` fails 11 tests on a clean tree** because the suites need binaries that `cargo test` does not build, and CI has no build step either (C-21).

Counts: 3 High, 11 Medium, 6 Low. No Critical.

## 3. Per-area coverage

| ID | Area | Applicability | Maturity | Disposition | Key evidence | Findings |
|---|---|---|---|---|---|---|
| 10 | Testing / QA strategy | Applicable | Implemented, uneven | Reviewed, findings recorded | `.github/workflows/ci.yml:9`; `docs/acceptance/test_matrix.yaml` (396 pending); `tests/{integration,fixtures}/.gitkeep`; no `#[ignore]` anywhere; 51 integration tests in 12 files | C-10, C-11, C-15, C-19, C-21 |
| 18 | Performance / throughput | Applicable | Implemented; live path unqualified at scale | Partially reviewed (static + documented benchmark; nothing re-measured) | `retrieval/mod.rs:9,69,113`; `checkpoint.md` benchmark table; plan 1127–1128 | C-03, C-04, C-09, C-12, C-18 |
| 19 | Scalability / capacity | Applicable | Partial (hybrid cutover deferred) | Partially reviewed | `checkpoint.md` "Deferred Items"; `desktop/main.rs:139-140` | C-03, C-12, C-13 (planned) |
| 20 | Resource mgmt / scheduling | Applicable | Partial | Reviewed, findings recorded | `server/worker.rs:377-455`; `jobs/coordinator.rs:63-100,396`; `media/mod.rs:260-300`; `api.rs` handlers | C-05, C-06, C-09, C-16 |
| 22 | Retrieval / processing / caching | Applicable | Implemented (in-memory only) | Reviewed, findings recorded | `media/mod.rs:62-73,260-330`; `range.rs:246-420`; `static_ui.rs:54` | C-03, C-04, C-05, C-17, C-18 |
| 23 | Storage / resource lifecycle | Applicable | Partial | Reviewed, findings recorded | `storage/intents.rs:118-153,165-200`; `lifecycle.rs`; `maintenance.rs:751-760` | C-01, C-14, C-18 |
| 24 | Edge cases / failure modes | Applicable | Implemented | Reviewed, findings recorded | `range.rs:113-164`; `yenc.rs:90-178`; `nntp/wire.rs:10-12` | C-17, C-20 |
| 25 | Fault tolerance / recovery | Applicable | Partial | Reviewed, findings recorded | `intents.rs:282`; `jobs/mod.rs:250-276,482-533`; `server/lib.rs:105-117` | C-01, C-07, C-08 |
| 26 | Backup / DR | Applicable | Partial (Tier A restore only; Tier B manual; hybrid unwired) | Reviewed, findings recorded | `lifecycle.rs:341-432,830`; `api.rs:2694-2745`; `DEPLOYMENT.md:110-134` | C-14, C-13 |
| 35 | Observability / logging | Applicable | Not implemented | Reviewed, findings recorded | grep `tracing_subscriber` = 0 hits; `server/worker.rs:446,456,567`; `crawl.rs:610`; `cold-store/store.rs:260` | C-02, C-16 |
| 40 | Production readiness | Applicable | Pre-release | Reviewed, findings recorded | `QUALIFICATION_REPORT.md:3`; `test_matrix.yaml`; `ci.yml` | C-02, C-10, C-11, C-12, C-21 |
| 41 | End-to-end integration | Applicable | Journey wired; several subsystems test-only | Reviewed, findings recorded | journey trace §6; `reconcile_intents` callers; `MediaRegistry` inserts | C-01, C-06, C-15 |
| 48 | Historical defects / regressions | Applicable (limited history) | n/a | Partially reviewed — only `git log` (55 commits) and review IDs in `checkpoint.md`; no issue tracker, incident log or flaky-test record exists | `git log`; HEAD = 418 files / +33,883 lines in one commit | C-19 (note) |
| 55 | Temporary implementations | Applicable | — | Reviewed, findings recorded | grep TODO/FIXME/todo!/unimplemented! = 0 hits in `crates/` and `frontend/src`; `server/lib.rs:18-25`; `desktop/lib.rs:25`; `range.rs:39-82` | C-06, C-15 |

## 4. Findings

### C-01: Download intent-journal recovery is never run in production; failed publishes leak `.inflight` staging files
- Primary audit ID / related IDs: 25 / 23, 41
- Type / severity / confidence / evidence class: Defect / **High (P1)** / high / E2
- Affected requirements, components, platforms and implementation maturity: download durability ("Download integrity" invariant in `QUALIFICATION_REPORT.md`), `crates/engine/src/storage/intents.rs`, `crates/server/src/api.rs` startup, all platforms; implemented but unwired.
- Observed condition:
  - `FilesystemIntentManager::reconcile_intents` (`crates/engine/src/storage/intents.rs:282`) is called only from tests: `crates/server/tests/phase1_vertical_gate.rs:1042`, `crates/engine/src/storage/tests.rs:181`, `crates/engine/tests/phase6_qualification_suite.rs:444,449`. No call exists in `crates/server/src` or `crates/desktop/src`. Startup (`AppState::new` `api.rs:68-96`, `attach_storage_and_pools` `api.rs:98-114`) reconciles jobs and pending local deletions only.
  - `publish` (`intents.rs:118-153`) inserts a `staging` row, creates `downloads/.inflight/<uuid>`, and on any error from `stage_and_publish` only calls `record_error`, which for transient I/O/SQL errors does nothing (`intents.rs:272-280`, comment "leave the durable intent retryable"). The staged file is **not removed** on that path, and each job retry creates a new UUID.
- Expected condition and source of expectation: interrupted publications are finalized or abandoned and their staging residue removed at startup (the tested crash cases A/B/C in `storage/ntfs_hardlink.rs:651-731` and Phase 1/6 gates assert exactly this, but via a direct call).
- Evidence references and reproduction steps: static. Reproduce (disposable root): start a download, kill the process during `write_all`/before `finish`; restart; observe `downloads/.inflight/<uuid>` and a `filesystem_operations` row stuck in `staging`/`publishing`. Or fill the volume: each of the 3 attempts leaves a partial file.
- Impact, likelihood/exposure and preconditions: (a) orphan staging files of up to 128 MiB each accumulate with no reclamation path — a full-disk failure makes itself worse on every retry; (b) a crash after `link()` but before the catalog commit leaves a real file at the destination with no `local_copies` row; the retried job then hits the no-clobber link and fails permanently as `ExternalFileConflict` → `UserOrConfigAction` (`server/worker.rs:632-636`) against a file the app itself wrote; (c) `filesystem_operations` rows never reach a terminal state. Likelihood: any unclean stop during a download (see C-08: every `docker stop` during a job is unclean) or any ENOSPC.
- Root cause: recovery was verified at engine level; the server integrator never added the startup call. Error-path cleanup omitted.
- Simplest recommended remedy:
  1. In `AppState::attach_storage_and_pools` (`api.rs:98`), after `recover_pending_local_deletions`, call `FilesystemIntentManager::new(&root, &self.catalog).reconcile_intents()?` (still under `lock_claims`).
  2. In `publish`, when `stage_and_publish` fails with a non-conflict error, best-effort `staging.remove(&op.id)` (identity-checked, as `cleanup` does) and set state `abandoned`.
  3. Optionally restrict the reconcile scan to non-terminal rows plus rows whose staging leaf exists, so startup stays O(pending).
- Alternatives and tradeoffs: periodic reconcile job instead of startup — more moving parts, no benefit for a single-process app.
- Dependencies, migration/compatibility risks, relative effort: none; S.
- Acceptance criteria and verification procedure: a server-level test that builds `AppState` over a root containing (i) a `staging` row + partial file, (ii) a `publishing` row with linked destination, and asserts after `attach_storage_and_pools` that `.inflight` is empty, (ii) has a `finalized` `local_copies` row, and a failing writer (`Read` returning `Err`) leaves no staged file.
- Recommended disposition: fix now.
- Limitations / open questions: Windows link/identity behaviour not re-verified.

### C-02: No logging backend is installed — operational failures are invisible
- Primary audit ID / related IDs: 35 / 40, 25
- Type / severity / confidence / evidence class: Unexpected gap / **High (P1)** / high / E2
- Affected requirements, components, platforms and implementation maturity: master plan line 984 ("Error reports explain affected job… Bounded log retention… sanitized export"), all binaries.
- Observed condition: `tracing` is a workspace dependency (`Cargo.toml:47`; engine, server, cold-store) but there is **no `tracing_subscriber` (or any subscriber) anywhere** (repo-wide grep, 0 hits; not in `Cargo.lock` as a direct dependency of any crate). The only `tracing` calls are `crates/engine/src/jobs/crawl.rs:610` (`error!`) and `crates/cold-store/src/store.rs:260` (`debug!`) — both are no-ops. The entire runtime log surface is three `eprintln!` in `crates/server/src/worker.rs:446,456,567`. Errors are actively discarded: `step_once` maps claim errors to `()` (`worker.rs:397-398`) and the loop just sleeps 250 ms (`worker.rs:389-391`); media-worker stderr is `Stdio::null()` (`desktop/src/worker_linux.rs:40`); `main` returns `Box<dyn Error>` so a startup failure prints a single `Error: …` Debug line. `/api/v1/health` (`api.rs:370-403`) reports only SQLite version + catalog revision — nothing about the job runner, provider pools, credentials lock, disk reserve or last error.
- Expected condition and source of expectation: a single-user self-hosted server needs at least stderr logs for startup configuration, provider connection/auth failures, job lifecycle, recovery actions and persistence errors; plan line 984.
- Evidence references: files above.
- Impact, likelihood/exposure and preconditions: any field failure (provider TLS/auth error, lease loss, stuck runner, SQLite busy, sandbox failure) is undiagnosable from `docker logs`; the only trace is `durable_jobs.last_error`. Blocks credible production qualification and makes every other finding here harder to detect.
- Root cause: macros were adopted but the binary never initialised a subscriber.
- Simplest recommended remedy: add `tracing-subscriber` (fmt, env-filter features; MIT) to `crates/desktop`; in `main()` before `serve_application` install `tracing_subscriber::fmt().with_writer(std::io::stderr).with_env_filter(EnvFilter::try_from_env("BINDIGGITY_LOG").unwrap_or_else(|_| "info".into())).init()`. Replace the three `eprintln!` with `tracing::error!`; add `info!` at startup (mode, bind, data root, pool count, credentials_locked — never credentials), `warn!/error!` in `step_once` error arms, job start/finish/fail (job id, kind, failure class), reconcile counts, and `execute_pool_job` failures. Redaction rule: never log `Endpoint.credentials`, cookies, CSRF tokens or bootstrap nonce (none are currently formatted into any error type I read: `nntp::Error` variants carry no payload, `nntp/mod.rs:32-48`).
- Alternatives and tradeoffs: plain `eprintln!` everywhere (no new dependency) — workable but loses levels/filtering; the dependency must pass `scripts/audit_lockfiles.py`/`deny.toml`.
- Dependencies, migration/compatibility risks, relative effort: lockfile change; S–M.
- Acceptance criteria and verification procedure: starting the binary with an unreachable provider and enqueuing a crawl produces timestamped stderr lines for startup, job claim, failure class; a test greps captured output for absence of the configured password.
- Recommended disposition: fix now (minimal subscriber + key events); richer health/metrics before release.
- Limitations / open questions: log retention is delegated to Docker/OS; Windows desktop has no console when launched from a GUI shell — a rotating file under `<root>/runtime` may be needed (decision for owner).

### C-03: Preview and download are whole-file-in-RAM with an undocumented hard 128 MiB ceiling
- Primary audit ID / related IDs: 22 / 18, 19, 20
- Type / severity / confidence / evidence class: Design risk / Unexpected gap / **High (P1)** / high / E2
- Affected requirements, components, platforms and implementation maturity: core "download" and "preview" journeys; `crates/engine/src/retrieval/mod.rs`, `downloads/mod.rs`, `media/mod.rs`, `server/src/range.rs`.
- Observed condition: `MAX_IN_MEMORY_RETRIEVE_BYTES = 128 MiB` (`retrieval/mod.rs:9`); `retrieve_verified_file` rejects any file whose yEnc-declared size exceeds it (`retrieval/mod.rs:117-122`). The same function is the **only** retrieval path for downloads (`downloads/mod.rs:60`) and for media (`media/mod.rs:289`). The file is held as decoded segments in the `ExtentMap`, then copied to a second `Vec` (`retrieval/mod.rs:151-152`), then (downloads) written from a `Cursor` (`downloads/mod.rs:75-80`) or (media) served from `Arc<Vec<u8>>` (`range.rs:246-253`). `retrieve_verified_range` (segment-indexed partial retrieval, `retrieval/mod.rs:171`) exists but has no production caller (only `media/mod.rs` tests and `phase6_qualification_suite.rs:194`). The limit is not mentioned in `docs/DEPLOYMENT.md`, `QUALIFICATION_REPORT.md` or the deferred-items list (grep "128 MiB|MAX_IN_MEMORY" in `docs/` outside the plan: 0 hits).
- Expected condition and source of expectation: a Usenet *binaries* browser must download typical binaries (videos, archive volumes) — routinely larger than 128 MiB; plan line 486 ("reusable buffers… no in-memory full catalog") and the Range/seek budgets (plan 1066) presume streaming delivery.
- Impact, likelihood/exposure and preconditions: any file > 128 MiB fails with a `Persistence` error after its first segment is fetched; files near the cap cost ~2–3× their size in RSS per concurrent retrieval. High exposure for video content.
- Root cause: Phase 1/4 vertical-slice implementation never replaced by a spooled/streaming path.
- Simplest recommended remedy (staged):
  1. Immediately: document the limit (DEPLOYMENT.md known limitations), surface a specific error code (`file_too_large`) instead of generic `media_unavailable`, and reject at enqueue time using the catalog's known size.
  2. Downloads: stream each verified segment straight into the `.inflight` staging file with positional writes (the `ExtentMap` already knows each segment's range and CRC), hashing on a final sequential pass (the intent manager already re-hashes in `matches_digest`). Removes the cap for downloads with bounded memory (one segment per connection).
  3. Media: wire `retrieve_verified_range` behind `media_handler` for Range requests on indexed multi-segment files; keep whole-file only for small images.
- Alternatives and tradeoffs: raising the constant just moves the OOM point; mmap of a temp file is simpler than positional writes but needs temp-space accounting.
- Dependencies, migration/compatibility risks, relative effort: step 1 XS; step 2 M; step 3 M. Interacts with C-01 (staging cleanup) and C-05.
- Acceptance criteria and verification procedure: nntp-sim test downloading a synthetic 300 MiB multi-segment file with peak RSS bounded (< 64 MiB above baseline) and BLAKE3 match; Range request for the last 64 KiB of that file fetches only the covering segments (assert BODY command count in the sim).
- Recommended disposition: step 1 fix now; steps 2–3 before release (decision required on scope).
- Limitations / open questions: whether the owner considers >128 MiB out of scope for the current milestone; I found no such statement.

### C-04: Retrieval closes the NNTP connection after every segment and fetches segments serially
- Primary audit ID / related IDs: 18 / 22, 20
- Type / severity / confidence / evidence class: Defect (performance) / **Medium (P2)** / high (static) / E2
- Affected components: `crates/engine/src/retrieval/mod.rs::fetch_segment`.
- Observed condition: after a successful decode the leased client is explicitly `quit()` (`retrieval/mod.rs:68-70`), and also on a `SourceAbsent`/transient BODY miss (`:61`). `Client::quit` sets `ready=false` (`nntp/mod.rs:716-720`), so `Drop` does not return the session to `idle` (`nntp/mod.rs:275-288`). Every segment therefore pays TCP connect + TLS handshake + greeting + CAPABILITIES + AUTHINFO USER/PASS + optional COMPRESS (`nntp/mod.rs:156-218,320-370`). Segments are fetched one at a time in a `for` loop (`retrieval/mod.rs:113-114`), so a pool configured with N connections uses one.
- Expected condition: pooled sessions are reused (the pool and its `idle` list exist for that purpose; the crawl path reuses clients — `crawl.rs:872-896`) and segment fetch uses the pool's permitted parallelism.
- Impact: a 100 MiB file at ~750 KiB/segment ≈ 140 connections + logins in sequence; throughput is dominated by handshakes; providers commonly throttle or temporarily ban rapid reconnect/auth churn, which then surfaces as `TransientRemote`/`481/482` failures. Not measured (no cargo runs permitted) — magnitude is inferred, the per-segment teardown itself is verified.
- Root cause: likely a defensive "don't reuse a session after BODY" left from the vertical slice; `Block::next_line` already marks the client `ready` only after the terminating `.` (`nntp/mod.rs:965-988`), so reuse is safe.
- Simplest recommended remedy: delete the two `client.quit().await` calls on the success and soft-miss paths (drop returns the session to the pool when `ready`); then fetch segments with bounded concurrency (`futures::stream::iter(..).buffer_unordered(k)` or a `JoinSet`, `k = min(pool permits − 1, 4)`), inserting into the `ExtentMap` as they complete. Add a max idle age (e.g. drop idle sessions older than 60 s on `acquire`) so a stale pooled session does not burn an attempt.
- Dependencies, effort: none; S (reuse) + S–M (parallel fetch).
- Acceptance criteria and verification: nntp-sim test asserting one connection/AUTH for a 10-segment file with `max_connections=1`, and ≤ k for parallel; throughput benchmark before/after recorded.
- Recommended disposition: fix now (reuse); parallelism before release.
- Limitations: real-provider behaviour unverified (credentials are an external blocker).

### C-05: Media cache/admission gaps — 64–128 MiB files are re-downloaded for every Range request; concurrent retrievals are unbounded
- Primary audit ID / related IDs: 22 / 20, 18
- Type / severity / confidence / evidence class: Defect / **Medium (P2)** / high / E2
- Observed condition:
  - Payload cache budget is 64 MiB (`api.rs:80`). `Cache::insert` silently skips entries larger than the budget (`media/mod.rs:62-66`). Files up to 128 MiB are still retrievable (C-03), so for a 64–128 MiB file every `GET /api/v1/media/{id}` — including each browser Range/seek request — runs `get_or_retrieve` → full NNTP re-download (`api.rs:864`, `media/mod.rs:260-296`). Only concurrent identical requests are coalesced (`cached`, `media/mod.rs:123-168`).
  - There is no semaphore or byte budget around `retrieve_verified_file` in `MediaCoordinator`; N distinct concurrent media/thumbnail requests hold N whole files (each ≤128 MiB ×~2) in memory. The thumbnail route downloads the whole file first and only then the broker rejects inputs > 16 MiB (`desktop/src/worker_broker.rs:32-37`), wasting the transfer.
  - `media_handler` and `MediaCoordinator::check_access` run SQLite policy evaluation synchronously on the async thread up to 4× per request (`media/mod.rs:261,294,298`, `api.rs:847,865`).
- Expected: bounded memory under supported load (plan 1066 "Cache/RAM/worker limits never exceeded"), no duplicate transfers for retained data.
- Impact: video preview of a 100 MiB file can trigger tens of full downloads; a thumbnail grid over large files can exhaust container memory.
- Simplest remedy: (1) add a `tokio::sync::Semaphore` (2–4 permits, ideally from `EffectiveLimits`) acquired inside the `cached` leader closure around network retrieval; (2) reject thumbnail requests up-front when the catalog size > 16 MiB or content type is not an image; (3) until C-03 step 3 lands, either raise payload budget ≥ `MAX_IN_MEMORY_RETRIEVE_BYTES` with a single-entry allowance for oversize items or refuse inline preview above the budget with a clear error.
- Effort: S. Acceptance: sim test — two sequential Range requests for an 80 MiB file issue BODY for each segment once; 16 parallel distinct previews never exceed the permit count in flight.
- Recommended disposition: fix now.

### C-06: Job runner is strictly serial; resource-profile limits, 6 of 9 automation switches and the circuit breaker are inert
- Primary audit ID / related IDs: 20 / 55, 41, 10
- Type / severity / confidence / evidence class: Unexpected gap + Temporary implementation / **Medium (P2)** / high / E2
- Observed condition:
  - `JobRunner::spawn_until` runs one `step_once` at a time and awaits the whole job (`server/worker.rs:377-394,428-443`). A long header crawl blocks every queued download and other crawls; downloads never run concurrently.
  - `EffectiveLimits { max_connections_per_provider, prefetch_window, batch_size, max_concurrent_downloads }` (`jobs/coordinator.rs:63-100`) is validated, persisted and returned by `/api/v1/settings/profile` (`api.rs:2746-2787`) and edited in `frontend/src/components/SettingsView.tsx:49-94`, but no code reads the values (grep of the four field names outside `coordinator.rs`/`api.rs` profile DTO: 0 production hits; crawl chunk size is `req.chunk_size.unwrap_or(5_000)` `worker.rs:541`, fetch workers `clamp(1,4)` `crawl.rs:846-850`, pool size comes from the provider row `storage/credentials.rs:316`).
  - `KNOWN_SWITCHES` (`coordinator.rs:15-25`): only `offline_mode`, `pause_all` (`coordinator.rs:295-300`) and `auto_delete_on_block` (`policies/mod.rs:268-276`) are read. `optional_automation`, `auto_crawl`, `auto_prefetch`, `auto_maintenance`, `auto_backup`, `auto_extract` have no reader (`auto_backup` is only read in a test, `lifecycle.rs:1313`). All nine render as live checkboxes (`SettingsView.tsx:117-119`). There is no scheduler: followed groups are crawled only when the user clicks (frontend `NewsgroupsView.tsx:33`).
  - `EndpointCircuitBreaker` (`coordinator.rs:391-470`) has no caller outside its own tests, yet `QUALIFICATION_REPORT.md` Phase 6 row lists "virtual-clock circuit breaker" as delivered.
- Expected: controls shown to the user take effect, or are hidden/labelled; plan AID-014/AID-033 describe admission limits enforced "independently".
- Impact: user believes "Download profile, 4 concurrent" or "auto backup" is active; no starvation protection between crawl and download; provider outages are not damped (see C-07).
- Simplest remedy: (a) minimum honest fix — mark inert switches/limits as "not yet active" in the API payload (`"effective": false`) and UI, and correct the qualification wording; (b) real fix — run crawl and download lanes concurrently (one task per kind, download lane with a `Semaphore(max_concurrent_downloads)`; the `download_transition`/claim locks already serialise state changes), feed `batch_size` into crawl chunk size, and gate `Pool::acquire` through the breaker.
- Effort: (a) S; (b) M–L. Acceptance for (b): with a running crawl, a queued download starts within one poll interval; changing profile changes observed concurrency in a sim test.
- Recommended disposition: (a) fix now; (b) before release / decision required (ties to DEC-002 default operational values).

### C-07: Transient job failures are retried immediately with no backoff or jitter
- Primary audit ID / related IDs: 25 / 20
- Type / severity / confidence / evidence class: Defect / **Medium (P2)** / high / E2
- Observed condition: `JobStore::fail` re-queues `TransientRemote` failures while `attempts < max_attempts` (`jobs/mod.rs:508-512`) with no `not_before` timestamp; the runner loop does `Ok(true) => continue` (`worker.rs:383-384`) and `claim_next_matching` picks the lowest queued `job_id` (`jobs/mod.rs:315`) — i.e. the same job, instantly. Default `max_attempts` is 3 (`api.rs:1086,1696`). Failure classification is by substring match on error text (`worker.rs:621-649`, e.g. `m.contains("NNTP")`).
- Impact: during a provider outage every queued job exhausts its 3 attempts within seconds (each attempt = connect timeout or instant refusal) and lands in `failed`, requiring manual retry of each; against a rate-limiting provider the instant retries aggravate the limit.
- Simplest remedy: add `next_attempt_at_utc INTEGER` to `durable_jobs` (new migration), set in `fail` to `unixepoch() + min(base·2^(attempts−1), cap) + jitter` (e.g. 15 s base, 15 min cap), and add `AND (next_attempt_at_utc IS NULL OR next_attempt_at_utc <= unixepoch())` to the claim query. Without a migration: keep an in-memory `HashMap<JobId, Instant>` in `JobRunner` and skip jobs not yet due. Carry `FailureClass` in `ContractError` (or a typed wrapper) instead of substring matching.
- Effort: S–M. Acceptance: unit test with injected clock — second claim of a transiently failed job is refused until the backoff elapses; sim outage test leaves jobs `queued`, not `failed`, after 10 s.
- Recommended disposition: fix now.

### C-08: Graceful shutdown does not stop the running job; restarts burn attempts
- Primary audit ID / related IDs: 25 / 23, 40
- Type / severity / confidence / evidence class: Defect / **Medium (P2)** / high / E2
- Observed condition: on SIGTERM/Ctrl-C `serve_application` drains HTTP for ≤5 s, sets `stopping`, then `runner.await?` (`server/lib.rs:105-117`). `stopping` is only checked between jobs (`worker.rs:382`); nothing signals the in-flight job's `CancelSignal`. A crawl or download therefore keeps running; Docker's default 10 s grace then SIGKILLs the process (compose file sets no `stop_grace_period`, `docker-compose.yml`). At next start `reconcile_interrupted_jobs` re-queues it but the attempt was already counted at claim time (`jobs/mod.rs:329`); when `attempts >= max_attempts` it is marked `failed: interrupted after max attempts` (`jobs/mod.rs:265-272`). On Windows only Ctrl-C is handled.
- Impact: every stop during work is an unclean kill (relying on crash recovery, incl. C-01); three restarts during a long crawl permanently fail it; SQLite is not checkpointed on exit.
- Simplest remedy: in `serve_application` after `stopping.store(true)`: under `lock_claims()`, call `requeue_network_jobs()` (already implements pause → signal-cancel → resume-to-queued, `worker.rs:341-360`) and decrement/not count the attempt for runner-initiated requeue; wrap `runner.await` in `tokio::time::timeout(~8 s)`; finish with a passive WAL checkpoint. Add `stop_grace_period: 30s` to both compose files.
- Effort: S. Acceptance: test — start a throttled sim crawl, trigger shutdown, assert the process future resolves < 10 s, job is `queued` with unchanged `attempts`, leases released.
- Recommended disposition: fix now.

### C-09: Blocking SQLite, fsync and directory walks run on the async runtime in nearly all handlers
- Primary audit ID / related IDs: 20 / 18, 35
- Type / severity / confidence / evidence class: Design risk / **Medium (P2)** / high (static), impact medium / E2
- Observed condition: `spawn_blocking` appears only 3 times in `api.rs` (`:1445,:1472,:1751`). Everything else calls the synchronous catalog directly inside `async fn`: `query_handler` (`api.rs:619+`), `query_facets`, `thread_nodes`, `maintenance` (WAL checkpoint + optimize + `quick_check`, `api.rs:2679-2692`), `create_backup` (full online snapshot + hash + fsync, `api.rs:2705-2717`), `diagnostics` (recursive `tree_bytes` walks, `api.rs:2647-2654`, `lifecycle.rs:96-118`), `execute_prune`, `restore_backup`, NZB import (32 MiB bodies). The download job path runs `intents.publish` (write + `sync_all` of up to 128 MiB, `downloads/mod.rs:75`) inside a future that is polled **while holding** the `download_transition` std mutex (`worker.rs:430-440`). Writers serialise on one `Mutex<ContainedCatalogHandle>` (`repository.rs:103,719`) with `synchronous=FULL`; the read pool is 2 connections guarded by a `Condvar` (`containment.rs:626`, `repository.rs:681-690`), so a third concurrent query parks a runtime worker.
- Expected: blocking work off the runtime (the code base already does this correctly in `range.rs:26-36`, `static_ui.rs:43`, the crawl writer `crawl.rs:995-1002`).
- Impact: Tokio's default worker count equals CPU count; on a 1–2 vCPU container one slow query (the project's own benchmark shows 0.7–1.4 s p95 at 1M rows on this path, C-12) or a backup stalls SSE delivery, Range streaming, revocation timers (the ≤250 ms bound) and the `--healthcheck` probe (2 s timeout, `main.rs:240`) → container flagged unhealthy. Not reproduced.
- Simplest remedy: a small helper `async fn blocking<T>(f) -> ApiResult<T>` wrapping `tokio::task::spawn_blocking` and apply it to the handlers listed above (state is already `Arc`); move `intents.publish` into `spawn_blocking` (take the lock inside the closure). Start with maintenance, backup, diagnostics, prune, restore, query/facets/thread-nodes, NZB import.
- Effort: M (mechanical). Acceptance: test with `worker_threads = 1` — health endpoint answers < 250 ms while a Tier B backup of a seeded catalog and a throttled query are in flight.
- Recommended disposition: before release (high-cost handlers now).

### C-10: CI is Windows-only — Linux sandbox, container filesystem checks and the Docker image are never exercised automatically
- Primary audit ID / related IDs: 10 / 40
- Type / severity / confidence / evidence class: Validation gap / **Medium (P2)** / high / E2
- Observed condition: `.github/workflows/ci.yml:9` has a single job on `windows-latest`. Linux-only code — Landlock/seccomp lockdown (`crates/media-worker/src/linux.rs`, 156 lines, 0 tests in file), `desktop/src/worker_linux.rs`, `container_fs.rs` (overlayfs/NFS rejection), the `#[cfg(target_os = "linux")]` UDP-denial assertion (`desktop/src/worker_tests.rs:61-66`), Unix `openat`/`O_NOFOLLOW` paths (`media/mod.rs:426-451`), Unix `0o700` handling — is compiled and tested only when a human runs the Docker commands recorded in `checkpoint.md`. No job builds the `Dockerfile` or runs `--healthcheck`. `cargo clippy --all-targets` in CI omits `--workspace`/`--locked` (root is a virtual workspace so it still covers members; `--locked` absent on all cargo steps). `dtolnay/rust-toolchain@master` is unpinned while the other actions are SHA-pinned.
- Expected: the primary deployment target (Docker/Unraid on Linux) is gated by CI.
- Impact: a regression in the Linux sandbox or container path ships undetected; the documented "Linux 141 passed" evidence is a one-off at commit `35c87b2`, predating the 33k-line HEAD commit.
- Simplest remedy: add an `ubuntu-latest` job: `cargo test --locked --workspace` (with `TMPDIR` on a non-overlay tmpfs if `container_fs` tests require it — the report notes overlayfs is rejected), then `docker build .` and a smoke run reproducing the hardened flags + `--healthcheck`. Add `--locked` to all cargo steps; pin the toolchain action by SHA.
- Effort: S–M (RocksDB build time; add cache). Acceptance: CI green on both OSes; deliberately breaking `linux::lockdown` fails the Linux job.
- Recommended disposition: fix now.
- Limitations: whether Landlock is available on GitHub-hosted runners must be checked (kernel ≥ 5.13 is; seccomp inside the default runner is fine).

### C-11: Acceptance matrix records no executed evidence — 396 of 411 checks are `pending` while the report declares "Qualified"
- Primary audit ID / related IDs: 40 / 10 (cross-domain: A's traceability IDs)
- Type / severity / confidence / evidence class: Validation gap / **Medium (P2)** / high / E2
- Observed condition: `docs/acceptance/test_matrix.yaml`: `status: pending` ×396, `blocked_external_env` ×10, `deferred_conditional` ×5; every sampled check has `evidence_path: null` and no test identifier (`test_matrix.yaml:10-24`). `docs/requirements/registry.yaml`: `verification_status: specified` ×396, `deferred_conditional` ×5 — none `verified`. `scripts/validate_traceability.py:40-90` checks only structural consistency (IDs exist, mandatory requirements have ≥1 non-deferred check); "Traceability valid 401/411" therefore says nothing about pass/fail. `QUALIFICATION_REPORT.md:3` nonetheless states "**Status:** Qualified" for Phases 0–6 and cites the validator as traceability evidence. Integration test files are named by phase (`phase1…phase7`), not by requirement, so no requirement→test mapping exists anywhere. (`phase7_unlimited_revocation_gate.rs` references a "Phase 7" that the plan/report do not define.)
- Expected: a "Qualified" claim is backed per requirement by a passed check with an evidence pointer, or the claim is scoped to "gate test suites pass".
- Impact: release readiness cannot be assessed from the project's own artefacts; several capabilities listed as delivered are in fact unwired (C-01, C-06). Risk of false assurance.
- Simplest remedy: (1) reword the report status to "Phase gate suites passed; requirement-level acceptance not yet recorded (396 pending)"; (2) add `tests:` (test path::name) and `evidence_path` to matrix entries incrementally, starting with the requirement families behind the phase gates, and have the validator fail when `status: passed` lacks either; (3) have CI emit a JUnit/JSON artefact referenced by `evidence_path`.
- Effort: (1) XS; (2–3) L, incremental. Recommended disposition: (1) fix now; (2–3) planned before release.

### C-12: The live (SQLite-only) store misses the plan's own browse budgets at 1M articles; the store that meets them is not wired
- Primary audit ID / related IDs: 18 / 19, 40
- Type / severity / confidence / evidence class: Validation gap / Design risk / **Medium (P2)** / medium / **E3** (project's documented benchmark; not re-measured)
- Observed condition: `docs/orchestration/checkpoint.md` benchmark table (Windows 11 release, 1M `mixed`, 8 GiB budget): "Phase 1 SQLite" browse p95 **736.9 ms**, thread expand p95 **1,434.5 ms**, ingest 2,635 art/s, logical group removal 24.3 s; the hybrid store measures 1.9 ms / 1.9 ms / 20,624 art/s. Budgets: plan lines 1127–1128 and ADR-002 line 20 — warm indexed browse p95 < 250 ms, thread expansion p95 < 300 ms at 1M rows. The same checkpoint states "the live server binary still opens the SQLite-only catalog by default" (confirmed: `desktop/main.rs:158` opens `SqliteCatalog`; `_storage_roots` is validated then discarded at `main.rs:139-140`; no `HybridCoordinator`/`ColdStore` reference in `crates/server/src` or `crates/desktop/src`). The qualification benchmark cited for Phase 6 is 10k articles (`query_p95_ms=2.5277`).
- Impact: at the first realistic scale tier the shipped binary is ~3–5× over its provisional latency budget, and those queries run on the async runtime (C-09). The headline "Unlimited Articles" performance evidence describes code users cannot reach.
- Simplest remedy: treat the runtime cutover as a release gate rather than a deferred item, or state a supported-scale ceiling for the SQLite path in DEPLOYMENT.md and the report; re-run `bench_unlimited` on the live path after C-09 to establish a regression baseline.
- Effort: cutover L (planned work); documentation XS. Recommended disposition: decision required (owner) — planned work, but the readiness claim should be corrected now.
- Limitations: figures are single-run, Windows, taken from project docs; `crates/engine/examples/bench_unlimited.rs` was not executed.

### C-13: Hybrid cold store, matched backup and `BINDIGGITY_COLD_ROOT` are test-only at runtime (documented deferral — tracked, not a defect)
- Primary audit ID / related IDs: 41 / 19, 26, 55
- Type / severity / confidence / evidence class: Planned work / Medium (dependency) / high / E2
- Observed condition: as documented in `checkpoint.md` "Documented Conditional / Deferred Items". Verified: `crates/cold-store`, `catalog/hybrid_*.rs`, `storage/hybrid_backup.rs` (`create_matched_tier_b_backup`/`restore_matched_tier_b_backup`) have no caller in server/desktop; Docker image precreates `UsenetCold` and compose documents the cold mount although nothing is written there.
- Risk to record: operators can configure a cold volume that stays empty; ~10k lines carry maintenance and build cost (RocksDB compile) without runtime benefit; C-12 depends on it.
- Recommended remedy: keep as planned work with an explicit owner/milestone; add one line to DEPLOYMENT.md's Docker section that the cold root is currently validated but unused.
- Recommended disposition: planned.

### C-14: Backup/DR — no automated or tested restore for Tier B, no retention, scope gaps
- Primary audit ID / related IDs: 26 / 23
- Type / severity / confidence / evidence class: Validation gap + Unexpected gap / **Medium (P2)** / high / E2
- Observed condition:
  - Positive: Tier B uses the SQLite online backup API from a pinned read transaction, `quick_check`s the copy, converts it to a sidecar-free rollback-journal DB, hashes, fsyncs and publishes by no-clobber link with a receipt (`lifecycle.rs:341-432`); wired to API (`api.rs:2705`) and UI.
  - Restore exists only for Tier A JSON (`restore_tier_a_bundle`, `lifecycle.rs:830`; route `api.rs:296-300`). Tier B restore is a manual file-placement procedure (`DEPLOYMENT.md:115`). No test ever reopens a Tier B snapshot through `SqliteCatalog::open` (the test at `lifecycle.rs:1080-1128` opens it read-only with raw rusqlite and checks `integrity_check`, journal mode, row count) — so containment checks, WAL re-entry, migrations and `reconcile_*` on a restored snapshot are unverified. The snapshot also carries live `durable_jobs` (running/queued), `crawl_range_leases`, `filesystem_operations` and `local_copies` rows that will not match the destination's files.
  - No retention: nothing deletes backup files or `backup_receipts` rows (grep `DELETE FROM backup_receipts`/retention: 0 hits); each Tier B is a full catalog copy inside the same private root/volume as the data it protects. `auto_backup` is inert (C-06), so there is no scheduled backup and no RPO.
  - Tier B excludes downloads and provider credentials (documented).
  - `create_backup` runs synchronously on the runtime (C-09).
- Simplest remedy: (1) add an engine test: create Tier B → copy as `catalog/catalog.db` into a fresh private root → `SqliteCatalog::open` → `AppState::new` + `attach_storage_and_pools` → assert query parity and that stale jobs/leases/intents are reconciled (depends on C-01); (2) add "keep last N / delete" for receipts+files (API + UI button) and show backup size against free space; (3) document that backups must be copied off-volume (already implied) and state RPO = manual.
- Effort: (1) S; (2) S–M. Recommended disposition: (1) fix now; (2) before release.

### C-15: Test scaffolding and stubs reachable in / shipped with production code
- Primary audit ID / related IDs: 55 / 41, 10
- Type / severity / confidence / evidence class: Temporary implementation / **Low (P3)** / high / E2
- Observed condition:
  - `MediaRegistry` (`server/src/range.rs:39-98`) is consulted first by the production media route (`api.rs:844-859`), but `insert_bytes`/`insert_throttled`/`insert_unavailable` are called only from tests (`crates/server/tests/phase1…phase7`). The registry is always empty in production; `chunk_delay` throttling exists only for tests. The headline Range/revocation gates (`phase1_vertical_gate.rs:520-527`, `phase6_revocation_and_race_gate.rs:103`, `phase7_…:113-162`) exercise this injected path, not `get_or_retrieve` (only `phase4_media_downloads_gate.rs:462,553` goes through the coordinator).
  - `bindiggity_server::health_status()` (`server/src/lib.rs:18-25`) returns hard-coded `"phase1-server"`, revision 0; unused. `bindiggity_desktop::bootstrap_ready()` (`desktop/src/lib.rs:25`) returns `true`; unused. `AppState::start_job_runner`/`JobRunner::spawn` (`api.rs:176`) are test-only entry points.
  - The shipped media worker accepts `--self-test` with `probe`/`stall` ops (`media-worker/src/main.rs:70+`, used by `worker_tests.rs`); the broker never passes the flag in production (`worker_broker.rs:40`).
  - `tests/integration/` and `tests/fixtures/` contain only `.gitkeep`; all fixtures are synthesised in code.
  - `JobKind::FileRetrieve` is defined, labelled in the UI (`TransfersView.tsx:13`) and always rejected (`api.rs:1671`).
- Impact: low today; misleading surface and tests that pass without touching the production retrieval path.
- Simplest remedy: move `MediaRegistry` behind `#[cfg(any(test, feature = "test-support"))]` (or delete it and have gates feed bytes via nntp-sim), delete the two stubs, gate worker self-test ops behind a cargo feature enabled only for tests, remove or populate the empty test directories, drop `FileRetrieve` from UI labels.
- Effort: S–M. Recommended disposition: before release.

### C-16: SSE stream has no keep-alive and prunes dead subscribers only on publish
- Primary audit ID / related IDs: 20 / 35
- Type / severity / confidence / evidence class: Design risk / **Low (P3)** / medium / E2
- Observed condition: `server/src/sse.rs` emits no comment/heartbeat frames; subscribers are removed from `EventBusInner.subscribers` only inside `publish` (`sse.rs:84-87`). Each subscription allocates a 512-slot channel (`sse.rs:93`, bus capacity `main.rs:162`). Behind the documented TLS reverse proxy, idle streams are typically cut at the proxy read timeout, the browser reconnects, and the old sender stays in the Vec until the next event; with no jobs running there may be no event for hours. Growth is bounded by reconnect rate × idle time and requires an authenticated session, hence Low. Lag handling (`resync_required`) and revocation are correct.
- Simplest remedy: in `forward_live_events` add a `tokio::time::interval(20 s)` arm sending `: keep-alive\n\n`; in `subscribe`, first `retain(|tx| !tx.is_closed())`.
- Effort: XS. Recommended disposition: fix now.

### C-17: Range parsing answers 416 where RFC 9110 expects the header to be ignored; multi-range unsupported
- Primary audit ID / related IDs: 24 / 22
- Type / severity / confidence / evidence class: Defect (minor conformance) / **Low (P3)** / high / E2
- Observed condition (`server/src/range.rs:113-164`): multiple `Range` headers, any spec containing `,`, syntactically invalid specs (`bytes=abc`, `bytes=5-2`, u64 overflow) and any Range on a zero-length body all return 416. RFC 9110 §14.2: an invalid ranges-spec is ignored (200 full body); `last-pos < first-pos` is invalid, not unsatisfiable; 416 is for syntactically valid but unsatisfiable sets (e.g. `start >= len`, `bytes=-0`). Rejecting multi-range outright is a sound DoS posture (no many-range amplification is possible) and browsers do not send it, but the conformant response is 200. Suffix ranges, clamping, overflow (`parse_ascii_u64`), unknown units (ignored → 200) and `Content-Range: bytes */len` are handled correctly; 16 KiB chunks with a 1-slot channel give proper backpressure. `If-Range`, `ETag`/`Last-Modified` and `HEAD` are not implemented (`no-store` makes validators mostly moot).
- Simplest remedy: return `ParsedRange::Full` for syntactically invalid specs and for multi-range; keep 416 only for `start >= total`, `suffix == 0`, or a valid range on an empty body. Update the "multipart Range oracle" expectations accordingly.
- Effort: XS. Recommended disposition: fix when touching C-03 step 3.

### C-18: Maintenance cannot reclaim space; "freed bytes" is misleading; static assets are never cached
- Primary audit ID / related IDs: 23 / 18, 22
- Type / severity / confidence / evidence class: Optimization / Unexpected gap / **Low (P3)** / high / E2
- Observed condition: `run_maintenance` = passive WAL checkpoint + `optimize` (`catalog/maintenance.rs:751-760`); there is no `VACUUM`/`incremental_vacuum`/`auto_vacuum` anywhere (grep 0 hits), so after prune or group removal the DB file never shrinks; the handler reports `freed_bytes` from file-size deltas (`api.rs:2679-2692`), which can only reflect WAL truncation. `filesystem_operations` and terminal `durable_jobs` rows are never pruned. All static UI responses, including content-hashed `/assets/*`, are `Cache-Control: no-store` (`static_ui.rs:54`).
- Simplest remedy: offer an explicit "Compact database" action (`VACUUM` on the writer via `spawn_blocking`, guarded by free-space ≥ DB size and `pause_all`), report `freelist_count × page_size` as reclaimable; prune terminal jobs/intents older than N days; serve `/assets/*` with `public, max-age=31536000, immutable` (keep `no-store` on `index.html`).
- Effort: S. Recommended disposition: planned.

### C-19: History is too coarse for regression analysis; HEAD is a single 33k-line commit
- Primary audit ID / related IDs: 48 / 10
- Type / severity / confidence / evidence class: Validation gap / **Low (P3)** / high / E2
- Observed condition: 55 commits; no issue tracker, incident log or flaky-test record in the repo. HEAD `1744f77` is "feat: unlimited articles (stages 1-4), hybrid cold store, workspace UI redesign, branding" — 418 files, +33,883/−4,303 — so the Stage 1–4 review blockers named in `checkpoint.md` (B1–B4, W1–W6) cannot be mapped to fixing diffs or to regression tests. Pattern visible in the history that exists: review-found blockers recur at integration seams (`1dc0730` B1–B6, `8fec5fc` B1′/W-A) — the same seam where C-01/C-06 sit. The recorded Linux/Windows test evidence predates HEAD (taken at `35c87b2`) except the checkpoint's own Stage 4 numbers.
- Recommended remedy: land future work as reviewable commits referencing review IDs; add a short `docs/KNOWN_ISSUES.md`/changelog mapping each review blocker to its regression test.
- Recommended disposition: planned (process).

### C-20: yEnc segment decode buffers up to the article's self-declared size before any cap is applied
- Primary audit ID / related IDs: 24 / 20
- Type / severity / confidence / evidence class: Security/robustness risk / **Low (P3)** / medium / E2
- Observed condition: `fetch_segment` decodes into an unbounded `Vec` (`retrieval/mod.rs:67`); `YencDecoder` bounds output only by the header-declared part length (`reconstruction/yenc.rs:136,171-175`), which is attacker-controlled (`size=`/`=ypart end=` up to u64). The 128 MiB check runs after the segment has been fully decoded (`retrieval/mod.rs:117`). Lines are capped at 1 MiB and reads have a 30 s per-line timeout (`nntp/wire.rs:10-12`), but there is no total-bytes or total-time cap on a BODY, so a hostile or broken server can stream indefinitely into memory.
- Simplest remedy: reject in `YencDecoder::line` when `range.end − range.start` exceeds a per-article cap (e.g. 16 MiB) or pass a limit-enforcing writer; add an overall BODY deadline analogous to `OVERVIEW_DEADLINE`.
- Effort: XS. Recommended disposition: fix now (cheap hardening). Exposure requires a malicious provider/MITM-free TLS peer, hence Low.

### C-21: `cargo test --workspace` fails 11 tests on a clean checkout — suites depend on binaries nothing builds; CI has the same gap
- Primary audit ID / related IDs: 10 / 40
- Type / severity / confidence / evidence class: Defect (test infrastructure) / **Medium (P2)** / high for Linux (**E1, parent-collected**), medium for the Windows CI runner (E4, same mechanism, not observed)
- Observed condition: parent run `cargo test --workspace` at `1744f77` (Linux, clean `target/`) → `TEST_RC=101`, 11 failures, all from a missing sibling binary: `crates/desktop/src/worker_tests.rs:10-16` and `crates/server/tests/phase6_e2e_provider_auth_gate.rs:30-44` resolve `target/debug/bindiggity-media-worker` / `bindiggity-app` relative to the test executable and panic if absent (`phase1_vertical_gate.rs:758`, `phase4_media_downloads_gate.rs:460`, `phase6_revocation_and_race_gate.rs:180` likewise). Cargo builds a package's own bins only for that package's integration tests; these bins live in *other* packages (`crates/media-worker`, `crates/desktop`), so `cargo test` never produces them. `.github/workflows/ci.yml:16-18` runs `fmt` → `clippy --all-targets` (check-only, emits no executables) → `cargo test --workspace`, with no `cargo build --workspace --bins`. The documented local procedure in `QUALIFICATION_REPORT.md` does run `cargo build --workspace --bins` first, which is why recorded results were green.
- Consequence for this audit: the **Linux sandbox tests (Landlock/seccomp denial, deadline kill, reaping), the production-binary E2E gate and the thumbnail/revocation race gates did not execute** in the parent run — their Linux status at HEAD is unverified, not failed-on-merit.
- Expected condition: `cargo test --workspace` is self-sufficient, or CI/README state and perform the prerequisite.
- Impact: CI as written should be red on a cold cache (or is green only by accident of a warm cache), so the single automated gate is unreliable; contributors get 11 spurious failures.
- Simplest recommended remedy: add `- run: cargo build --locked --workspace --bins` before the test step in `ci.yml` (and in the new Linux job from C-10). More robust: declare the dependency so Cargo builds it — e.g. in `crates/server/Cargo.toml` and `crates/desktop/Cargo.toml` add an artifact/bin dev-dependency where the toolchain allows, or have a shared test helper invoke `cargo build -p bindiggity-media-worker -p bindiggity-desktop --bins` once (`OnceLock`) using `env!("CARGO")`. Keep the clear panic message as fallback.
- Dependencies, effort: none; XS (CI step) / S (self-building helper).
- Acceptance criteria and verification: `cargo clean && cargo test --locked --workspace` exits 0 on Linux and Windows; CI green from an empty cache.
- Recommended disposition: fix now; then re-run to obtain real results for the 11 skipped-by-failure tests.
- Limitations / open questions: I could not see CI run history, so whether GitHub CI is currently red is unknown.

## 5. Positive assurances (retain)

- **NNTP transport bounds:** every connect/handshake/line read/write is under `IO_TIMEOUT` 30 s (`nntp/wire.rs:12,57-63,115-119`; `nntp/mod.rs:170-200`), lines ≤ 1 MiB, CAPABILITIES ≤ 64 KiB, LIST ≤ 64 MiB/500k entries/180 s, overview ≤ 32 MiB/120 s. A cancelled partial read retires the session (`Block::next_line`, `mod.rs:965-988`). Commands reject control characters (`mod.rs:309-311`), so credentials cannot inject commands; error variants carry no secret payloads.
- **Crawl engine:** dedicated blocking writer fed by a bounded channel (cap 4), ordered prefix commits, DB-backed range leases released on drop, cancel polled every 25 ms, at most 4 fetch workers leaving one pool permit spare (`crawl.rs:780-1024`). Ingest enforces a disk reserve (`repository.rs:761`, `ingest.rs:68`).
- **Publication protocol:** staged file `sync_all` → dir sync → no-clobber link → identity + BLAKE3 re-verification → parent sync → single catalog transaction (`intents.rs:165-250`). (Its recovery half is what C-01 unwires.)
- **Job state machine:** claims in `IMMEDIATE` transactions; `reconcile_interrupted_jobs` at startup (`api.rs:74-75`); `recover_pending_local_deletions` at storage attach (`api.rs:106`); cancel/publish ordering via `download_transition`.
- **Media worker broker:** fresh process per job, deadline enforced with kill + reap before joining the pipe thread, 16 MiB in / 2 MiB out caps, `env_clear()` (`worker_broker.rs`, `worker_linux.rs`).
- **Range streaming:** 16 KiB chunks through a 1-slot channel, revocation re-checked per chunk, blocking authoriser off-runtime with 250 ms fail-closed timeout (`range.rs:18-36,327-420`).
- **SSE:** bounded per-subscriber queues, lagged subscribers dropped and told `resync_required`, `Last-Event-ID` replay from a 512-event ring; frontend handles `resync_required`/`revoked` (`frontend/src/App.tsx:332-349`).
- **Tier B snapshot** is a real online-backup-API snapshot with `quick_check` (see C-14 positives). **Tier A restore** is implemented, validated and UI-wired with tests for ID remapping and rejection without mutation.
- **No** `#[ignore]`, `todo!`, `unimplemented!`, `TODO`/`FIXME` markers in `crates/` or `frontend/src`.
- **Container:** non-root UID, read-only rootfs, `cap_drop: ALL`, built-in `--healthcheck` with 2 s timeouts, SIGTERM handled by the app (no init needed for signals; worker children are reaped by the broker).

## 6. End-to-end journey trace (production binary)

| Hop | Wired in `bindiggity-app`? | Evidence |
|---|---|---|
| Provider add → pools | Yes | `api.rs:226-233` routes → `save_provider` → `reload_provider_pools` (`api.rs:133-174`) → `build_provider_pools` (`credentials.rs:293`) |
| Group directory sync / follow | Yes (manual) | `api.rs:1368-1427`, `create_group` `:1336`, `update_group` `:1429` |
| Crawl | Yes, **manual only** (no scheduler; `auto_crawl` inert) | UI `NewsgroupsView.tsx:33` → `jobs_enqueue_handler` `api.rs:1659` → `execute_header_crawl` `worker.rs:498` (first pool only, `:520-523`) |
| Grouping | Yes, manual | `InspectorDrawer.tsx:83` → `GroupingRefresh` job |
| Browse | Yes (SQLite path) | `query_handler` `api.rs:619` |
| Preview / thumbnail | Yes, ≤128 MiB whole-file; thumbnails only if worker binary found | `api.rs:828-952`, `main.rs:175-189` |
| Download | Yes, ≤128 MiB, serial | `api.rs:1008-1108` → `execute_file_download` `worker.rs:458` |
| Crash recovery of downloads | **No** (tests only) | C-01 |
| Backup / Tier A restore | Yes | `api.rs:296-300` |
| Hybrid store, matched backup, circuit breaker, profile limits, 6 switches, `retrieve_verified_range`, `MediaRegistry` inserts | **Tests only** | C-06, C-13, C-15 |

## 7. Cross-domain dependencies

- C-11 overlaps specialist A (requirements/traceability): A should own the registry/matrix remediation; C supplies the QA perspective.
- C-02 logging redaction rules and the unauthenticated `/api/v1/health` content (SQLite version + catalog revision exposed pre-auth, `api.rs:370-403`) → specialists B/D.
- C-10 Linux sandbox CI → specialist D (sandbox) / whoever owns CI-CD.
- C-03/C-12 scope decisions tie to DEC-002 (default operational values) and the deferred runtime cutover.
- Fix ordering: C-02 (logging) first — it makes verifying everything else practical; C-21 (XS, restores a trustworthy test gate); then C-01 → C-08 → C-07 → C-04/C-05 → C-09 → C-10; C-14(1) depends on C-01.

## 8. Blockers / unverified

- Parent `cargo test --workspace` completed with `TEST_RC=101`; the 11 failures are infrastructure (C-21), so sandbox/E2E/race gates are **not verified** at HEAD on Linux. Clippy result unavailable (log incomplete). None of findings C-01..C-20 was confirmed by execution (all E2/E3).
- Performance magnitudes in C-04, C-05, C-09 are inferred from code; C-12 relies on project-recorded numbers (E3). No benchmark executed (cargo prohibited).
- Real-provider behaviour (connection churn tolerance, article sizes) — external blocker (credentials).
- Windows-specific paths (`open_managed` Windows branch, AppContainer worker, DPAPI) were not reviewed by me.

## 9. Evidence index

| ID | Evidence |
|---|---|
| E-C01 | `grep -rn reconcile_intents crates` → 4 test callers + definition `storage/intents.rs:282` |
| E-C02 | `grep -rn tracing` → `Cargo.toml:47`, 3 crate manifests, `crawl.rs:610`, `cold-store/src/store.rs:260`; no `tracing_subscriber`; `eprintln!` at `server/src/worker.rs:446,456,567` |
| E-C03 | `retrieval/mod.rs:9,117-122,151-152`; callers `downloads/mod.rs:60`, `media/mod.rs:289`; `retrieve_verified_range` callers tests only |
| E-C04 | `retrieval/mod.rs:61,68-70,113-114`; `nntp/mod.rs:275-288,716-720` |
| E-C05 | `api.rs:80`; `media/mod.rs:62-66,260-330`; `worker_broker.rs:32-37` |
| E-C06 | `server/worker.rs:377-455`; `jobs/coordinator.rs:15-25,63-100,391-470`; `policies/mod.rs:268-276`; `SettingsView.tsx:49-119` |
| E-C07 | `jobs/mod.rs:286-343,482-533`; `worker.rs:383-391,621-649` |
| E-C08 | `server/lib.rs:88-117`; `jobs/mod.rs:250-276,329` |
| E-C09 | `api.rs` `spawn_blocking` at 1445/1472/1751 only; `api.rs:2647-2745`; `worker.rs:430-440`; `containment.rs:626` |
| E-C10 | `.github/workflows/ci.yml:1-30`; `desktop/src/worker_tests.rs:61-66` |
| E-C11 | `test_matrix.yaml` status histogram (396/10/5); `registry.yaml` (396 specified/5 deferred); `validate_traceability.py:40-90`; `QUALIFICATION_REPORT.md:3` |
| E-C12 | `checkpoint.md` benchmark table + deferred items; plan 1127–1128; ADR-002:20; `desktop/main.rs:139-140,158` |
| E-C14 | `lifecycle.rs:341-432,830,1080-1128`; `api.rs:2694-2745`; `DEPLOYMENT.md:110-134` |
| E-C15 | `range.rs:39-98`; `api.rs:844-859,176,1671`; `server/lib.rs:18-25`; `desktop/lib.rs:25`; `tests/{integration,fixtures}/.gitkeep` |
| E-C16 | `sse.rs:84-94,286-326` |
| E-C17 | `range.rs:113-164,304-322` |
| E-C18 | `maintenance.rs:751-760`; `api.rs:2679-2692`; `static_ui.rs:54` |
| E-C19 | `git log --oneline` (55); `git show --stat HEAD` (418 files, +33,883/−4,303) |
| E-C20 | `retrieval/mod.rs:67,117`; `yenc.rs:136,171-175`; `nntp/wire.rs:10-12` |
| E-C21 | Parent-collected `/tmp/audit/test.log` lines 423-480, 746-766, 784-805, 823-887 (`TEST_RC=101`); `ci.yml:16-18`; `worker_tests.rs:10-16`; `phase6_e2e_provider_auth_gate.rs:30-44` |
| E-P01 | Parent-collected: `fmt.log` `FMT_RC=0`; `fe_test.log` 158/158; `trace.log` structural pass; `clippy.log` incomplete |
