# schmoozeNET Agent & Development Guide

## Authority & Scope
- **Authoritative Prose Spec:** [USENET_BROWSER_MASTER_PLAN_v21.md](docs/specifications/USENET_BROWSER_MASTER_PLAN_v21.md) (401 unique requirements across 13 families).
- **Traceability Authority:** [registry.yaml](docs/requirements/registry.yaml) and [test_matrix.yaml](docs/acceptance/test_matrix.yaml), validated by `python scripts/validate_traceability.py`.
- **Dev-Time AI Override:** Per explicit user direction, Codex subagents (up to 4 concurrent) and Antigravity are used strictly as **development tools**. The shipped **schmoozeNET** runtime MUST contain **zero** AI/LLM/ML libraries, models, or external AI services (PRD-013, DEP-013).

## Canonical Repository Layout
- `crates/contracts/` — Frozen shared IDs (64-bit decimal-string serialized), wire DTOs, error taxonomy, `semantic_version: 1` `QueryAst`, worker report schema.
- `crates/engine/` — Core modular monolith (`nntp`, `catalog`, `reconstruction`, `query`, `grouping`, `retrieval`, `media`, `downloads`, `jobs`, `policies`, `storage`).
- `crates/media-worker/` — Dedicated OS-sandboxed media decoder binary (`AppContainer` + `JobObject` on Windows; `Landlock` + `seccomp-bpf` + `RLIMIT_*` + `PR_SET_PDEATHSIG` on Linux).
- `crates/server/` — Axum HTTP + SSE + RFC 9110 Range server & unified same-origin auth.
- `crates/desktop/` — Tauri 2 native bootstrap (Win32 pre-WebView root picker, private `WebView2`, detached windows).
- `migrations/` — `0001_init.sql` frozen by Lead at Phase 0 exit; `0002+` owned by `catalog` module owner.
- `frontend/` — Shared React + TypeScript + Vite + Radix + TanStack + Vitest + Playwright + axe-core.
- `tests/{nntp-sim,oracle,fixtures,integration}/` — Independent test infrastructure (never authored by the implementation worker under test).

## Worker Rules
1. Read only your assigned task contract, `docs/contracts/`, and target crate files; never copy prose from the master plan.
2. Never modify frozen contracts (`crates/contracts`, `migrations/0001_init.sql`, `crates/engine/src/catalog/interface.rs`) without Lead escalation.
3. Return a structured JSON report matching `docs/contracts/worker_report.schema.json`.
4. Never weaken tests, assertions, or security/durability settings (`synchronous=FULL`, TLS validation, sandbox confinement) to pass checks.
