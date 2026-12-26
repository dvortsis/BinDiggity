# Specialist B — Architecture, data and maintainability

## 1. Baseline and scope

| Field | Value |
|---|---|
| Baseline | `3e36ea499d30600b1af85a6b314b1fdb1e3bb08e`, `main` |
| Previous audit | 2026-12-22, `1744f77` |
| Audit date | 2026-12-26 |
| Mode | Headless specialist, static inspection, zero writes |
| Assigned areas | 04, 05, 06, 08, 09, 21, 27, 28, 30, 45, 46, 47, 49, 52, 53, 54, 57 |
| Deferred | 42, reserved for Phase 3 |
| Overall maturity | `mixed` |
| Independent runtime executions | None |
| Changes made | None |

I confirmed HEAD at the beginning and end of inspection. I used read-only Git history and source inspection, including `git rev-parse HEAD`, `git log`, `rg`, and PowerShell file reads.

The inspected scope included the catalog, SQL migrations, query compiler, grouping, crawl pipeline, NNTP, reconstruction, NZB exchange, repair, archive inspection, storage lifecycle, desktop configuration, Windows shell, server integration, native dependencies, architecture decisions, amendments and previous findings.

I excluded runtime execution, installation, network testing, fault injection, benchmarks, filesystem mutation, report generation and nested delegation. The two pre-existing untracked logs were left untouched. AgentMemory MCP was unavailable, and no progress records were written under the zero-write constraint.

**Evidence convention:** E2 means directly inspected source. E3 includes documented historical measurements and parent-supplied execution results. E4 identifies hypotheses requiring runtime confirmation. E5 identifies unavailable verification. I claim no independently reproduced E1 result.

---

## 2. Summary and prior findings

**Recommendation: keep the accepted SQLite-authoritative architecture, but withhold qualification of large-catalog reliability and uninterrupted browsing.** The implementation has materially improved since December 22. The most consequential remaining weaknesses concern derived-index recovery, projection correctness, high-cardinality aggregation, untrusted subject parsing, and the inability to execute the Rust workspace tests on the current Windows host.

### Current runtime topology

```text
BinDiggity.exe (Windows wry/tao/WebView2)
              or
bindiggity-app (console / Docker / browser)
                    |
              shared startup
                    |
          Axum HTTP / SSE / Range
                    |
            modular Rust engine
             /              \
    NNTP fetch workers       retrieval / media / downloads
           |                              |
    bounded parse queues          sandboxed media worker
           |
    ordered catalog writer
           |
    SQLite catalog.db (authority)
       |        |         |
    WAL      FTS5     file_groups + counts
       |
    background PASSIVE checkpoint

    Derived RocksDB catalog/message-index
    maintained through catalog writer operations

    HybridCoordinator + separate authoritative cold tier
    retained for library, benchmark and fault-test use
```

### Previous finding disposition

| Previous finding | Current assessment | Evidence |
|---|---|---|
| F-003 | **Substantially addressed.** ADR-003 resolves the topology decision. Historical indexed browse results improved substantially. The original characterization of the runtime as SQLite-only is obsolete. Billion-scale qualification remains open. | B-E-001–004, 028 |
| F-004 | **Partially addressed.** File keysets survive crawl revisions. Thread branches retain revision-bound list offsets and can fall back to a reordered list. | B-E-011–013 |
| F-005 | **Partially addressed.** Shared aggregation, stored counts, previews and asynchronous counts reduce blocking. Distinct cache keys, contextual facets and posted-size fills still cause additional work. | B-E-014–017 |
| F-006 | **Addressed statically for the cited case.** Parenthesized part markers take precedence over file indexes. Intentional legacy bracket exceptions remain. A separate Unicode defect exists. | B-E-019 |
| F-013 | **Addressed statically.** Blank, missing and malformed advisory counts become `None`. Tests exist. | B-E-018 |
| F-016 | **Substantially addressed statically.** Session reuse, transient retries and decode bounds are present. Complete retry/backoff and provider behavior remain unverified here. | B-E-018, 020 |
| F-022 | **Substantially addressed statically.** Empty public port, tolerant flags, named errors, password handling and new-name precedence are implemented. Deployment execution was outside scope. | B-E-025 |
| F-023 | **Partially addressed.** Architecture and amendments now describe the active topology. The data-model document still lacks the current authoritative schema and derived-index contract. | B-E-002, 029 |
| F-024 | **Addressed at the UI boundary.** Shared normalization is called by filter and rule builders, with a dedicated test. Raw API clients still depend on field-specific normalization semantics. | B-E-027 |
| F-027 | **Substantially addressed statically.** RFC 2047 decoding, XML entity handling, malformed/multiple Range fallback and SSE keep-alives exist. | B-E-018, 021, 024 |
| F-028 | **Mixed.** `legacy.rs` is actively used for MIME/uuencode. Removing it would regress retrieval. Production TLS selection is consolidated. Explicit worker self-tests and hybrid research code remain. | B-E-003, 020, 030 |
| F-029 | **Substantially addressed in assigned scope.** Compaction, policy target indexing and immutable hashed assets exist. Repository asset-size remediation was not remeasured. | B-E-005, 010, 024 |

### Finding inventory

| ID | Severity | Primary area | Finding |
|---|---|---:|---|
| B-F-001 | P1 | 06 | Tier B restore can reuse an index from a divergent catalog history |
| B-F-002 | P1 | 06 | Trigger-bypass segment projection can store the wrong file metadata |
| B-F-003 | P1 | 09 | High-cardinality aggregation silently discards valid buckets |
| B-F-004 | P1 | 27 | Multibyte whitespace can panic subject parsing |
| B-F-005 | P1 | 21 | Thread paging can silently cross reordered branch snapshots |
| B-F-006 | P1 | 09 | Aggregate admission and memory accounting do not bound total work |
| B-F-007 | P1 | 08 | PAR2 matrix construction lacks a practical resource admission bound |
| B-F-008 | P2 | 08 | NZB entity scanning has quadratic worst-case behavior |
| B-F-009 | P2 | 08 | NZB export can exceed the application's own import limits |
| B-F-010 | P2 | 09 | Multipart family matching and regrouping amplify writer work |
| B-F-011 | P2 | 21 | Grouped continuation performs a linear search through the full list |
| B-F-012 | P2 | 30 | Restored settings can bypass typed validation and silently revert to defaults |
| B-F-013 | P2 | 06 | Background checkpoint shutdown has an overlapping-worker state race |
| B-F-014 | P2 | 27 | SQLite VFS wrapper relies on unexpressed allocation alignment assumptions |
| B-F-015 | P1 | 54 | Windows test-link failures block baseline runtime qualification |
| B-F-016 | P2 | 45 | Current storage and query contracts are incompletely documented |

No P0 is established by this inspection.

---

## 3. Per-area coverage

All 17 assigned areas are applicable.

| ID | Area | Maturity | Disposition | Evidence | Findings / remaining qualification |
|---|---|---|---|---|---|
| 04 | Architecture and simplicity | mixed | reviewed_findings | 001–004, 008, 014 | 001, 006, 016. Runtime topology established. |
| 05 | Stack and OSS reuse | implemented_unverified | reviewed_findings | 003, 018–024, 030–031 | 007, 015. Dependency fit assessed without replacement benchmarking. |
| 06 | Data integrity | mixed | reviewed_findings | 004–010, 026 | 001, 002, 013, 014. Recovery and projection differential tests outstanding. |
| 08 | Protocol compatibility | mixed | reviewed_findings | 018–024 | 004, 007–009. No live interoperability exercise. |
| 09 | Computational complexity | mixed | reviewed_findings | 007, 014–017, 019, 021–023 | 003, 006–008, 010, 011. Complexity assessed statically. |
| 21 | Search and data access | mixed | reviewed_findings | 005, 011–017, 027 | 003, 005, 006, 011. Query plans and concurrent measurements unavailable. |
| 27 | Engineering quality | mixed | reviewed_findings | 006–010, 012, 019–023, 026 | 004, 013, 014. Unsafe review focused on catalog boundary. |
| 28 | Maintainability | mixed | reviewed_findings | 001–003, 005–007, 025–030 | 002, 012, 016. Broad server/catalog interfaces remain. |
| 30 | Configuration and state | mixed | reviewed_findings | 025–026 | 012. Windows device and deployment checks unavailable. |
| 45 | Implementation drift | mixed | reviewed_findings | 002, 004–005, 011–017, 028–029 | 005, 016. ADR-003 supersedes the earlier architecture concern. |
| 46 | Dead code and redundancy | mixed | partial | 003, 020, 030 | Verified principal suspected dead paths. No whole-program reachability or binary-size audit. |
| 47 | Modernization | mixed | partial | 003, 025, 029–031 | Native pin and compatibility aliases inspected. No independent current-upstream/deprecation review. |
| 49 | Refactoring | mixed | reviewed_findings | 005–007, 011–017, 025–026 | 002, 006, 012, 016. Consolidation priorities identified. |
| 52 | Sequencing | mixed | reviewed_findings | 004–017, 028, 031 | 001–007, 013, 015. Proposed order below. |
| 53 | Feasibility and proof | partial | partial | 004, 008–010, 025, 028, 031–032 | Historical evidence through 100M. No current 1B, sustained mixed-load or platform proof. |
| 54 | Rework and dev efficiency | blocked | reviewed_findings | 003, 028, 030–031 | 015. Build succeeds, workspace test qualification blocked. |
| 57 | Premature optimization | mixed | reviewed_findings | 002–007, 014–017, 028, 030 | 002, 003, 006, 010, 011. Keep measured optimizations and constrain speculative paths. |

Evidence and finding suffixes in this table refer to the corresponding `B-E-` and `B-F-` identifiers.

---

## 4. Evidence observations

All repository observations refer to `3e36ea4`.

### Architecture and storage

- **B-E-001 — E2.** `crates/desktop/src/app.rs:279–321`, `initialize`, resolves optional roots, opens `SqliteCatalog` and constructs `AppState`. `crates/server/src/api.rs:291–300,342–369,371–447` mounts the shared router and blocking-request middleware. `crates/desktop/src/shell/view.rs:34–44,155–165,237–245` configures the Windows WebView2 host.
- **B-E-002 — E3.** `docs/ARCHITECTURE.md:5–33`, `docs/decisions/ADR-003-sqlite-catalog-with-derived-rocksdb-index.md`, §§1–5, and `docs/specifications/PLAN_AMENDMENTS_v21.1.md:16–25` establish SQLite authority, a derived RocksDB index and a library-only hybrid coordinator.
- **B-E-003 — E2.** `Cargo.toml:1–58`, `crates/engine/Cargo.toml:27`, `crates/cold-store/Cargo.toml:8–20`, `Cargo.lock:1878`, `crates/cold-store/cpp/contained_fs.cc:5–15`, `.cargo/config.toml:1–4`. Rust edition 2024, minimum Rust 1.99.1, bundled SQLite, statically linked RocksDB 11.8.1 and version-specific C++ layout dependency. `frontend/package.json:8–24` identifies React, Vite and Vitest.
- **B-E-004 — E2.** `crates/engine/src/catalog/repository.rs:845–1044`, `upgrade`, explicitly registers 16 migrations through version 18, excluding 10 and 11. Migration 14 temporarily disables foreign keys before the immediate transaction, checks space, and restores settings after commit. The migration decision uses `MAX(version)`. The missing numbers themselves do not establish a missing migration.
- **B-E-005 — E2.** `migrations/0001_init.sql:18–100,181–185`, `0006_file_segments_article_idx.sql:1`, `0007_crawl_ingest_indexes.sql:1–14`, `0008_unlimited_phase1.sql:1–18`, `0009_hybrid_cold_store.sql:2–43`, `0012_downloads.sql:5–35`, `0014_scale_catalog.sql:1–138,147–322`. The current schema replaces the Message-ID uniqueness index, adds `AUTOINCREMENT`, owner token, group projection, counts, partial browse indexes and `idx_policy_rules_target`. Migrations 15–18 add backup origin, archive passwords, grouping and unsettled-operation support.
- **B-E-006 — E2.** `crates/engine/src/catalog/message_index.rs:54–179`, `Messages::{begin,open,find,inserted}`, and `crates/cold-store/src/message_index.rs:17–38,77–111`. Catch-up uses 50,000-row chunks and SQLite's article sequence. Persisted state is owner token plus high-water ID. Index entries use 12-byte keys and individual candidates are verified against SQLite. RocksDB writes disable WAL for this derived structure.
- **B-E-007 — E2.** `crates/engine/src/catalog/crawl_ingest.rs:19–73,163–181,210–261,281–329,341–435,440–554,636–712`; `crates/engine/src/catalog/repository.rs:273–293`; `crates/engine/src/catalog/rejoin.rs:133–163`. The writer disables triggers, maintains its own projections, counts, FTS and watch state, and shares `Batch::attach` with rejoin. `GROUPS_OF_SEGMENT` binds candidate metadata. The equivalent migration trigger reads the destination `files` row.
- **B-E-008 — E2.** `crates/engine/src/jobs/crawl.rs:748–815,993–1008,1073–1150,2149–2175`, `fetch_chunk` and writer dispatch, use 256-row parse chunks, bounded transport, lease renewal and a four-command writer channel. `crates/engine/src/catalog/repository.rs:1293–1358` provides writer ordering and rollback on poisoned-lock recovery.
- **B-E-009 — E2.** `crates/engine/src/catalog/containment.rs:39–84,161–206,299–326,388–469,665–740,752–828` verifies SQLite runtime properties, wraps VFS calls, validates SQLite and companion paths, and checks durability settings. `crates/engine/src/catalog/checkpoints.rs:52–126,155–207` implements background PASSIVE checkpointing, WAL hook, retry, catch-up and close.
- **B-E-010 — E2.** `crates/engine/src/catalog/compact.rs:333–359,452–512,517–587` implements interrupted-compaction recovery, `VACUUM INTO`, validation, sync, reader closure and rollback-capable switching. `crates/engine/src/storage/lifecycle.rs:579–617,645–732` stages Tier B snapshots, checks digest and SQLite integrity, migrates, and replaces SQLite files. `crates/desktop/src/main.rs:16–49` exposes that restore path.

### Query, algorithms and maintenance

- **B-E-011 — E2.** `crates/engine/src/catalog/browse.rs:159–211,241–269,456–501,891–1029,1129–1162`. File paging supports encoded sort positions with file-ID tie breaking, legacy offsets, typed bindings, adaptive walking and time-limited sorting. Policy changes invalidate cursors. Position-based cursors can survive older catalog revisions.
- **B-E-012 — E2.** `crates/engine/src/catalog/threaded.rs:375–430,449–475,556–715`. A temporary writer trigger tracks revision continuity through location and segment maxima. Leaves ordinarily use file keysets. Branches use offsets into cached lists. An absent original list permits continuation into a newer list following permitted growth. The implementation explicitly acknowledges duplicate branches.
- **B-E-013 — E2.** `crates/engine/src/catalog/grouped_list.rs:31–33,175–191,375–479,483–545,619–653,757–824,829–943,977–1000`. Grouped lists materialize up to 10 million files and sort groups and rows. Continuation searches the ID vector using `.position()`, with ordinal skip fallback. Current membership is rechecked for visible files.
- **B-E-014 — E2.** `crates/engine/src/catalog/aggregate.rs:32–43,101–118,150–188,241–257,298–316,330–453,457–546`. Connected aggregate work is rank-limited. Each distinct uncached key can create its own OS thread before admission. Results are cached with 64-entry and nominal 256 MiB eviction thresholds. The newest result is retained even when it exceeds the latter.
- **B-E-015 — E2.** `crates/engine/src/catalog/grouped.rs:10–12,500–616`, `Population::tally`, drops all singleton buckets above one million distinct keys. `crates/engine/src/catalog/threaded.rs:208–219,253–261,698–713` derives branch totals and exactness from retained buckets and revision. `crates/engine/src/catalog/facets.rs:223–310,473–502` uses the same tally infrastructure and separate contextual scans.
- **B-E-016 — E2.** `crates/engine/src/catalog/posted_size.rs:21–61,82–106,184–220,245–331`. Estimated multipart size uses the first part and highest-numbered part. The cache holds up to 16,384 blocks of 1,024 values. Cold misses execute individual prepared queries. Background filling releases and restarts transactions every 1,000 files. `crates/engine/src/catalog/asker.rs:43–85` and `crates/server/src/api.rs:342–369,1815–1816` propagate request abandonment.
- **B-E-017 — E2.** `crates/engine/src/catalog/auto_grouping.rs:196–235,430–507,547–586,598–686`, `crates/engine/src/grouping/subject.rs:20–78,144–205`, `crates/engine/src/catalog/group_removal.rs:273–349,635–715`, `crates/engine/src/catalog/retention.rs:138–180,328–387`, `crates/engine/src/catalog/maintenance.rs:182–269`. Grouping caps candidate sets at 100,000 and repeatedly examines membership. Removal and retention stage work. The final removal path can globally rescan NZB mappings. Subject normalization repeatedly searches and replaces filenames.

### Protocols and reconstruction

- **B-E-018 — E2.** `crates/engine/src/nntp/mod.rs:35–40,543–550,693–695,1025–1065,1104–1166,1520–1558`; `crates/engine/src/nntp/wire.rs:11,162–244`; `crates/engine/src/nntp/xzver.rs:26–80,101–153`; `crates/engine/src/nntp/tests.rs:36–53`. Bounded line/body and decompression handling, compressed-reply validation, 30-second idle reuse, scoped article identifiers and optional advisory counts are present.
- **B-E-019 — E2.** `crates/engine/src/jobs/crawl.rs:255–299,326–386,544–578,761–795`; `crates/engine/src/jobs/header_text.rs:1–62`; `crates/engine/src/jobs/tests.rs:142–164`. Header decoding and contextual marker parsing are active. The fallback at line 279 increments a UTF-8 byte offset by one regardless of the whitespace character's width.
- **B-E-020 — E2.** `crates/engine/src/reconstruction/mod.rs:1–20`, `crates/engine/src/reconstruction/yenc.rs:103–194,211–265`, `crates/engine/src/retrieval/fetch.rs:5–17,98–100,184–194,278–280,347–352`. The decoder uses checked half-open range conversion, bounded output, SIMD decoding, strict part CRC checks and conventional/complemented whole-file CRC checks. MIME and uuencode helpers are used by retrieval.
- **B-E-021 — E2.** `crates/engine/src/nzb/mod.rs:21–28,169–245,254–272,314–335,389–552,756–845,1173–1276`. Input is limited to 192 MiB, 100,000 files and two million segments. UTF-8 is preferred, otherwise Windows-1252. Entity handling is local and explicitly limited. The exporter escapes XML and checks file count, but lacks corresponding document-size and total-segment limits.
- **B-E-022 — E2.** `crates/engine/src/repair/discover.rs:13–18,163–186`, `crates/engine/src/repair/volume.rs:51–101`, `crates/engine/src/repair/solve.rs:10–21,84–109,137–168`, `crates/engine/src/repair/mod.rs:468–485,546–587,645–668`. PAR2 validation uses `rust-par2` primitives, limits total input blocks to 32,768, selects a dense matrix by missing-block count, then applies a separate stripe budget. Recovery space and progress calculations include unchecked arithmetic.
- **B-E-023 — E2.** `crates/engine/src/archives/mod.rs:13–15,71–88,107–175,218–269,306–382,457–515,560–567`. Header-only inspection has entry, path and header bounds. ZIP, TAR and RAR have member parsers. 7z currently receives a synthetic container entry, not a decoded directory.
- **B-E-024 — E2.** `crates/server/src/range.rs:117–158,163–180`, `crates/server/src/sse.rs:289–318,358–383`, `crates/server/src/static_ui.rs:47`. Unsupported, malformed and multiple ranges fall back to full responses. Unsatisfiable ranges remain distinguishable. SSE emits keep-alive comments and hashed assets receive immutable caching.

### Configuration, documentation and qualification

- **B-E-025 — E2.** `crates/desktop/src/app.rs:34–69,95–165,213–241,257–321`, `crates/desktop/src/bootstrap.rs:130–160,184–233,511–536`, `crates/desktop/src/shell_state.rs:36–108`, `crates/desktop/src/shell/view.rs:34–44,155–165`. New names precede corresponding legacy names. Credential-source precedence favors files. Root identity is validated. Cosmetic window state warns and defaults on bad input. exFAT qualification depends on an environment-provided drive.
- **B-E-026 — E2.** `crates/engine/src/settings.rs:11–37`, `crates/engine/src/accounts.rs:393–435`, `crates/engine/src/jobs/schedule.rs:339–358`, `crates/engine/src/storage/backup_upkeep.rs:58–87`, `crates/engine/src/storage/lifecycle.rs:913–935,1185–1200,1327–1354`. Generic settings reads discard deserialization errors. Bandwidth defaults to unlimited. Schedule loading is stricter. Tier A validation checks JSON syntax and selected special cases before restoring raw setting values.
- **B-E-027 — E2.** `crates/engine/src/query/pattern.rs:10–110,157–176`, `crates/engine/src/query/expr.rs:130–175`, `frontend/src/components/queryValidation.ts:64–70`, `frontend/src/components/filterSyntax.ts:66`, `frontend/src/components/RulesReviewView.tsx:90`, `frontend/src/components/queryValidation.test.ts:1–10`. Pattern matching uses bounded tokenization and iterative retry at the latest wildcard. SQL uses bound escaped `LIKE`. UI normalization is shared and tested in source.
- **B-E-028 — E3.** `docs/decisions/ADR-002-acceptance-and-benchmark-budgets.md:3–22`, ADR-003 §§2–5. Documented synthetic measurements through 100M, cold filtered counts of 209–287 seconds in selected cases, historical ingest below 50,000 articles/s, and explicit absence of billion-scale qualification. The cited benchmarks are not current-HEAD reruns.
- **B-E-029 — E3.** `docs/DATA_MODEL.md:5–40`, `docs/ARCHITECTURE.md:23–46`, `docs/decisions/ADR-001-foundation-and-dependencies.md:26–55`, `docs/specifications/PLAN_AMENDMENTS_v21.1.md:7–25,80–104`. The architecture and dependency amendments describe the current direction, while the data-model document concentrates on migrations 8–9 and hybrid schema.
- **B-E-030 — E2.** `crates/engine/examples/bench_unlimited.rs:753–773,1595–1651`, `crates/engine/tests/unlimited_articles_fault_suite.rs:77–91`, `crates/media-worker/src/main.rs:86–151`, `crates/engine/src/reconstruction/mod.rs:3–17`. Hybrid implementation has concrete benchmark/test consumers. Worker self-test operations require an explicit argument.
- **B-E-031 — E3.** Parent-provided Windows 11 verification at this baseline. Rust formatting, workspace binary build and Clippy passed. Parallel Rust test compilation encountered OS error 1455. Serialized compilation encountered MSVC LNK1140 linking `video_stills`. Frontend build passed and Vitest reported 72 failures and 473 passes with a localStorage warning. Traceability and lock audits passed. `cargo deny` was unavailable locally.
- **B-E-032 — E5.** No independent current-baseline fault injection, executed Rust tests, mixed-load measurements, billion-row storage rig, sustained exFAT exercise, WebView2 network trace or query-plan capture was available to this specialist.

---

## 5. Detailed findings

### B-F-001: Restore can reuse a derived Message-ID index from a divergent history

- **Primary audit ID / related IDs:** 06 / 04, 45, 52, 53.
- **Type / severity / confidence / evidence class:** defect / P1 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** DAT-001, NNT-010, ADR-003. Tier B restore and catalog ingestion on all platforms. `partial`.
- **Observed condition:** Restore replaces SQLite files while leaving `message-index`. The opener accepts an existing index when its owner matches and its high-water ID does not exceed SQLite's sequence. These checks do not distinguish two histories descended from the same backup.
- **Expected condition and source of expectation:** ADR-003 requires SQLite authority, rebuildability and Message-ID uniqueness following restore.
- **Evidence references and reproduction steps:** B-E-005, 006, 010. In an isolated test, create a snapshot, advance the catalog, restore the earlier snapshot, populate a different history, then restore a later snapshot from the original history whose sequence is at least the current index watermark. Test lookup of a Message-ID from the restored prefix.
- **Impact, likelihood/exposure and preconditions:** A missing mapping can become a duplicate SQLite article because uniqueness is no longer enforced by SQLite. Requires a divergent restore history or equivalently inconsistent derived state.
- **Root cause or suspected cause:** The owner token identifies catalog lineage. A monotonically increasing ID identifies position within one history. Neither establishes that two prefixes contain identical articles.
- **Simplest recommended remedy:** Generate a fresh index-owner token in the staged database on every Tier B restore, before publication. Ensure the next index open rebuilds from zero.
- **Alternatives and tradeoffs:** Explicitly quarantine the existing derived directory under exclusive ownership. Rotating the staged token avoids making successful restore depend on immediate deletion of large native files.
- **Dependencies, migration/compatibility risks, relative effort:** M. Preserve backup receipt semantics and document that restored live bytes may differ after migration or token renewal.
- **Acceptance criteria and verification procedure:** Exercise same-lineage rewind, divergent replay, forward restore, missing index, damaged index, deleted articles and interrupted rebuild. Assert exact lookup and zero duplicate non-null Message-IDs after subsequent ingestion.
- **Recommended disposition:** `before_dependency`.
- **Counterexample, mitigations, reviewer and disproof outcome:** B reviewed foreign-owner detection, higher-watermark rejection and candidate verification. They address ordinary stale hits and straightforward rewind. Missing mappings in a different prefix remain undetected.
- **Limitations / open questions:** The specific restore sequence was not executed. Separately, single-candidate hash collisions are a theoretical correctness limitation. No collision-based incident is claimed.

### B-F-002: Trigger-bypass segment projection can use the incoming part's date and type instead of the destination file's

- **Primary audit ID / related IDs:** 06 / 09, 21, 49.
- **Type / severity / confidence / evidence class:** defect / P1 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** DAT-*, ING-*, BRW-*. Crawl, rejoin, retention and newsgroup projection. All platforms. `partial`.
- **Observed condition:** `Batch::attach` selects `kind` and date from the incoming candidate. When a stored article is attached to an existing multipart file, `GROUPS_OF_SEGMENT` inserts those values into any newly discovered groups. Migration 14's equivalent trigger takes both values from `files`.
- **Expected condition and source of expectation:** Migration 14 defines `file_groups` as equivalent to authoritative file/location joins. Browse position and retention decisions depend on that equivalence.
- **Evidence references and reproduction steps:** B-E-005, 007, 017. Compare trigger-enabled and fast-path results for an existing multipart file, a part with a different posting timestamp, and an already located article introducing another newsgroup. Repeat through rejoin.
- **Impact, likelihood/exposure and preconditions:** Incorrect dates can alter browse order and retention eligibility. Inconsistent kinds can affect counts and filtering. Requires an existing matched file and a newly projected group.
- **Root cause or suspected cause:** The hand-maintained projection duplicates trigger logic but uses the candidate as its metadata authority.
- **Simplest recommended remedy:** Read kind and date from the destination `files` row in the segment-projection SQL, as the trigger does.
- **Alternatives and tradeoffs:** Carry authoritative metadata in the matched-file cache. This avoids another lookup but introduces additional cache coherence obligations.
- **Dependencies, migration/compatibility risks, relative effort:** M. Existing affected rows may require targeted reconciliation and recounting.
- **Acceptance criteria and verification procedure:** Differentially compare projection rows, counts, FTS membership and watch dirtiness after randomized multipart, cross-post, NZB and rejoin sequences. Require equality with independently recomputed joins.
- **Recommended disposition:** `before_dependency`.
- **Counterexample, mitigations, reviewer and disproof outcome:** B verified that new files and the separate `GROUPS_OF_LOCATION` path generally use consistent metadata. `NOT EXISTS` also prevents overwriting existing group rows. Neither protects the newly added group in the matched-file attachment path.
- **Limitations / open questions:** Frequency and existing catalog incidence are unknown. A wrong retention decision is a credible consequence, not an observed deletion.

### B-F-003: High-cardinality grouping silently drops valid branches and can report incomplete results as exact

- **Primary audit ID / related IDs:** 09 / 06, 21, 53, 57.
- **Type / severity / confidence / evidence class:** defect / P1 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** BRW-*, PRF-*. Thread branches, facets and hierarchy summaries. `partial`.
- **Observed condition:** Once a tally exceeds one million distinct keys, `retain(|_, t| t.files > 1)` removes all singleton keys. Later occurrences start new counts. Repeated threshold crossings can repeatedly scan the entire map.
- **Expected condition and source of expectation:** Exact branch counts and complete grouped results must correspond to the requested population. Any approximation needs explicit representation.
- **Evidence references and reproduction steps:** B-E-015. Construct an isolated population with more than one million distinct values followed by repeats of discarded keys. Compare against an independent aggregate.
- **Impact, likelihood/exposure and preconditions:** Missing branches, undercounted repeated values, misleading exactness and potentially excessive CPU. High-cardinality subjects and filenames are realistic in large groups.
- **Root cause or suspected cause:** A lossy memory-control strategy is embedded in the exact aggregation implementation without completeness propagation.
- **Simplest recommended remedy:** Surface a bounded result or explicit incomplete status at the threshold. Implement exact high-cardinality aggregation through an appropriate spilling or staged strategy where required.
- **Alternatives and tradeoffs:** A sampled or top-frequency result can be useful when clearly distinguished from complete browsing. It cannot transparently replace exact branch enumeration.
- **Dependencies, migration/compatibility risks, relative effort:** L. Requires coordinated engine, API and UI treatment of completeness.
- **Acceptance criteria and verification procedure:** Compare counts, totals, pagination and labels against an oracle for all-unique, skewed and delayed-repeat populations. Measure RSS and threshold-crossing CPU.
- **Recommended disposition:** `before_release`.
- **Counterexample, mitigations, reviewer and disproof outcome:** B verified that the raw matching-file total continues incrementing. That preserves the overall file count but does not recover dropped bucket identities or their earlier counts. Revision equality cannot establish completeness.
- **Limitations / open questions:** Current UI exposure at the threshold and actual workload frequency were not measured.

### B-F-004: Multibyte whitespace can panic the shared binary-subject parser

- **Primary audit ID / related IDs:** 27 / 08, 09, 52.
- **Type / severity / confidence / evidence class:** defect / P1 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** ING-*, NNT-*, NZB exchange. Crawl parsing, NZB preview/import and rejoin. `partial`.
- **Observed condition:** `find_part_marker` uses `name.rfind(char::is_whitespace)` and adds one to the returned byte offset before indexing the UTF-8 string. A multibyte whitespace character makes that offset an invalid character boundary.
- **Expected condition and source of expectation:** Untrusted decoded headers and NZB subjects must either parse or return controlled errors without panicking.
- **Evidence references and reproduction steps:** B-E-019, 021. Exercise a legitimate UTF-8 subject containing multibyte whitespace before a filename and a trailing bracket counter, without a yEnc keyword. Include RFC 2047-decoded equivalents.
- **Impact, likelihood/exposure and preconditions:** Affected crawl parse tasks can fail fatally and encounter the same subject on retry. NZB processing and rejoin share the parser. This is a localized availability problem.
- **Root cause or suspected cause:** A character-oriented delimiter search is followed by a byte-width assumption.
- **Simplest recommended remedy:** Use a character-aware split or advance by the delimiter's `len_utf8()`.
- **Alternatives and tradeoffs:** Restrict the delimiter to ASCII only if deliberately changing the accepted grammar. Character-aware splitting better preserves current intent.
- **Dependencies, migration/compatibility risks, relative effort:** XS. Preserve existing bracket and parenthesis behavior.
- **Acceptance criteria and verification procedure:** Add Unicode whitespace cases and arbitrary valid UTF-8 no-panic property tests for the common parser. Verify crawl and NZB handling remain controlled.
- **Recommended disposition:** `fix_now`.
- **Counterexample, mitigations, reviewer and disproof outcome:** B traced decoded headers through `classify_subject`, `parse_candidate` and `fetch_chunk`. The blocking-task join converts the panic into a fatal fetch result. It does not isolate the malformed row. No whole-process crash is claimed.
- **Limitations / open questions:** No runtime reproduction was permitted.

### B-F-005: Thread branch pagination can silently cross reordered snapshots during crawls

- **Primary audit ID / related IDs:** 21 / 04, 09, 45.
- **Type / severity / confidence / evidence class:** defect / P1 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** BRW-*, previous F-004, PR #78/#81 behavior. `partial`.
- **Observed condition:** Branch cursors store revision, policy and offset. If the original cached list is gone and growth is permitted, the implementation obtains another list and applies the old offset to it.
- **Expected condition and source of expectation:** F-004's acceptance criterion requires uninterrupted paging without duplicate or skipped unchanged rows. The threaded browsing comments also describe continuation from the original list.
- **Evidence references and reproduction steps:** B-E-011–015. Page branches sorted by count or latest date. Advance a crawl, reorder branches, evict or replace the original aggregate, then request the next page.
- **Impact, likelihood/exposure and preconditions:** Duplicated and omitted branches during normal concurrent crawling. Reordering is particularly relevant to count and date sorts.
- **Root cause or suspected cause:** An ordinal is meaningful only for its originating ordered snapshot. Aggregate retention is shorter than the potential cursor lifetime.
- **Simplest recommended remedy:** Bind continuation to an immutable list generation. If that generation is unavailable, return an explicit refresh condition and restart coherently.
- **Alternatives and tradeoffs:** A branch keyset avoids ordinal drift on stable labels. Mutable orderings still require a snapshot or documented weaker semantics.
- **Dependencies, migration/compatibility risks, relative effort:** M–L, assessed **L**. Coordinate cursor format, frontend recovery and aggregate retention.
- **Acceptance criteria and verification procedure:** Exercise ten-page traversals with concurrent commits, cache eviction, process restart, policy changes, NZB imports, rejoin and automatic grouping. Check identity completeness and duplication against the chosen snapshot contract.
- **Recommended disposition:** `before_release`.
- **Counterexample, mitigations, reviewer and disproof outcome:** B verified that normal file keysets and retained branch snapshots address the common case. The explicit fallback at `threaded.rs:641–657` preserves the defect. Revision growth is inferred from maximum IDs, and NZB inserts can also satisfy that condition.
- **Limitations / open questions:** Frontend deduplication could hide some duplicates. It cannot reconstruct omitted identities. Current integration behavior was not executed.

### B-F-006: Aggregate admission and cache accounting leave total resource consumption unbounded

- **Primary audit ID / related IDs:** 09 / 04, 21, 53, 57.
- **Type / severity / confidence / evidence class:** design_risk / P1 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** PRF-*, ADR-002 resource budgets. Aggregate manager, grouped lists, facets and posted-size filling. `partial`.
- **Observed condition:** A distinct key creates a native thread before the connected-job limit applies. Waiting threads retain their closures and inputs. The newest cache entry can exceed 256 MiB. Grouped lists materialize up to ten million files and sort before the result size is measured.
- **Expected condition and source of expectation:** ADR-002 requires bounded queues and a 1 GiB peak-engine target for its 1M local workload. A connected-reader count alone does not bound process resources.
- **Evidence references and reproduction steps:** B-E-013–016, 028. Measure distinct, concurrently requested searches, abandoned requests, high-cardinality branches and overlapping grouped-list calculations.
- **Impact, likelihood/exposure and preconditions:** Native thread pressure, transient heap peaks, memory retention and cancellation latency under distinct requests or large workloads.
- **Root cause or suspected cause:** Admission is applied after thread creation. Cache accounting applies to completed retained objects and excludes in-flight working storage.
- **Simplest recommended remedy:** Bound pending work before spawning, preserve per-key coalescing and introduce a global calculation-memory admission policy. Reject, spill or deliberately stream oversized results.
- **Alternatives and tradeoffs:** A fixed worker pool is simpler to bound. Priority behavior and starvation prevention must be retained.
- **Dependencies, migration/compatibility risks, relative effort:** L. Coordinate blocking execution, query cancellation, compaction closure and UI pending states.
- **Acceptance criteria and verification procedure:** Demonstrate bounded queued jobs, threads, retained bytes and peak RSS under concurrent distinct requests. Verify abandoned work ends and small queries still progress.
- **Recommended disposition:** `before_dependency`.
- **Counterexample, mitigations, reviewer and disproof outcome:** B verified rank limits, cancellation flags, SQLite progress callbacks and eviction. They constrain connected work and many common cases. They leave pre-admission threads and oversized newest results outside the nominal bounds.
- **Limitations / open questions:** No measured exhaustion at HEAD. P1 reflects the resource-control gap and potential systemic impact, not a reproduced outage.

### B-F-007: PAR2 repair admits dense matrices far beyond the separate stripe-memory budget

- **Primary audit ID / related IDs:** 08 / 09, 27, 53.
- **Type / severity / confidence / evidence class:** design_risk / P1 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** MRC-*, PRF-*. PAR2 repair execution. `partial`.
- **Observed condition:** Discovery permits 32,768 input blocks. `choose_rows` constructs and inverts a square matrix sized by the number of missing blocks before stripe allocation. No comparable matrix budget is visible. Recovery byte multiplication and progress addition also use unchecked arithmetic.
- **Expected condition and source of expectation:** Repair should remain within declared resource limits and reject unsupported work before expensive allocation or calculation.
- **Evidence references and reproduction steps:** B-E-022. Use synthetic valid repair sets with increasing missing-block counts. Evaluate resource estimates and cancellation before executing large cases.
- **Impact, likelihood/exposure and preconditions:** Quadratic matrix storage and potentially cubic elimination dominate large repairs. At the maximum, a dense 16-bit coefficient matrix alone represents approximately 2 GiB, excluding inversion and other buffers. Requires enough recovery data to reach solving.
- **Root cause or suspected cause:** The stripe budget covers reconstruction buffers but does not include equation solving. The input-block cap is a format-scale bound.
- **Simplest recommended remedy:** Introduce checked admission estimates for matrix, inversion workspace, stripe floor and disk requirements. Return a controlled resource-pressure result when unsupported.
- **Alternatives and tradeoffs:** A different solver or blockwise algorithm requires separate interoperability and performance evidence. Admission control is the lower-risk first step.
- **Dependencies, migration/compatibility risks, relative effort:** M. Coordinate repair planning, progress reporting and cancellation.
- **Acceptance criteria and verification procedure:** Verify bounded rejection before allocation, controlled arithmetic overflow behavior, cancellation during solving and successful recovery of supported fixtures with final digest checks.
- **Recommended disposition:** `before_release`.
- **Counterexample, mitigations, reviewer and disproof outcome:** B checked block limits, volume selection, packet validation, available-disk checks and the 128 MiB stripe budget. None bounds the preceding dense solve.
- **Limitations / open questions:** The installed dependency's internal allocation behavior was not independently profiled. The 2 GiB figure is arithmetic for a dense 16-bit representation, not measured RSS.

### B-F-008: NZB bare-ampersand handling repeatedly scans the remaining attribute

- **Primary audit ID / related IDs:** 08 / 09, 27.
- **Type / severity / confidence / evidence class:** defect / P2 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** NZB import, preview and supplemental exchange. `partial`.
- **Observed condition:** For each ampersand, `unescape_xml` searches the entire remaining suffix for a semicolon. It only subsequently checks the ten-character entity-name limit. Attribute size is checked after decoding.
- **Expected condition and source of expectation:** Bounded import limits should also bound parsing effort proportionately to input length.
- **Evidence references and reproduction steps:** B-E-021. Compare parsing time for increasing amounts of valid tolerated bare-ampersand attribute text using bounded synthetic fixtures.
- **Impact, likelihood/exposure and preconditions:** Worst-case quadratic scanning before a 4,096-byte field rejection. Large accepted document envelopes increase the potential cost.
- **Root cause or suspected cause:** Unbounded lookahead despite a fixed maximum entity-name length.
- **Simplest recommended remedy:** Restrict lookahead to the maximum accepted entity length plus terminator, and enforce the decoded-size bound incrementally.
- **Alternatives and tradeoffs:** Keep quick-xml and the compatibility adapter. Strict XML-only handling would reject documents intentionally supported today.
- **Dependencies, migration/compatibility risks, relative effort:** S. Preserve legitimate named and numeric references, legacy encodings and bare ampersands.
- **Acceptance criteria and verification procedure:** Demonstrate approximately linear scaling, early oversized-field rejection, unchanged valid entity decoding and no external entity resolution.
- **Recommended disposition:** `before_release`.
- **Counterexample, mitigations, reviewer and disproof outcome:** B verified the overall byte limit and local entity resolver. They prevent unlimited document size and external expansion but do not eliminate repeated suffix scans.
- **Limitations / open questions:** Runtime latency and parser allocation behavior were not measured.

### B-F-009: NZB export can produce documents the same application refuses to import

- **Primary audit ID / related IDs:** 08 / 06, 09, 21.
- **Type / severity / confidence / evidence class:** defect / P2 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** NZB interchange and catalog portability. `partial`.
- **Observed condition:** Export limits unique file count, accumulates XML in a `String`, and reads each file separately. It does not enforce the importer's document-byte or aggregate-segment limit.
- **Expected condition and source of expectation:** An exported exchange document should comply with the advertised import envelope or explicitly identify that it exceeds supported limits.
- **Evidence references and reproduction steps:** B-E-021. Select otherwise valid files whose combined segment count or escaped XML size exceeds the corresponding import cap.
- **Impact, likelihood/exposure and preconditions:** High memory consumption and failed round trips for large multipart selections. Separate readers can also observe different revisions during long exports.
- **Root cause or suspected cause:** Export and import have separate size policies and different transaction boundaries.
- **Simplest recommended remedy:** Check aggregate segment count and encoded bytes incrementally. Return an explicit limit result before constructing an oversized response.
- **Alternatives and tradeoffs:** Split into independently valid NZBs or support streaming export. Streaming alone does not solve importer compatibility.
- **Dependencies, migration/compatibility risks, relative effort:** M. Define snapshot consistency, password metadata and partial-report behavior.
- **Acceptance criteria and verification procedure:** Boundary round trips at and above file, byte and segment limits, including heavy XML escaping and concurrent catalog updates.
- **Recommended disposition:** `before_release`.
- **Counterexample, mitigations, reviewer and disproof outcome:** B verified deduplicated IDs, per-file reader release and XML escaping. These improve ordinary export behavior without enforcing the missing aggregate bounds.
- **Limitations / open questions:** Other downstream request limits may reduce practical exposure. They do not constrain the engine export function itself.

### B-F-010: Repeated multipart families and popular grouping keys can monopolize the catalog writer

- **Primary audit ID / related IDs:** 09 / 06, 21, 53, 57.
- **Type / severity / confidence / evidence class:** optimization / P2 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** ING-*, PRF-*. Crawl ingestion and automatic grouping. `implemented_unverified`.
- **Observed condition:** Multipart matching scans in-memory family members until it finds a missing part, loads existing parts per candidate file, and inserts new family members at vector position zero. Regrouping expands each touched key and queries membership per file while holding the writer.
- **Expected condition and source of expectation:** The architecture describes short, cooperative writer transactions and high-throughput ingestion.
- **Evidence references and reproduction steps:** B-E-007, 008, 017. Benchmark repeated filename/sender pairs with identical part positions, numerous incomplete generations, popular group keys and unrelated concurrent short writes.
- **Impact, likelihood/exposure and preconditions:** For a family of size \(k\), repeated absent matches and front insertions can accumulate \(O(k^2)\) work. A small grouping step can revisit a much larger existing membership.
- **Root cause or suspected cause:** Input batch size limits the number of incoming rows but does not bound family comparisons or affected membership work.
- **Simplest recommended remedy:** Instrument family comparisons, candidate loads, regrouped members and writer hold times. Replace front insertion with a representation preserving newest-first semantics without shifting the full vector.
- **Alternatives and tradeoffs:** A per-part candidate index may reduce scans at additional memory cost. Adopt it only after measuring workload skew.
- **Dependencies, migration/compatibility risks, relative effort:** M. Preserve newest eligible matching, locked memberships, rejection rules and file identity.
- **Acceptance criteria and verification procedure:** Compare identical oracle outputs and writer p95/p99 under normal and skewed fixtures. Demonstrate bounded responsiveness for unrelated short writes.
- **Recommended disposition:** `planned`.
- **Counterexample, mitigations, reviewer and disproof outcome:** B verified the 25,000-record ingest cap, partial filename indexes, family caching, grouping block cap and writer priority. They reduce typical cost but do not remove worst-case work within a transaction.
- **Limitations / open questions:** No measured current-baseline regression or optimal replacement algorithm is established.

### B-F-011: Grouped-list continuation searches the entire ID vector on each page

- **Primary audit ID / related IDs:** 21 / 09, 57.
- **Type / severity / confidence / evidence class:** optimization / P2 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** BRW-*, PRF-*. Grouped-list browsing. `implemented_unverified`.
- **Observed condition:** `GroupedList::after` searches `self.ids.iter().position(...)` on every continuation. The subsequent section lookup uses a partition point, but the ID search is linear.
- **Expected condition and source of expectation:** Architecture documentation describes page-depth-independent indexed browsing. This separate materialized-list path does not provide the same property.
- **Evidence references and reproduction steps:** B-E-013. Measure pages at the beginning, middle and end of one-million and ten-million-file grouped lists.
- **Impact, likelihood/exposure and preconditions:** A deep page costs \(O(n)\) ID comparisons. Traversing an entire stable list with page size \(p\) can cost \(O(n^2/p)\) comparisons.
- **Root cause or suspected cause:** Cursors identify a file, but the cached list lacks a validated positional hint or reverse lookup.
- **Simplest recommended remedy:** Include a generation-bound position hint and verify the ID at that location before using it. Retain a fallback for changed lists.
- **Alternatives and tradeoffs:** A reverse map provides direct lookup at substantial additional memory cost. Avoid adding it indiscriminately to ten-million-row lists.
- **Dependencies, migration/compatibility risks, relative effort:** M. Coordinate with B-F-005 and preserve collapsed-section behavior.
- **Acceptance criteria and verification procedure:** Verify equivalent page identity and near-constant continuation cost across page depth, including expansion changes and stale cursors.
- **Recommended disposition:** `planned`.
- **Counterexample, mitigations, reviewer and disproof outcome:** B verified that the list itself is cached and section resolution is efficient. That does not remove the initial linear ID search.
- **Limitations / open questions:** Real-world page-depth distribution and latency remain unmeasured.

### B-F-012: Tier A restore bypasses typed settings validation and can silently remove configured limits

- **Primary audit ID / related IDs:** 30 / 06, 28, 49.
- **Type / severity / confidence / evidence class:** defect / P2 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** Settings persistence, bandwidth, scheduling and backup policy. `partial`.
- **Observed condition:** Generic settings deserialization returns `None` for invalid saved data. Tier A restoration validates JSON syntax and selected keys, then writes raw effective values. Bandwidth's normal setter validates ranges, while its reader defaults on failure.
- **Expected condition and source of expectation:** Restored operational settings should satisfy the same schema and semantic validation as interactive updates. Missing settings and damaged settings should remain distinguishable.
- **Evidence references and reproduction steps:** B-E-026. Restore isolated bundles containing valid JSON of the wrong type or unsupported numeric values for bandwidth and other typed policies.
- **Impact, likelihood/exposure and preconditions:** A configured resource cap may become unlimited or otherwise change without a visible diagnostic. Different consumers handle the same class of error inconsistently.
- **Root cause or suspected cause:** Storage-level JSON validation is separated from consumer-specific deserialization and range checking.
- **Simplest recommended remedy:** Share typed validation between normal writes, loading and restoration. Return a diagnostic or reject invalid operational state before committing the bundle.
- **Alternatives and tradeoffs:** Preserve warning-and-default behavior for cosmetic state such as window placement. Operational controls require stricter handling.
- **Dependencies, migration/compatibility risks, relative effort:** M. Define migration behavior for known older settings and maintain the existing machine-local exclusions.
- **Acceptance criteria and verification procedure:** Validate wrong-type, unknown-field, out-of-range and legacy settings. Invalid restore must leave prior operational values unchanged or present an explicit documented recovery result.
- **Recommended disposition:** `before_release`.
- **Counterexample, mitigations, reviewer and disproof outcome:** B verified strict schedule loading, backup-policy clamping, predicate validation and excluded machine-local settings. These are useful precedents, but bandwidth settings do not receive an equivalent restore check.
- **Limitations / open questions:** Actual behavior after consuming an unsupported numerical cap depends on downstream governor handling.

### B-F-013: Checkpoint worker teardown can overwrite the state of a newly started worker

- **Primary audit ID / related IDs:** 06 / 27, 53.
- **Type / severity / confidence / evidence class:** design_risk / P2 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** SQLite WAL checkpointing, catalog closure and compaction. `partial`.
- **Observed condition:** `Shared::copy` clears `running` before returning when work is no longer due. `Ended::drop` later unconditionally clears `running`, `copying` and `interrupt` again. A commit between these two operations can start a successor.
- **Expected condition and source of expectation:** `Checkpoints::close` promises the checkpoint thread no longer has the catalog open before returning. State must correspond to the current worker.
- **Evidence references and reproduction steps:** B-E-009, 010. Introduce a deterministic test barrier after the first worker relinquishes `running` and before its teardown guard executes. Trigger another due commit and request closure.
- **Impact, likelihood/exposure and preconditions:** The predecessor can erase the successor's state, allowing overlapping workers or premature closure acknowledgement. The window is narrow but relevant under sustained commits and maintenance.
- **Root cause or suspected cause:** Two independent teardown paths publish ownership state without a worker generation.
- **Simplest recommended remedy:** Make one guarded completion operation own the transition, with a generation or equivalent identity check. Re-evaluate pending work during that transition.
- **Alternatives and tradeoffs:** A persistent checkpoint worker with explicit wake and shutdown messages simplifies lifecycle ownership at the cost of an idle thread.
- **Dependencies, migration/compatibility risks, relative effort:** M. Preserve WAL durability, reader cooperation and retry behavior.
- **Acceptance criteria and verification procedure:** Deterministically exercise the interleaving and verify at most one live worker, accurate interrupt ownership and no open checkpoint connection after closure.
- **Recommended disposition:** `before_release`.
- **Counterexample, mitigations, reviewer and disproof outcome:** B reviewed the single mutex, `state.running` check and shutdown loop. They serialize individual transitions. The old guard executes after the first transition releases the mutex, which leaves the stated interleaving possible.
- **Limitations / open questions:** No observed SQLite corruption. The specific race and downstream failure frequency require execution.

### B-F-014: SQLite VFS native file storage lacks an explicit alignment guarantee

- **Primary audit ID / related IDs:** 27 / 06, 47.
- **Type / severity / confidence / evidence class:** design_risk / P2 / medium / E2.
- **Affected requirements, components, platforms and implementation maturity:** SQLite native VFS adapter on supported Rust targets. `implemented_unverified`.
- **Observed condition:** `ContainedFile` stores its delegated native file in `Vec<u8>`. The wrapper casts its buffer to `*mut sqlite3_file` and passes it to the base VFS. The allocation type requests byte alignment.
- **Expected condition and source of expectation:** FFI storage must satisfy the alignment and lifetime requirements of the native object placed in it.
- **Evidence references and reproduction steps:** B-E-009. Review `containment.rs:177–206,416–430` against the supported native VFS layouts and run an instrumented alignment/lifetime test in a separately authorized environment.
- **Impact, likelihood/exposure and preconditions:** An unsuitable allocation can violate native object alignment requirements. Common allocators usually provide stronger alignment in this size range, reducing observed likelihood.
- **Root cause or suspected cause:** Native storage requirements are implicit in allocator behavior instead of the Rust allocation layout.
- **Simplest recommended remedy:** Allocate size-checked native storage with an explicitly documented adequate alignment and matching deallocation.
- **Alternatives and tradeoffs:** Use a small native shim to own native file storage if the alignment requirements cannot be expressed reliably in Rust.
- **Dependencies, migration/compatibility risks, relative effort:** S. Preserve VFS method lifetime and close semantics across Windows and Linux.
- **Acceptance criteria and verification procedure:** Document the native alignment requirement, assert valid alignment in tests and exercise opening, WAL, shared memory, failed opens and repeated closure under appropriate instrumentation.
- **Recommended disposition:** `before_release`.
- **Counterexample, mitigations, reviewer and disproof outcome:** B verified native method capture and explicit field destruction. Standard system allocator behavior likely masks the issue on existing hosts. The source still lacks a portable layout guarantee.
- **Limitations / open questions:** No misaligned allocation or memory failure was observed. Platform-specific native alignment remains to be established.

### B-F-015: Windows workspace test linking blocks meaningful baseline qualification

- **Primary audit ID / related IDs:** 54 / 05, 47, 52, 53.
- **Type / severity / confidence / evidence class:** blocker / P1 / high / E3.
- **Affected requirements, components, platforms and implementation maturity:** Workspace verification, engine integration tests and examples on the parent Windows host. `blocked`.
- **Observed condition:** Parent verification reports paging-file exhaustion during parallel compilation and LNK1140 on serialized linking of `video_stills`. Workspace binary build and Clippy passed.
- **Expected condition and source of expectation:** Independent regression verification must be executable before claims about the revised storage, protocol and concurrent query behavior are accepted.
- **Evidence references and reproduction steps:** B-E-003, 030–032. Parent commands were `cargo test --workspace --no-fail-fast` and the corresponding `--jobs 1` invocation under Rust 1.99.1 on Windows 11.
- **Impact, likelihood/exposure and preconditions:** The current host cannot complete workspace test qualification. Multiple high-impact implementation changes lack current execution evidence.
- **Root cause or suspected cause:** Confirmed symptoms are OS commit-memory exhaustion and an MSVC program-database limit. Static native dependencies and broad integration link graphs are plausible contributors. Their relative contribution is unmeasured.
- **Simplest recommended remedy:** Establish a Windows test profile with reduced debug-information generation while retaining assertions and test coverage. Measure link memory and PDB sizes and restore a full successful workspace run.
- **Alternatives and tradeoffs:** Split integration targets or selectively reduce native dependency debug information. Avoid permanently excluding the failing example or assuming serialized compilation is sufficient.
- **Dependencies, migration/compatibility risks, relative effort:** M. Keep a symbol-rich debugging path and preserve existing durability/security configuration. Feature-gating the hybrid coordinator alone will not remove the active RocksDB index dependency.
- **Acceptance criteria and verification procedure:** Clean and incremental workspace test runs complete on the supported Windows host and CI. Record peak committed memory, PDB size, link duration, execution totals and failures. Retain Linux coverage.
- **Recommended disposition:** `fix_now`.
- **Counterexample, mitigations, reviewer and disproof outcome:** B reviewed the successful binary build and Clippy results and the serialized retry. These demonstrate compilation progress but do not establish test execution. The latter retry independently encountered the linker limit.
- **Limitations / open questions:** Parent-supplied results only. No claim that RocksDB alone caused either failure.

### B-F-016: Storage and browsing documentation omits consequential current implementation conditions

- **Primary audit ID / related IDs:** 45 / 04, 28, 46, 49, 57.
- **Type / severity / confidence / evidence class:** unexpected_gap / P2 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** ADR-003, data-model and architecture maintenance. `partial`.
- **Observed condition:** The data-model document concentrates on migration 8–9 and the hybrid schema. Current authority resides in later SQLite migrations and a derived lookup index. Architecture statements about one scan, position-based paging and equivalent projection maintenance omit important exceptions.
- **Expected condition and source of expectation:** ADR-003 and the architecture guide establish the active runtime and its maintenance invariants.
- **Evidence references and reproduction steps:** B-E-002, 004–007, 011–017, 029–030. Compare active writer/reader paths with the data-model headings and architecture descriptions.
- **Impact, likelihood/exposure and preconditions:** Future changes can bypass uniqueness, omit a projection update, misinterpret paging semantics or optimize the unused hybrid path.
- **Root cause or suspected cause:** Runtime architecture advanced substantially faster than the underlying data-model contract.
- **Simplest recommended remedy:** Add a current-schema section covering migration inventory, single-writer uniqueness, derived-index invalidation, projection equivalence, trigger exceptions, maintenance recovery and cursor-family semantics.
- **Alternatives and tradeoffs:** Separate active runtime documentation from hybrid research documentation while preserving reproducible benchmark and fault-test references.
- **Dependencies, migration/compatibility risks, relative effort:** S. Coordinate the final invariant wording with B-F-001–005. Preserve the frozen master-plan file.
- **Acceptance criteria and verification procedure:** A maintainer can identify every authoritative table, derived structure, rebuild trigger, lifecycle owner and pagination consistency rule from the documentation and trace each to implementation.
- **Recommended disposition:** `planned`.
- **Counterexample, mitigations, reviewer and disproof outcome:** B verified current architecture amendments and ADR-003. They resolve the earlier fundamental topology ambiguity. The more detailed storage contract and query exceptions remain incomplete.
- **Limitations / open questions:** Documentation ownership and planned consolidation schedule were unavailable.

---

## 6. Positive assurances and additional technical conclusions

### Storage and concurrency

- **SQLite remains the appropriate authority under the accepted decision.** The current runtime avoids the coordination complexity of two authoritative stores. Historical indexed browsing evidence supports continuing this direction. B-E-001–003, 028.
- **Durability settings are explicitly checked.** The normal configured writer requests WAL, FULL synchronization, foreign keys and untrusted schema, then verifies critical values. Dedicated readers are query-only. B-E-009.
- **Migration numbering is explicit.** Versions 10 and 11 are absent from both the registered list and migration directory. No evidence establishes that two migration files were inadvertently lost. However, `MAX(version)` alone does not validate the complete historical migration set. B-E-004.
- **Compaction is substantive implementation.** Space planning, checked copy creation, synchronization, interrupted-run recognition and rollback paths exist. This closes the former blanket absence-of-VACUUM observation. Power-loss qualification remains separate. B-E-010.
- **The crawl is genuinely decoupled.** Bounded parsing channels and ordered writer ownership are visible in the implementation. Lock poisoning recovery attempts rollback, and long writers allow waiting short operations priority. B-E-008.
- **Projection and indexing generally have deliberate access paths.** `file_groups` has date and reverse-file indexes. Multipart matching uses partial indexes. Policy targets have an index. Blanket recommendations for additional indexes would be premature without actual plans. B-E-005, 007.

### Protocol and OSS fit

| Component | Assessment |
|---|---|
| NNTP | Custom protocol orchestration is justified by scoped numbering, compression handling, fetch governance and malformed-row accounting. Retain simulator and interoperability coverage. |
| yEnc | The project reuses SIMD decoding and CRC libraries while owning range and integrity policy. Checked conversion and strict part CRC behavior are strengths. |
| NZB | quick-xml and encoding_rs provide appropriate foundations. Bound the compatibility adapter and align import/export envelopes. |
| PAR2 | Reuse of `rust-par2` primitives is preferable to replacing the solver infrastructure without evidence. Resource admission remains an application responsibility. |
| Archives | Header-only inspection limits exposure and avoids unnecessary extraction. The 7z path is container-level metadata only. Avoid presenting that capability as complete member enumeration. |
| Grouping | Application-specific evidence, locks, rejections and ordering justify domain code. Optimize repeated work after measuring representative skew. |
| Desktop | Direct wry/tao integration matches the amended decision. WebView2 command-line switches are implementation evidence only, not independent proof of network isolation. |

Supporting evidence: B-E-018–025, 029.

### Complexity and query assessment

| Path | Static worst-case characterization | Important qualification |
|---|---|---|
| `Pattern::matches` | \(O(nm)\) time, \(O(n+m)\) storage for text and pattern | Iterative latest-wildcard retry avoids an unbounded recursive search. SQL `LIKE` remains a separate execution implementation. |
| SQL wildcard filters | Potential population-wide comparison | Implicit leading `%` prevents relying on ordinary prefix seeks. Pattern size and count are bounded. |
| Indexed file browse | Index positioning plus candidates examined | Selective filters may require many chunks. The walk budget can return a continuation before filling a page. |
| Sorted fallback | Potential full eligible-population filtering/sorting | Uses bounded execution time and an interrupt handle. |
| Thread branches | Population scan plus bucket sorting | Cached results reduce repetition. High cardinality currently compromises completeness. |
| Grouped list | \(O(n \log n)\) sorting, \(O(n+g)\) retained working structures | Separate linear continuation search and high transient allocation. |
| Posted-size fill | Up to one prepared size query per cold file | Two-part estimation avoids summing every segment. Estimates can differ for missing or unequal parts. |
| Crawl family matching | Up to quadratic work within a pathological family | Batch caps and ordinary filename distribution mitigate typical cost. |
| Group removal | Staged ordinary work plus potentially large final reconciliation | `restore_nzb_groups` can inspect global NZB mappings, even for a small removal involving surviving files. |
| Retention | Indexed keyset walk, correlated segment counts and protected-file checks | Explicit file/article step limits help, though one highly multipart file can dominate a step. |
| Subject normalization | Repeated full-string searches and replacement can be quadratic | Header and field limits matter. No measured bottleneck is claimed. |

Supporting evidence: B-E-007, 011–017, 027.

### Maintainability and modernization

- Rust edition 2024, explicit unsafe-operation linting, modern async/runtime dependencies and consolidated production TLS selection are material improvements.
- `api.rs` exceeds 3,600 lines, `repository.rs` exceeds 2,400 lines, and `browse.rs` exceeds 1,300 lines. Size alone is not a defect. The strongest extraction boundaries are query admission, cursor semantics, projection maintenance, and typed settings validation.
- `SCHMOOZE_*` compatibility has real call sites and documented migration value. Retain an explicit compatibility inventory and introduce a retirement date only after an owner decision.
- The hybrid coordinator and related modules remain valuable for comparative experiments and fault testing. Distinguish their build and qualification costs from the active Message-ID index before considering feature separation.
- The native C++ shim deliberately pins the exact RocksDB version. This is a useful compile-time safeguard and a maintenance obligation whenever upgrading RocksDB.

Supporting evidence: B-E-003, 025–030.

---

## 7. Cross-domain dependencies and open questions

### Recommended sequencing

| Order | Work | Dependency and exit condition |
|---|---|---|
| 1 | Restore executable Windows test qualification, B-F-015 | First prerequisite for credible regression claims. |
| 2 | Fix subject-parser panic and restore-index identity, B-F-004 and 001 | Independent focused changes with deterministic regression fixtures. |
| 3 | Establish projection and checkpoint correctness, B-F-002 and 013 | Differential projection and controlled lifecycle-interleaving checks before further write optimization. |
| 4 | Define exactness, cursor and resource contracts, B-F-003, 005 and 006 | Align API and UI behavior before optimizing or expanding grouped browsing. |
| 5 | Bound PAR2 and NZB operations, B-F-007–009 | Require resource admission and round-trip coverage before broadening supported workloads. |
| 6 | Consolidate settings and native storage safety, B-F-012 and 014 | Typed restore validation and platform-specific FFI verification. |
| 7 | Measure writer and paging costs, B-F-010 and 011 | Compare equivalent workloads after correctness fixes. |
| 8 | Update architecture contracts, B-F-016 | Record settled invariants and unsupported scale claims. |
| 9 | Revisit hybrid investment | Only where representative storage, read or ingest measurements trigger ADR-003's reopening criteria. |

### Parent reconciliation requests

1. **Storage/recovery owner:** Review Tier B replacement failure windows, including removal of the original WAL and SHM before the staged database rename. The previous files are preserved under backups, but failure between sidecar removal and replacement requires dedicated fault testing. B-E-010. No irreversible-loss claim is established.
2. **Frontend owner:** Reconcile branch-list generation handling, pending/partial indicators and user-visible recovery after cache eviction. Determine whether the UI acknowledges incomplete facet results.
3. **Security/platform owner:** Verify WebView2 network behavior using an isolated Windows trace, including runtime updates and user or system policy overrides. The browser switches alone do not establish the claimed boundary.
4. **Reliability owner:** Verify exFAT drive removal, remount, consent persistence, sidecar behavior, backup publication and compaction under interrupted writes. The existing environment-dependent test can skip.
5. **Build owner:** Attribute peak PDB and link-memory consumption across the Rust engine, native RocksDB, SQLite, compression dependencies and integration targets before removing functionality.
6. **Protocol owner:** Confirm intended support for 7z member listing, nonstandard NZB encodings, complemented whole-file CRC declarations and malformed compressed replies using independent fixtures.

### Architectural feasibility

ADR-003 provides useful comparative evidence, including indexed page timings through 100M synthetic articles. It does not establish the following:

- One-billion-article production operation.
- Time to rebuild a missing Message-ID index on a very large catalog.
- Sustained writable-catalog responsiveness during approximately 15 or more productive network connections plus concurrent grouped browsing.
- Bounded WAL growth under long-lived readers and repeated aggregate calculations.
- Steady-state removal, retention and compaction while ingestion remains active.
- Windows native-link feasibility across all supported development hosts.

The critical architectural experiment is a mixed-load run with durability and containment enabled. Record ingest throughput, writer hold and queue times, browse and cancellation percentiles, WAL growth, checkpoint delay, peak resident and committed memory, disk amplification, index catch-up time and recovery outcomes. Include cold and warm states, realistic multipart skew, cross-posts, high-cardinality grouping and policy filtering.

**Do not reopen the two-authority hybrid design solely because the one-billion-row target is unverified.** The research path duplicates significant publication, policy, removal, lookup and backup machinery. Demonstrated failure of the selected topology under representative conditions is the appropriate decision trigger.

---

## 8. Missing checks and blockers

| Check | Status | Consequence |
|---|---|---|
| Baseline traceability validation | Parent PASS | 401 requirements and 411 matrix checks. Structural consistency does not close the 303 mandatory requirements with no recorded evidence. |
| Dependency lock audit | Parent PASS | 407 Cargo packages and 167 npm entries. No banned dependencies reported. |
| Rust formatting, binary build, Clippy | Parent PASS | Compilation and lint assurance only. |
| Rust workspace tests | **Blocked** | Parallel compile encountered Windows error 1455. Serialized retry encountered LNK1140. |
| Frontend build | Parent PASS | Does not establish browser or interaction correctness. |
| Frontend Vitest | **Failed** | 72 failures, 473 passes. The localStorage warning is evidence of an environment issue, but does not establish the cause of every failure. |
| Frontend dependency audit | Parent PASS | Zero reported vulnerabilities. |
| `cargo deny` | Unavailable locally | CI result required for current baseline assurance. |
| Current-HEAD SQL plans and performance profiles | Unavailable | No measured assertion about missing indexes, saturated writer throughput or actual peak resource usage. |
| Derived-index recovery and projection oracle | Not run | B-F-001 and B-F-002 require prioritized verification. |
| Concurrent cache eviction and cancellation | Not run | PR #78/#81 behavior remains partially established. |
| PAR2 and NZB boundary interoperability | Not run | Resource estimates and failure behavior need execution. |
| exFAT, WebView2 and power-loss qualification | Unavailable | Platform-specific assurances remain limited. |
| Audit artifact checker | Not run | Inline specialist handoff under zero-write instructions. Parent must reconcile IDs and authoritative artifacts. |

**Final specialist assessment:** The architecture decision is substantially stronger than at the previous audit. The most important next work is to restore executable verification and protect the correctness assumptions introduced by the newer optimization paths. The inspected implementation provides credible evidence of progress, but does not support release-level claims of complete aggregation, uninterrupted concurrent paging, restore-safe uniqueness, or billion-article stability.