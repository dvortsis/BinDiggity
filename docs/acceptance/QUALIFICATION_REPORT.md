# Phase 0–6 qualification report

**Release decision pending.** The registry maps 401 unique requirements to 411 acceptance checks. These counts measure traceability coverage. Individual check outcomes and activation conditions belong to the matrix. The last integrated checkpoint is Phase 5. [Requirements registry](../requirements/registry.yaml) · [Acceptance matrix](test_matrix.yaml) · [Integrated checkpoint](../orchestration/checkpoint.md)

The Track 6C validator reported one error. The Windows checkout uses CRLF for the specification, while the registered SHA-256 matches the LF content. All other validator checks cleared. Repeat the byte-for-byte gate on an LF checkout.

## Implementation and evidence by phase

| Phase | Delivered scope and qualification evidence |
|---|---|
| 0 | Frozen wire contracts, schema baseline, traceability registry and acceptance budgets. The validator checks specification identity, requirement coverage and conditional activation. |
| 1 | Vertical slice through the private root, catalog, media sandbox and authenticated server. The platform gates cover worker containment, browser authorization and streaming revocation. |
| 2 | Durable catalog and jobs, provider ingestion, replay and reconstruction. The durable-core integration gate exercises persistence and restart behavior. |
| 3 | Query execution, grouping, set membership and browse workflows. The browsing/grouping integration gate exercises catalog-to-API behavior. |
| 4 | Media retrieval, previews, range delivery and managed downloads. The media/download gate covers publication and policy enforcement. |
| 5 | Saved workflows, NZB exchange, archive inspection, policy controls, storage diagnostics, pruning, backups and resource switches. The integrated checkpoint records 112 passing Windows tests, 111 Linux tests and 15 frontend tests. |
| 6 | Track 6C adds theme contrast, workspace controls and keyboard qualification, dependency source checks and deployment instructions. Scale, fault and deployment results from the integrated build belong in the post-merge record. |

[Server integration gates](../../crates/server/tests) · [Acceptance and benchmark budgets (ADR-002)](../decisions/ADR-002-acceptance-and-benchmark-budgets.md) · [Operator runbook](../DEPLOYMENT.md)

## Security and integrity invariants verified in prior platform gates

| Invariant | Verification boundary |
|---|---|
| SQLite durability and containment | Numeric library version >= 3.51.3, WAL, synchronous=FULL, foreign_keys=ON and trusted_schema=OFF. Catalog and sidecar access remains under the private root. |
| Decoder isolation | Windows uses an AppContainer and Job Object. Linux uses Landlock, seccomp-bpf, resource limits and parent-death signaling. Worker gates exercise prohibited access and broker termination. |
| Authorization and revocation | Session and applicable CSRF checks precede request-body parsing. The revocation budget at the server write boundary is <= 64 KiB and <= 250 ms after a revoke/block commit. |
| Download integrity | NTFS and Unix publication use directory handles and no-clobber operations. Existing destinations survive conflicts. |
| Runtime dependencies | The runtime design ships zero AI/ML dependencies or services. Track 6C checks known banned package identifiers, npm source specs, Cargo package sources and deny.toml policy. The audit passed for 199 Cargo names and 191 npm entries. |

[Platform budgets](../decisions/ADR-002-acceptance-and-benchmark-budgets.md) · [Storage implementation](../../crates/engine/src/storage) · [Lockfile audit](../../scripts/audit_lockfiles.py)

## Accessibility qualification

The local Vitest run passed all six foreground/background checks for each of 15 light and 15 dark themes at 4.5:1 or higher. It also passed checks for the skip target, structural elements, control names in six workspace sections, named modal preview, arrow-key selection, roving focus and tab/panel associations. Two keyboard checks failed. **Home** leaves focus on Archives and **End** leaves focus on Videos. The requested first/last-tab behavior requires a change to the application handler before this gate clears. The suite uses jsdom and covers the specified interactions. A full WCAG conformance finding requires additional browser and assistive-technology evidence. [Accessibility suite](../../frontend/src/a11y.test.tsx)

## Conditional omissions and explicit non-adoption

CFW-025 uses competitor workflows as evaluation scenarios. CFW-026 records scope exclusions. CFW-030 limits release claims to the tested support matrix. The following decisions govern this release. [Requirements registry](../requirements/registry.yaml) · [Shipped release capabilities](test_matrix.yaml)

| Requirement | Feature | Decision and gate |
|---|---|---|
| QA-019 / SEC-019 | Heuristic spam classifier | Omitted. `spam_classifier_shipped: false`. |
| MRC-025 | QSV hardware transcode | Deferred. `hw_accel_shipped: false`. |
| CFW-006 | PAR2 repair | Deferred. `par2_repair_shipped: false`. |
| CFW-018 | Watched NZB inbox | Deferred. `watched_inbox_shipped: false`. |
| CFW-020 | ZIP batch export | Deferred. `zip_export_shipped: false`. |
| CFW-026 | Remote global indexing/search and hosted previews | Excluded. Search and media handling stay local. |
| CFW-026 | Arbitrary plugins/scripts and unattended extraction/execution | Excluded. Archive support is bounded inspection. |
| CFW-026 | Subscription gating and built-in posting/cancellation | Excluded from the product. |

## External-environment qualification boundaries

| Gate | Status and evidence required |
|---|---|
| 10k / 100k local budgets | ADR-002 assigns 10k to regression/oracle checks and 100k to integration/grouping holdout. The repository contains a 10k catalog checkpoint and storage telemetry test. Attach measured Phase 6 local results, corpus sizes and hardware before claiming the 100k budgets passed. |
| 1M characterization | ADR-002 defines provisional latency, memory and write-amplification measurements for this tier. Report separately when measured. |
| 1B-article scale | `blocked_external_env`. Requires a dedicated multi-TB rig and full-size corpus. |
| 7-day NVMe SMART endurance soak | `blocked_external_env`. Requires dedicated multi-TB NVMe hardware, a sustained workload and before/after SMART counters over the full seven days. |

[ADR-002](../decisions/ADR-002-acceptance-and-benchmark-budgets.md) · [Local catalog tests](../../crates/engine/src/catalog/tests.rs)

## Verified Phase 6 Run Counts

Pending final post-merge gate run
