# Orchestration Checkpoint

- **Phase:** Phase 1 Complete — Ready for Phase 1 -> Phase 2 Gate Review
- **Merged Phase 1 Commits on `main`:**
  - `27f3b57` — Async TLS RFC 3977/4643/8054 `SimServer` (`tests/nntp-sim`) and workspace dep freeze
  - `0e6ada9` — Worker C (`crates/engine/src/{query,grouping}`): Version-1 `QueryAst` SQL compiler, `schmooze_oracle` parity, deterministic grouping (`REVIEW_VERDICT: APPROVED`)
  - `948862f` — Worker D (`crates/media-worker`, `crates/desktop`): OS-confined media decoder (AppContainer/JobObject Windows, Landlock/seccomp/`PR_SET_PDEATHSIG` Linux), DPAPI storage, WebView2 authority confinement (`REVIEW_VERDICT: APPROVED`)
  - `1a40541` — Worker B (`crates/engine/src/{catalog,storage}`): `SqliteCatalog` (`>= 3051003`, `synchronous=FULL`, 10k ingest, `SRL-003` strict no-op, `checkpoint_passive`, `dbstat_bytes`, `MATERIALIZED` CTE duplicate-row ordering preservation), `PrivateRootManager` (stale `.root-*.tmp` cleanup + `0700`/DACL + `engine.lock`), `FilesystemIntentManager` (`REVIEW_VERDICT: APPROVED`, Claude session `87c81a67-6de9-4a79-b91e-ed0569748fac`)
  - `a9aaec9` — Worker A (`crates/engine/src/{nntp,reconstruction}`): TLS 1.2/1.3 NNTP pool, `COMPRESS DEFLATE`, 64-bit scoped article numbers, all RFC 3977 §6.1.1.2 empty-group forms (`0..=0`, `high + 1 == low`), bounded/deadline `overview()`, `Block::decode_yenc`, yEnc/ExtentMap/uuencode/MIME (`REVIEW_VERDICT: APPROVED`, Claude session `7fcf2373-a50b-4f1f-be2c-34555e9497bf`)
  - Phase 1 Integrator commit (current commit) — `crates/server/` unified same-origin auth (Windows 256-bit one-time nonce + Docker fail-closed dedicated hostname check + `__Host-schmoozenet_session; Secure; HttpOnly; SameSite=Strict; Path=/` + Argon2id-only concurrency-bounded login), fail-closed `AppState::new` hydrating `policy_rules` personal blocks, monotonic SSE (`Last-Event-ID`, `resync_required`, immediate `Poll::Ready` revocation preemption), RFC 9110 single-range (`206`/`416`/`503`/unknown unit `200`, security headers, bounded `<= 64 KiB / <= 250 ms` write stop via `tx.reserve()`), Windows AppContainer transient race retry (`crates/desktop/src/worker_windows.rs`), Lead-approved `crates/contracts/src/query.rs` fix, and `phase1_vertical_gate.rs` (`REVIEW_VERDICT: APPROVED`, Claude session `0c72a4bd-c25c-4357-8ff6-310d0ef2c457`).
- **Lead-Approved Frozen Contract Fix:**
  - `crates/contracts/src/query.rs`: Switched `MemberExpr`, `SetGateExpr`, and `QueryScope` from Serde internal tagging (`#[serde(tag = "...")]`) to adjacent tagging (`#[serde(tag = "...", content = "value", rename_all = "snake_case")]`) to fix Serde `E0275` infinite `TaggedSerializer` recursion on `Not(Box<Self>)` and tuple-variant JSON serialization. Covered by `query_ast_json_round_trip_all_recursive_and_scope_variants`. Frontend serializer in Phase 3+ must emit adjacent `{ "node": "...", "value": ... }` / `{ "scope": "...", "value": ... }` payloads.
- **Verified Two-Target Evidence:**
  - Windows (`cargo build --bin schmooze-media-worker && cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`): **61 passed, 0 failed** (contracts 3, desktop 6, engine 46, media-worker 1, nntp-sim 2, oracle 1, phase1_vertical_gate 2).
  - Linux Docker (`rust:1.99.1-bookworm`): **59 passed, 0 failed** (contracts 3, desktop 5, engine 45, media-worker 1, nntp-sim 2, oracle 1, phase1_vertical_gate 2).
  - Traceability & Lockfiles: `validate_traceability.py` (`401` requirements, `411` matrix checks, `0` errors); `audit_lockfiles.py` (`199` Cargo packages, `191` npm entries, `0` banned AI/copyleft deps).
- **Non-Blocking Items Tracked for Phase 2+:**
  1. `crates/desktop/src/worker_windows.rs`: serialize `CreateProcessW` handle inheritance or clear `HANDLE_FLAG_INHERIT` after spawn.
  2. `crates/desktop/src/container_fs.rs`: add FUSE/9p or strict local-FS allowlist alongside current network-FS denylist.
  3. `crates/server/src/sse.rs`: monitor `tx.closed()` in `forward_live_events` for immediate idle task cleanup when a client disconnects before the next event.
  4. `crates/server/tests/phase1_vertical_gate.rs`: add fast `insert_bytes` path 64 KiB / 250 ms revocation check and truncated-after-`=yend` `SimServer` fault coverage.
  5. Phase 3/5 `query/mod.rs` & `catalog/read.rs`: implement `predicate_json` evaluation (replacing coarse `OR d.target_kind='predicate'` guard), real keyset cursor pagination beyond initial `page_size`, and avoid double CTE materialization at scale.
- **Next:** Phase 2 (Durable Core Engine) planning review.
