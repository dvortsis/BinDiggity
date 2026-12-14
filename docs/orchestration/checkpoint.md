# Orchestration Checkpoint

- **Phase:** Phase 3 Complete — Ready for Phase 3 -> Phase 4 Gate Review
- **Prior Verified Commits Preserved (`11ac732`, `7d46381`):**
  - `27f3b57` (nntp-sim), `0e6ada9` (Worker C), `948862f` (Worker D), `1a40541` (Worker B), `a9aaec9` (Worker A), `11ac732` (Phase 1 Integrator), `7d46381` (Phase 2 Durable Core Engine).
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
- **Phase 3 Deliverables (`migrations/0003_grouping_and_browsing.sql`, `crates/engine`, `crates/server`, `frontend/`):**
  - Ordered migration `0003_grouping_and_browsing.sql` (`set_group_keys`, `grouping_rejections`, seeded `monotonic_id_floors`) + `MAX_SCHEMA_VERSION = 3` in `SqliteCatalog::open`.
  - Query pagination & hierarchy (`crates/engine/src/query/mod.rs`, `catalog/read.rs`): `QueryInputs.unbounded`, single-snapshot `execute_file_query_page_with_hierarchy` & `execute_set_query_page_checked`, null-mapped `Completeness`/`Availability` hierarchy buckets (`nullif(..., 'unknown')`), and `{rev}:{pol}:{offset}` cursor with `409 StaleRevision`.
  - Persistent grouping & corrections (`crates/engine/src/grouping/mod.rs`, `catalog/grouping_ops.rs`): `GroupKey::encode`/`decode`, `refresh_grouping` (monotonic IDs, in-place member updates, stale policy cleanup, non-keyed set reservation), `update_set_metadata`, `reject_set_member`, `reorder_set_members` (eligible-subset safe), `merge_sets`, `split_set`, reversible `record_personal_hide`/`clear_personal_hide`, and `list_hidden_files`.
  - Background job runner & endpoints (`crates/server/src/{worker.rs,api.rs}`, `engine/src/jobs/mod.rs`): `JobStore::claim_next_of_kind`, `JobRunner` for `GroupingRefresh` (always emitting `catalog_updated` + actual `job_updated` SSE even on mid-run cancel/pause), `POST /api/v1/jobs`, `POST /api/v1/grouping/refresh`, `/api/v1/sets/*`, `GET /api/v1/files/hidden`, `/api/v1/files/{id}/{hide,unhide}`, and double-option `null` clearing.
  - Zero-dep React 19 + TS accessible workspace (`frontend/src/{contracts.ts,api.ts,styles.css,App.tsx,App.test.tsx}`): adjacent-tag `QueryAst` serialization, WAI-ARIA `tablist`/`tabpanel` + arrow keys, hierarchy branch filtering, `Grid`/`Details`/`Threaded`/`Gallery`, manifest builder, set inspector, Hidden Files unhide panel, `Promise.allSettled` aux fetch, and `ApiError` `409` automatic page-1 recovery.
  - Independent Claude read-only review: `REVIEW_VERDICT: APPROVED` (session `f20fa82c-31d5-4eb6-81dc-46068f041b54`).
- **Verified Phase 3 Evidence:**
  - Windows (`cargo build --bin schmooze-media-worker && cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`): **72 passed, 0 failed** (contracts 3, desktop 6, engine 52, media-worker 1, nntp-sim 2, oracle 1, phase1_vertical_gate 2, phase2_durable_core_gate 4, phase3_browsing_grouping_gate 1).
  - Linux Docker (`rust:1.99.1-bookworm`): **70 passed, 0 failed** (`clippy -D warnings` clean).
  - Frontend (`cd frontend && npm run build && npm test`): `tsc -b && vite build` clean; **4 passed, 0 failed** (`App.test.ts` 1, `App.test.tsx` 3).
  - Traceability & Lockfiles: `validate_traceability.py` (`401` requirements, `411` matrix checks, `0` errors); `audit_lockfiles.py` (`199` Cargo, `191` npm, `0` banned).
- **Non-Blocking Follow-Ups Tracked for Phase 4+:**
  1. Phase 1/2 carryovers: `worker_windows.rs` handle inheritance serialization; `container_fs.rs` strict local-FS allowlist; `phase1_vertical_gate.rs` fast-path 64 KiB/250 ms revocation check & truncated-after-`=yend` fault coverage; Phase 5 `predicate_json` evaluation + keyset cursor beyond offset; `crawl.rs` placeholder `range_start/range_end` & CRC-less completeness spec audit.
  2. Phase 3 optional UI polish (`frontend/src/App.tsx`): preserve `"Catalog updated; reloaded page 1"` notice across automatic `useEffect` page-1 reload after `409` recovery instead of overwriting with standard `"Loaded N of M"` banner.
  3. Phase 4 scope: attach NNTP provider pools to `AppState` / `JobRunner` and enable `HeaderCrawl`, `FileRetrieve`, and `FileDownload` in `POST /api/v1/jobs` + media thumbnail/stream workers.
- **Next:** Phase 3 -> Phase 4 (Media Retrieval, Previews, Caching, Playback & Downloads) planning review.
