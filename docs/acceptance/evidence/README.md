# Requirement evidence

Each `*.yaml` file here links requirements from `docs/requirements/registry.yaml` to the tests that prove them. `scripts/validate_traceability.py` runs in CI and fails if a linked test or file no longer exists, so evidence cannot go stale silently. Use one file per area; a requirement may appear in only one file.

```yaml
area: security-and-dependencies
entries:
- id: SEC-006            # requirement ID
  status: met            # met, or partial with a gap
  tests:                 # Rust: path::test_fn   Frontend: path::exact test title
  - crates/server/tests/phase1_vertical_gate.rs::phase1_vertical_slice_end_to_end_gate
- id: SEC-022
  status: partial
  tests: [...]
  files: [...]           # optional: configuration or CI that enforces it
  gap: What is still missing, in one sentence.
```

- `met` means that the linked tests exercise the whole requirement as section numbers in the registry describe it. If any part is untested or unbuilt, use `partial`.
- A requirement with no entry has no evidence.
- `python3 scripts/validate_traceability.py --coverage` lists what is met, partial and missing by family. `--release` fails unless every mandatory requirement is met.
