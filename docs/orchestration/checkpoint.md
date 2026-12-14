# Orchestration Checkpoint

- **Phase:** Phase 2 Complete — Ready for Phase 2 -> Phase 3 Gate Review
- **Phase 1 Commits Preserved (`11ac732`):**
  - `27f3b57` (nntp-sim), `0e6ada9` (Worker C query/grouping), `948862f` (Worker D sandbox/desktop), `1a40541` (Worker B catalog/storage), `a9aaec9` (Worker A nntp/reconstruction), `11ac732` (Phase 1 Integrator server + vertical gate).
  - Lead-approved `crates/contracts/src/query.rs` contract fix: `MemberExpr`, `SetGateExpr`, and `QueryScope` use adjacent tagging (`tag` + `content = "value"`); Phase 3 frontend AST serializer must emit `{ "node": "...", "value": ... }` / `{ "scope": "...", "value": ... }`.
- **Phase 2 Deliverables (`crates/engine`, `crates/server`, `migrations/0002_durable_jobs.sql`):**
  - Ordered migration `0002_durable_jobs.sql` (`durable_jobs` table + partial unique dedupe index `idx_durable_jobs_active_dedupe`) + fail-closed `MAX_SCHEMA_VERSION = 2` check in `SqliteCatalog::open`.
  - Crash-resilient `JobStore` (`crates/engine/src/jobs/mod.rs`) using typed `schmooze_contracts::JobId`, `state='running'` guard on `fail()`, `FailureClass::InternalPersistence` startup crash recovery (`reconcile_interrupted_jobs()` wired into `AppState::new`).
  - Atomic single-tx `SqliteCatalog::ingest_crawl_batch` + `list_unresolved_ranges` + `next_new_crawl_start` + `run_header_crawl` (`crates/engine/src/jobs/crawl.rs`) with pure-Rust `parse_rfc5322_date_utc`, duplicate single-part `display_filename` disambiguation, incomplete multi-part coalescing, `SRL-003` replay idempotency, and bounded retry of unresolved ranges without rescanning processed ranges.
  - Failover retrieval `retrieve_verified_file` (`crates/engine/src/retrieval/mod.rs`, `MAX_IN_MEMORY_RETRIEVE_BYTES = 128 MiB`, `mark_file_reconstructed` BLAKE3 conflict guard) and TOCTOU-guarded `download_and_publish` (`crates/engine/src/downloads/mod.rs`, post-retrieval `list_blocked_file_ids()` re-check + `get_local_copy_for_path`).
  - Server endpoints (`crates/server/src/api.rs`, `sse.rs` `tx.closed()` idle cleanup): `/api/v1/providers`, `/api/v1/groups`, `/api/v1/jobs`, `/api/v1/jobs/{id}/{,pause,resume,cancel}`, and `QueryPayload` with `search_phrase` support.
  - Independent Claude read-only review: `REVIEW_VERDICT: APPROVED` (session `5f1b56ab-19b9-4d73-8d2e-17fad673af16`).
- **Verified Phase 2 Two-Target Evidence:**
  - Windows (`cargo build --bin schmooze-media-worker && cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`): **69 passed, 0 failed** (contracts 3, desktop 6, engine 50, media-worker 1, nntp-sim 2, oracle 1, phase1_vertical_gate 2, phase2_durable_core_gate 4).
  - Linux Docker (`rust:1.99.1-bookworm`): **67 passed, 0 failed** (contracts 3, desktop 5, engine 49, media-worker 1, nntp-sim 2, oracle 1, phase1_vertical_gate 2, phase2_durable_core_gate 4).
  - Traceability & Lockfiles: `validate_traceability.py` (`401` requirements, `411` matrix checks, `0` errors); `audit_lockfiles.py` (`199` Cargo packages, `191` npm entries, `0` banned AI/copyleft deps).
- **Explicitly Scoped / Deferred to Phase 3 & Phase 4:**
  - Background job execution worker loop (driving queued `durable_jobs` asynchronously + active task cancellation signaling).
  - `POST /api/v1/jobs` HTTP enqueue route (paired with worker lifecycle).
- **Non-Blocking Follow-Ups Tracked for Phase 3+:**
  1. Phase 1 carryovers: `worker_windows.rs` handle inheritance serialization; `container_fs.rs` strict local-FS allowlist; `phase1_vertical_gate.rs` fast-path 64 KiB/250 ms revocation check & truncated-after-`=yend` fault coverage; Phase 3/5 `predicate_json` evaluation + keyset cursor pagination + CTE dedup.
  2. `crates/engine/src/jobs/crawl.rs`: do not pre-prune clamped partially-expired unresolved ranges prior to fetch completion (rely on post-scan update); document `crawl.rs` placeholder `range_start: 0, range_end: decl` in schema notes.
  3. `crates/engine/src/catalog/repository.rs`: order unresolved retries by `updated_at_utc ASC` or track retry counts to prevent starvation beyond `LIMIT 8`.
  4. Reconstruct / spec audit: verify whether posts lacking CRC metadata should reach `structurally_complete`.
- **Next:** Phase 2 -> Phase 3 (Browsing, Grouping, Frontend Integration) planning review.
