# Evidence index

Baseline revision `1744f77`. Environment: Linux container, Rust 1.99.1, Node 22, 2026-12-22. Raw logs were scratch files and are not kept in the repository; commands reproduce them. No secrets recorded.

| ID | Class | Source or command | Result | Limits |
|---|---|---|---|---|
| E-001 | E1 | `git log`, `git status` at baseline | clean tree at `1744f77`; one 33k-line commit | |
| E-002 | E2 | `cargo fmt --all -- --check` | pass at baseline and final | |
| E-003 | E2 | `cargo test --workspace --locked --no-fail-fast` | baseline 11 failures (missing binaries); final 1 failure (IPv6) | Linux only |
| E-004 | E2 | `cargo clippy --workspace --all-targets --locked -- -D warnings` | baseline fail (2), final pass | Linux only |
| E-005 | E2 | `npm ci`, `npm run build`, `npm test`, `npm audit`, `npm audit --omit=dev` | build pass, 158/158, 5 dev advisories, 0 production | |
| E-006 | E2 | `python3 scripts/validate_traceability.py`, `scripts/audit_lockfiles.py` | valid; pass | validator is structural |
| E-010 | E3 | `crates/engine/src/retrieval/mod.rs`, `crates/server/src/media.rs` | in-memory assembly, 128 MiB cap | |
| E-011 | E3 | `crates/desktop/src/main.rs` | cold root validated then discarded | |
| E-012 | E3 | `crates/engine/src/query/*`, `crates/server/src/api.rs` | revision-bound cursor; repeated population evaluation | |
| E-013 | E3 | `crates/engine/src/jobs/crawl.rs:87-131`, `crates/engine/src/nntp` | subject and overview parsing | B-08, B-09 inferred (E4) |
| E-014 | E3 | `crates/server/src/api.rs`, `worker.rs` | sync SQLite in handlers; serial runner | |
| E-015 | E3 | settings handlers and `SettingsView.tsx` | switches stored, not consumed | |
| E-016 | E3 | `crates/engine/src/storage/intents.rs` and call-site search | no production caller at baseline | rechecked by parent |
| E-017 | E3 | workspace search for a tracing subscriber | none at baseline | |
| E-018 | E3 | credential vault source, `docs/SECURITY_MODEL.md` | plaintext on Linux | |
| E-019 | E3 | `crates/server/src/auth.rs` | no throttle or expiry at baseline | |
| E-020 | E1 | `docs/requirements/registry.yaml`, matrix | 411 checks, 396 pending, no evidence paths | |
| E-021 | E2 | `cargo test -p bindiggity-engine --lib` | 184/184 including new decode-cap test | |
| E-022 | E1 | existing benchmark records in `docs/acceptance` | 1M browse p95 737 ms vs 250 ms | not rerun |
| E-023 | E3 | backup code and docs | Tier B restore manual | |
| E-024 | E3 | `.github/workflows/ci.yml`, Dockerfiles, `packaging/unraid` | supply-chain items | |
| E-025 | E3 | `crates/desktop/src/main.rs`, compose files, `docs/DEPLOYMENT.md` | configuration traps | |
| E-026 | E1 | docs tree at baseline | stale names, no README | |
| E-027 | E2 | oracle parity tests after trial engine fold | 3 failures, change reverted | |
| E-028 | E3 | `crates/server` Range and SSE handlers | RFC 9110 and keep-alive notes | |
| E-029 | E3 | repository inspection (dead code, assets, platform gates) | see F-028 to F-030 | macOS inferred |
| E-030 | E2 | final check run (section 10 of the report) | as tabled | |
| E-031 | E2 | real `bindiggity-app` run in loopback mode with 240 synthetic files | reconciliation and listening lines logged; health 200 | synthetic data, no provider |
| E-040 | E2 | Playwright sweep, Modern light, 1440x900, about 100 screenshots | defects in F-025 | screenshots not kept |
| E-041 | E2 | Playwright sweeps: dark, four other skins, 820 px, 390 px | no overflow or missing control | 10 to 13 key screens per variant |
| E-050 | E3 | `specialists/specialist-A.md` | 11 items | static |
| E-051 | E3 | `specialists/specialist-B.md` | 14 items | static |
| E-052 | E3 | `specialists/specialist-C.md` | 21 items | static |
| E-053 | E3 | `specialists/specialist-D.md` | 16 items | static |

## Specialist item to final finding

| Final | Specialist items |
|---|---|
| F-001 | B-02, C-03, C-05 |
| F-002 | A-01 |
| F-003 | A-03, B-06, C-12, C-13 |
| F-004 | B-01 |
| F-005 | B-05 |
| F-006 | A-04 |
| F-007 | B-07, C-09, A-06 |
| F-008 | A-06, C-06 |
| F-009 | C-01 |
| F-010 | C-02, D-11 |
| F-011 | D-03 |
| F-012 | A-02 |
| F-013 | B-08 |
| F-014 | D-01, D-02 |
| F-015 | C-14 |
| F-016 | B-03, B-04, C-04, C-07, C-20 |
| F-017 | C-08 |
| F-018 | C-10, C-21, D-04 |
| F-019 | D-05 |
| F-020 | D-07 |
| F-021 | D-08 |
| F-022 | D-09, D-10, B-13 |
| F-023 | A-07, A-08, B-10, D-12, D-13 |
| F-024 | A-05 |
| F-025 | A-09, A-11, visual |
| F-026 | D-06 |
| F-027 | A-10, B-09, C-16, C-17 |
| F-028 | B-11, B-12, C-15, D-15 |
| F-029 | B-14, C-18, D-16 |
| F-030 | D-14 |
| F-031 | C-19 |
| F-032 | D-15 |
