# Executive Summary — BinDiggity Pre-Release Audit (2026-12-27)

**Commit audited:** `40a866d048d86228d7825735c2200202d4bdd0f6` (`main`) · **Verdict:** **Ready with conditions (local daily use) — Not ready for public release until High gates are cleared**

BinDiggity is strong in its core engine: it starts in `171 ms` (`1,240 ms` under fsync contention), stops in `42 ms`, reopens in `777 ms`, serves indexed page-1 queries in **`~32 ms`** across **100M posts (`18.5M` files, `38.34 GB`)**, keeps auth/CSRF/Origin tight on `127.0.0.1`, contains zero AI/telemetry, and recovers cleanly from hard kills during downloads/backups and unplugged drives.

**Totals:** **33 findings** — **0 Blocker**, **4 High**, **22 Medium**, **7 Low** ([`02-RANKED-FINDINGS.md`](02-RANKED-FINDINGS.md)).

---

## Public-Release Gates (4 High Findings + 1 Retest)

1. **`BD-02` · Filename spoofing (High, S, code-only):** Unicode bidi override chars (`U+202E`, isolates) bypass `char::is_control()` in `media/mod.rs:1081`, `presets.rs:105`, `server/src/worker.rs:133`, and `storage/mod.rs:70`, unlike `subtitles.rs:34`. Fix: strip on creation and isolate on display (do not reject in `validate_leaf`).
2. **`BD-07` · High-cardinality truncation & rescans (High, S–M, code-only, `F-006`):** `grouped.rs:12,583-585` drops singletons at `1M` keys, repeatedly rescans if `>1M` keys repeat (blocking the 2 large aggregate slots), and `threaded.rs:713,717,727` labels the truncated count `total_is_exact: true`.
3. **`BD-11` · Misleading errors (High, S, live-reproduced):** Crawl with 0 enabled providers blames network outage (`failure_text.rs:101-104`); playback without `?codecs=` blames VP9 (`playback_api.rs`).
4. **`BD-12` · Unsigned binaries/containers (High, M, related to `F-043`):** No Authenticode signing (Windows) or Cosign/SLSA attestation (Docker).
5. **Retest needed:** Interrupted group removal (`DELETE` script omitted required `{confirmed: true}` body — see [`07-RELEASE-CHECKLIST.md`](07-RELEASE-CHECKLIST.md)).

*(Recommended cheap additions in the same pass: **`BD-03`** partial `LIKE '%archives%'` rule migration + v22 repair step, **`BD-10`** align installer gate to Win11 matching docs, and **`BD-33`** Mark of the Web on Windows downloads.)*

## Top 10 Most Valuable Fixes (Impact ÷ Effort)

| Rank | ID | Fix | Effort | Impact |
|---:|---|---|---:|---|
| 1 | `BD-02` + `BD-33` | Strip bidi controls at creation, isolate on display, write `Zone.Identifier` on downloads | S | Closes filename-spoofing / Explorer-warning gaps |
| 2 | `BD-07` | Flag truncated counts honestly (`total_is_exact: false`) and stop no-op `retain()` rescans | S–M | Prevents false-exact results & aggregate starvation |
| 3 | `BD-11` | Split 0-enabled-providers & omitted `?codecs=` into truthful errors | S | Stops sending users chasing phantom outages |
| 4 | `BD-12` | Add Authenticode signing (Windows) and Cosign/SLSA (Docker) | M | Removes SmartScreen Unknown Publisher barrier |
| 5 | `BD-03` | Fix `LIKE '%archives%'` in `policy_rules` migration + repair v22 catalogs | S | Fixes silent drift on API-created partial rules |
| 6 | `BD-01` | Preserve same-target exceptions when saving structural `hide`/`block` rules | S | Prevents silent rule exception loss |
| 7 | `BD-04` | Include `source_observation` rules in `eligible_members` (`read.rs:519-526`) | S | Closes hidden-file leakage inside sets |
| 8 | `BD-10` | Tighten installer gate to `${AtLeastWin11}` matching docs | S | Aligns OS check with installer text & docs |
| 9 | `BD-15`/`BD-16` | Pass `exceptions` to builder count; add `beforeunload` & `touch-action: none` | S | Accurate previews, no lost drafts, touch drag works |
| 10 | **Proto 1** + `BD-06`/`BD-08` | Incremental group rollups, `0.086 ms` jump-to-date, bounded scroll & isolated CLS fix | S–L | Fast summaries & scalable massive-group browsing |

## What Works Well

- **Indexed browse speed:** `~32 ms` page-1 across `100M` posts / `18.5M` files, idle or during crawl, under clean I/O and fsync contention (`slow-io` simulated fsync p50 `1.16 → 4.56 ms`; slow reads not simulated); `0` UI freezes `>200 ms`.
- **Durability & recovery:** `v18`/`v20`/`v21 → v22` upgrades resumed safely with `integrity = ok`; hard kills during download and backup, `subst W: /D` unmount, and 18 MB / 9,386-file Tier B backup/restore all passed with `integrity = ok`.
- **Security & privacy hygiene:** Loopback-only binding, strict auth/CSRF/Origin, fail-closed media worker (`12 ms`), `0` secrets in logs, `0` outbound telemetry, `0` npm vulns, `0` banned AI/copyleft deps (`audit_lockfiles.py`).
- **4-hour soak stability (memory, handles, connections, integrity — Pass; CPU high):** `244.45 min` (`679` browses/searches/thumbs, `47` crawls, `76` download requests → `23` jobs: `21` succeeded, `2` failed, `8 KB` files): flat memory (`WS 226 → 238 MB`), handles (`468 → 482`), TCP (`5–9`), WAL (`512 MB` flat after a `2,816 MB` peak in the first 4 minutes), log (`62.5 KB`), `0` server `ERROR`s, `1` counted health/browse/search error (separately, `340` requests failed with `"the parts do not make up one complete file"` matching ~half of `679` thumbnail checks, not counted by script; `2` download jobs failed on overlapping parts), avg CPU `~88.6%` of one core (cause uninvestigated), post-soak **`PRAGMA quick_check = ok`**.
- **Design & word-list discipline:** `0` `"Discard"` violations across 1,636 strings; exact SQLite↔API count match on `root-small`; `0` overflow at `1440`/`720`/`320 px`; `0` animations under reduced motion; `F-051` multi-rule depth fixed (1,000 rules work).

## Report Index

1. `01-EXECUTIVE-SUMMARY.md` *(this page)* · 2. [`02-RANKED-FINDINGS.md`](02-RANKED-FINDINGS.md) & [`findings.csv`](findings.csv) · 3. [`03-RULES-AUDIT.md`](03-RULES-AUDIT.md) · 4. [`04-TEXT-AUDIT.md`](04-TEXT-AUDIT.md) & [`text-inventory.csv`](text-inventory.csv) · 5. [`05-PERFORMANCE-RELIABILITY.md`](05-PERFORMANCE-RELIABILITY.md) · 6. [`06-MASSIVE-GROUPS.md`](06-MASSIVE-GROUPS.md) · 7. [`07-RELEASE-CHECKLIST.md`](07-RELEASE-CHECKLIST.md) · 8. [`08-UNTESTED-AND-OWNER-CHECKLIST.md`](08-UNTESTED-AND-OWNER-CHECKLIST.md) · 9. [`scripts/`](scripts/README.md) & `raw/`
