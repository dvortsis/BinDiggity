# Data Model & Integrity Contract

Authoritative data/storage design: [USENET_BROWSER_MASTER_PLAN_v21.md](specifications/USENET_BROWSER_MASTER_PLAN_v21.md) (§6, §15).

## Core Storage Invariants
- **Engine:** Bundled SQLite compiled at numeric version **`>= 3051003`** (`>= 3.51.3` WAL-reset fix), verified at startup via `sqlite3_libversion_number()` + `PRAGMA compile_options` (`ENABLE_FTS5`, `ENABLE_DBSTAT_VTAB`, `THREADSAFE`).
- **Connection pragmas:** `journal_mode=WAL`, `synchronous=FULL`, `foreign_keys=ON`, `trusted_schema=OFF`, `read_uncommitted=OFF`.
- **Containment:** `catalog.db`, `-wal`, and `-shm` files MUST be confined within `<root>/catalog` via owner-only ACLs and OS-level symlink/junction refusal covering `xOpen` and `xShmMap` / Windows handle paths.
- **Identity separation:** Case-sensitive `Message-ID` retrieval keys; server-local 64-bit article numbers strictly scoped to `(provider_endpoint_id, group_id, epoch_id)`; yEnc 1-based inclusive `[begin, end]` converted via checked arithmetic to 0-based half-open `[begin - 1, end)`.
- **Atomic no-clobber publication & provenance:** Stage to `<dest_root>/.inflight/<intent_id>`, sync, perform handle-anchored no-clobber hard link (`linkat` on Linux; qualified NTFS `FileLinkInformation` with `RootDirectory = validated_dest_dir_handle` on Windows) keeping `.inflight/<intent_id>` alive through SQLite `finalized` + `local_copies` commit, then unlink `.inflight/<intent_id>`. On recovery, verify live OS file-object identity match between `.inflight/<intent_id>` and destination; any mismatch (even with identical BLAKE3 hash) stays unowned and untouched.
- **Migration ownership:** `migrations/0001_init.sql` frozen by Lead at Phase 0 exit; `0002+` owned by `catalog` module owner.
