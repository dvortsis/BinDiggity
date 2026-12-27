# BinDiggity Daily-Use Audit Harness

Repeatable scripts for auditing BinDiggity at 100M+ post scale under simulated dual-provider TLS NNTP and calibrated slow-drive contention. Zero edits to application code; all data lives in isolated temporary directories.

## Components

| Script | Purpose |
|---|---|
| `seeder/` | Standalone Rust bulk seeder (`rusqlite` + `rocksdb` + `blake3`) creating a schema-v20 `catalog.db` + RocksDB `message-index` with generic `alt.binaries.test.*` groups and real media fixture metadata. |
| `nntp_sim.py` | Dual-provider TLS NNTP simulator (`sim-primary`, `sim-fill`) with self-signed CA cert, deterministic on-the-fly articles (`--crawl-articles`), PIL JPEGs, RIFF MJPEG-AVI, FFmpeg VP9 WebM, 2 MiB binary archive, and HTTP fault-injection API (`/status`, `/fault`, `/reset`). **`--ffmpeg` is required** for real VP9 WebM fixtures; without it `nntp_sim.py:261-274,382` substitutes binary placeholder data. |
| `slow_io.py` | Calibrated random 4 KiB read/write + `fsync` load generator approximating encrypted exFAT I/O latency without Admin privileges. |
| `drive_journeys.mjs` | Zero-dependency Node + Chrome CDP driver running Journeys 1–6 (Idle and During-Crawl), recording latencies, `rAF` gaps/`longtask`, scroll checks, sampled memory, SHA-256 download checks, NZB round-trip, and disk/WAL/`logs/` growth. |
| `deep_probes_100m.mjs` | Separate follow-up probe script: FTS/facets/threaded/playback shapes, uncached photo/video previews after crawl enqueue (2-conn config), Chrome scroll + button inventory, and 100M Tier A/B backup timing & WAL growth. |
| `fault_and_upgrade.ps1` | Runs Journey 7 (automated drop/kill + `subst W:` unmount) and Journey 8 (small-catalog Tier A/B backup, CLI restore, and `v18 → v20` upgrade). **Safety warning:** recursively deletes selected scratch roots inside `-WorkDir` and unconditionally runs `subst W: /D` — ensure drive letter **`W:` is unused** before running, or pass `-SkipFaults` to `run_audit.ps1`. |
| `run_audit.ps1` | End-to-end orchestrator running calibration, root pre-init (`<ScratchDir>\root-audit`), seeder, simulator, Journeys 1–6, and (only when `-PrevAppExe` is supplied and `-SkipFaults` is omitted) Journeys 7–8. |

## Prerequisites

- Rust toolchain (for `seeder/` and release binaries)
- Python 3.11+ with `cryptography` and `Pillow`
- Node 22+ with global `WebSocket` and `fetch` (tested on Node 26.15.1)
- Google Chrome at `C:\Program Files\Google\Chrome\Application\chrome.exe`
- **`ffmpeg.exe` + `ffprobe.exe` (required to reproduce real VP9 WebM media fixtures)**

## Safe Quick Re-run (`run_audit.ps1`)

Always use **fresh** `-ScratchDir` and `-ResultsDir` directories so existing audit evidence is never overwritten:

```powershell
pwsh -File audit-report-2026-12-26-daily-use/harness/run_audit.ps1 `
  -AppExe target/release/bindiggity-app.exe `
  -PrevAppExe <path-to-previous-release-exe> `
  -StaticDir frontend/dist `
  -FfmpegExe <path-to-ffmpeg.exe> `
  -Posts 100000000 `
  -CrawlArticles 250000 `
  -ScratchDir "$env:TEMP\bindiggity-audit-rerun" `
  -ResultsDir "audit-rerun-results"
```

**Optional flags:** `-SkipSeed` (reuse `<ScratchDir>\root-audit`), `-SkipFaults` (skip `fault_and_upgrade.ps1` and `subst W:`).

**Outputs written to `-ResultsDir`:** `slow-io-calibration.json`, `seeder-summary.json` *(only when seeding runs, i.e., `-SkipSeed` omitted)*, `journeys-1-6.json`, and (only when `-PrevAppExe` is passed without `-SkipFaults`) `journeys-7-8.json`. `run_audit.ps1` stops both `nntp_sim.py` and `slow_io.py` when finished, and does **not** run `deep_probes_100m.mjs`, `BinDiggity.exe --window-check`, or the manual fault campaigns (`task-403`, `task-409`, `task-470`).

## Running `deep_probes_100m.mjs` Separately

Requires an already-seeded root with `alt.binaries.test.crawltarget` (**hardcoded `group 6`, `epoch 19`** at `deep_probes_100m.mjs:266-268`). Verify epoch `19` against `journeys.j2_crawl.coverage.providers[].epoch_id` and group `6` against `journeys.j6_hide_block_delete.group_remove_plan.plan.group_id` and `.group_name` in your `journeys-1-6.json`. Because `run_audit.ps1` stops its background helpers and leaves `stop.flag` behind (`slow_io.py:197-200` exits immediately if an existing flag is present), use **three separate shells** — omit `--stop-file` or point to a fresh, absent path — and confirm both helpers remain active before launching the probe:

```powershell
# Shell 1: Extended-range NNTP simulator (blocks until stopped)
python audit-report-2026-12-26-daily-use/harness/nntp_sim.py `
  --dir "$env:TEMP\bindiggity-audit-rerun\nntp-sim-ext" `
  --crawl-articles 290000 `
  --ffmpeg <path-to-ffmpeg.exe> `
  --ready-file "$env:TEMP\bindiggity-audit-rerun\nntp-sim-ext\ready.json"

# Shell 2: Calibrated 10-worker slow_io load (fresh absent stop flag; blocks until stopped)
python audit-report-2026-12-26-daily-use/harness/slow_io.py run `
  --dir "$env:TEMP\bindiggity-audit-rerun\io-load" `
  --workers 10 --worker-mb 128 --read-ratio 0.3 --fsync-every 1 `
  --stop-file "$env:TEMP\bindiggity-audit-rerun\io-load\stop-deep.flag"

# Shell 3: Deep probes (after confirming Shells 1 and 2 are running)
node audit-report-2026-12-26-daily-use/harness/deep_probes_100m.mjs `
  --app-exe target/release/bindiggity-app.exe `
  --root "$env:TEMP\bindiggity-audit-rerun\root-audit" `
  --sim-ready "$env:TEMP\bindiggity-audit-rerun\nntp-sim-ext\ready.json" `
  --static-dir frontend/dist `
  --ffmpeg <path-to-ffmpeg.exe> `
  --out "audit-rerun-results\deep-probes-100m.json"
```

When finished, create `stop-deep.flag` (or Ctrl+C) and stop Shells 1 and 2 before cleanup.

## Separate Manual Procedures

- **Windows WebView2 shell check:** Run `BinDiggity.exe --window-check` against the isolated root (note `shell/check.rs:82-89` includes a 2 s maximize wait before exit).
- **Targeted fault campaigns (`task-403`, `task-409`, `task-470`):** Performed manually against isolated `100k`/`1M` roots using `nntp_sim.py` `/fault` endpoints and `taskkill /F` mid-crawl, mid-download, and mid-group-delete (results summarized in `../results/empirical-summary.md`).

Delete `-ScratchDir` after reviewing outputs in `-ResultsDir`.
