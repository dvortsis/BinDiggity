# BinDiggity Agent & Development Guide

## Authority & Scope
- **Authoritative Prose Spec:** [USENET_BROWSER_MASTER_PLAN_v21.md](docs/specifications/USENET_BROWSER_MASTER_PLAN_v21.md) (401 unique requirements across 13 families).
- **Traceability Authority:** [registry.yaml](docs/requirements/registry.yaml) and [test_matrix.yaml](docs/acceptance/test_matrix.yaml), validated by `python scripts/validate_traceability.py`.
- **Plan amendments & current status:** [PLAN_AMENDMENTS_v21.1.md](docs/specifications/PLAN_AMENDMENTS_v21.1.md) records what is implemented, corrections to the plan and the remaining roadmap. The v21 file stays byte-identical because the registry is bound to its SHA-256. The latest audit is in [audit-report/](audit-report/FINAL_AUDIT_REPORT.md).
- **Dev-Time AI Override:** Per explicit user direction, Codex subagents (up to 4 concurrent) and Antigravity are used strictly as **development tools**. The shipped **BinDiggity** runtime MUST contain **zero** AI/LLM/ML libraries, models, or external AI services (PRD-013, DEP-013).

## Canonical Repository Layout
- `crates/contracts/` — Frozen shared IDs (64-bit decimal-string serialized), wire DTOs, error taxonomy, `semantic_version: 1` `QueryAst`, worker report schema.
- `crates/engine/` — Core modular monolith (`nntp`, `catalog`, `reconstruction`, `query`, `grouping`, `retrieval`, `media`, `downloads`, `jobs`, `policies`, `storage`).
- `crates/media-worker/` — Dedicated OS-sandboxed media decoder binary (`AppContainer` + `JobObject` on Windows; `Landlock` + `seccomp-bpf` + `RLIMIT_*` + `PR_SET_PDEATHSIG` on Linux).
- `crates/video-job/` — The FFmpeg jobs and their command-line arguments, shared by the worker (Linux) and the broker (Windows).
- `crates/server/` — Axum HTTP + SSE + RFC 9110 Range server & unified same-origin auth.
- `crates/cold-store/` — RocksDB cold tier with a contained C++ filesystem shim. Linked but **not opened by the shipped runtime** (see [PLAN_AMENDMENTS_v21.1.md](docs/specifications/PLAN_AMENDMENTS_v21.1.md) §2).
- `crates/desktop/` — Start-up shared by two programs: configuration, private-root selection (Win32 folder picker), media-worker broker, self-check. `bindiggity-app` is for a console, Docker and a browser. `BinDiggity.exe` (Windows, `src/shell/`) is the same application with a WebView2 window and a tray icon, built with `wry` and `tao`.
- `migrations/` — `0001_init.sql` frozen by Lead at Phase 0 exit; `0002+` owned by `catalog` module owner.
- `frontend/` — Shared React + TypeScript + Vite, tested with Vitest + jsdom. Radix, TanStack, Playwright and axe-core are named in the plan but are **not** dependencies.
- `tests/{nntp-sim,oracle,fixtures,integration}/` — Independent test infrastructure (never authored by the implementation worker under test).

## Worker Rules
1. Read only your assigned task contract, `docs/contracts/`, and target crate files; never copy prose from the master plan.
2. Never modify frozen contracts (`crates/contracts`, `migrations/0001_init.sql`, `crates/engine/src/catalog/interface.rs`) without Lead escalation.
3. Return a structured JSON report matching `docs/contracts/worker_report.schema.json`.
4. Never weaken tests, assertions, or security/durability settings (`synchronous=FULL`, TLS validation, sandbox confinement) to pass checks.
