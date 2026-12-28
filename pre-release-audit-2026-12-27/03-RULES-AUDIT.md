# Part 1 — Rules Engine & Visual Rule Builder Audit

**Commit audited:** `40a866d048d86228d7825735c2200202d4bdd0f6`  
**Raw evidence:** [`raw/rules-correctness.json`](raw/rules-correctness.json), [`raw/rules-builder-ui.json`](raw/rules-builder-ui.json), [`raw/nzb-partial-rule-bug.json`](raw/nzb-partial-rule-bug.json), [`raw/rules-scale-fast-100m.json`](raw/rules-scale-fast-100m.json), [`raw/rules-scale-slow-100m.json`](raw/rules-scale-slow-100m.json).

---

## 1. Executive Summary

- **What works well:** Multi-rule SQL expression depth (`F-051`) is **fixed** via balanced tree generation (`crates/engine/src/query/mod.rs:164-175`); all 1,000 mixed rules saved and queried cleanly. Conflict precedence (`protect` > `block` > `hide`) holds for purge/export/browse, `auto_delete_on_block` defaults safely to `false`, and pre-builder `or(archives, nzb)` rules open, display, and act correctly.
- **What is broken:** Concrete bugs (**BD-01**, **BD-03**, **BD-04**, **BD-15**), two builder UX gaps (**BD-16**), and browse/crawl slowdown under worst-case broad rules (**BD-17**).

---

## 2. Scaling Benchmarks (100M Posts / 18.5M Files, `≥3` Reps Each)

Baseline 0-rule `photos_default_p1` browse on the same `root-100m` catalog was **`32.2 ms` median** (fast) / **`32.2 ms` median** (slow). Every timing below is **median / worst (ms)**.

### 2.1 Fast Drive ([`raw/rules-scale-fast-100m.json`](raw/rules-scale-fast-100m.json))

| Rules | Active | Browse p1 (idle) | Browse p1 (crawl) | Save 1 broad rule | Live count (summary) | Toggle rule | Undo (delete rule) | Crawl speed (approx. art/s) |
|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| **0** *(baseline)* | 0 | `32.2 / 32.4` | `32.2 / 33.7` | — | — | — | — | — |
| **1** | 1 | `163.9 / 175.3` | `154.2 / 170.3` | `591.6 / 634.9` | `2,014.5 / 2,017.7` | `10.0 / 397.6` | `6.2 / 660.3` | `1,784` *(cold warmup)* |
| **10** | 10 | `161.7 / 171.1` | `172.0 / 172.3` | `5.0 / 6.8` | `2,005.1 / 2,011.1` | `3.6 / 597.4` | `2.7 / 2.9` | `3,886` |
| **100** | 100 | `165.1 / 171.3` | `185.4 / 189.0` | `4.1 / 661.1` | `2,003.7 / 2,010.5` | `6.3 / 713.1` | `3.2 / 5.1` | `3,722` |
| **1,000** | 1,000 | `272.5 / 276.4` | `279.4 / 298.3` | `9.5 / 10.1` | `2,008.2 / 2,009.5` | **`684.3 / 800.3`** | `8.1 / 8.1` | **`3,003`** *(−22.7% vs 10)* |

### 2.2 Simulated Slow Drive ([`raw/rules-scale-slow-100m.json`](raw/rules-scale-slow-100m.json))

Calibrated 10-worker `slow_io.py` load (`write_fsync` p50 `1.16 → 4.56 ms`, p95 `1.32 → 7.02 ms`).

| Rules | Active | Browse p1 (idle) | Browse p1 (crawl) | Save 1 broad rule | Live count (summary) | Toggle rule | Undo (delete rule) | Crawl speed (approx. art/s) |
|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| **1** | 1 | `159.7 / 207.8` | `141.2 / 171.3` | `29.9 / 2,186.3` | `2,009.0 / 2,012.6` | `20.7 / 10,968.1` | `39.2 / 751.1` | `2,185` *(cold warmup)* |
| **10** | 10 | `158.5 / 161.0` | `140.9 / 173.1` | `25.1 / 25.1` | `2,009.5 / 2,011.6` | `23.1 / 25.0` | `24.8 / 27.3` | `3,972` |
| **100** | 100 | `263.5 / 272.3` | `246.2 / 249.5` | `23.5 / 30.2` | `2,009.6 / 2,011.9` | `29.7 / 932.0` | `24.8 / 27.3` | `3,299` |
| **1,000** | 1,000 | `264.8 / 275.3` | `249.3 / 262.9` | `27.4 / 28.8` | `2,012.7 / 2,015.7` | **`547.9 / 691.4`** | `25.2 / 25.6` | **`3,183`** *(−19.9% vs 10)* |

**Notes:**
- **Rule mix tested (worst case):** equal rotation of (a) broad text match (`subject contains "a"` / `"202x"` — note rule #1 alone hides nearly all bulk photos!), (b) 10-sender `OR` lists, (c) nested `OR(AND(filename contains "sample", size >= 100KB), ext eq)`, (d) `or(content_type eq archives, nzb)`, and (e) simple sender rules. At `level = 100`, 25 `logical_file` exceptions were attached to the **first** rule (the broad `contains "a"` rule).
- **Key scaling takeaways:**
  1. The `32.2 ms` baseline includes a `20 ms` count wait (`crates/engine/src/catalog/browse.rs:79`). Because rule #1 hides nearly every bulk photo, these numbers represent a **worst-case** broad-rule mix rather than typical selective rules (`163.9 ms` at 1 rule, `272.5–279.4 ms` at 1,000 rules).
  2. At **1,000 rules**, rule toggle jumps to **`547.9–684.3 ms`**, and 5,000-article crawl throughput drops **~19.9–22.7%** vs 10-rule steady state.
  3. **Live count clarification:** The `2,004–2,014 ms` column above measured `POST /api/v1/query/summary` (which has a deliberate 2-second wait budget), **not** the Rule Builder's `/categories/policy/plan` endpoint. Actual builder count latency was **not measured** here (`BD-15`).
  4. Worst-case **fsync-contention stalls** hit **`10.97 s`** on rule toggle and **`2.19 s`** on rule save when SQLite fsync competes with background I/O.
- **Not yet timed end-to-end:** Applying a brand-new `block` rule with `auto_delete_on_block = true` against a large set of downloaded files on disk, and direct timing of `/categories/policy/plan`.

---

## 3. Correctness Truth Table (Small Catalog, Known Answers)

Tested on isolated `root-small` (`2,500` posts, `612` files, `10` sets, [`raw/rules-correctness.json`](raw/rules-correctness.json)).

| # | Case | Expected | Actual | Result |
|---:|---|---|---|---|
| 1 | `hide` single file | Hidden from browse; `get` denied; NZB export still allowed | `visible: false`, `get: 403`, `export_nzb: 200` | **Pass** |
| 2 | `block` (`auto_delete_on_block=false`) | Hidden from browse; `get` and NZB export denied | `visible: false`, `get: 403`, `export_nzb: 403` | **Pass** |
| 3 | Overlap: `hide` + `block` + `protect` | Hidden & export denied (`block`), purge refused (`protect`) | `visible: false`, `export_nzb: 403`, `purge: 403 ("file 2 is protected from purge")` | **Pass** |
| 4 | Predicate `block` + `logical_file` exception | Excepted file stays visible and exportable | `visible: true`, `export_nzb: 200` | **Pass** |
| 5 | **Live count vs exception** | Count should exclude excepted files | `RuleBuilder.tsx:70` calls `/categories/policy/plan` omitting `draft.exceptions` (`affected_files: 1` when rule excludes it). Note: hardcoded `action: "hide"` does not change `affected_files`; builder count latency was not measured. | **Fail (`BD-15`)** |
| 6 | **`source_observation` `block` rule on set member** | Hidden in browse **and** excluded from set `eligible_members` | `visible_in_browse: false`, **`still_in_eligible_members: true`** (file `198`, location `258`; test used a **`block`** rule at `test_rules_correctness.mjs:147`) | **Fail (`BD-04`)** |
| 7 | `auto_delete` rule alone | Inert without `block` + `auto_delete_on_block` | `visible: true`, `get: 200` | **Pass** |
| 8 | Single rule with 1,005 flat `OR` leaves (`71,273 B`) | Cleanly rejected over 64 KiB cap; existing queries keep working | `400 "predicate rule exceeds 64 KiB"`; subsequent browse `200` | **Pass** *(note: `<64 KiB` flat ~990-leaf SQLite depth not directly probed)* |
| 9 | Structural `real_set` `hide` rule + same-target exception | API & UI agree | API returned `200 OK` storing exception, **but** `ruleModel.ts:368,374` sets `takesExceptions = false` and sends `exceptions: []` on save | **Fail (`BD-01`)** |
| 10 | `or(content_type eq archives, content_type eq nzb)` | Hides both `archives` and `nzb` | `archives_items_visible: 0`, `nzb_items_visible: 0` | **Pass** |
| 11 | `block` does not delete existing download when switch OFF | `auto_delete_on_block: false` keeps local copies | Switch verified `false` by default; `download_status: 201` *(note: test did not poll transfer to completion before reading copy count: `copies_before: 0, copies_after: 0`)* | **Partial** |
| 12 | Default automation switches | `auto_delete_on_block`, `auto_extract`, `auto_backup_full` OFF | Verified `auto_delete_on_block: false` | **Pass** |

---

## 4. Legacy Compatibility & Archive → NZB Migration

- **Exact `eq("archives")` rule (`raw/upgrades-and-nzb.json`):** Migrated cleanly from `v18` and `v20` and `v21` to `or(eq("archives"), eq("nzb"))`. Opens, displays, and behaves identically in the new Visual Rule Builder (`orRuleText: true`).
- **Partial-substring rule bug (`BD-03`, [`raw/nzb-partial-rule-bug.json`](raw/nzb-partial-rule-bug.json)):**
  - Rule 1 (`eq("archives")`) → **migrated** to `or(archives, nzb)`.
  - Rule 2 (`eq("extension", "nzb")`) → unchanged (already covers NZB).
  - Rule 3 (`contains("content_type", "arch")`) → **skipped!** Because `crates/engine/src/catalog/nzb_files.rs:98` queries `WHERE {column} LIKE '%archives%'` even though `cover_nzb()` at line `160` supports arbitrary matching substrings.
  - **Impact:** Any pre-v22 **`policy_rules`** entry using `contains("arch")` / `"arc"` / `"chiv"` silently stops matching `.nzb` files after upgrade. *(Clarification: saved searches and watches are **not** affected because `update_ast` at `nzb_files.rs:147-157` acts only when `content_type == Archives`, whose JSON always contains `"archives"`.)*
  - **Repair note:** `nzb_files.rs:98` runs once at v22, so fixing only the migration leaves catalogs **already on v22** unrepaired — a one-time repair step is also needed. *(Raw JSON note: `partial_arch_rule_migrated: true` in `raw/nzb-partial-rule-bug.json` was a false-positive script check annotated in `_note`.)*

---

## 5. Download-Delete Safety

- `auto_delete_on_block` defaults to **`false`** (`raw/rules-correctness.json` case 12).
- `auto_delete` alone does **not** hide or delete files (case 7).
- **No automated rule can delete a downloaded file without explicit user opt-in.**
- **Residual caveat (`BD-14`, Low):** Outside the rules engine, metadata-only group removal (`override_protections: true` with `delete_local_copies: false`, `crates/server/src/group_removal.rs:156-157`) is intended per code comments to remove `local_copies` DB rows while leaving disk files untracked; the confirmation dialog should make this explicit.

---

## 6. Visual Rule Builder UI & Input Testing ([`raw/rules-builder-ui.json`](raw/rules-builder-ui.json))

| Check | Result | Evidence |
|---|---|---|
| Existing `OR` rule renders cleanly in list & builder | **Pass** | `orRuleText: true`, opens with Edit button |
| Unfinished rule feedback & Create button | **Pass** | Clicking `New rule` + palette `Sender` enables builder cleanly; in-app draft persists across navigation (`draftKeptAfterNav: true`) |
| **Unsaved changes on browser close / reload** | **Fail (`BD-16`)** | `beforeunloadAttached: false` — closing window or reloading discards unsaved rule edits with no warning |
| **Mouse & touch drag (`touch-action`)** | **Fail (`BD-16`)** | `.rule-grip` has `touch-action: none`, **but** `.rule-block` palette items have `touch-action: auto`, so touch drags risk scrolling the page instead of dragging the part |
| Responsive layout at `390 px` width | **Pass** | `overflow390: false` |
| Keyboard undo / editing | **Partial** | Undo feedback text (`"Undone"`) present; full arrow-key reordering across nested OR groups should be verified during human screen-reader check (Owner Checklist #8) |
| **Silent exception wipe on edit/save** | **Fail (`BD-01`)** | `ruleModel.ts:368,374` drops exceptions on structural `hide`/`block` rules when re-saved |
| **Live count accuracy** | **Fail (`BD-15`)** | Omits `draft.exceptions` when calling `/categories/policy/plan` (latency not directly measured) |
