# Part 4 — Massive Groups (1M, 10M, 100M+ Files) & Prototypes

**Commit audited:** `40a866d048d86228d7825735c2200202d4bdd0f6`  
**Synthetic catalogs tested:** `root-small` (`2,500` posts / `612` files), `work-v21-large` (`5M` posts / `925,136` files), **`root-100m` (`100M` posts / `18,500,136` files / `406,249` sets / `35.78 GB` `catalog.db` + `2.56 GB` RocksDB = `38.34 GB`, 85% of posts / ~57% of files in `alt.binaries.test.massive`)**.  
**Raw evidence:** [`raw/scale-small.json`](raw/scale-small.json), [`raw/scale-1m.json`](raw/scale-1m.json), [`raw/scale-100m.json`](raw/scale-100m.json), [`raw/proto1-rollups.json`](raw/proto1-rollups.json), [`raw/proto2-sort-jump-trigram.json`](raw/proto2-sort-jump-trigram.json).

> **Posts vs logical files:** Our largest live benchmark is **100M posts (`18.5M` logical files)**. All `100M`-**file** figures below (~540M posts, ~195–304 GB DB depending on multipart density) are explicitly **estimates** extrapolated from the measured implementation and schema.

---

## 1. Scale Curve & Bottleneck Attribution (`Database` vs `Server` vs `Page` vs `Design`)

### 1.1 Measured API & Raw Read-Only SQLite Scale Curve (`n = 3`, median ms)

| Operation | Small (`612` files) | ~1M (`925k` files) | 100M posts (`18.5M` files, `3.51M` photos in massive group) | Dominant Bottleneck |
|---|---:|---:|---:|---|
| `browse_massive_p1` (100 rows) | `3.52 ms` | `32.59 ms` | `33.68 ms` (`pending: true`) | **Database** — indexed keyset seek stays flat |
| `browse_unlimited_400` | `4.47 ms` | `34.79 ms` | `34.21 ms` (`pending: true`) | **Page** — backend fast, browser accumulates rows |
| `browse_5000` | `3.14 ms` | `101.84 ms` | `87.13 ms` (`pending: true`) | **Server/Page** — JSON size & DOM render |
| `summary_massive` | `1.24 ms` | `1.27 ms` | **`2,009.91 ms`** (`pending: true`) | **Database** — deliberate 2 s wait budget without rollups |
| `facets_massive` | `2.30 ms` | `15.22 ms` (`380` worst) | `64.04 ms` (`368.9` worst, `pending: true`) | **Database/Server** — first response; completion not measured |
| `grouped_sender_massive` | `3.30 ms` | `66.67 ms` (`239.7` worst) | `69.27 ms` (`207.5` worst, `pending: true`) | **Server** — first response; completion not measured (`MAX_FILES=10M` not reached) |
| `sort_size_massive` | `2.88 ms` | `4.14 ms` | `32.54 ms` (`pending: true`) | **Database** — global index wastes rows on sparse groups |
| `search_common_massive` (`"landscape"`) | `2.53 ms` | `8.85 ms` | `96.00 ms` (`125.8` worst, `pending: true`) | **Server/Database** — FTS ID collection (`4M` cap) |
| SQLite `files_deep_offset_100k` | `0.04 ms` | `19.53 ms` | `21.63 ms` | **Database** — offset scan avoided by keysets |
| SQLite `count_group_file_counts` | `0.14 ms` | `0.03 ms` | `0.03 ms` | **Database** — precomputed! |
| SQLite `sort_size_desc_photos` *(diagnostic SQL)* | `0.15 ms` | `181.81 ms` | **`5,040.21 ms`** | **Database** — temp B-tree *(note: diagnostic SQL omitted `content_type<>'unidentified'`, so SQLite skipped partial indexes; not the app's exact query)* |
| SQLite `sort_filename_asc_photos` *(diagnostic SQL)* | `0.10 ms` | `176.74 ms` | **`4,435.32 ms`** | **Database** — temp B-tree *(same caveat as above)* |
| SQLite `filter_sender_eq_photos` *(diagnostic SQL)* | `2.51 ms` | `3,995.13 ms` | `390.57 ms` *(cached)* | **Database** — diagnostic query not limited to a group; omitted partial-index predicate |

### 1.2 Hard Ceilings Found in Code (at 10M / 100M+ Files)

| Component | Hard Limit / Ceiling | Impact | Layer |
|---|---|---|---|
| `crates/engine/src/catalog/grouped_list.rs:33,420-423` | `MAX_FILES = 10,000,000` | Rejects grouping on >10M matching files with explicit message (not reached here: largest type is 6.59M photos); 10M intermediate `Row`s use ~240 MB (est. ~2.4 GB at 100M) | **Server / Design** (`BD-05`) |
| `crates/engine/src/catalog/posted_size.rs:37` | `MAX_BLOCKS = 16,384` | Caps posted-size tracking at ~16.77M files | **Server** (`BD-05`) |
| `crates/engine/src/catalog/grouped.rs:12,583-585`; `threaded.rs:713,717,727` | `MAX_DISTINCT = 1,000,000` | Drops singletons with no flag, **rescans full map per row** if `>1M` keys repeat (blocking the 2 large aggregate slots), and reports truncated count with **`total_is_exact: true`** | **Server / Design** (`BD-07`) |
| `frontend/src/components/LongList.tsx:81-89,164-180` | **Chromium `LayoutUnit` ≈ `33.55M px`** | `(2^31 - 1)/64 = 33,554,431.98 px`. Exceeded at **`633,102` details rows** (`53 px`), **`~447,392` 4-col** or **`~671,088` 6-col** grid items (`300 px` row). Needs ~1,580 consecutive 400-row loads. `1M` details = `53M px` (1.58× ceiling); `10M` = `530M px` (15.8×) | **Page** (`BD-06`) |
| `frontend/src/components/browseCatalog.ts:51-57` | Unbounded `appendPage()` | Active list exempt from 200k cache cap; rebuilds full ID set per batch (`1.25B` visits at `1M` rows in 400-row batches) | **Page** (`BD-06`) |
| `crates/engine/src/catalog/repository.rs:434-484` & `grouped_list.rs:1042` | `100,000` expansion cap; `2 MiB` body (~`190k` IDs) | Cannot select an entire massive group without explicit ID enumeration | **Design / Server** (`BD-19`) |
| `crates/engine/src/catalog/grouped_list.rs:623-636` | Linear `iter().position(...)` | Up to 10M comparisons on deep grouped continuation | **Server** (`BD-28`) |
| `crates/engine/src/catalog/browse.rs:37-40` | `MOST_FOUND = 4,000,000` FTS IDs | Collects/sorts ~32 MB per common search before walk timer starts | **Server** |
| `migrations/0014_scale_catalog.sql:97-109` | Non-date indexes start with `content_type` | Missing `group_id` forces sparse-group filtering waste; `unidentified` excluded | **Database** (`BD-18`) |

---

## 2. How Proven Products Handle Very Large Lists (Verified Canonical Sources)

All 9 sources below returned **HTTP 200** during this audit (`help.newsbin.com` returned HTTP 500 and is excluded). **Facts from source** are separated from **assumptions / design takeaways**.

| Product / Tech | Source (HTTP 200) | Verified Fact from Source | Assumption / Takeaway for BinDiggity |
|---|---|---|---|
| **SQLite Row-Value Scrolling** | [sqlite.org/rowvalue.html](https://www.sqlite.org/rowvalue.html) | Row-value comparisons seek directly into a B-tree index instead of walking `OFFSET` rows. | Confirms BinDiggity's keyset pagination is right; extending it to jump-to-date and generation-bound cursors avoids offset drift. |
| **SQLite FTS5 & Trigram** | [sqlite.org/fts5.html](https://www.sqlite.org/fts5.html) | Default `unicode61` indexes word tokens only; `trigram` supports arbitrary substrings (≥3 chars) with larger index storage. | Trigram makes substring searches instant (`Proto 2`), but adds ~20% estimated DB size — should be optional or selective. |
| **AG Grid Server-Side Model** | [ag-grid.com/javascript-data-grid/server-side-model/](https://www.ag-grid.com/javascript-data-grid/server-side-model/) | Uses block-based lazy loading, partial/infinite caching, and server-side grouping/aggregation so the browser never holds all rows. | Matches Recommendation #2 (sliding window) and #6 (lazy group expansion). |
| **TanStack Virtual** | [tanstack.com/virtual/latest](https://tanstack.com/virtual/latest) | Renders only visible items plus overscan inside a measured virtual scroller. | BinDiggity's `LongList.tsx` already does DOM virtualization, **but** needs coordinate rebasing for Chromium's `33.55M px` ceiling. |
| **Everything (voidtools)** | [voidtools.com/support/everything/](https://www.voidtools.com/support/everything/) | Keeps a compact in-memory name index updated incrementally for instant filename filtering across millions of files. | In-memory full-catalog indexing is impractical at 18.5M–100M rich Usenet rows; compact disk-backed rollups give similar summary speed. |
| **Notmuch** | [notmuchmail.org](https://notmuchmail.org/) | Indexes email threads and tags via an inverted index so search, threading, and tag filters avoid scanning raw mailboxes. | Mirrors BinDiggity's FTS5 + derived membership approach; reinforces keeping derived counts incremental. |
| **Grafana Loki** | [grafana.com/docs/loki/latest/get-started/labels/](https://grafana.com/docs/loki/latest/get-started/labels/) | Warns against unbounded high-cardinality labels in indexes; summarizes low-cardinality metadata separately. | Explains why BinDiggity's `1M`-key in-memory tally (`BD-07`) fails on raw subjects; high-cardinality keys must spill or disclose truncation. |
| **Immich** | [docs.immich.app/install/requirements/](https://docs.immich.app/install/requirements/) | Recommends PostgreSQL/Redis-backed indexing and SSD storage for large media libraries with timeline/thumbnail browsing. | Shows SSD random-I/O sensitivity is normal; reinforces why slow exFAT drives need fewer cold scans (`Proto 1` + `Proto 2`). |
| **digiKam** | [docs.digikam.org/en/setup_application/database_settings.html](https://docs.digikam.org/en/setup_application/database_settings.html) | Supports SQLite for local libraries while documenting scaling limits and recommending dedicated server DBs/fast storage for huge collections. | Confirms staying on SQLite requires strict precomputed rollups and avoiding full-table scans past 10M+ rows. |

---

## 3. Technique Comparison Matrix

| Technique | BinDiggity Status | Notes |
|---|---|---|
| Windowed DOM rendering | **Already used** | `LongList.tsx` (threshold `120`, block `40`, overscan `1.5×`). |
| Bounded data windowing + scroll rebasing | **Missing** | Active list exempt from 200k cap; no `33.55M px` clamping (`BD-06`). |
| Keyset pagination | **Already used** | Primary date order uses seekable cursor (`browse.rs:344-399`). |
| Precomputed group totals | **Already used** | `group_file_counts` (`0.03 ms` at 100M posts). |
| Precomputed sender / ext / daily rollups | **Missing** | Tested in **Prototype 1** (up to **142,102×** faster, `+1.66%` write overhead lower bound). |
| Estimated counts that become exact | **Already used** | `~6.6M` prefix + `pending: true` polling (bucket truncation still silent, `BD-07`). |
| FTS5 word/phrase search index | **Already used** | Fast for rare tokens (`31 ms`); common words capped at 4M IDs. |
| FTS5 trigram substring index | **Missing** | Tested in **Prototype 2** (`0` matches, not representative; est. `+20%` DB size). |
| Summaries before details / zoomable date overview | **Partial** | Facets & threads exist; no persistent year/month/day histogram. |
| Jump-to-date / jump-to-letter | **Missing** | Existing `idx_file_groups_date` already serves jump-to-date in **`0.086 ms`** (`Proto 2`). |
| Saved views / collections | **Already used** | Saved searches, virtual scopes, bookmarks, review revisions. |

---

## 4. Recommendations (8 Max)

| # | Recommendation | Problem Measured | Primary User | Expected Gain (est. where noted) | Effort / Risk | Catalog Size / Crawl Effect |
|---:|---|---|---|---|---|---|
| 1 | **Explicit truncation & completeness flags** | `MAX_DISTINCT = 1M` silently drops singleton buckets (`BD-07`) | Daily browser, power user | Zero false-exact breakdowns | S / Low | `0` bytes / None |
| 2 | **Bounded Unlimited window + scroll coordinate rebasing** | `LongList.tsx` saturates Chromium `33.55M px` at ~633k rows; `appendPage` O(N²) (`BD-06`) | Daily browser, power user | ~98–99% fewer retained DTOs at 1M rows (est.) | L / Medium | `0` bytes / None |
| 3 | **Generation-bound cursor hints** | `iter().position(...)` scans up to 10M IDs; offset drift (`BD-28`) | Daily browser, power user | O(1) verified continuation on stable lists | M / Medium | `0` bytes / None |
| 4 | **Group-scoped incremental rollups (`day/ext`, `sender`)** | `summary_photos` deliberate `2 s` wait (`2,010 ms`); raw Q1/Q2 scan takes `7–8 s` (`72 s` cold) | All users | **142,102×** ext, **75,305×** sender, **609×** 90-day *(nearly empty window)* (`Proto 1`) | M / Low–Med | Not measured for real catalogs / **`+1.66%` write overhead (lower bound)** |
| 5 | **Direct jump-to-date UI (+ optional group-scoped `size` table)** | No jump-to-date control; group 2 (45.7% of photos) `size DESC` scans `2.5 s` (`Proto 2`) | New & daily users | **`0.086 ms`** jump-to-date (no schema change); **`35,230×`** group-2 size sort | S (date) / M (size) | `0` bytes (date) / **`+0.90%` (`324 MB`)** for `size` |
| 6 | **Hard aggregate worker queue & single-entry cache cap** | Thread spawned before admission; oversized cache item stays past 256 MiB (`BD-20`) | Power user | Bounded memory & contention under parallel queries | M / Medium | `0` bytes / Neutral–positive |
| 7 | **Disk-backed lazy group aggregation** | `grouped_list.rs` rejects >10M files (`BD-05`) | Massive-group power user | Removes 10M hard ceiling with bounded RAM | L / Med–High | `0` persistent bytes (temp scratch only) |
| 8 | **Query-defined frozen bulk selections** | Explicit ID list caps at 100k / 2 MiB (`BD-19`) | Massive-group power user | Select entire group without enumerating IDs in browser | L / High | ~25–50 bytes/item in manifest (est.) |

*(Note: FTS5 trigram is **not** in the top 8 because its estimated `+20%` DB size overhead outweighs typical benefit unless users demand arbitrary substring search across subjects.)*

---

## 5. Standalone Prototype Results (Outside App Code)

Both prototypes ran against **disposable copies** of `root-100m/catalog/catalog.db` (`36.08 GB`, `18.5M` files, `3,509,993` photos in massive group `1`, `3,009,988` photos in group `2`). Zero app files were modified.

### Prototype 1 — Group-Scoped `WITHOUT ROWID` Rollup Tables ([`raw/proto1-rollups.json`](raw/proto1-rollups.json))

- **Script:** [`scripts/prototypes/proto1_rollups.py`](scripts/prototypes/proto1_rollups.py)
- **Backfill wall time (entire 18.5M-file catalog):** `355.53 s` (~5.9 min).
- **Exactness:** `group_file_counts` == `SUM(proto_rollup_day_ext)` identically (`3,509,993` massive, `3,009,988` small); `q1_top5_match: true`. `q2_top5_match` was `false` — ties across uniform synthetic senders (~702 photos each across `5,000` senders) are a credible cause; rerun with `ORDER BY count DESC, sender` and compare full sets to confirm. `q3_rows_match: true` compares row counts only (`proto1_rollups.py:207`).
- **Size overhead:** Python's bundled SQLite omits `dbstat`, so byte count returned `null`; `<15 MB` applies **only** to `5,000` synthetic senders (not a general estimate for real catalogs with huge sender cardinality).
- **Write amplification (50 batches × 5,000 files):** baseline `215.0 ms` med vs rollup upsert **`3.57 ms` med (`+1.66%` lower bound — single day/ext, 500 senders, no updates or deletes)**.
  - *Integration note:* Bulk crawl ingestion disables triggers (`crawl_ingest.rs:527-540`), so production code must maintain rollups in the batch transaction alongside `group_file_counts`.
- **Q3 window caveat:** The 90-day window (`609×`) was almost empty (~10k of 3.51M photos, *inferred* because bulk posts start 2025-06-01 while simulator posts set max date).

| Query | Massive Before (med / worst) | Massive After (med / worst) | Speedup | Small Before (med) | Small After (med) | Speedup |
|---|---:|---:|---:|---:|---:|---:|
| **Q1:** Top 100 extensions + bytes | `6,963.0 / 72,438.6 ms` | **`0.049 / 0.504 ms`** | **142,102×** | `6,659.3 ms` | **`0.042 ms`** | **158,555×** |
| **Q2:** Top 100 senders + latest date | `8,057.7 / 8,380.8 ms` | **`0.107 / 0.864 ms`** | **75,305×** | `7,697.6 ms` | **`0.106 ms`** | **72,619×** |
| **Q3:** Daily counts + bytes (last 90d, *nearly empty*) | `3.655 / 5.588 ms` | **`0.006 / 0.058 ms`** | **609×** | `3.990 ms` | **`0.006 ms`** | **665×** |

### Prototype 2 — Group-Scoped Sort/Jump Tables & FTS5 Trigram ([`raw/proto2-sort-jump-trigram.json`](raw/proto2-sort-jump-trigram.json))

- **Script:** [`scripts/prototypes/proto2_sort_jump_trigram.py`](scripts/prototypes/proto2_sort_jump_trigram.py)
- **Schema fix note:** SQLite `WITHOUT ROWID` enforces `NOT NULL` on PK columns; `proto_fg_size` uses `-1` sentinel for `NULL` `known_bytes` (filtered via `>= 0`), and `proto_fg_name` uses `''` for `NULL` `display_filename`. Byte deltas measured via `PRAGMA page_count * page_size` (freelist-adjusted, post-checkpoint).
- **Important caveats:** Group `2` holds **45.7%** of all photos (not truly sparse — retest on a small group and verify result parity). Also, `"scapes"` matched **zero** rows in seeded text, so the `1,501×` trigram figure is **not representative** of real matching substring queries (the `~7.23 GB` / `+20%` size extrapolation is sound).

| Variant | Build Time | Measured Size Overhead | Before (med / worst) | After (med / worst) | Speedup / Verdict |
|---|---:|---:|---:|---:|---|
| **`proto_fg_size`** (18.5M rows) | `23.25 s` | **`324.2 MB` (`+0.90%`)** | `2,501.3 / 2,591.4 ms` *(group 2, 45.7%)* | **`0.071 / 1.109 ms`** | **35,230×** — retest on sparse group |
| **`proto_fg_name`** (18.5M rows) | `37.49 s` | `700.8 MB` (`+1.94%`) | `0.085 / 0.276 ms` *(massive group)* | `0.086 / 0.911 ms` | `1.0×` on dense group (helps sparse only) |
| **Jump-to-date** *(existing index)* | `0 s` | **`0 MB` (`0%`)** | — | **`0.086 / 0.182 ms`** | Ship immediately (UI only!) |
| **FTS5 `trigram`** (`1M` rows) | `17.40 s` | `390.6 MB / 1M` *(est. `~7.23 GB` / `+20%` at 18.5M)* | `264.1 / 4,952.1 ms` (`instr()`, 0 hits) | **`0.176 / 14.01 ms`** | Not representative (0 matches); heavy disk cost |
