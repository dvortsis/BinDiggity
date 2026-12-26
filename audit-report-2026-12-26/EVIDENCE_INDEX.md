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
- Result: PASS: 407 Cargo packages, 167 npm entries; 0 banned AI/ML or copyleft dependencies reported.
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

### E-007: crates/engine/src/storage/lifecycle.rs:579-732, crates/desktop/src/main.
- Class: E2
- Source: crates/engine/src/storage/lifecycle.rs:579-732; crates/desktop/src/main.rs:16-49; crates/engine/src/catalog/repository.rs:797-804
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: Tier B restore stages and checks the snapshot, links/copies live files to backups/replaced-catalog-*, removes live WAL/SHM sidecars, and then renames catalog.db without a durable restore state or startup recovery for replaced-catalog-*.
- Limitations: No crash or power-loss fault injection was executed.

### E-008: crates/engine/src/catalog/message_index.rs:54-179, migrations/0014_scale
- Class: E2
- Source: crates/engine/src/catalog/message_index.rs:54-179; migrations/0014_scale_catalog.sql:12-33; crates/engine/src/catalog/browse_tests.rs:843-868
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: Messages::open accepts an existing RocksDB message-index whenever owner token matches and indexed high-water ID <= sqlite_sequence. Neither Tier B restore nor migration rotates an existing owner token, allowing divergent same-lineage histories to skip restored Message-IDs.
- Limitations: Requires divergent restore history with compatible sequence numbers; straight rewind below watermark is already rejected.

### E-009: crates/engine/src/catalog/crawl_ingest.rs:43-64,440-520, crates/engine/s
- Class: E2
- Source: crates/engine/src/catalog/crawl_ingest.rs:43-64,440-520; crates/engine/src/catalog/rejoin.rs:133-163; migrations/0014_scale_catalog.sql:50-81
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: Trigger-bypass Batch::attach executes GROUPS_OF_SEGMENT with incoming candidate kind and post_date_utc instead of reading authoritative metadata from the destination files row, unlike migration 0014 triggers.
- Limitations: Only affects stored-article attachment introducing a newly discovered newsgroup for an existing matched file; catalog incidence unmeasured.

### E-010: crates/engine/src/jobs/crawl.rs:262-286,761-795, crates/engine/src/jobs/
- Class: E2
- Source: crates/engine/src/jobs/crawl.rs:262-286,761-795; crates/engine/src/jobs/header_text.rs:1-62
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: find_part_marker computes name.rfind(char::is_whitespace).map_or(0, |i| i + 1) and slices UTF-8 directly. Multibyte whitespace causes an invalid char-boundary panic; principal crawl/NZB callers isolate task panics.
- Limitations: Static proof only; no live panic executed.

### E-011: crates/engine/src/catalog/aggregate.rs:32-47,101-188,241-257,330-453,473
- Class: E2
- Source: crates/engine/src/catalog/aggregate.rs:32-47,101-188,241-257,330-453,473-546
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: Each distinct uncached aggregate key spawns a native catalog-aggregate OS thread before the 2/3-slot connected admission gate; cache has 64-entry / 256 MiB soft limits, but an individually oversized newest result is retained after eviction.
- Limitations: Outer HTTP handler permits (128) bound concurrent callers; peak RSS and thread saturation were not benchmarked.

### E-012: crates/engine/src/catalog/grouped.rs:10-12,531-616, crates/engine/src/ca
- Class: E2
- Source: crates/engine/src/catalog/grouped.rs:10-12,531-616; crates/engine/src/catalog/threaded.rs:208-261,698-714; crates/engine/src/catalog/facets.rs:223-310
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: When tally.len() > MAX_DISTINCT (1,000,000), tally.retain(|_, t| t.files > 1) silently drops singleton buckets without flagging results incomplete; subsequent repeats recount from zero and branch exactness derives from revision equality.
- Limitations: Overall raw file total continues incrementing; runtime frequency on real groups unmeasured.

### E-013: crates/engine/src/catalog/threaded.rs:375-432,556-715, crates/engine/src
- Class: E2
- Source: crates/engine/src/catalog/threaded.rs:375-432,556-715; crates/engine/src/catalog/browse.rs:159-211,456-501,1129-1162
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: File keysets survive crawl commits, but cached thread branch pagination stores list offsets; if the original cached list is evicted and growth is permitted, it obtains a newer list and applies the old offset, crossing reordered snapshots.
- Limitations: Frontend deduplication hides some duplicates but cannot restore skipped branch identities.

### E-014: crates/server/src/api.rs:304-306,342-358,431-448,3014-3145, crates/engin
- Class: E2
- Source: crates/server/src/api.rs:304-306,342-358,431-448,3014-3145; crates/engine/src/nzb/mod.rs:21-28,390-431,1173-1278
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: Common server semaphore admits 128 handlers without weighting memory. NZB import/preview extract full Bytes bodies (193 MiB cap) and export builds full XML Strings embedded in JSON without a separate byte-admission budget.
- Limitations: Theoretical 128 x 192 MiB = ~24 GiB arithmetic bound only; not measured RSS.

### E-015: crates/engine/src/repair/discover.rs:13-18,163-186, crates/engine/src/re
- Class: E2
- Source: crates/engine/src/repair/discover.rs:13-18,163-186; crates/engine/src/repair/solve.rs:84-109,137-168; cached rust-par2 0.2.0 src/matrix.rs:13-27,97-108
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: PAR2 discovery allows up to 32,768 input blocks; choose_rows allocates a dense missing x missing matrix (~2 GiB at max) and rust-par2 invert allocates an additional ~4 GiB augmented matrix before the 128 MiB stripe budget applies. Recovery byte math uses unchecked arithmetic.
- Limitations: Allocation sizes are arithmetic worst-case bounds at 32,768 missing blocks; not measured RSS.

### E-016: crates/engine/src/retrieval/assemble.rs:75-145,255-315,353-363,617-642, 
- Class: E2
- Source: crates/engine/src/retrieval/assemble.rs:75-145,255-315,353-363,617-642; crates/engine/src/retrieval/fetch.rs:12-18,89-104
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: Sink::store checks part.file_size > free_limit only in the None branch; resumed stages seed state.size and bypass it, legacy appends bypass it, and concurrent downloads sample free space independently without a shared volume reservation.
- Limitations: ENOSPC write error handling exists, but recovery reserve can be exhausted before failure.

### E-017: frontend/src/components/CategoryDialogs.tsx:106-129, crates/server/src/a
- Class: E2
- Source: frontend/src/components/CategoryDialogs.tsx:106-129; crates/server/src/api.rs:2818-2837; crates/server/src/automation.rs:208-270; migrations/0004_complete_product.sql:55
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: With auto_delete_on_block enabled (off by default), leaving the Block category checkbox unchecked omits delete_local_copies, taking the else branch cleanup.finish(&s) which deletes unprotected copies via PolicyEngine::delete_local_copy without requiring explicit keep.
- Limitations: No destructive deletion was executed; protected and externally modified copies retain guards.

### E-018: crates/engine/src/catalog/read.rs:475-504, crates/server/src/api.rs:2277
- Class: E2
- Source: crates/engine/src/catalog/read.rs:475-504; crates/server/src/api.rs:2277-2324; crates/engine/src/policies/mod.rs:59-72,186-221; crates/engine/src/query/mod.rs:360-400
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: eligible_members SQL filters only direct logical_file, membership, and real_set rules; it omits predicate rules and scoped exceptions applied by the canonical query/policy compiler. Inspector and set menus consume these rows.
- Limitations: Downstream media retrieval still re-checks policy; metadata and set selection remain affected.

### E-019: crates/server/src/api.rs:3108-3145, crates/engine/src/nzb/mod.rs:1227-12
- Class: E2
- Source: crates/server/src/api.rs:3108-3145; crates/engine/src/nzb/mod.rs:1227-1278; frontend/src/components/nzbExport.tsx:16-74; InspectorDrawer.tsx:314-327; itemMenus.tsx:210-218
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: export_nzb runs require_retrieval before per-file reads and shared archive-password assembly, with no final session/policy revalidation before returning XML. Multiple UI flows auto-save XML before disclosing password inclusion.
- Limitations: No timed revocation race executed; archive passwords are distinct from login/provider passwords.

### E-020: crates/server/src/api.rs:675-715, crates/server/src/automation.rs:208-26
- Class: E2
- Source: crates/server/src/api.rs:675-715; crates/server/src/automation.rs:208-266; crates/engine/src/downloads/mod.rs:195-235; crates/engine/src/repair/mod.rs:720-755; crates/engine/src/storage/intents/staged.rs:566-612
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: block_file_handler snapshots unblocked copies before persisting a block and runs cleanup without acquiring the download transition lock; download and PAR2 publishers check policy before final publication without re-checking inside the commit boundary.
- Limitations: Subsequent retrieval still checks policy; newly finalized blocked copy can escape enabled auto-deletion.

### E-021: packaging/windows/installer.nsi:175-188,229-279, packaging/linux/install
- Class: E2
- Source: packaging/windows/installer.nsi:175-188,229-279; packaging/linux/install.sh:23-25,49-89; packaging/linux/bindiggity:31-79; crates/desktop/src/bootstrap.rs:236-282; scripts/test_packages.py:184-219
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: Windows NSIS recursively deletes ui and third-party subtrees; Linux install/uninstall recursively replaces/deletes program trees. Neither root selection nor cleanup enforces disjointness from arbitrary custom data roots.
- Limitations: Default paths are disjoint; Windows test covers a sibling UsenetData folder directly under the install root.

### E-022: .github/workflows/release.yml:13-100, .github/workflows/ci.yml:132-164, 
- Class: E2
- Source: .github/workflows/release.yml:13-100; .github/workflows/ci.yml:132-164; scripts/validate_traceability.py:110-146
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: release.yml publish job depends only on version and package collection; it does not require full CI pass at the commit or validate_traceability.py --release. Image push precedes draft release creation. Validator --release ignores enabled conditional flags.
- Limitations: Remote GitHub branch protections and approval settings are unavailable (E5).

### E-023: crates/engine/src/nzb/mod.rs:169-245,389-552,1173-1276
- Class: E2
- Source: crates/engine/src/nzb/mod.rs:169-245,389-552,1173-1276
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: unescape_xml scans the entire remaining suffix for a semicolon on every bare ampersand (O(n^2) worst case before 4,096-byte field limit). export_nzb checks file count only, omitting the importer's 192 MiB byte and 2M segment caps. decode_document falls back to Windows-1252 for all non-UTF-8 input.
- Limitations: No runtime benchmark executed for pathological NZB inputs.

### E-024: crates/engine/src/catalog/auto_grouping.rs:196-235,430-507,598-686, crat
- Class: E2
- Source: crates/engine/src/catalog/auto_grouping.rs:196-235,430-507,598-686; crates/engine/src/catalog/crawl_ingest.rs:480-492; crates/engine/src/catalog/grouped_list.rs:31-33,175-191,829-943
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: Crawl multipart matching scans family members and inserts at Vec index 0 (up to O(k^2) within skewed families); regrouping expands keys per file while holding writer. GroupedList::after uses linear .position() over self.ids (up to 10M IDs).
- Limitations: Typical distributions are mitigated by batch caps and caching; real skew/page-depth latency unmeasured.

### E-025: crates/engine/src/settings.rs:11-37, crates/engine/src/accounts.rs:393-4
- Class: E2
- Source: crates/engine/src/settings.rs:11-37; crates/engine/src/accounts.rs:393-435; crates/engine/src/storage/lifecycle.rs:913-935,1185-1200,1327-1354
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: Generic settings reads discard deserialization errors; Tier A restore validates JSON syntax and selected keys then writes raw values without typed range validation for settings such as bandwidth limits.
- Limitations: Schedule loader and backup-policy clamping are stricter; cosmetic window state warns and defaults.

### E-026: crates/engine/src/catalog/checkpoints.rs:50-125,154-207, crates/engine/s
- Class: E2
- Source: crates/engine/src/catalog/checkpoints.rs:50-125,154-207; crates/engine/src/catalog/containment.rs:161-206,388-469
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: Shared::copy clears running/copying before returning; Ended::drop unconditionally clears running/copying/interrupt again after releasing the mutex and dropping the DB, allowing overlap with a newly spawned successor. ContainedFile wraps native sqlite3_file in Vec<u8> (1-byte Rust alignment).
- Limitations: No observed corruption or misaligned allocation; static interleaving and FFI layout concerns.

### E-027: crates/server/src/group_removal.rs:135-154,222-235, crates/engine/src/ca
- Class: E2
- Source: crates/server/src/group_removal.rs:135-154,222-235; crates/engine/src/catalog/group_removal.rs:68-75,105-160,565-574; crates/engine/src/storage/intents.rs:389-515
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: group_removal::resume treats any group_epochs Err (including DB errors) as removal complete and clears the durable marker. remove_group marks ordinary local copies in the same protected bit as bookmarks/policy protections. reconcile_intents returns early on non-classified item errors, skipping later intents.
- Limitations: No transient DB fault injected.

### E-028: crates/engine/src/media/still.rs:18-28,148-264, crates/engine/src/media/
- Class: E2
- Source: crates/engine/src/media/still.rs:18-28,148-264; crates/engine/src/media/prefetch.rs:21-34,208-239; crates/engine/src/retrieval/reader.rs:204-265; crates/server/src/playback_api.rs:180-198,341-365,653-713
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: read_start appends entire articles after clamping count >= 1, and prefetch validates bytes post-fetch. Still semaphore permit lives on the request future rather than inside spawn_blocking, releasing capacity when cancelled while decode continues.
- Limitations: Per-article 32 MiB cap and process deadlines still apply.

### E-029: crates/server/src/api.rs:92-103,1139-1179, crates/server/src/auth.rs:88-
- Class: E2
- Source: crates/server/src/api.rs:92-103,1139-1179; crates/server/src/auth.rs:88-116,675-697; crates/server/src/range.rs:20-35,301-338,371-479; crates/server/src/playback_api.rs:653-713
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: Production serve_reader_with_range passes None for the separate 250 ms timed authorizer; normal checks use AuthManager::is_file_blocked with synchronous pooled SQLite fallback and 1s allowed-result cache invalidated on rule edits.
- Limitations: Delayed thumbnail completion (api.rs:1213-1268) also rechecks file policy without a final session check.

### E-030: crates/engine/src/jobs/mod.rs:280-398,613-691, crates/server/src/worker.
- Class: E2
- Source: crates/engine/src/jobs/mod.rs:280-398,613-691; crates/server/src/worker.rs:490-528,667-675; crates/server/src/sse.rs:56-134,160-181,250-334
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: JobStore::list materializes the entire durable_jobs table (payloads/errors) for downloads, group matching, and shutdown requeue. SSE Bus::subscribe pushes into a Vec without drop-owned removal or per-session/global cap (lazy prune on publish).
- Limitations: Long-lived completed-job and reconnect-churn scale not measured.

### E-031: frontend/src/components/ThreadedBrowseView.tsx:139-155,260-363,379-420, 
- Class: E2
- Source: frontend/src/components/ThreadedBrowseView.tsx:139-155,260-363,379-420; frontend/src/components/threadRows.ts:25-115; frontend/src/components/liveRefresh.ts:5-70; frontend/src/App.tsx:413-473
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: Off-top refresh calls updateNodes retaining old leaves while copying fresh counts/cursor; markBranch/selectBranch treat missing cursor as complete. useLiveRefresh repeats 'soon' indefinitely without cap; summary error breaks polling without clearing pending notice. Workspace misses direct file_blocked SSE event.
- Limitations: Static state-transition analysis; live race not executed.

### E-032: crates/engine/src/duplicates.rs:124-144,195-250,278-357, frontend/src/co
- Class: E2
- Source: crates/engine/src/duplicates.rs:124-144,195-250,278-357; frontend/src/components/FileEvidence.tsx:71-115; frontend/src/components/SavedViewsPanel.tsx:45-85; frontend/src/components/RulesReviewView.tsx:101-123
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: duplicates.rs uses first_article as source_key and any-article overlap as SameSource. SavedViewsPanel warns and omits phrase, branch, and within-group refinements. RulesReviewView concatenates content-type searches without full ID deduplication.
- Limitations: Folding is reversible; duplicate-key stack attribution remains E4 until rerun.

### E-033: crates/desktop/src/app.rs:72-108,289-294, crates/desktop/src/shell/mod.r
- Class: E2
- Source: crates/desktop/src/app.rs:72-108,289-294; crates/desktop/src/shell/mod.rs:201-230; crates/engine/src/storage/private_root.rs:364-434; crates/engine/src/storage/credentials.rs:108-164,297-380; docker-compose.yml; packaging/docker/compose.yml; packaging/unraid/bindiggity.xml
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: Windows exFAT exception skips ACL checks for the whole root including runtime/bootstrap.nonce and runtime/webview2. Linux Compose templates leave BINDIGGITY_VAULT_KEY_FILE commented (plaintext vault fallback); Unraid supplies BINDIGGITY_ADMIN_PASSWORD_HASH via env var.
- Limitations: Windows DPAPI protects provider password on exFAT; Linux key-file ChaCha20-Poly1305 encryption works when configured.

### E-034: crates/server/src/auth.rs:13-29,335-486,513-673,699-741, crates/server/s
- Class: E2
- Source: crates/server/src/auth.rs:13-29,335-486,513-673,699-741; crates/server/src/lib.rs:242-298; packaging/docker/Dockerfile:53-76; packaging/unraid/bindiggity.xml:13
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: Global login throttle (10 failures/60s) blocks new logins across all clients while existing sessions remain usable. Sequential shutdown waits total ~30s vs 20s Docker/Unraid stop timeout; slow migration returns 503 while HEALTHCHECK expects 200.
- Limitations: Host/Origin/CSRF, Argon2id floor (19456 KiB, 2 iters), and __Host- cookie flags verified statically.

### E-035: crates/server/src/saved_files_api.rs:86-138, crates/desktop/src/file_ope
- Class: E2
- Source: crates/server/src/saved_files_api.rs:86-138; crates/desktop/src/file_opener.rs:34-57,96-115; crates/engine/src/downloads/mod.rs:18-42,118-138
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: saved_files_api verifies managed file via handle, closes it, and passes reconstructed pathname to ShellExecute in file_opener.rs. OPENS_DIRECTLY allowlist excludes scripts/executables/SVG.
- Limitations: Exploitation requires a concurrent writer able to swap the path; heightened on permissionless exFAT.

### E-036: crates/desktop/src/logging.rs:11-43,58-102, crates/engine/src/policies/m
- Class: E2
- Source: crates/desktop/src/logging.rs:11-43,58-102; crates/engine/src/policies/mod.rs:304-326,460-484,1250-1276; crates/contracts/src/error.rs:26-29; crates/server/src/automation.rs:240-262; crates/server/src/worker.rs:1389-1392
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: UnsafePathRedirection and ExternalFileConflict embed relative paths/filenames in Display text, logged via %err/%error in automation and worker warnings. Desktop log rotation resets byte count before rename and ignores non-NotFound rename errors.
- Limitations: No credential leakage demonstrated; SEC-009 specifically targets credentials in logs.

### E-037: .github/actions/windows-ffmpeg/action.yml:12-39, packaging/ffmpeg/build.
- Class: E2
- Source: .github/actions/windows-ffmpeg/action.yml:12-39; packaging/ffmpeg/build.sh:12-49; packaging/ffmpeg/build-windows.sh:15-60; packaging/docker/Dockerfile:3-76; packaging/docker/compose.yml; scripts/generate_third_party.py:19-188
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: Docker bases and GitHub Actions are SHA/digest-pinned; Windows FFmpeg source is SHA256-verified and both FFmpeg builds archive source/licenses. Apt/MSYS2 package resolution floats, Windows FFmpeg cache key covers packaging files only, optional Caddy image uses a tag, and final image-level static-link SBOM completeness is unverified.
- Limitations: No compromised dependency or license violation asserted.

### E-038: crates/contracts/src/query.rs:4,82-165,241-244,317-324, git diff 1744f77
- Class: E2
- Source: crates/contracts/src/query.rs:4,82-165,241-244,317-324; git diff 1744f77..3e36ea4 on frozen files
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: 62 lines added to frozen crates/contracts/src/query.rs (media attributes, Matches variant) while keeping semantic_version: 1. migrations/0001_init.sql and catalog/interface.rs are unchanged.
- Limitations: Additive change; remote PR approval provenance is unavailable (E5).

### E-039: docs/requirements/registry.yaml, docs/acceptance/test_matrix.yaml, docs/
- Class: E2
- Source: docs/requirements/registry.yaml; docs/acceptance/test_matrix.yaml; docs/acceptance/evidence/*.yaml (94 entries); crates/engine/Cargo.toml:22; crates/server/src/api.rs:430,3201-3206; crates/server/src/worker.rs:966-967,1025-1035
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: 13 families, 396 mandatory + 5 conditional (QA-019, MRC-025, CFW-006, CFW-018, CFW-020); all 5 flags false, yet PAR2 (CFW-006) is implemented, routed, executed in worker, and marked met in evidence. All 401 registry evidence_paths empty and 411 matrix evidence_path null.
- Limitations: Static count verification; CFW-021 is mandatory with NZB fallback and optional external connector.

### E-040: crates/media-worker/src/{main,linux,windows}.rs, crates/desktop/src/{wor
- Class: E2
- Source: crates/media-worker/src/{main,linux,windows}.rs; crates/desktop/src/{worker_linux,worker_windows,video_tools_windows}.rs; crates/video-job/src/lib.rs
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: Linux worker applies PDEATHSIG, RLIMIT, no_new_privs, Landlock, and arch-checked seccomp before untrusted input. Windows broker creates suspended AppContainer+JobObject with handle allowlist and 5-var env, verifying confinement before resume. FFmpeg uses typed args from video-job.
- Limitations: Static assurance only; runtime sandbox escape tests require execution on Linux and Windows.

### E-041: crates/engine/src/nntp/{mod,wire,xzver,governor}.rs, crates/engine/src/r
- Class: E2
- Source: crates/engine/src/nntp/{mod,wire,xzver,governor}.rs; crates/engine/src/reconstruction/{mod,yenc,legacy}.rs; crates/engine/src/query/{pattern,expr}.rs; crates/engine/src/catalog/compact.rs; crates/engine/src/storage/backup_upkeep.rs
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: NNTP enforces TLS 1.2/1.3 cert/hostname verification, bounded replies/lines, lenient Bytes/Lines parsing, and session reuse. yEnc uses checked ranges and strict part CRCs. legacy.rs is actively called by retrieval/fetch.rs. Pattern::matches uses iterative latest-wildcard retry. Compaction implements checked VACUUM INTO + crash state files.
- Limitations: Static implementation assurance; live provider interoperability and power-loss tests unexecuted.

### E-042: crates/desktop/src/shell/{mod,view}.rs, crates/desktop/src/app.rs, front
- Class: E2
- Source: crates/desktop/src/shell/{mod,view}.rs; crates/desktop/src/app.rs; frontend/src/{a11y.test.tsx,test-setup.ts,vite.config.ts}; frontend/src/components/{interaction,contextMenu,editMenu,LongList,format}.tsx
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: wry/tao shell confines navigation to loopback authority and disables release devtools. Frontend includes native dialog modality, masked-input copy/cut suppression, reduced-motion styles, virtualization, and shared filter normalization. test-setup.ts stubs matchMedia only, leaving localStorage unset across suites.
- Limitations: No live WebView2 network trace, browser axe-core, or screen-reader session performed.

### E-043: crates/engine/src/catalog/repository.rs:845-1044,1293-1358, crates/engin
- Class: E2
- Source: crates/engine/src/catalog/repository.rs:845-1044,1293-1358; crates/engine/src/catalog/containment.rs:708-831; crates/engine/src/jobs/{crawl,schedule,group_crawl}.rs; crates/engine/src/archives/mod.rs; crates/engine/src/downloads/folders.rs; crates/engine/src/catalog/retention.rs; tests/{oracle,nntp-sim}/
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: SQLite enforces WAL, synchronous=FULL, foreign_keys=ON, trusted_schema=OFF; migrations 1-9 and 12-18 registered (18 max). Decoupled crawl pipeline uses bounded queues and lock_after_others writer priority. Archive inspection is header-only (7z container entry only). Independent query oracle and NNTP simulator exist. No circular lock cycle found in inspected normal paths.
- Limitations: Universal deadlock freedom under all fault/cancellation interleavings remains unverified.

### E-044: git log -n 40 --oneline, crates/server/src/stuck_jobs.rs, crates/engine/
- Class: E2
- Source: git log -n 40 --oneline; crates/server/src/stuck_jobs.rs; crates/engine/tests/large_download_memory.rs; crates/desktop/src/self_check.rs; crates/media-worker/src/main.rs:60-156
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Static inspection
- Command: none
- Result: Recent PRs (#70-#81) added stuck-crawl restarts, async group removal, nonblocking NZB export, immediate lists/pending counts, background checkpoints, and thread-tree fixes with regression tests. No TODO/FIXME/HACK/todo!/unimplemented! markers found in inspected production roots. Worker --self-test remains compiled in.
- Limitations: PR numbers reflect merge messages; remote PR review threads unavailable.

### E-045: docs/specifications/PLAN_AMENDMENTS_v21.1.md, docs/SECURITY_MODEL.md, do
- Class: E3
- Source: docs/specifications/PLAN_AMENDMENTS_v21.1.md; docs/SECURITY_MODEL.md; docs/ARCHITECTURE.md; docs/DATA_MODEL.md; docs/DEPLOYMENT.md; README.md
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Documentation review
- Command: none
- Result: Multiple docs lag code at 3e36ea4: amendments describe zero evidence, inactive automation, unresolved subject parsing, and missing SBOM; SECURITY_MODEL calls WebView2 planned; DATA_MODEL centers on migrations 8-9/hybrid; DEPLOYMENT cites 128 MiB download ceiling and omits restore-binary version caution for rollback; README understates active RocksDB message-index.
- Limitations: Documentation expectations vs runtime verified statically.

### E-046: docs/decisions/ADR-002-acceptance-and-benchmark-budgets.md, docs/decisio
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

### E-048: docs/PRODUCT_REQUIREMENTS.md, docs/specifications/USENET_BROWSER_MASTER_
- Class: E3
- Source: docs/PRODUCT_REQUIREMENTS.md; docs/specifications/USENET_BROWSER_MASTER_PLAN_v21.md:1749-1762; docs/orchestration/blockers.json
- Revision: 3e36ea4
- Date: 2026-12-26
- Environment: Documentation review
- Command: none
- Result: Master plan defines 401 requirements, historical competitor crosswalk (Pan, SABnzbd, NZBGet, Easynews, NZBHydra2, NewsLeecher), and documented external blockers (real provider, endurance hardware, signing keys, human usability cohort).
- Limitations: No live competitive market research or external blocker check performed.

### E-049: frontend/src/App.test.tsx:775-782,1316-1346, Parent Vitest warning outpu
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
