# Part 3 — Performance, Loading Signs & Reliability Audit

**Commit audited:** `40a866d048d86228d7825735c2200202d4bdd0f6`  
**Catalog under test:** `root-100m` — **100,000,000 posts**, **18,500,136 files**, **406,249 sets**, **`35.78 GB` `catalog.db`** + **`2.56 GB` RocksDB `message-index`** (**`38.34 GB` total**), 85% of posts (~57% of files) in `alt.binaries.test.massive` ([`raw/seed-100m.json`](raw/seed-100m.json)).  
**Drive profiles:** Clean local NVMe vs calibrated `slow_io.py` **fsync contention** (10 workers, 128 MB, `read_ratio=0.3`, `fsync_every=1`; `write_fsync` p50 `1.16 → 4.56 ms`, p95 `1.32 → 7.02 ms`; **note:** random-read p50 stayed `0.006 ms` in both cases — slow reads were **not** simulated, [`raw/slow-io-calibration.json`](raw/slow-io-calibration.json)).  
**Raw evidence:** [`raw/journeys-fast-100m.json`](raw/journeys-fast-100m.json), [`raw/journeys-slow-100m.json`](raw/journeys-slow-100m.json), [`raw/loading-signs-100m.json`](raw/loading-signs-100m.json), [`raw/faults.json`](raw/faults.json), [`raw/docker-and-delete-kill.json`](raw/docker-and-delete-kill.json), [`raw/broken-media.json`](raw/broken-media.json), [`raw/upgrades-and-nzb.json`](raw/upgrades-and-nzb.json), [`raw/tierb-roundtrip.json`](raw/tierb-roundtrip.json).

---

## 1. Targets vs Measured UI Journeys (`100M` Posts, Chrome `1440×900`)

| Target | Fast Idle | Fast Crawl | Slow Idle | Slow Crawl | Status |
|---|---:|---:|---:|---:|---|
| **Usable first screen `≤ 1,000 ms`** | `32.0 ms` | `44.5 ms` | `34.3 ms` | `32.1 ms` | **Pass** |
| **Visible reaction `≤ 100 ms`** (view switches) | `30.5–65.6 ms` | `23.5–34.0 ms` | `32.5–51.8 ms` | `28.7–38.0 ms` | **Pass** |
| **No freeze `> 200 ms`** (`longtask` / scroll gap) | `0` (max `77 ms`, gap `16.9 ms`) | `0` (max `0 ms`, gap `16.8 ms`) | `0` (max `89 ms`, gap `16.8 ms`) | `0` (max `0 ms`, gap `16.8 ms`) | **Pass** |
| **No layout jump (`CLS ≈ 0`, `≤ 0.10`)** | **`0.4600`** *(session)* | **`0.4895`** *(session)* | **`0.4705`** *(session)* | **`0.4895`** *(session)* | **Fail (`BD-08`)** |
| Startup (`/api/v1/health`, warm OS cache) | `170.9 ms` | — | `1,239.8 ms` | — | **Pass** *(slow under fsync)* |
| Graceful stop | `41.9 ms` | — | `23.6 ms` | — | **Pass** |
| Reopen (`/api/v1/health`) | `777.5 ms` | — | `538.8 ms` | — | **Pass** |

**Memory snapshot (fast):** Idle `197.5 MB` WS (`307` handles, `42` threads, `15` TCP); active crawl `335.1 MB` WS (`356` handles, `43` threads, `13` TCP).

---

## 2. API Journey Timings — Median / Worst (ms, `n = 3`)

| Journey / Endpoint | Fast Idle | Fast Crawl | Slow Idle | Slow Crawl | HTTP |
|---|---:|---:|---:|---:|---:|
| `photos_default_p1` | `32.16 / 32.41` | `32.19 / 33.68` | `32.18 / 32.21` | `3.55 / 3.63` | `200` |
| `videos_default_p1` | `32.51 / 32.74` | `32.37 / 34.12` | `32.7 / 281.47` | `32.29 / 32.95` | `200` |
| `archives_default_p1` | `32.89 / 33.24` | `32.48 / 33.46` | `32.59 / 33.06` | `31.68 / 31.96` | `200` |
| `nzb_default_p1` | `31.76 / 32.56` | `32.95 / 34.46` | `32.01 / 32.29` | `31.97 / 32.2` | `200` |
| `massive_group_photos_p1` | `33.21 / 33.57` | `32.49 / 32.71` | `31.75 / 32.31` | `32.73 / 33.41` | `200` |
| `massive_group_videos_p1` | `33.02 / 33.7` | `31.35 / 33.34` | `32.87 / 32.98` | `32.57 / 32.76` | `200` |
| `massive_group_archives_p1` | `32.87 / 34.63` | `32.09 / 32.59` | `33.15 / 33.64` | `32.12 / 32.71` | `200` |
| `sort_size_desc` | `32.67 / 33.15` | `32.5 / 32.63` | `32.58 / 33.81` | `3.29 / 3.94` | `200` |
| `sort_filename_asc` | `33.11 / 33.54` | `32.07 / 32.71` | `32.38 / 32.52` | `3 / 3.6` | `200` |
| `sort_sender_asc` | `32.75 / 32.97` | `31.98 / 32.55` | `31.94 / 32.97` | `3.21 / 5.28` | `200` |
| `filter_sender_eq` | `32.05 / 78.78` | `63.18 / 79.28` | `33 / 77.86` | `32.26 / 80.46` | `200` |
| `filter_sender_contains` | `295.61 / 296.63` | `312.33 / 334.09` | `331.2 / 546.96` | `328.49 / 374.85` | `200` |
| `filter_ext_jpg` | `31.9 / 32.48` | `33.34 / 33.55` | `32.28 / 33.39` | `31.84 / 31.96` | `200` |
| `search_common_landscape` | `204.46 / 220.02` | `233.6 / 234.57` | `250.32 / 389.25` | `188.5 / 204.21` | `200` |
| `search_rare_token` | `31.22 / 31.75` | `31.8 / 32.18` | `30.98 / 32.03` | `31.7 / 33.39` | `200` |
| `summary_photos` | **`2014.13 / 2015.21`** | `1.6 / 1780.81` *(cache hit)* | **`2007.12 / 2009.48`** | `1.43 / 2.32` *(cache hit)* | `200` |
| `facets_photos` | `63.54 / 572.08` | `529.38 / 537.94` | `542.53 / 554.5` | `63.14 / 521.96` | `200` |
| `grouped_sender_photos` | `66.41 / 447.31` | `64.66 / 65.69` | `65.65 / 427.29` | `65.7 / 66.45` | `200` |
| `grouped_subject_photos` | `65.66 / 437.75` | `64.56 / 69.57` | `64.71 / 406.59` | `64.34 / 64.55` | `200` |
| `grouped_date_photos` | `64.27 / 392.36` | `65.07 / 65.62` | `65.23 / 391.19` | `63.48 / 65.39` | `200` |
| `thread_nodes_videos` | `32.17 / 32.19` | `32.11 / 32.58` | `31.71 / 33` | `31.43 / 33.06` | `200` |
| `sets_projection_photos` | **`2006.81 / 2008.04`** | **`2011.97 / 2017.14`** | **`2008.72 / 2014.68`** | `32.76 / 62.55` | `200` |
| `list_groups` | `1.47 / 1.67` | `1.5 / 1.73` | `1.48 / 1.55` | `1.32 / 1.55` | `200` |
| `list_jobs` | `1.32 / 1.33` | `1.52 / 1.58` | `1.76 / 1.83` | `1.47 / 1.54` | `200` |
| `download_queue` | `1.3 / 1.73` | `1.11 / 1.43` | `1.33 / 1.47` | `1.01 / 1.06` | `200` |
| `storage_diagnostics` | `805.51 / 805.73` | `810.6 / 811.88` | `813.93 / 856.64` | `198.9 / 211.75` | `200` |
| `preview_thumbnail_cold` | `2.65 / 96.51` | `1.89 / 2.14` | `1.87 / 126.41` | `1.41 / 1.74` | `503`* |
| `delete_many_manifest_100` | `15.82 / 595.81` | `607.74 / 620.9` | `323.1 / 723.35` | **`713.74 / 4494.31`** | `201` |
| `delete_many_plan_sender` | `73.28 / 200.46` | `72.04 / 92.33` | `103.42 / 138.49` | `68.99 / 71.38` | `200` |
| `queue_enqueue` | `4.93 / 378.49` | `8.8 / 369.18` | `7.66 / 265.69` | `46.96 / 70.94` | `201` |
| `queue_reorder` | `3.03 / 10.51` | `6.86 / 11.3` | `7.75 / 826.57` | `48.52 / 54.2` | `200` |
| `queue_cancel` | `11.76 / 709.37` | `17.46 / 28.06` | **`662.52 / 2433.15`** | `134.38 / 184.71` | `200` |

*\*Note on `preview_thumbnail_cold` (`503`):* The synthetic IDs sampled from `root-100m` do not exist on `nntp_sim.py`'s article store (seeded posts use synthetic IDs while simulator fixtures live at `1..=64` of media groups / `crawltarget`). No successful thumbnail creation was verified in the soak test either (see §5). Also note: `grouped_*_photos` (`~64–66 ms`) returned `pending: true` — these are **times to first response**; full completion time was not measured. `summary_photos` (`~2,010 ms`) reflects a deliberate 2-second long poll after rows render (`api.rs:910-912`). `CLS` was recorded as a **session total** across load, four view switches, and scrolling (`bench_journeys.mjs:212-266`); initial load alone was not isolated.*

**Where fsync contention hurts most:** SQLite write transactions competing with background `fsync`s (`delete_many_manifest_100` worst `4.49 s`, `queue_cancel` worst `2.43 s`, `queue_reorder` worst `827 ms`, startup under fsync `1.24 s`). Read-only indexed page-1 queries stay `~32 ms` (or `<4 ms` warm).

---

## 3. Anti-Lag / Loading Signs Pass/Fail Table ([`raw/loading-signs-100m.json`](raw/loading-signs-100m.json))

| Mechanism | Result | Evidence |
|---|---|---|
| **Cancelling replaced loads (`AbortSignal`)** | **Not Tested** | `audit_loading_signs.mjs:40-57` aborted its own Node `fetch` (`AbortError`), which does not prove UI or server cancellation. |
| **Approximate/estimated counts (`~6.6M`, `~2M`, …)** | **Pass** | Sidebar and summary visibly prefix unfinalized totals with `~` (`["~6.6M", "~2M", "~2.5M", "~3M"]`). |
| **Skeleton rows (delay / cleanup)** | **Pass** | `0` stuck skeletons after settle (`skeletons_stuck: 0`). *(Did not flash prematurely during fast cached search.)* |
| **`aria-busy` indicators cleanup** | **Pass** | `0` stuck `aria-busy="true"` nodes after settle. |
| **Background `"Working"` / elapsed timer** | **Partial / Fail (`BD-27`)** | After a 4.5 s search trace + 3 s settle, `working_elements: ["Counting…\n11 s", "11 s"]` was still running with no visible Stop button on the count itself. |
| **Layout reservation during load (`CLS`)** | **Fail (`BD-08`)** | Session total `CLS 0.4600–0.4895` across load + view switches + scroll (initial load alone not isolated). |
| **Delayed counts API honesty** | **Pass** | `summary` returned `pending: true, total_is_exact: false` (`2,017.8 ms`); `facets` returned `pending: true, total_matching: 0` (`1,913.7 ms`). |
| **Async hand-off tray rows (`HTTP 202`)** | **Pass** | Full Tier B backup returned `HTTP 202` in `2.0 s` with live byte progress (`730 MB / 1.76 GB`, [`raw/upgrades-and-nzb.json`](raw/upgrades-and-nzb.json)). |
| **Footer tooltip text accuracy** | **Fail** *(see [`04-TEXT-AUDIT.md`](04-TEXT-AUDIT.md))* | Default `BUSY` tooltip text mislabels failed footer switches. |

---

## 4. Fault-Injection & Recovery Matrix

| Fault Scenario | Result | Evidence |
|---|---|---|
| Wrong provider password (`NNTP 481`) | **Pass** | Clear 5-stage report (`local_limits`/`dns`/`connect`/`tls` passed, `sign_in` failed with status `481`); `integrity: ok` ([`raw/faults.json`](raw/faults.json)). |
| Provider connection drop + forced kill mid-crawl | **Partial (Catalog intact)** | Restarted cleanly (`integrity: ok`, 4 jobs persisted, `stuck_running_after_restart: 3` after 2 s sample; job completion not shown). |
| Forced kill mid-download | **Pass** | Reconciled partial copy, re-downloaded cleanly to `succeeded` (`local_copies: 1`, `integrity: ok`). |
| Forced kill mid-Tier-B backup | **Pass** | `leftover_tmp_after_restart: 0`, `receipts: 1`, `integrity: ok`. |
| Unplugged data drive (`subst W: /D`) | **Pass** | Clean exit `1` in `<15 s`; `integrity: ok` after remount *(exact stderr text was not captured in `raw/faults.json`)*. |
| Forced kill mid-group-removal | **Not Tested** | `test_docker_and_delete_kill.mjs:123` sent `DELETE` with no `{confirmed: true}` body (`group_removal.rs:32-36`), so removal never started (all 6 groups remained). |
| Interrupted `v21 → v22` `.nzb` migration (kill at 350 ms) | **Pass (resumed safely)** | Mid-state `integrity: ok` (`200` moved); resumed safely after restart (`94,015` moved, `56,037` remaining, `integrity: ok`; completion not observed, [`raw/upgrades-and-nzb.json`](raw/upgrades-and-nzb.json)). |
| Full Tier B backup restore (`--restore-tier-b`) | **Pass (small DB only)** | `18 MB` / `9,386`-file catalog restored in `156.4 ms`, `integrity: ok`, old catalog kept under `backups/` ([`raw/tierb-roundtrip.json`](raw/tierb-roundtrip.json)). Large-catalog restore **Not Tested**. |
| Malformed images & archives vs media worker | **Sandbox Pass / Decoder Not Tested** | `bindiggity-media-worker.exe` exited `1` in `12 ms` with `"worker requires AppContainer and Job Object"` ([`raw/broken-media.json`](raw/broken-media.json)) — no malformed file was actually decoded. |
| Docker weak Argon2id hash | **Pass** | Rejected at startup with exit `1` (`"invalid admin password hash"`). |
| Docker login throttle (`10` wrong passwords) | **Fail (`BD-13` / `F-040`)** | Valid password also received `429` during global lockout window. |
| OS disk-full (`ENOSPC`) & hardware sleep/wake | **Not Tested** | See [`08-UNTESTED-AND-OWNER-CHECKLIST.md`](08-UNTESTED-AND-OWNER-CHECKLIST.md). |

---

## 5. ≥4-Hour Soak Test (`244.45` Minutes) — **Pass (stability only: memory, handles, connections, integrity)**

Executed against `root-100m` (`36.08 GB → 36.91 GB`) + dual-provider TLS `nntp_sim.py` (`227` telemetry samples, `60 s` cadence). Raw data: [`raw/soak-summary.json`](raw/soak-summary.json), [`raw/soak-timeseries.json`](raw/soak-timeseries.json).

| Metric | Start (`0.04 m`) | After Warmup (`15.6 m`) | Mid (`122.3 m`) | End (`244.5 m`) | Peak | Verdict |
|---|---:|---:|---:|---:|---:|---|
| **Working set (MB)** | `177.31` | `226.20` | `238.29` | `237.64` | `242.58` | **Pass** (`+11.4 MB` over 3.8 h) |
| **Private memory (MB)** | `158.72` | `203.77` | `215.89` | `216.04` | `222.18` | **Pass** (`+12.3 MB` over 3.8 h) |
| **Handles** | `316` | `468` | `472` | `482` | `482` | **Pass** (`+14` over 3.8 h) |
| **Threads** | `39` | `37` | `36` | `36` | `45` | **Pass** |
| **TCP connections** | `11` | `5` | `9` | `9` | `11` | **Pass** (no leak observed) |
| **SQLite WAL (MB)** | `726.1` | `512.0` | `512.0` | `512.0` | `2,816.4` | **Pass** (`512 MB` flat after initial `2,816 MB` peak in first 4 min) |
| **`catalog.db` (GB)** | `36.083` | `36.188` | `36.633` | `36.912` | `36.912` | **Pass** (47 crawls × 5,000 headers) |
| **Message index (GB)** | `2.563` | — | — | `2.563` | — | **Pass** |
| **CPU (cumulative / avg)** | `5.47 s` | — | — | `12,999.45 s` | — | **Note:** `~88.6%` of one core avg across 244.45 min (cause not investigated) |
| **Server log size** | `0 B` | — | — | **`62.5 KB`** | `62.5 KB` | **Pass** (0 `ERROR` lines) |

- **Workload completed:** `679` browses, `679` searches, `679` thumbnail requests, `47` crawls (all 47 finished at 5,000 headers each), `76` accepted download requests (**`23` download jobs**: `21` succeeded, `2` failed; `7` distinct `8 KB` files), `15` cleaned copies. Thumbnail cache stayed `0` bytes and no media worker was observed in any of the `227` samples.
- **Errors & warnings:** **`0` server `ERROR` lines**. `1` counted health/browse/search error (operation not recorded by script; first appeared in the `3.81 min` sample, close to the `30,004 ms` read warning at `crates/engine/src/catalog/browse.rs:1289:27` during the initial `2,816 MB` WAL spike). Separately, **`340` requests failed** with `"the parts do not make up one complete file"` (consistent with ~half of the `679` thumbnail requests; `soak_test.mjs:177-182` did not count thumbnail failures in `totals.errors`). **`2` download jobs** (`48` and `55`) failed on overlapping parts (`IntegrityOrSecurity`). Exact counts are recorded in `raw/soak-summary.json` → `server_log_counts`.
- **Post-soak integrity:** The script's `600 s` `PRAGMA quick_check` timed out using Python's default `2 MB` SQLite cache; re-running read-only with a `512 MB` cache returned **`PRAGMA quick_check = ok`** in `1,258.5 s` (`20m58s`).
- **Limitation:** Because `soak_test.mjs` exited on the default `600 s` `quick_check` timeout, the per-bucket `15 m` latency summary JSON was not emitted before exit. Successful thumbnail creation and large downloads under soak remain **Not Tested** (see [`08-UNTESTED-AND-OWNER-CHECKLIST.md`](08-UNTESTED-AND-OWNER-CHECKLIST.md)).
