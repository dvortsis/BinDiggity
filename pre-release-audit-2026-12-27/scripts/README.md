# Pre-Release Audit Scripts (`2026-12-27`)

All scripts target **isolated synthetic catalogs** using generic `alt.binaries.test.*` newsgroup names and never touch the owner's real catalog, downloads, drives (`F:`, `H:`, `X:`), `%LOCALAPPDATA%\BinDiggity\`, or live Usenet accounts.

## Prerequisites

- Built release binaries copied to `%TEMP%\bindiggity-prerelease-audit\bin\` (`bindiggity-app.exe`, `BinDiggity.exe`, `bindiggity-media-worker.exe`, `ffmpeg.exe`, `ffprobe.exe`, plus `ui\` from `frontend/dist/`).
- Node 22+ (tested on Node v26.15.1), Python 3.11+ with `cryptography` and `Pillow`, Rust toolchain (for `seeder/`).
- Google Chrome at `C:\Program Files\Google\Chrome\Application\chrome.exe`.

## Scripts

| Script | Purpose |
|---|---|
| `lib.mjs` | Shared zero-dependency Node helper (`ApiClient`, `CdpClient`, `launchApp`, `launchChrome`, `cloneRoot`, `snapshotDisk`, `samplePidStats`, `defaultQueryAst`). |
| `seeder/` | Standalone Rust bulk seeder updated for migrations `0001`–`0022`, `--max-schema <N>` (for `v18`/`v20`/`v21` upgrade testing), and an 85%-in-one-group distribution (`alt.binaries.test.massive`). |
| `nntp_sim.py` | Dual-provider TLS NNTP simulator (`sim-primary`, `sim-fill`) with consistent multipart senders (fixed from 2026-12-26 harness), `.nzb` fixtures, PIL JPEGs, AVI/WebM videos, 2 MiB archives, and `/fault` API. |
| `slow_io.py` | Calibrated 10-worker 4 KiB random read/write+`fsync` contention generator simulating slower storage without Admin privileges. |
| `extract_all_strings.py` | Extracts candidate user-facing strings across `frontend/src/`, `crates/server/src/failure_text.rs`, `crates/desktop/src/`, and `packaging/windows/installer.nsi` into `text-inventory.csv`. |
| `test_rules_correctness.mjs` | Part 1 small-catalog truth table (Hide/Block/Protect conflicts, exceptions, `source_observation` set leak, `auto_delete`, `or(archives, nzb)`, flat-rule depth, download-deletion safety). |
| `test_rules_builder_ui.mjs` | Part 1 Chrome CDP UI checks for `RuleBuilder` (mouse, touch emulation at 390 px, keyboard `Ctrl+Z`, unfinished rule, `beforeunload`, draft retention). |
| `bench_rules_scale.mjs` | Part 1 scaling benchmark at `1`, `10`, `100`, and `1,000` rules (broad text, many senders, nested OR, exceptions, Hide/Block/Protect overlap), idle and during crawl. |
| `test_live_errors.mjs` | Part 2 live error triggering suite (offline mode, all providers disabled, playback missing `codecs`, NZB mismatch, bad JSON/version/ID/CSRF/restore/profile). |
| `bench_journeys.mjs` | Part 3 main journeys benchmark (idle & during crawl, fast & simulated slow drive, ≥3 reps median & worst) + Chrome CLS, `longtask`, scroll rAF gaps, quit & reopen. |
| `audit_loading_signs.mjs` | Part 3 verification of skeletons, "Working", `aria-busy`, delayed/approximate counts, and `AbortSignal` supersession. |
| `test_faults.ps1` | Part 3 fault-injection battery (wrong password `481`, dropped provider + kill mid-crawl, kill mid-download, kill mid-backup, `subst W:` unplugged drive). |
| `test_docker_and_delete_kill.mjs` | Part 3/5 Docker-mode login throttling (`F-040`), weak Argon2id rejection, and forced-quit mid-group-removal recovery. |
| `soak_test.mjs` | Part 3 ≥4-hour (245-min) soak test (crawls, downloads+cleanup, browsing/search/thumbnails) logging every 60s to JSONL + 15-min latency buckets. |
| `bench_massive_scale.mjs` | Part 4 scale curve + `EXPLAIN QUERY PLAN` attribution across DB/server/API. |
| `test_upgrades_and_nzb.mjs` | Part 5 upgrades from `v18`, `v20`, and `v21-large` (5M posts, 150k `.nzb`) → `v22`, `.nzb` migration timing, interrupted upgrade recovery, and async Tier B backup. |
| `test_first_use_security_a11y.mjs` | Part 5 clean-root first use, outbound request capture, CSP/headers, loopback-only bind, secret log scan, hostile NZB import/XSS, SQLite↔API accuracy, a11y/200% zoom/320 px/reduced motion. |
| `test_broken_media.mjs` | Part 5 malformed JPEG/PNG/RAR5/ZIP fail-closed test against `bindiggity-media-worker.exe`. |
| `prototypes/proto1_rollups.py` | Part 4 Prototype 1: group-scoped `WITHOUT ROWID` incremental rollup tables (`day+ext`, `sender`) with exactness check, `dbstat` size overhead, backfill time, and 50×5,000 simulated crawl write overhead. |
| `prototypes/proto2_sort_jump_trigram.py` | Part 4 Prototype 2: group-scoped sort/jump-to-letter tables + `idx_file_groups_date` jump-to-date + FTS5 `trigram` vs `instr()` on 1M-file sample. |

## Typical Run Order

```powershell
# 1. Calibrate slow_io
python scripts/slow_io.py calibrate --dir $env:TEMP\bd-audit\io-load --out raw/slow-io-calibration.json

# 2. Seed small, upgrade (v18/v20/v21-large), and 100M-post catalogs
#    (pre-init each root with bindiggity-app.exe first so Windows NTFS private DACL matches runtime)
bindiggity-audit-seeder.exe --out $env:TEMP\bd-audit\roots\root-100m --posts 100000000 --max-schema 22

# 3. Start dual-provider TLS NNTP simulator
python scripts/nntp_sim.py --dir $env:TEMP\bd-audit\sim --crawl-articles 500000 --ffmpeg <ffmpeg.exe> --ready-file $env:TEMP\bd-audit\sim\ready.json

# 4. Run functional, scale, fault, and 4h soak suites (see raw/*.json for exact captured outputs)
```
