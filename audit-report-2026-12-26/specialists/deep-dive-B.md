# Specialist B: deep-dive blind-spot audit (complete report)

**Scope:** the code is at `3e36ea4`. HEAD `2fa2329` changes no file under `crates` or `migrations`.

**Method:** read-only source review, with no builds, repository tests, file changes or delegation. I also ran three in-memory Python probes, labelled "model" below. They did not run the Rust binary or the bundled SQLite 3.55.0.

**Totals:** 11 new findings: 1 P1, 5 P2 and 5 P3. The most urgent is B-F-017, where a crafted RAR5 file of under 200 bytes makes the archive lister loop forever.

**Conventions:** audit-area IDs follow their use in the existing specialist-B register. The heading (ID and title) is field 16. All findings are self-reviewed only.

## Findings

### B-F-017: A crafted RAR5 header chain makes the archive lister loop forever

- **Primary audit ID / related IDs:** 27 / 08, 09, 53.
- **Type / severity / confidence / evidence class:** defect / P1 / high / E2 (control flow also reproduced in a model).
- **Affected requirements, components, platforms and implementation maturity:** PRD-007 archive listing, EFM-006 hostile input. All 64-bit platforms. `partial`.
- **Observed condition:** symbol `inspect_rar5`, `crates/engine/src/archives/mod.rs:306–380`.
  - `let mut p = pos + 4` (`:311`) has no overflow check.
  - The next position is `end.checked_add(data)` (`:374–377`), where `data` is any attacker-chosen 64-bit value. It is never compared with the buffer length or the current position.
  - With `data = 2^64 − 4 − end`, `pos` becomes `0xFFFFFFFFFFFFFFFC` and `pos + 4` wraps to 0.
  - The signature `Rar!…` then parses as a valid header: size 82, kind 97, flags `0x72`, data 33. This sends `pos` to 116.
  - A second crafted block at 116 repeats the cycle. No entry is added, so the only loop bound (`:310`) never advances.
- **Expected condition and source of expectation:** parsing ends in time bounded by the input. EFM-006 requires "No parser crash". The RAR4, TAR and ZIP parsers in the same file check their next offset.
- **Evidence references and reproduction steps:**
  - A Python model with 64-bit wrapping cycled `0x8 → 0xFFFFFFFFFFFFFFFC → 0x74 → 0xFFFFFFFFFFFFFFFC…` on a 197-byte input with 0 entries.
  - Hand-derived recipe: put the signature at 0. At offsets 8 and 116, write 4 CRC bytes, `0C 03 02`, then a 10-byte vint. The vint is `2^64−29` for the first block and `2^64−137` for the second. Total length is at least 133 bytes.
  - The repository sets no `[profile]` or `overflow-checks`, so release builds wrap. Debug and test builds panic.
- **Impact, likelihood/exposure and preconditions:**
  - `POST /api/v1/archives/{id}/inspect` calls the parser directly in the async handler (`crates/server/src/api.rs:3229–3254`). Each request on such a file occupies one Tokio worker thread until restart, so a few requests can stop the server.
  - With `auto_extract` on, `after_download` (`automation.rs:154–206`) reaches the same code and loses one blocking thread per file.
  - An attacker only has to post the file. The user must inspect it or have the option on.
- **Root cause or suspected cause:** one unchecked addition, and no requirement that the parser moves forward.
- **Simplest recommended remedy:** use `pos.checked_add(4)`, and break unless `next > pos && next < b.len()`.
- **Alternatives and tradeoffs:** an iteration cap alone stops the hang but still parses garbage. Moving the call to `spawn_blocking` is useful extra protection, not a fix.
- **Dependencies, migration/compatibility risks, relative effort:** none. XS.
- **Acceptance criteria and verification procedure:** the crafted input returns promptly in release and does not panic in debug. Add mutation tests seeded with RAR5, RAR4 and TAR. `phase6_qualification_suite.rs:70` seeds only a ZIP.
- **Recommended disposition:** `fix_now`.
- **Counterexample, mitigations, reviewer and disproof outcome:** I looked for a length check, header CRC check or loop counter that would break the cycle and found none. Not disproved.
- **Limitations / open questions:** not run against the compiled binary.

### B-F-018: A few hundred hide or block rules exceed SQLite's expression depth and break every file list

- **Primary audit ID / related IDs:** 06 / 09, 21.
- **Type / severity / confidence / evidence class:** defect / P2 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** BRW-*, EFM-015 (bounded rule execution). Browse, sets, facets and threads on all platforms. `partial`.
- **Observed condition:** `scoped_ctes` builds one term per enabled predicate rule and joins them with `tests.join(" OR ")` (`crates/engine/src/query/mod.rs:378–400`). SQLite parses this as a left-deep tree with a depth limit of 1,000. Nothing caps the number of predicate rules. `MAX_FILE_RULES` (`policies/mod.rs:396`) covers per-file rules only.
- **Expected condition and source of expectation:** any rule set the application accepts can be evaluated. The comment at `query/mod.rs:382–383` states that aim: rules must not "refuse every list".
- **Evidence references and reproduction steps:**
  - In a Python SQLite 3.53.4 model of the term shape, 488 terms passed. More failed with "Expression tree is too large (maximum depth 1000)".
  - The bundled source has the same default depth, and the repository has no `set_limit` call.
  - To reproduce, create about 500 enabled sender rules and open any file list.
- **Impact, likelihood/exposure and preconditions:** all lists that use these rules fail together. Blocking many senders gets there quickly, because the UI sends one predicate per sender (`CategoryDialogs.tsx:97`). The rules list does not use this query, so the user can still delete rules.
- **Root cause or suspected cause:** SQL depth grows linearly with user data, and creating a rule never prepares the combined query.
- **Simplest recommended remedy:** join the terms as a balanced tree of parenthesised groups.
- **Alternatives and tradeoffs:** a rule cap is simpler but limits a legitimate use. Merging same-field equality rules into one `IN` list would also cut query time.
- **Dependencies, migration/compatibility risks, relative effort:** no migration. S.
- **Acceptance criteria and verification procedure:** with 2,000 enabled sender rules, browse, set, facet and thread queries succeed and return the same rows as a per-file `evaluate_permissions` check.
- **Recommended disposition:** `before_release`.
- **Counterexample, mitigations, reviewer and disproof outcome:** I looked for a cap in `create_rule`, `apply_category_policy` and `add_block_rules` and found none. Not disproved.
- **Limitations / open questions:** the exact threshold depends on the predicate and on SQLite 3.55.0. Balancing fixes depth, not the cost per row.

### B-F-019: Archive passwords outlive their files after retention or removal, and rejoin loses the link

- **Primary audit ID / related IDs:** 06 / 04, 28.
- **Type / severity / confidence / evidence class:** defect / P2 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** PRD-007 passwords, DAT-*. Retention, newsgroup and category removal, rejoin. All platforms. `partial`.
- **Observed condition:**
  - The trigger `file_passwords_last_one` (`migrations/0016_archive_passwords.sql:23–27`) should delete a password with its last file.
  - `apply_removal` (`crates/engine/src/catalog/group_removal.rs:322`) runs under `WithoutTriggers` (`repository.rs:271–293`). Foreign-key cascades empty `file_passwords`, but the trigger does not run.
  - `delete_removal_rows` (`group_removal.rs:189–250`) does not clean `archive_passwords`.
  - In rejoin, `remove_singles` (`rejoin.rs:170–198`) neither moves a password link to the joined file nor keeps the old file because of it.
- **Expected condition and source of expectation:** the migration comment says "A password goes with its last file. The trigger also runs for a cascade."
- **Evidence references and reproduction steps:**
  - The only explicit `DELETE FROM archive_passwords` in the crates is at `passwords.rs:494`.
  - A SQLite model with triggers off left the password row after the cascade.
  - To reproduce, import an NZB with a password, remove its newsgroup with its files, then query `archive_passwords`.
- **Impact, likelihood/exposure and preconditions:** password text the user believes deleted stays in the catalog and in Tier B backups, with no file to reach it from. After a rejoin, a needed password disappears from the file.
- **Root cause or suspected cause:** the bulk-removal path bypasses triggers without repeating this trigger's work.
- **Simplest recommended remedy:** in `delete_removal_rows`, delete passwords that have no `file_passwords` row. In rejoin, copy links to the joined file before deletion.
- **Alternatives and tradeoffs:** keeping triggers on would be correct but would slow bulk removal.
- **Dependencies, migration/compatibility risks, relative effort:** needs a one-time cleanup of existing orphans. S.
- **Acceptance criteria and verification procedure:** after each removal path, no password lacks a file. After a rejoin, the joined file shows the password.
- **Recommended disposition:** `before_release`.
- **Counterexample, mitigations, reviewer and disproof outcome:** the test `passwords_go_with_their_files` (`passwords.rs:767–791`) covers only the path with triggers on, so it does not disprove this. Not disproved.
- **Limitations / open questions:** existing backups keep orphaned passwords until they are rotated out.

### B-F-020: "Remove old posts now" marks unfinished crawl ranges as pruned, so they are never retried

- **Primary audit ID / related IDs:** 06 / 08, 21.
- **Type / severity / confidence / evidence class:** defect / P2 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** SRL-025, crawl coverage and retry. All platforms. `partial`.
- **Observed condition:** `PRUNE_RANGES_SQL` selects every range with `r.state<>'pruned'` (`crates/engine/src/catalog/maintenance.rs:253–261`), and `execute_prune` marks them pruned. That includes `partial` and `unresolved` ranges. The automatic path restricts this to `state='processed'` (`group_removal.rs:396–397`).
- **Expected condition and source of expectation:** SRL-025 covers "intentionally pruned scope" and forbids a "false complete search claim". Articles that were never read were not intentionally pruned.
- **Evidence references and reproduction steps:**
  - Retries read only `unresolved` and `partial` ranges (`repository.rs:1985–2050`).
  - Coverage counts `pruned` as covered (`repository.rs:736–738`).
  - An explicit recrawl skips pruned ranges (`crawl_coverage.rs:104–160`).
  - To reproduce, leave a range partial with only old locations, prune, then check retry and coverage.
- **Impact, likelihood/exposure and preconditions:** missing articles are silently reported as covered. It needs a manual prune while an old range is unfinished.
- **Root cause or suspected cause:** the manual and automatic prune paths use different state filters.
- **Simplest recommended remedy:** use `r.state='processed'` in `PRUNE_RANGES_SQL`.
- **Alternatives and tradeoffs:** splitting a partial range into pruned and unread parts is more exact but much more work.
- **Dependencies, migration/compatibility risks, relative effort:** ranges already mislabelled cannot be told apart from properly pruned ones. XS.
- **Acceptance criteria and verification procedure:** after a prune, partial and unresolved ranges keep their state and are still offered for retry.
- **Recommended disposition:** `before_release`.
- **Counterexample, mitigations, reviewer and disproof outcome:** the test `prune_is_reference_safe_and_marks_ranges` (`maintenance.rs:1005–1139`) uses only processed ranges, so it does not show this is intended. Lengthening or removing the retention limit clears the state (`retention.rs:392`). Not disproved.
- **Limitations / open questions:** none.

### B-F-021: Corruption inside the rebuildable message index blocks ingestion instead of triggering a rebuild

- **Primary audit ID / related IDs:** 06 / 04, 53.
- **Type / severity / confidence / evidence class:** defect / P2 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** ADR-003, crawl ingestion and NZB import. All platforms. `partial`.
- **Observed condition:**
  - `crates/engine/src/catalog/message_index.rs:105–139` rebuilds only when `open` fails or the token or state does not match.
  - Errors from `index.state()` (`:112`) and from later `candidates` and `add` calls (`:142–178`) go straight to the caller.
  - The cached handle is never dropped after an error.
- **Expected condition and source of expectation:** the module's own contract says "The index can always be rebuilt". SQLite remains the authority.
- **Evidence references and reproduction steps:** follow the error paths at the lines above. To reproduce, corrupt a data block in an SST file so that `open` still succeeds, then ingest an article whose lookup reads that block.
- **Impact, likelihood/exposure and preconditions:** crawls and imports that touch the damage keep failing. A RocksDB background error lasts until restart, and a damaged data block survives restarts. The user must know to delete the index directory by hand. It needs disk damage or a write error.
- **Root cause or suspected cause:** recovery is tied to opening the index, not to using it.
- **Simplest recommended remedy:** on a corruption or background error, drop the handle, mark the index for rebuild and retry once.
- **Alternatives and tradeoffs:** falling back to a SQLite lookup keeps ingestion going but may be slow on a large catalog.
- **Dependencies, migration/compatibility risks, relative effort:** the rebuild should not run inside the write transaction (B-F-023). M.
- **Acceptance criteria and verification procedure:** a fault-injection test corrupts a block, and the next ingest succeeds after an automatic rebuild with no duplicate articles.
- **Recommended disposition:** `before_release`.
- **Counterexample, mitigations, reviewer and disproof outcome:** I looked for a caller that resets the cached handle on error and found none. Not disproved.
- **Limitations / open questions:** the reverse problem also exists. Any `open` error, even a transient one, discards the index and forces a full rebuild.

### B-F-022: Manual prune holds the only writer for whole-catalog work, even for a dry run

- **Primary audit ID / related IDs:** 09 / 06, 53.
- **Type / severity / confidence / evidence class:** optimization / P2 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** PRF-*, storage maintenance. All platforms. `implemented_unverified`.
- **Observed condition:**
  - `plan_prune` takes the writer lock for a preview (`crates/engine/src/catalog/maintenance.rs:677–690`).
  - `PRUNE_CANDIDATES_SQL` scans `files`, and `PRUNE_RANGES_SQL` can visit every location in each range that is not yet pruned.
  - `execute_prune` (`:695–746`) does everything in one transaction. It runs a full FTS `'rebuild'` even if only one file was deleted (`:723`).
- **Expected condition and source of expectation:** the codebase already does this better elsewhere. `retention_step` is bounded, `plan_group_removal` uses its own read connection, and `delete_removal_rows` chooses between per-row FTS deletes and a rebuild.
- **Evidence references and reproduction steps:** source as cited. Reachable from `StorageBackupPanel.tsx:129–169` and `api.rs:3409–3422`. To reproduce, start a preview on a large catalog and time a concurrent small write.
- **Impact, likelihood/exposure and preconditions:** crawls, downloads and settings changes wait for the whole operation. The delay grows with catalog size.
- **Root cause or suspected cause:** manual prune does not use the bounded removal path.
- **Simplest recommended remedy:** run the preview on a read connection, and run the deletion through the existing batched removal path.
- **Alternatives and tradeoffs:** only making the FTS rebuild conditional is a smaller step that leaves the long transaction.
- **Dependencies, migration/compatibility risks, relative effort:** batching makes a prune resumable instead of all-or-nothing. It also fixes B-F-025. M.
- **Acceptance criteria and verification procedure:** on a large synthetic catalog, a concurrent small write completes within a stated limit during both preview and prune.
- **Recommended disposition:** `before_release`.
- **Counterexample, mitigations, reviewer and disproof outcome:** I found no progress handler or yield in this path. `plan_category_delete` also takes the writer lock, but it can be interrupted (`group_removal.rs:957–966`). Not disproved.
- **Limitations / open questions:** no timings were measured.

### B-F-023: Message-index catch-up and rebuild run inside the caller's write transaction

- **Primary audit ID / related IDs:** 09 / 06, 53.
- **Type / severity / confidence / evidence class:** design_risk / P3 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** PRF-*, ADR-003. First write after an upgrade, restore or unclean stop. `implemented_unverified`.
- **Observed condition:** `begin` (`crates/engine/src/catalog/message_index.rs:56–103`) loops over all missing articles in batches of 50,000 while the caller holds an IMMEDIATE transaction. It has no progress report, cancellation or yield.
- **Expected condition and source of expectation:** long derived-data work should not starve other writers. `retention_step` follows this with bounded steps.
- **Evidence references and reproduction steps:** callers are `crawl_ingest.rs:683`, `ingest.rs:136` and `nzb/mod.rs:618, 772, 1006`. To reproduce, delete the index directory on a large catalog and start one crawl.
- **Impact, likelihood/exposure and preconditions:** the first crawl or import appears to hang, and all other writes wait. It should be rare, because it needs an upgrade, a restore or an unclean stop.
- **Root cause or suspected cause:** the index is made current lazily, at first use.
- **Simplest recommended remedy:** catch up in a background job in bounded steps before ingestion starts, and show its progress.
- **Alternatives and tradeoffs:** catching up before `BEGIN` is smaller, but still delays the first ingest and needs a short final step inside the transaction.
- **Dependencies, migration/compatibility risks, relative effort:** coordinate with F-002 and B-F-021. M.
- **Acceptance criteria and verification procedure:** during a rebuild, unrelated writes succeed and the UI reports progress.
- **Recommended disposition:** `planned`.
- **Counterexample, mitigations, reviewer and disproof outcome:** progress survives a rollback, so an interrupted catch-up does not start again from zero. Not disproved.
- **Limitations / open questions:** the duration was not measured.

### B-F-024: Watches scoped to newsgroups never match files known only from an NZB

- **Primary audit ID / related IDs:** 21 / 06, 08.
- **Type / severity / confidence / evidence class:** defect / P3 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** watches and NZB import. All platforms. `partial`.
- **Observed condition:**
  - `matching_sql` (`crates/engine/src/watches.rs:148–167`) leaves both rule inputs unset, so `honor` is false.
  - `by_group` then returns only the crawled-location test (`query/mod.rs:343–347`) and skips `file_groups` and `NZB_GROUPS`.
  - `groups_json` has the same gap (`:482–486`), so newsgroup conditions miss these files too.
- **Expected condition and source of expectation:** the same scope gives the same files in browse and in a watch. The test `imported_files_browse_under_the_groups_their_nzb_names` (`nzb/mod.rs:1421`) sets this behaviour for browse.
- **Evidence references and reproduction steps:** import an NZB that names a followed newsgroup, with a watch on followed groups. By the code, browse shows the file and the watch inbox never receives it.
- **Impact, likelihood/exposure and preconditions:** missed alerts with no error. The cursor moves past the file. A later crawl of the same articles can still trigger a match.
- **Root cause or suspected cause:** `honor` controls both rule exceptions and NZB group support.
- **Simplest recommended remedy:** pass `inline_predicate_rules: Some(Vec::new())` in `matching_sql`. Category cleanup already does this through an empty rule list (`group_removal.rs:875`, `browse.rs:827`).
- **Alternatives and tradeoffs:** splitting `honor` into two flags is clearer but touches more code.
- **Dependencies, migration/compatibility risks, relative effort:** existing watches need a reseed, or older NZB files may appear as new. XS.
- **Acceptance criteria and verification procedure:** a watch test with an NZB-only file matches for followed, single-group and virtual-group scopes, and for a newsgroup condition.
- **Recommended disposition:** `before_release`.
- **Counterexample, mitigations, reviewer and disproof outcome:** I found no document or test that says watches should exclude NZB files. Not disproved.
- **Limitations / open questions:** `source_observation` and `membership` rules still affect watch matching through `denied`. That contradicts the comment at `watches.rs:146–147`, and rule exceptions are ignored there. Decide the intended behaviour in the same change.

### B-F-025: Manual prune leaves structural policy rules that can attach to unrelated later articles

- **Primary audit ID / related IDs:** 06 / 21.
- **Type / severity / confidence / evidence class:** defect / P3 / medium / E2.
- **Affected requirements, components, platforms and implementation maturity:** DAT-*, policy rules. All platforms. `partial`.
- **Observed condition:** `execute_prune` deletes only `logical_file` rules (`crates/engine/src/catalog/maintenance.rs:717–718`). It leaves `source_observation` and `membership` rules, their exceptions and emptied sets. `location_id` is a plain integer key, and `IdSpace` keeps no floor for it (`repository.rs:438–509`), so freed top values are reused.
- **Expected condition and source of expectation:** a rule applies only to its chosen target. The other removal path cleans these rows through `stage_policy_targets` and `delete_removal_rows`.
- **Evidence references and reproduction steps:** hide the observation with the highest `location_id`, prune its article, then crawl one new article. The new location can take the same ID.
- **Impact, likelihood/exposure and preconditions:** an unrelated post is hidden or blocked without explanation. It needs an observation-level rule on one of the highest IDs, so it should be uncommon.
- **Root cause or suspected cause:** duplicate deletion logic, plus reusable IDs as rule targets.
- **Simplest recommended remedy:** route manual prune through the shared removal path (see B-F-022).
- **Alternatives and tradeoffs:** a monotonic floor for `location_id` also protects against other leftovers.
- **Dependencies, migration/compatibility risks, relative effort:** remove existing dangling rules once. S.
- **Acceptance criteria and verification procedure:** after a prune, no rule or exception refers to a missing target, and a new article is visible.
- **Recommended disposition:** `before_release`, together with B-F-022.
- **Counterexample, mitigations, reviewer and disproof outcome:** file, set and membership IDs have floors, so the reuse risk for rule targets is limited to locations. Not disproved.
- **Limitations / open questions:** ID reuse was reasoned from the schema, not run.

### B-F-026: The posted-size cache can keep a stale size when segment IDs are reused

- **Primary audit ID / related IDs:** 06 / 09, 21.
- **Type / severity / confidence / evidence class:** defect / P3 / medium / E2.
- **Affected requirements, components, platforms and implementation maturity:** BRW-* size display and sorting. All platforms. `partial`.
- **Observed condition:** the cache tracks progress by the highest `segment_id`. `grew` ignores a batch unless `mark < last` (`crates/engine/src/catalog/posted_size.rs:136–142`). `patient` lowers the mark only when a list is requested (`:199–209`). `file_segments.segment_id` is reusable after a deletion.
- **Expected condition and source of expectation:** the displayed size matches the stored segments.
- **Evidence references and reproduction steps:** fill the cache, delete the newest segments, add a part to an older cached file before opening any list, then open the list.
- **Impact, likelihood/exposure and preconditions:** a wrong size or sort position until the entry is recomputed. The catalog data is not affected.
- **Root cause or suspected cause:** a reusable ID is used as a monotonic change marker.
- **Simplest recommended remedy:** reset the mark inside the deletion path, not at the next list request.
- **Alternatives and tradeoffs:** an ID floor for segments fixes the cause but needs persistent state.
- **Dependencies, migration/compatibility risks, relative effort:** none. S.
- **Acceptance criteria and verification procedure:** a delete, ingest, list test shows the correct size without a restart.
- **Recommended disposition:** `planned`.
- **Counterexample, mitigations, reviewer and disproof outcome:** opening a list between the deletion and the ingest avoids the problem. Not disproved.
- **Limitations / open questions:** the sequence was not run.

### B-F-027: Routine scope and provider views scan whole tables

- **Primary audit ID / related IDs:** 09 / 06, 57.
- **Type / severity / confidence / evidence class:** optimization / P3 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** PRF-*. Virtual scopes and provider statistics. `implemented_unverified`.
- **Observed condition:**
  - `scope_new_count` (`crates/engine/src/catalog/maintenance.rs:128–145`) counts `files` by content type, with no index on `created_revision`. It runs once per scope on each listing.
  - It also runs inside IMMEDIATE transactions in `upsert_virtual_scope` and `mark_virtual_scope_reviewed`.
  - `provider_contribution_stats` (`:606–674`) counts all `article_locations` for each provider on `GET /api/v1/providers/stats`.
- **Expected condition and source of expectation:** the cost of a routine view should not grow with the whole catalog (PRF-*).
- **Evidence references and reproduction steps:** source and migrations as cited. Confirm with `EXPLAIN QUERY PLAN`.
- **Impact, likelihood/exposure and preconditions:** slow panels on large catalogs, and writer stalls when a scope is saved or marked reviewed.
- **Root cause or suspected cause:** counts are computed live without a supporting index or cache.
- **Simplest recommended remedy:** add an index on `files(content_type, created_revision)`, and cache provider counts by catalog revision.
- **Alternatives and tradeoffs:** a capped count such as "1,000+" bounds the work when many files are new. With few new files it still needs the index.
- **Dependencies, migration/compatibility risks, relative effort:** index creation on a large catalog takes time and space. S.
- **Acceptance criteria and verification procedure:** the query plan shows an index range search, and no full count runs inside a write transaction.
- **Recommended disposition:** `planned`.
- **Counterexample, mitigations, reviewer and disproof outcome:** I found no suitable index in the migrations. Not disproved.
- **Limitations / open questions:** no timings were measured.

## Evidence observations

| ID | Class | Observation |
|---|---|---|
| B-E-053 | E2 | `git diff --stat 3e36ea4 HEAD -- crates migrations` is empty, so the evidence applies to the baseline. |
| B-E-054 | E2 | The repository has no `[profile]`, `overflow-checks` or `debug-assertions` setting. Release builds wrap on integer overflow, while debug and test builds panic. |
| B-E-055 | Model | The Python model of `inspect_rar5` cycles without adding entries (B-F-017). |
| B-E-056 | Model | In SQLite 3.53.4, 488 full rule terms pass and more fail at depth 1,000 (B-F-018). |
| B-E-057 | Model | With triggers off, a cascade empties `file_passwords` but leaves the password row (B-F-019). |
| B-E-058 | E2 | `date_search.rs`: `hi - lo` on `i64` dates can wrap, because `parse_rfc5322_date_utc` accepts any `i64` year. The effect is an early stop with a wider crawl window. An attacker would need about 5 of 9 sampled neighbouring posts. |
| B-E-059 | E2 | `upsert_directory_entries` fails the whole directory sync if one `LIST ACTIVE` line has a water mark above `i64::MAX`. It fails closed, but one bad provider line blocks the sync. |
| B-E-060 | E2 | `vfs_x_open` (`containment.rs:388–473`) returns errors without setting `pMethods` to NULL. I believe current callers zero that memory first, but did not check this in the SQLite source. Fix it along with F-024. |
| B-E-061 | E2 | `evaluate_permissions` runs every enabled predicate rule per file in the watch inbox (`watches.rs:346`), duplicates (`duplicates.rs:270–296`) and category protection (`group_removal.rs:920–921`). The inbox loop has no scan limit when most items are hidden. Measure this before deciding on a change. |
| B-E-062 | E2 | `VirtualGroups` binds one variable per group, up to twice (`query/mod.rs:326–332`, `365–372`). SQLite's limit is 32,766. I found no practical way to reach it. |

## Examined and clean / no new issue

These had no new issue beyond the findings and observations above and the already logged F-001–F-049.

**SQL, FTS5 and IN parameters**
- [x] FTS sync on insert, rename and delete paths.
- [x] SQL injection: values are bound, and interpolated names are fixed.
- [x] Candidate and denied-file lists are bound as one JSON value, so they do not hit the variable limit.
- [x] `LIKE … ESCAPE` handling and compound-select limits.
- [x] Browse keyset paging, `retention_step`, `record_range` and `optimize_catalog`.
- [x] `facets.rs`, `threaded.rs`, `directory.rs`, `directory_list.rs`, and the date arithmetic in `grouped.rs`.
- [x] Category cleanup takes the query branch that includes NZB-only files.

**Message index**
- [x] Hash collisions are verified against SQLite.
- [x] Crash ordering without a write-ahead log.

**`unsafe` code**
- [x] `contained_fs.cc` and its FFI, `ntfs_hardlink.rs`, `windows_acl.rs`, `volume.rs`, `lifecycle.rs`, `credentials.rs`, and the storage `directory.rs`.
- [x] `hybrid_backup.rs`, and `openat` use in `media/mod.rs`.
- [x] Desktop: `bootstrap.rs`, `worker_windows.rs`, `file_opener.rs`, `shell/{tray,view,check,limit}.rs`, `video_tools_{linux,windows}.rs` and `container_fs.rs`.
- [x] `media-worker/src/{linux,windows}.rs`.
- [x] `containment.rs`, apart from F-024 and B-E-060.
- [x] `storage/pio.rs` has no `unsafe`. It handles short reads and writes, interrupts and zero-length results.

**Hostile input**
- [x] `wire.rs`: line, body and inflation limits, terminator handling and timeouts.
- [x] `xzver.rs`: output cap, truncation, size and CRC checks.
- [x] `nntp/mod.rs`: list caps and control characters in commands.
- [x] `date_search.rs`: always terminates.
- [x] `yenc.rs`, `extent.rs` and `legacy.rs`: bounds, allocation and recursion limits.
- [x] `archives/mod.rs`: the ZIP, TAR, RAR4 and 7z parsers do not have the B-F-017 problem.