# Evidence index

### E-001: scripts/validate_traceability.py
- Class: E1
- Source: scripts/validate_traceability.py
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Windows 11 x86-64, Python 3.15.3
- Command: python -B scripts/validate_traceability.py
- Result: PASS: 401 unique requirements, 411 matrix checks, 0 empty-set mandatory requirements, 0 consistency errors; 396 mandatory requirements show 32 met, 61 partial, 303 none.
- Limitations: Structural and declared-evidence check only; does not execute linked tests or run --release mode.
### E-002: scripts/audit_lockfiles.py
- Class: E1
- Source: scripts/audit_lockfiles.py
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Windows 11 x86-64, Python 3.15.3
- Command: python -B scripts/audit_lockfiles.py
- Result: PASS: audit_lockfiles.py printed 407 distinct Cargo package names (431 Cargo.lock package records) and 167 npm entries; 0 banned AI/ML or copyleft dependencies reported.
- Limitations: Denylist and declared-SPDX screening only; does not inspect shipped native artifacts.
### E-003: Cargo workspace (fmt, build --bins, clippy)
- Class: E1
- Source: Cargo workspace (fmt, build --bins, clippy)
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Windows 11 x86-64, Rust 1.99.1
- Command: cargo fmt --check; cargo build --workspace --bins; cargo clippy --workspace --all-targets -- -D warnings
- Result: PASS: all three commands exited 0 at baseline 3e36ea4.
- Limitations: Compilation and lint assurance only; does not establish runtime or Linux cfg(unix) test behavior.
### E-004: Cargo workspace tests
- Class: E1
- Source: Cargo workspace tests
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Windows 11 x86-64, Rust 1.99.1, MSVC Build Tools
- Command: cargo test --workspace --no-fail-fast; cargo test --workspace --no-fail-fast --jobs 1
- Result: FAIL: parallel run exited 101 with os error 1455 (paging file too small); serialized run failed with MSVC LNK1140 (PDB limit exceeded) linking video_stills.
- Limitations: Host commit-memory and PDB limits prevented Rust test execution; no repository config was changed.
### E-005: Frontend build, Vitest, npm audit
- Class: E1
- Source: Frontend build, Vitest, npm audit
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Windows 11 x86-64, Node v26.15.1
- Command: npm --prefix frontend run build; npm --prefix frontend run test; npm --prefix frontend audit --omit=dev --json; npm --prefix frontend audit --json
- Result: Build PASS (exit 0); npm audit reported 0 prod and 0 dev vulnerabilities; Vitest exited 1 with 9 failed / 31 passed files (72 failed / 473 passed tests), Node v26.15.1 ExperimentalWarning for uninitialized localStorage, and React duplicate-key warnings 301 and 302 in App.test.tsx.
- Limitations: Exact root cause of every failing Vitest test requires rerun under a deterministic storage setup / supported Node version.
### E-006: Local cargo-deny availability probe
- Class: E1
- Source: Local cargo-deny availability probe
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Windows 11 x86-64, Rust 1.99.1
- Command: cargo deny --version
- Result: Not installed locally (cargo error: no such command deny).
- Limitations: Current RustSec/advisory scan results require CI execution of cargo-deny 0.22.3 on both targets.
### E-007: Tier B restore sidecar unlink before rename (lifecycle.rs)
- Class: E2
- Source: crates/engine/src/storage/lifecycle.rs:579-732; crates/desktop/src/main.rs:16-49; crates/engine/src/catalog/repository.rs:797-804
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: Tier B restore stages and checks the snapshot, links/copies live files to backups/replaced-catalog-*, removes live WAL/SHM sidecars, and then renames catalog.db without a durable restore state or startup recovery for replaced-catalog-*.
- Limitations: No crash or power-loss fault injection was executed.
### E-008: RocksDB message-index owner token reuse across restore
- Class: E2
- Source: crates/engine/src/catalog/message_index.rs:54-179; migrations/0014_scale_catalog.sql:12-33; crates/engine/src/catalog/browse_tests.rs:843-868
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: Messages::open accepts an existing RocksDB message-index whenever owner token matches and indexed high-water ID <= sqlite_sequence. Neither Tier B restore nor migration rotates an existing owner token, allowing divergent same-lineage histories to skip restored Message-IDs.
- Limitations: Requires divergent restore history with compatible sequence numbers; straight rewind below watermark is already rejected.
### E-009: Trigger-bypass GROUPS_OF_SEGMENT metadata mismatch
- Class: E2
- Source: crates/engine/src/catalog/crawl_ingest.rs:43-64,440-520; crates/engine/src/catalog/rejoin.rs:133-163; migrations/0014_scale_catalog.sql:50-81; migrations/0014_scale_catalog.sql:129-138
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: Trigger-bypass Batch::attach executes GROUPS_OF_SEGMENT with incoming candidate kind and post_date_utc instead of reading authoritative metadata from the destination files row, unlike migration 0014 triggers.
- Limitations: Only affects stored-article attachment introducing a newly discovered newsgroup for an existing matched file; catalog incidence unmeasured.
### E-010: find_part_marker multibyte UTF-8 whitespace panic
- Class: E2
- Source: crates/engine/src/jobs/crawl.rs:262-286,761-795; crates/engine/src/jobs/header_text.rs:1-62
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: find_part_marker computes name.rfind(char::is_whitespace).map_or(0, |i| i + 1) and slices UTF-8 directly. Multibyte whitespace causes an invalid char-boundary panic; principal crawl/NZB callers isolate task panics.
- Limitations: Static proof only; no live panic executed.
### E-011: Pre-admission aggregate thread spawning and soft cache limits
- Class: E2
- Source: crates/engine/src/catalog/aggregate.rs:32-47,101-188,241-257,330-453,473-546
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: Each distinct uncached aggregate key spawns a native catalog-aggregate OS thread before the 2/3-slot connected admission gate; cache has 64-entry / 256 MiB soft limits, but an individually oversized newest result is retained after eviction.
- Limitations: Outer HTTP handler permits (128) bound concurrent callers; peak RSS and thread saturation were not benchmarked.
### E-012: MAX_DISTINCT 1M-key singleton drop without incomplete flag
- Class: E2
- Source: crates/engine/src/catalog/grouped.rs:10-12,531-616; crates/engine/src/catalog/threaded.rs:208-261,698-714; crates/engine/src/catalog/facets.rs:223-310
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: When tally.len() > MAX_DISTINCT (1,000,000), tally.retain(|_, t| t.files > 1) silently drops singleton buckets without flagging results incomplete; subsequent repeats recount from zero and branch exactness derives from revision equality.
- Limitations: Overall raw file total continues incrementing; runtime frequency on real groups unmeasured.
### E-013: Thread branch offset pagination across cache evictions
- Class: E2
- Source: crates/engine/src/catalog/threaded.rs:375-432,556-715; crates/engine/src/catalog/browse.rs:159-211,456-501,1129-1162
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: File keysets survive crawl commits, but cached thread branch pagination stores list offsets; if the original cached list is evicted and growth is permitted, it obtains a newer list and applies the old offset, crossing reordered snapshots.
- Limitations: Frontend deduplication hides some duplicates but cannot restore skipped branch identities.
### E-014: Unweighted 128-permit NZB full-document buffering
- Class: E2
- Source: crates/server/src/api.rs:304-306,342-358,431-448,3014-3145; crates/engine/src/nzb/mod.rs:21-28,390-431,1173-1278
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: Common server semaphore admits 128 handlers without weighting memory. NZB import/preview extract full Bytes bodies (193 MiB cap) and export builds full XML Strings embedded in JSON without a separate byte-admission budget.
- Limitations: Theoretical 128 x 192 MiB = ~24 GiB arithmetic bound only; not measured RSS.
### E-015: PAR2 solver 8 GiB matrix allocations and MIN_STRIPE floor
- Class: E2
- Source: crates/engine/src/repair/solve.rs:18-21,84-109,152-167,194; crates/engine/src/repair/discover.rs:13-18,163-186; cached rust-par2 0.2.0 src/matrix.rs:13-27,97-108,154-162
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: PAR2 discovery allows up to 32,768 input blocks. At max missing blocks, simultaneous live matrix allocations reach 8 GiB (2 GiB equation matrix + 4 GiB augmented inversion matrix + 2 GiB extracted inverse before aug drops); separately in the rebuild phase, MIN_STRIPE (4 KiB) can push stripe buffers toward 256 MiB despite the nominal 128 MiB budget. Recovery byte math uses unchecked arithmetic.
- Limitations: Allocation sizes are arithmetic worst-case bounds at 32,768 missing blocks; not measured RSS.
### E-016: Resumed/legacy/concurrent downloads bypass 256 MiB reserve
- Class: E2
- Source: crates/engine/src/retrieval/assemble.rs:75-145,255-315,353-363,617-642; crates/engine/src/retrieval/fetch.rs:12-18,89-104
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: Sink::store checks part.file_size > free_limit only in the None branch; resumed stages seed state.size and bypass it, legacy appends bypass it, and concurrent downloads sample free space independently without a shared volume reservation.
- Limitations: ENOSPC write error handling exists, but recovery reserve can be exhausted before failure.
### E-017: Category block dialog omit-flag triggers auto_delete_on_block
- Class: E2
- Source: frontend/src/components/CategoryDialogs.tsx:106-129; crates/engine/src/policies/mod.rs:380-382; crates/server/src/api.rs:2815-2840; crates/server/src/automation.rs:208-270; migrations/0004_complete_product.sql:55
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: CategoryPolicyRequest.delete_local_copies is a defaulted bool (policies/mod.rs:380-382). CategoryDialogs.tsx:116 omits it when unchecked (sending false takes the same else branch at api.rs:2826-2834), triggering cleanup.finish(&s) which deletes unprotected copies when auto_delete_on_block is on.
- Limitations: No destructive deletion was executed; protected and externally modified copies retain guards.
### E-018: eligible_members omits predicate rules and scoped exceptions
- Class: E2
- Source: crates/engine/src/catalog/read.rs:475-504; crates/server/src/api.rs:2277-2324; crates/engine/src/policies/mod.rs:59-72,186-221; crates/engine/src/query/mod.rs:360-400
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: eligible_members SQL filters only direct logical_file, membership, and real_set rules; it omits predicate rules and scoped exceptions applied by the canonical query/policy compiler. Inspector and set menus consume these rows.
- Limitations: Downstream media retrieval still re-checks policy; metadata and set selection remain affected.
### E-019: NZB export lacks final revalidation and pre-disclosure
- Class: E2
- Source: crates/server/src/api.rs:3108-3145; crates/engine/src/nzb/mod.rs:1227-1278; frontend/src/components/nzbExport.tsx:16-74; InspectorDrawer.tsx:314-327; itemMenus.tsx:210-218
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: export_nzb runs require_retrieval before per-file reads and shared archive-password assembly, with no final session/policy revalidation before returning XML. Multiple UI flows auto-save XML before disclosing password inclusion.
- Limitations: No timed revocation race executed; archive passwords are distinct from login/provider passwords.
### E-020: BlockCleanup races with download and PAR2 publication
- Class: E2
- Source: crates/server/src/api.rs:675-715; crates/server/src/automation.rs:208-266; crates/engine/src/downloads/mod.rs:195-235; crates/engine/src/repair/mod.rs:720-755; crates/engine/src/storage/intents/staged.rs:566-612
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: block_file_handler snapshots unblocked copies before persisting a block and runs cleanup without acquiring the download transition lock; download and PAR2 publishers check policy before final publication without re-checking inside the commit boundary.
- Limitations: Subsequent retrieval still checks policy; newly finalized blocked copy can escape enabled auto-deletion.
### E-021: Installer recursive cleanup lacks data-root disjointness check
- Class: E2
- Source: packaging/windows/installer.nsi:175-188,229-279; packaging/linux/install.sh:23-25,49-89; packaging/linux/bindiggity:31-79; crates/desktop/src/bootstrap.rs:236-282; scripts/test_packages.py:184-219
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: Windows NSIS recursively deletes ui and third-party subtrees; Linux install/uninstall recursively replaces/deletes program trees. Neither root selection nor cleanup enforces disjointness from arbitrary custom data roots.
- Limitations: Default paths are disjoint; Windows test covers a sibling UsenetData folder directly under the install root.
### E-022: release.yml, ci.yml skip rule, and validate_traceability.py gaps
- Class: E2
- Source: .github/workflows/release.yml:13-100; .github/workflows/ci.yml:30-62,132-164; scripts/validate_traceability.py:110-146
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: release.yml publish job omits required CI pass and validate_traceability.py --release, pushing before draft creation. ci.yml:30-62,132-134 intentionally skips substantive rust jobs on equivalent PR trees with main caches (so workflow success alone does not prove release-SHA execution). validate_traceability.py:110-146 enforces active checks for verified reqs, but allows specified reqs with pending checks and evaluates only mandatory evidence statuses under --release.
- Limitations: Remote GitHub branch protections and approval settings are unavailable (E5).
### E-023: NZB bare-ampersand scan, export caps, and Win-1252 fallback
- Class: E2
- Source: crates/engine/src/nzb/mod.rs:169-245,389-552,1173-1276
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: unescape_xml scans the entire remaining suffix for a semicolon on every bare ampersand (O(n^2) worst case before 4,096-byte field limit). export_nzb checks file count only, omitting the importer's 192 MiB byte and 2M segment caps. decode_document falls back to Windows-1252 for all non-UTF-8 input.
- Limitations: No runtime benchmark executed for pathological NZB inputs.
### E-024: Crawl family Vec::insert(0) and grouped-list linear position()
- Class: E2
- Source: crates/engine/src/catalog/auto_grouping.rs:196-235,430-507,598-686; crates/engine/src/catalog/crawl_ingest.rs:480-492; crates/engine/src/catalog/grouped_list.rs:31-33,175-191,829-943
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: Crawl multipart matching scans family members and inserts at Vec index 0 (up to O(k^2) within skewed families); regrouping expands keys per file while holding writer. GroupedList::after uses linear .position() over self.ids (up to 10M IDs).
- Limitations: Typical distributions are mitigated by batch caps and caching; real skew/page-depth latency unmeasured.
### E-025: Tier A restore bypasses typed settings range validation
- Class: E2
- Source: crates/engine/src/settings.rs:11-37; crates/engine/src/accounts.rs:393-435; crates/engine/src/storage/lifecycle.rs:913-935,1185-1200,1327-1354
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: Generic settings reads discard deserialization errors; Tier A restore validates JSON syntax and selected keys then writes raw values without typed range validation for settings such as bandwidth limits.
- Limitations: Schedule loader and backup-policy clamping are stricter; cosmetic window state warns and defaults.
### E-026: WAL checkpoint teardown double-clear and VFS alignment
- Class: E2
- Source: crates/engine/src/catalog/checkpoints.rs:50-125,154-207; crates/engine/src/catalog/containment.rs:161-206,388-469
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: Shared::copy clears running/copying before returning; Ended::drop unconditionally clears running/copying/interrupt again after releasing the mutex and dropping the DB, allowing overlap with a newly spawned successor. ContainedFile wraps native sqlite3_file in Vec<u8> (1-byte Rust alignment).
- Limitations: No observed corruption or misaligned allocation; static interleaving and FFI layout concerns.
### E-027: group_removal error clearing, protection bit, and intent loop
- Class: E2
- Source: crates/server/src/group_removal.rs:135-154,222-235; crates/engine/src/catalog/group_removal.rs:68-75,105-160,565-574; crates/engine/src/storage/intents.rs:389-515
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: group_removal::resume treats any group_epochs Err (including DB errors) as removal complete and clears the durable marker. remove_group marks ordinary local copies in the same protected bit as bookmarks/policy protections. reconcile_intents returns early on non-classified item errors, skipping later intents.
- Limitations: No transient DB fault injected.
### E-028: Still/prefetch byte overshoot and permit release on cancel
- Class: E2
- Source: crates/engine/src/media/still.rs:18-28,148-264; crates/engine/src/media/prefetch.rs:21-34,208-239; crates/engine/src/retrieval/reader.rs:204-265; crates/server/src/playback_api.rs:180-198,341-365,653-713
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: read_start appends entire articles after clamping count >= 1, and prefetch validates bytes post-fetch. Still semaphore permit lives on the request future rather than inside spawn_blocking, releasing capacity when cancelled while decode continues.
- Limitations: Per-article 32 MiB cap and process deadlines still apply.
### E-029: Range/playback bypass 250 ms auth; delayed thumbnail check
- Class: E2
- Source: crates/server/src/api.rs:92-103,1139-1179; crates/server/src/auth.rs:88-116,675-697; crates/server/src/range.rs:20-35,301-338,371-479; crates/server/src/playback_api.rs:653-713
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: Production serve_reader_with_range passes None for the separate 250 ms timed authorizer; normal checks use AuthManager::is_file_blocked with synchronous pooled SQLite fallback and 1s allowed-result cache invalidated on rule edits.
- Limitations: Delayed thumbnail completion (api.rs:1213-1268) also rechecks file policy without a final session check.
### E-030: JobStore::list full materialization and lazy SSE pruning
- Class: E2
- Source: crates/engine/src/jobs/mod.rs:280-398,613-691; crates/server/src/worker.rs:490-528,667-675; crates/server/src/sse.rs:56-134,160-181,250-334
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: JobStore::list materializes the entire durable_jobs table (payloads/errors) for downloads, group matching, and shutdown requeue. SSE Bus::subscribe pushes into a Vec without drop-owned removal or per-session/global cap (lazy prune on publish).
- Limitations: Long-lived completed-job and reconnect-churn scale not measured.
### E-031: Threaded off-top refresh, pending loops, and missing SSE event
- Class: E2
- Source: frontend/src/components/ThreadedBrowseView.tsx:139-155,260-363,379-420; frontend/src/components/threadRows.ts:25-115; frontend/src/components/liveRefresh.ts:5-70; frontend/src/App.tsx:413-473
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: Off-top refresh calls updateNodes retaining old leaves while copying fresh counts/cursor; markBranch/selectBranch treat missing cursor as complete. useLiveRefresh repeats 'soon' indefinitely without cap; summary error breaks polling without clearing pending notice. Workspace misses direct file_blocked SSE event.
- Limitations: Static state-transition analysis; live race not executed.
### E-032: Duplicate SameSource proxy, saved-search gaps, RulesReviewView
- Class: E2
- Source: crates/engine/src/duplicates.rs:124-144,195-250,278-357; frontend/src/components/FileEvidence.tsx:71-115; frontend/src/components/SavedViewsPanel.tsx:45-85; frontend/src/components/RulesReviewView.tsx:101-123
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: duplicates.rs uses first_article as source_key and any-article overlap as SameSource. SavedViewsPanel warns and omits phrase, branch, and within-group refinements. RulesReviewView concatenates content-type searches without full ID deduplication.
- Limitations: Folding is reversible; duplicate-key stack attribution remains E4 until rerun.
### E-033: exFAT nonce/WebView2 exposure, vault key file, admin hash
- Class: E2
- Source: crates/desktop/src/app.rs:72-108,289-294; crates/desktop/src/shell/mod.rs:201-230; crates/engine/src/storage/private_root.rs:364-434; crates/engine/src/storage/credentials.rs:108-164,297-380; docker-compose.yml; packaging/docker/compose.yml; packaging/unraid/bindiggity.xml
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: Windows exFAT exception skips ACL checks for the whole root including runtime/bootstrap.nonce and runtime/webview2. Linux Compose templates leave BINDIGGITY_VAULT_KEY_FILE commented (plaintext vault fallback); Unraid supplies BINDIGGITY_ADMIN_PASSWORD_HASH via env var.
- Limitations: Windows DPAPI protects provider password on exFAT; Linux key-file ChaCha20-Poly1305 encryption works when configured.
### E-034: Login throttle, ~30s shutdown waits, Docker/Unraid healthcheck
- Class: E2
- Source: crates/server/src/auth.rs:13-29,335-486,513-673,699-741; crates/server/src/lib.rs:242-298; packaging/docker/Dockerfile:53-76; packaging/unraid/bindiggity.xml:13
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: Global login throttle (10 failures/60s) blocks new logins across all clients while existing sessions remain usable. Sequential shutdown waits total ~30s vs 20s Docker/Unraid stop timeout; slow migration returns 503 while HEALTHCHECK expects 200.
- Limitations: Host/Origin/CSRF, Argon2id floor (19456 KiB, 2 iters), and __Host- cookie flags verified statically.
### E-035: Windows file_opener handle release before ShellExecute
- Class: E2
- Source: crates/server/src/saved_files_api.rs:86-138; crates/desktop/src/file_opener.rs:34-57,96-115; crates/engine/src/downloads/mod.rs:18-42,118-138
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: saved_files_api verifies managed file via handle, closes it, and passes reconstructed pathname to ShellExecute in file_opener.rs. OPENS_DIRECTLY allowlist excludes scripts/executables/SVG.
- Limitations: Exploitation requires a concurrent writer able to swap the path; heightened on permissionless exFAT.
### E-036: Path/filename diagnostic logging and log-rotation accounting
- Class: E2
- Source: crates/desktop/src/logging.rs:11-43,58-102; crates/engine/src/policies/mod.rs:304-326,460-484,1250-1276; crates/contracts/src/error.rs:26-29; crates/server/src/automation.rs:240-262; crates/server/src/worker.rs:1389-1392
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: UnsafePathRedirection and ExternalFileConflict embed relative paths/filenames in Display text, logged via %err/%error in automation and worker warnings. Desktop log rotation resets byte count before rename and ignores non-NotFound rename errors.
- Limitations: No credential leakage demonstrated; SEC-009 specifically targets credentials in logs.
### E-037: FFmpeg/Docker provenance, cache key, Caddy tag, and notices
- Class: E2
- Source: .github/actions/windows-ffmpeg/action.yml:12-37; packaging/ffmpeg/build.sh:12-49; packaging/ffmpeg/build-windows.sh:15-60; packaging/docker/Dockerfile:3-76; packaging/docker/compose.yml; scripts/generate_third_party.py:19-188; scripts/audit_lockfiles.py:108-143,182-205; packaging/ffmpeg/build.sh:34-49; packaging/ffmpeg/build-windows.sh:50-68
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: Docker bases and GitHub Actions are SHA/digest-pinned; Windows FFmpeg source is SHA256-verified. audit_lockfiles.py screens Cargo/npm only; generate_third_party.py:103-126 ingests --extra native manifests checking only notice-text presence without license-approval enforcement. Apt/MSYS2 float, Windows FFmpeg cache key covers packaging files only, optional Caddy uses a tag, and final static-link SBOM completeness is unverified.
- Limitations: No compromised dependency or license violation asserted.
### E-038: Additive frozen crates/contracts/src/query.rs diff
- Class: E2
- Source: crates/contracts/src/query.rs:4,82-165,241-244,317-324; git diff 1744f77..3e36ea4 on frozen files
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: 62 lines added to frozen crates/contracts/src/query.rs (media attributes, Matches variant) while keeping semantic_version: 1. migrations/0001_init.sql and catalog/interface.rs are unchanged.
- Limitations: Additive change; remote PR approval provenance is unavailable (E5).
### E-039: Registry/matrix counts and CFW-006 PAR2 flag contradiction
- Class: E2
- Source: docs/requirements/registry.yaml; docs/acceptance/test_matrix.yaml; docs/acceptance/evidence/*.yaml (94 entries); crates/engine/Cargo.toml:22; crates/server/src/api.rs:430,3201-3206; crates/server/src/worker.rs:966-967,1025-1035
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: 13 families, 396 mandatory + 5 conditional (QA-019, MRC-025, CFW-006, CFW-018, CFW-020); all 5 flags false, yet PAR2 (CFW-006) is implemented, routed, executed in worker, and marked met in evidence. All 401 registry evidence_paths empty and 411 matrix evidence_path null.
- Limitations: Static count verification; CFW-021 is mandatory with NZB fallback and optional external connector.
### E-040: Linux and Windows media-worker OS sandbox inspection
- Class: E2
- Source: crates/media-worker/src/{main,linux,windows}.rs; crates/desktop/src/{worker_linux,worker_windows,video_tools_windows}.rs; crates/video-job/src/lib.rs
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: Linux worker applies PDEATHSIG, RLIMIT, no_new_privs, Landlock, and arch-checked seccomp before untrusted input. Windows broker creates suspended AppContainer+JobObject with handle allowlist and 5-var env, verifying confinement before resume. FFmpeg uses typed args from video-job.
- Limitations: Static assurance only; runtime sandbox escape tests require execution on Linux and Windows.
### E-041: NNTP TLS/wire, yEnc, legacy.rs, Pattern, compaction, backup
- Class: E2
- Source: crates/engine/src/nntp/{mod,wire,xzver,governor}.rs; crates/engine/src/reconstruction/{mod,yenc,legacy}.rs; crates/engine/src/query/{pattern,expr}.rs; crates/engine/src/catalog/compact.rs; crates/engine/src/storage/backup_upkeep.rs
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: NNTP enforces TLS 1.2/1.3 cert/hostname verification, bounded replies/lines, lenient Bytes/Lines parsing, and session reuse. yEnc uses checked ranges and strict part CRCs. legacy.rs is actively called by retrieval/fetch.rs. Pattern::matches uses iterative latest-wildcard retry. Compaction implements checked VACUUM INTO + crash state files.
- Limitations: Static implementation assurance; live provider interoperability and power-loss tests unexecuted.
### E-042: WebView2 shell confinement, frontend UX, and test-setup.ts
- Class: E2
- Source: crates/desktop/src/shell/{mod,view}.rs; crates/desktop/src/app.rs; frontend/src/a11y.test.tsx; frontend/src/test-setup.ts; frontend/vite.config.ts; frontend/src/components/interaction.tsx; frontend/src/components/contextMenu.tsx; frontend/src/components/editMenu.ts; frontend/src/components/LongList.tsx; frontend/src/components/format.ts
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: wry/tao shell confines navigation to loopback authority and disables release devtools. Frontend includes native dialog modality, masked-input copy/cut suppression, reduced-motion styles, virtualization, and shared filter normalization. test-setup.ts stubs matchMedia only, leaving localStorage unset across suites.
- Limitations: No live WebView2 network trace, browser axe-core, or screen-reader session performed.
### E-043: SQLite PRAGMAs, migrations 1-9/12-18, crawl, oracle, nntp-sim
- Class: E2
- Source: crates/engine/src/catalog/repository.rs:845-1044,1293-1358; crates/engine/src/catalog/containment.rs:708-831; crates/engine/src/jobs/{crawl,schedule,group_crawl}.rs; crates/engine/src/archives/mod.rs; crates/engine/src/downloads/folders.rs; crates/engine/src/catalog/retention.rs; tests/{oracle,nntp-sim}/
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: SQLite enforces WAL, synchronous=FULL, foreign_keys=ON, trusted_schema=OFF; migrations 1-9 and 12-18 registered (18 max). Decoupled crawl pipeline uses bounded queues and lock_after_others writer priority. Archive inspection is header-only (7z container entry only). Independent query oracle and NNTP simulator exist. No circular lock cycle found in inspected normal paths.
- Limitations: Universal deadlock freedom under all fault/cancellation interleavings remains unverified.
### E-044: Recent PRs (#70-#81), marker scan, and worker --self-test
- Class: E2
- Source: git log -n 40 --oneline; crates/server/src/stuck_jobs.rs; crates/engine/tests/large_download_memory.rs; crates/desktop/src/self_check.rs; crates/media-worker/src/main.rs:60-156
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: Recent PRs (#70-#81) added stuck-crawl restarts, async group removal, nonblocking NZB export, immediate lists/pending counts, background checkpoints, and thread-tree fixes with regression tests. No TODO/FIXME/HACK/todo!/unimplemented! markers found in inspected production roots. Worker --self-test remains compiled in.
- Limitations: PR numbers reflect merge messages; remote PR review threads unavailable.
### E-045: Documentation lag across amendments, SECURITY_MODEL, DEPLOYMENT
- Class: E3
- Source: docs/specifications/PLAN_AMENDMENTS_v21.1.md; docs/SECURITY_MODEL.md; docs/ARCHITECTURE.md; docs/DATA_MODEL.md; docs/DEPLOYMENT.md; README.md; docs/acceptance/evidence/security-and-dependencies.yaml:12; crates/desktop/src/shell/mod.rs:213-233; crates/desktop/src/shell/view.rs:207,290-292
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Documentation review
- Command: none
- Result: Multiple docs lag code at 3e36ea4: amendments describe zero evidence, inactive automation, unresolved subject parsing, and missing SBOM; SECURITY_MODEL calls WebView2 planned; DATA_MODEL centers on migrations 8-9/hybrid; DEPLOYMENT cites 128 MiB download ceiling and omits restore-binary version caution; README understates active RocksDB message-index; security-and-dependencies.yaml:12 still says native WebView handover does not exist despite shell/mod.rs:213-233.
- Limitations: Documentation expectations vs runtime verified statically.
### E-046: ADR-002 and ADR-003 historical benchmark records
- Class: E3
- Source: docs/decisions/ADR-002-acceptance-and-benchmark-budgets.md; docs/decisions/ADR-003-sqlite-catalog-with-derived-rocksdb-index.md
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Documentation review
- Command: none
- Result: ADR-003 retains SQLite authority + derived RocksDB message-index. Recorded synthetic measurements reach 100M articles (~400 B/article, page p95 <= 71 ms, cold filtered counts 209-287 s) and 10M thread expansion (45 ms). Historical ingest < 50k/s budget.
- Limitations: Historical container benchmarks, not rerun at 3e36ea4; 1B scale unmeasured.
### E-047: audit-report/FINAL_AUDIT_REPORT.md (baseline 1744f77, 2026-12-22)
- Class: E3
- Source: audit-report/FINAL_AUDIT_REPORT.md (baseline 1744f77, 2026-12-22)
- Revision: 1744f77
- Date: 2026-12-22
- Environment: Historical reference
- Command: none
- Result: Prior full audit recorded 32 findings (0 P0, 8 P1, 15 P2, 9 P3) at 1744f77. 1,032 files changed between 1744f77 and 3e36ea4; used strictly for delta reconciliation, never as current proof.
- Limitations: Historical snapshot only.
### E-048: Master plan crosswalk and documented external blockers
- Class: E3
- Source: docs/PRODUCT_REQUIREMENTS.md; docs/specifications/USENET_BROWSER_MASTER_PLAN_v21.md:1749-1762; docs/orchestration/blockers.json
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Documentation review
- Command: none
- Result: Master plan defines 401 requirements, historical competitor crosswalk (Pan, SABnzbd, NZBGet, Easynews, NZBHydra2, NewsLeecher), and documented external blockers (real provider, endurance hardware, signing keys, human usability cohort).
- Limitations: No live competitive market research or external blocker check performed.
### E-049: App.test.tsx duplicate-key warnings attribution (301, 302)
- Class: E4
- Source: frontend/src/App.test.tsx:775-782,1316-1346; Parent Vitest warning output
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inference
- Command: none
- Result: Plausible attribution of React duplicate-key warnings (301, 302) to RulesReviewView.FilePicker concatenating type-keyed searches against reused test fixture IDs.
- Limitations: Component stack trace was not captured; confirm when frontend test suite runs cleanly.
### E-050: Runtime execution and Linux/Windows host checks
- Class: E5
- Source: Runtime execution and Linux/Windows host checks
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Not available in read-only Windows audit
- Command: none
- Result: Unavailable: completed Rust workspace tests (host paging/PDB limits), Linux Landlock/seccomp/container execution, live cargo-deny advisory scan, physical exFAT volume tests, power-loss/crash injection, current-HEAD SQL EXPLAIN/perf benchmarks, and 1B-article endurance soak.
- Limitations: Read-only audit mode plus Windows host resource limits; execute on qualified CI/lab runners.
### E-051: Browser, live provider, accessibility, and production telemetry
- Class: E5
- Source: Browser, live provider, accessibility, and production telemetry
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Not available in read-only audit
- Command: none
- Result: Unavailable: real NNTP provider crawl/tuning, WebView2 network traffic trace, live browser/Playwright/axe-core/screen-reader accessibility audit, live Unraid server deployment, production feature utilization telemetry, and live competitive market research.
- Limitations: External hardware, accounts, and assistive-technology sessions outside audit environment.
### E-052: Remote governance, registry, release artifacts, and legal review
- Class: E5
- Source: Remote governance, registry, release artifacts, and legal review
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Not available in read-only audit
- Command: none
- Result: Unavailable: GitHub branch protection and PR approval records (incl. frozen query.rs), GHCR namespace ownership and published image digest, Authenticode signing keys, final built release archives for full artifact-level licensing/SBOM verification, and qualified legal counsel review.
- Limitations: Remote/external systems and legal review outside read-only repository scope.
### E-053: crates/server/src/worker.rs:85-138
- Class: E2
- Source: crates/server/src/worker.rs:85-138; crates/engine/src/presets.rs:101-121,229-232; crates/server/src/api.rs:1388-1395; crates/engine/src/jobs/crawl.rs:326-337
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Claude Code Opus 5.6 deep-dive; D->A cross-check (severity_adjusted P2->P3))
- Command: none
- Result: automatic_destinations replaces any filename failing valid_filename wholesale with file_{id}.bin instead of calling presets::safe_name (which itself cuts multibyte names at 254 bytes from the end, losing extension). Batch manifests pass dest_rel_path: None. Confirmed by D->A cross-check.
- Limitations: Static source inspection only; runtime download collision and multibyte length behavior not executed.
### E-054: crates/engine/src/policies/mod.rs:185-202,250-257,901-945,1136-1160
- Class: E2
- Source: crates/engine/src/policies/mod.rs:185-202,250-257,901-945,1136-1160; crates/engine/src/query/mod.rs:419,492; frontend/src/components/RulesReviewView.tsx:30,232-239; crates/server/src/api.rs:2957-2967; crates/server/src/automation.rs:240-265
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Claude Code Opus 5.6 deep-dive; D->A cross-check (narrowed P2))
- Command: none
- Result: add_exception checks only that exception kind is known and rule exists, not target existence or rule/exception compatibility. logical_file works on every rule; membership also works on real_set in policy evaluation but not in browse; all other cross-kind pairs have no effect. Narrowed by D->A cross-check.
- Limitations: Static inspection only; auto_delete_on_block deletion sequence was traced, not executed (off by default).
### E-055: frontend/src/viewer/DetachedViewer.tsx:37-45,52-55,66
- Class: E2
- Source: frontend/src/viewer/DetachedViewer.tsx:37-45,52-55,66; frontend/src/App.tsx:454-471; crates/server/src/sse.rs:257-263,313-315
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Claude Code Opus 5.6 deep-dive; D->A cross-check (narrowed + P3->P4))
- Command: none
- Result: DetachedViewer subscribes only to revoked and connection_updated, omitting open and error handlers used by App.tsx to detect permanently closed EventSource after HTTP 401/proxy errors. Connected sessions still receive revoked within 15s and media errors trigger checkSession. Narrowed by D->A cross-check.
- Limitations: Static frontend/SSE analysis; live disconnected-session flow not executed.
### E-056: frontend/src/viewer/MediaPlayer.tsx:161-174,272-286
- Class: E2
- Source: frontend/src/viewer/MediaPlayer.tsx:161-174,272-286; frontend/src/viewer/playback.test.tsx:94-102
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Claude Code Opus 5.6 deep-dive; self-reviewed only)
- Command: none
- Result: seekGenerated buffered branch clears timer and moves video position without incrementing seekGeneration, allowing an in-flight planSeek response to pass its generation check and overwrite playback.
- Limitations: Static control-flow trace; seek timing race not reproduced in browser.
### E-057: frontend/src/viewer/MediaPlayer.tsx:289-296,340,347,350-355
- Class: E2
- Source: frontend/src/viewer/MediaPlayer.tsx:289-296,340,347,350-355; crates/server/src/playback_api.rs:660; frontend/src/viewer/playback.test.tsx:108-117
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Claude Code Opus 5.6 deep-dive; self-reviewed only)
- Command: none
- Result: pump turns a 0-byte pipe read from an exited FFmpeg worker into a normal EOF. Per HTML media event order, pause fires before ended, clearing wanted.playing so reopen reloads at the position paused.
- Limitations: Event order derived from HTML standard; not observed live with a terminated FFmpeg worker.
### E-058: frontend/src/components/PanePreview.tsx:82-94
- Class: E2
- Source: frontend/src/components/PanePreview.tsx:82-94; frontend/src/components/InspectorDrawer.tsx:82-88,289-297; frontend/src/App.tsx:539,647; crates/server/src/playback_api.rs:89-121
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Claude Code Opus 5.6 deep-dive; self-reviewed only)
- Command: none
- Result: Opening the viewer does not unmount or pause an active video in the preview drawer and does not transfer position. For converted streams, admit allows one stream per session and file, causing mutual eviction.
- Limitations: Static ownership trace; exact browser error/eviction timing depends on buffering.
### E-059: crates/engine/src/watches.rs:169-193,497-593
- Class: E2
- Source: crates/engine/src/watches.rs:169-193,497-593; migrations/0013_accounts_watches_presets.sql; migrations/0014_scale_catalog.sql:315-321; crates/engine/src/catalog/crawl_ingest.rs:540-548
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Claude Code Opus 5.6 deep-dive; self-reviewed only)
- Command: none
- Result: No writer of watch_dirty_files reacts to set_members inserts or sets.set_tag updates, so watches scoped to a set or filtered by set tag miss files added later.
- Limitations: Static trigger and writer enumeration; automatic grouping race frequency unmeasured.
### E-060: crates/engine/src/watches.rs:21,383-495
- Class: E2
- Source: crates/engine/src/watches.rs:21,383-495; crates/server/src/automation.rs:81-102
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Claude Code Opus 5.6 deep-dive; self-reviewed only)
- Command: none
- Result: automation::tick runs six upkeep tasks sequentially on one blocking thread. Watch evaluation iterates in name order sharing a 2-second budget, and seed runs up to 120s without checking the stop flag.
- Limitations: Control-flow review only; actual watch backlog and shutdown delay not measured.
### E-061: crates/engine/src/catalog/maintenance.rs:216-228,716-726
- Class: E2
- Source: crates/engine/src/catalog/maintenance.rs:216-228,716-726; migrations/0001_init.sql:65-72; migrations/0003_grouping_and_browsing.sql:15-24; crates/engine/src/catalog/group_removal.rs:224-231,327,391-405; crates/engine/src/catalog/repository.rs:438-509
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Claude Code Opus 5.6 deep-dive; D->A cross-check (confirmed A-F-021 origin; B-F-025 merged))
- Command: none
- Result: execute_prune deletes only logical_file rules, leaving source_observation/membership rules, their exceptions, and emptied sets behind while location_id lacks a monotonic floor (file/set/membership IDs have floors). Confirmed by D->A cross-check.
- Limitations: UI rule form cannot create source_observation rules (API/restored backup only); ID reuse reasoned from schema, not executed.
### E-062: crates/engine/src/media/prefetch.rs:38-44,176-188
- Class: E2
- Source: crates/engine/src/media/prefetch.rs:38-44,176-188; frontend/src/components/MediaViewerDialog.tsx:140-147,237; frontend/src/api.ts:573-575; crates/server/src/api.rs:659
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Claude Code Opus 5.6 deep-dive; self-reviewed only)
- Command: none
- Result: Prefetch keeps one global scope across windows, never reads the generation field, and receives no clear request when a viewer unmounts.
- Limitations: Static inspection; unwanted fetch count applies only with optional_automation and auto_prefetch enabled.
### E-063: crates/engine/src/archives/mod.rs:306-380
- Class: E2
- Source: crates/engine/src/archives/mod.rs:306-380; crates/server/src/api.rs:300,342-358,3229-3254,3594; crates/server/src/automation.rs:170-206; crates/server/src/worker.rs:1012; migrations/0004_complete_product.sql:56
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Claude Code Opus 5.6 deep-dive; A->B cross-check (severity_adjusted P1->P2; Python 64-bit model))
- Command: none
- Result: inspect_rar5 performs unchecked pos + 4 and accepts end.checked_add(data) up to usize::MAX without bounds/progress checks. Python 64-bit wrapping model cycled indefinitely without adding entries (~60-197 bytes). Release builds have no overflow-checks (wrap); debug panics. off_runtime runs inspect_archive on the blocking pool (not Tokio async worker); auto_extract is off by default. Narrowed by A->B cross-check.
- Limitations: Reproduced in Python 64-bit arithmetic model, not executed against compiled Rust binary.
### E-064: crates/engine/src/query/mod.rs:378-400
- Class: E2
- Source: crates/engine/src/query/mod.rs:378-400; crates/engine/src/policies/mod.rs:358,396,679-685,794-844; frontend/src/components/CategoryDialogs.tsx:97,116
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Claude Code Opus 5.6 deep-dive; A->B cross-check (confirmed P2; Python SQLite 3.53.4 model))
- Command: none
- Result: scoped_ctes joins enabled predicate rules with tests.join(" OR ") inside a correlated NOT EXISTS; SQLite counts height ~2N+20 against max depth 1,000. In-memory Python SQLite 3.53.4 model passed 488 simple terms and failed above 488 (production threshold depends on predicate shape and bundled SQLite 3.55.0). No cap exists on total predicate rules. Confirmed by A->B cross-check.
- Limitations: Exact threshold modeled on SQLite 3.53.4 rather than bundled SQLite 3.55.0.
### E-065: crates/engine/src/catalog/group_removal.rs:189-250,322,391-433
- Class: E2
- Source: crates/engine/src/catalog/group_removal.rs:189-250,322,391-433; migrations/0016_archive_passwords.sql:14-15,23-27; crates/engine/src/catalog/rejoin.rs:134-198; crates/engine/src/passwords.rs:478-498
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Claude Code Opus 5.6 deep-dive; A->B cross-check (severity_adjusted P2->P3; Python SQLite model))
- Command: none
- Result: apply_removal runs under WithoutTriggers so FK cascades empty file_passwords without firing file_passwords_last_one (confirmed in Python SQLite model), leaving unreachable archive_passwords rows. rejoin::remove_singles neither copies password links nor exempts linked files. execute_prune keeps triggers on. Narrowed by A->B cross-check.
- Limitations: Orphaned password behavior modeled in Python SQLite, not executed on Rust binary.
### E-066: crates/engine/src/catalog/maintenance.rs:253-261,1005-1139
- Class: E2
- Source: crates/engine/src/catalog/maintenance.rs:253-261,1005-1139; crates/engine/src/catalog/group_removal.rs:396-397; crates/engine/src/jobs/crawl.rs:1318-1332; crates/engine/src/catalog/crawl_coverage.rs:127-137; frontend/src/components/StorageBackupPanel.tsx:148,169
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Claude Code Opus 5.6 deep-dive; A->B cross-check (confirmed P2))
- Command: none
- Result: PRUNE_RANGES_SQL marks every range with r.state<>'pruned' (including partial and unresolved) as pruned, unlike automatic retention (state='processed'). Normal retries and recrawls skip pruned ranges. Confirmed by A->B cross-check.
- Limitations: Static query inspection; prune test covers only processed ranges.
### E-067: crates/engine/src/catalog/message_index.rs:92-99,105-178
- Class: E2
- Source: crates/engine/src/catalog/message_index.rs:92-99,105-178; crates/cold-store/src/message_index.rs:79,105-110; crates/engine/src/catalog/browse_tests.rs:866; docs/DEPLOYMENT.md:29
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Claude Code Opus 5.6 deep-dive; A->B cross-check (confirmed P2))
- Command: none
- Result: Messages::open rebuilds only on open error or token/state mismatch. Errors from index.state(), find(), and add() return directly without dropping the handle or marking for rebuild. Existing test corrupts only CURRENT. Confirmed by A->B cross-check.
- Limitations: Static error-path inspection; data-block SST corruption not fault-injected.
### E-068: crates/engine/src/catalog/maintenance.rs:677-746
- Class: E2
- Source: crates/engine/src/catalog/maintenance.rs:677-746; crates/engine/src/catalog/group_removal.rs:192-204; frontend/src/components/StorageBackupPanel.tsx:148,169
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Claude Code Opus 5.6 deep-dive; A->B cross-check (narrowed P2))
- Command: none
- Result: plan_prune acquires the writer lock for preview; execute_prune runs in one IMMEDIATE transaction and runs full FTS rebuild whenever deleted_files > 0 (ignoring how few files were deleted, unlike group_removal's >3x threshold). Narrowed by A->B cross-check.
- Limitations: Static inspection; wall-clock stall duration unmeasured on large catalogs.
### E-069: crates/engine/src/catalog/message_index.rs:56-103
- Class: E2
- Source: crates/engine/src/catalog/message_index.rs:56-103; crates/engine/src/catalog/crawl_ingest.rs:683; crates/engine/src/catalog/ingest.rs:136; crates/engine/src/nzb/mod.rs:618,772,1006
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Claude Code Opus 5.6 deep-dive; self-reviewed only)
- Command: none
- Result: begin catches up missing articles in 50,000-row batches without progress, yield, or cancellation. crawl_ingest.rs:683 and ingest.rs:136 call it inside IMMEDIATE write transactions; nzb/mod.rs:618 holds a locked catalog connection per file during preview (no explicit IMMEDIATE tx).
- Limitations: Static control-flow analysis; rebuild duration unmeasured.
### E-070: crates/engine/src/watches.rs:146-167
- Class: E2
- Source: crates/engine/src/watches.rs:146-167; crates/engine/src/query/mod.rs:343-347,482-486; crates/engine/src/nzb/mod.rs:1421
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Claude Code Opus 5.6 deep-dive; self-reviewed only)
- Command: none
- Result: matching_sql leaves both rule inputs unset so honor=false, causing by_group and groups_json to skip file_groups/NZB_GROUPS for newsgroup-scoped watches.
- Limitations: Static inspection; watch test with NZB-only file not run.
### E-071: crates/engine/src/catalog/posted_size.rs:136-142,199-209
- Class: E2
- Source: crates/engine/src/catalog/posted_size.rs:136-142,199-209
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Claude Code Opus 5.6 deep-dive; self-reviewed only)
- Command: none
- Result: posted_size cache tracks progress with reusable file_segments.segment_id and lowers the mark only on the next list request, so deletion followed by ingest before listing can retain a stale size.
- Limitations: Static interleaving trace; not executed.
### E-072: crates/engine/src/catalog/maintenance.rs:128-145,606-674
- Class: E2
- Source: crates/engine/src/catalog/maintenance.rs:128-145,606-674
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Claude Code Opus 5.6 deep-dive; self-reviewed only)
- Command: none
- Result: scope_new_count queries files by content_type without a created_revision index (including inside IMMEDIATE write transactions); provider_contribution_stats counts article_locations per provider. migrations/0001_init.sql:71,181 provides potentially usable indexes, so large range scans and repeated counting are inferred performance risks pending EXPLAIN QUERY PLAN.
- Limitations: EXPLAIN QUERY PLAN and timings not executed on large catalog.
### E-073: crates/engine/src/catalog/containment.rs:388-473
- Class: E2
- Source: crates/engine/src/catalog/containment.rs:388-473; crates/engine/src/jobs/date_search.rs; crates/engine/src/watches.rs:346; crates/engine/src/duplicates.rs:270-296
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Claude Code Opus 5.6 deep-dive; self-reviewed only)
- Command: none
- Result: vfs_x_open returns errors without setting pMethods to NULL (supporting F-024 fix). Additional minor deep-dive B notes: date_search hi - lo i64 wrap, single water mark > i64::MAX failing directory sync, per-file evaluate_permissions loops, and VirtualGroups binding cap (32,766).
- Limitations: SQLite caller zero-initialization of sqlite3_file before xOpen not verified in bundled C source.
### E-074: crates/engine/src/catalog/group_removal.rs:467-477,752-770,983-994
- Class: E2
- Source: crates/engine/src/catalog/group_removal.rs:467-477,752-770,983-994; crates/engine/src/policies/mod.rs:460-560,1255-1347; crates/server/src/worker.rs:593-634,931-940
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Claude Code Opus 5.6 deep-dive; B->C cross-check (confirmed P2))
- Command: none
- Result: remove_group_batch, category deletion, and selection deletion hold the global catalog writer lock (and group/category removal hold claim + download-transition locks) while BLAKE3-hashing every deleted copy before the first unlink (hashed twice on Unix). Confirmed by B->C cross-check.
- Limitations: Hold durations are arithmetic estimates, not measured I/O benchmarks.
### E-075: crates/server/src/worker.rs:833-844,867,892,905-920
- Class: E2
- Source: crates/server/src/worker.rs:833-844,867,892,905-920; crates/engine/src/jobs/group_crawl.rs:222-238; crates/server/src/automation.rs:128-151; crates/server/src/backups_api.rs:189-190; crates/engine/src/jobs/mod.rs:440,529; crates/server/src/stuck_jobs.rs:236; crates/server/src/api.rs:3528-3529
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Claude Code Opus 5.6 deep-dive; B->C cross-check (severity_adjusted P2->P3))
- Command: none
- Result: If complete/requeue/fail fails twice consecutively, run_job only logs and exits leaving the row running. Stale crawl occupies a groups_at_once slot (download slots unaffected) and blocks daily maintenance and automatic full backups until cancelled, paused, provider-refreshed, offline-requeued, or restarted. Narrowed by B->C cross-check.
- Limitations: Static trace only; dual write failure not fault-injected.
### E-076: crates/engine/src/downloads/mod.rs:111-123
- Class: E2
- Source: crates/engine/src/downloads/mod.rs:111-123; crates/engine/src/storage/intents.rs:299-353,373-384,452-486; crates/server/src/api.rs:135-144; crates/desktop/src/app.rs:315
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Claude Code Opus 5.6 deep-dive; B->C cross-check (severity_adjusted P2->P3))
- Command: none
- Result: check_destination returns ExternalFileConflict for files without a finalized local_copies row without checking publishing intents. Startup reconciliation finalizes such intents on restart, failing closed without overwriting, so only same-session retries stay blocked. Narrowed by B->C cross-check.
- Limitations: Static trace only; finish failure not fault-injected.
### E-077: crates/engine/src/catalog/repository.rs:2167-2195
- Class: E2
- Source: crates/engine/src/catalog/repository.rs:2167-2195; crates/engine/src/jobs/crawl.rs:36,1031-1045,1075-1104; crates/server/src/failure_text.rs:74-109
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Claude Code Opus 5.6 deep-dive; B->C cross-check (confirmed P3))
- Command: none
- Result: claim_crawl_lease deletes all expired leases of the epoch without excluding caller owner_token. Because each commit renews all leases, triggering requires >600s without renewal followed by a claim before commit. Confirmed by B->C cross-check.
- Limitations: Static interleaving analysis; sleep/long-write ordering not tested live.
### E-078: crates/engine/src/storage/intents/staged.rs:362-381,571-612
- Class: E2
- Source: crates/engine/src/storage/intents/staged.rs:362-381,571-612; crates/engine/src/downloads/mod.rs:200-201
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Claude Code Opus 5.6 deep-dive; B->C cross-check (narrowed P3))
- Command: none
- Result: publish_stage calls forget_partial at line 611 after transient staging failures (early returns at 571-578 and 585 keep the record), dropping the resume row; the ? at line 611 can also mask the original error. Narrowed by B->C cross-check.
- Limitations: Static trace; not executed on NTFS or exFAT.
### E-079: crates/server/src/lib.rs:224-232,268-280
- Class: E2
- Source: crates/server/src/lib.rs:224-232,268-280; crates/server/src/scheduler.rs:118-132,143-164,376; crates/server/src/worker.rs:764-765; crates/server/src/backups_api.rs:207-220; crates/engine/src/media/prefetch.rs:129-131
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Claude Code Opus 5.6 deep-dive; self-reviewed only)
- Command: none
- Result: scheduler.rs:118-132 catches and logs failed passes, but lines 143-155 hold a std Mutex with .expect so one panic poisons subsequent ticks. scheduler and prefetch share one tokio::join! task; watch_connections sits in an unpolled JoinSet; automatic full-backup thread exit is unobserved; serve ignores JoinError at shutdown.
- Limitations: Structural observation; no live panicking input identified.
### E-080: crates/server/src/lib.rs:142-154,253-298
- Class: E2
- Source: crates/server/src/lib.rs:142-154,253-298; crates/server/src/worker.rs:667-675,1012; crates/server/src/compact_api.rs:134; crates/server/src/backups_api.rs:224
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Claude Code Opus 5.6 deep-dive; self-reviewed only)
- Command: none
- Result: requeue_for_shutdown waits synchronously on claim/transition/writer locks with no timeout, and dropping the #[tokio::main] runtime waits indefinitely for running blocking threads after shutdown logs complete.
- Limitations: Static code inspection plus documented Tokio runtime drop behavior; not timed.
### E-081: crates/server/src/worker.rs:705-724,818-879,1421-1458
- Class: E2
- Source: crates/server/src/worker.rs:705-724,818-879,1421-1458; crates/server/src/compact_api.rs:182-190
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Claude Code Opus 5.6 deep-dive; self-reviewed only)
- Command: none
- Result: claim reads held before taking the claim lock and inserts into active after releasing it; grouping refresh jobs never recheck that their row is still running.
- Limitations: Static concurrency trace; race window not forced in tests.
### E-082: crates/engine/src/catalog/aggregate.rs:385-454
- Class: E2
- Source: crates/engine/src/catalog/aggregate.rs:385-454
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Claude Code Opus 5.6 deep-dive; self-reviewed only)
- Command: none
- Result: Waiters in Aggregates::get match by key rather than run started token; after replacement, a waking waiter can decrement the new run's waiters counter (wrapping in release, panicking in debug).
- Limitations: Static concurrency trace; not reproduced.
### E-083: crates/server/src/api.rs:250-306,342-369,581-586,617-622,927-934
- Class: E2
- Source: crates/server/src/api.rs:250-306,342-369,581-586,617-622,927-934; crates/server/src/lib.rs:239; packaging/docker/compose.yml:32-38; packaging/unraid/bindiggity.xml:15; crates/desktop/src/main.rs:139-141
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Claude Code Opus 5.6 deep-dive; C->D cross-check (confirmed P2))
- Command: none
- Result: off_runtime takes 1 of 128 global HANDLERS permits before Json body extraction on 13 older routes (e.g., bootstrap, login, query) with no body timeout (axum::serve sets no timer). Unraid exposes port 8765 directly; bundled Caddy sets no body buffering; nginx buffers by default. Confirmed by C->D cross-check.
- Limitations: Static analysis; live 128-connection slow-body test through Caddy/Unraid not run.
### E-084: crates/engine/src/catalog/hand_made_sets.rs:17-26,308-350
- Class: E2
- Source: crates/engine/src/catalog/hand_made_sets.rs:17-26,308-350; crates/server/src/api.rs:2548-2550
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Claude Code Opus 5.6 deep-dive; C->D cross-check (confirmed P3))
- Command: none
- Result: sets_of_file duplicates the incomplete direct-only policy filter (omitting predicate/source rules and exceptions) and the route adds no visibility check. Returns set ID, title, type, origin, count, and position (no filenames/content). Confirmed by C->D cross-check.
- Limitations: Static SQL/route inspection; not executed against a catalog.
### E-085: crates/media-worker/src/linux.rs:215-246,304-328
- Class: E2
- Source: crates/media-worker/src/linux.rs:215-246,304-328; crates/desktop/src/worker_linux.rs:39-46; packaging/docker/Dockerfile:76; packaging/linux/bindiggity.service:8
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Claude Code Opus 5.6 deep-dive; C->D cross-check (narrowed P3))
- Command: none
- Result: Linux TOOL seccomp allowlist permits SYS_prlimit64 without an arg0 == 0 argument filter while worker shares UID with server (PID 1 in container, user processes on native Linux). Enables DoS (lowering limits), not file/memory access. Image BASE list excludes prlimit64. Narrowed by C->D cross-check.
- Limitations: Static seccomp filter inspection; same-UID prlimit64 kernel rule not executed live.
### E-086: crates/engine/src/storage/credentials.rs:252-285,363-393
- Class: E2
- Source: crates/engine/src/storage/credentials.rs:252-285,363-393; crates/engine/src/storage/private_root.rs:85-98
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Claude Code Opus 5.6 deep-dive; self-reviewed only)
- Command: none
- Result: write_vault creates runtime/.providers-<uuid>.tmp removed only on returned errors; no startup cleanup exists (unlike .root-*.tmp), and enabling encryption rewrites only the main vault.
- Limitations: Static inspection; power-loss leftover not simulated.
### E-087: crates/server/src/auth.rs:13,315-329,394-415,585-589,699-743
- Class: E2
- Source: crates/server/src/auth.rs:13,315-329,394-415,585-589,699-743; packaging/linux/bindiggity:43,65; docs/SECURITY_MODEL.md:13,22; crates/desktop/src/shell/view.rs:154-160,200
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Claude Code Opus 5.6 deep-dive; C->D cross-check (narrowed P3))
- Command: none
- Result: In browser mode (including native Linux default; excluding Windows WebView2 window), bindiggity_session is shared across 127.0.0.1 ports per RFC 6265 s8.5, auth_status returns CSRF token to cookie holders, and loopback sessions intentionally lack expiry. Narrowed by C->D cross-check.
- Limitations: Browser cookie sharing reasoned from RFC 6265; not executed live.
### E-088: Windows host ACL query on BinDiggity.MediaWorker AppContainer profile
- Class: E1
- Source: Windows host ACL query on BinDiggity.MediaWorker AppContainer profile; crates/desktop/src/worker_windows.rs:104-167,180-205,289-314; docs/SECURITY_MODEL.md:24
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Windows 11 x86-64 host read-only ACL observation (Claude Code Deep-Dive D; exact command string not preserved)
- Command: read-only host permission query (not archived verbatim)
- Result: Live permission check confirmed the shared persistent AppContainer profile folder exists on this Windows host granting full inherited access to the BinDiggity.MediaWorker SID. Job object does not cap disk use or UI access.
- Limitations: No confined write attempt executed; cross-worker interference unverified.
### E-089: crates/desktop/src/shell/mod.rs:73-98,183-239
- Class: E2
- Source: crates/desktop/src/shell/mod.rs:73-98,183-239; crates/desktop/src/shell/tray.rs:64-111
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Claude Code Opus 5.6 deep-dive; self-reviewed only)
- Command: none
- Result: Instance mutex is claimed before folder selection/browser startup while tray contact window is created last; second start gives up after 5s writing to stderr (hidden in GUI build). --quit returns 0 early when running process handle cannot be opened.
- Limitations: Static control-flow inspection; slow-start GUI interaction not executed.
### E-090: Exhaustive HTTP route audit & sandbox/crypto review (Deep-Dive D)
- Class: E2
- Source: Exhaustive HTTP route audit & sandbox/crypto review (Deep-Dive D); crates/server/src/api.rs; crates/engine/src/storage/credentials.rs; crates/video-job/src/lib.rs
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Claude Code Opus 5.6 deep-dive; self-reviewed only)
- Command: none
- Result: Deep-dive D inspected /api/v1 route groups and found session and write Origin+CSRF checks on inspected protected routes (public health, bootstrap, and login endpoints enforce intentionally distinct boundaries at api.rs:539-548,581-622); no new defects were found in inspected Linux/Windows sandbox launchers, vault ChaCha20-Poly1305 crypto, typed FFmpeg args, or image decode limits. Minor notes D-E-068..D-E-072 (Sec-Fetch-Site GET, missing no-store on crawls/estimate, playback inspection slots, WebView2 reload backoff, key-file perms/zeroize).
- Limitations: Static inspection only; probe.rs and playback.rs not read line by line; live proxy/WebView2/kernel testing unavailable.

### E-091: Collection new-since-reviewed scope and checkpoint race (CFW-012)
- Class: E2
- Source: crates/engine/src/catalog/maintenance.rs:132-147,579-602,933-969; frontend/src/components/SavedViewsPanel.tsx:60,98-104; frontend/src/components/HomeView.tsx:41,108; crates/server/src/api.rs:420,458-461,3337-3348; frontend/src/api.ts:859-868; docs/requirements/registry.yaml:5940-5945; docs/specifications/USENET_BROWSER_MASTER_PLAN_v21.md:476
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Codex Round 1 finding; independently verified verbatim by Parent)
- Command: none
- Result: scope_new_count filters only by content_type, created_revision > last_reviewed_revision, and direct logical_file hide/block rules, ignoring the stored QueryAst scope and member predicates. mark_virtual_scope_reviewed advances last_reviewed_revision to current catalog_revision with no upper boundary parameter from the client. Existing tests (maintenance.rs:944-969) cover content-type separation, checkpoint advancement, subsequent arrivals, and direct blocked-file exclusion, but do not establish same-type query isolation, scoped exceptions, or protection against arrivals between display and review. Routes/API expose marking but no revision-aware checkpoint undo required by CFW-012.
- Limitations: Static inspection only; enrichment vs backfill and incomplete-coverage disclosure under full CFW-012 text also need explicit scope verification.

### E-092: Windows AppContainer shared persistent profile derivation
- Class: E2
- Source: crates/desktop/src/worker_windows.rs:104-147,180-205,289-314; docs/SECURITY_MODEL.md:24
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection (Claude Code Opus 5.6 deep-dive; confirmed by Codex Round 2)
- Command: none
- Result: Every confined image and video worker derives and opens the single AppContainer profile BinDiggity.MediaWorker. Job object limits CPU, memory, and process count without disk-quota or UI restrictions.
- Limitations: Cross-worker file persistence remains an E2 inference until a confined self-test attempts writes inside the profile folder (supports F-075 alongside E-088 E1 ACL observation).
