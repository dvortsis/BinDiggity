# Part 2 — Complete User-Facing Text & Word List Audit

**Commit audited:** `40a866d048d86228d7825735c2200202d4bdd0f6`  
**Standard:** [BINDIGGITY_DESIGN_SYSTEM.md](../docs/design/BINDIGGITY_DESIGN_SYSTEM.md) (§3.11 word list, sentence case, plain words, one meaning per word, disabled reasons, help texts, error next-steps; §5.1–§5.6).  
**Inventory:** [`text-inventory.csv`](text-inventory.csv) (**1,636 unique extracted strings** across `frontend/src/`, `crates/server/src/failure_text.rs`, `crates/desktop/src/`, `crates/server/src/auth.rs`, `crates/server/src/playback_api.rs`, and `packaging/windows/installer.nsi`).

## 1. Summary Counts

| Category | Count |
|---|---:|
| Unique UI / installer / server strings extracted | **1,636** |
| `"Discard"` word-list violations in user-facing UI | **0** *(pass!)* |
| Auto-flagged strings (`Windows 11`, `SCHMOOZE_*` env aliases, jargon) | **21** |
| Manually reviewed problematic strings below | **47** |
| — High (wrong, contradictory, misleading error cause) | **13** |
| — Medium (word-list mismatch, jargon, missing next-step, raw API errors) | **22** |
| — Low (case, polish, minor spec drift, internal assertions) | **12** |
| Live errors triggered against running app ([`raw/live-errors.json`](raw/live-errors.json)) | **15** |
| Legacy `SCHMOOZE_*` env var aliases in `crates/desktop/src/` | **15** *(code/upgrade compatibility; not shown in UI)* |

---

## 2. Live-Triggered Errors vs True Cause

Executed against `bindiggity-app.exe` (`40a866d`) on isolated synthetic roots ([`raw/live-errors.json`](raw/live-errors.json), [`raw/faults.json`](raw/faults.json), [`raw/first-use-security-a11y.json`](raw/first-use-security-a11y.json), [`raw/docker-and-delete-kill.json`](raw/docker-and-delete-kill.json)).

| Scenario Triggered | HTTP | Actual Message Returned / Shown | Matches True Cause? |
|---|---:|---|---|
| **All providers disabled → start crawl** | Job `queued` | `"Your provider could not be reached or stopped answering. Finished work is kept, and this is tried again by itself."` | **FAIL (Misleading)** — True cause is zero enabled providers (local config), not a network outage. |
| **All providers disabled → enqueue download** | `503` | `"download storage and providers are required"` | **FAIL (Jargon/Case)** — Lowercase technical fragment; no next step. |
| **Offline mode ON → download / thumbnail** | `503` | `"Offline mode is on, so nothing was requested from your provider. Turn it off in Settings, then try again."` | **PASS (minor polish)** — Names true cause; could also mention footer toggle. |
| **Playback `/api/v1/playback/{id}` omitting `?codecs=`** | `200` | `"This browser cannot play VP9, the format that videos are converted to."` | **FAIL (Misleading)** — True cause is unreported browser codecs (`transcode_enabled: false`). |
| **Playback with `?codecs=avc1` (no VP9)** | `200` | `"This browser cannot play VP9, the format that videos are converted to."` | **PASS** — Accurate, though lacks Settings path if user wants to download instead. |
| **Wrong provider password (NNTP `481`)** | `200` (test report) | `"The provider refused the sign-in (NNTP status 481)."` | **PASS** — Crystal clear! |
| **Reused loopback bootstrap nonce** | `401` | API: `"one-time bootstrap nonce already consumed"` *(UI intercepts with friendly restart copy)* | **PARTIAL** — UI good; raw API terse lowercase. |
| **Docker login wrong password (1–10)** | `401` | `"invalid credentials"` | **FAIL (Tone/Case)** — Cold technical wording shown verbatim in `AuthGate.tsx:57`. |
| **Docker login throttled (11–12 & valid pw)** | `429` | `"too many failed login attempts; try again in a minute"` | **PASS (minor case)** — Accurate; lowercase fragment. |
| **Weak Argon2id hash at startup** | Exit `1` | `Error: "invalid admin password hash"` | **PARTIAL** — True cause, missing required `m`/`t` floor. |
| **Unplugged data drive (`subst W: /D`)** | Exit `1` | `Error: The drive with the data folder W:\ is gone. Mount or connect it again, then start BinDiggity.` | **PASS** — Excellent plain-language recovery! |
| **Malformed / empty NZB preview** | `400` | `"malformed NZB: truncated document"` | **PARTIAL** — True for truncated XML; misleading for 0-byte/empty input. |
| **NZB target group mismatch** | `400` | `"target group differs from the groups declared in the NZB"` | **PARTIAL** — True cause; lowercase fragment. |
| **Invalid rule JSON** | `400` | `"predicate JSON: key must be a string at line 1 column 2"` | **FAIL (Jargon)** — Leaks raw `serde_json` phrasing and `"predicate"`. |
| **Invalid query `semantic_version: 99`** | `400` | `"invalid version, projection or page size"` | **PARTIAL** — Groups 3 unrelated causes instead of naming the bad field. |
| **Invalid URL file ID (`notanumber`)** | `400` | `"Invalid URL: invalid digit found in string"` | **FAIL (Jargon)** — Leaks Rust parse error instead of plain message. |
| **Missing file ID (`999999999`)** | `404` | `"file unavailable"` | **PARTIAL** — Doesn't distinguish missing vs blocked. |
| **Missing CSRF header on mutation** | `403` | `"X-CSRF-Token header required"` | **PASS (API-level)** — Clear for API callers. |
| **Missing backup restore (`99999`)** | `404` | `"this backup no longer exists"` | **PASS (minor case)** — Clear. |
| **Bad resource profile payload** | `422` | `"Failed to deserialize the JSON body into the target type: missing field \`profile_name\` at line 1 column 33"` | **FAIL (Jargon)** — Raw Axum/serde error leaked. |
| **Wrong CLI backup path (`--restore-tier-b`)** | Exit `1` | `Error: Persistence("The system cannot find the file specified. (os error 2)")` | **FAIL (Jargon)** — Raw Rust enum debug output. |

---

## 3. Complete Prioritized List of Problematic Strings (47 items)

### High (13 items — wrong, contradictory, or actively misleading)

| ID | Surface | Location | Current Text | Problem | Proposed Replacement |
|---|---|---|---|---|---|
| T-01 | Windows installer | `packaging/windows/installer.nsi:121-122` | `"BinDiggity needs 64-bit Windows 11."` (gate checks `${AtLeastWin10}`) | **Wrong** — allows Win10 while claiming Win11 only. | `"BinDiggity needs 64-bit Windows 10 or 11."` *(or change gate to `${AtLeastWin11}` and update docs)* |
| T-02 | Windows installer & shell | `installer.nsi:148`, `crates/desktop/src/shell/view.rs:223-225` | `"It is part of Windows 11, but missing on this PC."` | **Wrong** — Win10 (and stripped Win11) may lack WebView2; minor URL slash mismatch. | `"BinDiggity shows its window with Microsoft Edge WebView2, which is missing on this PC. Install the Evergreen Runtime from https://developer.microsoft.com/microsoft-edge/webview2/."` |
| T-03 | Server errors | `crates/server/src/failure_text.rs:101,104` | `"no crawl pools configured"` → `"Your provider could not be reached or stopped answering..."` | **Wrong** (live-reproduced) — zero enabled providers is local config, not outage. | `"No provider is enabled. Add or enable a provider in Settings → Providers, then try again."` |
| T-04 | Server errors | `failure_text.rs:242`, `api.rs:1279`, `playback_api.rs:266` | `"One of your rules blocks this file."` / `"You blocked this file."` | **Wrong** — also fires when `policy_sync_failed` fails closed! | Separate sync error: `"Access could not be checked against your rules right now. Check the application log and try again."` |
| T-05 | Docs | `docs/DEPLOYMENT.md:189` | `"Files larger than 128 MiB cannot yet be previewed or downloaded."` | **Wrong** — downloads & ranged video reads have no 128 MiB cap (`retrieval/mod.rs:23-25`). | `"In-memory previews are limited to 128 MiB. Downloads and ranged video reads have no 128 MiB limit."` |
| T-06 | Disabled tooltips | `frontend/src/components/Tooltips.tsx:16`, `AppShell.tsx:553,555` | `BUSY = "Something is still loading or being saved"` (fallback for any disabled button without `data-why`) | **Wrong** — hovering `Offline mode · Unavailable` / `Pause all · Unavailable` falsely says work is loading. | Give explicit `off()` reasons on `AppShell.tsx:553,555`; neutral fallback: `"Not available right now"`. |
| T-07 | Backup error | `crates/server/src/backups_api.rs:85` → `failure_text.rs:226` | Collapses `{needed}` free bytes into `"There is not enough free disk space..."` | **Missing next-step** — drops exact required GB. | `"A full backup needs about {needed} free. Free some space, then try again."` |
| T-08 | Desktop dialogs | `crates/desktop/src/bootstrap.rs:227,231` | `"saved data root moved or its marker is missing; use --pick-root"` / `"UUID differs"` | **Jargon / wrong next-step** — Win32 dialog already offers folder picker. | `"The data folder was moved or replaced, or belongs to a different installation."` |
| T-09 | Home card | `frontend/src/components/HomeView.tsx:82` | `"Files you download are kept on this device."` | **Wrong** in Docker/Unraid/remote browser sessions (kept on server). | `"Files you download are kept in your downloads folder."` *(or branch on session mode)* |
| T-10 | Docs | `docs/INSTALL.md:147` | `"make a backup in **Storage & Backups**."` | **Wrong** — screen is **Settings → Storage**. | `"make a backup in **Settings → Storage**."` |
| T-11 | Docs | `docs/DEPLOYMENT.md:140` | `"Use **Settings & Activity** to change the persistent switches."` | **Wrong** — screen is **Settings → Automation**. | `"Use **Settings → Automation** (or the switches in the footer bar) to change the persistent switches."` |
| T-12 | Docs | `docs/DEPLOYMENT.md:50` | `"**Settings → Automation → Video playback**"` | **Wrong** — heading in `PlaybackPanel.tsx:30` is **Videos**. | `"**Settings → Automation → Videos** shows whether it was found."` |
| T-13 | Docs | `docs/DEPLOYMENT.md:94` | `"**Find missing files**, under **Settings** on a group"` | **Wrong** — located on **Crawl a part** tab (`GroupPanel.tsx:73`). | `"**Find missing files**, under **Crawl a part** on a group"` |

### Medium (22 items — word-list, jargon, raw API errors, missing next-step)

| ID | Surface | Location | Current Text | Problem | Proposed Replacement |
|---|---|---|---|---|---|
| T-14 | Category delete dialog | `CategoryDialogs.tsx:93,104-105`, `CategoryFacetsPanel.tsx:156` | `verb="Delete"` / `"Delete files"` when disk files are kept | **Word-list** — §3.11 reserves **Delete** for erasing for good, **Remove** for catalog removal. | `"Remove from catalog"` / `"Remove files"` (unticked); `"Remove from catalog and delete downloads"` (ticked). |
| T-15 | Category facets | `CategoryFacetsPanel.tsx:94` | `"singleton exclusion"` | **Jargon** — unexplained internal term. | `"excluding files that belong to no sequence"` |
| T-16 | Category facets | `CategoryFacetsPanel.tsx:96` | `"member filters"` | **Jargon** — internal AST term. | `"your filters"` |
| T-17 | Browse chips | `BrowseQueryControls.tsx:93-95` | `"Any member matches …"` / `"All members match …"` / `"No members match …"` | **Jargon** — uses `"member"` instead of `"file"`. | `"Any file matches …"` / `"All files match …"` / `"No file matches …"` |
| T-18 | Navigation / Saved views | `HomeView.tsx:107-108` vs `AppShell.tsx:50` vs DS §1.1 | `"Collections"` vs `"Saved searches, bookmarks and watches."` vs `"Virtual scopes"` | **Word-list** — 3 names, and `AppShell` omits Collections. | Standardize on `"Collections"`; update `AppShell.tsx:50` & DS §1.1. |
| T-19 | Command palette | `AppShell.tsx:391` | `label: "Reload BinDiggity", keywords: "restart window"` | **Misleading** — only calls `window.location.reload()`. | `label: "Reload page", keywords: "refresh window"` |
| T-20 | Rules → Hidden files | `RulesReviewView.tsx:166-169` | `aria-label="Unhide …"` vs visible `"Show again"` | **A11y / WCAG 2.5.3 Label in Name** mismatch. | `aria-label="Show ${name} again"` |
| T-21 | Playback error | `playback_api.rs:324` | `"This video has to be converted to play here, which uses a lot of processor time."` | **Missing next-step** — doesn't say where to enable conversion. | Add `"Turn on video conversion in Settings → Automation → Videos, or download it."` |
| T-22 | Playback error | `playback_api.rs:326` | `"This video has to be repackaged to play here, which is switched off in Settings."` | **Missing next-step** — omits sub-panel name. | `"…switched off in Settings → Automation → Videos."` |
| T-23 | Playback API errors | `playback_api.rs:111,351,354,373,396,444,549,552,587,591,614` | Lowercase fragments (`"two other videos are being converted already"`, etc.) | **Case / missing next-step**. | Sentence case with periods + actionable next step. |
| T-24 | Auth API errors (UI) | `auth.rs:526,538,563` | `"invalid credentials"`, `"too many failed login attempts..."` | **Tone / case** (live-reproduced). | `"Wrong admin password. Try again."`, `"Too many failed sign-in attempts. Try again in a minute."` |
| T-25 | Auth API errors (raw) | `auth.rs:460,463,473,518,575,625,628,636,641` | `"auth state poisoned"`, `"one-time bootstrap nonce already consumed"`, etc. | **Jargon / case** (live-reproduced). | Plain sentence-case strings matching `App.tsx`. |
| T-26 | Server raw errors | `api.rs:772,1063,1128,2327,2337,2409,3172,3284,3448`, `failure_text.rs:168` | Raw `serde_json` / `err.to_string()` / `JoinError` leaked (live-reproduced on `/settings/profile` & `/files/notanumber`). | **Jargon**. | Wrap in `failure_text` plain-language messages. |
| T-27 | Server vague errors | `api.rs:1462,1778,1999,2317,2342,3222,3281,3343,3608,3616` | `"download storage and providers are required"`, `"endpoint has no active pool"`, etc. | **Jargon / case / missing next-step** (live-reproduced). | Sentence case + Settings path. |
| T-28 | `UserOrConfigAction` catch-all | `failure_text.rs:246` | Blames provider sign-in for non-auth config errors too. | **Misleading**. | Separate NNTP `480`/`481`/`482` auth errors from local config errors. |
| T-29 | Backups panel | `BackupsPanel.tsx:64` | Bare CLI command `bindiggity-app --restore-tier-b ...` | **Jargon / Windows UX** — `BinDiggity.exe` lacks this flag; needs terminal hint. | Add `"Run this in a terminal from the BinDiggity program folder:"` |
| T-30 | Provider stats headers | `SettingsView.tsx:177,180` | `"Open ranges"`, `"Numbering periods"` explained only in hover `title` | **Jargon / §3.11 violation** — hover-only docs fail touch & keyboard. | Add short `<p className="panel-lead">` or clickable `Hint`. |
| T-31 | Cache button | `TransfersView.tsx:101` | `"Empty cache"` | **Word-list** — §3.11 uses **Clear** for emptying caches/lists. | `"Clear cache"` |
| T-32 | Docs | `README.md:24` | Lists only `bindiggity-app` for `crates/desktop` | **Outdated** — omits `BinDiggity.exe` window & tray shell. | Mention both `bindiggity-app` and `BinDiggity.exe`. |
| T-33 | Docs | `docs/DEPLOYMENT.md:147,148` | `"**Back Up Settings Now**"`, `"**Back Up Full Catalog Now**"` | **Case** — UI uses sentence case. | `"**Back up settings now**"`, `"**Back up full catalog now**"` |
| T-34 | Docs | `docs/DEPLOYMENT.md:190` | `"set by the resource profile"` | **Outdated** — Queue has independent `Downloads at once` control. | Mention **Queue → Downloads at once**. |
| T-35 | Docs | `docs/DEPLOYMENT.md:203`, `docs/INSTALL.md:9-10` | `"Windows 11 PC"` | **Mismatch** with `installer.nsi` `AtLeastWin10`. | Align with installer decision. |

### Low (12 items — minor case, polish, spec drift)

| ID | Surface | Location | Current Text | Problem | Proposed Replacement |
|---|---|---|---|---|---|
| T-36 | Browse bulk bar | `BrowseView.tsx:800` | `confirmLabel="merge"` | **Case** | `"Merge sets"` |
| T-37 | File details | `FileDetails.tsx:214,249` | `"Queued ${n} download job(s)..."` | **Polish** | ``Queued ${plural(result.jobs.length, "download")} for ${name}.`` |
| T-38 | Rules subtitle | `AppShell.tsx:53` | `"...and the rules that do it."` | **Polish** | `"...and the rules behind them."` |
| T-39 | Splash | `AuthGate.tsx:13` | `"Starting."` | **Spec drift** vs §1.3 `"Checking session."` | `"Checking session…"` (or update §1.3) |
| T-40 | Loopback unlock | `AuthGate.tsx:32,42`, `App.tsx:220` | `"Unlock code"` / `"Unlock"` | **Spec drift** (shipped UI is clearer!) | Update DS §1.3 to match shipped copy. |
| T-41 | Browse empty | `BrowseView.tsx:740` | `"No catalog results"` | **Mild jargon** | `"No files yet"` |
| T-42 | Backups JSON error | `BackupsPanel.tsx:184` | `"...because it is not valid JSON."` | **Mild jargon** | `"This file is not a valid BinDiggity settings backup."` |
| T-43 | RuleBuilder JSON | `RuleBuilder.tsx:121,127` | `"Compare them with those of another rule."` | **Polish** | `"BinDiggity could not read these conditions. Check the syntax or compare them with another rule."` |
| T-44 | Offline mode error | `failure_text.rs:62` | `"Turn it off in Settings..."` | **Minor omission** — omits footer switch. | `"Turn it off in the bottom bar or in Settings, then try again."` |
| T-45 | Playback engine | `playback_api.rs:142` | `"Videos play when the browser supports them."` | **Polish** | `"Videos play only when the browser supports their format."` |
| T-46 | Internal Rust strings | `tray.rs:92,107`, `file_opener.rs:92`, `shell/mod.rs:219`, `backups_api.rs:251,299,329,349`, CLI `--restore-tier-b` | Lowercase / raw `Persistence(...)` debug output | **Case / jargon** | Sentence case plain errors. |
| T-47 | Docs spelling & links | `README.md:61`, `DEPLOYMENT.md:43,74-76`, `SECURITY_MODEL.md:9,13` | British `"licence"` vs UI `"license"`; `SECURITY_MODEL.md:13` omits external browser links from About. | **Consistency** *(note: `schmoozeNET`/`SCHMOOZE_*` in docs are intentional upgrade notes, zero runtime UI leaks)* | Standardize on `"license"`; clarify About external links. |

---

## 4. Necessary Usenet Terms Glossary (Introduce Once Where First Needed)

| Term | Where First Needed | One-Sentence Plain-English Explanation |
|---|---|---|
| **Provider (NNTP server)** | Home next-step / Settings → Providers | The paid Usenet server account BinDiggity connects to in order to read post lists and download files. |
| **Newsgroup** | Groups → Find groups / Home | A topic-based Usenet channel (like `alt.binaries.example`) where people post files. |
| **Headers** | Groups → Your groups & top-bar Crawl widget | The small index entries describing each post (subject, sender, date, size) read before downloading actual files. |
| **Post / Article** | Groups → Crawl a part / NZB Contents | One message uploaded to a newsgroup; large files are split across many articles (parts). |
| **Crawl** | Top bar / Home / Groups | Reading a newsgroup's headers from your provider so posted files appear in Discover. |
| **Backup (fill) provider** | Settings → Providers → Role | A secondary provider used only to fetch parts that your primary provider is missing. |
| **TLS / STARTTLS** | Settings → Providers → Encryption | Encrypted connection modes protecting your sign-in and traffic (usually port 563 for TLS, 119 for STARTTLS). |
| **NZB** | Discover / Downloads → NZB / Job Details | A small XML index file listing exact article IDs for a posted file set so you can import, export, or fill missing parts without crawling. |
| **PAR2 repair** | Queue → failed download advice / Job Details | Recovery data posted alongside files that lets BinDiggity rebuild a small number of missing or damaged parts. |
| **Set / Sequence** | Discover → Group by / Set Inspector | Related files posted together as one release or series (for example, all photos from one shoot or a multi-volume archive). |
| **Archive / Encrypted** | Discover → Archives / File Details | A bundled file such as `.rar`, `.zip`, or `.7z`; encrypted archives need a password (BinDiggity lists candidate passwords but never unpacks or verifies them). |
| **Range / Numbering period** | Settings → Providers → What each provider added | Each provider numbers a newsgroup's articles differently, so BinDiggity tracks which article-number ranges were read during each period. |

---

## 5. What the Copy Does Really Well (Fairness Check)

1. **Zero `"Discard"` violations** across all 1,636 extracted strings, with crisp Queue verbs (`Pause`, `Stop and delete`, `Clear from list`, `Delete…`).
2. **Honest error advice (`failure_text.rs:17-71`)** — text-only posts are never called "damaged"; stops caused by settings name the exact setting verbatim.
3. **Plain-English Rule Builder (`ruleParts.ts:10-12`, `RuleFlow.tsx:136`)** — maps `par2` → *"Repair data"*, `nzb` → *"List of posts"*, `sfv` → *"Checksums"*, `nfo` → *"Text"*, and reads every rule aloud as a sentence.
4. **Transparent archive passwords (`ArchivePasswords.tsx:10-17`)** — marks candidate passwords *"not checked"* and falls back cleanly to *"Press Ctrl+C"*.
5. **Clear crawl meters (`GroupRow.tsx:113-135`)** — separates **Newsgroup** vs **This crawl** without summing across providers.
6. **Safety-first exFAT warnings (`bootstrap.rs:297-315`)** — explains NTFS permission/journaling loss plainly and advises *Quit* before unplugging.
7. **Calm privacy disclosures (`AboutView.tsx:43,107-111`)** — explicitly warns GitHub issues are public and confirms zero telemetry/update checks/AI.
8. **Quantified destructive confirmations (`GroupRemoval.tsx`, `DownloadQueue.tsx`, `BackupsPanel.tsx`)** — unticked disk-delete checkboxes by default and exact counts/sizes.
9. **Friendly connection test diagnostics (`ConnectionTest.tsx:24-31`)** — translates `dns`/`connect`/`tls`/`sign_in`/`overview` into plain steps.
10. **Honest retention & compaction notes (`RetentionPanel.tsx`, `CompactPanel.tsx`)** — *"Always stays"* tags and clear idle/skipped explanations.
