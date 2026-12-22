# Remediation roadmap

Dependency ordered. Finding details and acceptance criteria are in `FINDINGS.csv`. The same roadmap is mirrored in `docs/specifications/PLAN_AMENDMENTS_v21.1.md` and `docs/orchestration/project_state.json`.

**Status after the first delivery:** R2 (except the shutdown test) and R3.4 are done. R6 is done except the licence, the image namespace and release signing. See section 13 of the final report.

| Package | Content | Findings | Prerequisite | Effort | Gate |
|---|---|---|---|---|---|
| R0 | Done in this change: recovery, logging, auth limits, retrieval hardening, config, CI, docs, UI fixes | F-009, F-010, F-014, F-016, F-017, F-018, F-022, F-023, F-024, F-025 | none | done | CI green on the pull request |
| R1 | Owner decisions: ADR-003 hybrid store; disposition of unimplemented requirements; licence; automation defaults; image namespace | F-003, F-012, F-020, F-008, F-021 | none | XS each | **Owner approval** |
| R2 | Tests owed for R0: throttling, session expiry, backoff, predicate normalisation, shutdown requeue | F-014, F-016, F-017, F-024 | R0 | S | tests in CI |
| R3.1 | Subject parser: [n/m] is a file index | F-006 | none | S | oracle parity |
| R3.2 | Keyset browse cursors | F-004 | none | M | contract change approved |
| R3.3 | Lenient overview parsing | F-013 | none | S | simulator case |
| R3.4 | Tier B restore command and test | F-015 | none | M | restore round-trip in CI |
| R4 | Streamed retrieval; remove the 128 MiB ceiling | F-001 | none | L | 2 GiB file under 256 MiB RSS |
| R5 | Blocking-pool handlers, concurrent runner, real resource limits, single population evaluation | F-007, F-008, F-005 | R1 (ADR-003) | L | browse budget met during crawl |
| R6 | Release readiness: Rust advisories in CI, digest pins, SBOM and notices, image namespace, Linux vault encryption, Argon2 floor, dev tool upgrades | F-019, F-020, F-021, F-011, F-032, F-026 | R1 (licence) | M | release checklist |
| R7 | Evidence back-fill and validator release mode; protocol gaps; dead code; storage hygiene; browser accessibility run | F-002, F-027, F-028, F-029 | R1 (F-012) | L | every mandatory requirement evidenced or dispositioned |

Accepted without work: F-030 (macOS not supported, documented), F-031 (history).

Suggested first three steps: take the R1 decisions, land R2 and R3.1, then start R4.
