# Data Model & Integrity Contract

Authoritative data/storage design: [USENET_BROWSER_MASTER_PLAN_v21.md](specifications/USENET_BROWSER_MASTER_PLAN_v21.md) (§6, §15).

## Core Storage Invariants
- **Engine:** Bundled SQLite compiled at numeric version **`>= 3051003`** (`>= 3.51.3` WAL-reset fix), verified at startup via `sqlite3_libversion_number()` + `PRAGMA compile_options` (`ENABLE_FTS5`, `ENABLE_DBSTAT_VTAB`, `THREADSAFE`).
- **Connection pragmas:** `journal_mode=WAL`, `synchronous=FULL`, `foreign_keys=ON`, `trusted_schema=OFF`, `read_uncommitted=OFF`.
- **Containment:** `catalog.db`, `-wal`, and `-shm` files MUST be confined within `<root>/catalog` via owner-only ACLs and OS-level symlink/junction refusal covering `xOpen` and `xShmMap` / Windows handle paths.
- **Identity separation:** Case-sensitive `Message-ID` retrieval keys; server-local 64-bit article numbers strictly scoped to `(provider_endpoint_id, group_id, epoch_id)`; yEnc 1-based inclusive `[begin, end]` converted via checked arithmetic to 0-based half-open `[begin - 1, end)`.
- **Atomic no-clobber publication & provenance:** Stage to `<dest_root>/.inflight/<intent_id>`, sync, perform handle-anchored no-clobber hard link (`linkat` on Linux; qualified NTFS `FileLinkInformation` with `RootDirectory = validated_dest_dir_handle` on Windows) keeping `.inflight/<intent_id>` alive through SQLite `finalized` + `local_copies` commit, then unlink `.inflight/<intent_id>`. On recovery, verify live OS file-object identity match between `.inflight/<intent_id>` and destination; any mismatch (even with identical BLAKE3 hash) stays unowned and untouched.
- **Migration ownership:** `migrations/0001_init.sql` frozen by Lead at Phase 0 exit; `0002+` owned by `catalog` module owner.

## Hot SQLite Migrations 0008 and 0009

**[`0008_unlimited_phase1.sql`](../migrations/0008_unlimited_phase1.sql)** supports the decoupled crawl pipeline.
- `senders(sender_id, normalized_sender UNIQUE)` interns posters, and `articles.sender_id` references it.
- `crawl_range_leases(epoch_id, range_start, range_end, owner_token, expires_at_utc)` lets concurrent fetch workers claim disjoint ranges. It cascades on epoch deletion.
- `idx_crawl_ranges_epoch_bounds` on `crawl_ranges(epoch_id, state, range_start, range_end)` serves range coalescing.

**[`0009_hybrid_cold_store.sql`](../migrations/0009_hybrid_cold_store.sql)** pairs the hot catalog with one cold store.
- `hybrid_meta` is a single row holding `catalog_uuid` (bound to the empty cold store on first hybrid open) and `last_applied_batch_id`. Step B advances it by compare-and-swap.
- `id_reservations(kind, next_id, block_size)` reserves blocks of 100,000 IDs for `article_id`, `location_id`, `file_id` and `segment_id`. IDs that are reserved but unused are burned on reopen.
- `file_epochs(file_id, epoch_id, distinct_loc_count)` keeps per-epoch location counts for policy bridges and retirement.
- `policy_ruled_locations` and `policy_affected_file_rules` index which locations and files each policy rule touched.
- `unpromoted_epoch_counts` counts lazy singletons per epoch.
- `group_retirement_state(group_id, epoch_id, state, cursor_article_number, enumeration_complete)` makes `retiring` → `pruned` retirement resumable.
- Restore adds a `hybrid_restore_gate` table at run time (not in a migration). While it exists, the coordinator opens with jobs paused.

**[`0019_download_queue.sql`](../migrations/0019_download_queue.sql)** adds to `durable_jobs` the place of a download in the queue (`queue_rank`, null until it is moved) and the mark of an ended download that the user took off the list (`cleared`).

**[`0020_watches_follow_sets.sql`](../migrations/0020_watches_follow_sets.sql)** adds triggers that hand a file to the watches again when it joins or changes a set, or when the tag of its set changes. They do nothing unless a watch follows a set or a set tag.

**[`0021_saved_search_words.sql`](../migrations/0021_saved_search_words.sql)** adds the search words (`search_phrase`) to `saved_searches` and `virtual_scopes`. The chosen category and group of a search are kept as filters in `query_ast_json`.

**[`0022_nzb_type.sql`](../migrations/0022_nzb_type.sql)** lets `content_type` be `nzb`, and gives it the number 4 in `file_groups.kind`. SQLite cannot change a `CHECK` in place, and making the tables again would take hours in a large catalog, so `nzb_files::migrate` edits the text of the four checks and nine triggers in `sqlite_schema`, in one transaction with the version number. It stops and changes nothing unless each of them reads exactly as expected before, and the whole schema reads as in a new catalog after. The `.nzb` files that are already there move from `archives` to `nzb` in small steps in the background. After that, `nzb_names_step` reads the subjects that mention an NZB again, once, for files that an earlier version did not recognise; the setting `catalog_nzb_names` holds how far it is. Stored rules, saved searches and watches that name archives go on to cover the same files.

**[`0023_file_index.sql`](../migrations/0023_file_index.sql)** adds a compact copy of what lists read about each file (`file_index`), by columns, in blocks of 8,192 neighbouring file IDs with one part for each file type. Threaded view, grouped lists, filters and counts are made from it, so they no longer read four tables at random places of the drive for every file. The migration itself only makes three empty tables and their triggers. The application fills them in short background steps, and lists stay right while blocks are missing, because those are read from the tables. `file_index_changes` names the files that changed since their block was stored. Triggers note them, and code that writes with triggers off (crawls, joining split files, removing files) must call `note_files` or `note_staged`. Everything in these tables is derived: with another `FORMAT` in `catalog/file_index` all of it is made anew.

**[`0024_cleared_partials.sql`](../migrations/0024_cleared_partials.sql)** adds to `download_partials` the mark of an interrupted download that the user took off the list (`cleared`). Its parts stay on the disk, and the mark goes away when a download goes on from them.

**[`0025_content_checks.sql`](../migrations/0025_content_checks.sql)** holds what is known about files with random names. `content_queue` has the files whose first article will be read, by the stage that says how promising they are, and `content_yield` counts for each stage and newsgroup how many wait, were checked and turned out to be something. `content_checks` has one row for each file that was looked into: what it is, the name it was posted with, where its new name comes from and what an NZB says about itself. It records whether an NZB has a password, but never the password. `content_titles` maps the random name that the volumes of an archive share to its real title, `content_names` holds the names that repair files give for files by the MD5 of their first 16 KiB, and `content_days` counts what was fetched on each day. A renamed file is still found by `posted_name` or `posted_subject` when later parts or cross-posts arrive. The migration makes empty tables and the switch `auto_identify`, which is on; it reads and changes no files.

## Cold RocksDB Schema

Ten data column families plus `default` ([`cf.rs`](../crates/cold-store/src/cf.rs), [`codec.rs`](../crates/cold-store/src/codec.rs)).
- **Integers:** fixed-width big-endian, so byte order equals numeric order.
- **`Option`:** a one-byte `0`/`1` tag.
- **Embedded byte strings:** a `u64` BE length followed by the bytes.
- **Prefixes:** families marked † use an 8-byte fixed prefix extractor (the leading `u64`) for prefix scans.
- **`cf_mid` filters:** a two-level index with partitioned Ribbon filters.

| Column family | Key (big-endian) | Value |
| --- | --- | --- |
| `default` | `meta:catalog_uuid`, `meta:last_applied_batch_id` | 16-byte UUID; `u64` batch ID |
| `cf_mid` | raw, case-sensitive `Message-ID` bytes | `article_id u64` |
| `cf_art` | `article_id u64` | article header: optional `message_id`, `raw_subject`, optional sender ID and raw sender, optional post date (UTC and raw), optional `declared_bytes`, `flags u32` |
| `cf_loc` † | `epoch_id u64 ‖ article_number u64` | `location_id u64`, `article_id u64`, `observed_at_utc i64` |
| `cf_loc_by_id` | `location_id u64` | `epoch_id ‖ article_number` |
| `cf_loc_override` † | `epoch_id ‖ article_number` | header fields that differ from the canonical `cf_art` record |
| `cf_art_loc` † | `article_id u64 ‖ location_id u64` | `epoch_id ‖ article_number` |
| `cf_seg` † | `file_id u64 ‖ variant_id u64 ‖ part_number u64` | `segment_id`, `article_id`, `range_start i64`, `range_end i64`, `crc32_valid u8` (0/1/2) |
| `cf_art_seg` † | `article_id u64 ‖ segment_id u64` | `file_id ‖ variant_id ‖ part_number` |
| `cf_unpromoted` † | `epoch_id u64 ‖ null_date u8 ‖ rev u64 ‖ file_id u64` | `article_id`, `location_id`, `declared_bytes i64` |
| `cf_stage` | `batch_id u64` | 32-byte BLAKE3 digest ‖ JSON stage (payload, lookup delta, deleted lookup keys) |

- **`cf_unpromoted` ordering:** `rev = !((date as u64) ^ (1 << 63))`, so newer posts sort first. When the date is null, `rev` is 0 and `null_date` orders those rows separately.
- **`cf_stage` lifetime:** it holds at most one entry, and only between Step A and publication. A declared-clean backup or restore rejects any `cf_stage` entry.
- **Pairing invariant:** a hot/cold pair is consistent when `hybrid_meta.catalog_uuid` equals `meta:catalog_uuid` and `hybrid_meta.last_applied_batch_id` equals `meta:last_applied_batch_id`.
