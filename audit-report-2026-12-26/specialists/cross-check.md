# Phase 3 Synthesis, Phase 4 Cross-Check & Phase 5 Deep-Dive Provenance (Baseline `3e36ea4`)

Full specialist outputs from the original Waves 1-5 remain locally in scratch outside the repository. Full Claude Code deep-dive reports are archived under `specialists/deep-dive-{A,B,C,D}.md`. This file records both the original Codex cross-check outcomes (Codex profile `dvortsis`, one authorized switch to a single authorized secondary Codex profile for Phase 3-4, restored to `dvortsis` for Phase 5 Area 58) and the subsequent Claude Code Opus 5.6 deep-dive blind-spot passes and Disproof Gate cross-checks.

## Specialist Sessions — Waves 1-5 (Codex, read-only, `--effort high`)
- Specialist A: `01a2b161-464d-7c40-9dbf-2a9062088fd7` (Wave 1, Area 43, A->B cross-check, Area 58)
- Specialist B: `01a2b161-464d-7a10-b752-c494b4353d70` (Wave 1, Area 42, B->C cross-check)
- Specialist C: `01a2b161-464d-7a93-926e-1075f53949e6` (Wave 1, C->D cross-check)
- Specialist D: `01a2b161-464d-7570-9bfb-948089bc91a5` (Wave 1, Area 44 independent review)

## Phase 4 Outcomes (Codex)
- **A -> B:** 6 confirmed (`F-002`, `F-003`, `F-006`, `F-007`, `F-009` strengthened with +4 GiB `rust-par2` inversion matrix, `F-023`), 2 narrowed (`F-004` task-isolated panics, `F-005` outer request cap); Area 42 narrowed (ADR-003 retained with 4 conditions); `legacy.rs` confirmed active.
- **B -> C:** 6 confirmed (`F-001`, `F-015`, `F-010`, `F-028`, `F-026`, `F-025`), 4 narrowed (`F-008` 24 GiB theoretical, `F-011`, `F-027`, `F-029`); lock-order assurance narrowed.
- **C -> D:** 6 confirmed (`F-016`, `F-017`, `F-038`, `F-039`, `F-042`, `F-043`), 4 narrowed (`F-040`, `F-041` 30s vs 20s, `F-044`, `F-045` path vs credential SEC-009); Linux Landlock+seccomp, Windows AppContainer+JobObject, and Host/Origin/CSRF assurances confirmed.
- **D (Area 44):** Confirmed `not_ready`, 0 P0 / 17 P1; promoted `F-045` from P3/planned to P2/before_release (Wave 1-5 totals: 0 P0, 17 P1, 28 P2, 4 P3 = 49); recommended splitting early fail-closed release gate (`WP-005`) from final release authorization (`WP-012`).
- **Parent -> A:** Directly verified `A-F-001` (`CategoryDialogs.tsx:114` + `api.rs:2826-2834`), `A-F-002` (`read.rs:475-504`), `A-F-003` (`group_removal.rs:105-160`), `A-F-004` (`ThreadedBrowseView.tsx:260-315`), `A-F-005` (`liveRefresh.ts:1-70`), `A-F-006` (`api.rs:3105-3155`, `nzb/mod.rs:1215-1278`), `A-F-007` (`duplicates.rs:195-250`), and `A-F-010` (`SavedViewsPanel.tsx:45-85`). All confirmed.

## Phase 5 Deep-Dive Blind-Spot Sessions (Claude Code `claude-opus-5-6`, read-only, `--effort high`)
Handed off from Codex to Claude Code after user direction ("Finish remaining work with Claude Code") following `dvortsis` usage exhaustion during the Codex deep-dive attempt.
- Deep-Dive A: `9eaee721-6dec-4cf3-8187-593d2bbb6b09` (10 raw findings: `A-F-013`..`A-F-022`; `A-F-021` merged into `F-058`)
- Deep-Dive B: `add255d4-4589-4276-b1f4-91b619221240` (11 raw findings: `B-F-017`..`B-F-027`; resumed once after transient `provider_error`)
- Deep-Dive C: `c0165e9a-2caa-47f8-bd84-0f346065afa1` (9 raw findings: `C-F-016`..`C-F-024`)
- Deep-Dive D: `cec462a3-77f0-42e6-b7a7-260ee89e48de` (7 raw findings: `D-F-015`..`D-F-021`; exhaustive HTTP route audit)

## Phase 5 Deep-Dive Disproof Gate Cross-Checks (Claude Code `claude-opus-5-6`)
- **A -> B (`dd-check-A-on-B`, 6 checked, 0 withdrawn):**
  - `B-F-017` (`F-050`): **severity_adjusted P1 -> P2** (loop real, ~60B enough, but `off_runtime` runs `inspect_archive` on blocking pool, not async Tokio worker; `auto_extract` off by default; `fix_now` retained).
  - `B-F-018` (`F-051`): **confirmed P2** (SQLite correlated subquery depth counted twice, ~2N+20 vs 1,000).
  - `B-F-019` (`F-052`): **severity_adjusted P2 -> P3** (unreachable plaintext rows + single-part rejoin link loss; `execute_prune` keeps triggers on).
  - `B-F-020` (`F-053`): **confirmed P2**.
  - `B-F-021` (`F-054`): **confirmed P2** (rebuild only on corruption, not full disk).
  - `B-F-022` (`F-055`): **narrowed P2** (FTS rebuild runs when `deleted_files > 0`, ignoring small deletion count; stalls writers, not async server).
- **B -> C (`dd-check-B-on-C`, 5 checked, 0 withdrawn; retried once after transient `provider_error`):**
  - `C-F-016` (`F-061`): **confirmed P2** (also category/selection deletion; stalls running downloads).
  - `C-F-017` (`F-062`): **severity_adjusted P2 -> P3** (can pause/cancel/provider-refresh/offline-requeue; download slots unaffected; blocks daily maintenance and auto full backups).
  - `C-F-018` (`F-063`): **severity_adjusted P2 -> P3** (startup reconciles `publishing` intents; fails closed, overwrites nothing).
  - `C-F-019` (`F-064`): **confirmed P3** (trigger >600s without renewal + claim before commit).
  - `C-F-020` (`F-065`): **narrowed P3** (early returns at `staged.rs:571-578,585` keep record; `?` at `:611` can hide original error).
- **C -> D (`dd-check-C-on-D`, 4 checked, 0 withdrawn):**
  - `D-F-015` (`F-070`): **confirmed P2** (13 older JSON routes; Caddy unbuffered, Unraid exposes port, nginx buffers by default).
  - `D-F-016` (`F-071`): **confirmed P3** (returns title/type/origin/count/position, no filenames).
  - `D-F-017` (`F-072`): **narrowed P3** (same-UID DoS including container PID 1 and native Linux user processes; not a sandbox escape).
  - `D-F-019` (`F-074`): **narrowed P3** (browser mode incl. native Linux default; excludes Windows WebView2 window; hostile local listener precondition).
- **D -> A (`dd-check-D-on-A`, 4 checked, 0 withdrawn):**
  - `A-F-013` (`F-077`): **severity_adjusted P2 -> P3** (bytes intact, catalog keeps name, presets avoid it).
  - `A-F-014` (`F-078`): **narrowed P2** (`logical_file` works on all rules; `membership` works on `real_set` in policy evaluation but not in browse).
  - `A-F-015` (`F-079`): **narrowed + severity_adjusted P3 -> P4** (`resync_required` dropped; connected sessions receive `revoked` within 15s; no server auth bypass).
  - `A-F-021` (merged with `B-F-025` -> `F-058`): **confirmed** (API/restored backup only; `protect` rules prevent pruning).
- **Parent direct source checks:** Verified cited lines for `archives/mod.rs:305-380`, `api.rs:3220-3260,3580-3610`, `automation.rs:150-210`, `query/mod.rs:375-410`, `group_removal.rs:190-255`, `maintenance.rs:245-265`, `api.rs:250-310`, `hand_made_sets.rs:305-350`, `linux.rs:215-245`, `worker.rs:85-140,900-925`, `policies/mod.rs:180-210,525-565`, `downloads/mod.rs:110-135`, `repository.rs:2175-2200`, `staged.rs:585-615`.

## 3-Round Codex Collaborative Report Review (`0cbb85d`, code baseline `3e36ea4`)
- **Orchestrator / Partner:** Parent (Gemini Neon High) + Codex (`dvortsis`, `--mode readonly --effort high`, session `01a2b40c-f164-7af0-94c8-840078de7002`). Zero application edits; no secondary profile used or referenced.
- **Round 1 (Independent review):** Found missed mandatory `CFW-012` defect (`F-086`/`E-091`), understated PAR2 solver allocation (~8 GiB simultaneous matrices + separate `MIN_STRIPE` floor, `F-009`), `ci.yml` equivalent-tree skip & `validate_traceability.py` gaps (`F-017`), `F-041`/`F-067` shutdown conflict, `F-057`/`F-083` watch inconsistency, `E-009`/`E-042`/`E-061` citation errors, `F-012` `CategoryDialogs.tsx:116` defaulted `bool`, `F-039` Compose secret file vs Unraid env, `WP-005A/B` drift, `WP-011` `PRD-012` omission, and stale pre-addendum totals/headings.
- **Round 2 (Cross-critique & alignment):** Verified `F-067`/`F-041` reversal (preventing a dependency cycle), promoted `F-067`, `F-073`, `F-074`, `F-083`, `F-084` to `before_release` (`86` findings: `70` mandatory / `16` planned), reopened `SEC-007` and `DEP-005` (`10` mandatory `met` reopened → adjusted `22/71/303`), refined `F-049` (`E5`) and `F-075` (`E2` + `E-092`), caught `Cargo.lock` `431` records / `407` names (`R2-01`), stale `SEC-001` WebView handover note (`R2-02`), `--extra` native license-approval gap (`R2-03`), and expanded `CFW-012` scope (`R2-04`); replaced all 41 83-char capped `E-007`–`E-049` headings.
- **Round 3 (Final stress test — `FIX_FIRST`):** Verified 86/70/16/92/58/13 counts and valid roadmap graph; caught `CFW-013` evidence filename (`accounts-watches-and-presets.yaml:38-46`), `action.yml:12-37` line bound, `E-022`/`E-079` `Source:` fields, `E-090` wording, `E-091` `maintenance.rs:944-969` test summary, `F-008` import/preview vs export scope, contradictory `411`-check execution wording, single controlling publication-authorization rule (`WP-005` consuming `WP-012` candidate/digest-bound approval), acceptance tightenings (`F-017`, `F-041`, `F-044`, `F-049`, `F-070`, `F-074`, `F-086`, `WP-006`, `WP-012`, `WP-013`), 5 stale `id-mapping.md` titles, and minor `FINAL_AUDIT_REPORT.md` polish.
- **Post-Round-3 adjustments:** All Round 3 `FIX_FIRST` items applied directly and re-verified via trusted `validate_report.py --scope full`, `check_report.py`, and `SCAN_CLEAN`. Note: Codex did not execute a fourth turn after these surgical edits (disclosed explicitly in final summary).
