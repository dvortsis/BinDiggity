# Development & Orchestration Rules

1. **Contracts First:** Freeze shared IDs, DTOs, `catalog/interface.rs`, and `0001_init.sql` before parallel Phase 1 worktrees start.
2. **No Self-Grading:** Implementation workers NEVER author the independent test simulator (`tests/nntp-sim/`) or independent semantic oracle (`tests/oracle/`) that verifies their code.
3. **Quality Gates:** Every merge to `main` must pass `cargo fmt --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo build --workspace --bins --locked` followed by `cargo test --workspace --locked` (several suites launch the built binaries), `python scripts/validate_traceability.py`, `python scripts/audit_lockfiles.py`, and the frontend build and tests (`npm run build`, `npm test`). CI runs these on both Windows and Linux; the Linux job is the only one that compiles and tests the Landlock/seccomp sandbox and the `cfg(unix)` storage code.
4. **Independent Review:** Lead runs read-only Codex review on changes touching auth/crypto, SQLite schemas/migrations, filesystem/publication, worker sandbox, NNTP framing, or shared contracts.
5. **Two-Attempt Escalation:** Maximum 2 targeted fix attempts per unchanged failure before escalating/re-planning.
6. **Honest Status Reporting:** Separate `tested_local` from `blocked_external_env` and `deferred_conditional`. Never fabricate passing checks for missing hardware/credentials.
