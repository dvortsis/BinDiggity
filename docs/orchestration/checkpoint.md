# Orchestration Checkpoint

- **Active Milestone:** **Post-audit remediation** on top of commit `1744f77`. The unlimited-articles work (stages 1–4) is **built and benchmarked as libraries; the runtime cutover has not started** and awaits owner decision ADR-003. See [PLAN_AMENDMENTS_v21.1.md](../specifications/PLAN_AMENDMENTS_v21.1.md) for current status and roadmap, and [the audit](../../audit-report/FINAL_AUDIT_REPORT.md).
- **Status wording:** "Qualified" and "Complete" below mean the phase gate suites passed and an independent review approved. No requirement has per-requirement evidence in `test_matrix.yaml` yet (396 of 411 checks `pending`).
- **Active Orchestration Policy:** **Claude Code CLI** (`--agent claude --mode write`) is the active builder per explicit user direction (*"Continue with Claude Code, rather than Codex"* — do **not** use Codex or Codex Switch). Antigravity acts as orchestrator (planning, running `cargo`/frontend/Docker verification directly, checkpointing); fresh-context **Claude Code CLI** (`--agent claude --mode readonly`) performs independent reviews.
- **Prior Baseline Preserved:** Phase 6 Production Qualification (`35c87b2`, review `205e5d78-e09c-4fc7-b711-13ee473a7dd6` `APPROVED`) and earlier Phase 0–5 commits (`11ac732`, `7d46381`, `69fa1d2`, `0865087`, `f8b0e09`, `876e012`, `bc13594`, `4723728`).

## Audit 2026-12-22 (baseline `1744f77`)
- **Baseline on Linux:** `cargo fmt` clean; `cargo clippy -D warnings` **failed** (2 `unnecessary_cast` errors in `cfg(unix)` code never linted by the Windows-only CI); `cargo test --workspace` **failed 11 tests** because the suites need `bindiggity-app` and `bindiggity-media-worker`, which `cargo test` does not build; frontend 158/158; traceability and lockfile audits pass.
- **Fixed with the audit:** see the remediation section of the audit report. Next steps are roadmap items R2 onward in the plan amendments; R2 is owner decisions.
- **Open owner decisions:** DEC-001 (licence), DEC-002 (defaults), ADR-003 (hybrid store cutover vs feature-gate), and build/defer/descope for the unimplemented mandatory requirements listed in the amendments §5.

## Unlimited Articles Strategy — Independent Claude Code Reviews
- **Stage 1 (Phase 1 — Decouple Ingest & Fix SQLite Bottlenecks):**
  - Review 1 (`32f9fc1b-50ed-4f7f-beb8-08648aca2320`): `CHANGES_REQUESTED` (`B1`, `B2`, `W1`–`W4`).
  - Re-review (`66646b4e-c017-4e9f-9c19-404fefeed227`): **`REVIEW_VERDICT: APPROVED`**.
- **Stage 2 (`crates/cold-store` — Shared RocksDB 11.8.1 + C++ `FileSystemWrapper` Proof-1 Shim):**
  - Review (`79d96aea-27fb-4dac-b433-561d6f701590`): **`REVIEW_VERDICT: APPROVED`** (0 blockers; `W2`/`W4`/`W5` resolved; `W1`/`W3` residual risks documented in [SECURITY_MODEL.md](../SECURITY_MODEL.md)).
- **Stage 3 (Phase 2B — Hybrid SQLite Hot + Authoritative RocksDB Cold + Round 4 Protocols 1–6):**
  - Review 1 (`354426d6-59ef-4886-a38a-13d71240d03a`): `CHANGES_REQUESTED` (`B1`–`B4`, `W1`–`W6`).
  - Re-review (`b6133865-4fb6-4dd1-bb8f-0ed467ede9ce`): **`REVIEW_VERDICT: APPROVED`** (0 blockers; `B1`–`B4` closed; Protocol 6 sound).
- **Stage 4 (Phase 3 — Multi-Volume `BINDIGGITY_COLD_ROOT`, Packaging/Docs, Fault Suite, Revocation Gate, Benchmarks):**
  - Final Audit (`5e41648d-3171-4898-bc09-500aee33c653`): **`REVIEW_VERDICT: APPROVED`** (0 blockers; 1 non-blocking doc warning `W-1` in `docker-compose.yml:26-28`, resolved).

## Verified Evidence (Stages 1–4, recorded before the audit on the previous working tree)
- **Windows 11 Rust & Workspace Checks:**
  - `cargo fmt --all -- --check`: exit `0`
  - `cargo clippy --workspace --all-targets -- -D warnings`: exit `0` (all 8 crates)
  - `cargo test --workspace`: exit `0` (including Windows DPAPI, AppContainer, Phase 1–7 gates):
    - `bindiggity-cold-store`: `14/14` passed
    - `phase1_unlimited_gate.rs`: `4/4` passed (`schema_migrations == 9`)
    - `unlimited_articles_fault_suite.rs`: `9/9` passed (all 8 mandatory fault-injection gates)
    - `phase7_unlimited_revocation_gate.rs`: `4/4` passed
- **Linux Docker (`rust:1.99.1-bookworm`):**
  - `cargo test --locked -p bindiggity-cold-store -- --nocapture`: **`14 passed; 0 failed; 0 ignored`** (`0.09s`, `LINUX_CS_TEST_RC=0`), including unconditional Unix file-symlink rejection tests (`recursive_scan_rejects_database_file_symlink`, `recursive_scan_rejects_junction_or_link_at_manifest_name`, `redirected_root_and_internal_current_fail_before_open`, `checkpoint_and_native_file_creation_reject_redirects_after_open`).
- **Frontend (`frontend/`):**
  - `npm test -- --run`: 6 files, `158/158` passed
  - `tsc -b && vite build`: clean
- **Supply-Chain & Traceability Audits:**
  - `python scripts/audit_lockfiles.py`: `221` Cargo packages, `193` npm entries; `0` banned AI/copyleft deps
  - `python scripts/validate_traceability.py`: `401` unique requirements, `411` matrix checks, `0` errors
- **Hardened Production Docker Build & Smoke Test:**
  - `docker build -t bindiggity-unlimited:qual .`: exit `0` (`8m50s`; RocksDB 11.8.1 + C++ shim + `bindiggity-app` + `bindiggity-media-worker` + `frontend/dist`; precreated `UsenetData` and `UsenetCold` owned by `10001:10001` mode `0700`).
  - Runtime smoke test (`--read-only --cap-drop=ALL --security-opt no-new-privileges:true`, dual tmpfs roots, read-only Argon2 secret file, `BINDIGGITY_DEDICATED_HOSTNAME=usenet.example.org`, `BINDIGGITY_HOSTNAME_IS_DEDICATED=true`, `BINDIGGITY_COLD_ROOT=/var/lib/bindiggity/UsenetCold`): `HEALTHCHECK_RC=0`.
- **Frozen Phase 0 Contracts:** `crates/contracts/`, `migrations/0001_init.sql`, `crates/engine/src/catalog/interface.rs` — zero new edits beyond pre-existing `schmooze` → `bindiggity` rename.

## Windows 11 `--release` 1M `mixed` Benchmark (8 GiB Budget, 10K Batch)
| Metric | Phase 1 SQLite (`w=1`) | Phase 2B Hybrid (`w=1`) | Phase 2B Hybrid (`w=4`) |
| --- | --- | --- | --- |
| Sustained ingest | `2,635.4 art/s` | `20,624.1 art/s` (`18,532.4 art/s` w/ drain) | `17,428.1 art/s` (`15,563.6 art/s` w/ drain) |
| Storage total | `542.8 MB` (`542.8 B/art`, peak `1,145.2 MB`) | `269.6 MB` pre-drain (`174.5 MB` / `174.5 B/art` settled cold, peak `408.2 MB`) | `269.6 MB` pre-drain (`174.5 MB` settled cold, peak `424.2 MB`) |
| Hot SQLite | `475.2 MB` | `13.6 MB` | — |
| Browse p95 | `736.9 ms` | `1.93 ms` | `1.92 ms` |
| Thread expand p95 | `1,434.5 ms` | `1.86 ms` | `6.26 ms` |
| Cancel ack p95 | `0.0156 ms` | `0.0239 ms` | `0.1327 ms` |
| Duplicate replay | `723.5 ms` (`0 B` WAL growth) | `85.1 ms` (`2,152 B` cold growth) | `59.4 ms` |
| Lookup round p95 (`2.12M` keys) | — | `144.9 ms` | `59.3 ms` |
| Logical group removal | `24,346.9 ms` | `10.5 ms` (`DeleteRange` `1,273 ms`, reusable `340,727.5 ms`) | `15.0 ms` (`DeleteRange` `702 ms`, reusable `145,617.7 ms`) |
| Compaction drain / pending | passive ckpt `0.0255 ms` (`77,364` frames) | `5,472.7 ms` (`0`/`0`) | `6,873.7 ms` (`0`/`0`) |
| Block-cache hit rates (Filter / Index / Data) | — | `99.0%` / `99.3%` / `84.9%` | `99.0%` / `99.3%` / `84.8%` |

## Documented Conditional / Deferred Items
- **Live runtime cutover:** `DualRootConfig` validates `BINDIGGITY_COLD_ROOT` at startup (`crates/server/src/lib.rs`, `crates/desktop/src/main.rs`), while the live server binary still opens the SQLite-only catalog by default until follow-up runtime cutover wires `ColdStore` / `HybridCoordinator` as the default server store and connects the UI Tier B backup button to `hybrid_backup.rs`.
- **Multi-slot `db_paths`:** Descriptor validation supports multiple slots; `ColdStore` opens slot 0 only (OS pool spanning such as Unraid Btrfs/ZFS or Windows Storage Spaces is recommended so RocksDB stays single-directory with online `Checkpoint`).
- **Stage 2 Residual Security Risks (`W1`/`W3`):** Path check-then-use race (`W1`) and hard-link detection (`W3`) are explicitly documented with mitigations in [SECURITY_MODEL.md](../SECURITY_MODEL.md).
- **Hardware / Endurance Gates (`blocked_external_env`):** Multi-hour 100M / 500M / 1B endurance runs and 7-day NVMe SMART TBW hardware tests require dedicated hardware run time.
- **Prior Phase 6 Deferred Items (Master Plan §17):** Standalone Tauri 2 `WebView2` wrapper shell & Authenticode signing; `MRC-025`, `CFW-006`, `CFW-018`, `CFW-020`, `QA-019`; live Chromium `Playwright` + `axe-core`. See [QUALIFICATION_REPORT.md](../acceptance/QUALIFICATION_REPORT.md).
