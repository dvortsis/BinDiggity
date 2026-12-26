# Remediation roadmap

### WP-001: Restore executable baseline qualification
- Findings: F-011
- Requirements: QA-025;PRD-010
- Prerequisites: none
- External gates: Qualified Windows build capacity; supported Node runtime; CI runner cargo-deny access
- Effort: L
- Risks: Environment changes could mask real test regressions if assertions or security flags are relaxed.
- Acceptance: Windows and Linux Rust workspace tests pass on exact commit; frontend suite passes with deterministic storage setup; cargo-deny passes for both targets.

### WP-002: Close immediate parser, consent, policy, and publication-race defects
- Findings: F-004;F-012;F-013;F-014;F-015;F-050;F-071
- Requirements: NNT-017;SEC-014;FIC-026;FIC-050;FIC-051;PRD-008;SEC-018;SEC-020;PRD-014;CFW-021;EFM-030;SEC-008;SEC-025;PRD-007;EFM-006
- Prerequisites: WP-001
- External gates: Owner confirmation of explicit-keep vs auto_delete_on_block default and archive-password export default
- Effort: L
- Risks: Work may begin in parallel with WP-001; verified closure requires WP-001 runnable tests and careful lock ordering to avoid download stalls.
- Acceptance: No multibyte whitespace panic; crafted RAR5 loop returns promptly without pinning blocking threads; unchecked block keeps downloads; eligible_members and sets_of_file match browse policy/exceptions; NZB export revalidates policy/session and discloses passwords before saving; zero block/publish races.

### WP-003: Protect Tier B restore atomicity, installer roots, and download free-space reserve
- Findings: F-001;F-010;F-016
- Requirements: DAT-022;SEC-022;SEC-025;PRD-012;MRC-028;PRD-010;QA-017
- Prerequisites: WP-001
- External gates: Isolated Windows/Linux fault-injection and installer test environments
- Effort: XL
- Risks: Work may begin in parallel with WP-001; Windows open handles, hard-link semantics, and exFAT differ from NTFS.
- Acceptance: Interrupted Tier B restore leaves complete original or restored catalog; overlapping custom data roots refused/preserved across install/upgrade/uninstall; resumed/legacy/concurrent downloads preserve 256 MiB reserve.

### WP-004: Harden catalog integrity, derived index identity, and frozen query provenance
- Findings: F-002;F-003;F-046;F-054
- Requirements: DAT-001;DAT-013;DAT-022;NNT-010;DAT-002;SRL-024;FIC-002;FIC-003
- Prerequisites: WP-003
- External gates: Lead approval record for additive crates/contracts/src/query.rs changes
- Effort: M
- Risks: Token rotation and corruption recovery trigger full index rebuild on next open; existing rows affected by GROUPS_OF_SEGMENT may need targeted reconciliation.
- Acceptance: Divergent-history Tier B restore and SST corruption rebuild message-index with zero duplicate Message-IDs (ENOSPC does not rebuild); GROUPS_OF_SEGMENT matches migration 0014 triggers; query.rs compatibility fixtures and approval archived.

### WP-005: Implement fail-closed release qualification gate early
- Findings: F-017
- Requirements: DEP-018;SEC-023;CFW-030
- Prerequisites: none
- External gates: Remote GitHub workflow/environment protection rules
- Effort: M
- Risks: Gate must fail closed without blocking non-publishing PR/CI development or draft builds.
- Acceptance: release.yml refuses GHCR push unless exact-commit CI passes, validate_traceability.py --release passes (including enabled conditional capabilities), and draft release creation precedes push.

### WP-006: Reconcile status ledger, documentation, and PAR2 capability flag
- Findings: F-037
- Requirements: CFW-006;AID-015;MRC-011;DEP-016
- Prerequisites: WP-004
- External gates: Owner decision to ship/qualify PAR2 repair or exclude it from release builds
- Effort: M
- Risks: Stale docs or inactive flags cause wrong release scope and missed conditional checks; keep v21 master plan byte-identical.
- Acceptance: Amendments, DATA_MODEL, SECURITY_MODEL, DEPLOYMENT, README, and test_matrix.yaml match 3e36ea4 runtime and rollback-binary instructions.

### WP-007: Bound aggregate query admission and memory
- Findings: F-005
- Requirements: PRD-012;ALG-002;ALG-024
- Prerequisites: WP-001
- External gates: Owner agreement on supported machine RAM profiles and cache/working-set caps
- Effort: L
- Risks: Overly tight pools can delay interactive queries if priority ordering and cancellation regress.
- Acceptance: Pre-admission fixed pool/queue bounds threads, queued keys, and oversized newest-entry retention while keeping small queries responsive.

### WP-008: Fix browsing completeness, snapshot continuity, NZB buffering, and PAR2 solver admission
- Findings: F-006;F-007;F-008;F-009;F-018;F-019
- Requirements: PRD-012;FIC-004;ALG-024;FIC-040;SEC-014;CFW-006;PRD-014;CFW-021
- Prerequisites: WP-007
- External gates: Representative high-cardinality and large-NZB/PAR2 synthetic fixtures
- Effort: XL
- Risks: Coordinated API/UI changes needed for incomplete tallies, generation-bound branch cursors, and streaming NZB responses.
- Acceptance: No silent singleton drops above 1M keys; zero cross-snapshot branch drift; NZB byte admission/streaming and import/export cap parity; O(n) ampersand scan; PAR2 rejects oversized dense matrices pre-allocation.

### WP-009: Harden recovery, worker lifecycles, authorization deadlines, locks, and naming
- Findings: F-022;F-023;F-024;F-025;F-026;F-027;F-028;F-029;F-030;F-061;F-062;F-063;F-077
- Requirements: SEC-022;DAT-022;PRD-012;DAT-001;SEC-015;ALG-024;SEC-025;MRC-028;MRC-016;MRC-022;SEC-007;SEC-008;CFW-017
- Prerequisites: WP-001
- External gates: Instrumented concurrency and fault-injection test harness
- Effort: XL
- Risks: Checkpoint retirement, VFS alignment, off-lock copy hashing, and async stream authorization touch subtle Rust/FFI/SQLite boundaries.
- Acceptance: Tier A rejects invalid caps; checkpoint teardown uses worker generation; VFS alignment asserted (with pMethods NULL on error); transient epoch error keeps removal note; intent loop isolates item errors; copy deletion hashes outside global locks; unwritten job end states retry until stored; same-session publish conflicts recover intents; still permits follow worker exit; Range/playback use 250 ms timed auth; JobStore active queries bounded; automatic downloads use safe_name preserving extensions.

### WP-010: Align UX state machines, viewer playback continuity, duplicate identity, and accessibility
- Findings: F-032;F-033;F-034;F-035;F-036;F-048;F-049;F-080;F-081;F-082
- Requirements: PRD-008;FIC-026;FIC-027;EFM-031;PRD-003;FIC-040;FIC-050;EFM-023;CFW-013;FIC-001;CFW-009;PRD-011;MRC-020;MRC-022;MRC-023;FIC-019
- Prerequisites: WP-001;WP-004;WP-009
- External gates: Owner decision on saved-search scope and local-copy retention on group removal; real browser/WebView2/screen-reader session
- Effort: L
- Risks: Versioned saved-search envelope must preserve compatibility with existing rows; a11y checks need real rendered environments.
- Acceptance: Group removal separates protection reasons and reports unlink failures; threaded off-top selection stays accurate; pending loops terminate and file_blocked SSE updates views; SameSource uses full segment identity; saved searches preserve refinements; abandoned seeks ignored; cut-off stream recovery resumes playing; opening viewer stops preview drawer and transfers position; zero duplicate-key warnings; a11y report complete.

### WP-011: Harden runtime boundaries, request timeouts, seccomp, deployment defaults, and supply-chain provenance
- Findings: F-038;F-039;F-040;F-041;F-042;F-043;F-044;F-045;F-070;F-072
- Requirements: SEC-001;SEC-010;SEC-012;SEC-022;SEC-021;SEC-005;PRD-010;SEC-003;DEP-015;DEP-016;SEC-023;DEP-004;DEP-005;MRC-032;SEC-009;SEC-014
- Prerequisites: WP-001;WP-003
- External gates: Windows multi-account/exFAT host; live Unraid server; Linux x86_64/aarch64 seccomp host; qualified legal counsel for license/source review
- Effort: XL
- Risks: Moving WebView2 profile off exFAT affects portability; default encryption requires key-recovery documentation; pre-body auth alters 401/403 vs 400/415 precedence.
- Acceptance: exFAT keeps nonce/profile protected; Linux templates configure vault-key/secret files; 13 older JSON routes authenticate pre-body and login/bootstrap enforce body timeouts; TOOL seccomp restricts SYS_prlimit64 to arg0==0; login throttle preserves admin availability; container grace covers ~30s shutdown; file_opener keeps identity; native build provenance pinned; artifact-level license review done; default logs redact paths/filenames and track rotation errors.

### WP-013: Fix catalog query depth, prune semantics, password orphans, policy exceptions, and watch NZB scope
- Findings: F-051;F-052;F-053;F-055;F-057;F-058;F-078
- Requirements: PRD-012;EFM-015;PRD-007;DAT-022;SRL-024;SRL-025;ALG-024;CFW-010;PRD-003;PRD-008;FIC-024;FIC-025;FIC-026
- Prerequisites: WP-001;WP-004
- External gates: Large synthetic catalog fixture for prune and 2,000-rule query benchmarking
- Effort: L
- Risks: Batching manual prune makes it resumable instead of all-or-nothing; existing watches may require reseed to avoid flooding historical NZB items.
- Acceptance: Balanced predicate OR tree passes with 2,000 enabled sender rules; no orphaned archive_passwords after removal and rejoin preserves password links; manual prune marks only processed ranges pruned, previews on reader, uses >3x FTS rebuild threshold, and clears source_observation/membership rules and exceptions; add_exception rejects invalid pairs/targets and aligns membership-on-real_set across policy and browse; newsgroup-scoped watches match NZB-only files.

### WP-012: Complete remaining mandatory evidence, external checks, and release authorization
- Findings: none
- Requirements: PRD-001;SEC-001;DEP-016;QA-025;SRL-035
- Prerequisites: WP-002;WP-003;WP-004;WP-005;WP-006;WP-008;WP-009;WP-010;WP-011;WP-013
- External gates: Real NNTP provider soak; 1M-100M+ mixed-load/ADR-003 benchmark rig; Authenticode signing keys; GHCR ownership; live Unraid; DEC-002 owner sign-off
- Effort: XL
- Risks: 303 mandatory requirements lack recorded evidence and 8 declared met claims are reopened; cannot authorize release without passing all gates.
- Acceptance: All 64 mandatory findings verified closed, adjusted mandatory and enabled-conditional evidence complete, signing/GHCR/external gates satisfied, and WP-005A publication gate passes for the release commit.
