# Phase 3 Canonical Finding ID Mapping (Baseline `3e36ea4`)

| Final ID | Severity | Primary Area | Type | Disposition | Temp Source ID(s) | Short Title |
|---|---|---|---|---|---|---|
| F-001 | P1 | 26 | defect | fix_now | C-F-001; D-F-001 | Interrupted Tier B restore removes live WAL/SHM before atomic rename |
| F-002 | P1 | 06 | defect | before_dependency | B-F-001 | Tier B restore can reuse derived RocksDB `message-index` from divergent history |
| F-003 | P1 | 06 | defect | before_dependency | B-F-002 | Trigger-bypass `GROUPS_OF_SEGMENT` stores incoming part date/kind instead of destination `files` row |
| F-004 | P1 | 27 | defect | fix_now | B-F-004 | Multibyte whitespace causes UTF-8 boundary panic in `find_part_marker` |
| F-005 | P1 | 19 | design_risk | before_dependency | B-F-006; C-F-004 | Aggregate admission spawns native threads pre-admission with unbounded working/cache memory |
| F-006 | P1 | 09 | defect | before_release | B-F-003 | High-cardinality tally silently drops singleton buckets above 1M keys |
| F-007 | P1 | 21 | defect | before_release | B-F-005 | Thread branch pagination silently crosses reordered snapshots on cache eviction |
| F-008 | P1 | 22 | design_risk | before_release | C-F-005; D-F-007 | Large NZB import/export buffers full documents with no aggregate byte admission ceiling |
| F-009 | P1 | 08 | design_risk | before_release | B-F-007 | PAR2 solver allocates dense matrix outside stripe memory budget |
| F-010 | P1 | 23 | defect | fix_now | C-F-003 | Resumed downloads, legacy appends, and concurrent transfers bypass 256 MiB free-space reserve |
| F-011 | P1 | 40 | blocker | fix_now | B-F-015; C-F-006 | Baseline qualification blocked by Windows error 1455/LNK1140, 72 frontend failures, and missing evidence |
| F-012 | P1 | 16 | defect | fix_now | A-F-001 | Blocking with unchecked disk-deletion option still triggers `auto_delete_on_block` |
| F-013 | P1 | 13 | security_privacy_risk | fix_now | A-F-002 | Set-member read (`eligible_members`) omits predicate visibility rules and scoped exceptions |
| F-014 | P1 | 16 | security_privacy_risk | fix_now | A-F-006 | NZB export lacks final policy/session revalidation and saves password-bearing XML before disclosure |
| F-015 | P1 | 24 | security_privacy_risk | fix_now | C-F-002 | Personal blocking races with final download and PAR2 publication |
| F-016 | P1 | 34 | defect | fix_now | D-F-002 | Installer cleanup can recursively delete custom data roots inside program-owned trees |
| F-017 | P1 | 31 | validation_gap | before_release | D-F-003 | Release workflow publishes images without requiring full CI or `--release` traceability gate |
| F-018 | P2 | 08 | defect | before_release | B-F-008 | NZB bare-ampersand scanning has quadratic worst-case lookahead |
| F-019 | P2 | 08 | defect | before_release | B-F-009 | NZB export can exceed the application's own import byte/segment limits |
| F-020 | P2 | 09 | optimization | planned | B-F-010 | Crawl multipart family matching and regrouping amplify writer work |
| F-021 | P2 | 21 | optimization | planned | B-F-011 | Grouped-list continuation performs linear `.position()` search over full ID vector |
| F-022 | P2 | 30 | defect | before_release | B-F-012 | Tier A restore bypasses typed settings validation and can silently drop configured limits |
| F-023 | P2 | 06 | defect | before_release | B-F-013; C-F-010 | WAL checkpoint worker teardown double-clears state and can overwrite a successor worker |
| F-024 | P2 | 27 | design_risk | before_release | B-F-014 | SQLite VFS `ContainedFile` `Vec<u8>` lacks explicit native alignment guarantee |
| F-025 | P2 | 25 | defect | before_release | C-F-013; D-note | Group-removal recovery clears durable removal choice on any `group_epochs` lookup error |
| F-026 | P2 | 25 | defect | before_release | C-F-012 | Single unexpected recovery error aborts `reconcile_intents` loop for later intents |
| F-027 | P2 | 22 | defect | before_release | C-F-007 | Optional video still and prefetch byte targets can overshoot before validation |
| F-028 | P2 | 20 | design_risk | before_release | C-F-008 | Cancelled still-generation requests release semaphore permits while blocking decode continues |
| F-029 | P2 | 20 | design_risk | before_release | C-F-009 | Production Range and converted playback checks bypass the 250 ms timed authorizer |
| F-030 | P2 | 19 | design_risk | before_release | C-F-011 | `JobStore::list` materializes entire durable job history in interactive and shutdown paths |
| F-031 | P2 | 19 | design_risk | planned | C-F-014 | SSE subscriber bookkeeping uses lazy cleanup with no per-session or global connection cap |
| F-032 | P2 | 16 | defect | before_release | A-F-003 | Group-removal disk-deletion checkbox conflates local copies with explicit protection and misreports failed unlinks |
| F-033 | P2 | 13 | defect | before_release | A-F-004 | Threaded off-top refresh retains stale leaf list while displaying fresh count, under-selecting branches |
| F-034 | P2 | 11 | defect | before_release | A-F-005 | Pending loops lack terminal recovery and workspace misses `file_blocked` SSE invalidation |
| F-035 | P2 | 14 | defect | before_release | A-F-007 | Duplicate comparison overstates `SameSource` equivalence (any-overlap / first-article proxy) |
| F-036 | P2 | 56 | unexpected_gap | before_release | A-F-010 | Saved searches omit active search phrase, category branch, and within-group refinements |
| F-037 | P2 | 45 | unexpected_gap | before_dependency | A-F-009; B-F-016; D-F-010 | Status ledger, amendments, data-model, security, rollback docs, and PAR2 capability flag diverge from runtime |
| F-038 | P2 | 07 | security_privacy_risk | before_release | D-F-004 | Windows exFAT exception covers sensitive shell bootstrap nonce and WebView2 runtime profile |
| F-039 | P2 | 07 | security_privacy_risk | before_release | D-F-005 | Default Linux Compose/Unraid templates leave vault plaintext; Unraid passes admin hash via env (Compose uses secret file) |
| F-040 | P2 | 07 | design_risk | before_release | D-F-006 | Global login failure throttle allows remote lockout DoS of legitimate admin access |
| F-041 | P2 | 37 | design_risk | before_release | D-F-008 | Container 20s stop grace and 503 migration healthcheck mismatch sequential shutdown/upgrade lifecycle |
| F-042 | P2 | 07 | security_privacy_risk | before_release | D-F-009 | Windows `file_opener.rs` releases validated handle before passing pathname to `ShellExecute` |
| F-043 | P2 | 29 | validation_gap | before_release | D-F-011 | Native build inputs (apt/MSYS2), FFmpeg cache key, and Caddy tag lack full reproducibility provenance |
| F-044 | P2 | 39 | validation_gap | before_release | D-F-012 | Distributed license, static-link notices, and corresponding-source completeness need artifact-level review |
| F-045 | P2 | 35 | security_privacy_risk | before_release | C-F-015; D-F-014 | Managed paths/filenames can enter error logs (SEC-009/MRC-032) and desktop log rotation loses byte accounting on rename error (promoted P3/planned -> P2/before_release in Phase 4 Area 44) |
| F-046 | P3 | 31 | validation_gap | before_dependency | D-F-013 | Frozen `crates/contracts/src/query.rs` additive changes lack recorded approval and compatibility fixture |
| F-047 | P3 | 17 | design_risk | planned | A-F-011 | NZB import silently interprets unsupported legacy encodings as Windows-1252 |
| F-048 | P3 | 11 | validation_gap | before_release | A-F-008 | React duplicate-key warnings (`301`, `302`) in `App.test.tsx` need component stack triage and deduplication |
| F-049 | P3 | 12 | validation_gap | before_release | A-F-012 | Live browser/WebView2 WCAG 2.2 AA rendered accessibility unverified (`E5`; test setup in `F-011`) |

## Phase 5 Deep-Dive Blind-Spot Addendum (Claude Code Opus 5.6, Baseline `3e36ea4`)

| Final ID | Severity | Primary Area | Type | Disposition | Temp Source ID(s) | Cross-Check Outcome | Short Title |
|---|---|---|---|---|---|---|---|
| F-050 | P2 | 27 | defect | fix_now | B-F-017 | A->B severity_adjusted (P1->P2) | Crafted RAR5 header chain causes infinite loop in `inspect_rar5` (blocking pool thread) |
| F-051 | P2 | 06 | defect | before_release | B-F-018 | A->B confirmed | Large enabled predicate rule sets (modeled >488 simple rules) exceed SQLite expression depth and break file lists |
| F-052 | P3 | 06 | defect | before_release | B-F-019 | A->B severity_adjusted (P2->P3) | Archive passwords outlive files (`WithoutTriggers`); rejoin drops password link |
| F-053 | P2 | 06 | defect | before_release | B-F-020 | A->B confirmed | Manual prune marks unfinished (`partial`/`unresolved`) crawl ranges as `pruned` |
| F-054 | P2 | 06 | defect | before_release | B-F-021 | A->B confirmed | Runtime RocksDB `message-index` corruption blocks ingestion instead of rebuilding |
| F-055 | P2 | 09 | optimization | before_release | B-F-022 | A->B narrowed | Manual prune holds writer lock for preview; full FTS rebuild for any deletion > 0 |
| F-056 | P3 | 09 | design_risk | planned | B-F-023 | Self-reviewed | Message-index catch-up runs 50k-row batches inside caller's write tx or NZB preview lock |
| F-057 | P3 | 21 | defect | before_release | B-F-024 | Self-reviewed | Newsgroup-scoped watches leave `honor=false`, missing NZB-only files |
| F-058 | P3 | 06 | defect | before_release | B-F-025; A-F-021 | D->A confirmed (A-F-021 P4) | Manual prune leaves `source_observation`/`membership` rules & exceptions; `location_id` lacks floor |
| F-059 | P3 | 06 | defect | planned | B-F-026 | Self-reviewed | Posted-size cache keeps stale size when `segment_id` reused before next list |
| F-060 | P3 | 09 | optimization | planned | B-F-027 | Self-reviewed | Routine `scope_new_count` and `provider_contribution_stats` may perform large range scans and repeated counting |
| F-061 | P2 | 20 | defect | before_release | C-F-016 | B->C confirmed | Deleting copies BLAKE3-hashes all copies while holding global locks (twice on Unix) |
| F-062 | P3 | 24 | defect | before_release | C-F-017 | B->C severity_adjusted (P2->P3) | Job whose end-state write fails twice stays `running` until cancelled/requeued/restarted |
| F-063 | P3 | 25 | defect | before_release | C-F-018 | B->C severity_adjusted (P2->P3) | Catalog `finish` failure turns published file into false `ExternalFileConflict` on retry |
| F-064 | P3 | 20 | defect | planned | C-F-019 | B->C confirmed | Crawl can delete its own expired leases (>600s + claim before commit) |
| F-065 | P3 | 22 | defect | planned | C-F-020 | B->C narrowed | `publish_stage` discards `partial` resume record on transient `staging` failures |
| F-066 | P3 | 24 | design_risk | planned | C-F-021 | Self-reviewed | Unsupervised background loops lack restart/alerting on exit and scheduler mutex poisoning persists |
| F-067 | P3 | 18 | defect | before_release | C-F-022 | Self-reviewed | Console/Docker shutdown has unbounded waits before/after timeouts |
| F-068 | P3 | 20 | defect | planned | C-F-023 | Self-reviewed | Compaction `hold` can miss an in-progress claim or just-claimed grouping job |
| F-069 | P4 | 21 | defect | planned | C-F-024 | Self-reviewed | Aggregate waiter can decrement replacement run's counter and wrap |
| F-070 | P2 | 07 | security_privacy_risk | before_release | D-F-015 | C->D confirmed | Slow unauthenticated bodies on 13 older JSON routes exhaust 128 `HANDLERS` permits |
| F-071 | P3 | 07 | security_privacy_risk | fix_now | D-F-016 | C->D confirmed | `GET /files/{id}/sets` omits predicate/source rules and exceptions (sibling of `F-013`) |
| F-072 | P3 | 07 | security_privacy_risk | before_release | D-F-017 | C->D narrowed | Linux FFmpeg `TOOL` seccomp permits `SYS_prlimit64` without `arg0==0` (same-UID DoS) |
| F-073 | P4 | 07 | security_privacy_risk | before_release | D-F-018 | Self-reviewed | Crash-leftover plaintext `.providers-*.tmp` survives enabling vault encryption |
| F-074 | P3 | 07 | security_privacy_risk | before_release | D-F-019 | C->D narrowed | Loopback `bindiggity_session` shared across `127.0.0.1` ports in browser mode |
| F-075 | P4 | 07 | security_privacy_risk | planned | D-F-020 | Self-reviewed + Codex R2 | Windows workers share one persistent writable AppContainer profile folder (`E2`; `E-088` `E1` ACL) |
| F-076 | P4 | 39 | defect | planned | D-F-021 | Self-reviewed | `BinDiggity.exe` second start fails silently after 5s; `--quit` can return 0 early |
| F-077 | P3 | 24 | defect | before_release | A-F-013 | D->A severity_adjusted (P2->P3) | Automatic downloads discard filename+extension to `file_{id}.bin` |
| F-078 | P2 | 16 | defect | before_release | A-F-014 | D->A narrowed | `add_exception` accepts ineffective rule/exception pairs and unverified targets |
| F-079 | P4 | 07 | security_privacy_risk | planned | A-F-015 | D->A narrowed + adjusted (P3->P4) | Idle detached viewer ignores permanently closed SSE stream |
| F-080 | P3 | 20 | defect | before_release | A-F-016 | Self-reviewed | Abandoned seek still takes over playback (`seekGeneration` skipped) |
| F-081 | P3 | 20 | defect | before_release | A-F-017 | Self-reviewed | Cut-off stream recovery leaves video paused (`pause` before `ended`) |
| F-082 | P3 | 11 | defect | before_release | A-F-018 | Self-reviewed | Inline preview drawer keeps playing under viewer; converted streams evict each other |
| F-083 | P3 | 14 | defect | before_release | A-F-019 | Self-reviewed | Watches on a set or set tag miss files that join later |
| F-084 | P3 | 19 | design_risk | before_release | A-F-020 | Self-reviewed | Watch evaluation starves later watches and 120s seed blocks upkeep/shutdown |
| F-085 | P4 | 20 | unexpected_gap | planned | A-F-022 | Self-reviewed | Prefetch scope outlives viewer and ignores `generation` field |
| F-086 | P2 | 14 | defect | before_release | Codex R1 | Parent verified | Collection `new_since_reviewed_count` ignores AST scope/predicates; `mark_reviewed` lacks upper boundary (`CFW-012`) |

Note: Final reconciled total (post-3-round Codex review) = **0 P0, 17 P1, 37 P2, 26 P3, 6 P4 = 86 unique findings** (`F-001`..`F-086`; **70 mandatory**, **16 planned**).
