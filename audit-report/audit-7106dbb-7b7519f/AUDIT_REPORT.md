# BinDiggity End-to-End Audit & Remediation Report (`7106dbb..7b7519f`)

- **Audit & Fix Date:** 2026-12-29
- **Commit Range Audited:** `7106dbb` → `7b7519f` (10 commits, 11 feature domains)
- **Remediation Footprint:** `28` modified files (`+1,945 / -501`) + new [frontend/src/resultStates.test.ts](../../frontend/src/resultStates.test.ts), **zero** edits to frozen contracts (`crates/contracts`, `migrations/0001_init.sql`, `crates/engine/src/catalog/interface.rs`).
- **Orchestration Method:**
  1. Initial 4-shard parallel headless Codex read-only audit (`F7-01`–`F7-35`) + Phase 0/1/4 local execution + live HTTP API verification on disposable scratch catalogs.
  2. 4-shard parallel headless Codex `--mode write` P1 remediation across disjoint file sets (`F7-01`–`F7-17`, `F7-20`, `F7-27`, `F7-30`, `F7-31`).
  3. Dedicated Codex `--mode write` visual, 5-skin × light/dark, responsive (`390px`/`1024px`/`1920px`), and keyboard/ARIA accessibility sweep & fix pass (`A01`–`A12`).
- **Detailed Findings Table:** [FINDINGS.csv](FINDINGS.csv) (`47` total entries: `42` **fixed**, `1` **accepted_design**, `4` **open** P3s)

---

## Executive Summary & Post-Remediation Status

> **Verdict: GREEN FOR PUSH & INSTALLER BUILD (0 Open P0, 0 Open P1, 0 Open P2)**
>
> - **P0 (Blocker):** `0` open (`0` found)
> - **P1 (High):** **`0` open** (`17` audit P1s `F7-01`–`F7-17` + `4` visual/a11y P1s `A01`–`A04` **ALL FIXED & VERIFIED**)
> - **P2 (Medium):** **`0` open** (`20` fixed incl. `F7-18`, `F7-20`–`F7-31`, `A05`–`A11`; `1` `accepted_design`: `F7-19`)
> - **P3 (Low):** `1` fixed (`A12`), `4` open (`F7-32`–`F7-35`)
> - **Release Verification:** Pushing to `main`, running official **Windows packages** installer workflow + **CI** (Linux & Windows parity).

| Severity | Found | Fixed | Accepted Design | Open | Notes |
|---|---:|---:|---:|---:|---|
| **P0 (Blocker)** | 0 | 0 | 0 | **0** | No data loss, catalog corruption, auth bypass, frozen-contract change, or WAL deadlock |
| **P1 (High)** | 21 | **21** | 0 | **0** | `F7-01`–`F7-17` + `A01`–`A04` all fixed and covered by passing regression tests |
| **P2 (Medium)** | 21 | **20** | **1** | **0** | `F7-19` keeps `.nzb` out of default clutter companion extensions by design |
| **P3 (Low)** | 5 | **1** | 0 | 4 | `A12` fixed; Linux I/O parity, latent `mask.rs` bounds, test timing sensitivity, cold 207-file branch latency |

---

## Post-Remediation Verification Gate

### Phase 0 Invariants (Final Run)

| Check | Result |
|---|---|
| Frozen contracts diff (`crates/contracts`, `migrations/0001_init.sql`, `crates/engine/src/catalog/interface.rs`) | **PASS** (empty diff) |
| `python scripts/validate_traceability.py` | **PASS** (`401` reqs, `411` matrix checks, `0` errors; evidence: `32` met, `63` partial, `301` none) |
| `python scripts/audit_lockfiles.py` | **PASS** (`407` Cargo packages, `167` npm entries, `0` banned AI/copyleft deps) |
| Schema version alignment | **PASS** (`schema_migrations = 26`, `MAX_SCHEMA_VERSION = 26`, `MAX_RESTORABLE_SCHEMA_VERSION = 26`) |
| `cargo fmt --all -- --check` | **PASS** (exit `0`) |
| `cargo clippy --workspace --all-targets -- -D warnings` | **PASS** (exit `0`) |

### Phase 1 Automated Suites (Post-Remediation)

| Suite | Result | Notes |
|---|---|---|
| `bindiggity-engine --lib` (targeted modified modules) | **35 / 35 passed** | Plus **`grouped_list` `22 / 22 passed`** (incl. `tier_b_round_trip_preserves_alias_rows_and_partial_set_number_index`) |
| `bindiggity-engine --test '*'` | **44 / 44 passed** (`1` ignored) | All integration gates green |
| `bindiggity-server --lib` | **93 / 93 passed** | Includes `stale_revision_failure_has_a_machine_readable_work_error`, `stops_before_start_and_during_promotion_skip_the_job`, and expanded propagation tests |
| `bindiggity-server` integration (`background_work_gate`, `list_jobs_gate`, `phase4_media_downloads_gate`, `phase5_complete_product_gate`) | **25 / 25 passed** | Includes new threaded release isolation, grouped heading alignment, and offline manifest FIFO tests |
| `bindiggity-contracts` & `bindiggity-desktop` | **3 / 3 & 42 / 42 passed** | `38` desktop unit + `4` `installed_app` |
| `frontend` `npm run build` (`tsc -b && vite build`) | **PASS** (exit `0`) | `dist/assets/index-DUsh53C2.css` `213.76 kB`, `index-ChVIDeDe.js` `1,028.24 kB` |
| `frontend` `npx vitest run --maxWorkers=1` | **58 / 58 files, 788 / 788 passed** | **0 failed** (fixed Windows CRLF `skins.test.ts:185` and jsdom `PointerEvent` `RuleBuilder.test.tsx:207`) |

---

## Summary of Fixes Applied

### Backend & Concurrency (`Worker A`, `Worker B`, `Worker C`)
- **`F7-01`** ([connections.rs](../../crates/server/src/connections.rs)): Removed hard-coded `retries < 3` cap in `NetworkWaits::propagation_deadline`; guarded zero delay to avoid spin loops; verified 6 retries across window.
- **`F7-02`** ([connections.rs](../../crates/server/src/connections.rs), [worker.rs](../../crates/server/src/worker.rs)): Added `HeldNow.crawls` using `disk_is_low(root.path())`, gated `JobKind::HeaderCrawl` on `!held.crawls`, and reported low disk in `crawl_waits`.
- **`F7-03`** ([archives/mod.rs](../../crates/engine/src/archives/mod.rs)): Added extension-independent detection for NUL bytes, leading `/` or `\`, ASCII drive prefixes, and `..` components, plus embedded double-extension detection (ignoring benign versioned names like `release.v1.2.jpg`).
- **`F7-04` & `F7-20`** ([resources.rs](../../crates/engine/src/catalog/resources.rs), [repository.rs](../../crates/engine/src/catalog/repository.rs)): Restricted scratch cleanup to `run-*.tmp` and invoked `scratch.ensure_clean()` eagerly on catalog startup.
- **`F7-06`** ([threaded.rs](../../crates/engine/src/catalog/threaded.rs), [facets.rs](../../crates/engine/src/catalog/facets.rs)): Added `alias_generation` to `thread-files`, paginated total, and facet cache keys.
- **`F7-07` & `F7-15`** ([api.rs](../../crates/server/src/api.rs)): Added `subject_pattern(normalized_subject, display_filename)` fallback for threaded archive collapse, and collapsed `query_grouped` rows independently per heading slice while rewriting heading `at` offsets.
- **`F7-08` & `F7-09`** ([aggregate.rs](../../crates/engine/src/catalog/aggregate.rs), [threaded.rs](../../crates/engine/src/catalog/threaded.rs), [ThreadedBrowseView.tsx](../../frontend/src/components/ThreadedBrowseView.tsx)): Verified committed `policy_generation` and `alias_generation` on a fresh contained reader before cache insertion; preserved typed `ContractError::StaleRevision` instead of stringifying failures; handled HTTP 409 on both initial and cursor loads and tracked `alias_generation` in frontend.
- **`F7-10`** ([repository.rs](../../crates/engine/src/catalog/repository.rs), [grouped_list.rs](../../crates/engine/src/catalog/grouped_list.rs)): Validated expected `policy_generation` and `alias_generation` atomically inside `finalize_staging_manifest`'s `TransactionBehavior::Immediate` write transaction, aborting and deleting staged rows on mismatch.
- **`F7-12` & `F7-13`** ([work.rs](../../crates/server/src/work.rs), [backgroundWork.tsx](../../frontend/src/components/backgroundWork.tsx)): Serialized `stop`/`dismiss`/`try_claim_mutating` under the `Works` lock; checked `is_stopped()` both before entering/skipping the wait loop and before calling `job()`; emitted `queue_position` on all SSE events/responses and refreshed remaining queued jobs; updated frontend to treat queued jobs as active, allow `queued -> running`, show `Queued (#N)`, and expose Cancel instead of Dismiss.
- **`F7-17`** ([repository.rs](../../crates/engine/src/catalog/repository.rs), [api.rs](../../crates/server/src/api.rs)): Guarded `list_selection_manifest_items` against non-ready manifests; routed offline `DownloadsRequest::Manifest` through the same readiness/empty validation and FIFO `WorkKind::QueueDownloads` worker streaming 5,000-file keyset batches.
- **`F7-27`** ([aliases.rs](../../crates/engine/src/catalog/aliases.rs)): Rejected blank/whitespace `display_label`, blank members, `<2` distinct members from `members` itself, and non-member `canonical_key`.

### Frontend Functional (`Worker D`)
- **`F7-05`** ([ThreadedBrowseView.tsx](../../frontend/src/components/ThreadedBrowseView.tsx)): Added per-key `loadToken` invalidation; evicts unsettled (in-flight/loading/pending/error/job-tracked) branches on collapse while preserving settled cache reuse (`ThreadedAndFacets.test.tsx:274` green); reloads missing opened descendants on parent reopen; checks cancelled state for all pending job kinds.
- **`F7-11`** ([BrowseView.tsx](../../frontend/src/components/BrowseView.tsx), [App.tsx](../../frontend/src/App.tsx)): Fixed mixed-type branch query construction, preserved threaded destination metadata on sync and async HTTP 202 `from-query` paths, and handed completed background manifests to the confirmation UI.
- **`F7-14` & `F7-16`** ([BrowseView.tsx](../../frontend/src/components/BrowseView.tsx), [ThreadedBrowseView.tsx](../../frontend/src/components/ThreadedBrowseView.tsx)): Tracked full `member_file_ids` across Flat/Grouped selection and threaded keyboard `Space`/`x`; excluded collapsed archives from duplicate folding so unique volumes are never hidden.
- **`F7-30` & `F7-31`** ([FileDetails.tsx](../../frontend/src/components/FileDetails.tsx), [BrowseView.tsx](../../frontend/src/components/BrowseView.tsx), [App.tsx](../../frontend/src/App.tsx)): Deduplicated missing-part warnings with ordinals and tooltips; added inline member expansion; synced `savedView().collapseArchives` into initial `query.collapse_archives`.

### Codex Visual, 5-Skin, Responsive & Accessibility Sweep (`A01`–`A12`)
All 12 findings fixed in `frontend/` and verified with `60` targeted Vitest tests + `resultStates.test.ts` calculated contrast checks across all 10 skin/scheme combinations (`default`, `minimalistic`, `retro-90s`, `futuristic`, `retro-futuristic` × light & dark). Protected `skins.css` light-bar rules remain untouched (`git diff --exit-code -- frontend/src/styles/skins.css` clean).

- **P1s fixed:** `A01` (narrow Details archive warnings hidden), `A02` (Grid/Gallery archive member expansion), `A03` (Details arrow navigation skipping expanded members), `A04` (Threaded expanded archive tree semantics & keyboard navigation).
- **P2s fixed:** `A05` (generic disclosure labels), `A06` (indeterminate partial selection state), `A07` (Combine groups pill wrapping/overflow), `A08` (Combined settings focus restoration on remove/uncombine), `A09` (queued progress/action label clarity), `A10` (Usenet settings fieldset legends & `aria-describedby`), `A11` (responsive wrapping, action clearance, forced-colors & focus-visible rings).
- **P3 fixed:** `A12` (threaded archive option staying visible after browsing sets).

---

## Baseline Phase 4 Profiling (Pre-Fix Release Build, Disposable 1M-Article Scratch Root)

- **`bench_unlimited --scale 1m --backend sqlite`:** `1,011,584` articles (`526,016` files) ingested in `22.78 s`, `warm_browse_p95_ms = 32.79 ms` (vs `737 ms` prior audit F-003), `next_page_p95_ms = 32.75 ms`, `thread_expand_p95_ms = 44.31 ms`, `peak_bytes = 606.2 MiB`, `60/61` FileIndex blocks at `stored = 31`.
- **Live release server (`bindiggity-app.exe`):** `top group_name` `713.1 ms` cold → `1.9 ms` warm; `level1 sender` (19,588 files) `36.1 ms` → `2.0 ms`; `level2 subject_pattern` (207 files) `1,040.9 ms` → `1.5 ms` (`F7-35`); `from-query` **495,350 files** completed in `5.45 s` at **`156.1 MiB` peak RSS** with exact SQL match.

---

## Residual Open Items & Manual Checks

- **Accepted Design (`1`):** `F7-19` (`.nzb` stays out of default clutter companion extensions so enabling clutter hygiene does not empty the NZB tab; configurable manually).
- **Open P3s (`4`):** `F7-32` (Linux I/O priority no-op, labelled Windows-only), `F7-33` (latent `mask.rs` bounds/accounting), `F7-34` (test timing sensitivity under heavy parallel CPU load), `F7-35` (1,040.9 ms cold 207-file sub-branch).
- **Live Browser Spot-Check:** Headless Chrome GPU initialization and Chrome remote debugging (`DevToolsActivePort`) were unavailable in this environment; verify actual wrapping, focus-ring clearance, forced-colors, and screen-reader announcements in Chrome/WebView2 when convenient.
- **Linux CI & Windows Installer:** Triggered via GitHub Actions on push to `main`.
