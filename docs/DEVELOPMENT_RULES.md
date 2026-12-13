# Development & Orchestration Rules

1. **Contracts First:** Freeze shared IDs, DTOs, `catalog/interface.rs`, and `0001_init.sql` before parallel Phase 1 worktrees start.
2. **No Self-Grading:** Implementation workers NEVER author the independent test simulator (`tests/nntp-sim/`) or independent semantic oracle (`tests/oracle/`) that verifies their code.
3. **Quality Gates:** Every merge to `main` must pass `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `python scripts/validate_traceability.py`, and frontend lint/test when touched.
4. **Independent Review:** Lead runs read-only Codex review on changes touching auth/crypto, SQLite schemas/migrations, filesystem/publication, worker sandbox, NNTP framing, or shared contracts.
5. **Two-Attempt Escalation:** Maximum 2 targeted fix attempts per unchanged failure before escalating/re-planning.
6. **Honest Status Reporting:** Separate `tested_local` from `blocked_external_env` and `deferred_conditional`. Never fabricate passing checks for missing hardware/credentials.
