# BinDiggity Daily-Use Audit Report (2026-12-26)

Empirical single-user daily-use audit of `main` (`d87f8ed`) on a synthetic **100,000,000-post / 34.50 GB** catalog with dual-provider TLS NNTP simulation and calibrated slow-drive I/O contention. Zero application code was modified.

## Deliverables

1. **[EXECUTIVE_SUMMARY.md](EXECUTIVE_SUMMARY.md)** — Concise one-page dependability verdict at 100M–166M scale, the 5 fixes that matter most, and what already works well.
2. **[RANKED_FINDINGS.md](RANKED_FINDINGS.md)** — **17 consolidated reproduced/measured findings** sorted strictly descending by `(Frequency × Pain) / Effort` with explicit rating anchors, exact `file:line`, smallest fix, and regression test; separate **Suspicions** list; and **UX & Product Assessment** (clicks/confusion, 5 ideas, what to remove/simplify).
3. **[JOURNEY_BENCHMARKS.md](JOURNEY_BENCHMARKS.md)** — Journeys 1–8 against the owner's targets with an explicit coverage legend (paired vs single-condition vs fault vs small-catalog), writer-lock stall log, and sampled memory/catalog/WAL/`logs/` growth.
4. **[harness/](harness/README.md)** — Repeatable scripts (`seeder/`, `nntp_sim.py`, `slow_io.py`, `drive_journeys.mjs`, `deep_probes_100m.mjs`, `fault_and_upgrade.ps1`, `run_audit.ps1`).
5. **[TEST_LIMITATIONS.md](TEST_LIMITATIONS.md)** — Exact tested scale vs production scale, what could not be tested or verified (and why), and clearly labeled estimates.

## Raw Evidence

- [results/seeder-100m.json](results/seeder-100m.json)
- [results/slow-io-calibration.json](results/slow-io-calibration.json)
- [results/journeys-1-6-100m.json](results/journeys-1-6-100m.json)
- [results/deep-probes-100m.json](results/deep-probes-100m.json)
- [results/journeys-7-8.json](results/journeys-7-8.json)
- [results/empirical-summary.md](results/empirical-summary.md)
