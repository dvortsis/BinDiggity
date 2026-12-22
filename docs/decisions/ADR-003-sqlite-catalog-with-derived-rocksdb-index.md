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

### Growth to 100 million articles

One later run on the same machine, after two unused indexes were dropped and single-part posts left the two name-matching indexes. It ended at 100 million articles. Compilers and tests ran beside it for much of the time, so the store rates are low estimates. Each p95 covers successive pages of one newsgroup.

| | 1M | 10M | 50M | 100M |
|---|---|---|---|---|
| Stored articles/s since the previous step | 42,955 | 33,587 | 28,698 | 26,696 |
| Bytes per article | 426 | 392 | 399 | 401 |
| Newest photos p95 | 2 ms | 15 ms | 8 ms | 11 ms |
| Largest photos p95 | 2 ms | 2 ms | 8 ms | 2 ms |
| Newest unidentified p95 | 2 ms | 4 ms | 7 ms | 4 ms |
| Photos of one sender p95 | 23 ms | 42 ms | 71 ms | 60 ms |
| Search for a common word p95 | 64 ms | 54 ms | 46 ms | 52 ms |
| Search for one file p95 | 2 ms | 2 ms | 7 ms | 3 ms |

Page time does not grow with the catalog, because a page walks an index from the last row shown. Disk use is linear, and storing slows down gradually. Peak memory was about 345 MB.

Counts and removal were timed on that 100 million catalog afterwards, by a new process with nothing cached, on a slow virtual disk and beside test runs. One hide rule was active. Without rules or filters a newsgroup's total is a stored number and needs no scan.

| At 100M | First page | Exact count | Files counted |
|---|---|---|---|
| Newest photos | 0.11 s | 209 s | 1,958,764 |
| Newest unidentified | 0.10 s | 287 s | 48,969,066 |
| Photos of one sender | 0.13 s | 4.6 s | 20,618 |
| Search for a common word | 0.17 s | 6.0 s | 1,958,764 |
| Search for one file | 6 ms | 7 ms | 1 |

- The later rows found some of the data already read by the earlier ones.
- The page never waits for the count. It shows an upper bound until the count is ready, which can take minutes in a huge newsgroup with a rule or a filter.
- Removing a newsgroup in steps of 20,000 articles took 0.30 s per step (median of 30 steps, longest 0.47 s), about 43,700 removed articles a second. Other writes run between steps. Only the first 600,000 articles were removed, so removing 100 million is not measured; at that rate it would take about 40 minutes.

## 3. Why not the hybrid store

- The latency budgets, which were the reason for it, are now met at 10 million articles without it.
- Every read path that joins article tables would need a second implementation: search, facets, sets, threads, policies, watches, NZB exchange, downloads and backup.
- Two authoritative stores need a commit protocol between them. A derived index needs only a rebuild.
- It does use a third of the disk space, and that advantage is real.

The ingest target of 50,000 articles/s is not met by either store. It is also not what limits a crawl today: a live crawl at a real provider reached 4,612 headers/s with 4 connections.

### Groups of billions of articles

The largest groups at a real provider hold 59 to 174 billion articles. Extrapolated from the figures above, alt.binaries.boneless with 174.2 billion would need about 70 TB in SQLite and 26 TB in the hybrid store, and reading its headers at 4,612/s would take about 437 days. Neither store makes that practical. The application therefore crawls a chosen window (dates, article range or newest headers), shows its size first, and can stop at a catalog size.

One billion articles would need about 400 GB, 2.5 days of crawling at 4,612/s, and about 10 hours of storing. The page times suggest that SQLite can carry that, but nothing above 100 million was measured.

### No file-level store

A store with one row per file and a packed list of article numbers was considered and will not be built. The owner decided this on 2026-12-22, because posts are not kept for longer than a few weeks.

A sample of 3 million real headers from the five largest groups, at four dates, supports that:

- In posts from 2016 to 2017, 96 to 100% of the headers join into files, so such a store would need less than a tenth of the disk space.
- In recent posts only 1 to 66% do. It would save little there, unless the other posts could no longer be browsed or searched.
- It would not make a crawl faster.

A few weeks of the very largest groups are still too much to store. alt.binaries.boneless received about 282 million posts in one day in December 2026, which is about 110 GB of catalog and 17 hours of crawling at 4,612 headers/s. For such groups the crawl window has to be days or less.

### Removing old posts

Each newsgroup can have a limit in days. On a catalog of 10 million synthetic articles, 718,188 expired articles went in 76 steps and 13 seconds of writing. The longest step held the writer for 0.37 seconds, and the crawl gets at least as much time between steps. The prune by hand is one transaction, and took about 45 seconds for 1 million articles. The database file keeps its size, and new posts use the freed space.

## 4. When to reopen this

- A catalog of the size a user really has misses a latency budget in ADR-002.
- Disk space becomes the limit. At about 400 bytes per article, 1 billion articles need about 400 GB, against about 150 GB for the hybrid store. Neither figure was measured at that size.
- Crawling is limited by the catalog instead of by the provider's connection. At the measured provider speed that takes roughly 15 busy connections.

## 5. Consequences

- RocksDB stays a build dependency.
- `BINDIGGITY_COLD_ROOT` has no effect, so the Compose files and the Unraid template no longer offer it. Startup still refuses an unsafe value.
- A backup contains `catalog.db` only. After a restore the index is rebuilt on the first write, which takes longer the larger the catalog is.
- SQLite no longer enforces that a Message-ID is unique. The single writer does, through the index.
