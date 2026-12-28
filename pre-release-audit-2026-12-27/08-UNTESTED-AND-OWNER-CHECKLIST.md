# What Could Not Be Tested — And Ordered Owner Test Checklist

## 1. Scenarios Not Tested Here (and Why)

| Area | What Stays Untested | Why It Could Not Be Tested Here | Partial Coverage Achieved |
|---|---|---|---|
| **Clean Windows 10 & 11 install / update / repair / uninstall** | Running `BinDiggity-<ver>-windows-x64-setup.exe` on clean Win10 and Win11 VMs (non-admin, data folder on another drive), plus verifying actual SmartScreen "Unknown publisher" warning UI. | No disposable clean Win10/11 VM available; running the installer on the owner's workstation would overwrite/mutate `%LOCALAPPDATA%\Programs\BinDiggity\` and `HKCU` Uninstall/Run keys (strictly forbidden). | Audited `packaging/windows/installer.nsi` statically; ran `BinDiggity.exe --self-check` (`PASS`, 12.8 s) and `--window-check` (`PASS`, 34.2 s) on isolated scratch root; confirmed CI `scripts/test_windows_packages.py` exists. |
| **Real encrypted exFAT drive** | True BitLocker/VeraCrypt/USB exFAT random-I/O tail latency and power-cut/hot-unplug behavior. | Owner's real `F:` drive is off-limits; creating/mounting an exFAT VHDX requires Admin rights. | Simulated with calibrated 10-worker `slow_io.py` contention (`write_fsync` p50 `1.16 → 4.56 ms`, p95 `1.32 → 7.02 ms`) and `subst W: /D` unmount recovery (`exit 1`, `integrity: ok`). |
| **OS-level disk-full (`ENOSPC`)** | Filling a real volume mid-crawl, mid-download, and mid-backup until the OS returns `ENOSPC`. | Filling `C:` risks host instability; fixed-size disposable VHD requires Admin rights. | Tested backup-space accounting statically (`backups_api.rs:85`) and `download` kill-mid-transfer reconciliation (`abandoned=1`, `residuals_removed=1`). |
| **Hardware sleep & wake** | Real OS S3/Modern Standby suspend/resume during active TLS crawl and download. | Unattended system sleep would interrupt the audit machine and background tasks. | Verified TLS connection drop + hard kill recovery (catalog intact; job completion not shown). |
| **Real Usenet providers** | Real NNTP quirks (CDNs, rate limits, `XZVER` compression variations, retention roll-offs, DMCA missing articles, concurrent IP limits). | Real provider accounts and real newsgroup names are strictly off-limits. | Dual-provider TLS simulator with DEFLATE, `481` wrong password, `drop_all`, latency injection, and consistent multipart senders. |
| **True 100M logical *files* (~540M posts, ~300+ GB)** | Live database & browser benchmarks at 100M *file* rows (vs 100M *post* rows / ~18.5M files). | Would require ~300+ GB disk and hours of seeding; exceeded workstation scratch budget. | Seeded full **100M posts** (`~18.5M` files, 85% of posts / ~57% of files in `alt.binaries.test.massive`) + code/math analysis of `MAX_FILES=10M`, `MAX_BLOCKS=16,384`, `MAX_DISTINCT=1M`, and Chromium `33.55M px` limit. *100M-file numbers are labeled estimates.* |
| **1B-article / 7-day endurance soak** | Plan ADR-002 scale qualification target. | Requires dedicated multi-TB NVMe rig and 7 days. | Completed **`244.45`-minute** soak test (`soak_test.mjs`) with continuous crawl/download/browse telemetry (`PRAGMA quick_check = ok`, [`raw/soak-summary.json`](raw/soak-summary.json)). |
| **Additional items not exercised in this audit** | (1) Builder live-count latency (`/categories/policy/plan`), (2) full completion time for `grouped_*` lists, (3) `CLS` on initial load alone, (4) large-catalog Tier B restore, (5) slow random-read I/O (only `fsync` contention simulated), (6) actual media decoder fuzzing/robustness (sandbox refusal checked only), (7) interrupted group removal (`DELETE` script omitted `{confirmed: true}` body), (8) **successful thumbnail creation and large downloads under soak** (soak cache stayed `0 B`; `23` jobs were `8 KB` files). | Audit script gaps / time / sandbox constraints documented in Turn 1 & Turn 2 reviews. | Partially covered via static inspection and `root-small` tests. |
| **Linux runtime, ARM64 & live Unraid** | Landlock/seccomp-bpf runtime, ARM64 build, Unraid template + Quick Sync `/dev/dri/renderD*`. | Audit executed on Windows 11 x86-64 only. | Static workflow/packaging review (`ci.yml`, `packaging/linux/`, `packaging/unraid/`, `packaging/docker/`). |
| **Human screen-reader & live color-meter audit** | Full NVDA/Narrator walkthrough across dialogs, menus, RuleBuilder, Media Viewer, and 160 skin/palette combos. | Automated CDP DOM/AX/zoom/reduced-motion checks cannot replace a human AT session. | Live CDP checks on landmarks, image `alt`, button names, 200% zoom, 320 px reflow, reduced motion, and hit-target sizes. |
| **Code signing, legal review & GHCR publication** | Authenticode/Cosign keys, formal counsel review of bundled GPL/LGPL/FFmpeg binaries, live GHCR image pull. | External keys/counsel/publication outside audit scope. | Static review of `release.yml`, `generate_third_party.py`, `audit_lockfiles.py` (PASS), and `npm audit` (0 vulnerabilities). |
| **Real H.264/AAC MP4 & MKV transcoding** | Live playback/transcode of arbitrary user MP4/MKV/HEVC files in WebView2. | Bundled `ffmpeg.exe` omits `lavfi`/`libx264`/`matroska` muxer for synthetic test encoding. | Tested synthetic VP9 WebM + MJPEG AVI via API and fail-closed `bindiggity-media-worker.exe` on malformed JPEG/PNG/RAR5/ZIP. |

---

## 2. Ordered Checklist for the Owner to Try on the Real PC

Work through these in order **before** publishing a public release:

1. **Back up your real data folder first.** Open **Settings → Storage → Back up settings now** (and confirm a recent full catalog backup exists on a *different* drive).
2. **Test the unsigned installer on a clean Windows 10 VM and a clean Windows 11 VM** (standard non-admin user):
   - Record the exact **Windows SmartScreen** ("Windows protected your PC — Unknown publisher") prompt text and screenshot it.
   - Install with **no admin rights**, choose a data folder on a **second drive**, verify Start menu/desktop shortcuts, launch, confirm WebView2 prompt (especially on Win10), then **update** over a running copy and **uninstall** (confirming data folder is preserved and `BinDiggity.MediaWorker` AppContainer folder is removed).
3. **Check `166M`-post real catalog on your encrypted exFAT drive:**
   - Open your largest newsgroup, time first screen and scroll speed; verify **Grouped view** behavior if that group exceeds `10M` files.
   - Test **Unlimited / continuous scrolling** down past several thousand rows in Details & Grid for blinks, stalls, or scrollbar saturation.
   - Run one **Search** for a common word and one **Filter by sender**, plus **Storage Diagnostics**, noting real exFAT wait times.
   - Start a real **crawl** + **2 downloads** and simultaneously pause/reorder a queued item to verify foreground responsiveness after PRs #86–#96.
4. **Test the new Visual Rule Builder with your existing rules:**
   - Open one pre-builder **archive** rule (migrated to cover NZB), verify it reads accurately, make a small edit, cancel, then re-open.
   - **Important:** Do NOT re-save an existing `hide`/`block` rule that targets **one specific file or set** and has exceptions until bug **BD-01** (`ruleModel.ts:368,374`) is fixed! Condition-based rules keep their exceptions.
   - Test dragging a rule part by **touch** (if you have a touchscreen) and navigating with **Tab / Arrow keys / Ctrl+Z**.
5. **Verify real Usenet provider quirks:**
   - Test your real primary + fill provider with **Test connection**, verify TLS certificate validation, `XZVER` compressed header speed, and recovery after briefly disabling Wi-Fi/Ethernet mid-crawl and mid-download.
6. **Test real sleep/wake:**
   - Put the PC to sleep for 2 minutes during an active crawl and download, wake it, and confirm crawls/downloads resume without duplicates or stuck `running` jobs.
7. **Test WebView2 video playback:**
   - Open a real H.264 MP4, VP9 WebM, and MJPEG AVI inside `BinDiggity.exe` (both inline preview and separate viewer window); test seeking and switching conversion on/off in **Settings → Automation → Videos**.
8. **Run a quick Windows Narrator pass (5 minutes):**
   - Tab through **Home → Discover → Rules → Queue → Settings**, open one dialog, and verify labels and focus return (noting the `Show again` vs `Unhide` accessible-name mismatch and `21 px` filename card buttons).
9. **Decide release gates:**
   - Windows 10 support policy (update `installer.nsi` message vs gate to Win11-only).
   - Code signing certificate (Authenticode for `BinDiggity.exe` / installer) & Cosign/provenance for Docker images.
   - PAR2 acceptance matrix contradiction (`par2_repair_shipped: false` → `true` + pass evidence).
   - Whether to leave `BINDIGGITY_VAULT_KEY_FILE` optional or required for Docker/Unraid.
   - Formal third-party license review of bundled FFmpeg & Rust crates (and remove hardcoded `"0.1.0"` from `scripts/generate_third_party.py:187`).
