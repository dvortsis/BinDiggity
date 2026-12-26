# Remediation roadmap

### WP-001: Restore executable baseline qualification
- Findings: F-011
- Requirements: QA-025;PRD-010
- Prerequisites: none
- External gates: Qualified Windows build capacity; supported Node runtime; CI runner cargo-deny access
- Effort: L
- Risks: Environment changes could mask real test regressions if assertions or security flags are relaxed. Keep runnable test recovery separate from the 364-entry incomplete mandatory evidence inventory (374 adjusted).
- Acceptance: Windows and Linux Rust workspace tests pass on exact commit; all 72 frontend Vitest failures are classified and resolved under deterministic storage setup; cargo-deny passes for both targets.

### WP-002: Close immediate parser, consent, policy, and publication-race defects
- Findings: F-004;F-012;F-013;F-014;F-015;F-050;F-071
- Requirements: NNT-017;SEC-014;FIC-026;FIC-050;FIC-051;PRD-008;SEC-018;SEC-020;PRD-014;CFW-021;EFM-030;SEC-008;SEC-025;PRD-007;EFM-006
- Prerequisites: WP-001
- External gates: Owner confirmation of explicit-keep vs auto_delete_on_block default and archive-password export default
- Effort: XL
- Risks: Work may begin in parallel with WP-001; seven cross-layer defects require careful lock ordering and a shared policy-equivalence matrix (bumped L->XL). Note CategoryPolicyRequest.delete_local_copies is a defaulted bool so explicit false alone does not solve F-012.
- Acceptance: No multibyte whitespace panic; crafted ~60-197 B RAR5 loop returns promptly in release and does not panic in debug; explicit keep/delete/inherit consent preserves downloads when unchecked; eligible_members and sets_of_file match browse policy/exceptions via one shared matrix test; NZB export revalidates policy/session and discloses passwords before saving; zero block/publish races.

### WP-003: Protect Tier B restore atomicity, installer roots, and download free-space reserve
- Findings: F-001;F-010;F-016
- Requirements: DAT-022;SEC-022;SEC-025;PRD-012;MRC-028;PRD-010;QA-017
- Prerequisites: WP-001
- External gates: Isolated Windows/Linux fault-injection and installer test environments
- Effort: XL
- Risks: Work may begin in parallel with WP-001; Windows open handles, hard-link semantics, and exFAT differ from NTFS.
- Acceptance: Fault-injection tests interrupting before/after each sidecar unlink and rename recover complete original or restored snapshot with preserved backup copy; overlapping/redirected custom data roots refused/preserved across clean install, upgrade, failed upgrade, and uninstall; resumed/legacy/concurrent downloads preserve the 256 MiB reserve and recover on ENOSPC.

### WP-004: Harden catalog integrity, derived index identity, and frozen query provenance
- Findings: F-002;F-003;F-046;F-054
- Requirements: DAT-001;DAT-013;DAT-022;NNT-010;DAT-002;SRL-024;FIC-002;FIC-003
- Prerequisites: WP-003
- External gates: Lead approval record for additive crates/contracts/src/query.rs changes
- Effort: L
- Risks: Index rebuild, projection reconciliation, existing-data repair, and frozen-contract provenance are distinct deliverables (bumped M->L). Token rotation and corruption recovery trigger full index rebuild on next open.
- Acceptance: Divergent-history Tier B restore and SST data-block corruption rebuild message-index with zero duplicate Message-IDs (ENOSPC does not trigger rebuild); GROUPS_OF_SEGMENT matches migration 0014 triggers; query.rs approval reference and semantic_version: 1 compatibility fixtures archived.

### WP-005: Implement fail-closed release qualification gate early
- Findings: F-017
- Requirements: DEP-018;SEC-023;CFW-030
- Prerequisites: none
- External gates: Remote GitHub workflow/environment protection rules
- Effort: M
- Risks: Equivalent-tree PR skip in ci.yml:30-62 is intentional; release.yml must explicitly prove accepted qualification provenance rather than relying on workflow success alone.
- Acceptance: Publication requires qualifying substantive CI results or approved equivalent-tree provenance, verified candidate and artifact identity, successful applicable traceability checks, and final WP-012 authorization bound to that candidate and artifact digest; successful draft creation must precede GHCR publication. Negative workflow tests cover skipped CI without provenance, missing or stale WP-012 authorization, an outstanding mandatory finding despite green CI, and failed draft creation.

### WP-006: Reconcile status ledger, documentation, and PAR2 capability flag
- Findings: F-037
- Requirements: CFW-006;AID-015;MRC-011;DEP-016
- Prerequisites: WP-004
- External gates: Owner decision to ship/qualify PAR2 repair or exclude it from release builds
- Effort: M
- Risks: Formal closure depends on WP-004 (F-037->F-002), but owner PAR2 scope decision and independent doc/evidence updates (incl. stale SEC-001 WebView handover gap) should start immediately. Keep v21 master plan byte-identical.
- Acceptance: Amendments, DATA_MODEL, SECURITY_MODEL, DEPLOYMENT, README, stale SEC-001 gap note in security-and-dependencies.yaml, and test_matrix.yaml (par2_repair_shipped) match the approved release candidate, registry, matrix, and rollback-binary instructions.

### WP-007: Bound aggregate query admission and memory
- Findings: F-005
- Requirements: PRD-012;ALG-002;ALG-024
- Prerequisites: WP-001
- External gates: Owner agreement on supported machine RAM profiles and numeric pool/queue/cache/working-set caps
- Effort: L
- Risks: Overly tight pools can delay interactive queries if priority ordering and cancellation regress.
- Acceptance: Pre-admission fixed pool and priority queue enforce published numeric caps on concurrent workers, pending keys, cache bytes, and oversized newest-entry retention while keeping small interactive queries responsive.

### WP-008: Fix browsing completeness, snapshot continuity, NZB buffering, and PAR2 solver admission
- Findings: F-006;F-007;F-008;F-009;F-018;F-019
- Requirements: PRD-012;FIC-004;ALG-024;FIC-040;SEC-014;CFW-006;PRD-014;CFW-021
- Prerequisites: WP-007
- External gates: Representative high-cardinality and large-NZB/PAR2 synthetic fixtures
- Effort: XL
- Risks: Coordinated API/UI changes needed for incomplete tallies, generation-bound branch cursors, streaming NZB responses, and complete PAR2 live-allocation budgeting (~8 GiB peak simultaneous matrices at max + separate ~256 MiB MIN_STRIPE floor).
- Acceptance: No silent singleton drops above 1M keys; zero cross-snapshot branch drift; NZB byte admission/streaming and import/export cap parity; O(n) ampersand scan; PAR2 rejects oversized matrices/stripe floors pre-allocation with checked arithmetic and handles concurrent repair jobs.

### WP-009: Harden recovery, worker lifecycles, authorization deadlines, locks, and naming
- Findings: F-022;F-023;F-024;F-025;F-026;F-027;F-028;F-029;F-030;F-061;F-062;F-063;F-077
- Requirements: SEC-022;DAT-022;PRD-012;DAT-001;SEC-015;ALG-024;SEC-025;MRC-028;MRC-016;MRC-022;SEC-007;SEC-008;CFW-017
- Prerequisites: WP-001
- External gates: Instrumented concurrency and fault-injection test harness
- Effort: XL
- Risks: Internal milestones recommended: (A) Recovery (F-022, F-025, F-026, F-063), (B) Concurrency & locks (F-023, F-024, F-030, F-061, F-062), (C) Media auth & naming (F-027, F-028, F-029, F-077). Subtle Rust/FFI/SQLite boundaries require isolated barrier tests.
- Acceptance: Tier A rejects invalid caps; checkpoint teardown uses worker generation; VFS alignment asserted (pMethods NULL on error); transient epoch error keeps removal note; intent loop isolates item errors; copy deletion hashes outside global locks; unwritten job end states retry until stored; same-session publish conflicts recover intents; still/prefetch retained-byte boundary enforced on oversized first articles; still permits follow worker exit; Range/playback use 250 ms timed auth and delayed thumbnails recheck session before delivery (SEC-007); JobStore active queries bounded; automatic downloads use safe_name preserving extensions.

### WP-010: Align UX state machines, viewer playback continuity, duplicate identity, and accessibility
- Findings: F-032;F-033;F-034;F-035;F-036;F-048;F-049;F-080;F-081;F-082
- Requirements: PRD-008;FIC-026;FIC-027;EFM-031;PRD-003;FIC-040;FIC-050;EFM-023;CFW-013;FIC-001;CFW-009;PRD-011;MRC-020;MRC-022;MRC-023;FIC-019
- Prerequisites: WP-001;WP-004;WP-009
- External gates: Owner decision on saved-search scope and local-copy retention on group removal; real browser/WebView2/screen-reader session
- Effort: XL
- Risks: Ten findings spanning state machines, playback events, and live assistive-technology qualification (bumped L->XL). Versioned saved-search envelope must remain compatible with existing rows.
- Acceptance: Group removal separates protection reasons and reports unlink failures; threaded off-top selection stays accurate; pending loops terminate and file_blocked SSE updates views; SameSource uses full segment identity; saved searches preserve refinements; abandoned seeks ignored; cut-off stream recovery dispatches pause-then-ended and resumes playing; opening viewer stops preview drawer and transfers position; zero duplicate-key warnings; rendered browser and WebView2 WCAG 2.2 Level A/AA Playwright/axe-core and manual AT reports show no unresolved applicable failures across qualifying flows (F-049).

### WP-011: Harden runtime boundaries, shutdown, request timeouts, seccomp, vault/cookie isolation, and provenance
- Findings: F-038;F-039;F-040;F-041;F-042;F-043;F-044;F-045;F-067;F-070;F-072;F-073;F-074
- Requirements: SEC-001;SEC-003;SEC-005;SEC-006;SEC-009;SEC-010;SEC-012;SEC-014;SEC-016;SEC-021;SEC-022;SEC-023;PRD-009;PRD-010;PRD-012;DEP-004;DEP-005;DEP-015;DEP-016;MRC-032
- Prerequisites: WP-001;WP-003
- External gates: Windows multi-account/exFAT host; live Unraid server; Linux x86_64/aarch64 seccomp host (ARM64 currently untested per docs/DEPLOYMENT.md:204); qualified legal counsel for license/source review
- Effort: XL
- Risks: Moving WebView2 profile off exFAT affects portability; default encryption needs key-recovery docs; pre-body auth alters 401/403 vs 400/415 precedence; F-041 depends on F-067 removing unbounded shutdown waits first.
- Acceptance: exFAT keeps nonce/profile protected; Linux templates configure vault-key/secret files and startup safely removes leftover runtime/.providers-*.tmp (F-073, no symlink following); browser-mode loopback cookies isolated across ports of the configured loopback host and independent installations (F-074); 11 protected older JSON routes authenticate pre-body and 2 session-establishing routes (bootstrap/login) enforce pre-body Host/Origin checks and bounded body timeouts; TOOL seccomp restricts SYS_prlimit64 to arg0==0; login throttle preserves admin availability; application shutdown bounded (F-067), slow-migration startup/readiness transitions reach eventual readiness, and container grace exceeds measured worst-case shutdown (F-041); file_opener keeps identity; native build provenance pinned; --extra native manifests pass license-approval policy with negative rejection test (DEP-005) and artifact-level legal review done; default logs redact paths/filenames and track rotation errors.

### WP-013: Fix catalog query depth, prune semantics, password orphans, exceptions, watches, and collections
- Findings: F-051;F-052;F-053;F-055;F-057;F-058;F-078;F-083;F-084;F-086
- Requirements: PRD-012;EFM-015;PRD-007;DAT-022;SRL-024;SRL-025;ALG-024;CFW-002;CFW-010;CFW-012;PRD-003;PRD-008;FIC-024;FIC-025;FIC-026
- Prerequisites: WP-001;WP-004
- External gates: Large synthetic catalog fixture for prune, 2,000-rule queries, watch backlogs, and overlapping collections
- Effort: XL
- Risks: Ten catalog/query/policy/watch/collection defects (bumped L->XL). Batching manual prune makes it resumable; existing watches may require reseed to avoid flooding historical NZB items.
- Acceptance: Balanced predicate OR tree passes with 2,000 enabled sender rules; no orphaned archive_passwords after removal and rejoin preserves links; manual prune marks only processed ranges pruned, previews on reader, applies group_removal's FTS heuristic (removed * 3 > remaining group_file_counts), and clears source_observation/membership rules and exceptions; add_exception rejects invalid pairs/targets and aligns membership-on-real_set across policy and browse; newsgroup-scoped watches match NZB-only files (F-057), set/set-tag watches react to later joins (F-083), and oldest-first batching + off-tick seed prevent starvation and dirty-cursor cleanup stalls (F-084); collection new_since_reviewed_count evaluates stored QueryAst/policies/exceptions with explicit reviewed upper revision boundary, HomeView aggregation semantics labeled, and separate full CFW-012 qualification (undo/backfill/coverage disclosure) remains a release blocker until resolved (F-086).

### WP-012: Complete remaining mandatory evidence, external checks, and release authorization
- Findings: none
- Requirements: PRD-001;SEC-001;DEP-016;QA-025;SRL-035
- Prerequisites: WP-002;WP-003;WP-004;WP-005;WP-006;WP-008;WP-009;WP-010;WP-011;WP-013
- External gates: Real paid NNTP provider credentials; 1B-article multi-TB NVMe endurance rig and physical power-loss test rig (ADR-002 distinguishes local <=1M qualification from 1B/7-day endurance); SuperGreen Unraid host and Intel Quick Sync /dev/dri/renderD* hardware; Authenticode and Cosign production signing keys; GHCR registry ownership; human usability cohort and manual AT/screen-reader testing; DEC-002 owner sign-off; 10 blocked_external_env matrix checks (AID-037, CFW-029, EFM-035, QA-004, QA-017, QA-022, QA-023, SRL-013, SRL-015, SRL-035)
- Effort: XL
- Risks: 303 mandatory requirements lack recorded evidence, 10 of 32 declared met claims are recommended for reopening (adjusted 22/71/303), and the acceptance matrix shows 396 pending, 10 blocked_external_env, 5 deferred_conditional, and 0 passed checks; cannot authorize release without executable evidence.
- Acceptance: All 70 mandatory findings verified closed (each satisfying its full FINDINGS.csv acceptance criterion, not only the package summary); all 411 matrix rows accounted for with every applicable check (including the 10 blocked_external_env checks and enabled conditional capabilities) executed and passed and each justified conditional deferral documented; signing/GHCR/external gates satisfied; candidate- and digest-bound WP-012 authorization issued for WP-005.
