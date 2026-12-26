# Specialist C — Performance, reliability and quality audit

## 1. Baseline and scope

| Attribute | Recorded value |
|---|---|
| Owner | C |
| Wave | 1 |
| Audit date | 2026-12-26 |
| Repository | BinDiggity |
| Branch | `main` |
| Baseline | `3e36ea499d30600b1af85a6b314b1fdb1e3bb08e` |
| Previous audit | `1744f77`, 2026-12-22 |
| Execution mode | Solo specialist, read-only static inspection |
| Assigned IDs | 10, 18, 19, 20, 22, 23, 24, 25, 26, 35, 40, 41, 48, 55 |
| Product maturity | Pre-release, active development |
| Working tree | Pre-existing untracked `debug.log` and `frontend/debug.log` |
| Changes made | None |

HEAD was verified at the beginning and end of the inspection. The final read-only Git status showed the two expected untracked files. Git also warned that the user-level ignore file could not be accessed.

### Scope inspected

- Catalog writer scheduling, pooled readers, query cancellation, aggregate workers, checkpoints, compaction, retention, message indexing, grouping and group removal.
- NNTP transport, provider scheduling, crawl planning, leases, job execution, retry and stuck-job handling.
- Download assembly, resumable staging, publication, recovery, PAR2 repair and disk accounting.
- Media retrieval, Range delivery, playback, thumbnail storage, still generation, prefetch and platform worker confinement.
- Backup creation, verification, retention, restoration and startup recovery.
- Desktop startup, tracing, log rotation, self-check operations and server health.
- Threaded browsing, recent regression tests, test infrastructure, CI configuration and recent Git history.

### Method and exclusions

Read-only commands included `git rev-parse`, `git log`, `git --no-optional-locks status`, `rg`, `Get-Content` and `Get-ChildItem`.

No builds, tests, benchmarks, application launches, fault injection, file modifications, report generation, external requests or delegated work were performed. AgentMemory MCP was unavailable. No memory records were written.

E1 observations below are exclusively the Parent-provided results. E2 observations establish source behavior at the baseline. Runtime consequences and unmeasured performance risks are qualified separately.

---

## 2. Summary and previous findings

**Release assessment — blocked pending qualification and remediation.**

The implementation has advanced substantially since December 22. Streamed downloads, resumable staging, separate read connections, asynchronous WAL checkpointing, background aggregation, durable group removal, sandboxed video processing and automated backup support are meaningful improvements.

The most consequential remaining concerns are:

1. Tier B restoration removes live SQLite sidecars before completing replacement.
2. A personal block can race with final download or repair publication.
3. Resumed downloads and legacy assembly can bypass the intended free-space reserve.
4. Aggregate concurrency limits constrain database work while allowing substantially more native worker threads and memory consumption.
5. Large NZB processing remains fully buffered.
6. The current baseline lacks successful Rust and frontend test qualification on the supplied host.

### Finding inventory

| Severity | Count | Temporary IDs |
|---|---:|---|
| P0 | 0 | — |
| P1 | 6 | C-F-001–006 |
| P2 | 8 | C-F-007–014 |
| P3 | 1 | C-F-015 |
| P4 | 0 | — |
| **Total** | **15** | |

No P0 condition was established. Several P1 findings concern credible failure windows with existing mitigations. Their runtime frequency remains unmeasured.

### Previous audit reconciliation

| Prior ID | Current assessment | Evidence and remaining qualification |
|---|---|---|
| F-001 | Substantially addressed, `implemented_unverified` | Streamed staging and large-file tests exist. Interactive whole-file retrieval retains a 128 MiB ceiling. The full 2 GiB RSS case requires an environment override and is Linux-only. C-E-013–015. |
| F-007 | Partially addressed, `partial` | Reader pool, blocking-handler middleware, concurrent jobs and background checkpoints implemented. Aggregate admission, production stream checks and unbounded history remain concerns. C-E-004–009, C-E-019, C-E-023. |
| F-009 | Addressed in production wiring, `partial` | Startup calls reconciliation and verifies publication identity/digests. An ordinary recovery error can terminate reconciliation early. C-E-003, C-E-016. |
| F-010 | Addressed, `implemented_unverified` | Tracing and rotating desktop logs exist. Filename disclosure and rotation-failure behavior require attention. C-E-028–029. |
| F-015 | Substantially addressed, `partial` | Tier B restore command, snapshot validation, migration and round-trip tests exist. Interrupted replacement remains unsafe in a specific WAL state. C-E-025–027. |
| F-016 | Substantially addressed, `implemented_unverified` | Session reuse, bounded article decoding, provider retries, bandwidth control and failure backoff exist. Aggregate transfer memory still needs qualification. C-E-010–015. |
| F-017 | Substantially addressed, `partial` | Shutdown requeue, cancellation and a concurrent-job regression test exist. Synchronous shutdown preparation and already-running blocking work remain outside the nominal join deadline. C-E-012, C-E-023. |
| F-018 | CI configuration addressed, qualification blocked | Linux and Windows matrix and binary prebuild exist. Current local Rust execution is blocked and the frontend suite fails. Current remote CI results were unavailable. C-E-001–002, C-E-030. |
| F-031 | Historical condition retained, `deferred` | Recent application changes have substantially more focused commits and regression tests. The earlier large commit remains historical. No history rewrite recommended. C-E-032. |

The old report's status annotations are historical evidence. They cannot establish current test success at `3e36ea4`.

---

## 3. Per-area coverage

All rows have owner C and applicability `applicable`.

| ID | Area | Maturity | Area disposition | Evidence | Findings |
|---|---|---|---|---|---|
| 10 | Testing and QA strategy | mixed | reviewed_findings | C-E-001–002, 014–015, 030–032 | 006 |
| 18 | Performance and responsiveness | mixed | partial | C-E-003–009, 013, 018–023, 032 | 004, 005, 007, 010, 011, 013 |
| 19 | Scalability and capacity | partial | partial | C-E-005–010, 013, 017, 021–024 | 003, 004, 005, 010, 011, 014 |
| 20 | Resources and scheduling | mixed | reviewed_findings | C-E-004–013, 018–024 | 003, 004, 007, 008, 009, 010, 011, 014 |
| 22 | Retrieval, processing and caching | mixed | reviewed_findings | C-E-013–022 | 003, 005, 007, 008, 009 |
| 23 | Storage lifecycle | partial | reviewed_findings | C-E-013–017, 020–021, 024–029 | 001, 003, 012, 015 |
| 24 | Edge cases and failure modes | partial | reviewed_findings | C-E-010–022, 024–027 | 001, 002, 003, 007, 008, 009, 012, 013 |
| 25 | Resilience and recovery | partial | reviewed_findings | C-E-003–004, 009–017, 023–027 | 001, 002, 003, 010, 012, 013 |
| 26 | Backup and disaster recovery | partial | partial | C-E-025–027, 033 | 001 |
| 35 | Observability and diagnostics | partial | reviewed_findings | C-E-003, 012, 028–029 | 012, 015 |
| 40 | Production readiness | blocked | reviewed_findings | C-E-001–002, 030–033 | 006 |
| 41 | End-to-end consistency | mixed | partial | C-E-003–027, 032 | 001, 002, 003, 005, 007, 008, 009, 013 |
| 48 | Historical regression analysis | mixed | partial | C-E-012, 015, 024, 030–032 | 006, 008, 013 |
| 55 | Temporary implementations | mixed | reviewed_findings | C-E-006, 014, 018, 020–021, 030–034 | 004, 006, 007, 008, 009, 015 |

Partial areas require runtime workloads, platform-specific execution, external evidence or broader historical material. Findings in the table abbreviate the `C-F-` prefix.

---

## 4. Evidence observations

### Baseline and startup

**C-E-001 — E1 — Parent-supplied Rust and repository verification**

Windows 11, Rust 1.99.1, Python 3.15.3, baseline `3e36ea4`.

- `python -B scripts/validate_traceability.py` passed. 401 requirements, 411 checks, zero consistency errors. Of 396 mandatory requirements, 32 met, 61 partial and 303 without evidence.
- `python -B scripts/audit_lockfiles.py` passed. 407 Cargo packages, 167 npm entries and no banned dependencies reported.
- `cargo fmt --check`, `cargo build --workspace --bins` and `cargo clippy --workspace --all-targets -- -D warnings` passed.
- `cargo test --workspace --no-fail-fast` exited 101 during parallel compilation with Windows error 1455.
- Serial retry with `--jobs 1` failed linking `video_stills` with MSVC LNK1140.
- `cargo deny` unavailable locally.

Rust test execution is blocked on this host. These results establish successful build and static checks, without establishing successful Rust tests.

**C-E-002 — E1 — Parent-supplied frontend verification**

Node v26.15.1, Windows 11.

- `npm --prefix frontend run build` passed.
- `npm --prefix frontend run test` failed, 72 failed and 473 passed.
- Parent observed a `localStorage` warning and duplicate React keys `301` and `302`.
- `npm --prefix frontend audit` reported zero vulnerabilities.

The supplied output does not establish that all 72 failures share one cause.

**C-E-003 — E2 — Startup and recovery**

- `crates/desktop/src/app.rs:279–344`, `initialize` starts video-tool checks concurrently with catalog opening, constructs the application and attaches storage before loading providers.
- `crates/engine/src/catalog/repository.rs:847–1039`, `upgrade` supports schema 18, checks space for major migrations and applies outstanding migrations.
- `crates/server/src/api.rs:84–105,130–158`, `AppState::new` and `attach_storage_and_pools` reconcile jobs, install per-file policy checks, reconcile filesystem intents and recover local deletions.
- `crates/server/src/startup.rs:10–56`, `answer_while_starting` provides a temporary startup response.

Startup cost remains sensitive to catalog migration, unfinished publications, digest verification and storage latency. Policy evaluation is installed through a per-file callback in this path.

### Catalog concurrency and capacity

**C-E-004 — E2 — Reader and writer ordering**

- `crates/engine/src/catalog/repository.rs:1190–1251,1293–1354`, `checkout_reader`, `lock`, `handle`, `writer`, `lock_after_others`.
- `crates/engine/src/blocking.rs:9–27`, `waiting`, `lock`.

Long writes wait behind ordinary writers for up to five seconds before joining the ordinary writer path. Writer poison recovery rolls back an open transaction. Reader checkout reserves capacity and uses cancellation-aware waits where an `Asker` exists. Multithreaded Tokio lock waits use `block_in_place`.

**C-E-005 — E2 — WAL checkpoint lifecycle**

`crates/engine/src/catalog/checkpoints.rs:19–125,154–201`, `Shared::committed`, `Shared::run`, `Shared::copy`, `Checkpoints::catch_up`, `stop`.

The implementation uses a separate thread and SQLite connection, passive checkpointing, two-second retries, a four-times-threshold large-log indication and interrupt-based shutdown. The worker clears its running state in two separate places.

**C-E-006 — E2 — Aggregate scheduling and retention**

`crates/engine/src/catalog/aggregate.rs:32–47,101–117,152–188,241–256,320–452,473–546`.

The scheduler admits two ordinary connected computations, or three with a small query. A distinct uncached key creates a native thread before admission. Waiting threads poll at 50 ms. Normal request timeout returns pending while work can continue. The result cache targets 64 entries and 256 MiB, retaining the newest result even if individually oversized. Failure records are keyed separately.

**C-E-007 — E2 — High-cardinality browse structures**

- `crates/engine/src/catalog/grouped_list.rs:31–43,182–190,375–556`, `build`, `arrange`, `Held::held_bytes`.
- `crates/engine/src/catalog/grouped.rs:12,152–160,532–615`, bucket accumulation and size estimates.
- `crates/engine/src/catalog/facets.rs:271–315,352–417,445–486`, `compute`, `group`, `browse_facets`.
- `crates/engine/src/catalog/browse.rs:39–73,1288–1314`, default query budgets and aggregate scheduling.

Grouped lists allow up to ten million files. Grouped aggregation has a one-million-distinct-value ceiling. Building results requires intermediate file rows, identifiers, group maps, ordering vectors and bucket collections. The normal large aggregate wait is 100 ms, with shorter waits when an initial view exists. These waits constrain response delay, without establishing a memory ceiling.

**C-E-008 — E2 — Frontend tree rendering and revisions**

- `frontend/src/components/ThreadedBrowseView.tsx:139–155,258–302,322–363,379–405,528–533`, `dropClosed`, `readAgain`, `catchUp`, `treeRows`, `markBranch`, `LongList`.
- `crates/engine/src/catalog/threaded.rs:17,398–433,556–652`, cursor and aggregate handling.

The UI virtualizes displayed rows and drops closed pages during refresh. Open page data is flattened and indexed again when page or expansion state changes. Recursive selection checks and descendant searches can traverse numerous retained branches. Refresh limits are 2,000 and 5,000 rows per affected read.

**C-E-009 — E2 — RocksDB message index and compaction**

- `crates/engine/src/catalog/message_index.rs:17–18,56–165`, `Messages::begin`, `open`, `find`.
- `crates/engine/src/catalog/crawl_ingest.rs:640–684`, `ingest_crawl_found`.
- `crates/engine/src/catalog/compact.rs:335–358,373–431,452–586`, `finish_interrupted`, `compact_plan`, `compact`, `copy_and_switch`.
- `crates/engine/src/catalog/repository.rs:1083–1115,1141–1183`, reader closure, checkpoint closure, replacement and undo.

Message-index catch-up loops through batches of 50,000 inside an ingest writer transaction. Candidate lookups are independently verified against SQLite. The active message index must be distinguished from the separate optional hybrid cold-tier runtime.

Compaction checks available space, coordinates whole-catalog copies, refuses writes, validates the replacement, closes connections, replaces files and attempts rollback on failure.

### Networking, jobs and retrieval

**C-E-010 — E2 — Crawl throughput and leases**

- `crates/engine/src/jobs/crawl.rs:532–582,748–790,1073–1177,1393–1461,1915–2006,2151–2184`.
- `crates/engine/src/jobs/schedule.rs:34,372–376`.
- `crates/engine/src/jobs/group_crawl.rs:196–244`.
- `crates/engine/src/catalog/crawl_ingest.rs:619–659`.

Crawl planning, fetching and committing overlap. Fetch workers are clamped to 1–16 per crawl with a work window of `2 × workers + 2`, a bounded catalog command channel and ordered publication. Groups-at-once validates 1–20. Leases are renewed and checked before ingest. The ownership check and ingest occur in separate transactions. Malformed ranges and articles outside their recorded subranges are refused.

**C-E-011 — E2 — NNTP safeguards**

- `crates/engine/src/nntp/wire.rs:11–13,67–79,138–155,204–215`.
- `crates/engine/src/nntp/mod.rs:35–41,505–524,592–622,877–905,1021–1075`.
- `crates/engine/src/nntp/governor.rs:194–244,288–324,377–410,439–499`.

Observed limits include a 1 MiB line, 30-second I/O timeout, 30-second idle-session lifetime, 32 MiB overview cap, 120-second overview deadline, and a 64 MiB/500,000-entry provider list cap. Viewer requests can use the hard ceiling while background work honors the soft limit. Reservations, released slots, bandwidth accounting and waiters are explicitly managed.

**C-E-012 — E2 — Stuck jobs, backoff and shutdown**

- `crates/server/src/stuck_jobs.rs:18–30,78–86,153–219,416–546`.
- `crates/server/src/connections.rs:16–33,57–87,153–180,222–233`.
- `crates/server/src/worker.rs:667–675,705–742,758–795,818–915,1389–1407,1568–1653`.
- `crates/server/src/lib.rs:242–295`, `serve`.

Stall patience begins at ten minutes, with restart-based doubling, an additional finishing multiplier and a 30-second cancellation grace. Long catalog writes reset progress timestamps. Provider backoff and job backoff are separate. Shutdown requeues work before waiting up to eight seconds for the runner. Other background stages have additional waits.

**C-E-013 — E2 — Streamed download implementation**

- `crates/engine/src/retrieval/assemble.rs:23–31,78–128,214–254,259–316,319–390,416–451,617–650`.
- `crates/engine/src/retrieval/fetch.rs:12–18,89–104,142–204,290–346`.
- `crates/engine/src/downloads/mod.rs:111–145,170–225`.

Downloads write positional extents, checkpoint periodically, validate conflicting totals, track overlaps, rehash staged content and retry corrupted extents. Download lanes have a 64-lane ceiling and per-lane pipeline depth up to four. Article decoding is capped at 32 MiB. Transfer memory depends on active articles and concurrency.

The 256 MiB free-space reserve is enforced through the first size declaration. A resumed stage supplies an existing size. Legacy append writes use a separate path.

**C-E-014 — E2 — Interactive retrieval and partial reads**

- `crates/engine/src/retrieval/mod.rs:23–27,125–146,229–235,309–314`.
- `crates/engine/src/retrieval/reader.rs:16–22,30–86,125–185,204–231,236–265,268–325,352–365`.
- `crates/engine/src/media/mod.rs:565–638,708–748`.

Interactive whole-file retrieval is limited to 128 MiB and 16 in-memory lanes. Large declared files use remote article readers. These build a complete segment-reference vector, deduplicate by part, probe layout, share article slots and initiate sequential read-ahead of up to four articles. Cache trimming occurs after completion. `read_start` appends entire articles.

**C-E-015 — E2 — Download and repair regression inventory**

- `crates/engine/tests/large_download_memory.rs:1–6,17–70`, `large_download_peak_memory_is_bounded`.
- `crates/engine/tests/large_downloads.rs:66–115,178–275,365–477,593–623,663–736`.
- `crates/engine/tests/par2_repair.rs:190–216,279–282`.
- `crates/engine/src/repair/mod.rs:700–761`, repair output verification and publication.

The memory test is Linux-only, defaults to 384 MiB, uses 20 simulated connections and asserts peak process RSS below 256 MiB. The 2 GiB case is opt-in. Resume, missing parts, corruption, overlap, provider fallback, bandwidth and Range cases exist. Manual PAR2 interoperability is ignored.

**C-E-016 — E2 — Publication and recovery**

- `crates/engine/src/storage/intents.rs:299–352,389–515`, `finish`, `unsettled`, `reconcile_intents`, `recover`, `matches_digest`.
- `crates/engine/src/storage/intents/staged.rs:14–15,198–235,379–448,515–612,653–711`.
- `crates/engine/src/storage/tests.rs:240–269`.

The intent manager serializes publishing, syncs staging, records publishing state and verifies the final identity. Non-hard-link recovery verifies size and BLAKE3. Unsettled operations are discovered through staging directories and open database states. An unexpected error returns from the reconciliation loop immediately. Partial retention is 14 days.

**C-E-017 — E2 — Block versus publication ordering**

- `crates/server/src/api.rs:676–709,1946–1951`, `block_file_handler`, `evict_files`.
- `crates/server/src/automation.rs:208–266`, `BlockCleanup::prepare`, `finish`, `delete_blocked_copies`.
- `crates/server/src/worker.rs:455–489,923–946`, cancellation transition locking.
- `crates/engine/src/downloads/mod.rs:204–225`.
- `crates/engine/src/repair/mod.rs:725–751`.
- `crates/engine/src/storage/intents/staged.rs:566–612`.

Downloads and repairs check policy before the final synchronous publication. The personal-block handler captures a pre-change set of local copies. Its inspected path does not acquire the download transition lock. Publication finalization does not reevaluate the policy in its final catalog transaction.

### Media and server

**C-E-018 — E2 — Optional media budgets**

- `crates/engine/src/media/still.rs:18–28,148–183,186–264`.
- `crates/engine/src/media/mod.rs:220–233,353,565–638,827–905,959–980`.
- `crates/engine/src/media/prefetch.rs:21–34,208–239,281–305`.
- `crates/engine/tests/video_stills.rs:163–195,202–229,256–291,321–378`.

Still generation has two semaphore slots, a 20-second operation timeout and an 8,000,000-byte target. Failure memoization has a one-hour duration and 4,096-entry ceiling. Prefetch considers three candidates, a 32 MiB budget, pause, offline, switches, quiet hours and cooldowns. Estimated sizes derive from catalog data. The final prefetch size check occurs after retrieval.

The concurrency regression test aborts waiting requests while two active requests continue.

**C-E-019 — E2 — Range and playback authorization**

- `crates/server/src/api.rs:92–103,1139–1179`.
- `crates/server/src/auth.rs:88–116,675–697`.
- `crates/engine/src/policies/mod.rs:1008–1012`.
- `crates/server/src/range.rs:20–35,301–338,371–479,505–564`.
- `crates/server/src/playback_api.rs:653–713`.

Range delivery has a one-chunk channel, 16 KiB output chunks and 256 KiB read buffers. Production `serve_reader_with_range` passes `None` for the separate timed authorizer. Normal policy checks can invoke a synchronous SQLite callback via `AuthManager`, with a one-second allowed-result cache invalidated by rule changes. Playback checks session and block state during delivery.

**C-E-020 — E2 — Thumbnail store**

`crates/engine/src/media/thumb_store.rs:19–26,151–200,230–249,259–331,336–423`.

The disk cache supports an LRU order, 30-day maximum unused age, delayed touch, bounded thumbnail reads and staged publication. First access scans up to 256 shards, collects metadata into a vector, sorts entries and builds the index while holding the index mutex. Removal failures can leave entries on disk. The default budget is 512 MiB in `media/mod.rs:220`.

**C-E-021 — E2 — Worker and video resource limits**

- `crates/desktop/src/worker_broker.rs:106–135`, `Worker::exchange`.
- `crates/desktop/src/worker_linux.rs:12–15`, process drop.
- `crates/desktop/src/worker_windows.rs:175–201`, `DECODE`, `job`.
- `crates/media-worker/src/linux.rs:40–64`, parent death and resource restrictions.
- `crates/media-worker/src/thumbnail.rs:11–41`.
- `crates/video-job/src/lib.rs:118–136`, memory and CPU limits.
- `crates/desktop/src/video_tools_windows.rs:17–20,67–135,180–208`.
- `crates/desktop/src/video_tools_linux.rs:15–63`.
- `crates/server/src/playback_api.rs:28–39,78–119,180–198,341–365,447–455,653–713`.

Windows image decode has 640 MiB and 15 CPU seconds per process. Video jobs have a 3 GiB per-process ceiling with job-specific CPU limits. Linux uses sealed memory files for in-memory videos. Windows has four retained scratch-copy slots, delete-on-close and startup cleanup. A child can retain its own open copy. Video inspection precedes stream-slot admission.

**C-E-022 — E2 — Request and SSE admission**

- `crates/server/src/api.rs:300–368`, `HANDLERS`, `off_runtime`.
- `crates/server/src/sse.rs:56–134,160–181,250–334`.
- `crates/server/src/auth.rs:15–29,139–156`.
- `crates/desktop/src/app.rs:306–310`.

The handler semaphore has 128 permits. Handlers execute on blocking threads with disconnect notification. Sessions are capped at 32. The production event bus retains 512 events, creates a same-sized subscriber queue and stores subscriber senders in a vector. Disconnected or lagging senders are pruned during publication. The live forwarding task observes dropped response receivers and emits keepalives.

**C-E-023 — E2 — Jobs and grouping history**

- `crates/engine/src/jobs/mod.rs:280–309,338–398,613–691`, `JobStore`.
- `crates/server/src/api.rs:1305–1342,1997–2012`.
- `crates/server/src/worker.rs:490–528,667–675,726–735`.
- `crates/server/src/grouping.rs:13–18,46–76`.
- `crates/engine/src/catalog/auto_grouping.rs:21,196–205,430–504,598–685`.

Job listing materializes all durable jobs with payloads and errors. Group job matching and shutdown requeue call that listing before filtering. Grouping advances a persistent cursor in 5,000-file steps and sleeps approximately the time consumed by a step. Individual automatic sets have a 100,000-file ceiling.

**C-E-024 — E2 — Group removals and retention**

- `crates/server/src/group_removal.rs:23–62,65–153,193–245`.
- `crates/server/src/worker.rs:543–590`.
- `crates/engine/src/jobs/group_crawl.rs:174–193`.
- `crates/engine/src/catalog/group_removal.rs:57–75,565–574,597–712`.
- `crates/engine/src/catalog/retention.rs:328–400,487–606`.

Removal uses a persisted group-to-choice map, asynchronous execution, a five-second response threshold and adaptive batches ranging from 200 to 20,000. The restart path treats any `group_epochs` error as evidence of completed removal and removes the note. Ordinary removal failures also clear the persisted note unless the app is closing.

### Backup, operations and QA

**C-E-025 — E2 — Backup creation and upkeep**

- `crates/engine/src/storage/lifecycle.rs:403–513,526–565,1046–1078,1218–1398`.
- `crates/engine/src/storage/backup_upkeep.rs:21–23,181–217,260–326`.
- `crates/server/src/backups_api.rs:163–214,314–352`.

Tier A uses a consistent database transaction, JSON serialization, staging, sync and hashing. Tier B uses a pinned SQLite snapshot, incremental backup, verification, hashing and receipt recording. Automatic full backups consider jobs and available space. Automatic retention uses receipt order, preserves manual backups and verifies older retained copies. Startup cleanup recognizes temporary Tier A/B files.

**C-E-026 — E2 — Tier B restore replacement sequence**

- `crates/desktop/src/main.rs:16–49`, `restore_tier_b`.
- `crates/engine/src/storage/lifecycle.rs:579–733`, `restore_tier_b_backup`, `stage_snapshot`, `swap_catalog`.

Restore owns an exclusive root, copies the snapshot using a 1 MiB buffer, computes BLAKE3, optionally checks an expected digest, runs `quick_check`, verifies catalog identity, applies migrations and switches the staged database to DELETE journal mode. Existing catalog files are linked or copied into `replaced-catalog-*`. Live WAL and SHM are removed before the final database rename.

**C-E-027 — E2 — Recovery test boundaries**

- `crates/engine/src/storage/lifecycle.rs:1501–1714,1715–1886,1986–2021`.
- `crates/engine/src/storage/backup_upkeep.rs:375–438,490–518`.
- `crates/engine/src/catalog/compact_tests.rs:162–214,268–315,359–474`.

Tests cover backup round trips, rejected snapshots, concurrent writers, damaged backups, cancellation, retention and compaction replacement states. The compaction crash test copies files at named stages and reopens those copies. It does not establish power-loss durability on physical storage. No equivalent interrupted Tier B replacement test was located in the inspected restore suite.

**C-E-028 — E2 — Diagnostics and rotation**

- `crates/desktop/src/logging.rs:11–40,66–102,112–134`.
- `crates/server/src/api.rs:546–565`, `health_handler`.
- `crates/server/src/connections.rs:174–180`.
- `crates/server/src/worker.rs:906–915,1389–1407`.

Logging uses a configurable tracing filter, defaults to info and supports five approximately 5 MB files. Rotation resets the current byte count before renaming. A rename failure other than a missing file returns success, continuing to append. Health reads runtime information and catalog publication metadata. Job identifiers and long-write location diagnostics exist.

**C-E-029 — E2 — Filename disclosure path**

`crates/engine/src/downloads/mod.rs:118–138` returns `ExternalFileConflict(dest_rel_path)` for an unowned or changed destination. `crates/contracts/src/error.rs:27–29` includes that path in its display representation. `crates/server/src/worker.rs:1389–1392` logs the displayed error at warning level.

`docs/requirements/registry.yaml:663–676` identifies SEC-009 as the credential-log requirement. This observation establishes filename exposure in the inspected path. Credential exposure is unproven.

**C-E-030 — E2 — Testing infrastructure**

- `tests/oracle/Cargo.toml:1–12`, `tests/oracle/src/lib.rs:1–2,57–133,212–256`.
- `tests/nntp-sim/Cargo.toml:1–19`, `tests/nntp-sim/src/lib.rs:65–99`.
- `crates/engine/tests/phase6_qualification_suite.rs:56–98,209–210,300–301,392–393,463–481`.
- `crates/engine/src/query/pattern.rs:171–183`, `crates/engine/src/query/tests.rs:350–365`.
- `.github/workflows/ci.yml:60–122,135–160`.

The query oracle depends on contracts and evaluates in-memory predicates independently of engine SQL. The simulator has its own transport implementation. The qualification suite includes a 96-case fixed-seed bounded-parser property test. Query property tests also exist. CI includes Windows and Linux Rust jobs, prebuilt binaries, frontend tests and cargo-deny.

**C-E-031 — E2 — Frontend test environment**

- `frontend/vite.config.ts:6–8`.
- `frontend/src/test-setup.ts:1–4`.
- `frontend/src/App.test.tsx:17–31,63,1112–1142`.
- `frontend/package.json:10–24`.
- `.github/workflows/ci.yml:135–149`.

Vitest uses jsdom and a shared setup that overrides `matchMedia`. `App.test.tsx` contains its own conditional local-storage fallback. CI relies on the runner-provided Node environment in the inspected job. The application test setup and the shared test setup do not provide identical environment preparation.

**C-E-032 — E2 — Regression history**

`git log -n 40 --oneline` and changed-path inspection establish recent changes including:

| Commit | Change | Regression evidence |
|---|---|---|
| `2306575` | Frozen-crawl restart and provider recovery | `crates/server/src/stuck_jobs.rs:416–546`, `crates/server/tests/connection_loss_gate.rs` |
| `7db50ff` | Responsive group removal and crawl UI | `crates/server/src/group_removal.rs:193–245`, `frontend/src/components/NewsgroupsView.test.tsx` |
| `4d6e89e` | Nonblocking NZB export UI | `frontend/src/components/nzbExport.test.tsx:39–101` |
| `2af9c44` | Immediate lists and pending counts | `frontend/src/components/slowLists.test.tsx:39–110`, `crates/engine/src/catalog/browse_tests.rs:543–624` |
| `9fc19a3` | Crawl completion responsiveness | `crates/engine/src/catalog/checkpoints.rs:257–315`, `crates/server/src/api/start_tests.rs` |
| `88c2854` | Worker-test ordering correction | Worker completion synchronization in the recent history |
| `f674d0a` | Slow-list test waits for readiness | `crates/engine/src/catalog/grouped_list_tests.rs` |
| `5f833de`, `bd58001`, `2eb56b6` | Threaded paging, invalidation and retry control | `crates/engine/src/catalog/browse_tests.rs:1270–1340`, `frontend/src/components/ThreadTree.test.tsx:45–156` |
| `d72b3ee` | Crawl progress during competing reads | `crates/engine/src/catalog/asker.rs:232–359`, `crates/engine/src/catalog/browse_tests.rs:625–718` |
| `ccb7df1` | Reopening a previously closed branch | `frontend/src/components/ThreadTree.test.tsx:104–121` |

The history includes PR merges and branch merges. Exact attribution of every change to a separately numbered PR between #70 and #81 was unavailable from the inspected local history alone.

**C-E-033 — E3 — Release status**

`README.md:5` declares pre-release status, no signed installer and no published image. `docs/specifications/PLAN_AMENDMENTS_v21.1.md:25,100–102` records release and evidence work, real-browser accessibility testing and external dependencies including live providers, endurance hardware and signing.

These are documented project statements. External registry and signing status were not independently queried.

**C-E-034 — E2 — Production self-test operations**

- `crates/media-worker/src/main.rs:60–100,138–156`.
- `crates/desktop/src/self_check.rs:17–53,87–117`.
- `crates/desktop/src/worker_broker.rs:106–135`.

Worker diagnostic operations remain compiled into the executable and are gated by `--self-test`. Normal requests reject disabled self-test operations. Desktop self-check uses a temporary data root and exercises startup, sign-in and sandboxed media tools. The targeted source search found no matching `TODO`, `FIXME`, `HACK`, `todo!()` or `unimplemented!()` markers in the inspected production roots.

---

## 5. Detailed findings

### C-F-001: Interrupted Tier B replacement can strand the live catalog without its committed WAL

- **Primary audit ID / related IDs:** 26 / 23, 24, 25, 41.
- **Type / severity / confidence / evidence class:** defect / P1 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** DAT-022, SEC-022, SEC-025. Tier B restore, SQLite WAL, Windows and Linux. `partial`.
- **Observed condition:** `swap_catalog` preserves the existing database and sidecars under a replacement directory, removes the live sidecars, then renames the staged database. A rename failure or interruption between those operations leaves the original live main database without its original WAL.
- **Expected condition and source of expectation:** Restore should leave either the original committed catalog or the validated replacement usable. `lifecycle.rs:581–586` explicitly promises a usable catalog following failure.
- **Evidence references and reproduction steps:** C-E-026–027. Proposed isolated test should create a catalog with committed, uncheckpointed WAL content, interrupt each sidecar-removal and replacement boundary, then restart normally.
- **Impact, likelihood/exposure and preconditions:** Significant recovery risk following a crash, filesystem failure, sharing violation or interrupted restore. Recently committed records can disappear from the ordinary startup view. The preserved copy makes manual recovery possible.
- **Root cause or suspected cause:** Replacement spans multiple filesystem operations without a durable restore transaction or startup recovery state.
- **Simplest recommended remedy:** Checkpoint and validate the old database into a self-contained state before removing sidecars, or implement a durable restore marker with explicit rollback and startup completion.
- **Alternatives and tradeoffs:** A recoverable directory-level swap can simplify ownership but interacts with catalog-adjacent indexes and Windows open handles. Preserve the old catalog until successful reopen.
- **Dependencies, migration/compatibility risks, relative effort:** Storage lifecycle, exclusive-root ownership, SQLite connection management, startup ordering, exFAT and NTFS behavior. L.
- **Acceptance criteria and verification procedure:** Inject errors and termination before and after every filesystem transition. Restart must recover either complete original committed rows or the complete restored snapshot. Verify digest, schema, SQLite integrity and retained rollback copy.
- **Recommended disposition:** fix_now.
- **Counterexample, mitigations, reviewer and disproof outcome:** C reviewed staging verification, optional digest validation, root locking, hard-link/copy preservation and existing rejection tests. They protect against invalid input and preserve recovery material. They do not restore removed live sidecars following a final rename failure. Retained at P1.
- **Limitations / open questions:** No interruption drill was run. Power-loss behavior and volume-specific rename guarantees remain unverified.

### C-F-002: Personal blocking can race with final download and PAR2 publication

- **Primary audit ID / related IDs:** 24 / 22, 23, 25, 41.
- **Type / severity / confidence / evidence class:** security_privacy_risk / P1 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** PRD-008, SEC-025, download publication, PAR2 repair, personal policy and automatic deletion. Both platforms. `partial`.
- **Observed condition:** A download or repair can pass its final permission check, then a block can commit and complete cleanup before the file is published. Cleanup operates on copies captured before the policy change. The new copy was absent from that snapshot.
- **Expected condition and source of expectation:** Personal blocking and the enabled automatic deletion policy should respect the final publication boundary. Existing download comments and `BlockCleanup` describe these guarantees.
- **Evidence references and reproduction steps:** C-E-016–017. Insert an isolated synchronization barrier immediately after final authorization. Complete a block with automatic deletion enabled, release the publisher and inspect both disk and catalog. Repeat for PAR2.
- **Impact, likelihood/exposure and preconditions:** A blocked file can become a finalized local copy after the user has requested blocking. Exposure requires a specific interleaving during completion. Existing application access checks can still deny subsequent retrieval.
- **Root cause or suspected cause:** Policy mutation, local-copy inventory and final publication lack a shared ordering mechanism.
- **Simplest recommended remedy:** Serialize policy changes affecting publication with the existing download transition mechanism. Take the relevant copy snapshot inside the ordering boundary and recheck policy before committing publication.
- **Alternatives and tradeoffs:** Generation-fenced publication and compensating cleanup reduce lock duration but require explicit recovery of interrupted compensation.
- **Dependencies, migration/compatibility risks, relative effort:** Server policy endpoints, engine repair and download publishers, deletion policy, lock ordering. M.
- **Acceptance criteria and verification procedure:** Deterministic race tests must cover block-before-check, block-after-check, block-during-finalization, restart and repair. No newly finalized blocked copy may escape enabled cleanup. Protected and externally modified copies must retain their existing safeguards.
- **Recommended disposition:** fix_now.
- **Counterexample, mitigations, reviewer and disproof outcome:** C traced the download transition read guard, cancel/pause write guards, policy callback, immediate auth block and cache purge. The block handler's inspected path does not participate in that transition lock. Cache eviction cannot remove a later filesystem publication. Retained.
- **Limitations / open questions:** The race was established from ordering, without runtime reproduction. Other policy mutation entry points require the same ordering review.

### C-F-003: Download free-space protection is incomplete for resume, legacy input and concurrent transfers

- **Primary audit ID / related IDs:** 23 / 19, 20, 22, 24, 25.
- **Type / severity / confidence / evidence class:** defect / P1 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** PRD-012, MRC-028, streamed retrieval, staging and resource pressure. Both platforms. `partial`.
- **Observed condition:** The yEnc sink checks its free limit only when the file size is first declared. A resumed stage seeds an existing size and follows the already-known-size branch. Legacy append writes bypass the same check. Concurrent transfers independently sample filesystem free space.
- **Expected condition and source of expectation:** The implementation defines a 256 MiB reserve. PRD-012 and MRC-028 require bounded resource use and accounting for in-flight storage.
- **Evidence references and reproduction steps:** C-E-013, C-E-016. Resume a partially complete file after reducing available space. Repeat with two simultaneous downloads whose combined outstanding bytes exceed remaining capacity, and with legacy multipart input.
- **Impact, likelihood/exposure and preconditions:** Concurrent downloads or reduced free space between attempts can consume the recovery reserve and interfere with catalog commits, WAL growth, backups and other workloads.
- **Root cause or suspected cause:** A per-transfer size admission check is used without a shared outstanding-byte reservation or equivalent recurring validation.
- **Simplest recommended remedy:** Recalculate remaining allocation for every resumed stage, enforce the reserve on legacy appends and coordinate outstanding bytes per storage volume across concurrent publishers.
- **Alternatives and tradeoffs:** Periodic free-space checks are simpler but allow races. Preallocation provides stronger admission where supported, with sparse-file and filesystem compatibility considerations.
- **Dependencies, migration/compatibility risks, relative effort:** Retrieval, partial extents, volume accounting, PAR2 scratch, multiple data volumes. L.
- **Acceptance criteria and verification procedure:** Constrained-volume tests must preserve the configured reserve during concurrent transfers, restart and retry. Inject ENOSPC into writes, sync and publication. Verify durable partial-state consistency and subsequent successful recovery.
- **Recommended disposition:** fix_now.
- **Counterexample, mitigations, reviewer and disproof outcome:** C verified the existing first-part check, positional-write error handling, staged digests and independent catalog reserve. None enforces the same admission rule for an already-declared resumed size or legacy append. Retained.
- **Limitations / open questions:** Physical allocation on compressed, sparse and network-backed filesystems requires platform testing.

### C-F-004: Aggregate admission permits native-thread and working-memory growth beyond query concurrency limits

- **Primary audit ID / related IDs:** 19 / 18, 20, 22.
- **Type / severity / confidence / evidence class:** design_risk / P1 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** PRD-012, ALG-002, ALG-024. Browse, grouped lists, facets and threaded aggregates. `partial`.
- **Observed condition:** Every distinct uncached aggregate key can spawn a native thread. Admission occurs inside that thread. The two/three-slot limit controls connected queries. Timed-out callers can leave computations queued. An individually oversized newest result survives the target cache-byte limit.
- **Expected condition and source of expectation:** PRD-012 requires bounded resource use. The aggregate implementation documents a 256 MiB cache target and controlled concurrent expensive reads.
- **Evidence references and reproduction steps:** C-E-006–008. Generate distinct large queries faster than completion, varying filters and groupings. Measure native thread count, queued keys, RSS, cancellation and response latency.
- **Impact, likelihood/exposure and preconditions:** Rapid filter changes, multiple views or concurrent sessions can accumulate waiting threads, retained query captures and oversized working sets. High-cardinality datasets increase the risk of paging, allocation failures and slow cancellation.
- **Root cause or suspected cause:** Work coalescing is per key. Queue admission and memory accounting occur after expensive resources have already been allocated.
- **Simplest recommended remedy:** Use a fixed worker pool with a bounded priority queue. Coalesce equivalent requests, retire superseded queued keys and define an explicit oversize-result policy.
- **Alternatives and tradeoffs:** Rejecting excess work with pending/retry semantics is simpler. Partitioned or disk-backed aggregation supports larger populations with additional implementation complexity.
- **Dependencies, migration/compatibility risks, relative effort:** Aggregate API, cursor snapshots, pending-count UI and cache invalidation. L.
- **Acceptance criteria and verification procedure:** Demonstrate fixed worker and pending-key ceilings under repeated distinct requests. Verify that cancellation releases queued captures, high-cardinality queries stay within agreed memory budgets and ordinary browsing progresses during large aggregates.
- **Recommended disposition:** before_dependency.
- **Counterexample, mitigations, reviewer and disproof outcome:** C verified same-key sharing, priority admission, cancellation callbacks, HTTP handler permits and cache eviction. The distinct-key spawn precedes admission, and completed request permits become reusable while aggregate threads remain. Retained.
- **Limitations / open questions:** Peak RSS and practical saturation rates at 1M–100M articles have not been measured. The 256 MiB limit is an explicit soft target in current source.

### C-F-005: Large NZB import and export retain complete documents and substantial intermediate representations

- **Primary audit ID / related IDs:** 22 / 18, 19, 20, 41.
- **Type / severity / confidence / evidence class:** design_risk / P1 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** PRD-012, SEC-014. NZB API, engine parser, export and frontend selection. `partial`.
- **Observed condition:** Import and preview extract the complete Axum `Bytes` body. JSON requests additionally deserialize XML text. Engine exports construct a complete XML `String`, and the server embeds it in a JSON response. The 192 MiB input cap applies per document.
- **Expected condition and source of expectation:** Large-document operations should preserve bounded memory and application responsiveness under PRD-012.
- **Evidence references and reproduction steps:** `crates/server/src/api.rs:434–447,3014,3032–3086,3132–3144,3162–3184`, `nzb_document`, `nzb_task`, `export_nzb`. `crates/engine/src/nzb/mod.rs:21–28,390–391,1173–1278`, parser limits and export. C-E-022, C-E-032.
- **Impact, likelihood/exposure and preconditions:** Concurrent large files can hold multiple document-sized allocations, decoded records and serialized output. A theoretical 128 simultaneous 192 MiB input bodies represent 24 GiB of raw input before parsing. This is an arithmetic exposure bound, not a measured workload.
- **Root cause or suspected cause:** The API uses complete-body extraction and complete-document response construction. Background execution improves scheduling without changing document residency.
- **Simplest recommended remedy:** Introduce separate low-concurrency NZB admission with a shared byte budget. Stream raw imports through bounded parsing and provide a streaming XML export response.
- **Alternatives and tradeoffs:** Bounded private temporary spooling can reduce implementation complexity at the cost of disk I/O. Preserve the existing small JSON API for compatibility.
- **Dependencies, migration/compatibility risks, relative effort:** API client, preview reports, cancellation, transactional import semantics and export filenames. L.
- **Acceptance criteria and verification procedure:** Exercise near-limit, malformed and concurrent documents. Measure peak RSS, temporary storage, cancellation latency and browse responsiveness. Validate equivalent imported records and escaped XML output.
- **Recommended disposition:** before_release.
- **Counterexample, mitigations, reviewer and disproof outcome:** C confirmed document, segment, field and file-count limits, background execution and recent export cancellation UI. They constrain input shape and improve interaction. Full document buffering remains present.
- **Limitations / open questions:** No representative NZB memory benchmark was available. The maximum export expansion under real metadata distributions is unknown.

### C-F-006: The baseline lacks successful cross-platform release qualification

- **Primary audit ID / related IDs:** 40 / 10, 41, 48, 55.
- **Type / severity / confidence / evidence class:** blocker / P1 / high / E1.
- **Affected requirements, components, platforms and implementation maturity:** QA-025, mandatory requirement evidence, Rust workspace, frontend and release pipeline. `blocked`.
- **Observed condition:** The Parent encountered Windows paging-file exhaustion followed by an MSVC PDB size failure in serial execution. The frontend suite reported 72 failures. Mandatory evidence is absent for 303 of 396 requirements.
- **Expected condition and source of expectation:** Release qualification requires successful applicable tests, resolved critical failures and traceable evidence. The project CI and release-readiness roadmap establish those obligations.
- **Evidence references and reproduction steps:** C-E-001–002, C-E-030–033. Parent commands and results are recorded in the evidence section.
- **Impact, likelihood/exposure and preconditions:** The present revision cannot be confidently qualified from the available results. Failures affect the ability to validate concurrency, platform-specific behavior and recovery regressions.
- **Root cause or suspected cause:** Windows host and linker resource limitations are directly observed. Node storage compatibility is a plausible contributor to frontend failures. Individual frontend root causes remain unconfirmed.
- **Simplest recommended remedy:** Establish a reproducible test profile that fits Windows linker constraints, execute both OS jobs on the exact revision, standardize the frontend test environment and triage every remaining frontend failure by cause.
- **Alternatives and tradeoffs:** Reduced debug-information CI test profiles can relieve linker pressure while retaining separate diagnostic builds. Test partitioning can improve isolation. Preserve assertions and production durability settings.
- **Dependencies, migration/compatibility risks, relative effort:** Parent, build/release owner, frontend owner, Windows and Linux runners, evidence owners. L.
- **Acceptance criteria and verification procedure:** Record successful complete Rust and frontend runs or explicitly approved individual exclusions. Resolve duplicate-key warnings. Capture cargo-deny, browser accessibility, provider and endurance evidence before claiming the corresponding release gates.
- **Recommended disposition:** fix_now.
- **Counterexample, mitigations, reviewer and disproof outcome:** C reviewed successful builds, formatting, Clippy, lockfile checks, npm audit and the existing matrix. These are valuable independent checks. No successful exact-baseline Rust test execution was supplied, and the frontend failed directly. Retained.
- **Limitations / open questions:** Remote CI status, individual test diagnostics, live-provider results, signing and external image availability were not independently inspected.

### C-F-007: Optional video and prefetch byte targets can be exceeded before validation

- **Primary audit ID / related IDs:** 22 / 18, 19, 20, 24.
- **Type / severity / confidence / evidence class:** defect / P2 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** PRD-012, MRC-028. Still extraction, remote reader, prefetch and network allowances. `partial`.
- **Observed condition:** `read_start` computes an article count using estimated part size, clamps it to at least one and appends entire contiguous article data. `still_input` may choose whole-file retrieval based on declared segment sizes. Prefetch compares actual bytes against its reservation after retrieval.
- **Expected condition and source of expectation:** `MAX_STILL_FETCH` defines an 8,000,000-byte target and `docs/DEPLOYMENT.md:50` describes the first 8 MB. Prefetch defines a 32 MiB budget.
- **Evidence references and reproduction steps:** C-E-014, C-E-018. Use an oversized first article, uneven article sizes and deliberately understated segment byte counts. Record network, decoded and retained bytes separately.
- **Impact, likelihood/exposure and preconditions:** Unusual or inaccurate provider metadata can produce extra network and memory use. The first article alone may exceed the nominal still input target.
- **Root cause or suspected cause:** Size estimation and whole-article granularity are used as enforcement. Actual byte validation happens late.
- **Simplest recommended remedy:** Enforce a cumulative decoded-output limit while accumulating still input and carry optional-purpose byte limits through retrieval. Explicitly account for unavoidable whole-article transport overhead.
- **Alternatives and tradeoffs:** Refuse unusually large optional articles and retain explicit user-initiated retrieval. This can reduce automatic thumbnail availability.
- **Dependencies, migration/compatibility risks, relative effort:** Article reader, prefetch, media eligibility, allowance accounting. M.
- **Acceptance criteria and verification procedure:** Boundary tests at the exact limit, one byte above, oversized first part, variable part sizes and inaccurate metadata. Assert bounded retained input and clearly specified transport overhead.
- **Recommended disposition:** before_release.
- **Counterexample, mitigations, reviewer and disproof outcome:** C checked the article-level 32 MiB cap, ordinary equal-part test, optional-work gates and failure memo. The equal-part case does not exercise overshoot, and the larger article cap permits it.
- **Limitations / open questions:** Confirm whether the product promises a strict transfer ceiling, decoded-prefix ceiling or approximate whole-article budget.

### C-F-008: Cancellation can release still-generation permits while blocking decoder work continues

- **Primary audit ID / related IDs:** 20 / 18, 22, 24, 41, 48.
- **Type / severity / confidence / evidence class:** design_risk / P2 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** PRD-012, sandboxed still extraction and playback inspection. `partial`.
- **Observed condition:** The still semaphore permit belongs to the awaiting future. The actual decode runs in `spawn_blocking`. Dropping an awaiting request releases its permit while a started blocking closure can continue. Playback inspection is performed before generated-stream admission.
- **Expected condition and source of expectation:** The two-still and two-stream limits should accurately constrain the intended active expensive work. The existing implementation comments and tests describe this resource constraint.
- **Evidence references and reproduction steps:** C-E-018, C-E-021–022. `crates/engine/src/media/still.rs:157–182`, `media/mod.rs:959–965`, `crates/server/src/playback_api.rs:180–198,341–365,447–455`. Cancel active decodes after worker launch and immediately request different files.
- **Impact, likelihood/exposure and preconditions:** Rapid scrolling, navigation or cancellation can overlap more decoding processes than expected. Additional memory, process handles and scratch copies may remain active until individual deadlines.
- **Root cause or suspected cause:** The admission permit lifetime follows the request future instead of the actual blocking operation or worker process.
- **Simplest recommended remedy:** Move an owned permit into the blocking closure and retain it through worker termination. Add bounded inspection admission and cancellation-safe cleanup for playback registration.
- **Alternatives and tradeoffs:** Explicit broker cancellation could stop unwanted processes earlier. It requires more lifecycle coordination.
- **Dependencies, migration/compatibility risks, relative effort:** Media coordinator, worker broker, playback engine, Windows scratch ownership. M.
- **Acceptance criteria and verification procedure:** Instrument a blocking fake engine and real sandbox workers. Cancel active requests repeatedly and assert the actual simultaneous decoder count remains within the configured limit. Confirm eventual process and scratch cleanup.
- **Recommended disposition:** before_release.
- **Counterexample, mitigations, reviewer and disproof outcome:** C examined the existing `video_stills` regression. It aborts queued requests, leaving active requests to finish. Platform deadlines and process-drop controls bound duration but do not preserve concurrency accounting after active cancellation.
- **Limitations / open questions:** Actual simultaneous process counts and transient handle retention have not been measured.

### C-F-009: Production Range and converted playback checks lack the separate timed authorization path

- **Primary audit ID / related IDs:** 20 / 18, 22, 24, 41.
- **Type / severity / confidence / evidence class:** design_risk / P2 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** SEC-008, PRD-012, Range reader, playback pump and policy engine. `partial`.
- **Observed condition:** The normal reader Range path passes no timed authorizer. `AuthManager::is_file_blocked` can synchronously invoke pooled SQLite policy evaluation from a stream task. Converted playback uses the same callback. Reader checkout can wait for availability.
- **Expected condition and source of expectation:** The Range implementation provides a 250 ms fail-closed authorizer path and a regression for a stalled authorizer. Streaming and revocation should remain responsive under catalog contention.
- **Evidence references and reproduction steps:** C-E-004, C-E-019. Exhaust readers or delay policy evaluation in a controlled test. Exercise production `media_handler`, converted playback, logout and block while consuming media.
- **Impact, likelihood/exposure and preconditions:** Slow policy evaluation or reader starvation may stall streaming tasks and delay their reaction to revocation or disconnect events.
- **Root cause or suspected cause:** The special timed authorization mechanism belongs to the checked alternate path. The common callback has separate synchronous behavior.
- **Simplest recommended remedy:** Provide a bounded asynchronous authorization primitive for stream paths, retaining fast in-memory revocation checks and fail-closed timeout behavior.
- **Alternatives and tradeoffs:** A generation-aware authorization snapshot can reduce database frequency if every applicable policy mutation invalidates it correctly.
- **Dependencies, migration/compatibility risks, relative effort:** Auth manager, policy engine, request middleware, media pump and reader capacity. M.
- **Acceptance criteria and verification procedure:** Under a stalled production policy callback, demonstrate bounded termination and continued unrelated request progress. Measure delivered bytes after block/logout under backpressure and slow sources.
- **Recommended disposition:** before_release.
- **Counterexample, mitigations, reviewer and disproof outcome:** C verified one-second allowed-result caching, rule invalidation, in-memory blocking, single-chunk buffering and `block_in_place` for contested locks. These reduce exposure. The normal stream still lacks the separate deadline.
- **Limitations / open questions:** No unauthorized post-revocation delivery was demonstrated. This finding concerns latency and cancellation guarantees.

### C-F-010: WAL checkpoint worker retirement can overwrite the state of a replacement worker

- **Primary audit ID / related IDs:** 20 / 18, 23, 25.
- **Type / severity / confidence / evidence class:** defect / P2 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** PRD-012, DAT-022, checkpoint scheduling and compaction exclusion. `implemented_unverified`.
- **Observed condition:** `Shared::copy` sets `running` and `copying` false before returning. The outer `Ended` guard later unconditionally clears those flags and `interrupt` after the connection drops. A commit can start another worker between those operations.
- **Expected condition and source of expectation:** `Checkpoints::close` documents that no worker remains with the catalog open when closure completes. Only the current worker should retire its state.
- **Evidence references and reproduction steps:** C-E-005, C-E-009. `checkpoints.rs:58–95,98–110,185–201`. Pause the old worker after clearing `running`, trigger a threshold-crossing commit, start the next worker and then release the old guard.
- **Impact, likelihood/exposure and preconditions:** Rare overlapping worker retirement can cause duplicate checkpoint attempts, lost interrupt tracking or an incorrect quiescence indication during compaction.
- **Root cause or suspected cause:** Shared state is cleared twice without a worker identity or generation check.
- **Simplest recommended remedy:** Keep worker ownership until final cleanup. Recheck pending work atomically when retiring, or associate state with a worker generation and refuse obsolete cleanup.
- **Alternatives and tradeoffs:** A persistent checkpoint thread with a condition variable simplifies lifecycle ownership at the cost of one resident thread.
- **Dependencies, migration/compatibility risks, relative effort:** Checkpoint hook, catalog closure and compaction. M.
- **Acceptance criteria and verification procedure:** Deterministic retirement-race regression plus repeated checkpoint/compaction stress. Assert at most one active owner, accurate interrupt tracking and closure only after all checkpoint connections close.
- **Recommended disposition:** before_release.
- **Counterexample, mitigations, reviewer and disproof outcome:** C examined the mutex, connection drop order, passive checkpoint semantics and existing long-reader tests. The mutex makes each update individually synchronized. It does not protect the interval between the two retirement updates. No database corruption was inferred.
- **Limitations / open questions:** The interleaving was identified statically. Its practical occurrence and interaction with SQLite file sharing require testing.

### C-F-011: Durable job history is repeatedly materialized in interactive and shutdown paths

- **Primary audit ID / related IDs:** 19 / 18, 20, 25, 41.
- **Type / severity / confidence / evidence class:** design_risk / P2 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** PRD-012, ALG-024, job APIs, removal coordination and shutdown. `partial`.
- **Observed condition:** `JobStore::list` returns the entire ordered durable-job table, including payload and error text. Download listing, general job listing, group matching and shutdown requeue consume the full collection. Some filtering happens afterward.
- **Expected condition and source of expectation:** Active work coordination should scale mainly with active jobs. Interactive history should have explicit page or retention bounds.
- **Evidence references and reproduction steps:** C-E-023. Populate large synthetic histories with few active jobs. Measure list response size, heap use, removal preparation and time before the shutdown join timer begins.
- **Impact, likelihood/exposure and preconditions:** Long-lived installations with many completed jobs incur increasing work even when current activity is low. A shutdown list read occurs while transition coordination is held.
- **Root cause or suspected cause:** One general-purpose history API serves bounded scheduling and unbounded presentation use cases.
- **Simplest recommended remedy:** Add filtered SQL queries for active/running jobs and cursor-based history APIs. Keep required history according to an explicit retention policy.
- **Alternatives and tradeoffs:** Archive or summarize completed jobs if product history requirements permit. Preserve deduplication and audit semantics.
- **Dependencies, migration/compatibility risks, relative effort:** Job store, API DTOs, frontend transfer view, history requirements. M.
- **Acceptance criteria and verification procedure:** With large completed history and fixed active work, verify bounded coordinator allocations and stable active-query work. Validate paging, ordering, cancellation and restart behavior.
- **Recommended disposition:** before_release.
- **Counterexample, mitigations, reviewer and disproof outcome:** C found targeted SQL in claim and automatic-backup checks, showing that bounded queries already exist in some paths. The listed full-history call sites remain.
- **Limitations / open questions:** A complete repository-wide retention-policy analysis was outside this focused check. Current production history distribution is unknown.

### C-F-012: An ordinary startup recovery error can prevent reconciliation of unrelated publications

- **Primary audit ID / related IDs:** 25 / 23, 24, 35.
- **Type / severity / confidence / evidence class:** defect / P2 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** DAT-022, SEC-025, startup publication reconciliation. `partial`.
- **Observed condition:** `reconcile_intents` continues after classified unsafe paths and external conflicts. Other recovery errors return immediately. `attach_storage_and_pools` logs that error and continues startup. Later intent IDs and the orphan sweep are skipped.
- **Expected condition and source of expectation:** The startup implementation explicitly states that one unrecoverable intent should not prevent application startup and should be reported and skipped. Independent recoverable publications should still be processed.
- **Evidence references and reproduction steps:** C-E-003, C-E-016. Arrange multiple pending intents with an early isolated file-read failure followed by a valid publishing operation. Restart and examine final state and pending diagnostics.
- **Impact, likelihood/exposure and preconditions:** A locked, unavailable or damaged staging file can delay unrelated finalization, retain disk residue and leave the user without a complete recovery result.
- **Root cause or suspected cause:** Per-intent file errors and systemic catalog failures share an aborting error path.
- **Simplest recommended remedy:** Separate recoverable per-item errors from fatal storage errors, retain retryable intent state and report aggregate recovery results.
- **Alternatives and tradeoffs:** Refuse further publishing when recovery integrity is uncertain, while keeping safe read-only functionality available.
- **Dependencies, migration/compatibility risks, relative effort:** Intent error taxonomy, startup diagnostics and retry coordination. M.
- **Acceptance criteria and verification procedure:** Multi-intent fault tests must prove that good later operations finalize, failed items remain discoverable and repeated recovery is idempotent. Systemic catalog failures must remain fail-closed.
- **Recommended disposition:** before_release.
- **Counterexample, mitigations, reviewer and disproof outcome:** C confirmed the two special-case recovery branches, startup warning and existing digest checks. General errors still terminate the whole loop.
- **Limitations / open questions:** Exact classification of safe-to-continue errors requires storage-owner review.

### C-F-013: Group-removal recovery can discard an unfinished operation after an unrelated lookup error

- **Primary audit ID / related IDs:** 25 / 18, 24, 41, 48.
- **Type / severity / confidence / evidence class:** defect / P2 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** DAT-022, ALG-024, group removal and scheduler recovery. `partial`.
- **Observed condition:** Startup `resume` clears the persisted removal choice whenever `group_epochs(id).is_err()`. The underlying function returns errors for database failures as well as missing groups. Ordinary removal errors can also clear the note while retaining an in-memory error.
- **Expected condition and source of expectation:** Restart should resume interrupted removals or preserve an explicit recoverable failure. Only confirmed completion or deliberate cancellation should discard durable intent.
- **Evidence references and reproduction steps:** C-E-024. `crates/server/src/group_removal.rs:136–153`, `crates/engine/src/catalog/group_removal.rs:68–75,565–574`. Simulate a temporary catalog lookup error during startup after a partially committed removal.
- **Impact, likelihood/exposure and preconditions:** A partially removed group may remain indefinitely until manual intervention. Restart can lose the original removal choice, including local-copy handling.
- **Root cause or suspected cause:** Missing-group and general lookup failures are represented through the same error condition.
- **Simplest recommended remedy:** Return an explicit optional group lookup or typed missing-group result. Preserve and retry the removal marker on transient failures, with a visible error state.
- **Alternatives and tradeoffs:** Persist a removal state machine with retry limits and user-controlled abandonment. This is more robust for extended maintenance operations.
- **Dependencies, migration/compatibility risks, relative effort:** Schedule settings, group-removal worker, group UI and retention coordination. S.
- **Acceptance criteria and verification procedure:** Test confirmed absence, temporary lookup failure, interrupted stepped deletion, failed local-copy removal and repeated restart. Verify consistent group state and preserved user choice.
- **Recommended disposition:** before_release.
- **Counterexample, mitigations, reviewer and disproof outcome:** C verified restart-success tests, serialization of map updates and preservation when shutdown is detected. Those cases do not cover a lookup failure during resume.
- **Limitations / open questions:** The desired persistence model for ordinary user-remediable deletion errors should be agreed with the group-management owner.

### C-F-014: SSE subscriber bookkeeping and fan-out lack an aggregate connection bound

- **Primary audit ID / related IDs:** 19 / 18, 20, 35.
- **Type / severity / confidence / evidence class:** design_risk / P2 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** PRD-012, SSE event delivery and authentication. `partial`.
- **Observed condition:** `subscribe` pushes a sender into a vector and allocates a subscriber channel sized to the bus capacity. The forwarding task observes disconnection. Sender removal occurs during subsequent publication. A session limit does not independently cap concurrent streams belonging to the same session.
- **Expected condition and source of expectation:** Long-lived subscriptions should have bounded total resources and release their registrations promptly on disconnect.
- **Evidence references and reproduction steps:** C-E-022. Repeatedly open and close authenticated SSE connections while the bus is idle, then publish an event. Measure retained registrations, memory and publication duration.
- **Impact, likelihood/exposure and preconditions:** Reconnect churn can accumulate obsolete registrations until another publication. Numerous active subscribers multiply event cloning and retained payload memory under the event-bus mutex.
- **Root cause or suspected cause:** The bus uses lazy subscriber cleanup and per-channel capacity without a total subscriber admission policy.
- **Simplest recommended remedy:** Use a drop-owned subscription registration or explicit unregister operation, with per-session and global admission limits.
- **Alternatives and tradeoffs:** A bounded broadcast implementation with replay bookkeeping can share payload allocations. Preserve lag and revision-recovery semantics.
- **Dependencies, migration/compatibility risks, relative effort:** SSE API, browser reconnect behavior and session lifecycle. M.
- **Acceptance criteria and verification procedure:** Disconnected subscriber count returns to baseline without requiring publication. Slow clients receive controlled resynchronization. Multiple tabs and reconnect bursts remain supported within defined bounds.
- **Recommended disposition:** planned.
- **Counterexample, mitigations, reviewer and disproof outcome:** C verified the one-chunk HTTP channel, heartbeat, `tx.closed`, lag removal and session ceiling. An ongoing disconnected forwarding task leak was not established. Lazy sender retention and uncapped active fan-out remain.
- **Limitations / open questions:** Normal desktop usage likely involves relatively few subscriptions. Multi-client container deployment needs measurement.

### C-F-015: Diagnostic logs can disclose filenames and exceed the intended rotation budget

- **Primary audit ID / related IDs:** 35 / 23, 24, 55.
- **Type / severity / confidence / evidence class:** security_privacy_risk / P3 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** SEC-009-adjacent privacy controls, filename handling, desktop trace rotation. `partial`.
- **Observed condition:** Logging a displayed `ExternalFileConflict` includes its destination path. The rotation implementation resets its byte counter and silently continues when a rename fails. Repeated failures can cause continued growth.
- **Expected condition and source of expectation:** Operational diagnostics should minimize private content and preserve their documented storage limits. SEC-009 specifically requires credential protection.
- **Evidence references and reproduction steps:** C-E-028–029. Trigger an unowned destination conflict containing a synthetic filename. Separately hold a rotated log file open during repeated threshold crossings.
- **Impact, likelihood/exposure and preconditions:** Private filenames may enter support logs. Persistent rotation failures can consume additional disk space.
- **Root cause or suspected cause:** Raw domain-error display is used directly in operational tracing, and rotation errors are suppressed without maintaining accurate byte accounting.
- **Simplest recommended remedy:** Log structured error classification and job/file identifiers by default. Retain accurate rotation accounting on failure and use bounded retry or safe fallback behavior.
- **Alternatives and tradeoffs:** Explicit opt-in diagnostic detail can improve troubleshooting if users are warned about sensitive metadata. Avoid recording credentials even in verbose modes.
- **Dependencies, migration/compatibility risks, relative effort:** Desktop logging, server failure taxonomy and privacy review. S.
- **Acceptance criteria and verification procedure:** Synthetic credential, subject, filename and Message-ID canaries must be checked across normal failure logs. Repeated rename failures must preserve bounded growth or produce an observable degraded state.
- **Recommended disposition:** planned.
- **Counterexample, mitigations, reviewer and disproof outcome:** C verified that normal job failure handling generates sanitized user-facing messages and logging supports rotation. The raw warning precedes that sanitization. No credential disclosure was established.
- **Limitations / open questions:** Complete tracing coverage, third-party diagnostics, panic output and support-bundle redaction require a separate privacy test.

---

## 6. Positive assurances

The following are static implementation assurances. Runtime qualification remains subject to C-F-006.

| Assurance | Evidence | Qualification |
|---|---|---|
| Large downloads use stream-to-stage assembly and durable extent checkpoints. | C-E-013–016 | Concurrency and reserve limits still require validation. |
| Recovery verifies content and handles non-hard-link publication by size and BLAKE3. | C-E-016 | Real exFAT and interruption testing outstanding. |
| Catalog write scheduling explicitly favors interactive work before repeated long writes. | C-E-004 | No measured latency guarantee or formal starvation proof. |
| Request cancellation and reader reservation have dedicated implementation and regression coverage. | C-E-004, 006, 032 | Detached aggregate admission remains a separate concern. |
| Crawl fetching is decoupled from commits with bounded local work windows and ordered publication. | C-E-010 | Aggregate memory across 20 crawls remains unmeasured. |
| NNTP has explicit protocol, response, timeout, bandwidth and allowance controls. | C-E-011, 013 | No live-provider soak was available. |
| Stuck-job handling uses progress, provider observations, restart backoff and cancellation grace. | C-E-012 | Sustained catalog contention can suppress restart decisions. |
| Thumbnail publication uses staging, size/type checks, disk budget, aging and evidence invalidation. | C-E-018, 020 | First-use directory scanning and concurrent cancellation need qualification. |
| Media processes have OS-level confinement, deadlines and kill/reap behavior. | C-E-021, 034 | Per-process limits do not establish an aggregate resource ceiling. |
| Range responses have bounded transport queues and react to session and block changes. | C-E-019 | Production authorization latency requires C-F-009 validation. |
| Compaction checks the candidate, coordinates replacement and recognizes interrupted states. | C-E-009, 027 | Existing tests model copied filesystem states. Physical power-loss validation remains open. |
| Automatic backup retention distinguishes manual backups and checks retained snapshot integrity. | C-E-025–027 | Tier B replacement still has the identified sidecar window. |
| Query oracle and NNTP simulator are structurally independent of the relevant production implementations. | C-E-030 | Source dependencies alone cannot prove organizational independence or complete behavioral coverage. |
| Recent threaded-view changes include targeted race, stale-cursor, closed-branch and virtualization regressions. | C-E-008, 032 | Parent's failing frontend suite prevents a passing-baseline assertion. |

### Critical journey assessment

| Journey | Static result | Residual risk |
|---|---|---|
| Provider → crawl → catalog | Implemented | Lease check and ingest are separate transactions. Rebuild and writer contention remain unmeasured. |
| Catalog → automatic grouping → browse | Implemented | Large grouping backlogs, aggregate memory and competing query workloads. |
| Browse → threaded continuation | Implemented | Open-branch flattening, high-cardinality expansion and current frontend failures. |
| Browse → Range → native playback | Implemented | Production authorization wait, article overlap and provider latency. |
| Browse → generated playback / still | Implemented | Optional-byte overrun, active cancellation and aggregate process limits. |
| Retrieval → staged download → publication | Implemented | Resume reserve and publication/block ordering. |
| Missing articles → PAR2 repair → publication | Implemented | Shared publication race and manual interoperability qualification. |
| Block/logout → active response revocation | Partially verified | Explicit checks exist. End-to-end timing and concurrent local publication remain open. |
| Backup → restore → startup | Partially verified | Snapshot validation and normal restore exist. Interrupted WAL replacement requires remediation. |
| Group removal → restart → continued maintenance | Partially verified | Durable marker can be cleared on a lookup error. |

---

## 7. Cross-domain dependencies and open questions

### Recommended remediation order

| Order | Work | Findings | Owner dependencies |
|---|---|---|---|
| 1 | Restore reproducible baseline qualification | C-F-006 | Parent, CI/build, frontend |
| 2 | Secure recovery and publication boundaries | C-F-001, 002, 003 | Storage, policy, downloads, repair |
| 3 | Bound expensive concurrent work | C-F-004, 005, 008 | Catalog, server, media, frontend |
| 4 | Correct lifecycle and cancellation gaps | C-F-007, 009, 010, 012, 013 | Catalog, auth, workers, scheduler |
| 5 | Control operational growth and diagnostics | C-F-011, 014, 015 | Jobs, SSE, desktop, privacy |

Test-environment work can proceed alongside the first storage and policy corrections.

### Decisions for Parent reconciliation

1. **Catalog capacity.** Define the supported machine profiles, article distributions, memory budgets and acceptable degraded behavior at 1M, 10M and 100M+ articles. Article count and logical-file count need separate reporting.
2. **Aggregate cache policy.** Decide whether the newest result may exceed the ordinary cache target and what the separate working-set ceiling should be.
3. **Optional media.** Clarify whether the 8 MB still target covers wire bytes, decoded bytes, material passed to FFmpeg, or a combination with a documented whole-article allowance.
4. **Disk reserve.** Establish one volume-level reservation model covering staging, PAR2, Windows scratch, WAL, thumbnail cache, backups and compaction.
5. **Recovery policy.** Define when startup may continue after an individual recovery failure and when publishing must remain disabled.
6. **Backup portability.** Clarify whether an encrypted, independently stored, off-volume backup is a product feature or an operator responsibility. The reviewed backup path writes ordinary JSON/SQLite artifacts into managed storage; native backup encryption and an independent disaster-recovery destination were not established.
7. **Media process capacity.** Count full streams, inspection, keyframe searches, subtitles, image workers and still extraction separately. Four retained Windows scratch slots exist in source. Two 128 MiB video inputs alone do not describe peak scratch use.
8. **Documentation consistency.** `docs/DEPLOYMENT.md:189` retains an older 128 MiB download limitation despite streamed download implementation and large-file test coverage. Coordinate correction with the documentation owner after validation.
9. **Privacy.** Agree on permitted operational metadata and centralized redaction. Avoid treating the verified filename disclosure as proof of credential exposure.
10. **Release claims.** Keep actual CI, signing, published-image and provider qualification status distinct from documented intentions.

### Additional risks requiring measurement

These are E4 hypotheses or incomplete static observations. They have not been promoted to additional defects.

- The synchronous message-index catch-up loop may hold the SQLite writer for a prolonged period after a large index rebuild or restore.
- Automatic grouping can fall behind sustained ingest. Its persistent cursor, 5,000-file steps and proportional sleeps provide throttling without proving a sustainable service rate.
- The long-write exception in stuck-job detection can repeatedly reset progress timestamps during persistent catalog contention. Measure restart behavior with intermittent long writes.
- At the default ten-minute patience, four doublings and finishing multiplier, a continually stalled finishing job can have a nominal patience of approximately 640 minutes. Verify whether this is acceptable for the product.
- Lease ownership renewal and ingest are separate transactions. A sufficiently long intervening wait, large clock jump or ownership reassignment deserves explicit fault testing.
- A full thumbnail index scan allocates and sorts metadata before eviction. Cold-cache startup and first-thumbnail latency under large collections are unknown.
- Thread virtualization controls DOM size. It does not independently bound retained branch data, row reconstruction or recursive selection work.
- Timed shutdown joins begin after synchronous preparation. Runtime shutdown behavior with surviving blocking tasks requires a process-level test.

No deterministic circular lock dependency was established across the inspected writer, reader, checkpoint and compaction paths. This is a narrow static conclusion. The checkpoint retirement race and lengthy waits remain material.

---

## 8. Missing checks and blockers

### Required release qualification

| Check | Current status | Required evidence |
|---|---|---|
| Complete Windows Rust workspace tests | Blocked | Successful exact-revision run after paging/PDB mitigation. |
| Complete Linux Rust workspace tests | Unavailable | Exact-revision CI or controlled Linux runner output. |
| Frontend Vitest suite | Failed | Per-suite root causes and successful rerun. |
| Duplicate React key handling | Open | Stable key regression and warning-free execution. |
| Cargo-deny advisory validation | Locally unavailable | CI results for supported targets at the exact revision. |
| Real browser and accessibility | Unavailable | Playwright, axe-core and keyboard/assistive workflow evidence. |
| Signed Windows distribution | Documented outstanding | Signing and installation verification. |
| Published GHCR image | Documented outstanding | Registry digest and pull/deployment verification. |
| Live-provider endurance | Unavailable | Sanitized representative provider soak results. |
| Requirement evidence | Incomplete | Traceable evidence against the remaining mandatory checks. |

### Performance and reliability workload matrix

The following are proposed follow-up checks. No benchmark results are claimed.

| Workload | Conditions | Measurements |
|---|---|---|
| Catalog scale | 1M, 10M, 100M+ articles with realistic multipart, sender, cross-post and file distributions | Bytes/article, database/index size, WAL growth, startup, rebuild duration and RSS |
| Crawl contention | 1, 4, 10 and 20 concurrent groups with fast and slow providers | Headers/sec, writer wait, commit p50/p95/p99, queue depth, duplicate/missed ranges |
| Aggregate pressure | Distinct filters, facets, grouped lists, rapid cancellation and many open branches | Worker/thread count, pending keys, peak RSS, first-page latency, completion latency |
| Large downloads | 384 MiB, 2 GiB and larger synthetic files, missing and conflicting parts | Peak RSS, throughput, checksum integrity, staging allocation and resume cost |
| Range streaming | Local, remote, sequential, random seeks, stalled provider and slow reader | First-byte latency, article amplification, authorization delay and post-revocation bytes |
| Video processing | Active cancellation, thumbnail scrolling, mixed inspection and playback | Child-process count, committed memory, scratch high-water mark and cleanup latency |
| NZB | Small through 192 MiB input, large export, malformed and concurrent requests | RSS, allocation failures, cancellation, response latency and retained temporary data |
| Recovery | Termination around every intent, compaction, backup and restore transition | Idempotency, committed-row preservation, orphan inventory and repair actions |
| Storage pressure | NTFS, real exFAT, Linux filesystem, disk-full, sharing failures and reconnect | Reserve preservation, error taxonomy, restart behavior and data integrity |
| Soak | Sustained crawl, browsing, grouping, SSE churn, repeated backups and scheduled maintenance | RSS trend, handles, native threads, WAL trend, disk growth and job completion |

Record hardware, filesystem, catalog distribution, durability settings, cold/warm cache state, concurrency, repetitions and percentile distributions. Preserve TLS validation, sandbox restrictions and database durability throughout qualification.

### Fault-injection priorities

- Restore with committed uncheckpointed WAL and a failure between sidecar deletion and replacement.
- Personal block during ordinary and repaired publication.
- Resume after substantial free-space reduction.
- Native aggregate backlog under rapid request changes.
- Active still cancellation after process creation.
- Checkpoint retirement while a replacement worker starts.
- Failed group lookup during persisted removal recovery.
- Multiple interrupted intents with one independently failing operation.
- Abrupt process termination, operating-system crash and physical power loss as separately classified experiments.

### Handoff integrity

- All 14 assigned audit IDs are represented.
- Observation IDs run monotonically from `C-E-001` through `C-E-034`.
- Finding IDs run monotonically from `C-F-001` through `C-F-015`.
- Each finding includes the required specialist template fields.
- No repository files, reports, caches or test artifacts were created or changed.
- No independent execution results were invented.
- The handoff was checked manually. Automated report validation was excluded by the read-only, inspection-only assignment.

**Specialist C conclusion:** The core implementation demonstrates substantial progress in performance architecture and recovery. The current revision should remain pre-release pending resolution of the six P1 findings, targeted concurrency and crash-recovery verification, and successful baseline qualification.