# Master plan amendments and current status (v21.1)

**Date:** 2026-12-22 | **Applies to:** [USENET_BROWSER_MASTER_PLAN_v21.md](USENET_BROWSER_MASTER_PLAN_v21.md) | **Source:** [comprehensive audit](../../audit-report/FINAL_AUDIT_REPORT.md) at commit `1744f77`

The v21 plan is kept byte-identical because `docs/requirements/registry.yaml` is bound to its SHA-256. This file is the place where the plan is corrected, where its real implementation status is recorded and where the remaining roadmap lives. Where this file and v21 differ, this file wins until a v22 plan folds the changes in. Finding IDs (`F-nnn`) refer to the audit report.

## 1. Status of the plan

v21's header says "not yet implemented or qualified". That is out of date in one direction, and the later "Qualified" and "Stages 1–4 Complete" labels are out of date in the other. The accurate statement is:

- **Implemented and exercised by automated tests:** private storage root, SQLite catalog and its migrations, provider CRUD and credential vault, TLS NNTP client, header crawl, yEnc reconstruction, grouping, query and browse (four content tabs, four projections), policies (hide, block, protect, purge), sandboxed thumbnails, Range delivery with revocation, managed downloads, NZB import and export, archive listing, Tier A and Tier B backup, authentication for loopback and Docker modes, hardened container.
- **Implemented as libraries but not connected to the running application:** the hybrid RocksDB cold store (§2), `retrieve_verified_range`, the endpoint circuit breaker, resource-profile limits and seven of the nine automation switches (§4).
- **Not implemented:** see §5.
- **Qualification:** no requirement has recorded per-requirement evidence. All 411 acceptance checks in `test_matrix.yaml` have `evidence_path: null` and 396 are `pending`; `validate_traceability.py` checks structure only (F-002). "Qualified" in `QUALIFICATION_REPORT.md` means "the phase gate suites passed and an independent review approved", not "each requirement was verified". Do not describe a requirement as verified until its matrix row carries an evidence path.

## 2. Hybrid cold store: decided by measurement (ADR-003)

SQLite stays the only authoritative catalog, and RocksDB holds a derived Message-ID index. At 10 million synthetic articles browse p95 is 117 ms and thread expansion 45 ms, against budgets of 250 ms and 300 ms (ADR-002). From 1 to 100 million, page p95 stays under 75 ms and disk use near 400 bytes per article. The largest groups hold 59 to 174 billion articles, which no store here can keep as article rows, so a crawl covers a chosen window. The hybrid store is not connected to the application. Its remaining advantage is disk space, about a third of SQLite's. Figures, limits and the conditions for reopening the decision are in [ADR-003](../decisions/ADR-003-sqlite-catalog-with-derived-rocksdb-index.md).

## 3. Corrections to the plan text

| Plan location | Correction |
|---|---|
| §3, §13.1, §17.1 (Tauri 2 / WebView2 shell, detached windows) | Changed: the Windows app window (`BinDiggity.exe`, `crates/desktop/src/shell/`) uses `wry` and `tao`, the two libraries under Tauri, without the Tauri framework. Most of what Tauri adds is a second command path beside HTTP, which §3 forbids, and it brings far more dependencies to check. The window shows only the application's own address, detached viewers are native windows, the WebView2 data folder is inside the private root, and sign-in uses the one-time code in the URL fragment. Instead of a filter on every WebView2 request, navigation is limited to the application's address, the CSP limits what a page can load, and browser switches turn off WebView2's own connections. One of them, `msOneAuthWAM` for the sign-in to Microsoft accounts, depends on the WebView2 version and has to be checked again with new ones. The installer is made with NSIS (`packaging/windows/installer.nsi`), for the current user only. Signing stays an owner decision. |
| §16.1 dependency inventory | See the amendments table in [ADR-001](../decisions/ADR-001-foundation-and-dependencies.md): custom NNTP client (not `nntp-rs`), RocksDB added, `tracing-subscriber` added, no Radix/TanStack/Playwright/axe-core. |
| §11.4, §11.8 (streamed, article-aware retrieval) | Implemented (F-001). Segments stream to the staging file with parallel pipelined fetches; there is no file-size ceiling beyond free disk space. An interrupted download keeps its verified parts (migration 12), re-checks them on resume and fetches only what is missing. Range requests on files that are not downloaded fetch only the articles they touch. A 2 GiB synthetic file downloads with 99 MiB peak memory (`crates/engine/tests/large_download_memory.rs`). |
| §11.8, CFW-017 (destination of a download) | Asked for by the owner on 2026-12-25: without a chosen folder or preset, files with a common subject are saved in a folder named after it, without the sequence number (`downloads/folders.rs`). The path is worked out when the download is queued and does not change afterwards. Files belong together when they are queued together, or when the catalog has another file with that title that shares a grouping key or was posted by the same sender within 200 file IDs. A second post of the same filename does not count. A finished copy from before, directly in the downloads folder, is kept and not fetched again. |
| §11.8 CFW-006, §16.1 (PAR2 repair) | Adopted with `rust-par2`, on explicit request only. The application verifies blocks, fetches the smallest sufficient recovery volumes and publishes only a file whose checksum matches the recovery set. A damaged finished copy is never changed; the repaired file is saved next to it as `name.repaired.ext`. |
| §7 (invalid checksums), MRC-006 | Some posting programs leave out the final inversion of the CRC-32 for the whole file, so the number they declare has every bit flipped. A complemented whole-file CRC-32 counts as valid; it still checks all 32 bits. A checksum may also lack its leading zeros. The checksum of a part has to match exactly, and any other whole-file value is refused as before. |
| §7 (NZB interchange) | Documents up to 192 MiB, 100,000 files and 2,000,000 segments. Bare ampersands and non-UTF-8 encodings are accepted; DTDs and external entities are never resolved. An incomplete export needs an explicit choice. |
| §11, §18 (SABnzbd/NZBGet handoff, CFW-021) | Conditional and not built. NZB export is the fallback. |
| §10.2, §10.7 (resource coordinator, adaptive automation) | The job runner executes one job at a time. Profile limits and most automation switches are stored and displayed but have no effect (§4). |
| §13.1 line 719 (login rate limit), line 725 (session expiration) | Now implemented: 10 failed password logins per minute across all clients, then `429`; password sessions expire after 7 days idle or 30 days total, at most 32 kept. These values are provisional and fall under DEC-002. |
| §13.2 (credentials at rest) | Encrypted with DPAPI on Windows only. On Linux and Docker the vault is plaintext inside the owner-only root. An encrypted key file is roadmap item R6. |
| §17.2 (observability) | Before this audit no log subscriber was installed and every event was dropped. Structured logs now go to stderr (`BINDIGGITY_LOG`). Subjects, filenames, message-IDs and credentials must stay out of log fields (SEC-009). |
| §8.1, §8.2 (grouping profiles, incrementality) | Sets are kept up to date in the background as files arrive (`catalog/auto_grouping.rs`): each step stores the grouping keys of at most 5,000 files and works out again only the sets that share one. "Refresh Grouping Now" still checks one content type completely and gives the same result. Built profiles, strongest first: explicit collection; sender and title, for subjects that also name the file; numbered filename and counted subject title; sender and numbered filename (without the sender for volumes such as `name.part03.rar`); subject with a counter; sender and filename. The title leaves out the filename, counters and sizes, so files with unrelated names in one post form a set. If nothing else is left, the title is what stands before the last " - " of the filename. When these rules change, every file is looked at again once. Sets with more than 100,000 files stop growing. Automatic grouping never takes files out of a set that is confirmed, locked, arranged, tagged, bookmarked or has a rule. |
| §9.4 (wildcard search), FIC-009 | Asked for by the owner on 2026-12-25. `FieldPredicate` has one more operator, `matches`, added to semantic version 1 without changing the others: a pattern anywhere in the sender, subject, filename or extension, with `*`, `?` and `\`, ignoring the case of A to Z. `contains` stays literal and case-sensitive, so stored searches and rules keep their results. Like every comparison, `matches` is UNKNOWN for a file without a value, and NOT keeps it UNKNOWN. The text filters of the screens therefore name the unknown case themselves: under a NOT they write `NOT is_unknown AND matches`, so that leaving out a sender keeps files without a known sender. A pattern has at most 1,024 bytes and 16 `*`, and a search or a stored rule at most 256 patterns; rules do not use up the allowance of the search. An older version cannot read a saved search or rule that uses `matches`. |
| §9.5 (pagination consistency) | File pages and threads continue from the last row shown, so a running crawl does not disturb them (F-004 resolved). A change of hide or block rules still returns to page 1. Pages of sets use an offset and still restart when the catalog changes. |
| §15.3 (restore) | Tier A restore is implemented. Tier B (full snapshot) restore is `bindiggity-app --restore-tier-b`, run while the application is stopped. A daily Tier A and a weekly Tier B backup can be turned on; both are off by default. |
| §15.8 SRL-023 to SRL-025 (retention) | A limit in days can be set for each newsgroup under Settings, Storage. It is off by default and needs a preview and a confirmation. Expired posts are removed once a day, in steps of at most 20,000 articles, and each step checks the rule and the protections again. There is no limit by size. Posts without a date are never removed by age. An enabled protect rule with search conditions stops all pruning, and the screen says so. Settings backups leave the limits out, because newsgroup IDs belong to one catalog. |
| §15.9 SRL-006, SRL-026, SRL-027 (compaction) | Compacting is started by hand only, from **Settings, Storage**. It writes a checked `VACUUM INTO` copy beside the catalog and switches files while the application runs; readers continue, writers are refused with `catalog_busy`. The plan estimates a VACUUM at twice the catalog size; the copy needs the size of the result plus 2 GiB. There is no state file: the names `catalog.db.compact` and `catalog.db.before-compact` show how far an interrupted run came, and startup finishes, undoes or cleans up accordingly. If both a catalog and an old copy exist and do not belong together, startup stops and keeps both. Measured on 10 million synthetic articles with half removed (Linux, SSD): 3.86 GB became 1.84 GB in 15 s, 5.70 GB at most in the folder, page loads p95 4 ms and at most 11 ms. |
| §15.9 SRL-031 (backup retention) | The plan proposes 7 daily, 4 weekly and 3 monthly backups. Automatic removal keeps the newest 7 Tier A and 2 Tier B backups, both configurable, because each Tier B copy is as large as the catalog. There are no monthly recovery points and no second destination. Backups made by hand are never removed automatically. |
| §18 (verification) | CI ran on Windows only, so the Linux sandbox, container filesystem checks and all `cfg(unix)` code were never compiled or tested automatically; Linux `clippy -D warnings` was failing. CI now runs both platforms and builds the binaries the suites need. |
| §11.9, §15.5 (thumbnail storage, MRC-012 to MRC-015, MRC-028 to MRC-033) | Thumbnails are made by the `image` crate in the sandboxed worker, not libvips: upright, first frame only, JPEG at quality 80 or PNG when transparent, 256 or 512 pixels. They are kept in `cache/thumbs/` without catalog rows, at most 512 MiB, longest unused first out, and 30 days at most without a look. The file names are listed once, on first use after a start, to rebuild the index. A block, a purge and "Purge Cache" delete them at once. |
| §11.9 (video stills, MRC-011, MRC-016) | FFmpeg takes one picture from a finished download or a file in memory. For any other video it takes it from the first 8 MB, fetched in whole articles, two videos at a time, only while the tile is in view, and never against a pause, quiet hours, offline mode or an account reserved for requested downloads. A switch in Settings, on by default, ends these fetches. The picture is the most typical one among a few after 5 seconds, or after a tenth of a complete video, 60 seconds at most. After the first megabyte a file that cannot give one is given up. A failure is remembered for an hour. |
| §11.9, §12 (connections for media, AID-013, AID-014) | Automatic tuning limits crawls, downloads and prefetch. Files that are opened or played, thumbnails and stills take connections on top of that, up to the user's limit, so that they neither wait for a crawl nor slow it down. When the provider refuses such a connection, it tries again with the number that was accepted, and that number is kept for 15 minutes. A refusal of this kind does not count against the tuned limit. |
| §11.9 (what is learned from an opened file) | The digest, size and media header of a file that was opened or made into a thumbnail are written after it is shown, many files in one transaction, because the catalog has one writer and a crawl keeps it busy. What has not been written when the application ends is learned again when the file is next opened. A digest that differs from the recorded one is still refused before anything is shown. |
| §13.3, §13.4 (private storage on Windows) | Decided by the owner on 2026-12-23: the data folder may be on a local exFAT drive after a warning that has to be accepted, although such a drive cannot keep other accounts out. Without hard links a finished download is moved to its final name instead of linked, never over an existing file. After a crash between the move and the catalog entry, the file's size and BLAKE3 digest prove that it is the finished one. |

## 4. Controls that are shown but do nothing

Resolved (F-008): the resource profile's connection, batch and concurrent-download limits now apply without a restart, and these switches act:

- **Auto backup** writes one Tier A backup a day.
- **Auto backup full** writes one Tier B backup a week, while no job is running and the disk has room. Off by default.
- **Auto backup cleanup** removes automatic backups beyond the number to keep, after that many newer ones were checked against their digests. On by default. It never removes backups made by hand.
- **Auto maintenance** checkpoints and optimizes the catalog once a day while no job is running.
- **Auto delete on block** deletes the downloaded copy when a file becomes blocked by a user action.
- **Auto extract** lists the contents of a downloaded archive. It never unpacks, because the plan rules out automatic extraction.
- The cleanup of old posts has its own limits under Settings, Storage, and also waits while optional automation is off.
- **Optional automation** is the master switch for all automatic work.
- **Auto crawl** refreshes followed groups: new posts first, every 5 to 60 minutes depending on how much is posted, then older posts, newest first, until the whole group is covered. The user sets the most headers per refresh (1,000 to 10 million, 500,000 at first) or no limit, and can switch older posts off. With a limit, refreshes of a group that has older posts left are 5 minutes apart; without one they follow each other in parts of 5 million headers. Reading older posts stops at the group's limit for keeping posts and while less than 5 GB is free on the catalog's drive, and goes on after a restart. Raising or removing that limit lets removed posts be read again. Switching older posts off, or lowering the headers per refresh, ends the crawl that is reading them.
- These are the defaults. Each followed group can have its own setting for automatic refresh, headers per refresh and older posts, and follows the default for the rest. A group is refreshed from every provider that carries it, or only from the ones chosen in its settings, and each provider keeps its own place. Three groups are crawled at once unless the user chooses another number (1 to 20), each at all its providers, and starting or stopping one leaves the others as they are. Groups beyond that number wait for their turn, new posts before older ones. Starting a group by hand reads it until it is covered, also when automatic work is off or paused or during quiet hours, but not while all work is paused, offline mode is on or the disk is almost full. Stopping a group stops all its crawls until it is started again or the chosen time is over. The order of the groups decides which waiting crawl goes first; a running one is not interrupted.
- **Auto prefetch** loads the next files of the current view, within the profile's prefetch limit, when nothing that was asked for is waiting.

No switch is marked "Not yet active" any more.

## 5. Mandatory requirements with no implementation

Sampled by the audit; the list is not exhaustive and each needs a build, defer or descope decision from the owner. None is recorded as deferred in the registry today.

| Requirement | Gap |
|---|---|
| PRD-003, PRD-004, MRC-003, MRC-020–023, AID-013–015, AID-018 | Built. Remaining gaps are listed in `docs/acceptance/evidence/browsing-and-media.yaml` |
| CFW-002, CFW-003, CFW-010, CFW-013, CFW-014, CFW-017 | Built. Remaining gaps are listed in `docs/acceptance/evidence/accounts-watches-and-presets.yaml` |
| DEP-016 | No SBOM or third-party notices |
| SEC (plan §17.3) | No release pipeline, signing or update mechanism |

## 6. Remaining roadmap

Ordered by dependency. "Done" items were completed with the audit.

**R0. Make the plan true (done).** This file, corrected AGENTS/ARCHITECTURE/SECURITY/ADR-001/DEVELOPMENT_RULES, a root README, an accurate checkpoint.

**R1. Operability and safety fixes (done).** Download crash recovery at startup, logging, NNTP session reuse, per-segment size cap, retry backoff, graceful shutdown re-queue, login throttling, session expiry, case-insensitive sender/subject/extension predicates, Linux CI, `--hash-password`, `--version`.

**R2. Owner decisions.** DEC-001 licence: decided, GPL-3.0-or-later. DEC-002 defaults (now including session and throttle values). Build, defer or descope each row in §5. These gate everything below.

**R3. Correctness before scale.**
1. Subject parser: stop treating a `[n/m]` file index as a yEnc part marker (F-006). Needs independently written fixtures.
2. Done, except for pages of sets: keyset browse cursors so paging survives a running crawl (F-004).
3. Lenient overview rows: tolerate empty or non-numeric `Bytes`/`Lines` (F-013). Confirm against a real provider first.
4. Done: Tier B restore command with round-trip and rejection tests (F-015).

**R4. Retrieval (done).** Streamed staging, parallel segment fetch, resume, ranged reads of large files, PAR2 repair and large NZB documents; see §3.

**R5. Concurrency.** Done: HTTP handlers run off the async runtime and pure reads use the reader pool. Run crawl and download jobs concurrently under the resource profile, which also makes §4's limits real. Add a persisted `not_before` time for job retries.

**R6. Release readiness.** Advisory scanning in CI (`cargo deny check advisories`), digest-pinned base images, SBOM and notices, image publishing as `ghcr.io/dvortsis/bindiggity` (named in the Unraid template and Compose files; nothing is published yet), encrypted credential vault on Linux, upgrade and rollback procedure with a pre-migration backup, Argon2 parameter floor, removal of self-test operations from the production worker.

**R7. Evidence.** Back-fill `evidence_path` for each requirement as it is verified and make `validate_traceability.py` fail when a requirement marked verified has none. Real browser accessibility run (Playwright + axe-core). The externally blocked items in `blockers.json` (real provider, endurance hardware, signing keys, human usability cohort) stay as they are.

## 7. Release gate

Not ready for release. Blocking: R2 decisions, R3 item 1, R6 image publishing, and R7 evidence for whatever scope the release claims.
