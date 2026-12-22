# Phase 0–6 Qualification Report

> **Read this first (2026-12-22 audit).** This report is a historical record of the phase gates at `35c87b2`. "Qualified" here means the gate suites passed and an independent review approved; it does not mean each of the 401 requirements was verified, and the acceptance matrix carries no per-requirement evidence. Binary, cookie and variable names beginning `schmooze` are the pre-rename names of the `bindiggity` equivalents. Current status: [PLAN_AMENDMENTS_v21.1.md](../specifications/PLAN_AMENDMENTS_v21.1.md).

**Status:** Qualified (`REVIEW_VERDICT: APPROVED`, Claude session `205e5d78-e09c-4fc7-b711-13ee473a7dd6`) on integrated code baseline `35c87b2`.  
**Traceability:** `validate_traceability.py` passed cleanly with **401 unique requirements**, **411 acceptance matrix checks**, **0 empty-set mandatory requirements**, and **0 consistency errors** on `35c87b2`.  
[Requirements registry](../requirements/registry.yaml) · [Acceptance matrix](test_matrix.yaml) · [Integrated checkpoint](../orchestration/checkpoint.md)

## Verified Baseline Summary (`35c87b2`)

| Gate | Outcome | Details |
|---|---|---|
| **Windows Rust workspace** | **143 passed, 0 failed, 0 skipped** | `cargo build --workspace --bins`, `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (`contracts=3`, `desktop=6`, `engine=97`, `phase6_qualification_suite=7`, `media_worker=1`, `nntp_sim=2`, `oracle=1`, `phase1=2`, `phase2=4`, `phase3=1`, `phase4=3`, `phase5=5`, `phase6_e2e_provider_auth_gate=7`, `phase6_revocation_and_race_gate=2`, `phase6_static_ui_gate=2`) |
| **Linux Docker Rust (`rust:1.99.1-bookworm`)** | **141 passed, 0 failed, 0 skipped** | `cargo build --locked --workspace --bins`, `cargo clippy --locked --workspace --all-targets -- -D warnings`, `cargo test --locked --workspace` with `--mount type=tmpfs,destination=/tmp` (`engine=95`, all integration gates identical; running without tmpfs also verified fail-closed rejection of `overlayfs` `0x794c7630`) |
| **Frontend build & Vitest** | **70 passed, 0 failed** | `tsc -b && vite build` clean (37 modules); Vitest 3 files (`App.test.ts=1`, `a11y.test.tsx=48`, `App.test.tsx=21`) |
| **Traceability & supply-chain audit** | **Passed** | `validate_traceability.py`: `401` requirements / `411` checks / `0` errors; `audit_lockfiles.py`: `200` Cargo packages + `191` npm entries checked against `deny.toml` SPDX allowlist + clause-level copyleft veto + `crates.io` checksums (`0` banned AI/ML/copyleft deps) |
| **10k local-scale security-on benchmark (`PHASE6_BENCH_JSON`)** | **Passed** | `ingest_articles=10000`, `ingest_ms=1301`, `policy_scan_ms=3`, `query_p95_ms=2.5277`, `db_bytes=5267456`, `replay_added=0` |
| **Hardened production Docker + W1 Landlock smoke** | **Passed** | `--read-only --cap-drop=ALL --security-opt no-new-privileges:true`, UID `10001:10001`, `/app/dist` root-owned, secret-file auth (`SCHMOOZE_ADMIN_PASSWORD_HASH_FILE`): `--healthcheck` exit `0`, `GET /api/v1/health` `200`, `GET /` `200` (`base-uri 'none'; form-action 'self'`), foreign-Host/wrong-port `403`, `/api/v1/auth/status` -> `login` (`__Host-schmoozenet_session`) -> `POST/GET /api/v1/providers` `200` (zero password echo), `/app/schmooze-media-worker --broker-pid $$` exit `0` (`SANDBOX_READY`, `OK`, `64x48` PNG) |
| **Frozen Phase 0 diff (`11ac732..35c87b2`)** | **Clean (empty)** | Zero modifications to `crates/contracts/`, `migrations/0001_init.sql`, `crates/engine/src/catalog/interface.rs`, `tests/` |
| **Independent Claude Code Reviews** | **APPROVED** | `ab37fd16-2c32-4ac2-9a52-e93cb0ab42d2` (R1–R3 findings), `7a5293d1-9efe-4726-b531-ca97ac3a87eb` (`B1'`/`W-A` finding), `205e5d78-e09c-4fc7-b711-13ee473a7dd6` (**APPROVED**, zero blockers, zero warnings) |

[Server integration gates](../../crates/server/tests) · [Engine qualification suite](../../crates/engine/tests/phase6_qualification_suite.rs) · [Acceptance and benchmark budgets (ADR-002)](../decisions/ADR-002-acceptance-and-benchmark-budgets.md) · [Operator runbook](../DEPLOYMENT.md)

## Implementation and Qualification Evidence by Phase

| Phase | Delivered scope and verified evidence |
|---|---|
| 0 | Frozen wire contracts, `0001_init.sql` schema baseline, traceability registry and acceptance budgets. |
| 1 | Vertical slice through private root, catalog, OS-sandboxed media worker, authenticated server, and streaming revocation. |
| 2 | Durable catalog and jobs (`0002_durable_jobs`), provider ingestion, replay reconciliation, and yEnc/legacy extent reconstruction. |
| 3 | Monotonic grouping (`0003_grouping_and_browsing`), `QueryAst` SQL/oracle parity, cursor pagination, hierarchy branch invariance, and browse UI. |
| 4 | Shared retrieval coordinator, RFC 9110 Range delivery, sandboxed thumbnails, cancellation, and managed no-clobber downloads. |
| 5 | Complete product workflows (`0004_complete_product`): policies/predicates/exceptions/protect, bounded NZB/archive inspection, Tier A/B backups, pruning, 30 themes, and offline/pause enforcement. |
| 6 | Production `schmooze-app` binary, hardened SPA UI serving (`static_ui.rs`), `AuthGate` + `#bootstrap` handoff + `Sign Out`, target-pinned provider CRUD + DPAPI/owner-only/secret-file vault + Mozilla roots & STARTTLS (`webpki-roots`), hardened Docker/Unraid packaging, expanded parser proptests (`bounded_parsers`), multipart Range oracle, virtual-clock circuit breaker, 10k security-on scale bench, live `<= 64 KiB / <= 250 ms` transport revocation, concurrency race gate, 180 theme-contrast + keyboard/ARIA checks, SPDX lockfile audit, and hardened container + Landlock media-worker smoke verification. |

## Security and Integrity Invariants Verified

| Invariant | Verification boundary |
|---|---|
| SQLite durability and containment | Bundled SQLite `3.55.0` (`>= 3.51.3`), WAL, `synchronous=FULL`, `foreign_keys=ON`, `trusted_schema=OFF`; Linux container local-FS allowlist (`container_fs.rs` rejects `overlayfs`, `NFS`, `SMB/CIFS`, `FUSE`). |
| Decoder isolation | Windows `AppContainer` + `JobObject` (`KILL_ON_JOB_CLOSE`); Linux `Landlock` + `seccomp-bpf` + `RLIMIT_*` + `PR_SET_PDEATHSIG` verified inside `--read-only --cap-drop=ALL` container. |
| Authorization, credentials, & revocation | Unified same-origin cookies (`__Host-schmoozenet_session` in Docker; loopback origin check + Host enforcement on API and static UI), CSRF validation, secret-file mount support, DPAPI/mounted credentials pinned to `(host, port, tls_mode)`, and `<= 64 KiB / <= 250 ms` live stream revocation on logout/block/policy rules. Pre-R4 dev installs without pinned fields in `runtime/provider_credentials.json` fail closed (`credentials_locked`) and should delete `runtime/provider_credentials.json` once before re-entering credentials. |
| Download integrity | NTFS and Unix publication via directory handles and no-clobber links/renames; existing files survive conflicts; protected files block delete/purge/auto-prune. |
| Runtime dependencies | Zero AI/LLM/ML crates/packages and zero copyleft dependencies across `Cargo.lock` (`200` crates) and `frontend/package-lock.json` (`191` entries). |

## Accessibility Qualification

- **Vitest + jsdom suite (`70/70` total, `48/48` in `frontend/src/a11y.test.tsx`):** Verified all 15 light and 15 dark themes meet WCAG 2.2 AA (`>= 4.5:1`) contrast across primary text, muted text, borders, accents, and semantic statuses, plus skip links, landmarks, form labels (`AuthGate`, `ProvidersPanel`, `Settings`, `Policies`, `Storage`), modal dialog naming, arrow-key grid navigation, and `Home`/`End`/arrow tablist keyboard behavior.
- **Deferred browser qualification:** Full live-Chromium `Playwright` + `@axe-core/playwright` audit remains deferred to interactive desktop/CI browser qualification (`conditional / follow-on`).

## Conditional Omissions & External-Environment Boundaries (Master Plan §17)

| Item / Requirement | Status and rationale |
|---|---|
| **Desktop Tauri 2 WebView2 native window shell & Authenticode signing** | `schmooze-app` provides headless loopback HTTP + `#bootstrap=<nonce>` + `Win32RootFolderPicker`/`RootLocator`/`DPAPI`; standalone Tauri 2 native `WebView2` wrapper binary and Authenticode code signing are deferred follow-on packaging items. |
| **`QA-019 / SEC-019` Heuristic spam classifier** | Intentionally omitted (`spam_classifier_shipped: false`). |
| **`MRC-025` QSV hardware transcode** | Deferred (`hw_accel_shipped: false`). |
| **`CFW-006` PAR2 repair / `CFW-018` Watched NZB inbox / `CFW-020` ZIP batch export** | Deferred (`par2_repair_shipped: false`, `watched_inbox_shipped: false`, `zip_export_shipped: false`). |
| **`CFW-026` Exclusions** | Excluded by specification: remote global indexing/search, hosted previews, plugins/scripts, unattended extraction/execution, subscription gating, posting/cancellation. |
| **100k endurance / p99 / RSS soak & live Playwright+axe-core** | 10k security-on scale (`ingest_ms=1301`, `query_p95_ms=2.5277`) qualified locally; full 100k endurance soak, p99/RSS telemetry, and headless Chromium Playwright+axe-core run deferred to CI/hardware qualification. |
| **1M / 1B-article scale & 7-day NVMe SMART endurance soak** | `blocked_external_env` (requires dedicated multi-TB NVMe hardware and full-size corpus). |
