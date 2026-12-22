# ADR-003: SQLite stays the catalog, with a derived RocksDB index for Message-IDs

**Status:** Accepted on measurement, 2026-12-22. Reopen it when one of the conditions in §4 is met.
**Requirements:** `PRD-012`, `DAT-001`, `DAT-013`, `SRL-001`, `SRL-035`. **Finding:** F-003

## 1. Decision

- SQLite remains the only authority for articles, files and everything a user sees.
- One RocksDB database, `<data root>/catalog/message-index`, maps a hash of each Message-ID to its article. It holds nothing that is not in SQLite. The application rebuilds it whenever it is missing, damaged or belongs to another catalog, and checks every hit against SQLite.
- Browsing reads files by position through `file_groups`, one row per file and newsgroup, kept by triggers and by the crawl's batch writer (migration 0014).
- The hybrid store (`HybridCoordinator`, `catalog/hybrid_*`) is not connected to the application. It stays in the repository as a library and benchmark.

## 2. Measurements

`bench_unlimited`, `mixed` profile, batches of 10,000, `synchronous=FULL`, one run each on a 4-core Linux container with 15 GiB of RAM. "Before" is commit `963e867`.

| | Budget | SQLite before, 1M | Now, 1M | SQLite before, 10M | Now, 10M | Hybrid, 10M |
|---|---|---|---|---|---|---|
| Ingest, articles/s | 50,000 | 9,445 | 28,774 | 3,054 | 17,800 | 26,623 |
| Browse p95 | 250 ms | 399 ms | 5 ms | 3,882 ms | 117 ms | 0.9 ms |
| Next page p95 | 250 ms | not measured | 4 ms | not measured | 4 ms | not measured |
| Expand a thread p95 | 300 ms | 718 ms | 8 ms | 7,052 ms | 45 ms | 0.7 ms |
| Remove a newsgroup | none | 14.9 s | 14.6 s | 445 s | 276 s | hidden in 2 ms, space free after 693 s |
| Bytes per article | none | 543 | 526 | 512 | 453 | 150 |
| Peak memory | 1 GiB at 1M | not measured | 150 MB | not measured | 426 MB | at least 4.7 GB |

Read these with care:

- Other work ran on the machine during most runs, including the hybrid run during the 10M run of the new code and the other way round. The ingest and removal rates are therefore low estimates. Only the "SQLite before, 1M" run had the machine to itself.
- The hybrid benchmark lists unidentified single-part posts in posting order. It has no search, filters, other sort orders, sets or hide rules, so its latency is not comparable with the SQLite columns.
- The "now" benchmark sends repeated and cross-posted articles through the crawl's own write path. The older one used `ingest_batch`, which the application never calls.
- Bytes per article include the write-ahead log, which now grows to about 64 MB before it is copied back.
- The corpus is synthetic. No full newsgroup from a live provider was crawled.

## 3. Why not the hybrid store

- The latency budgets, which were the reason for it, are now met at 10 million articles without it.
- Every read path that joins article tables would need a second implementation: search, facets, sets, threads, policies, watches, NZB exchange, downloads and backup.
- Two authoritative stores need a commit protocol between them. A derived index needs only a rebuild.
- It does use a third of the disk space, and that advantage is real.

The ingest target of 50,000 articles/s is not met by either store. What slows SQLite down as it grows is random inserts into the indexes on file name, subject and sender.

## 4. When to reopen this

- A catalog of the size a user really has misses a latency budget in ADR-002.
- Disk space becomes the limit. At about 450 bytes per article, 1 billion articles need about 450 GB, against about 150 GB for the hybrid store. Neither figure was measured at that size.
- Crawling is limited by the catalog instead of by the provider's connection.

## 5. Consequences

- RocksDB stays a build dependency.
- `BINDIGGITY_COLD_ROOT` has no effect, so the Compose files and the Unraid template no longer offer it. Startup still refuses an unsafe value.
- A backup contains `catalog.db` only. After a restore the index is rebuilt on the first write, which takes longer the larger the catalog is.
- SQLite no longer enforces that a Message-ID is unique. The single writer does, through the index.
