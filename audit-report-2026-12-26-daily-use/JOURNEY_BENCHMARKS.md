# Journey Benchmarks — BinDiggity Daily-Use Audit (`main` @ `d87f8ed`)

All timings are from **release builds** on the synthetic **100,000,000-post catalog** (`10,500,118` files, `250,000` sets, `catalog.db` `31.94 GB` + RocksDB `message-index` `2.56 GB` = **`34.50 GB`**, exceeding `31.7 GB` host RAM), dual-provider TLS NNTP simulator, and calibrated 10-worker slow-drive contention (`write_fsync_p50`: `1.468 ms → 3.992 ms`, `p95`: `2.088 ms → 5.741 ms`), unless marked otherwise.

**Coverage Legend:** **`[Paired]`** = systematic idle + during-crawl runs (J3, J4) · **`[Single]`** = single-condition observation (J1, J2, J5, J6) · **`[Fault]`** = fault/recovery scenario (J7) · **`[Small]`** = `1M` (`smoke-1m-v5.json`, `1,069,808` articles with pre-existing downloads & already-covered crawl — **not** a matched cold idle baseline), `100k`, or `45.9 MB` root.

**Targets:** Visible response **≤ 200 ms** · Useful content **≤ 2,000 ms (2 s)** · No freeze **> 500 ms** · No lost data · Stuck jobs recover or explain themselves · True counts/progress/status. *(All HTTP timings below are endpoint-response proxies; visible-feedback timing remains unmeasured unless explicitly captured in Chrome.)*

## Summary Table

| Journey / Probe (Type) | Idle (med / worst) | During Crawl (med / worst) | Target | Pass? | Notes / Evidence Scope |
|---|---|---|---|---|---|
| **J1: Cold start → health `[Single]`** | 661.4 ms (catalog 40 ms, ready 568 ms) | Not run | ≤ 2,000 ms | **PASS** | 2nd launch (`deep-probes`): catalog 426 ms, ready 682 ms |
| **J1: Cold start → auth nonce `[Single]`** | 1,864.9 ms | Not run | ≤ 2,000 ms | **PASS** | Tight margin on 34.5 GB DB |
| **J1: Chrome nav → shell proxy `[Single]`** | 1,150.9 ms *(max long task 85 ms, CLS 0.0923)* | Not run | Visible proxy | **Unmeasured** | `hasContent: false`; timer separate from process startup (`drive_journeys.mjs:937-949`); end-to-end first catalog rows unmeasured |
| **J1: `BinDiggity.exe --window-check` `[Single]`** | 2,507.2 ms *(includes 2 s maximize check)* | Not run | ≤ 2,000 ms *(first content)* | **N/A** | Harness defect: `shell/check.rs:82-89` waits 2 s before exit |
| **J2: Add group (`POST /api/v1/groups`) `[Single]`** | **6,803.9 ms** | Not run | ≤ 200 ms *(resp)* | **FAIL** | Shares global writer; per-request lock wait unlogged |
| **J2: Estimate crawl (`250k` range) `[Single]`** | 72.7 ms *(v5: 6.1 ms)* | Not run | ≤ 200 ms | **PASS** | Single observation |
| **J2: Pause crawl (`job 4`, 250k) `[Single]`** | Not run | **11,244.9 ms** *(POST + poll)* | ≤ 200 ms *(ack)* | **FAIL** | `paused_done=2,000`; writer contention supported |
| **J2: Resume crawl → completion (`job 4`) `[Single]`** | Not run | **240,220.2 ms** *(POST + completion poll)* | Recover/explain | **FAIL** | JSON shows `queued` at last sample (`239,759 ms`, `2,000/250,000`, `0.8%` computed); follow-up (`empirical-summary.md:26-27`): auto `job 7` ran ahead, `job 4` later showed `1/1` |
| **J2: Approx. crawl rate (`job 7`) `[Single]`** | Not run | ~400 art/s *(approx., `empirical-summary.md:26`)* | — | **Note** | No matched 1M timed baseline exists; ratio omitted |
| **J2: Coverage truth `[Small/Single]`** | `20,000/20,000` *(1M smoke)* | `118,000 read / 132,000 unread` *(mid)* | True counts | **PASS** | Unread count accurate mid-crawl |
| **J3: `default_photos_followed` `[Paired]`** | 3.82 / 4.06 ms | 108.90 / 110.38 ms | ≤ 200 ms | **PASS** | **28× slower** during crawl (100 ms `AggregateWait`) |
| **J3: `default_videos_followed` `[Paired]`** | 110.05 / 120.88 ms | 108.45 / 110.78 ms | ≤ 200 ms | **PASS** | Flat near 110 ms in both phases |
| **J3: `largest_group_archives` `[Paired]`** | 3.56 / 88.35 ms | 3.40 / 4.31 ms | ≤ 200 ms | **PASS** | Indexed single-group fast path |
| **J3: `sort_size_desc_photos` `[Paired]`** | 3.40 / 4.25 ms | 108.94 / 110.48 ms | ≤ 200 ms | **PASS** | **32× slower** during crawl |
| **J3: `sort_name_asc_photos` `[Paired]`** | 3.67 / 3.81 ms | 108.18 / 108.66 ms | ≤ 200 ms | **PASS** | **29× slower** during crawl |
| **J3: `sort_sender_asc_videos` `[Paired]`** | 108.31 / **434.80 ms** | 109.12 / 109.90 ms | ≤ 200 ms | **WARN** | Worst > 200 ms idle |
| **J3: `filter_sender_photos` `[Paired]`** | 140.60 / **1,978.04 ms** | 125.30 / 125.53 ms | ≤ 200 ms | **WARN** | Misses `few_of_sender` shortcut |
| **J3: `fts_common_landscape` `[Paired]`** | **2,134.23 / 2,299.16 ms** | **2,150.55 / 2,263.19 ms** | ≤ 2,000 ms | **FAIL** | Sample range `1,769.33–2,299.16 ms`; deep 1st call `2,767.2 ms` (`items=0, pending=true`, scope upper bound `4,109,871`, not exact match count) |
| **J3: `fts_rare_photo_001` `[Paired]`** | 108.63 / 109.63 ms | 108.67 / 111.63 ms | ≤ 200 ms | **PASS** | 1 row returned |
| **J3: `fts_miss_zzzznonexistent` `[Paired]`** | 108.92 / 109.41 ms | 109.64 / 137.72 ms | ≤ 200 ms | **PASS** | 0 rows returned |
| **J3: `grouped_photos_by_sender` `[Paired]`** | 62.79 / **786.99 ms** | 63.64 / 64.42 ms | ≤ 200 ms | **WARN** | Cold worst > 500 ms |
| **J3: `threaded_videos_root` `[Paired]`** | 63.16 / **649.29 ms** | 61.77 / 191.32 ms | ≤ 200 ms | **WARN** | Separate deep query returned `880.6 ms`, `pending=true`, `branches_len=50` |
| **J3: `facets_photos_default` `[Paired]`** | 62.62 / **2,057.09 ms** | 63.22 / **2,113.57 ms** | ≤ 2,000 ms | **FAIL** | Deep probe `2,234.8 ms`, `pending=true, total_matching=0` |
| **J3: `query_supersession_5x150ms` `[Paired]`** | **3,116.8 ms** wall *(Promise.all, no abort)* | **3,035.7 ms** wall *(Promise.all, no abort)* | ≤ 2,000 ms | **WARN** | Concurrent uncancelled load; does not test frontend `AbortController` |
| **J3: `query_summary_photos` `[Paired]`** | **2,010.89 / 2,016.82 ms** | **2,006.33 / 2,009.79 ms** | ≤ 2,000 ms | **FAIL** | Last sampled response in each phase had `pending=true, exact=false` |
| **J3: Chrome scroll (Photos, 100 rows) `[Paired]`** | 16.8 ms max rAF gap | 33.4 ms max rAF gap | ≤ 500 ms freeze | **PASS** *(sampled)* | 0 empty-scroller text samples, 0 direction reversals; CLS 0.0016; sampled interval only |
| **J3: Tab switches (`Videos`/`Archives`/`Discover`) `[Single]`** | 13.2–20.4 ms, max rAF 16.7 ms | Not run | Shell proxy | **PASS** *(shell)* | Destination content unverified |
| **J4: Photo thumbnails (12 JPEGs) `[Paired]`** | 65.14 / 78.80 ms *(uncached)* | 1.45 / 4.74 ms *(cached)* | ≤ 200 ms | **PASS** | Deep uncached probe after crawl enqueue (2-conn config, live overlap unverified): 61.55 / **349.70 ms** |
| **J4: Photo full (12 JPEGs) `[Paired]`** | 2.97 / 10.54 ms | 1.91 / 2.70 ms *(cached)* | ≤ 200 ms | **PASS** | All `200 OK` |
| **J4: Combined rapid-photo (10×100 ms) + 6 video thumbs/plans `[Paired]`** | 2,575.9 ms wall | 928.4 ms wall *(cached)* | — | **Unmeasured** *(isolated)* | `drive_journeys.mjs:739-771` wraps both photo and video calls in one timer; no isolated verdict |
| **J4: Video thumbnails (6 WebM + AVI) `[Paired]`** | 192.95 / **396.33 ms** *(uncached)* | 1.44 / 1.66 ms *(cached)* | ≤ 200 ms | **WARN** | Deep uncached probe after crawl enqueue (2-conn config, live overlap unverified): **225.35 / 283.10 ms** |
| **J4: Video playback plan (IDs 65–70) `[Paired]`** | 51.50 / 59.48 ms | 0.96 / 1.10 ms *(cached)* | True status | **FAIL** *(copy)* | Separate deep bodies for IDs `65–66` omitted `codecs` → *"cannot play the converted video"* despite `transcode_enabled=false` |
| **J5: Reorder queue (`move` to `"first"`) `[Single]`** | Not run *(v5: 4.3 ms)* | **25,421.6 ms** | ≤ 200 ms | **FAIL** | Shares global writer; `smoke-1m-v5.json` had pre-existing state |
| **J5: 6 downloads (4×2 MiB + 2 videos) `[Single]`** | Not run *(v5: 320.7 ms obs.)* | **272,177.7 ms** *(resume + seq. poll)* | No stalls | **FAIL** | Jobs 8–9 timed out polling (`90,112 / 90,234 ms`, no terminal state in JSON); job 10 `succeeded` (`86,740 ms`); jobs 11–13 observed `succeeded` (`314/309/1 ms`) |
| **J5: Archive SHA-256 (4×2 MiB) `[Single]`** | Not run | **4/4 match** (`2,097,152 B` each) | No lost data | **PASS** | Byte-exact |
| **J5: NZB export (1,000 photos) + preview `[Single]`** | 270 ms export + 85.5 ms preview | Not run | ≤ 2,000 ms | **PASS** | `336,525 B` XML, `200 OK` round-trip |
| **J6: 50-file hide burst + 4×50-row browse `[Single]`** | **1,173.8 ms** wall; browse **109.98 / 119.57 ms** | Not run | ≤ 200 ms | **WARN** | `Promise.all` burst serialized per-file; unmatched against 100-row idle baseline (v5: `465 ms`, `110.06 / 131.66 ms`) |
| **J6: `categories/policy/plan` (`user0100`) `[Single]`** | **30,009.9 ms** *(status 0; v5: 67.7 ms)* | Not run | ≤ 2,000 ms | **FAIL** | Client failure at 30 s deadline; server completion unknown; ordinary Hide bypasses `/policy/plan` |
| **J6: `categories/delete/plan` (`user0101`) `[Single]`** | **30,001.6 ms** *(status 0; v5: 2,423.3 ms, 8 files)* | Not run | ≤ 2,000 ms | **FAIL** | Client failure at 30 s deadline; server completion unknown; delete execution not timed |
| **J6: `groups/6/remove/plan` (250k files) `[Single]`** | **9,783.8 ms** *(v5: 225.2 ms, 20k)* | Not run | ≤ 2,000 ms | **FAIL** | Dedicated reader synchronous build |
| **J6: `storage/diagnostics` (100M end) `[Single]`** | **Failed (`error: 0`, 30 s deadline)** | Not run | ≤ 2,000 ms | **FAIL** | Exact elapsed unrecorded; reported as timeout in `empirical-summary.md:86` |
| **J8a (Small): Tier A / Restore / Tier B / CLI `[Small]`** | Tier A **`2,706.7 ms`**, restore `6.0 ms`, Tier B `552.4 ms`, CLI `498.7 ms` (`exit 0`) | Not run | Reliable backup | **PASS** | `journeys-7-8.json` *(note: `empirical-summary.md:99` listed `52.6 ms` for Tier A, contradicting JSON)* |
| **J8 (100M): Tier A backup `[Single]`** | **60,008.7 ms timeout** (writer held **45.8 s**) | Not run | ≤ 2,000 ms | **FAIL** | Lock released before write; JSON observed later (`empirical-summary.md:101`) |
| **J8 (100M): Tier B backup (`32.2 GB`) `[Single]`** | **`fetch failed` at 306.1 s** *(cause unresolved)* | Not run | Reliable backup | **FAIL** | Concurrent browse **during backup** (not crawl): `110.05 / 221.4 ms` (`deep_probes_100m.mjs:378-405`); harness deadline `600 s`, killed app on teardown; `12.81 GB .tmp` observed afterward; copy-rate ext. excl. verification: ~13 min (32 GB) / ~24 min *est.* (60 GB) |
| **J8b (Small): Upgrade `v18 → v20` `[Small]`** | Health `504.6 ms`, integrity `ok`, `groups_preserved=1` | Not run | No lost data | **Partial** | `saved_search_create_status=422` → saved-search preservation unverified (`journeys-7-8.json:31-38`) |

## Fault & Recovery Scenarios (Journey 7 — Separate from Crawl-Paired Table)

| Scenario (Source) | Measured Observation | Target | Verdict | Notes |
|---|---|---|---|---|
| **J7a (Automated): Drop mid-crawl** (`journeys-7-8.json`) | Already `succeeded` when sampled 4 s post-drop; post-reset poll `8.4 ms` | Recover/explain | **Inconclusive** | Actual interruption unverified |
| **J7b (Automated): Kill mid-crawl** (`journeys-7-8.json`) | Reopen health `511.8 ms`, integrity `ok`, job `queued` | No lost data | **Partial** | Integrity & requeue verified; final completion/coverage not captured |
| **J7c (Automated): `subst W:` unmount** (`journeys-7-8.json`) | Exited cleanly (`code=1`) < 15 s | Detect & explain | **PASS** | `DriveWatch` caught path disappearance |
| **Manual `task-403`: TLS drop & kill mid-crawl** (`empirical-summary.md:89-90`) | Drop: recovered `15.4 s`, coverage `100k/100k`. Kill: open `52 ms`, integrity `ok`, finished `4 s` | Recover/explain | **PASS** | Plain-English retry msg; quirk `94,000/94,000` |
| **Manual `task-409`: Kill & TLS drop mid-download** (`empirical-summary.md:91-92`) | Kill: open `34 ms`, integrity `ok`, SHA-256 `True`. Drop: kept `4/16` parts, recovered `6.9 s` | No lost data | **PASS** | Download fault (not crawl-paired) |
| **Manual `task-470`: Kill mid-group-delete** (`empirical-summary.md:93`) | Open `57 ms`, integrity `ok`, resumed `20k → 4k` | No lost data | **Partial** | Resume confirmed; completion unobserved |
| **Manual `task-312`: Unreachable provider** (`empirical-summary.md:95`) | `> 3.5 min` `queued`, `attempts=0` | Explain state | **FAIL** | Cause unresolved; no per-job waiting reason |

## Observed Writer-Lock Holds (`deep-probes-100m.json:385`, `root-100m`)

| Source Location (`WARN a write kept all others waiting`) | Worst Hold | Other Observed Holds |
|---|---|---|
| `crates/engine/src/storage/lifecycle.rs:1077:34` | **45,765 ms (45.8 s)** | 1× (Tier A backup) |
| `crates/engine/src/catalog/rejoin.rs:203:31` | **38,032 ms (38.0 s)** | 37,246 · 27,789 · 9,892 · 9,773 ms |
| `crates/engine/src/catalog/auto_grouping.rs:599:31` | **14,055 ms (14.1 s)** | 13,632 · 12,892 · 12,092 · 8,497 · 5,766 ms |
| `crates/engine/src/catalog/crawl_ingest.rs:642:31` | **6,062 ms (6.1 s)** | 1× *(uses `lock_after_others()`)* |

## Memory, Catalog & Log Growth (`root-100m`)

- **`bindiggity-app.exe` RAM (periodic PowerShell `1MB` binary sampling, not continuous peak):** Sampled peak **`351.8 MiB` WorkingSet**, **`339.1 MiB` PrivateMemory** (`journeys-1-6-100m.json:8512-8515`).
- **Phase 1 — Exact (`journeys-1-6-100m.json:8836-8868`):**
  - `catalog.db`: `31,938,220,032 B` → `31,963,729,920 B` (**`+25,509,888 B`**).
  - `catalog.db-wal`: `131,872 B` → `421,974,552 B` (`422.0 MB`).
  - RocksDB `message-index`: `2,562,484,940 B` → `2,562,526,814 B` (`+41,874 B`).
  - **`logs_bytes`: `0 → 0`** *(app stderr captured externally by harness, excluded from `logs/` directory size)*.
- **Phase 2 — Approximate rounded (`deep-probes-100m.json:298`):** `catalog.db` `~32,196.9 MB`; `catalog.db-wal` **`465.5 MB → 504.5 MB`** across the combined Tier A + Tier B backup probe *(max concurrent browse sample: `472.5 MB`)*.
- **Observed backup temp after teardown:** `.tierb-4d460482-3581-464a-97c4-cbaaec60a505.tmp` (`12,810.5 MB`).
- **166M-post / 60 GB extrapolation *(estimate)*:** ~53 GB `catalog.db` + ~4.3 GB `message-index` ≈ ~57–60 GB total; Tier B copy-rate extrapolation *excluding verification* (~42 MB/s) ≈ **~23–25 min**.
