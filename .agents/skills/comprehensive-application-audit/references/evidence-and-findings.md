# Evidence and findings

Match coverage exactly to the declared scope (full 01–58 or focused selection). Every primary finding area must be selected. Related IDs may reference other catalog areas without adding coverage rows. Escalate material out-of-scope risks.

## Evidence and verification standard

### 5.1 Evidence classes

| Class | Meaning |
|---|---|
| E1: Reproduced | Directly observed behavior from a safe reproducible test, benchmark or execution at the recorded baseline |
| E2: Verified static | Direct source/configuration/contract inspection with a clear, traceable reasoning chain |
| E3: Documented | Supported by project documentation or an authoritative external standard, but actual behavior not verified |
| E4: Inferred | Reasonable hypothesis from incomplete evidence; explicitly state assumptions and validation needed |
| E5: Unavailable | Required evidence or environment cannot be accessed; no substantive verification claim |

Evidence class is not severity. A potential critical security issue supported only by inference remains potentially critical, but must be labeled unverified and investigated safely. Do not report a vulnerability as confirmed without adequate evidence.

Record repository-relative file paths, symbols and line ranges where available, revision, requirement IDs, test commands and results, source URLs/versions for external guidance, and relevant environment details. Prefer small redacted excerpts over full sensitive files. Use stable evidence IDs (`E-001`, etc.) to link findings to supporting observations.

### Observation and claim qualification

Assign one class per indexed observation. Classify each finding's principal claim separately. Link the precise observation that supports an E1, E2 or E3 claim at that class. An E1 timeout supports a reproduced symptom. A proposed locking cause may still be E4. A specification can establish the expectation at E3 while runtime enforcement remains unknown. E5 alone cannot establish a defect. Record which obligation each observation addresses. Never upgrade a claim by taking the strongest class anywhere in its links.

For UI journeys and representative checks, keep claims proportional to what was actually exercised: direct route/handler inspection supports `E2` for structure only; manually estimated interaction counts or static walkthrough notes are qualified estimates (at most `E4` for actual interaction counts, never `E1`); partial runtime checks support `E1` strictly for observed steps and outcomes; and representative sweeps (e.g., sampled secondary themes) must record the tested population, sample rationale, observed combinations, and untested material combinations. A risk-based representative sweep can satisfy a genuinely representative obligation without automatic downgrade to `partial`, whereas an exhaustive gate requires exhaustive evidence or an explicit gap.

### Disproof gate

Challenge every P0/P1 finding, major recommendation, consequential positive assurance (including high-consequence `reviewed_clear` and `ready`) and material `not_applicable` exclusion. Record the obligation and authoritative expectation, paths and environments examined, supporting evidence, strongest plausible counterexample, existing mitigations, contrary evidence, unexamined boundaries, reviewer and outcome. Separate observed symptom, inferred mechanism, preconditions and impact. Check alternate entry points and exceptions before declaring a control universal or absent.

For example, an isolated stub intentionally deferred beyond this milestone is planned work. Trace whether it can actually ship or affect current data before assigning severity. Narrow or withdraw unsupported claims, disclose unresolved checks and escalate material uncertainty. Reconcile all obligations before either fully reviewed disposition or a ready verdict.

Common false-positive counterchecks:
- **Contrast & occlusion:** Confirm a flagged node is genuinely active and visible (not dimmed behind an open modal/scrim), establish the rendered composited background over gradients/transparency/blur, and inspect the underlying page separately in its active state.
- **Shell polarity:** Compare persistent chrome against the approved appearance contract (accounting for intentional inversions); a passing contrast ratio alone cannot establish mode-polarity coherence.
- **Progress & stalls:** Establish an authoritative stall state or meaningful elapsed observation window; a single zero-delta sample supports only that observation.
- **Error-layer attribution & disclosure:** Verify the actual failing layer before blaming a remote service or network (distinguishing local storage, decoding/parsing, transport, authorization, and service failures), and confirm collapsed technical disclosures redact secrets and sensitive values.

### 5.2 Test and performance rules

- Record a safe reproducible command with placeholders for secrets, working directory, baseline revision, tool and dependency versions, synthetic fixture or seed, environment, date, exit status and sanitized output locator. Include setup, isolation, side effects and cleanup requirements. Describe sensitive or unsafe steps without publishing payloads, credentials, private URLs or personal data. Mark omissions and their effect on reproducibility.
- Distinguish a test that passed, failed, skipped, was not run, or was blocked. A passing build is not proof of all functionality, and a passing test suite is not proof of security or full coverage.
- For performance claims, document workload, dataset distribution and size, hardware, cache state, concurrency, durability/security configuration, warmup and repetitions. Compare equivalent conditions and report relevant latency percentiles, throughput and resource usage. For interactive responsiveness, compare idle against representative concurrent background load, separate initial visible acknowledgement from operation completion, and exercise relevant rapid repeated activations. Avoid claims of superiority based solely on library documentation or popularity.
- For reliability, distinguish process termination from operating-system crash and power loss. Do not extrapolate one test to a stronger guarantee. Use isolated fault injection only when authorized.
- For security, prefer safe static analysis and bounded local verification. Do not disclose exploit payloads or secrets in a general report; describe risk and remediation with sufficient evidence.
- For accessibility and usability, combine applicable automated checks with task-based and keyboard/assistive-technology checks where feasible. Check desktop OS display scaling separately from browser zoom and verify composited contrast over translucent or gradient surfaces. Automated tests alone do not establish conformance.
- For dependencies, distinguish documented capability, actual integration feasibility, license compatibility, maintenance evidence and measured performance. Recommend additions/replacements only if benefits justify cost and risks.

## Canonical enum table

Use these case-sensitive tokens with the [reporting schema](reporting.md). Coverage evidence classes are derived from observations. Findings use one principal class.

| Dimension | Values |
|---|---|
| Owner | `Parent A B C D` |
| Applicability | `applicable not_applicable unknown` |
| Maturity | `verified_implemented implemented_unverified partial planned blocked deferred retired unknown mixed not_applicable` |
| Area disposition | `reviewed_clear reviewed_findings partial blocked not_applicable` |
| Evidence class | `E1 E2 E3 E4 E5` |
| Severity | `P0 P1 P2 P3 P4` |
| Confidence | `high medium low` |
| Effort | `XS S M L XL unknown` |
| Finding disposition | `fix_now before_dependency before_release planned defer accept_risk decision_required` |
| Finding type | `defect design_risk security_privacy_risk unexpected_gap temporary_implementation validation_gap blocker optimization optional_enhancement` |

## 6. Finding classification

### 6.1 Finding type (independent of severity)

| Type | Definition |
|---|---|
| Defect | Implemented behavior contradicts an approved requirement or necessary invariant |
| Design risk | Architectural/design weakness likely to cause material harm or rework |
| Security/privacy risk | Potential or confirmed weakness in protection or data handling |
| Unexpected gap | Required capability absent or incomplete when it should already exist |
| Temporary implementation | Mock, stub, bypass, workaround or provisional choice requiring explicit retirement criteria |
| Validation gap | Claim or requirement lacks sufficient test/inspection evidence |
| Blocker | Issue preventing meaningful verification or dependent development |
| Optimization | Evidence-supported improvement to resource use, performance or simplicity |
| Optional enhancement | New value not required for approved scope; backlog only |

Keep ordinary planned work in the roadmap and positive assurances in coverage and the report. Neither is a finding type.

### 6.2 Severity

| Severity | Definition | Disposition |
|---|---|---|
| Critical (P0) | Credible catastrophic harm: serious security exposure, irreversible data loss, fundamental architecture failure, or equivalent safety/legal impact | Stop affected unsafe work; blocks affected release; urgent verification/remediation |
| High (P1) | Significant functional, security, reliability, performance or usability failure; major foundational blocker or likely costly rework | Resolve before dependent work or affected release, as applicable |
| Medium (P2) | Material but bounded weakness or manageable risk | Prioritize according to user impact, dependency order and effort |
| Low (P3) | Minor deficiency or refinement with limited impact | Address when justified |
| Optional (P4) | No established deficiency; potential enhancement | Proposal backlog; not a release gate |

Rate actual impact, likelihood/exposure and affected scope. Do not assign P0/P1 merely because a feature is planned or a best-practice checklist item is absent. A planned foundational task may still be a dependency blocker without being a defect. Confidence (high/medium/low) is independent of severity. Effort (XS/S/M/L/XL/unknown) is a relative estimate, not a time promise. Explain each rating for material findings.

### 6.3 Audit-area disposition

Every selected audit ID receives one of the following, subject to the reconciliation gates in [reporting.md](reporting.md).

- **Reviewed, no material findings**: applicable scope examined with sufficient evidence for stated conclusions; not a certification.
- **Reviewed, findings recorded**: applicable scope examined and material findings linked.
- **Partially reviewed**: some evidence inspected; identify uncovered scope and why.
- **Blocked / not verified**: cannot substantiate a conclusion; identify exact prerequisite.
- **Not applicable**: justify using actual project scope/architecture, not lack of time or access.

Track implementation maturity separately. An area can be reviewed at design level while its runtime behavior remains unverified. Record this explicitly. Do not equate a report with completed remediation.

## 7. Scope and rework safeguards

- Do not treat intentionally unfinished features as unexpected defects. Check approved milestone expectations, dependencies and user-visible behavior.
- Do not polish or refactor components already approved for replacement; record only material risks that affect current or dependent work.
- Do not prescribe broad rewrites without comparative evidence, a migration plan, acceptance criteria and explicit approval.
- Do not propose a custom replacement for a proven library unless integration, license, security or performance constraints justify it. Equally, do not introduce a dependency when existing code or a standard library is sufficient.
- Do not optimize hypothetical bottlenecks as though measured. Use representative workload evidence or mark the recommendation as an experiment.
- Do not remove features based solely on suspected low use. For production, assess authorized usage evidence, commitments and compatibility; for unfinished work, assess approved scope and user value.
- Do not silently change scope, acceptance criteria, release gates or authoritative requirements. Label changes as proposals with decision owners.
- Do not run independent subagents on the same exhaustive review without a defined cross-check objective. Share relevant evidence and avoid duplicated test runs.
- Do not produce generic findings that could apply to any codebase without showing the actual project condition. Mark general opportunities as optional or validation questions.
- No arbitrary target for number of findings, code changes, test count or review rounds. Stop when objective coverage and evidence criteria are met.

## 8. Required specialist deliverable schema

Use separate monotonic, never-reused counters per specialist for observations and findings, starting at `A-E-001` and `A-F-001` for A, likewise for B–D. Resume counters across waves and reserve issued IDs even after withdrawal. Preserve original author, session and baseline on transfer. Successors use their own counters. Only Parent assigns final IDs and keeps the mapping in redacted provenance notes. Never put temporary IDs in authoritative relationships.

For each specialist report include baseline, execution mode, assigned IDs, scope inspected, exclusions, commands/tests, summary, per-area coverage rows, findings, positive assurances, cross-domain dependencies, blockers and evidence references. Each finding must use this template:

```markdown
### [Temporary specialist ID]: [Specific finding title]
- Primary audit ID / related IDs:
- Type / severity / confidence / evidence class:
- Affected requirements, components, platforms and implementation maturity:
- Observed condition:
- Expected condition and source of expectation:
- Evidence references and reproduction steps (if applicable):
- Impact, likelihood/exposure and preconditions:
- Root cause or suspected cause (label uncertainty):
- Simplest recommended remedy:
- Alternatives and tradeoffs (when consequential):
- Dependencies, migration/compatibility risks, relative effort:
- Acceptance criteria and verification procedure:
- Recommended disposition (fix now, before dependency, before release, planned, defer, accept risk, or decision required):
- Counterexample, mitigations, reviewer and disproof outcome:
- Limitations / open questions:
```

The parent assigns final stable IDs (`F-001`, etc.) after deduplication and retains mappings to specialist IDs. Use concise references; do not duplicate the same evidence in multiple sections unnecessarily.
