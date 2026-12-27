# Test Limitations & Untested Scenarios

This audit ran on the owner's Windows workstation (non-Administrator, 20 logical cores, `31.7 GB` RAM, `C:` NTFS NVMe SSD) using strictly isolated synthetic data under `%TEMP%\bindiggity-audit-scratch\`. No real catalog, downloads, drives (`F:`, `H:`, `X:`), or Usenet provider accounts were touched.

## Scale Tested vs Production Scale

- **Tested catalog (`root-100m`):** **`100,000,000` posts**, `10,500,118` files, `250,000` sets, `5,000` senders — **`31.94 GB` `catalog.db` + `2.56 GB` RocksDB `message-index` = `34.50 GB` total** (exceeds `31.7 GB` host RAM, forcing real disk reads).
- **Production catalog (owner context):** `~166,000,000` posts, `~60 GB` on encrypted exFAT.
- **All statements about 166M posts / 60 GB are estimates** extrapolated from observed 100M measurements (~1.66× larger; non-linear writer-lock, FTS, and backup effects may differ at 166M).
- **1M comparator provenance:** Smaller-catalog reference values cited in `JOURNEY_BENCHMARKS.md` come from `smoke-1m-v5.json` (`1,069,808` articles, pre-existing downloads, and an already-covered crawl) — **not** a matched cold idle baseline.
- **Multipart sender quirk in `nntp_sim.py`:** `nntp_sim.py` varied `sender` across parts of synthetic `crawltarget` articles (`SENDERS[(num * 13) % len(SENDERS)]`), so BinDiggity stored 250,000 crawled articles as 250,000 separate files (`journeys-1-6-100m.json:1268-1269`) rather than the idealized ~`60,000` total logical files implied by `nntp_sim.py:401-432` (3 multipart + 3 single-part files per 25-article cycle, approximately `30,000` of each across `10,000` cycles, *estimate*), creating higher file-row insert/grouping pressure.

## What Could Not Be Tested or Verified (and Why)

| Scenario | Reason Untested / Incomplete | Mitigation / Partial Coverage |
|---|---|---|
| **True encrypted exFAT volume (BitLocker/VeraCrypt/USB exFAT)** | Creating/mounting an exFAT VHDX requires Admin privileges (`IsAdmin=False`); owner's real `F:` drive is off-limits. | Calibrated 10-worker `slow_io.py` contention on `C:` (`write_fsync_p50`: `1.47 → 3.99 ms`, `p95`: `2.09 → 5.74 ms`). Real USB/encrypted exFAT tail latency can be substantially higher. |
| **OS-level disk-full (`ENOSPC`)** | Filling `C:` risks destabilizing Windows; fixed-size VHD requires Admin. | Observed backup temp (`12.81 GB` `.tierb-*.tmp` after teardown) and WAL (`504.5 MB`), but did not trigger live `ENOSPC`. |
| **True USB/exFAT hot-unplug mid-write** | No disposable volume without Admin. | Tested `subst W:` removal (`j7c`): exited cleanly (`code=1`) < 15 s. `subst` exercises path disappearance, not all USB driver I/O errors. |
| **Isolated J4 rapid-photo timing** | `drive_journeys.mjs:739-771` combines 10 staggered photos + 6 video thumbnails/plans into one timer. | Reported as combined wall time (`2,575.9 ms` idle / `928.4 ms` cached crawl); isolated rapid-photo latency marked **unmeasured**. |
| **Live crawl overlap during 2-conn uncached J4 thumbnails** | `deep_probes_100m.mjs` enqueued articles `250001–290000` (default sim ends at `250000`) and slept 1.5 s without sampling active jobs/connections. | Labeled as *"after crawl enqueue under 2-conn config (live overlap unverified)"*. |
| **Full 100M Tier B backup completion & disconnect attribution** | Client hit `TypeError: fetch failed` at `306.1 s` (cause unresolved; harness deadline `600 s`), and teardown killed the app — cannot prove disconnect alone orphaned `.tierb-*.tmp`. | Full Tier B backup + CLI `--restore-tier-b` passed on `45.9 MB` root (`498.7 ms`, `exit 0`). 100M/166M durations are **copy-rate extrapolations excluding verification**. |
| **Automated `j7a` drop, `j7b` finish & full mid-delete** | `j7a` was already `succeeded` when first sampled 4 s post-drop (`8.4 ms` post-reset poll; actual interruption unverified). `j7b` verified integrity + requeue only (no completion/coverage check). Manual `task-470` confirmed delete resumed (`20k → 4k`), not full completion. | Manual `task-403` / `task-409` verified TLS drop recoveries (`15.4 s` / `6.9 s`) and exact SHA-256 on download. |
| **Saved-search preservation across `v18 → v20` upgrade** | `fault_and_upgrade.ps1` got `saved_search_create_status: 422` (`journeys-7-8.json:31-38`). | Verified schema `18 → 20`, `integrity: ok`, `upgrade_health_ms: 504.6 ms`, `groups_preserved=1`; saved-search preservation marked **unverified**. |
| **Full `v18 → v20` upgrade on 100M catalog** | Seeding a second 34.5 GB schema-v18 catalog would take ~35 min and 35 GB. | Verified on small catalog only; 100M timing is an estimate. |
| **Real H.264/AAC MP4 & MKV transcoding** | Bundled `ffmpeg.exe` omits `lavfi`, `rawvideo`, `libx264`, and `matroska` muxer. | Generated PIL JPEGs, RIFF MJPEG-AVI, and bundled-ffmpeg VP9 WebM; verified sandboxed thumbnails (12/12 JPEG, 6/6 WebM+AVI). |
| **1,000+ DOM row scrolling (`Continuous scrolling`)** | Default 100-per-page view uses `Next` pagination. | Tested 100-row sweeps (0 empty-scroller samples/reversals, `16.8–33.4 ms` max rAF gap); multi-thousand-row scroll remains a **suspicion**. |
| **Per-process Chrome memory & continuous server RAM peak** | `Get-Process chrome` aggregated all Chrome processes; `bindiggity-app.exe` used periodic PowerShell `1MB` binary sampling. | Reported `bindiggity-app.exe` as sampled peak **`351.8 MiB` WS / `339.1 MiB` private**; Chrome memory excluded. |
| **Live WebView2 interactive DOM & first-content timing** | `BinDiggity.exe --window-check` includes a 2 s maximize check (`shell/check.rs:82-89`) and exposes no CDP port. | Recorded total `--window-check` (`2,507.2 ms`, NOT a pure first-content time); Chrome CDP used for DOM probes. |
| **Real Usenet provider quirks (CDNs, rate limits, `XZVER`)** | Off-limits per audit rules. | Exercised TLS authentication and observed NNTP `480`. The simulator also implements `481`, which was not independently verified in this run. |
