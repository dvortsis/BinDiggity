# Ranked Findings — BinDiggity Pre-Release Audit

**Commit audited:** `40a866d048d86228d7825735c2200202d4bdd0f6`  
**Machine-readable copy:** [`findings.csv`](findings.csv)  
**Totals:** **33 findings** — **0 Blocker**, **4 High**, **22 Medium**, **7 Low** (`23` New, `10` Carried over / Related from prior reviews).  
**Severity rubric:** `Blocker` (confirmed lost data, exploitable security hole, or cannot install/start) · `High` (public-release gate: security gap, silent false-exact data/rescans, major misleading error, unsigned distribution) · `Medium` (meaningful bug, scale/UX/perf, accessibility, or doc/ops defect) · `Low` (minor polish, intended edge needing copy clarity, theoretical edge, or legal/hardening follow-up).  
**Effort:** `S` (<1 day) · `M` (1–4 days) · `L` (1+ week).

> **Why zero findings are labeled `Blocker` for local daily use:** BinDiggity passes `--self-check` and `--window-check`, migrates `v18`/`v20`/`v21` → `v22` safely (resuming after forced kill), restores an 18 MB / 9,386-file Tier B backup with `integrity = ok`, survives forced kills during download and backup plus `subst W: /D` drive unmount without corruption, keeps auth/CSRF/Origin tight on `127.0.0.1`, and ships zero telemetry or AI libraries. *(Note: interrupted group removal was not exercised due to an audit-script bug — see [`07-RELEASE-CHECKLIST.md`](07-RELEASE-CHECKLIST.md).)* For a **public release**, **BD-02**, **BD-07**, **BD-11**, and **BD-12** are the High gates; **BD-03** and **BD-10** are cheap enough to fix in the same pass.

---

## High Severity (4 findings)

### BD-02 · Unicode bidi override characters bypass filename sanitization · Effort `S` · *New (Security, code-only)*
- **Repro:** Supply a filename containing `U+202E` (Right-to-Left Override), e.g., `invoice\u202egpj.exe`, during download destination creation or archive inspection. *(Code-only; not live-reproduced.)*
- **Evidence:** `crates/engine/src/media/mod.rs:1081`, `crates/engine/src/presets.rs:105`, `crates/server/src/worker.rs:133`, and `crates/engine/src/storage/mod.rs:70` check only `c.is_control()`, which returns `false` for Unicode `Cf` format chars (`U+200E–200F`, `U+202A–202E`, `U+2066–2069`). By contrast, `crates/engine/src/media/subtitles.rs:34` explicitly strips them.
- **Root cause:** Inconsistent character filter across filename creation/validation paths.
- **Fix:** Strip bidi/isolate control characters **when names are created** and escape/isolate them on display. **Do not** reject them inside `validate_leaf` (`storage/mod.rs:70`), because `validate_leaf` also guards opening and deleting — rejecting there could strand already-saved files.

### BD-07 · High-cardinality aggregation drops singletons, rescans map past 1M keys, and labels truncated totals exact · Effort `S–M` · *Carried over (`F-006`, code-only)*
- **Repro:** Aggregate a dimension with `>1,000,000` distinct keys (e.g., raw subjects or huge sender pools).
- **Evidence:**
  1. `crates/engine/src/catalog/grouped.rs:12,583-585` runs `if tally.len() > MAX_DISTINCT { tally.retain(|_, t| t.files > 1); }` with no truncation flag.
  2. If `>1M` keys each have `≥2` files, `retain()` frees nothing and **rescans the entire map on every subsequent row**, tying up the 2 large aggregate slots (`crates/engine/src/catalog/aggregate.rs:32`).
  3. `crates/engine/src/catalog/threaded.rs:713,717,727` reports the post-drop bucket count as `total_distinct` with **`total_is_exact: true`** whenever catalog revisions match.
- **Root cause:** Unflagged memory guard with no rescan backoff and no completeness distinction between file totals and bucket counts.
- **Fix:** Return an explicit completeness status (`complete` / `sampled` / `truncated`), never set `total_is_exact: true` after dropping keys, prevent repeated no-op `retain()` scans, and spill large tallies to disk.

### BD-11 · Misleading errors for 0 enabled providers and omitted playback `?codecs=` · Effort `S` · *New*
- **Repro:** Disable all providers and start a crawl or enqueue a download; call `/api/v1/playback/{id}` without `?codecs=`.
- **Evidence:** Live-reproduced in [`raw/live-errors.json`](raw/live-errors.json): crawl wrongly blames `"Your provider could not be reached..."`; download says `"download storage and providers are required"`; playback says `"This browser cannot play VP9..."`.
- **Root cause:** `crates/server/src/failure_text.rs:101-104` collapses `"no crawl pools"` into `TransientRemote`; `playback_api.rs` treats omitted `?codecs=` identically to unsupported VP9.
- **Fix:** Split zero-enabled-providers into its own message naming **Settings → Providers**; handle omitted `?codecs=` explicitly.

### BD-12 · Binaries/installer unsigned; no Cosign or SLSA provenance · Effort `M` · *Related to `F-043` (signing is new)*
- **Repro:** Inspect `.github/workflows/release.yml` and `packaging/windows/`.
- **Evidence:** No Authenticode signing step for `BinDiggity.exe` or NSIS installer; no Cosign/SLSA attestation for container images. *(Clarification: `F-043` itself tracked build provenance — FFmpeg cache key and Caddy — not Authenticode signing.)*
- **Root cause:** Signing infrastructure deferred from local/private builds.
- **Fix:** Add Authenticode signing (Windows) and Cosign + SLSA provenance (Docker) before public release.

---

## Medium Severity (22 findings)

| ID | Title | Evidence / Cause | Fix | Effort |
|---|---|---|---|---|
| **BD-01** | RuleBuilder wipes same-target exceptions on structural `hide`/`block` rules | API allows same-target exception on `real_set` `hide` (`200 OK`, `raw/rules-correctness.json` `case9`); `ruleModel.ts:368,374` sends `exceptions: []` vs `policies/mod.rs:716-723` *(UI wipe not live-reproduced; API-created exception only)* | Preserve existing exceptions on save or allow same-target exceptions in `takesExceptions()` | S |
| **BD-03** | Archive→NZB migration skips partial-substring `policy_rules` | Live-reproduced (`raw/nzb-partial-rule-bug.json`; raw flag is false positive): `eq("archives")` migrated, `contains("arch")` skipped. `nzb_files.rs:98` queries `LIKE '%archives%'` (runs once at v22). Only `policy_rules` affected (`update_ast` at `:147-157` acts only on `content_type == Archives`) | Scan all `content_type` `policy_rules` AND add a repair step for catalogs already on v22 | S |
| **BD-04** | `source_observation` `block` rule ignored in set membership (*Carried over: `F-013`/`F-071`/`F-086`*) | Live-reproduced (`raw/rules-correctness.json` `case6`, **`block`** rule): file `198` hidden in browse, `still_in_eligible_members: true`. `read.rs:519-526` omits `source_observation`; `sets_of_file` (`hand_made_sets.rs:308`) also calls `eligible_members` *(code-only)* | Include `source_observation` rules in `eligible_members` SQL filter | S |
| **BD-05** | Grouped view hard-caps at `10M` matching files *(not reached in test catalog)* | `grouped_list.rs:33,420-423` explicit limit w/ clear message; `posted_size.rs:37` caps at `16.77M`. Note: `root-100m` puts 85% of **posts** (~57% of **files**) in massive group; largest query type is `6.59M` photos (`3.51M` in massive group), which returned `200` | Lazy disk-backed/group-level aggregation | L |
| **BD-06** | Unlimited scroll exceeds Chromium `33.55M px` `LayoutUnit` limit *(calculated)* | `LongList.tsx:81-89,164-180` + `browseCatalog.ts:51-57` O(N²). Breaks at `633,102` details (`53 px`), **`~447,392`** 4-col or **`~671,088`** 6-col grid items (`300 px`); requires ~1,580 consecutive 400-row loads | Cap active rows (8k–20k sliding window) and rebase physical scroll coordinate | L |
| **BD-08** | Session total `CLS 0.46–0.49` across load, view switches & scroll | `raw/journeys-fast-100m.json` (`bench_journeys.mjs:212-266`). Initial load alone was not isolated; cause unconfirmed | Measure initial load vs view switches separately, then reserve geometry where shifts occur | M |
| **BD-09** | Sets projection returns `0` items while pending (after `2.0 s`) | `sets_projection_photos` `2,006.8 ms` idle / `2,012.0 ms` crawl returning `items: 0, pending: true`. *(Summary's 2 s wait is a deliberate long poll after rows render, `api.rs:910-912`)* | Serve cached/fast first-page set rows immediately while computing exact counts async | M |
| **BD-10** | Installer allows Win10 while claiming Win11-only; disables Repair | `packaging/windows/installer.nsi:121-122,148,210`, `view.rs:223-225`. Docs support Windows 11 only; `NoRepair = 1` is normal (Low) | Tighten gate to `${AtLeastWin11}` to match docs (making Win11 WebView2 text accurate) | S |
| **BD-13** | Global Docker login throttle locks out valid password (*Carried over: `F-040`*) | Live-reproduced (`raw/docker-and-delete-kill.json`): 10 bad passwords → `429` for valid password too | Rate-limit per source IP with exponential backoff | M |
| **BD-15** | RuleBuilder live count omits exceptions *(builder latency not measured)* | `RuleBuilder.tsx:64-74` calls `/categories/policy/plan` omitting `draft.exceptions`. Hardcoded `action: "hide"` does not alter `affected_files`. *(Earlier 2.0 s figure measured `/query/summary`, not the builder endpoint)* | Pass `draft.exceptions` to `/categories/policy/plan` and time builder count directly | S |
| **BD-16** | RuleBuilder lacks `beforeunload` guard & `.rule-block` `touch-action: none` | Live CDP (`raw/rules-builder-ui.json`): `beforeunloadAttached: false`, `paletteTouchAction: "auto"` (grip is `"none"`) | Wire `beforeunload` when dirty; add `touch-action: none` | S |
| **BD-17** | Worst-case broad rules slow browse & crawl | `raw/rules-scale-fast-100m.json`: baseline `32.2 ms` (incl. `20 ms` count wait, `browse.rs:79`); rule 1 hides nearly all bulk photos (`163.9 ms`); `1,000` mixed rules `272.5 ms`, toggle `684.3 ms`, crawl `3,886 → 3,003 art/s` (`−22.7%`) | Cache compiled predicates and benchmark selective rule sets separately | M |
| **BD-18** | Non-date sort indexes omit `group_id` and exclude `unidentified` | `migrations/0014_scale_catalog.sql:97-109` | Benchmark group-scoped `WITHOUT ROWID` sort tables on truly sparse groups | M |
| **BD-19** | Selection manifests require explicit IDs, cap at 100k, run 2N–4N SQL checks | `repository.rs:434-484`; `grouped_list.rs:1042`; `delete_many_manifest_100` `607.7 ms` crawl (`4,494.3 ms` worst under fsync contention) | Query-defined frozen selections + chunked materialization | L |
| **BD-20** | Aggregate workers spawn before admission; oversized cache stays (*Carried over: `F-005`*) | `crates/engine/src/catalog/aggregate.rs:32-47,385-408,480-509` | Bounded priority queue + hard single-entry byte cap | M |
| **BD-21** | Docker compose comments out `BINDIGGITY_VAULT_KEY_FILE` (*Carried over: `F-039`*) | `packaging/docker/` template leaves vault key commented out | Enable or prominently document required vault key for NAS/shared deployments | S |
| **BD-22** | 201 hit targets below minimum size (`18×18` checkboxes, `170×21` buttons) | `raw/first-use-security-a11y.json` | Expand clickable padding / pseudo-element to `≥24×24` (`≥44×44` touch) | S |
| **BD-23** | `RulesReviewView` `aria-label="Unhide"` vs visible `"Show again"` (WCAG 2.5.3) | `frontend/src/components/RulesReviewView.tsx:166-169` | Align `aria-label` with visible label | S |
| **BD-24** | Raw Rust/serde/Axum errors leaked on bad API input & CLI restore path | Live-reproduced (`raw/live-errors.json`) | Wrap parse/IO errors into plain sentence-case messages + next steps | S |
| **BD-25** | Hardcoded SBOM `"0.1.0"` & `test_matrix.yaml` contradicts shipped PAR2 | `scripts/generate_third_party.py:187`; `docs/acceptance/test_matrix.yaml:5` | Read version from `Cargo.toml`, validate in CI, update matrix | S |
| **BD-26** | `docs/DEPLOYMENT.md:189` wrongly claims downloads >128 MiB fail | Static doc review | Update doc to match streaming download support | S |
| **BD-33** | Downloaded files receive no Mark of the Web (`Zone.Identifier`) *(New)* | No `Zone.Identifier` or `IAttachmentExecute` in `crates/`, `packaging/`, or `docs/`; worsens `BD-02` when opened in Explorer (in-app opening limited by `downloads/mod.rs:22-45`) | Write `Zone.Identifier` ADS (or call `IAttachmentExecute`) on downloaded files on Windows | S |

---

## Low Severity (7 findings)

| ID | Title | Evidence / Cause | Fix | Effort |
|---|---|---|---|---|
| **BD-14** | Metadata-only group removal leaves disk files untracked | Intended per code comments (`group_removal.rs:156-157`: `override_protections=true, delete_local_copies=false`) | Clarify confirmation dialog text that files remain on disk untracked | S |
| **BD-27** | `"Counting… 11 s"` remained visible after UI search settle | `raw/loading-signs-100m.json` `after_settle` | Add Stop / fallback label for slow background counts | S |
| **BD-28** | Grouped continuation uses linear ID search (*Carried over: `F-021`*) | `grouped_list.rs:623-636` `iter().position(...)` | Persist generation ID + index hint in cursor | S |
| **BD-29** | Ko-fi CSP drift vs DS §3.6; `"Delete"` wording when disk files stay | CSP `frame-src https://ko-fi.com`; `CategoryDialogs.tsx:93,104-105` | Document click-to-load Ko-fi iframe; use `"Remove from catalog"` | S |
| **BD-30** | No formal counsel review of bundled FFmpeg & crate notices (*Carried over: `F-044`*) | `audit_lockfiles.py` passes; counsel review out of scope | Review FFmpeg build flags and redistribution notices | M |
| **BD-31** | NZB export XML lacks hard server byte cap (*Carried over: `F-019`*) | `crates/server/src/api.rs` `export_nzb` | Cap or stream XML output | S |
| **BD-32** | Confined Windows media workers share one writable AppContainer profile (*Carried over: `F-075`*) | `crates/desktop/src/worker_windows.rs:104-109` (a compromised worker shares profile state with later runs) | Create a separate or cleaned AppContainer profile per worker run | S |

> **Additional note (Low, S — untested in app):** The `F-051` fix balances *separate rules* (`query/mod.rs:164-175`), not conditions inside one very long `"any of"` rule. About 1,000 short flat `OR` leaves fit inside `64 KiB` and failed SQLite's expression-depth limit in an isolated in-memory check (`query/expr.rs:104-109`).

---

## Prior Findings Checked & Settled / By Design (Not Re-Listed)
- **`F-051` (multi-rule SQL predicate depth):** **Fixed** — balanced tree in `crates/engine/src/query/mod.rs:164-175`; 1,000 rules save and query cleanly.
- **`F-007` (branch offset drift):** By design/accepted behavior for live lists; addressed in [`06-MASSIVE-GROUPS.md`](06-MASSIVE-GROUPS.md).
- **`F-009` (PAR2 solver memory):** Mitigated by `MAX_MISSING_BLOCKS = 8,192` (`crates/engine/src/repair/mod.rs:366`).
- **`F-029`, `F-038`, `F-074`:** Settled/by design (explicit user policy, exFAT acceptance, loopback cookie).
- **Daily-use #1, #8, #15:** Verified improved on 100M posts (`~32 ms` default browse, `32 ms` exact sender filter, `806 ms` initial `storage_diagnostics`).
