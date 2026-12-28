# Release Checklist — BinDiggity `40a866d048d86228d7825735c2200202d4bdd0f6`

**Date:** 2026-12-27  
**Status legend:** `Pass` = verified in this audit | `Fail` = defect or release gap found (see linked finding) | `Not Tested` = could not be exercised here (see [`08-UNTESTED-AND-OWNER-CHECKLIST.md`](08-UNTESTED-AND-OWNER-CHECKLIST.md))

---

## 1. Install, Update, Repair & Uninstall (Windows)

| Check | Status | Evidence / Notes |
|---|---|---|
| Clean Windows 10 install (standard non-admin user) | Not Tested | No disposable clean Win10 VM. Also **Fail** on copy: `packaging/windows/installer.nsi:121-122` allows `${AtLeastWin10}` while telling the user it `"needs 64-bit Windows 11."` |
| Clean Windows 11 install (standard non-admin user) | Not Tested | No disposable clean Win11 VM; `BinDiggity.exe --self-check` (`12.8 s`) and `--window-check` (`34.2 s`) both **Pass** on isolated scratch root. |
| Install with data folder on a different drive | Not Tested | Installer script supports custom root; untested end-to-end on clean VM. |
| Update over existing install | Not Tested | CI checks script exists (`scripts/test_windows_packages.py`); manual VM run pending. |
| Repair installed app from Windows Settings / Apps | Not offered (by design) | `packaging/windows/installer.nsi:210` explicitly writes `NoRepair = 1`, disabling Repair (`BD-10`, normal). |
| Uninstall cleanly (keeps user data, cleans AppContainer) | Not Tested | Untested on clean VM. |
| WebView2 missing prompt accuracy | **Fail** | `installer.nsi:148` and `crates/desktop/src/shell/view.rs:223-225` claim `"It is part of Windows 11"`, inaccurate for Win10 and stripped Win11 installs. |
| SmartScreen / publisher warning recorded | Not Tested | Binary is unsigned (no Authenticode certificate in `release.yml`, **`BD-12`**, related to `F-043`). Owner must screenshot real SmartScreen prompt. |

## 2. Data Safety, Upgrades & Recovery

| Check | Status | Evidence / Notes |
|---|---|---|
| Upgrade from v18 → v22 (`50k` posts, `1,552` `.nzb` files) | **Pass (API `422` disclosed)** | `408.7 ms` start; `1,552/1,552` `.nzb` moved in `4.1 s`; `PRAGMA integrity_check = ok` (`api_nzb_status: 422` due to audit query DTO, rerun needed, [`raw/upgrades-and-nzb.json`](raw/upgrades-and-nzb.json)). |
| Upgrade from v20 → v22 (`50k` posts, `1,552` `.nzb` files) | **Pass (API `422` disclosed)** | `306.3 ms` start; `1,552/1,552` `.nzb` moved in `6.3 s`; `integrity = ok` (`api_nzb_status: 422`). |
| Upgrade from v21 → v22 (`5M` posts, `150,052` `.nzb` files) | **Partial (resumed safely)** | `199.1 ms` start; ended `finished: false` (`130,259/150,052` moved in `300.6 s`); single snapshot showed `group_file_counts` matching `files`; `integrity = ok` (`api_nzb_status: 422`). |
| Interrupted v21 → v22 migration (forced kill at 350 ms) | **Pass (resumed safely)** | Mid-state `integrity = ok` (`200` moved); resumed safely (`56,037` left when polled); `integrity = ok`. |
| Existing archive rules migrated to cover NZB | **Fail (`BD-03`)** | Exact `eq("archives")` migrated cleanly, but `contains("arch")` `policy_rules` row was skipped because `crates/engine/src/catalog/nzb_files.rs:98` filters `LIKE '%archives%'` (needs v22 repair step too; [`raw/nzb-partial-rule-bug.json`](raw/nzb-partial-rule-bug.json)). |
| Full Tier B backup & CLI restore (`--restore-tier-b`) | **Pass (small DB only)** | `18 MB` / `9,386` files restored in `156.4 ms`, `integrity = ok` ([`raw/tierb-roundtrip.json`](raw/tierb-roundtrip.json)). Large-catalog restore **Not Tested**. |
| Forced kill during crawl, download, backup, and group removal | **Partial** | **3 recovered** (`integrity = ok`; download reconciled to `succeeded`, backup left `0` temp files, crawl catalog intact). **Group removal Not Tested** (script sent `DELETE` without `{confirmed: true}` body). |
| Unplugged data drive (`subst W: /D`) | **Pass** | Clean exit `1` within `<15 s`; `integrity = ok` after remount *(stderr wording not saved in JSON)*. |
| OS disk-full (`ENOSPC`) | Not Tested | Risk to host `C:`; requires disposable fixed-size VHD. |
| Hardware sleep & wake | Not Tested | Would interrupt host session. Owner checklist item #6. |
| Group removal with `override_protections=true, delete_local_copies=false` | Not offered / copy gap (`BD-14`, Low) | Code-verified (`crates/server/src/group_removal.rs:156-157`): metadata-only removal is intended per code comments; dialog should state files stay on disk untracked. |

## 3. Rules Engine & Visual Rule Builder

| Check | Status | Evidence / Notes |
|---|---|---|
| Conflict precedence (`hide` + `block` + `protect`) | **Pass** | `protect` prevented purge (`403`); `block` blocked export (`403`); `hide` kept export allowed (`200`) ([`raw/rules-correctness.json`](raw/rules-correctness.json)). |
| `auto_delete_on_block` default safety | **Pass** | Default is `false`; `auto_delete` rule alone has zero effect on browse/get. |
| Structural `hide`/`block` rule exception preservation in UI | **Fail** | `frontend/src/components/ruleModel.ts:368,374` forces `exceptions: []` when saving structural `hide`/`block` rules, silently wiping backend-allowed same-target exceptions (`policies/mod.rs:716-723`). |
| `source_observation` rule enforced in sets | **Fail (`BD-04`)** | Live-reproduced: file `198` hidden in browse yet still returned in `eligible_members` (`crates/engine/src/catalog/read.rs:519-526`). |
| Rule Builder live count accuracy | **Fail (`BD-15`)** | `frontend/src/components/RuleBuilder.tsx:70` calls `/categories/policy/plan` omitting `draft.exceptions` (builder count latency not measured). |
| Unsaved-changes guard on window close / reload | **Fail** | `beforeunloadAttached: false` ([`raw/rules-builder-ui.json`](raw/rules-builder-ui.json)); drafts survive in-app nav only. |
| Touch dragging on rule palette blocks | **Fail** | `.rule-block` palette items have `touch-action: auto` (only `.rule-grip` has `none`). |
| Pre-builder `or(archives, nzb)` rule compatibility | **Pass** | Opens, renders, and hides both `archives` and `nzb`. |
| Multi-rule SQL expression depth (1,000 rules, `F-051`) | **Pass** | Balanced tree in `crates/engine/src/query/mod.rs:164-175`; 1,000 rules saved and queried cleanly. |

## 4. Security & Privacy

| Check | Status | Evidence / Notes |
|---|---|---|
| Loopback-only binding (`127.0.0.1`) | **Pass** | Verified via `Get-NetTCPConnection` ([`raw/first-use-security-a11y.json`](raw/first-use-security-a11y.json)). |
| Auth, CSRF, Origin check & one-time nonce consumption | **Pass** | Unauth `401`, bad Origin `403`, reused nonce `401`, missing CSRF `403`. |
| Docker login rate limiting (`F-040`) | **Fail** | 10 failed attempts throttle even **valid** passwords with `429` (global lockout DoS, [`raw/docker-and-delete-kill.json`](raw/docker-and-delete-kill.json)). |
| Docker weak Argon2id hash rejection | **Pass** | App exits `1` with `"invalid admin password hash"`. |
| Docker vault key default (`F-039`) | **Fail** | Commented out in compose template; optional instead of required/documented warning. |
| Zero secrets / nonces / CSRF tokens in logs | **Pass** | Verified across captured server logs ([`raw/first-use-security-a11y.json`](raw/first-use-security-a11y.json)). |
| Hostile NZB import XSS safety | **Pass** | Imported cleanly; `xss_triggered: false`. |
| Hostile filename Unicode bidi overrides (`U+202E` etc.) | **Fail (`BD-02`, code-only)** | `char::is_control()` misses `Cf` format chars (`media/mod.rs:1081`, `presets.rs:105`, `server/src/worker.rs:133`, `storage/mod.rs:70`), unlike `subtitles.rs:34`. |
| Media worker sandbox fail-closed check | **Pass** | Exits `1` in `12 ms` outside AppContainer + JobObject ([`raw/broken-media.json`](raw/broken-media.json)). |
| Outbound network requests & privacy | **Pass** | `0` outbound browser requests on startup/browse; zero telemetry/update checks/AI libraries. Ko-fi iframe (`frame-src https://ko-fi.com`) loads only on user click (note: doc drift vs Design System §3.6). |
| Cargo & npm dependency vulnerability/license scan | **Pass** | `scripts/audit_lockfiles.py`: 407 Cargo, 167 npm, 0 banned AI/copyleft. `npm audit`: `0` vulnerabilities. |

## 5. Performance, Reliability & Massive Groups

| Check | Status | Evidence / Notes |
|---|---|---|
| Startup & reopen on 38.34 GB (100M-post) catalog | **Pass** | Startup `170.9 ms` (warm OS cache; `1,239.8 ms` under fsync contention), graceful stop `41.9 ms`, reopen `777.5 ms`. |
| Default indexed browse page 1 (idle & during crawl) | **Pass** | `~32–33 ms` median on 100M posts. |
| Zero layout shift (`CLS`) | **Fail (`BD-08`)** | Session total `CLS 0.4600` idle / `0.4895` crawl across load + view switches + scroll (initial load alone not isolated). |
| Sets projection & summary latency | **Fail (`BD-09`)** | `sets_projection_photos` `2,006.8 ms` idle / `2,012.0 ms` crawl returning `items: 0, pending: true`. *(Note: `summary_photos` `2,014 ms` is a deliberate 2 s long poll after rows render.)* |
| Grouped list at >10M files | **Fail (`BD-05`, code-only)** | Hard wall `MAX_FILES = 10,000,000` (`grouped_list.rs:33,420-423`); **not reached** by test catalog (max 6.59M photos). |
| Unlimited scroll height clamping (Chromium `33.55M px`) | **Fail (`BD-06`, calculated)** | `LongList.tsx` has no height rebasing; breaks past `633,102` details / `~447k` 4-col / `~671k` 6-col grid items. |
| High-cardinality bucket exactness (`BD-07` / `F-006`) | **Fail (code-only)** | `MAX_DISTINCT = 1,000,000` (`grouped.rs:12,583-585`) drops singletons, rescans per row past 1M repeated keys, and `threaded.rs:713,717,727` sets `total_is_exact: true`. |
| ≥4-hour continuous soak test (`244.45` min) | **Pass (stability only)** | No leak observed (`WS 226.2 → 237.6 MB`, `handles 468 → 482`, `WAL 512.0 MB` flat after `2,816 MB` peak in first 4 min, `log 62.5 KB`, `~88.6%` of 1 core avg CPU — cause uninvestigated). `0` server `ERROR`s; `1` counted health/browse/search error; `340` uncounted incomplete-file request failures (~half of `679` thumbnail checks); `2` failed download jobs (`23` jobs total from `76` requests). Post-soak **`PRAGMA quick_check = ok`** (`1,258.5 s` w/ 512 MB cache; [`raw/soak-summary.json`](raw/soak-summary.json)). |

## 6. First Use, Text, Accuracy & Accessibility

| Check | Status | Evidence / Notes |
|---|---|---|
| First-use empty state guides new user clearly | **Pass** | Shows `"Connect your first provider"`, `"Add provider"` and `"Import NZB"` buttons immediately ([`raw/first-use-security-a11y.json`](raw/first-use-security-a11y.json)). |
| Counts match across SQLite, API & sidebar | **Pass** | Exact 100% match on `root-small`: photos `214`, videos `110`, archives `59`, nzb `130`, unidentified `99`, total `612`. |
| Live-triggered errors name true cause & next step | **Fail** | 3 misleading/wrong errors live-reproduced (all-providers-disabled crawl, download enqueue, missing `?codecs=`), plus raw Rust/serde errors ([`04-TEXT-AUDIT.md`](04-TEXT-AUDIT.md)). |
| Word list compliance (`"Discard"` ban) | **Pass** | `0` `"Discard"` violations across 1,636 extracted UI strings. |
| Accessibility: landmarks, image `alt`, button names | **Pass** | `0` imgs missing `alt`, `0` unlabeled buttons, skip link + `<main>` + single `<h1>` present. |
| Accessibility: 200% zoom (`720 px`), `320 px` reflow, reduced motion | **Pass** | `0` horizontal overflow at `1440`, `720`, and `320 px`; `animatedCount = 0` under reduced motion. |
| Accessibility: hit target sizes (WCAG 2.5.8 / 2.5.5) | **Fail** | `201` targets below minimum (`18×18` checkboxes, `170×21` card filename buttons). |
| Accessibility: label-in-name (`RulesReviewView.tsx:166-169`) | **Fail** | `aria-label="Unhide"` vs visible text `"Show again"` (WCAG 2.5.3). |
| Human screen-reader pass (NVDA / Narrator) | Not Tested | Requires human AT pass. Owner checklist item #8. |

## 7. Release Engineering & Legal

| Check | Status | Evidence / Notes |
|---|---|---|
| Version consistency (`Cargo.toml`, `frontend/package.json`) | **Pass** | Both `0.1.0`; `packaging/windows/build.sh` reads `Cargo.toml`. |
| SBOM / third-party notices version accuracy | **Fail** | `scripts/generate_third_party.py:187` hardcodes `"version": "0.1.0"` and `release.yml` does not validate it. |
| Acceptance matrix matches shipped capabilities | **Fail** | `docs/acceptance/test_matrix.yaml:5` states `par2_repair_shipped: false` even though PAR2 repair is shipped. |
| Code signing, Cosign & SLSA provenance (`BD-12`, related to `F-043`) | **Fail** | Unsigned Windows executables/installer; no Cosign/SLSA attestation in `release.yml`. |
| Formal third-party license review (`F-044`) | Not Tested | Legal counsel review of bundled GPL/LGPL FFmpeg & Rust crates outside scope. |
| Issue reporting & docs links in About screen | **Pass** | Valid links to GitHub source, commits, `INSTALL.md`, issues, and `LICENSE`. |
| Public-safety scan of repo & git history | **Pass** | Only `Benjamin Dvortsis` and `Claude` git authors; no real provider creds or personal newsgroup names. |
| Documentation accuracy (`docs/DEPLOYMENT.md:189`) | **Fail** | Incorrectly claims downloads >128 MiB fail. |
