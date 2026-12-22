# Specialist B report — architecture, data, protocols, query, code quality, drift, debt

## 1. Baseline and method

- **Baseline:** AUD-2026-12-22, commit `1744f77`, branch `claude/project-thread-x3qs1z` (== main), clean tree.
- **Execution mode:** active development / late pre-release.
- **Assigned IDs:** 04, 05, 06, 08, 09, 21, 27, 28, 30, 42, 45, 46, 47, 49, 52, 53, 54, 57.
- **Method:** read-only static inspection (Read/grep/python3). No cargo, npm, docker or git-mutating commands were run, per the packet.
- **Evidence class:** every finding is E2 (verified static) unless marked otherwise. Nothing here is E1: I reproduced nothing.
- **Parent logs:** `/tmp/audit/test.log` was still compiling when I read it (0 `test result` lines), and `/tmp/audit/clippy.log` did not exist. `/tmp/audit/fmt.log` shows `FMT_RC=0`.

### Scope inspected

- `Cargo.toml`, all eight crate manifests, `Cargo.lock` (selected packages), `rust-toolchain.toml`, `deny.toml`, `.github/workflows/ci.yml`.
- `migrations/0001`–`0009` in full.
- `crates/engine/src/nntp/{mod.rs,wire.rs}`, `reconstruction/{yenc.rs,extent.rs}`, `retrieval/mod.rs`, `downloads/mod.rs`, `query/{mod.rs,expr.rs}`, `catalog/{ingest.rs,read.rs}` in full.
- `crates/engine/src/nzb/mod.rs` lines 1–520; `catalog/repository.rs` open/migrate/reader-pool/crawl-ingest/reconstruction sections; `policies/mod.rs` read entry points; `media/mod.rs` outline.
- `crates/cold-store/src/{codec.rs,store.rs}` (first ~110 lines each), `build.rs`.
- `crates/server/src/{lib.rs,api.rs}` (health, cursor, query handler); `crates/desktop/src/main.rs` in full.
- `AGENTS.md`, `docs/{ARCHITECTURE,DATA_MODEL,DEPLOYMENT}.md`, `docs/decisions/ADR-001`, `ADR-002`, `docs/orchestration/checkpoint.md`, targeted greps of the master plan, `registry.yaml`, `test_matrix.yaml`, `QUALIFICATION_REPORT.md`.
- `docker-compose.yml`, `packaging/docker/*`, `packaging/unraid/bindiggity.xml`.

### Exclusions

- Not read line by line: `catalog/containment.rs` (custom SQLite VFS, 131 `unsafe` sites), `hybrid_*.rs`, `lazy_singleton.rs`, `lookup_tickets.rs`, `published_cut.rs`, `maintenance.rs`, `group_removal.rs`, `grouping_ops.rs`, `threaded.rs`, `grouped.rs`, `directory.rs`, `facets.rs`, `archives/mod.rs`, `storage/*`, `jobs/*`, `reconstruction/legacy.rs`, `cpp/contained_fs.cc`. These were outlined or grepped only.
- Frontend, apart from the pagination consumer in `frontend/src/components/browseCatalog.ts`.
- Auth, sandbox and filesystem containment (owned by other specialists).

## 2. Summary

The code is disciplined at the unit level: bounded parsers, fully parameterised SQL, checked arithmetic, almost no lint suppressions. The material problems are at the seams between components and between the documents and the running binary.

1. **Pagination breaks while a crawl runs (B-01).** Browse cursors are pinned to `catalog_revision`, which every crawl commit bumps. The UI resets to page 1 on the resulting 409.
2. **Retrieval is whole-file, in memory, capped at 128 MiB (B-02).** The ranged path is test-only, and true segment byte ranges are never stored. Larger files cannot be downloaded or previewed.
3. **Retrieval opens a new authenticated TLS session per segment and fetches serially (B-03).** It also decodes a body of any size before checking the declared size (B-04).
4. **The live browse path misses the project's own latency budget (B-05).** Each page evaluates the whole population at least twice, after a read through the single writer mutex, on the async executor (B-07). The checkpoint records 736.9 ms p95 at 1M against a 250 ms budget.
5. **The hybrid cold store is built and shipped but never opened (B-06).** About 9.9k lines plus a static RocksDB build are linked into the binary. `BINDIGGITY_COLD_ROOT` is validated and discarded. No ADR, requirement or acceptance check covers it, and the master plan does not mention RocksDB.
6. **Smaller items:** an overview-row rule that can fail a whole crawl range (B-08), NZB entity handling (B-09), documentation drift (B-10), duplicate TLS crypto providers (B-11), dead and duplicate code (B-12), configuration edge cases (B-13), a missing index (B-14).

## 3. Per-area coverage

| ID | Area | Applicability | Maturity | Disposition | Key evidence | Findings |
|---|---|---|---|---|---|---|
| 04 | Architecture and topology | Applicable | Implemented; hybrid tier built but unwired | Reviewed, findings recorded | `docs/ARCHITECTURE.md:13,18`; `crates/desktop/src/main.rs:139-141,158` | B-02, B-06, B-07 |
| 05 | Tech stack and reuse | Applicable | Implemented | Reviewed, findings recorded | `Cargo.toml:37`; `crates/engine/src/nntp/mod.rs:140`; `deny.toml`; `.github/workflows/ci.yml` | B-11, B-12 |
| 06 | Data architecture and integrity | Applicable | Implemented | Reviewed, findings recorded | `migrations/*.sql`; `repository.rs:540-675`; `jobs/crawl.rs:300-302` | B-01, B-02, B-14 |
| 08 | Protocol and standards | Applicable | Implemented; real-provider run externally blocked | Partially reviewed (no live provider; `legacy.rs` and `archives` not read) | `nntp/mod.rs`, `nntp/wire.rs`, `yenc.rs`, `nzb/mod.rs:1-520` | B-08, B-09 |
| 09 | Algorithmic efficiency | Applicable | Implemented | Reviewed, findings recorded | `retrieval/mod.rs:33-169`; `read.rs:157-232` | B-02, B-03, B-04, B-05 |
| 21 | Query and data access | Applicable | Implemented | Reviewed, findings recorded (no query plans executed) | `query/mod.rs:315-329`; `read.rs:182-196`; `api.rs:575-650` | B-01, B-05, B-07, B-14 |
| 27 | Code quality | Applicable | Implemented | Reviewed, findings recorded (clippy/test results unavailable) | panic scan; `Cargo.toml:63-67`; one `allow(dead_code)`, in a test | B-04, B-12 |
| 28 | Maintainability | Applicable | Implemented | Reviewed, findings recorded | `api.rs` 2,895 lines; `policies/mod.rs` 2,019; three copies of `content_type_name` | B-06, B-12 |
| 30 | Configuration and state | Applicable | Implemented | Reviewed, findings recorded | `desktop/src/main.rs:16-254`; `server/src/lib.rs:27-41`; compose and Unraid templates | B-06, B-13 |
| 42 | Complexity and debt reassessment | Applicable | n/a | Reviewed, findings recorded | module line counts; usage map in B-06 | B-06, B-07, B-12 |
| 45 | Implementation drift | Applicable | n/a | Reviewed, findings recorded | `AGENTS.md:14,17`; `ADR-001:31,37`; `DATA_MODEL.md:9`; master plan §9.4–9.5 | B-01, B-02, B-06, B-10 |
| 46 | Dead code and redundancy | Applicable | n/a | Reviewed, findings recorded | symbol-usage greps in B-12 | B-06, B-12 |
| 47 | Legacy modernisation | Applicable (limited) | n/a | Reviewed, no material findings | Edition 2024; toolchain 1.99.1 pinned in three places; `SCHMOOZE_*` aliases are a deliberate rename shim (`main.rs:16-25`) | none (note under B-10) |
| 49 | Refactoring opportunities | Applicable | n/a | Reviewed, findings recorded | see remedies | B-03, B-07, B-12 |
| 52 | Sequencing and dependencies | Applicable | n/a | Reviewed, findings recorded | `checkpoint.md:57`; section 6 below | B-06 |
| 53 | Feasibility and proof | Applicable | Hybrid proven by a 1M benchmark only (E3) | Partially reviewed (≥100M runs externally blocked; 1M numbers are documented, not reproduced) | `checkpoint.md:41-54`; `ADR-002:19` | B-05, B-06 |
| 54 | Rework prevention | Applicable | n/a | Reviewed, findings recorded | section 6 | B-01, B-02, B-06 |
| 57 | Premature optimisation and abstraction | Applicable | n/a | Reviewed, findings recorded | lookup tickets, lazy singletons and `path_slot_mapping` exist only for the unwired tier | B-06 |

## 4. Findings

### B-01: Browse cursors are pinned to `catalog_revision`, so paging fails while a crawl is committing
- Primary audit ID / related IDs: 21 / 06, 45, 54.
- Type / severity / confidence / evidence class: Defect / High (P1) / high on mechanism / E2.
- Affected requirements, components, platforms and implementation maturity: master plan §9.5 (line 415, "stable keyset cursors… Ordinary browse is live with refresh indicator and preservation of selection/scroll anchor"); `POST` query API, `SqliteCatalog` paging, frontend browse and select-all; all platforms; implemented.
- Observed condition:
  - The cursor is `rev:pol:offset` (`crates/server/src/api.rs:575-601`).
  - `query_handler` returns `StaleRevision` (HTTP 409) whenever the cursor's pair differs from the current `(catalog_revision, policy_generation)` (`api.rs:644-650`). `run_paged_query` repeats the check (`crates/engine/src/catalog/read.rs:176-180`).
  - Every crawl commit that inserts a row bumps `catalog_revision` (`repository.rs:1704`; `ingest.rs:117-121`). The crawl writer flushes at 5,000 rows or 100 ms (`docs/ARCHITECTURE.md:13`; `jobs/crawl.rs:912`).
  - On a 409 with a cursor, the frontend resets to the first page (`frontend/src/components/browseCatalog.ts:48-50`). The select-all loop (`browseCatalog.ts:96-105`) has no recovery.
  - Paging itself is `LIMIT … OFFSET` (`read.rs:139-141,201`), not keyset.
- Expected condition and source of expectation: plan §9.5 — live browse with stable keyset cursors; a strict snapshot only for frozen selection manifests.
- Evidence references and reproduction steps: files above. To reproduce: start a header crawl on a busy group, open a browse view with more than one page, press Next. Expect a 409 and a jump back to page 1. Not executed.
- Impact, likelihood/exposure and preconditions: browsing while crawling is the product's normal state. While any crawl inserts rows, page 2 and beyond are unreachable and "select all across pages" fails. Precondition: an active crawl and a multi-page result.
- Root cause or suspected cause: the revision pair is used as a snapshot token for offset paging, which the plan warns against ("Revision number alone is not a snapshot").
- Simplest recommended remedy: for ordinary browse, stop rejecting on `catalog_revision` drift. In `query_handler` and `run_paged_query`, compare only `policy_generation`, and return the current `meta` so the UI can show its refresh indicator. Keep the strict pair check for selection manifests. Make the select-all loop retry from the start on 409, with a bound.
- Alternatives and tradeoffs: keyset cursors (the plan's design) remove duplicate and skipped rows under concurrent inserts and make deep pages cheap. That is a larger change touching the compiler's `ORDER BY` and null-ordering logic. Do it together with B-05 rather than as the first step.
- Dependencies, migration/compatibility risks, relative effort: the cursor format is unchanged for the simple remedy. Effort S. Keyset: M–L.
- Acceptance criteria and verification procedure: an integration test that ingests a batch between page 1 and page 2 gets HTTP 200 for page 2 with an updated `meta`. A policy change between pages still yields 409. A frontend test shows that Next during ingest advances.
- Recommended disposition: fix now.
- Limitations / open questions: not reproduced. With the simple remedy, rows may shift between pages during ingest; the plan accepts that for live browse.

### B-02: Retrieval is whole-file and in-memory with a 128 MiB cap; the ranged reader is test-only and segment byte ranges are never persisted
- Primary audit ID / related IDs: 09 / 04, 06, 45, 46, 54.
- Type / severity / confidence / evidence class: Unexpected gap / High (P1) / high / E2.
- Affected requirements, components, platforms and implementation maturity: MRC-005..010 (§11.8; MRC-007 "sparse logical reader… indexed interval lookup"), PRD bulk downloads; `retrieval`, `downloads`, `media`; all platforms. Phases 4–6 are claimed Qualified, while the registry still lists these requirements as `specified` and `pending`.
- Observed condition:
  - `MAX_IN_MEMORY_RETRIEVE_BYTES = 128 MiB` (`crates/engine/src/retrieval/mod.rs:9`). `retrieve_verified_file` rejects a larger file after fetching its first segment (`:117-122`).
  - The file is held in `ExtentMap` runs and then copied into a second `Vec` (`:151-153`), so peak memory is about twice the file size per retrieval.
  - `downloads::download_and_publish_cancellable` calls only `retrieve_verified_file` (`crates/engine/src/downloads/mod.rs:60`). `media::get_or_retrieve` does the same (`media/mod.rs:289`).
  - `retrieve_verified_range` has no production caller. Its only import is inside `media`'s test module (`media/mod.rs:494`).
  - The ranged path could not work on crawled data anyway. It needs strictly ordered, non-overlapping segment ranges (`retrieval/mod.rs:193-197`). The crawl stores `range_start: 0, range_end: declared_bytes` for every part (`jobs/crawl.rs:300-302`), and NZB import stores `0..0` (`nzb/mod.rs`, `insert_segment`). No production statement updates `file_segments` ranges; the one `UPDATE file_segments` is in a test (`media/mod.rs:776`).
  - No document states the 128 MiB limit (grep of `docs/` and the frontend).
- Expected condition and source of expectation: MRC-006/007 extent-backed range reads; `docs/DATA_MODEL.md:9` says yEnc ranges are converted and stored as half-open extents; the product scope includes videos and archives, which routinely exceed 128 MiB.
- Evidence references and reproduction steps: files above. To reproduce: queue a download of any file over 128 MiB and expect "exceeds MAX_IN_MEMORY_RETRIEVE_BYTES". Not executed.
- Impact, likelihood/exposure and preconditions: files over 128 MiB cannot be downloaded or previewed. A small range request triggers a full-file fetch. Concurrent retrievals can use several hundred MiB, which conflicts with ADR-002's 1 GiB RSS target.
- Root cause or suspected cause: the Phase 1 vertical-slice retrieval was never replaced by the staged, extent-indexed design.
- Simplest recommended remedy:
  1. Stream reconstruction to the existing `.inflight/<intent_id>` staging file: decode each segment, `pwrite` at `part.range.start`, track coverage in an interval set, hash on completion. Remove the size cap for downloads.
  2. After each verified segment, persist the true `(range_start, range_end, crc32_valid)` to `file_segments`, so later range requests can use `retrieve_verified_range`.
  3. Until that lands, document the limit and return a specific error code so the UI can explain it.
- Alternatives and tradeoffs: keeping the in-memory path for small files (thumbnails) is reasonable. Raising the constant only moves the limit and increases memory risk.
- Dependencies, migration/compatibility risks, relative effort: touches `FilesystemIntentManager::publish` (it currently takes a reader) and `ExtentMap` (it owns the bytes). Existing rows keep placeholder ranges until re-fetched; the reader already falls back when ranges are not indexed. Effort L. Coordinate with B-06, since `cf_seg` carries the same fields.
- Acceptance criteria and verification procedure: an nntp-sim test downloads a file larger than 128 MiB with bounded RSS. After the download, `file_segments` holds contiguous non-overlapping ranges. A later range request fetches only the overlapping segments (count the BODY commands in the simulator).
- Recommended disposition: step 3 now; steps 1–2 before release.
- Limitations / open questions: I did not read `server/src/range.rs` end to end and did not measure memory.

### B-03: Every segment fetch tears down its NNTP session, and segments are fetched strictly one at a time
- Primary audit ID / related IDs: 09 / 08, 49.
- Type / severity / confidence / evidence class: Optimization with robustness impact / Medium (P2) / high / E2.
- Affected requirements, components, platforms and implementation maturity: `retrieval::fetch_segment`, `nntp::Pool`; implemented.
- Observed condition:
  - `fetch_segment` calls `client.quit()` after a successful decode (`retrieval/mod.rs:69`) and after a not-found reply (`:61`). `quit` sets `ready = false` (`nntp/mod.rs:716-720`), so `Drop` never returns the session to the idle pool (`:275-288`).
  - Each segment therefore pays for TCP, TLS, greeting, CAPABILITIES, AUTHINFO USER/PASS, CAPABILITIES again, optional MODE READER and COMPRESS, then QUIT (`nntp/mod.rs:323-376`).
  - `retrieve_verified_file` awaits segments sequentially (`retrieval/mod.rs:113-114`) and ignores the pool's `max_connections` permits.
  - The pool has no liveness check on reuse (`nntp/mod.rs:164-167`). A session the server has timed out fails its first command with `Interrupted`, which `fetch_segment` treats as "try the next pool" (`:42-50,55-63`). That is probably why the QUIT was added.
- Expected condition and source of expectation: plan §10 resource policy (per-endpoint connection counts, pooled reuse); ordinary NNTP client practice.
- Evidence references and reproduction steps: files above. Count connections in nntp-sim for a 10-segment file; expect 10 today. Not executed.
- Impact, likelihood/exposure and preconditions: a 100 MiB file of about 140 segments performs about 140 authenticated handshakes in series. I have not measured the time cost. Rapid reconnects may also trigger provider throttling (inferred, E4).
- Root cause or suspected cause: QUIT used as a workaround for stale idle sessions.
- Simplest recommended remedy:
  1. Remove the two `client.quit()` calls so `Drop` returns healthy sessions.
  2. In `Pool::acquire`, or as a wrapper in `fetch_segment`, retry once with a fresh connection when a reused session fails with `Interrupted` before any response byte.
  3. Then fetch segments concurrently, bounded by the pool permits, and insert into the `ExtentMap` as they complete.
- Alternatives and tradeoffs: an idle-age limit (drop sessions idle for more than about 60 s) is simpler than retry, but leaves a small race.
- Dependencies, migration/compatibility risks, relative effort: none external. Steps 1–2 are S; step 3 is M. Do step 3 with B-02.
- Acceptance criteria and verification procedure: an nntp-sim test shows N segments on at most `max_connections` sessions; a second test has the simulator close an idle session and the next fetch still succeeds.
- Recommended disposition: steps 1–2 now; step 3 before release.
- Limitations / open questions: the crawl path acquires from the same pool and may hit the same stale-session behaviour after idle periods. I did not trace it.

### B-04: The yEnc body is decoded into an unbounded buffer before the declared size is checked
- Primary audit ID / related IDs: 09 / 08, 27.
- Type / severity / confidence / evidence class: Security/robustness risk / Medium (P2) / medium / E2.
- Affected requirements, components, platforms and implementation maturity: `retrieval::fetch_segment`, `YencDecoder`; implemented.
- Observed condition:
  - `fetch_segment` decodes into `Vec::new()` (`retrieval/mod.rs:67`).
  - The decoder bounds written bytes only by the article's own declared size: `expected = range.end - range.start`, taken from `=ybegin size=` and `=ypart` (`reconstruction/yenc.rs:136,170-175`). Both are attacker-controlled `u64` values.
  - The 128 MiB check runs only after the whole body has been received (`retrieval/mod.rs:117`, `:218`).
  - There is no per-body byte cap or overall deadline. Only the 30 s per-line timeout (`nntp/wire.rs:12,113`) and the 1 MiB line cap (`wire.rs:10`) apply. The overview and LIST paths do have byte caps and deadlines (`nntp/mod.rs:24-28,425-427`).
- Expected condition and source of expectation: the same bounded-resource rule the module applies to overview and LIST responses; plan §10 on bounded queues and memory.
- Evidence references and reproduction steps: files above. An nntp-sim body declaring `size=2^40` and streaming continuously grows memory without limit. Not executed.
- Impact, likelihood/exposure and preconditions: memory exhaustion of the engine process. The article content is attacker-controlled, since anyone can post. In practice, exposure is limited by each provider's maximum article size, usually a few MiB (inferred, E4), or needs a hostile or compromised provider.
- Root cause or suspected cause: the size limit is enforced one layer too late.
- Simplest recommended remedy: add a maximum part size to `YencDecoder` (for example `with_max_part_bytes(16 MiB)`) and reject in the `=ybegin` / `=ypart` handler when the declared part size exceeds it. Also check `file_size` against the caller's limit at header time. Wrap `decode_yenc` in an overall deadline, as `overview_stream` does.
- Alternatives and tradeoffs: a bounded `Write` sink is equivalent but reports the problem later.
- Dependencies, migration/compatibility risks, relative effort: none. Effort S.
- Acceptance criteria and verification procedure: a unit test where `=ypart` spans more than the cap returns `DecodeError::Bounds` before any payload line; an nntp-sim test with an endless body ends with a limit error.
- Recommended disposition: fix now.
- Limitations / open questions: real provider article-size caps were not verified.

### B-05: Each browse page evaluates the whole population at least twice and misses the accepted latency budget on the live SQLite path
- Primary audit ID / related IDs: 21 / 09, 53.
- Type / severity / confidence / evidence class: Design risk / High (P1) / medium / E2 for the query shape, E3 for the timings (project's own benchmark, not reproduced).
- Affected requirements, components, platforms and implementation maturity: plan §9.4 (line 411, "common indexed queries approaching O(log N + page size)"), ADR-002 §3 ("Indexed browse query (1M rows): p95 < 250 ms warm"), PRD billion-scale; query compiler and catalog read path; implemented.
- Observed condition:
  - The `scoped` CTE scans `files` and, for each file, runs a correlated four-table subquery to build `groups_json` plus a four-table `EXISTS` for the scope (`crates/engine/src/query/mod.rs:68-73,213-238,323-329`).
  - The server always compiles with `unbounded: true` (`crates/server/src/api.rs:656`). `run_paged_query` then runs `SELECT count(*) FROM (<query>)` and a second, sorted evaluation with `LIMIT/OFFSET` (`read.rs:182-196`). Each hierarchy key adds another evaluation (`read.rs:378-384`).
  - No index supports the sort keys. `files` has only `(content_type,file_id)`, sender, extension and two partial match indexes (`migrations/0001_init.sql:180-182`, `0007`).
  - Each enabled predicate hide/block rule adds a further scan of all files with two correlated subqueries (`query/mod.rs:91-102,244-258`).
  - The project's benchmark records "Browse p95 736.9 ms" and "Thread expand p95 1,434.5 ms" at 1M on the SQLite path, against 1.93 ms on the hybrid path (`docs/orchestration/checkpoint.md:45-46`). The live server uses the SQLite path (`checkpoint.md:57`).
- Expected condition and source of expectation: ADR-002 budget; plan §9.4.
- Evidence references and reproduction steps: files above; `crates/engine/examples/bench_unlimited.rs` (not run).
- Impact, likelihood/exposure and preconditions: browse latency grows linearly with catalog size. The documented figure is about three times over budget at 1M. Deep pages cost the same as shallow ones. Applies to catalogs from about 10^5–10^6 files.
- Root cause or suspected cause: group membership and scope are derived per file at query time through `file_segments → article_locations → numbering_epochs → newsgroups`. No per-file group mapping is materialised.
- Simplest recommended remedy (if the SQLite path stays live — see B-06):
  1. Maintain a `file_groups(file_id, group_id)` table at ingest and use it for scope and `groups_json`.
  2. Add `(content_type, post_date_utc, file_id)` and equivalent sort-key indexes, and page with keyset cursors (B-01).
  3. Return the total count separately, cached by `(revision, query hash)`, instead of recomputing it per page.
  4. Compute hierarchy buckets only on the first page.
- Alternatives and tradeoffs: complete the hybrid cutover. The benchmark suggests that resolves it, but it is the larger step (B-06). Decide B-06 first so SQLite query work is not thrown away.
- Dependencies, migration/compatibility risks, relative effort: one new migration and backfill. M for items 1, 3 and 4; L with keyset. Depends on the B-06 decision.
- Acceptance criteria and verification procedure: the 1M `mixed` profile gives browse p95 under 250 ms warm on the store the server actually opens, recorded with hardware and cache state. `EXPLAIN QUERY PLAN` for the default browse shows no full scan of `file_segments` or `article_locations`.
- Recommended disposition: decision required (with B-06), then before release.
- Limitations / open questions: no query plans or timings were produced in this audit. The 736.9 ms figure is the project's own and its exact query shape was not verified.

### B-06: The hybrid RocksDB tier is compiled into the shipped binary and exposed in configuration but never opened, and it has no ADR, requirement or acceptance coverage
- Primary audit ID / related IDs: 04 / 42, 45, 46, 52, 53, 54, 57.
- Type / severity / confidence / evidence class: Temporary implementation and design risk / Medium (P2) / high / E2.
- Affected requirements, components, platforms and implementation maturity: `crates/cold-store`, `catalog/hybrid_*`, `lazy_singleton`, `lookup_tickets`, `published_cut`, `storage/hybrid_backup`; Docker, Unraid and Windows packaging. Implemented and unit-tested, but not integrated. The cutover is a documented deferral (`checkpoint.md:57`) and I am not re-reporting it; the finding is its side effects and governance.
- Observed condition:
  - No server or desktop source references the coordinator or cold store. The only hit in `crates/server/src` is a comment (`range.rs:268`).
  - `initialize` validates the cold root and discards the result (`crates/desktop/src/main.rs:139-141`), then opens `SqliteCatalog` alone (`:158`).
  - `bindiggity-engine` depends on `bindiggity-cold-store` unconditionally (`crates/engine/Cargo.toml:19`). Every build therefore compiles RocksDB 11.8.1 statically with bindgen and the C++ shim (`crates/cold-store/Cargo.toml:9-11`, `build.rs`) and links it into `bindiggity-app`. The checkpoint records an 8 m 50 s Docker build.
  - Packaging exposes `BINDIGGITY_COLD_ROOT` and a cold volume (`packaging/unraid/bindiggity.xml:12,14`; `docker-compose.yml:20,29`). `docs/DEPLOYMENT.md:25-48` gives RocksDB sizing guidance in the present tense. The caveat is one sentence at `DEPLOYMENT.md:39`.
  - Governance: the authoritative master plan has zero occurrences of "rocksdb". No ADR covers the second storage engine; ADR-001 still names rusqlite as the sole authoritative catalog. `registry.yaml`, `test_matrix.yaml` and `task_registry.json` have no hybrid entries. The "Comprehensive Strategy: Unlimited Articles" document the checkpoint cites is not in `docs/`.
  - Size: about 6.5k lines in the engine hybrid modules, 1.75k in cold-store, and a 1.6k-line benchmark. Migration 0009 tables are populated only by that path.
- Expected condition and source of expectation: AGENTS.md names the master plan and registry as the authority; ADR practice in `docs/decisions/`; plan §2 simplicity.
- Evidence references and reproduction steps: files above; module usage greps (section 1).
- Impact, likelihood/exposure and preconditions:
  - Operators can provision a dedicated cold volume that receives no data.
  - Every build and binary carries a large C++ dependency and its attack and supply-chain surface for no runtime function.
  - Two parallel implementations of ingest, policy, removal and backup must stay semantically aligned until cutover.
  - The "Unlimited Articles Stages 1–4 Complete" milestone reads as delivered capability although the running product does not have it.
- Root cause or suspected cause: the strategy was run outside the requirements and ADR process, and its milestone was closed at library level.
- Simplest recommended remedy:
  1. Owner decision, recorded as ADR-003: commit to a dated cutover with acceptance checks, or park the tier.
  2. If parked or more than a release away: put it behind a default-off `hybrid` cargo feature on `bindiggity-engine` (optional dependency plus `#[cfg(feature = "hybrid")]` on the seven modules), and remove `BINDIGGITY_COLD_ROOT` and the cold mount from user-facing templates until the feature is on.
  3. Either way: add registry and test-matrix rows for the hybrid requirements, and commit the strategy document or fold it into the plan.
- Alternatives and tradeoffs: an immediate cutover removes the duplication but is the riskiest step (data migration from an existing SQLite catalog, the backup UI, the crawl writer, and all read paths in `read.rs`, `grouped.rs`, `threaded.rs`, `facets.rs`). I found no migration path for existing catalogs.
- Dependencies, migration/compatibility risks, relative effort: feature gate S–M; ADR and traceability S; cutover XL.
- Acceptance criteria and verification procedure: an accepted ADR exists. `cargo tree -p bindiggity-desktop` with default features shows no `librocksdb-sys`, or the server demonstrably opens the cold store and an end-to-end gate proves crawl → browse → backup on it. Templates no longer offer a knob with no effect.
- Recommended disposition: decision required.
- Limitations / open questions: I did not review the hybrid modules' internals for correctness.

### B-07: Read paths go through the single writer mutex and run synchronously on the async executor
- Primary audit ID / related IDs: 21 / 04, 28, 49.
- Type / severity / confidence / evidence class: Design risk / Medium (P2) / medium / E2.
- Affected requirements, components, platforms and implementation maturity: plan §9.5 "short-lived reads", §10 "separate worker pools/permits, not global lock"; `SqliteCatalog`, `PolicyEngine`, server handlers; implemented.
- Observed condition:
  - Every browse request first calls `PolicyEngine::query_predicate_rules`, which takes the writer handle `self.0.lock()` for a pure read (`crates/engine/src/policies/mod.rs:764-772`; called at `api.rs:640`).
  - The same pattern appears in `list_provider_endpoints`, `list_newsgroups`, `get_file_segments` (`repository.rs:1227-1228,1266-1267,1717-1718`), in the NZB preview's per-segment `article_exists` loop of up to 200k probes (`nzb/mod.rs`, `parse_nzb_preview`), and in other policy reads (`policies/mod.rs:774-787`).
  - By grep, about 130 call sites take the writer lock and about 19 use the reader pool.
  - Crawl commits hold the same mutex for batches of up to 25,000 rows (`ingest.rs:8,69`; `repository.rs:1571`).
  - The reader pool has 2 slots by default and blocks on a `Condvar` (`containment.rs:626`; `repository.rs:681-690`).
  - Handlers call these synchronous APIs directly inside `async fn`. `crates/server/src` has 92 `async fn`s in `api.rs` and 8 `spawn_blocking` sites in total; `query_handler` uses none (`api.rs:619-725`).
- Expected condition and source of expectation: plan §9.5 and §10; tokio guidance against blocking worker threads.
- Evidence references and reproduction steps: files above. Not load-tested.
- Impact, likelihood/exposure and preconditions: during a crawl, each browse request waits for the in-flight ingest transaction. Slow queries (B-05) occupy tokio workers, which can delay SSE, health checks and the revocation timing bound. More likely on small-core NAS hosts.
- Root cause or suspected cause: the writer handle was the original single connection. The reader pool was added later and adopted only by the main paged queries.
- Simplest recommended remedy:
  1. Move read-only entry points to `with_reader`, starting with `query_predicate_rules`, the three `list_*` functions, `get_file_segments` and the NZB preview.
  2. Wrap catalog calls in `query_handler`, the facet and thread handlers and the NZB preview in `spawn_blocking`.
  3. Raise the default `read_pool_size` to the configured maximum of 4.
- Alternatives and tradeoffs: a dedicated blocking thread pool with a channel is cleaner but larger.
- Dependencies, migration/compatibility risks, relative effort: reads move from the writer connection to a WAL snapshot. Snapshot semantics stay acceptable because the handler already re-checks the revision pair inside the read transaction. Effort M.
- Acceptance criteria and verification procedure: a test holds the writer lock (long ingest) and shows a browse request completing; a soak with crawl plus browse shows no tokio worker blocked beyond a set threshold.
- Recommended disposition: before release.
- Limitations / open questions: the 130 and 19 counts are grep counts and include legitimate write sites. I examined a sample.

### B-08: An overview row with an empty or non-numeric Lines or Bytes field is rejected, and 1,024 such rows abort the whole range
- Primary audit ID / related IDs: 08 / 27.
- Type / severity / confidence / evidence class: Design risk (interoperability) / Medium (P2) / medium / E2 for code behaviour, E4 for provider behaviour.
- Affected requirements, components, platforms and implementation maturity: NNT family (overview ingestion), `nntp::parse_overview`; implemented. Real-provider qualification is externally blocked.
- Observed condition:
  - `parse_overview` requires both `bytes` and `lines` to be non-empty decimals, else the row is unresolved (`crates/engine/src/nntp/mod.rs:905-906`). A unit test asserts that an empty Lines field is `InvalidLines` (`nntp/tests.rs:26`).
  - More than `MAX_OVERVIEW_UNRESOLVED = 1024` unresolved rows return `Error::Limit` for the stream (`nntp/mod.rs:25,602-605`).
  - `OverviewRow.lines` is read nowhere in non-test engine code (grep).
- Expected condition and source of expectation: RFC 2980 §2.8 XOVER takes Lines from the article's optional `Lines:` header, which RFC 5536 deprecates and modern posting tools may omit. Tolerating absent optional metadata is the interoperable reading.
- Evidence references and reproduction steps: files above. An nntp-sim overview with an empty Lines column for a full range would show it. Not executed.
- Impact, likelihood/exposure and preconditions: on a server that leaves Lines empty for such articles, whole ranges would be marked unresolved or fail with a resource-limit error, stalling crawls of the affected groups. Depends on provider behaviour, which I could not test.
- Root cause or suspected cause: strict validation of a field the catalog does not use.
- Simplest recommended remedy: make `lines` an `Option<u64>` and treat empty or non-numeric values as `None` (or drop the field). Treat an empty `bytes` as `None` (`declared_bytes` is already nullable in the schema). Keep strictness for the article number and Message-ID.
- Alternatives and tradeoffs: none of note.
- Dependencies, migration/compatibility risks, relative effort: `parse_candidate` maps `row.bytes` to `declared_bytes` (`jobs/crawl.rs:284-285`) and must accept `None`. Effort S.
- Acceptance criteria and verification procedure: unit tests show rows with empty Lines and Bytes accepted; an nntp-sim crawl of a range with all Lines empty completes as `processed`.
- Recommended disposition: fix now.
- Limitations / open questions: validate against real providers once credentials are available.

### B-09: NZB import rejects entity references inside `<segment>` or `<group>` text
- Primary audit ID / related IDs: 08.
- Type / severity / confidence / evidence class: Defect (interoperability) / Low (P3) / low–medium / E4 (depends on quick-xml 0.42 event behaviour, not executed).
- Affected requirements, components, platforms and implementation maturity: NZB 1.1 import (PRD NZB import/export), `nzb::parse_nzb`; implemented.
- Observed condition: inside a captured element, any event other than Text, CData or End is refused (`crates/engine/src/nzb/mod.rs:296-299,346-352`); the comment names entity references explicitly. If quick-xml 0.42 reports `&amp;` in text as a separate general-reference event, as I believe recent versions do, a Message-ID such as `a&amp;b@host` makes the whole document fail, and the `unescape_xml` call in the Text arm (`:310`) never sees a reference. `nzb/mod.rs` contains no test using `&amp;` (grep).
- Expected condition and source of expectation: XML 1.0 predefined entities are valid in element content. The module header says the five predefined entities and numeric references are supported.
- Evidence references and reproduction steps: import an NZB with `<segment …>x&amp;y@h</segment>`. Not executed.
- Impact, likelihood/exposure and preconditions: rare (`&` in a Message-ID is legal but uncommon), but one such segment rejects the whole NZB.
- Root cause or suspected cause: a defensive catch-all predating or ignoring the reference event.
- Simplest recommended remedy: add an arm for the general-reference event while capturing that resolves only the five predefined names and numeric references (reuse `unescape_xml` on `&name;`), and append the result. Keep rejecting everything else.
- Dependencies, migration/compatibility risks, relative effort: none. XS.
- Acceptance criteria and verification procedure: tests show `&amp;`, `&#x26;` and `&lt;` in segment text import; a custom entity is still rejected; the export → import round trip of a Message-ID containing `&` is lossless.
- Recommended disposition: fix now, after confirming with a test.
- Limitations / open questions: if 0.42 delivers references inside Text, this is not a defect; the test settles it.

### B-10: Documentation and ADR drift from the implemented system
- Primary audit ID / related IDs: 45 / 47.
- Type / severity / confidence / evidence class: Defect (documentation) / Low (P3) / high / E2.
- Affected requirements, components, platforms and implementation maturity: `AGENTS.md`, `docs/ARCHITECTURE.md`, `docs/DATA_MODEL.md`, `docs/DEPLOYMENT.md`, ADR-001.
- Observed condition:
  1. `AGENTS.md:17` ("Tauri 2 native bootstrap… private WebView2, detached windows") and `ARCHITECTURE.md:7` describe `crates/desktop` as a Tauri shell. `crates/desktop/Cargo.toml` has no `tauri` dependency, and `packaging/windows/README.md:5` says the shell is follow-on work. The crate is a headless launcher plus worker broker.
  2. `AGENTS.md:20` lists `tests/{fixtures,integration}`; both directories are empty.
  3. ADR-001 `:31` presents `nntp-rs` as the NNTP choice; the client is custom (`nntp/mod.rs`) and `nntp-rs` is not in the lockfile. `:37` lists `tauri 2.x` as qualified. `:35` lists rusqlite features `fts5, dbstat_vtab`, while `Cargo.toml:37` has `bundled, backup, vtab`. `:8` still names the product `schmoozeNET`.
  4. `DATA_MODEL.md:9` says yEnc ranges are stored as half-open extents; persisted `file_segments` ranges are placeholders (B-02).
  5. `DEPLOYMENT.md:25` describes the cold store as part of the running system (B-06).
  6. `crates/server/src/lib.rs:1` still says "Phase 1 Integrator".
- Expected condition and source of expectation: the documents are named as authority in the packet and in AGENTS.md.
- Impact, likelihood/exposure and preconditions: contributors and agents are told to rely on boundaries that do not exist; licence and dependency qualification in ADR-001 does not match what ships.
- Root cause or suspected cause: documents written at Phase 0 and not revised.
- Simplest recommended remedy: edit the six places to state the present condition and mark the Tauri shell and extent persistence as planned. Supersede the ADR-001 §4 rows with the actual stack (custom NNTP client; aws-lc-rs or ring per B-11; RocksDB per B-06).
- Dependencies, migration/compatibility risks, relative effort: none. S.
- Acceptance criteria and verification procedure: each statement above matches a grep of the manifests and sources.
- Recommended disposition: fix now.
- Limitations / open questions: `SECURITY_MODEL.md` and `PRODUCT_REQUIREMENTS.md` were not checked for drift.

### B-11: Two TLS crypto providers are compiled, and the engine relies on an undeclared feature
- Primary audit ID / related IDs: 05 / 27.
- Type / severity / confidence / evidence class: Defect (dependency hygiene) / Low (P3) / medium / E2.
- Affected requirements, components, platforms and implementation maturity: `Cargo.toml`, `crates/engine`, `tests/nntp-sim`.
- Observed condition:
  - Workspace `rustls` is declared with `default-features = false, features = ["ring","std","tls12"]` (`Cargo.toml:38`).
  - Production code builds its client config from `rustls::crypto::aws_lc_rs::default_provider()` (`crates/engine/src/nntp/mod.rs:139-141`). That module exists only because another crate's features switch it on; my inference is `tokio-rustls` 0.26 defaults (`Cargo.toml:46`).
  - Only the test simulator uses ring (`tests/nntp-sim/src/lib.rs:110,490`).
  - `Cargo.lock` contains both `aws-lc-rs 1.20.0` and `ring 0.17.14`.
- Expected condition and source of expectation: ADR-001 minimal qualified dependencies; each crate should declare the features it uses.
- Impact, likelihood/exposure and preconditions: an extra C/assembly crypto library to build and audit. Changing tokio-rustls features would break the engine build. `deny.toml`'s allow-list has no entry for the OpenSSL-style licence I believe aws-lc-sys carries (E4), and no CI step or script runs `cargo deny` (grep of `.github`, `scripts`), so the policy file is unexercised.
- Root cause or suspected cause: provider chosen in code without aligning the manifest.
- Simplest recommended remedy: pick one provider. Either declare `aws_lc_rs` on the workspace `rustls`, drop `ring`, and switch nntp-sim to aws-lc-rs; or switch the engine to `rustls::crypto::ring::default_provider()` and set `tokio-rustls = { version = "0.26", default-features = false, features = ["ring","tls12","logging"] }`. Add `cargo deny check` to CI.
- Alternatives and tradeoffs: ring avoids aws-lc's cmake/NASM build requirements on Windows; aws-lc-rs is the rustls default. The owner should choose.
- Dependencies, migration/compatibility risks, relative effort: lockfile change. S.
- Acceptance criteria and verification procedure: `cargo tree -i ring` or `cargo tree -i aws-lc-rs` reports no match for the dropped provider; `cargo deny check licenses bans` passes in CI.
- Recommended disposition: before release.
- Limitations / open questions: `cargo tree` was not run; the feature source is inferred from the manifests.

### B-12: Dead, test-only and duplicated code and configuration
- Primary audit ID / related IDs: 46 / 28, 49.
- Type / severity / confidence / evidence class: Optimization / Low (P3) / high / E2 (grep across `crates/`, excluding tests and examples).
- Observed condition:
  1. `retrieval::retrieve_verified_range` (`retrieval/mod.rs:171-260`) has test-only callers (see B-02).
  2. `reconstruction/legacy.rs` (`decode_mime`, `MimeLeaf`) has no callers outside its own module and the re-export. `mail-parser` and `encoding_rs` are imported only there, so two runtime dependencies serve unused code.
  3. `server::health_status()` (`crates/server/src/lib.rs:18-25`) returns a hard-coded stub (`"phase1-server"`, revision 0) and has no callers; the real handler is `api.rs:370-392`.
  4. `SqliteCatalog::count_local_copies_matching` (`repository.rs:1065`) is called only from a test and takes a raw `LIKE` pattern.
  5. `generate_synthetic_corpus` (`catalog/ingest.rs:251-279`) is a public test fixture in production code. Its `range_end: size - 1` is inclusive, against the half-open convention.
  6. `content_type_name` is implemented three times (`query/mod.rs:59-66`, `catalog/read.rs:23-30`, `nzb/mod.rs` `content_type_name`).
  7. `Dockerfile` and `packaging/docker/Dockerfile` are byte-identical (`diff` is empty), and there are two compose files with different volume semantics.
  8. `deny.toml` is not run by CI or scripts.
- Expected condition and source of expectation: one implementation per concern; no unreferenced public surface.
- Impact, likelihood/exposure and preconditions: maintenance noise and two unneeded dependencies. No runtime impact.
- Simplest recommended remedy: move items 3–5 behind `#[cfg(test)]` or into `test_support`, or delete them. Put `content_type_name` on `ContentType` in `contracts` as `as_str()`. Keep one Dockerfile and reference it from both compose files. For items 1–2, decide with B-02 and the legacy-decode requirement: wire them in or feature-gate them.
- Dependencies, migration/compatibility risks, relative effort: `crates/contracts` is frozen (AGENTS.md rule 2), so the `ContentType` method needs Lead approval; otherwise use one `pub(crate)` function in the engine. S.
- Acceptance criteria and verification procedure: grep shows a single definition; clippy is clean; `cargo tree` no longer lists `mail-parser` if legacy decode is gated.
- Recommended disposition: fix now for items 3–7; items 1–2 with B-02.
- Limitations / open questions: `legacy.rs` may be required by a plan requirement (multipart MIME, registry line 2482). If so it is an integration gap, not dead code.

### B-13: Configuration edge cases — empty values, lenient booleans and an undocumented variable
- Primary audit ID / related IDs: 30.
- Type / severity / confidence / evidence class: Defect / Low (P3) / medium / E2.
- Observed condition (`crates/desktop/src/main.rs`):
  1. Only `BINDIGGITY_COLD_ROOT` treats an empty value as unset (`crates/server/src/lib.rs:27-41`, which notes that Unraid passes unfilled variables as empty). `BINDIGGITY_CA_CERT_FILE`, `BINDIGGITY_PROVIDER_CREDENTIALS_FILE`, `BINDIGGITY_MEDIA_WORKER`, `BINDIGGITY_STATIC_DIR` and `BINDIGGITY_DATA_ROOT` turn an empty value into an empty path (`:106-108,166-181,228-233`). `BINDIGGITY_PUBLIC_PORT=""` is a hard error (`:92-103`). `BINDIGGITY_DEDICATED_HOSTNAME=""` becomes `Some("")` (`:146-150`).
  2. `BINDIGGITY_HOSTNAME_IS_DEDICATED` accepts only `"1"` or `"true"`; `TRUE`, `True`, `yes` and typos become `false` silently (`:124-133`). That is the safe direction but gives no diagnostic.
  3. A bad `BINDIGGITY_BIND` yields a bare parse error without the variable name (`:223-225`).
  4. `BINDIGGITY_ADMIN_PASSWORD_HASH` is read (`:46-49`) but appears in no document or template.
  5. Environment variables read in code versus documented: all 12 non-test `BINDIGGITY_*` variables except item 4 appear in `docs/DEPLOYMENT.md`, compose or the Unraid template. The documented `BINDIGGITY_{DATA,COLD,ADMIN_HASH}_PATH` are host-side compose interpolation variables, not read by the binary, which is correct. Every variable except `COLD_ROOT` has a `SCHMOOZE_*` fallback.
- Expected condition and source of expectation: uniform treatment of empty values; invalid values fail with a message naming the variable.
- Impact, likelihood/exposure and preconditions: a confusing startup failure when a template passes an empty optional variable; a silent `false` for a mistyped boolean (the operator then sees the stricter mode's error).
- Simplest recommended remedy: make `env_var` and `env_var_os` return "not present" for empty values. Parse the boolean with an explicit match that errors on unknown values. Wrap the bind parse error with the variable name. Document or remove `BINDIGGITY_ADMIN_PASSWORD_HASH`.
- Dependencies, migration/compatibility risks, relative effort: none. XS–S.
- Acceptance criteria and verification procedure: unit tests for each helper; startup with each optional variable set empty behaves as if it were unset.
- Recommended disposition: fix now.
- Limitations / open questions: I did not confirm which optional variables the Unraid template passes beyond the lines read (9–18).

### B-14: `policy_rules` has no index for the per-row denial probes
- Primary audit ID / related IDs: 21 / 06.
- Type / severity / confidence / evidence class: Optimization / Low (P3) / low / E4 (no query plan was run).
- Observed condition: browse SQL probes a `denied` CTE by `(target_kind, target_id)` for each file, each membership, each set and each source location (`query/mod.rs:73,254,316,319-320`). `policy_rules` (`migrations/0001_init.sql`, `CREATE TABLE policy_rules`) has only its primary key. Hide and block actions create one rule per target, so the table grows with use.
- Expected condition and source of expectation: plan §9.4 on indexed common queries.
- Impact, likelihood/exposure and preconditions: unless SQLite builds an automatic index on the materialised CTE, cost scales with files × rules. Relevant with thousands of rules.
- Simplest recommended remedy: migration 0010 with `CREATE INDEX idx_policy_rules_target ON policy_rules(target_kind, target_id) WHERE enabled=1 AND axis IN ('hide','block')`, and reference `policy_rules` directly in the `NOT EXISTS` probes so the index is usable.
- Dependencies, migration/compatibility risks, relative effort: additive migration. S.
- Acceptance criteria and verification procedure: `EXPLAIN QUERY PLAN` shows an index search for the denial probes; a benchmark with 10k rules shows no regression against 0 rules.
- Recommended disposition: planned, with B-05.
- Limitations / open questions: confirm with `EXPLAIN QUERY PLAN` before adding the index.

## 5. Positive assurances (retain)

- **SQL construction.** The query compiler binds every value as a numbered parameter. Field names come from closed enums (`query/expr.rs:3-19`), and the FTS phrase is quoted with `""` doubling and bound (`query/mod.rs:298-303`). I found no string-concatenated user value in the files read. The one `LIKE` is test-only (B-12).
- **NNTP wire.** 1 MiB line cap, including after inflation (`wire.rs:10,127`); 30 s I/O timeouts; 510-byte command cap with control-character rejection (`nntp/mod.rs:309`). STARTTLS reads the plaintext status byte by byte, so nothing buffered crosses the TLS boundary (`:222-248`). AUTHINFO is sent only over TLS, then capabilities are refreshed, then COMPRESS (`:350-374`). Dot-unstuffing is correct, and a cancelled multi-line read retires the session (`:964-988`). Overview and LIST have byte, row and deadline caps.
- **yEnc.** Checked conversion of 1-based inclusive ranges (`yenc.rs:125-131`); size, part, pcrc32 and crc32 validation; duplicate keys rejected; a dangling escape rejected; the decoder poisons itself on error.
- **ExtentMap.** Variant isolation, overlap comparison and whole-file CRC verification are coherent and well tested (`extent.rs`).
- **NZB.** 16 MiB, 10k-file and 200k-segment caps; no DTD or custom-entity resolution; bounded attributes (`nzb/mod.rs:17-23`). Entity-expansion attacks are not possible by construction.
- **Migrations.** Applied in one `IMMEDIATE` transaction, with refusal of a newer schema (`repository.rs:545-622`). Tables are `STRICT` with CHECK constraints.
- **cold-store codec.** Length-prefixed fields are bounded by `split_off`, so there is no allocation from an unchecked length (`codec.rs:86-95`).
- **Hygiene.** `unsafe_op_in_unsafe_fn = "deny"`; no `TODO`, `FIXME`, `todo!` or `unimplemented!`; one `allow(dead_code)`, in a test file. Non-test panics are limited to lock poisoning and internal invariants.
- **Toolchain.** Pinned consistently in `rust-toolchain.toml`, `rust-version` and CI.

## 6. Sequencing and cross-domain notes

- **Critical path (52, 54):**
  1. Decide B-06 (cut over or park the hybrid tier) before investing in B-05 SQLite query work or B-02 segment-range persistence. Both have hybrid-side equivalents (`cf_seg`, the benchmarked browse path), and doing them twice is the main rework risk.
  2. B-01 (simple remedy), B-03 steps 1–2, B-04, B-08, B-09 and B-13 are store-independent and can be fixed immediately.
  3. Design B-02 streaming and B-03 step 3 together.
  4. Keyset cursors (B-01 alternative) belong with whichever browse path survives step 1.
- **Feasibility (53):** PRD billion-scale is unproven on either path. The hybrid path has a single 1M benchmark; 100M and above are externally blocked. The live path misses the 1M budget by the project's own numbers.
- **For specialist A (requirements):** `registry.yaml` has 396 of 401 requirements at `verification_status: specified` and all 401 with `evidence_paths: []`. `test_matrix.yaml` has 396 checks `pending`. That does not match the "Phases 0–6 Qualified" claims.
- **For specialists C and D (CI, security):** CI runs on `windows-latest` only (`.github/workflows/ci.yml`), so `cfg(target_os = "linux")` code (`media-worker/src/linux.rs`, `desktop/src/container_fs.rs`, `worker_linux.rs`) is not compiled, linted or tested in CI. `catalog/containment.rs` has 131 `unsafe` sites in a custom VFS that I did not review.
- **Known owner decisions referenced, not re-reported:** DEC-001 (`license = "UNLICENSED"`; only `cold-store` inherits `license.workspace`), DEC-002.

## 7. Blockers and limits

- Cargo could not be run, so there is no E1 evidence, no `EXPLAIN QUERY PLAN`, no `cargo tree`, and no clippy or test results. The parent's test log was incomplete when read.
- No live NNTP provider (known external blocker). B-08 and the B-03 throttling concern need real-provider validation.
- The large modules listed under Exclusions were not read line by line. Absence of findings there is not assurance.
