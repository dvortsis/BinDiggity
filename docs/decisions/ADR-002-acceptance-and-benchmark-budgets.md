# ADR-002: Acceptance Criteria, Corpus Shapes & Benchmark Budgets

**Status:** Accepted (Phase 0–1 Local Qualification Gates; 1B-scale gates remain `blocked_external_env` until hardware rig is available)  
**Requirements:** `PRD-012`, `ALG-026`, `MRC-038`, `SRL-001`, `SRL-035`, `AID-037`, `QA-001`..`QA-030`

## 1. Reference Measurement Hardware (Local Lab Baseline)
- **Host:** Windows 11 x64 local workstation + Docker Desktop Linux x86-64 container (`Docker 29.9.2`, `rustc 1.99.1`, `node v26.13.1`).
- **Scope Rule:** Local 10k / 100k / 1M runs qualify claims **strictly up to 1M scale**. Billion-article (`1B`) and 7-day NVMe endurance claims remain `blocked_external_env` until dedicated multi-TB hardware is connected.

## 2. Mandatory Hard Runtime & Platform Gates (Phase 0–1)
1. **SQLite Version & Features:** `sqlite3_libversion_number() >= 3051003` (numeric check, never `"3.51.x"` substring), `PRAGMA journal_mode = WAL`, `PRAGMA synchronous = FULL`, `PRAGMA foreign_keys = ON`, `PRAGMA trusted_schema = OFF`, `ENABLE_FTS5`, `ENABLE_DBSTAT_VTAB`.
2. **Media Worker Isolation:** 100% denial of unauthorized filesystem reads (catalog/credentials), network sockets (`TCP`/`UDP`/`DNS`), child process creation (`execve`/`fork`/`CreateProcess`), and immediate reaping on broker hard-kill (`TerminateProcess` before `ResumeThread` and during stall on Windows; `SIGKILL` during spin and sleep on Linux).
3. **Browser Auth Revocation Bound:** Server stops writing authorized bytes within **`<= 64 KiB` / `<= 250 ms`** of session revocation/block commit (measured at server transport write boundary).
4. **Zero Vacuous Release Gates:** Every `mandatory` requirement has `>= 1` active acceptance check in `docs/acceptance/test_matrix.yaml`.

## 3. Synthetic Corpus Profiles & Provisional Numeric Budgets (`PROPOSED_DEFAULT`)
- **Corpus Tiers:** `10k` (PR fast regression & query oracle), `100k` (integration & grouping holdout), `1M` (Phase 1 storage & FTS5 growth characterization — realistic skewed multipart 10–150 parts, 15% crossposts, 5% malformed headers, 10% ungrouped singletons, 5% duplicate/repost variants).
- **Phase 1 Provisional Local Targets (measured with `synchronous=FULL` and security controls ON):**
  - Durable ingestion (local lab 100k–1M): measure and record sustained articles/sec + WAL/FTS5 write amplification (`bytes / net new article`); duplicate-only replay must produce **0** mutated article/evidence rows (`SRL-003`).
  - Indexed browse query (`1M` rows): `p95 < 250 ms` warm, expensive cancellation acknowledgment `p95 < 250 ms`.
  - Cached thumbnail delivery: `p95 <= 100 ms` warm (`MRC-038`).
  - Peak engine RSS during `1M` ingestion + query benchmark: `<= 1 GiB` (bounded queues).
  - Grouping accuracy on synthetic labeled holdout (`QA-004`, `19.3`): pairwise precision `>= 99%`, identifiable recall `>= 95%`, candidate-generation recall `>= 99%`, sequence accuracy `>= 99%`, user-lock preservation `100%`.
