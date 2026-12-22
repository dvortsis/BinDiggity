# Architecture Contract Index

Authoritative architecture: [USENET_BROWSER_MASTER_PLAN_v21.md](specifications/USENET_BROWSER_MASTER_PLAN_v21.md) (§2–§4, §10, §17).

## Topology
- **Local-first modular monolith** (`crates/engine`) with one engine per private storage root (`engine.lock` OS exclusivity).
- **Unified Interface:** One React/TypeScript frontend (`frontend/`) over one authenticated HTTP/SSE/Range API (`crates/server`) shared identically by the Windows loopback build and the Docker/Unraid WebUI. `crates/desktop` holds two launchers: `bindiggity-app` for a browser, and `BinDiggity.exe` with a WebView2 window on Windows.
- **Mandatory Trust Boundary:** Untrusted media decoding executes in `crates/media-worker` under OS-enforced process/network/FS confinement (`AppContainer` + `JobObject` on Windows; `Landlock` + `seccomp-bpf` + `RLIMIT_*` + `PR_SET_PDEATHSIG` on Linux).

## Phase 1: Decoupled Crawl Pipeline
Header crawling separates network, parsing and SQLite writes so a slow stage cannot stall the others. [Crawl job](../crates/engine/src/jobs/crawl.rs)
- **Fetch:** Up to 16 fetch workers (`max_fetch_workers`, from the resource profile) claim article ranges through `crawl_range_leases` (600 s TTL). A lease is renewed just before commit. A lost lease aborts that commit, and leases are released after commit or on drop.
- **Parse:** The overview callback sends 256-row chunks into a bounded channel drained by a `spawn_blocking` parser.
- **Request size:** Requests start at the profile's `batch_size` and grow up to 10,000 headers while the provider answers within 3 seconds, because many providers take about as long for one header as for thousands.
- **Commit:** Results commit in dispatch order through a single blocking catalog writer fed by a bounded command channel. A batch commits as soon as the writer is free, up to `MAX_INGEST_BATCH = 25_000` rows. A passive WAL checkpoint and crawl-range coalescing run every 32 commits.
- **Store:** `ingest_crawl_subranges` writes one batch per `IMMEDIATE` transaction, after checking the disk reserve. It reads what is already stored once per batch, matches multipart files in memory and writes derived rows directly, with triggers off. A new trigger on `files`, `file_segments` or `article_locations` therefore needs its effect added there. [Crawl ingest](../crates/engine/src/catalog/crawl_ingest.rs)
- **Size:** A crawl over `UNCONFIRMED_CRAWL_LIMIT` (10 million headers) is refused unless the job carries the size the user confirmed. `POST /api/v1/crawls/estimate` returns the size, time and disk estimate. The time uses the speed of earlier crawls from that provider, or a cautious 1,000 headers/s before there is one. A date window becomes an article range by asking several connections for overview dates at guessed positions (`jobs/date_search.rs`), widened by an hour at each end. `stop_at_catalog_bytes` ends a crawl before the next batch once the catalog has reached that size. Catch-up crawls start after the newest range on record; older gaps belong to backward and custom-range crawls.

## Catalog reads at scale
- **Position, not offset:** File pages walk an index of `files` or `file_groups` from the last row shown, so page depth and concurrent crawl commits do not matter. A policy change still expires a cursor. [Browse](../crates/engine/src/catalog/browse.rs)
- **Counts:** One scan per population fills the total, buckets and facets, and is cached. A page never waits for a slow count; it returns `pending`, and `/api/v1/query/summary` delivers the count. [Aggregates](../crates/engine/src/catalog/aggregate.rs)
- **Newsgroup membership:** `file_groups` holds one row per newsgroup and file, from article locations or, for a file without any, from the newsgroups its NZB names. Triggers maintain it. Writers that turn triggers off maintain it themselves.
- **Message-ID index:** `articles.message_id` has no SQL index. Look Message-IDs up through `catalog.messages`, never with SQL. [Message index](../crates/engine/src/catalog/message_index.rs)
- **Removing a newsgroup:** Above 100,000 files, `remove_group_step` takes out ordinary files 20,000 articles at a time, so other writes go on in between. One last transaction decides on shared and protected files. [Removal](../crates/engine/src/catalog/group_removal.rs)
- **Handlers:** Every API handler runs off the async runtime, and reads use the reader pool instead of the writer.

## Phase 2B: Hybrid Hot SQLite / Cold RocksDB Topology
Library and benchmark only. The application does not use it; see [ADR-003](decisions/ADR-003-sqlite-catalog-with-derived-rocksdb-index.md).
- **Hot (SQLite):** `<hot_root>/catalog/catalog.db` keeps the relational, user-visible and policy state (files, sets, groups, policies, jobs) plus the `hybrid_meta` publication row.
- **Cold (RocksDB):** `bindiggity-cold-store` holds high-volume per-article facts in 10 data column families (`cf_mid`, `cf_art`, `cf_loc`, `cf_loc_by_id`, `cf_loc_override`, `cf_art_loc`, `cf_seg`, `cf_art_seg`, `cf_unpromoted`, `cf_stage`) plus `default` for pairing metadata. Every file operation goes through the contained Env (see [SECURITY_MODEL.md](SECURITY_MODEL.md)). [Column families](../crates/cold-store/src/cf.rs)
- **Roots:** The cold root defaults to `<hot_root>/cold`. `BINDIGGITY_COLD_ROOT` may name a disjoint directory on another volume. `validate_cold_root` rejects overlap and redirection, and startup validates an explicit setting. `DualRootConfig.path_slot_mapping` records the RocksDB directory slots. Prefer an OS-level spanned pool so the store stays one directory (slot 0). The runtime does not yet open the cold store from `DualRootConfig`. [Dual root configuration](../crates/engine/src/storage/private_root.rs)
- **Single mutation coordinator:** `HybridCoordinator` is the only owner of the writable cold store. Each batch is applied in three steps under one writer lock. [Coordinator](../crates/engine/src/catalog/hybrid_coordinator.rs)
  1. **Preflight.** Check the catalog UUID, require `batch_id == last_applied + 1`, check the epoch fence, and dry-run the SQLite step in a savepoint that is always rolled back.
  2. **Step A.** Write one synced RocksDB `WriteBatch` holding the caller's mutations, a `cf_stage[batch_id]` record (BLAKE3 digest plus the replayable payload), and `meta:last_applied_batch_id`.
  3. **Step B.** In an `IMMEDIATE` SQLite transaction, CAS-advance `hybrid_meta.last_applied_batch_id`, apply the hot payload and bump `catalog_revision`/`policy_generation`. Publication then commits, re-pins the RocksDB snapshot, swaps the published cut, deletes the stage key and publishes the delta to lookup tickets.
- **Recovery:** Startup reads the single stage, verifies its digest and identity, and replays Step B if SQLite is exactly one batch behind, or clears the stage if the batch was already applied. Gaps, UUID mismatches, multiple stages and corruption fail closed.
- **`PublishedCut`:** The `(catalog_uuid, last_applied_batch_id, catalog_revision, policy_generation)` tuple plus a pinned RocksDB snapshot, both swapped under one latch. Readers use `with_paired_cut`, which opens a deferred SQLite read transaction and checks that its publication row matches the latched cut. It retries up to 3 times, then holds the latch through the first `SELECT` or returns `StaleRevision`. Cold reads never fall back to the live DB. [Published cut](../crates/engine/src/catalog/published_cut.rs)
- **Lookup tickets:** A ticket pins a `base_batch_id` for a worker doing read-then-write lookups. The broker keeps a bounded queue of per-batch deltas (64 batches or 16 MiB by default) and overlays newer deltas onto the requested keys at validation. Eviction, deletions or a non-contiguous batch invalidate older tickets, and `commit_with_lookup` returns `StaleRevision` for an invalidated ticket. [Lookup tickets](../crates/engine/src/catalog/lookup_tickets.rs)
- **Lazy singletons:** An opaque single-part header gets a permanent `file_id` and cold rows only (`cf_unpromoted` browse key, no hot `files` row). It is promoted into `files` when a second part arrives, an NZB references it, or a user acts on it. [Lazy singletons](../crates/engine/src/catalog/lazy_singleton.rs)
- **Policy and retirement:** Policy batches derive post-batch `file_epochs` counts and re-evaluate affected `(file, rule)` pairs under the writer guard. Group retirement is cursor-based and replayable behind one retirement fence. [Hybrid policy](../crates/engine/src/catalog/hybrid_policy.rs) · [Hybrid removal](../crates/engine/src/catalog/hybrid_removal.rs)
- **Backups:** `create_matched_tier_b_backup` captures the SQLite snapshot and an online RocksDB `Checkpoint` at one clean writer boundary. Restore pairs the two in fresh roots and keeps jobs paused until reconciliation. [Matched backup](../crates/engine/src/storage/hybrid_backup.rs)

## Versioned Semantic Contracts vs Operational Defaults
- **Immutable `semantic_version: 1` contracts (NEVER runtime switches):**
  - 3-valued `UNKNOWN` propagation (`TRUE`/`FALSE`/`UNKNOWN`; `NOT UNKNOWN == UNKNOWN`).
  - Nonempty `ALL` and correlated `ANY(A AND B)` over eligible population `E`.
  - Known-empty `NONE` (`TRUE` only when collection is known-empty, `UNKNOWN` when incomplete).
  - Set gate `G` vs explicit member selector `Q`, and hierarchy refinement without requalification (`FIC-040..042`).
  - Typed entity/occurrence identities (`FileId`, `SetId`, `MembershipId`, `LocalCopyId`, `ArticleId`, `EpochId`) serialized as 64-bit decimal strings (`FIC-001`, `FIC-037`).
  - Frozen server-side manifests (`FIC-016`, `FIC-044`) and operation-specific policy matrix (`FIC-024..028`, `FIC-050`).
- **Configurable operational defaults (`PROPOSED_DEFAULT`):** Cache size caps/TTLs, connection limits, scan cadence, prefetch caps, resource profiles, backup schedules, UI density, end-of-set behavior.
