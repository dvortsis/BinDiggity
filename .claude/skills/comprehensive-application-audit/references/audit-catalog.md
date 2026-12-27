# Audit catalog (58 areas)

Use the declared scope. Full selects 01–58. Focused selects exactly the agreed subset. Record one coverage row per selected ID, including justified exclusions. A finding's primary ID must be selected. Related catalog IDs may lie outside scope without adding rows. Escalate consequential risks outside scope and seek a scope decision. Apply each prompt proportionately to actual maturity, risk and available evidence.

## Conditional prompts within selected areas

Apply a prompt only when the feature or boundary exists or is planned within scope. These prompts add no IDs. For unavailable checks, record what remains unknown.

| Trigger | Relevant IDs | What to trace |
|---|---|---|
| Multi-tenant resources | 04, 06, 07, 22 | Follow tenant identity from authentication through queries, cache keys, queues, support tooling, exports and restore. Check isolation across role changes and tenant deletion. |
| AI or agentic features | 07, 10, 15, 38 | Trace untrusted context into tool calls, approval boundaries and output use. Check provider retention, disclosure of personal data, model drift, evaluation coverage, fallback and token budgets. |
| Cloud, IaC or CI/CD | 29, 30, 31, 34 | Compare declared and deployed privileges, state drift, secret handling, untrusted build inputs, pinned actions, artifact provenance and promotion controls. |
| Personal or sensitive data | 06, 07, 23, 39 | Trace purpose, minimization, consent where applicable, retention, access, export and deletion across replicas, logs, backups and processors. |
| Abuse or resource exhaustion | 07, 19, 20, 38 | Check per-principal limits, expensive inputs, concurrency, backpressure and spend caps. Use existing evidence or authorized isolated tests. |
| Operational readiness | 25, 26, 35, 37, 40 | Connect service objectives to alerts, on-call ownership, runbooks, incident learning, restore drills, rollback and measured recovery. |
| Async work, retries or replay | 06, 13, 22, 24, 25, 35, 41 | Trace idempotency keys and retention, ordering, duplicate delivery, partial commits, poison messages and reconciliation of external effects. Correlate authoritative operation state with user-facing status, cancellation versus completion separation, failing-layer attribution and redacted diagnostics. |
| Interactive surfaces, overlays or selectable themes | 11, 12, 13 | Check critical journeys and active surfaces across material viewport, desktop display-scaling (distinct from browser zoom), and appearance combinations. Verify rendered/composited contrast, overlay visibility and intended shell polarity. Record sampled and untested combinations. |
| Interactive work under background load | 11, 16, 18, 24 | Compare initial visible acknowledgement against operation completion under equivalent idle and busy conditions. Exercise relevant rapid repeated activations and check resulting state and side effects. |

## Synthesis dependencies

Only when selected, reassess complexity (42) and trace requirements (43) after domain work, challenge the draft roadmap and conclusions (44) after reconciliation, then incorporate that challenge into the final roadmap (58). Use available inputs when a predecessor is unselected. Document gaps without expanding scope.

### Tier 1: Foundational architecture and engineering

| ID | Focused audit | Required review and verification prompts |
|---|---|---|
| 01 | Product requirements and functionality | Inventory approved requirements, constraints, user needs, assumptions, feasibility and acceptance criteria. Find contradictions and gaps. Trace representative workflows to requirements; distinguish approved scope from proposals. |
| 02 | Feature necessity and scope optimization | Examine redundant functionality, low-value work, feature bloat, complexity and premature development. Assess actual user value and cost; preserve commitments. Record candidates for removal or deferral as proposals. |
| 03 | Competitive analysis and industry best practices | Compare relevant mature products, workflows, standards and established approaches. Identify proven patterns and meaningful gaps; avoid copying unrelated features. Cite authoritative or firsthand evidence and assess applicability. |
| 04 | Overall architecture, topology and design simplicity | Map runtime topology, data/control flows, boundaries, dependencies, trust zones and sources of truth. Challenge unnecessary services, abstractions, duplicated implementations and failure points. Compare simpler viable alternatives. |
| 05 | Technology stack and open-source reuse | Evaluate frameworks, libraries, packages and reusable applications for fit, maturity, performance, licensing, integration and portability. Inventory custom code that could reasonably be reused or eliminated. Avoid unnecessary dependencies. |
| 06 | Data architecture and integrity | Review schemas, identifiers, relationships, constraints, validation, deduplication, provenance, transactions, concurrency, migrations and data scalability. Verify invariants and representative consistency/failure cases. |
| 07 | Security and privacy | Threat-model assets, actors, trust boundaries and attack surfaces; review authentication, authorization, encryption, input handling, secrets, network exposure, sensitive storage, logging, telemetry and secure defaults. Include data minimization and retention. Verify controls safely; do not claim full security from checklist compliance. |
| 08 | Protocol, standards and ecosystem compatibility | Identify relevant protocols, formats, standards, external APIs, provider variants and legacy behavior. Check versions, negotiation, interoperability, limits, malformed inputs and documented fallbacks; test representative implementations where available. |
| 09 | Algorithmic efficiency and computational complexity | Inspect hot-path algorithms, time/space complexity, memory allocation, data structures, repeated work, worst cases and input-size limits. Use analytical reasoning plus representative benchmarks where feasible. |
| 10 | Testing and quality assurance strategy | Review test pyramid/portfolio, representative fixtures, coverage of critical invariants, acceptance criteria, regression tests, fault injection, fuzzing where appropriate, benchmark methodology and release evidence. Detect skipped, flaky or misleading tests. |

### Tier 2: Product experience and functional correctness

| ID | Focused audit | Required review and verification prompts |
|---|---|---|
| 11 | Human-centric UX/UI design | Review information hierarchy, navigation, cognitive load, visual consistency, progressive disclosure, interaction patterns, loading/empty/error states and efficiency of critical journeys. Use task-based review; for headless systems assess developer/operator experience. |
| 12 | Accessibility and inclusive design | Review applicable accessibility standards, keyboard operation, focus, assistive technology semantics, contrast, scaling, reduced motion and alternative interactions. Record automated and manual checks separately; assess applicability for nonvisual products. |
| 13 | Feature interoperability and behavioral consistency | Trace combinations of features, settings, state transitions and workflows; detect conflicting rules, duplicate behavior, ambiguous precedence and inconsistent representations. Test cross-feature interactions and state preservation. |
| 14 | Business logic and functional accuracy | Review domain rules, calculations, classification, matching, validation, ordering, decision logic and boundary cases against trusted reference examples and invariants. Separate correctness from uncertain or inferred results. |
| 15 | Automation and intelligent defaults | Assess safe defaults, automatic/adaptive behavior, workload controls, explainability, user overrides and manual intervention. Verify safe failure, consent and reversibility; do not assume AI is needed. |
| 16 | User control and error prevention | Review destructive/bulk actions, previews, confirmations, undo, permissions, data ownership, reversible changes and recovery options. Test accidental actions, conflicting operations and unintended side effects. |
| 17 | Internationalization and localization | Review Unicode, text direction, language resources, pluralization, sorting/collation, locale-sensitive formats, time zones, daylight saving, units and currencies where applicable. Preserve canonical data independent of display formatting. |

### Tier 3: Performance, scalability and reliability

| ID | Focused audit | Required review and verification prompts |
|---|---|---|
| 18 | Performance, throughput and responsiveness | Measure or plan representative startup, interaction latency, end-to-end throughput, hot paths, sustained workloads and regressions. Identify actual bottlenecks, not speculative tuning. Compare against agreed targets and equivalent baselines. |
| 19 | Scalability and capacity planning | Evaluate growth in data, concurrency, users, request rates and workload complexity; identify hard limits, capacity assumptions, vertical/horizontal scaling needs and graceful degradation. Stress realistic distributions when safe. |
| 20 | Resource management and scheduling | Review CPU/GPU, memory, network, disk I/O, thread/connection pools, concurrency, fairness, prioritization, queue bounds, backpressure and overload behavior. Detect resource leaks, starvation and multiplication of concurrency. |
| 21 | Search, query and data-access optimization | Review access patterns, indexes, query plans, N+1 behavior, sorting, filtering, aggregation, pagination, consistency, cancellation and caching. Test common and expensive queries against representative data volumes. |
| 22 | Data retrieval, processing and caching | Review streaming, batching, serialization, compression, prefetch, lazy loading, cache keys/invalidation, eviction, partial retrieval and hardware acceleration where relevant. Include media playback/decoding if applicable. Avoid duplicated transfers and stale results. |
| 23 | Storage and resource lifecycle | Review disk growth, write amplification, device endurance, quotas, staging/temp files, retention, pruning, cache eviction, cleanup and full-disk behavior. Verify ownership, capacity accounting and safe reclamation. |
| 24 | Edge cases and failure modes | Identify malformed/hostile inputs, boundary values, unexpected states, conflicting information, timing races, dependency outages, interruptions and unexpected user actions. Build representative adversarial cases without unsafe live testing. |
| 25 | Fault tolerance, resilience and recovery | Review crash consistency, checkpoints, retries/backoff, idempotency, partial failures, cancellation, corruption detection, failover and degraded operation. Test recovery of authoritative state and external side effects under safe fault injection. |
| 26 | Backup and disaster recovery | Review backup scope, consistency, retention, encryption, restore procedures, recovery point/time objectives and catastrophic loss scenarios. Verify restoration in disposable environments, not just backup creation. Distinguish backups from replication/cache. |

### Tier 4: Software engineering and maintainability

| ID | Focused audit | Required review and verification prompts |
|---|---|---|
| 27 | Code quality and engineering standards | Review correctness, readability, conventions, duplication, error handling, complexity, types, ownership and unsafe code where applicable. Use existing lint/static checks where safe; prioritize substantive defects over cosmetic style. |
| 28 | Maintainability and extensibility | Assess cohesion, coupling, module boundaries, contracts, testability, change impact, technical debt and realistic future needs. Avoid speculative generalization; identify actual maintenance friction. |
| 29 | Dependency and software supply-chain management | Inventory direct/transitive dependencies, lockfiles, provenance, vulnerabilities, support status, integrity, build inputs, reproducibility and software bills of materials (SBOM) where appropriate. Use current authoritative advisories if accessible; distinguish affected/reachable vulnerabilities from scanner matches. |
| 30 | Configuration and state management | Review configuration schema, validation, precedence, defaults, environment separation, secret handling, persistent/transient state, concurrency, reset behavior and migration. Verify invalid or missing configuration fails safely. |
| 31 | Development workflow and quality governance | Review version control, branch protections, review practices, CI/CD gates, requirements traceability, change control, reproducible workflows and scope discipline. Inspect available configuration and disclose unavailable remote settings. |
| 32 | Documentation and knowledge management | Review accuracy, completeness and discoverability of user/developer docs, architecture decisions, APIs, installation, troubleshooting and operational runbooks. Compare docs to observed behavior; identify stale or missing authoritative guidance. |

### Tier 5: Deployment, operations and production readiness

| ID | Focused audit | Required review and verification prompts |
|---|---|---|
| 33 | Cross-platform compatibility and portability | Review supported OS, CPU architectures, browsers, containers, hardware, paths/filesystems, permissions and platform-specific APIs. Check feature parity, documented limitations and actual test evidence for each supported target. |
| 34 | Deployment, installation and packaging | Review build/install artifacts, images, runtime dependencies, startup, permissions, persistent storage, deployment automation, reproducibility and uninstall cleanup. Test clean installations and failure scenarios where authorized. |
| 35 | Observability, logging and diagnostics | Review structured logs, useful metrics, tracing where justified, health signals, actionable errors, correlation, redaction, retention and diagnostic overhead. Verify failure visibility without leaking sensitive information. |
| 36 | Updates, migrations and backward compatibility | Review version compatibility, schema/data migrations, config changes, APIs, update authenticity, interrupted upgrades, rollback feasibility and user-data preservation. Test supported upgrade paths and downgrade restrictions. |
| 37 | Operational management and supportability | Review health/readiness checks, administrative controls, maintenance, incident handling, runbooks, resource limits and operational automation. Evaluate common operator/support tasks and safe interventions. |
| 38 | Cost and operational efficiency | Evaluate infrastructure, licensing, compute, network, storage, energy, support and maintenance costs against workload and constraints. Distinguish measured cost from projections; avoid unnecessary paid services or architecture. |
| 39 | Legal, regulatory and licensing compliance | Identify potentially applicable obligations, third-party license compatibility, distribution conditions, privacy/retention, accessibility and intellectual property concerns. Cite authoritative sources where available; flag jurisdictional uncertainty and qualified legal review needs rather than asserting legal certification. |
| 40 | Production readiness and release qualification | Review release criteria, supported environments, test/benchmark/security evidence, installation, endurance, recovery, operational readiness, known issues and unresolved blockers. For unfinished builds, assess future gates without requiring premature release qualification. |

### Tier 6: Holistic system review

| ID | Focused audit | Required review and verification prompts |
|---|---|---|
| 41 | End-to-end integration and system consistency | Trace complete critical journeys across actual components, interfaces, data flows and deployment boundaries. Test interactions, cross-cutting invariants, external integrations and failure propagation. |
| 42 | Architectural complexity and technical debt reassessment | Reassess accumulated components, abstractions, dependencies, duplication, infrastructure and architectural debt after focused audits. Identify consolidation that preserves functionality; avoid unnecessary redesign. |
| 43 | Requirements reconciliation and traceability | Map approved requirements to design, code, test evidence and current status. Identify omissions, contradictions, unapproved scope and unsupported completion claims. Maintain requirement-to-finding and acceptance-test links. |
| 44 | Independent comprehensive final review | Challenge major decisions and recommendations across domains; verify critical/high findings, check coverage, reconcile conflicting tradeoffs and assess residual risk. Record independence limitations and unresolved evidence rather than claiming exhaustive assurance. |

### Tier 7: Existing implementation and ongoing projects

| ID | Focused audit | Required review and verification prompts |
|---|---|---|
| 45 | Implementation and architecture drift | Compare actual runtime boundaries, contracts and source against approved architecture, documentation and ADRs (Architecture Decision Records). Distinguish justified evolution from unintended drift and stale docs. |
| 46 | Dead code and redundancy elimination | Identify apparently unused code, files, configurations, abandoned features, redundant dependencies and duplicate implementations. Check dynamic loading, reflection, packaging, feature flags and external consumers before recommending removal. |
| 47 | Legacy modernization | Assess deprecated APIs, unsupported runtimes, old frameworks and compatibility constraints. Compare incremental upgrades against replacement, including migration risk, value and timing. Do not modernize for novelty alone. |
| 48 | Historical defect and regression analysis | Review available bug reports, incidents, commits, flaky tests and recurring failures. Identify root causes, patterns and missing regression coverage; disclose unavailable history and avoid inventing production incidents. |
| 49 | Refactoring and consolidation opportunities | Identify targeted simplifications, shared implementations and maintainability improvements. Require concrete benefit, preserved contracts, regression coverage and an incremental migration path. Distinguish from cosmetic refactoring. |
| 50 | Feature utilization and effectiveness | Evaluate whether existing features deliver intended value and justify maintenance. Use authorized usage evidence, feedback or task tests when available. For unfinished projects, assess intended effectiveness and mark production utilization unverified. |

### Tier 8: Unfinished builds and remaining development

| ID | Focused audit | Required review and verification prompts |
|---|---|---|
| 51 | Implementation completeness and gap analysis | Inventory required features and workflows, partial implementations, nonfunctional controls, placeholders and missing integration. Classify against the approved milestone/roadmap; distinguish expected incomplete work from unexpected gaps. |
| 52 | Development sequencing and dependency analysis | Map implementation prerequisites, interface contracts, shared foundations and blockers. Identify critical path, unsafe sequencing and opportunities for independent work. Do not build dependent features on unvalidated foundations. |
| 53 | Architectural feasibility and proof of concept | Identify consequential unproven technology choices, capacity assumptions, compatibility and integration risks. Design minimal experiments with measurable pass/fail criteria; record actual proof status. |
| 54 | Rework prevention and development efficiency | Identify likely future rewrites, duplicated effort, premature implementation, unstable interfaces and high-cost architectural uncertainty. Prefer resolving root causes before dependent work and retaining validated implementations. |
| 55 | Temporary implementation and workaround review | Locate mocks, stubs, hardcoded values, TODOs, disabled tests, bypassed controls, provisional dependencies and temporary configuration. Determine intended scope, risk, owner, removal criteria and whether they could accidentally ship. |
| 56 | Requirement-to-implementation alignment | Compare intended behavior to actual execution paths and planned implementation details. Verify semantic alignment, not just feature names or UI presence. Record deviations, incomplete paths and needed acceptance tests. |
| 57 | Premature optimization and abstraction | Identify unmeasured optimizations, excessive genericity, unnecessary frameworks, caches, services and speculative extension points. Compare simplest effective alternative; retain justified security/reliability foundations. |
| 58 | Remaining development roadmap optimization | Reconcile all findings with remaining requirements, milestones, dependencies, risks, acceptance criteria and resource constraints. Produce the shortest credible path to completion, distinguishing mandatory work, experiments, deferred proposals and optional improvements. |
