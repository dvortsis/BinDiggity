# Empirical Evidence Packet — BinDiggity Daily-Use Audit (main @ `d87f8ed`)

## Test Setup
- **Binary:** Release builds (`cargo build --release --bin bindiggity-app --bin bindiggity-media-worker --bin BinDiggity`), `frontend/dist` rebuilt fresh (`vite v6.4.6`).
- **Catalog (`root-100m`):** `100,000,000` posts (`articles`), `10,500,118` files, `250,000` sets, `5,000` senders, 5 seeded groups (`alt.binaries.test.{photos,videos,archives,mixed,large}`).
  - `catalog.db`: `31,938,220,032` bytes (`31.94 GB` / `29.74 GiB`, `319 bytes/article`, `7,797,417` 4 KiB pages)
  - RocksDB `message-index`: `2,562,484,940` bytes (`2.56 GB` / `2.39 GiB`)
  - Total on-disk catalog: **`34.50 GB` (`32.13 GiB`)** — exceeds host RAM (`31.7 GB`).
  - Seeder build time: `1,879.43s` (`31m19s`).
- **Providers:** Dual-provider TLS NNTP simulator (`nntp_sim.py`, `sim-primary` + `sim-fill`, self-signed CA via `BINDIGGITY_CA_CERT_FILE`, real PIL JPEGs + pure-Python MJPEG-AVI + bundled-ffmpeg VP9 WebM + 2 MiB 16-part binary archive).
- **Slow-drive contention (`slow_io.py`):** 10 workers x 128 MB, `read_ratio=0.3`, `fsync_every=1` on the same NVMe volume. Calibrated latency: baseline `write_fsync_p50=1.468ms` (`p95=2.088ms`) → stressed `write_fsync_p50=3.992ms` (`p95=5.741ms`).
- **Host:** Windows non-admin, 20 logical cores, 31.7 GB RAM, `C:` NTFS SSD (`298–334 GB` free).
- **Targets:** visible response ≤ 200 ms, useful content ≤ 2 s, no freeze > 500 ms, no lost data, stuck jobs recover or explain themselves, counts/progress/status true.

## Measured Results Summary

### Journey 1 — Start and reach a usable list (`root-100m`, 34.50 GB)
- `bindiggity-app.exe` startup: `catalog_ms=40`, `state_ms=71`, `ready_ms=568` (`process_to_health_ms=661.4`, `process_to_nonce_ms=1864.9`, `auth_bootstrap_ms=9.7`). (Second launch in `deep_probes`: `catalog_ms=426`, `state_ms=451`, `ready_ms=682`.)
- Real Chrome headless UI navigation to usable shell: `ui_first_usable_ms=1150.9`, `max_long_task_ms=85`, `layout_shifts_sum=0.0923`.
- Real Windows WebView2 shell (`BinDiggity.exe --window-check` on 34.50 GB catalog): **`2507.2 ms`** (breaches 2 s useful-content target by 507 ms).

### Journey 2 — Add group, crawl, stop & resume (`root-100m`, 250k crawltarget)
- `POST /api/v1/groups` (`alt.binaries.test.crawltarget`): **`6803.9 ms`** (34x over 200 ms target!).
- `POST /api/v1/crawls/estimate`: `72.7 ms` (`200 OK`). (Note: on 1M smoke-v1 it was `1551.4 ms` once cold.)
- `POST /api/v1/jobs/{id}/pause` (job 4, `header_crawl`, 250k): **`11244.9 ms`** (`11.24s` to reach `paused`, `paused_done=2000`, 56x over 200 ms!).
- `POST /api/v1/jobs/{id}/resume` (job 4): **timed out waiting 240,220.2 ms (`240.2s`)** — **job 4 stayed starved in `queued` at `2000/250000` (0.8%)** while auto-queued `job 7` (`header_crawl`, `228,000` articles) ran ahead of it at ~400 articles/s (vs ~10,000 articles/s on 1M)!
- Later, when `job 7` finished, `job 4` finally succeeded with **`progress_done=1, progress_total=1`** (confusing jump from `2000/250000` to `1/1`).
- **Mid-flight writer-lock stalls logged verbatim on `root-100m` (`WARN bindiggity_engine::catalog::repository: a write kept all others waiting`):**
  - `crates\engine\src\storage\lifecycle.rs:1077:34` — **`ms=45765` (45.8s!)** (during Tier A backup!)
  - `crates\engine\src\catalog\rejoin.rs:203:31` — **`ms=38032`, `ms=37246`, `ms=27789`, `ms=9892`, `ms=9773`** (up to **38.0s**!)
  - `crates\engine\src\catalog\auto_grouping.rs:599:31` — **`ms=14055`, `ms=13632`, `ms=12892`, `ms=12092`, `ms=8497`, `ms=5766`** (up to **14.1s**!)
  - `crates\engine\src\catalog\crawl_ingest.rs:642:31` — **`ms=6062` (6.1s!)**
- **1M smoke coverage truth:** `listed: 20000, read: 20000, unread: 0, unreadable: 0`.
- **100M mid-crawl coverage snapshot:** `listed: 250000, read: 118000, unread: 132000`. Note: `nntp_sim.py` varied sender per part, so BinDiggity created 250,000 separate files (correct behavior for mismatched senders).
- **WAL growth during `root-100m` crawl + probes:** `catalog.db-wal` grew from `0.13 MB` → **`422.0 MB`** (J1–J6) → **`465.5 MB`** (start of deep probes) → **`504.5 MB`** (during Tier B backup)!

### Journey 3 — Scroll, filter, search, sort, group & threaded (`root-100m`)
API latencies (median / worst ms, 5 reps each):
| Operation | Idle | During Crawl |
|---|---|---|
| `default_photos_followed` | 3.82 / 4.06 | 108.9 / 110.38 (**28x slower**) |
| `default_videos_followed` | 110.05 / 120.88 | 108.45 / 110.78 |
| `largest_group_archives` | 3.56 / 88.35 | 3.4 / 4.31 |
| `sort_size_desc_photos` | 3.4 / 4.25 | 108.94 / 110.48 (**32x slower**) |
| `sort_name_asc_photos` | 3.67 / 3.81 | 108.18 / 108.66 (**29x slower**) |
| `sort_sender_asc_videos` | 108.31 / 434.8 | 109.12 / 109.9 |
| `filter_sender_photos` | 140.6 / **1978.04** | 125.3 / 125.53 |
| `fts_common_landscape` | **2134.23 / 2299.16** (`pending=true, items=0, total_distinct=4,109,871`) | **2150.55 / 2263.19** |
| `fts_rare_photo_001` | 108.63 / 109.63 (1 row) | 108.67 / 111.63 (1 row) |
| `fts_miss_zzzznonexistent` | 108.92 / 109.41 (0 rows) | 109.64 / 137.72 (0 rows) |
| `grouped_photos_by_sender` | 62.79 / **786.99** | 63.64 / 64.42 |
| `threaded_videos_root` | 63.16 / **649.29** (`pending=true, branches=50`) | 61.77 / 191.32 |
| `facets_photos_default` | 62.62 / **2057.09** (`pending=true, total_matching=0`) | 63.22 / **2113.57** |
| `query_supersession_5x150ms` | wall **3116.8** (latencies: 2277, 2713, 2806, 2573, 1809 ms) | wall **3035.7** (3036, 2153, 2279, 2245, 1826 ms) |
| `query_summary_photos` | **2010.89 / 2016.82** (`pending=true, total_distinct=4,024,871, exact=false`) | **2006.33 / 2009.79** |

- **Deep FTS follow-up (`deep_probes_100m.json`):** `fts_landscape` (actual SQLite FTS matches: **375,000**) first returned in **2,767.2 ms** with **`pending: true, items: 0, total_distinct: 4,109,871` (all photos — NOT the 375k search matches!)**. After **6 polls / 15,075.6 ms (15.1 seconds!)**, it was **STILL `pending: true, items: 0, total_distinct: 4,109,871`!**
- **Real Chrome UI scroll (`root-100m`):** `Photos` rendered 100 rows (`scrollHeight=6859, clientHeight=697`), 20–30 sweep steps, **0 blank frames, 0 unexpected scroll jumps, `max_raf_gap_ms`: 16.8 ms idle / 33.4 ms during crawl, 0 long tasks, CLS 0.0016**. Tab switches (`Videos`, `Archives`, `Discover`): 13–20 ms.
- **Note:** Because 100 rows per page uses `Next` pagination (or user has to pick page size dropdown: 25/50/100/250/500/1000/2500/5000/Unlimited), there was no `Load more` button in default 100-per-page view. Also observed duplicate `"Add"` buttons in `sampleButtons` (`["Add", "Add", ...]`).

### Journey 4 — Preview images & video (`root-100m`)
- **Idle:** Photo thumbnail (12 real JPEGs via sandboxed worker): median `65.14 ms`, worst `78.8 ms` (all 200). Photo full: median `2.97 ms`, worst `10.54 ms`. Rapid step 10x100ms: `2575.9 ms` wall (all 200). Video thumbnail (6 WebM + AVI via sandboxed FFmpeg): median `192.95 ms`, worst `396.33 ms`. Playback plan: median `51.5 ms`, worst `59.48 ms`.
- **Cached during crawl:** Photo thumb `1.45 ms`, photo full `1.91 ms`, video thumb `1.44 ms`, playback `0.96 ms`.
- **Uncached during 2-connection crawl (`deep_probes_100m.json`):** Photo thumbs (`id=13..24`): median `61.55 ms`, worst **`349.7 ms`** (all 200). Video thumbs (`id=71..76`, WebM + AVI): median **`225.35 ms`**, worst **`283.1 ms`** (all 200).
- **Truthfulness / UX defect in `/api/v1/playback/{65,66}`:** Both WebM (`vp9`) and AVI (`mjpeg`) returned:
  `{"status":"unsupported","mode":"direct","original_plays":false,"transcode_available":false,"transcode_enabled":false,"reason":"This browser cannot play the converted video."}`
  — Misleading message! It says "cannot play the *converted* video" even though `transcode_enabled: false` and `transcode_available: false` (conversion wasn't even attempted or turned on!).

### Journey 5 — Queue, reorder, pause, finish downloads & NZB export (`root-100m`)
- Queue 6 files (4 x 2 MiB 16-part archives + 2 videos), set `at_once=1`, pause queue, move last job to `"first"`:
  - **`POST /api/v1/downloads/queue/move` (`reorder_ms`): `25,421.6 ms` (25.4 SECONDS!!)** — **127x over 200 ms target!** (On 1M posts it was `4.4 ms`!)
  - **Queue completion wall time:** `272,177.7 ms` (`272.2s` = **4.5 minutes**!) while background crawl `job 7` was still active!
    - Job 8 (2 MiB): **`90,112 ms` (timed out polling)** — later succeeded
    - Job 9 (2 MiB): **`90,234 ms` (timed out polling)** — later succeeded
    - Job 10 (2 MiB): **`86,740 ms`**
    - Jobs 11, 12, 13 (after crawl finished): `314 ms`, `309 ms`, `1 ms`!
    (On 1M idle: 4 x 2 MiB archives finished in `1,248 ms` total!)
  - **SHA-256 integrity:** **4 / 4 archives matched `sample_payload.bin` byte-for-byte (`match: true`, 2,097,152 bytes each)!**
  - **NZB export (1,000 photos):** `270.0 ms` (`336,525` bytes XML), round-trip `/api/v1/nzb/preview`: `85.5 ms` (`200 OK`).

### Journey 6 — Hide, block, delete large selections while browsing (`root-100m`)
- Hide 50 files sequentially: `wall_ms=1173.8` (50/50 OK). Concurrent browse jumped from **`3.82 ms` idle → `109.98 ms` median / `119.57 ms` worst** (**29x slower**!).
- `POST /api/v1/categories/policy/plan` (hide 1 sender on 100M): **TIMED OUT > `30,009.9 ms` (`30s`)**! (On 1M: `67.7 ms`!)
- `POST /api/v1/categories/delete/plan` (delete 1 sender's photos on 100M): **TIMED OUT > `30,001.6 ms` (`30s`)**! (On 1M: **`2,423.3 ms`** for only 8 matching files!)
- `POST /api/v1/groups/6/remove/plan` (250k articles/files): **`9,783.8 ms` (`9.78s`!)** (On 1M/20k: `225.2 ms`!).
- `GET /api/v1/storage/diagnostics` at end of `root-100m` run: **TIMED OUT > `30,000 ms` (`30s`)**!

### Journey 7 — Break things (`root-1m` / isolated roots)
- **Mid-flight TLS drop during crawl (`task-403`):** Kept `6,000/100,000`, plain-English error `"Your provider could not be reached or stopped answering. Finished work is kept, and this is tried again by itself."`, auto-recovered in `15.4s`, exact final coverage `100,000/100,000`. Minor count confusion: finished job reported `94000/94000` (remaining range after requeue) and `attempts=1` (reset).
- **Hard kill (`taskkill /F`) mid-crawl (`task-403`):** `PRAGMA integrity_check: ok`, reopened in `52 ms`, auto-resumed (`attempts=2`) and succeeded (`10000/10000`) within 4s.
- **Hard kill (`taskkill /F`) mid-download (`task-409`):** `PRAGMA integrity_check: ok`, `reconciled finalized=0 abandoned=1 residuals_removed=1`, reopened in `34 ms`, auto-resumed and succeeded in `2.1s`, exact **SHA-256 match `True`**.
- **Mid-download TLS drop (`task-409`):** Kept `4/16` parts (`524,288 / 2,097,152`), same plain-English message, auto-recovered in `6.9s`.
- **Hard kill (`taskkill /F`) mid-group-delete (`task-470`):** `PRAGMA integrity_check: ok`, `group 6` marked `followed=0`, `fg6=20000` → reopened and **automatically resumed deleting** (`fg6` dropped to `4000` within 4s).
- **`subst W:` unmount (`j7c`):** `DriveWatch` detected removal and exited cleanly (`exit_code=1`) within 15s.
- **Unreachable provider on queued crawl (`task-312` observation):** Job 10 sat in `queued` with `attempts=0` for >3.5 min when simulator port was stale/unreachable (needs root-cause check on whether queued crawls explain unreachable state or retry visibly).
- **Log wording bug (observed across `task-403`, `task-409`, `task-470`):** Network and auth errors are logged wrapped inside `"internal persistence error: NNTP crawl error (TransientRemote): ..."` / `"internal persistence error: NNTP crawl error (UserOrConfigAction): NNTP status 480"`.

### Journey 8 — Backup, restore & update
- **Small catalog (`journeys-7-8.json`):** Tier A backup `52.6 ms` / restore `6.0 ms` (`200 OK`). Tier B backup `552.4 ms` (`45.9 MB`). CLI `bindiggity-app.exe --restore-tier-b` exit `0` in `498.7 ms`, keeping replaced catalog under `backups/replaced-catalog-...`.
- **100M catalog (`deep_probes_100m.json`):**
  - **Tier A backup:** **TIMED OUT client at `60,008.7 ms`**! Held global catalog writer lock for **`45,765 ms` (45.8s)** at `crates\engine\src\storage\lifecycle.rs:1077:34`, yet finished writing `tier-a-...json` right at 45.8s!
  - **Tier B backup (32.2 GB SQLite):** Failed client connection (`fetch failed`) after **`306,106.7 ms` (`5m06s`)**, leaving behind a **`12,810.5 MB` (12.8 GB) `.tierb-...tmp` file** (~42 MB/s throughput → ~12.8 min for 32 GB, **~24 min estimated for 60 GB**). `catalog.db-wal` grew from `465.5 MB → 504.5 MB` during backup. Concurrent browse stayed responsive (`median=110.05 ms`, `worst=221.4 ms`).
- **Update from previous version (`3e36ea4` schema v18 → `d87f8ed` schema v20):** Migrated cleanly in `504.6 ms` (small catalog), `PRAGMA integrity_check: ok`, groups preserved (`1`).

### Process Memory
- `bindiggity-app.exe` on 100M posts (34.50 GB DB): peak WorkingSet **`351.8 MB`**, PrivateMemory **`339.1 MB`** (very disciplined RAM usage!).
- `chrome.exe` (headless, includes any other background tabs/processes on machine): not cleanly attributable per-tab without PID tree filtering (note in `TEST_LIMITATIONS.md`).
