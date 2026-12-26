# Specialist A — Product, UX and completion audit

## 1. Baseline and scope

| Attribute | Value |
|---|---|
| Repository | BinDiggity |
| Baseline | `3e36ea499d30600b1af85a6b314b1fdb1e3bb08e` |
| Branch | `main` |
| Audit date | 2026-12-26 |
| Mode | Read-only, static implementation and requirements review |
| Owner | Specialist A |
| Assigned IDs | 01, 02, 03, 11, 12, 13, 14, 15, 16, 17, 50, 51, 56 |
| Maturity | Pre-release, mixed implementation and qualification |
| Findings | 12 — three P1, six P2, three P3 |
| Recommendation | **Hold release pending resolution of the P1 findings and qualification gaps** |

I independently confirmed HEAD and the branch. The only untracked files reported by the final status inspection were the two pre-existing debug logs. Neither was opened or changed.

Inspection covered the requirements index, amendments, registry, matrix, evidence inventories, design specification, recent merged changes, React workspace, browsing and selection infrastructure, policy handling, NZB exchange, grouping, duplicate detection, scheduling, retention, group removal and relevant Windows consent logic.

**Exclusions and limitations**

- No files, reports, caches or repository content were written.
- No builds, tests, application sessions or nested agents were started.
- Reproduced results are exclusively those supplied by the parent.
- No live market research, provider access, production utilization data, screen reader, browser accessibility assessment or physical exFAT exercise was available.
- AgentMemory MCP tools were unavailable. No memory actions were created or updated.
- Audit IDs 43 and 58 remain with their later assigned phases. This handoff supplies relevant evidence without issuing their conclusions.

## 2. Executive summary and prior findings

The implementation has advanced substantially since the December 22 audit. The new browsing infrastructure, scheduler, archive repair, provider controls, retention, grouping and evidence inventory materially improve the product.

The most consequential outstanding problems concern **destructive consent, inconsistent application of visibility rules, and publication of exports after policy changes**. These deserve attention before further UI expansion.

The current amendments are also unreliable as a standalone completion ledger. Several statements describe earlier implementation states, including functionality that now has substantial source and test evidence.

### Prior finding reconciliation

| Prior ID | Status | Assessment | Evidence |
|---|---|---|---|
| F-002 | partial | Evidence inventories and optional release validation now exist. Of 396 mandatory requirements, 32 are recorded met, 61 partial and 303 without evidence. | A-E-001–003 |
| F-004 | partial | File pages and several set queries now use positional cursors. Thread branch snapshots and recovery improve continuity. Other projections retain revision-bound behavior, and threaded selection can become stale. | A-E-008–011 |
| F-006 | fixed | The original prefix `[n/m]` ambiguity is addressed in source and explicit regression cases. Independent oracle execution and unconventional posting examples remain unverified. | A-E-005 |
| F-008 | partial | All eleven listed automation and operating switches have identifiable consumers or control paths. Residual semantic problems remain around automatic deletion, adaptive scope and qualification. | A-E-016–018 |
| F-012 | partial | Previously missing features now have substantial implementation. Of the 17 named requirement IDs in the prior finding, CFW-013 is recorded met and the remaining 16 partial. The CFW-013 claim needs reconsideration. | A-E-003, A-E-007 |
| F-024 | fixed | Common filter and rule inputs are normalized, and the new wildcard operator handles ASCII case independently. Literal `contains` retains its compatibility semantics. | A-E-004 |
| F-025 | partial | Current styles address title wrapping and focus presentation. No rendered baseline comparison establishes closure across the supported appearance combinations. | A-E-020 |
| F-027 | fixed | Static implementations now cover RFC 2047 decoding, escaped/bare NZB ampersands, malformed and multiple Range handling and SSE keep-alive. Broader character-set support remains limited. | A-E-006 |

“Fixed” here denotes resolution of the original source-level condition. It does not claim a passing baseline execution.

## 3. Per-area coverage

All evidence and finding identifiers below reference the temporary Specialist A namespace.

| ID | Owner | Maturity | Disposition | Evidence IDs | Finding IDs | Limitations |
|---|---|---|---|---|---|---|
| 01 | A | mixed | reviewed_findings | 001–003, 021, 022 | 009, 010 | Representative semantic tracing |
| 02 | A | mixed | reviewed_findings | 003, 013, 014, 022 | 006, 009 | No utilization measurements |
| 03 | A | partial | partial | 006, 022, 025 | 007, 010 | Historical project comparison only |
| 11 | A | partial | reviewed_findings | 008–015, 019–020, 023 | 003–005, 008 | No rendered browser session |
| 12 | A | implemented_unverified | partial | 019–020, 024–025 | 012 | No assistive-technology execution |
| 13 | A | partial | reviewed_findings | 008–018, 021, 023 | 001–006, 010 | Concurrency paths inspected statically |
| 14 | A | mixed | reviewed_findings | 004–007, 011, 015 | 004, 007 | Rust execution blocked |
| 15 | A | partial | reviewed_findings | 016–018, 021 | 001, 009 | No provider tuning measurements |
| 16 | A | partial | reviewed_findings | 011–019, 023 | 001–004, 006 | No destructive operations executed |
| 17 | A | partial | reviewed_findings | 004–006, 020 | 011 | No non-English live corpus |
| 50 | A | unknown | partial | 003, 007–010, 020–022, 025 | 004, 005, 007, 010 | No production usage evidence |
| 51 | A | mixed | reviewed_findings | 001–003, 016–018, 021–022, 024 | 009, 010, 012 | Evidence absence does not establish implementation absence |
| 56 | A | partial | reviewed_findings | 002–018, 021–023 | 001–007, 009–011 | Selected critical requirements traced |

## 4. Evidence observations

Paths are relative to the repository root. E2 observations establish source behavior and control flow, including the existence of tests. They do not establish successful test execution.

| ID | Class | Source and location | Result | Limitations |
|---|---|---|---|---|
| A-E-001 | E1 | Parent baseline, traceability and lockfile results | 401 unique requirements, 411 checks, 396 mandatory with 32 met, 61 partial, 303 none. Lockfile audit passed. | Structural and declared-evidence results only. |
| A-E-002 | E2 | `scripts/validate_traceability.py:19–45,138–156`; `docs/acceptance/evidence/README.md:1–21` | Validator reads evidence inventories, checks references and supports `--release` failure for unmet mandatory requirements. | Parent ran ordinary validation. |
| A-E-003 | E3 | `docs/PRODUCT_REQUIREMENTS.md:1–13`; `docs/specifications/PLAN_AMENDMENTS_v21.1.md:7–18,27–49,51–106`; `docs/acceptance/evidence/browsing-and-media.yaml:3–210`; `accounts-watches-and-presets.yaml:3–82` | Product scope spans thirteen families. Documents acknowledge material qualification and functional gaps. Some descriptions contradict newer implementations. | Documented status requires reconciliation. |
| A-E-004 | E2 | `crates/engine/src/query/pattern.rs:27–108,132–177`; `query/expr.rs:126–175,192–206,312–330`; `query/mod.rs:378–400`; `query/tests.rs:452–551`; `frontend/src/components/filterSyntax.ts:71–72`; `queryValidation.ts:23–26,64–69` | Bounded wildcard parser, escaped SQL LIKE, in-memory matcher, three-valued NOT, explicit unknown handling and per-rule pattern accounting. | No execution or exhaustive Unicode parity testing. |
| A-E-005 | E2 | `crates/engine/src/jobs/crawl.rs:245–299,326–370,545–567`; `jobs/tests.rs:126–177,364`; `grouping/subject.rs:131–163,270–296,338–449` | Prefix file indices and actual part counters are separated. Explicit compatibility exceptions remain for old bracket syntax and counters preceding yEnc. | Independent fixtures and real-provider corpus unverified. |
| A-E-006 | E2 | `crates/engine/src/jobs/header_text.rs:9–81,102–118`; `nzb/mod.rs:190–244,461–489,1780–1781`; `crates/server/src/range.rs:114–169`; `sse.rs:289–314,358–383` | Header decoding, XML entity handling, Windows-1252 fallback, Range compatibility and SSE heartbeat are implemented. | XML decoding supports a narrower encoding set than generic non-UTF-8 wording suggests. |
| A-E-007 | E2 | `crates/engine/src/duplicates.rs:124–144,206–241,278–357,555–582`; `frontend/src/components/FileEvidence.tsx:71–115`; `docs/acceptance/evidence/accounts-watches-and-presets.yaml:38–46` | Comparison distinguishes verified BLAKE3, shared article references and possible reposts. Shared-source reporting uses any common article, while collapsing uses the first article. CFW-013 is recorded met. | Multipart ambiguity not exercised. |
| A-E-008 | E2 | `crates/engine/src/catalog/browse.rs:159–207,1144`; `catalog/set_browse.rs:57–81,213–225`; `crates/server/src/api.rs:937–986` | Positional file and eligible set-query paths tolerate catalog growth. General query fallback checks the full revision and policy tuple. | Projection-dependent guarantees. |
| A-E-009 | E2 | `crates/engine/src/catalog/threaded.rs:252–261,372–432,556–714`; `catalog/browse_tests.rs:1270–1328`; `catalog/stage2_tests.rs:402–448` | Thread leaves use positional paging where applicable. Branches reuse snapshots or offsets into replacement lists. The test recovers moved branches by rereading the front. | Does not prove gapless forward-only traversal. |
| A-E-010 | E2 | `frontend/src/components/liveRefresh.ts:5–69`; `viewRefresh.ts:24–48`; `browseCatalog.ts:210–265,272–319`; `ThreadedBrowseView.tsx:213–249,267–357`; `frontend/src/turns.ts:42–43` | Refresh coordination includes visibility gating, coalescing and bounded retries for some results. Separate pending loops and the `"soon"` result can continue indefinitely. | No reproduction of a permanently pending server. |
| A-E-011 | E2 | `frontend/src/components/threadRows.ts:25–62,80–115`; `ThreadedBrowseView.tsx:275–292,394–420,478–503`; `BrowseView.tsx:425–452,670–672`; `groupSelection.tsx:26–29,84–93` | Path-qualified tree keys and cross-page deduplication exist. Off-top file refresh retains old file arrays and cursors while accepting fresh counts. Branch selection trusts absence of the old cursor. | Dynamic effects inferred from deterministic state transitions. |
| A-E-012 | E2 | `crates/engine/src/catalog/read.rs:475–504`; `policies/mod.rs:187–221,235–301,658–685`; `query/mod.rs:378–400`; `crates/server/src/api.rs:2277–2324`; `frontend/src/components/itemMenus.tsx:289–310` | Set-member endpoint applies direct rule checks, omitting predicate evaluation and scoped exception handling expected elsewhere. Inspector and set menu consume these members. | No protected live data inspected. |
| A-E-013 | E2 | `crates/server/src/api.rs:676–729,1946–1958,2576–2580,2708–2740,2818–2837`; `frontend/src/App.tsx:413–473`; `components/ThreadedBrowseView.tsx:301–319,353–360` | Direct blocking evicts resources and emits `file_blocked`. Workspace subscribes to `policy_updated` and `catalog_updated`, with no corresponding direct-block subscription. Policy refresh failure can retain old tree data. | Does not establish unauthorized media delivery. |
| A-E-014 | E2 | `frontend/src/components/nzbExport.tsx:16–74`; `BrowseView.tsx:492–529,721–738`; `InspectorDrawer.tsx:314–327`; `itemMenus.tsx:210–218,256,292–310`; `NzbExchange.tsx:31–71`; `crates/server/src/api.rs:2640–2655,3058–3065,3110–3145`; `crates/engine/src/nzb/mod.rs:1227–1276` | Nonblocking selection export supports cancellation and incomplete-export confirmation. Multiple export implementations exist. Policy admission precedes per-file reads and XML/password assembly, with no final eligibility check in this path. | No timed race executed. |
| A-E-015 | E2 | `frontend/src/components/GroupRemoval.tsx:13–45`; `NewsgroupsView.tsx:144–166`; `crates/server/src/group_removal.rs:33–133`; `worker.rs:543–618`; `crates/engine/src/catalog/group_removal.rs:101–159,443–518,610–632,695–696,744–802` | Group removal cancels relevant crawls, stages work, preserves shared files and journals physical deletion. Local copies themselves confer protection. Failed path deletion can keep the group present. | No filesystem mutation attempted. |
| A-E-016 | E2 | `frontend/src/components/CategoryDialogs.tsx:106–129`; `itemMenus.tsx:170–191,260–266,293–314`; `SettingsView.tsx:110–131`; `crates/server/src/automation.rs:208–270`; `api.rs:2818–2837,2934–2948`; `crates/engine/src/policies/mod.rs:282–300,370–382,562–568,1250–1274`; `migrations/0004_complete_product.sql:50–56` | Automatic deletion is initially off. When enabled, unchecked category deletion falls through to automatic cleanup. The automatic path invokes copy deletion without requiring the separately calculated `auto_delete_allowed` result. | No actual deletion performed. |
| A-E-017 | E2 | `crates/engine/src/jobs/coordinator.rs:17–27,67–99,298–303`; `jobs/adaptive.rs:78–161,188–216,256–309`; `crates/server/src/scheduler.rs:154–192,309–377,444–618,712–760`; `automation.rs:29–42,81–148,170–204`; `backups_api.rs:114–182`; `crates/engine/src/media/prefetch.rs:224,589` | Adaptive connection pressure and trials, cadence, per-group provider controls, automatic and manual scheduling, backups, archive listing, maintenance and prefetch have consumers. | Live provider qualification unavailable. |
| A-E-018 | E2 | `crates/engine/src/catalog/retention.rs:127–138,219–275,328–399,487–586`; `crates/server/src/retention.rs:45–61,85–107`; `frontend/src/components/RetentionPanel.tsx:30–93`; `crates/engine/src/downloads/folders.rs:30–88,96–171`; `catalog/auto_grouping.rs:101–140,196–211,598–663`; `grouping/mod.rs:136–142,219–262`; `crates/server/src/grouping.rs:18–55` | Retention rechecks rules and cross-group protection. Widening or removing limits restores historical crawl eligibility. Folders use normalized shared names and safe filesystem components. Incremental grouping is bounded. | Complete group regeneration and prune semantics unexecuted. |
| A-E-019 | E2 | `frontend/src/components/crawlQueue.tsx:35–38,60–95`; `crawlProgress.ts:117–143`; `crates/engine/src/jobs/crawl.rs:27,1712,1886`; `crates/server/src/worker.rs:299–303,1555–1564`; `crates/desktop/src/bootstrap.rs:261–295,511–544`; `crates/engine/src/repair/mod.rs:352–358,421`; `crates/engine/tests/par2_repair.rs:274` | Large-crawl guard, cautious default focus, measured/unknown progress, exFAT warning with explicit Yes and separate repaired filename are present. | Physical drive and large-provider execution unavailable. |
| A-E-020 | E2 | `frontend/src/a11y.test.tsx:38–49,117,179–194,242,299`; `components/interaction.tsx:49–85`; `contextMenu.tsx:105–149,226–298`; `editMenu.ts:33–56`; `LongList.tsx:63–95,167–177`; `styles/tokens.css:109–115`; `styles/workspace.css:276–316`; `components/format.ts:5–38` | Native modality, keyboard menu navigation, masked-input copy/cut suppression, virtualized rendering, reduced-motion overrides, palette token checks and locale-aware presentation exist. | No computed contrast or accessibility-tree execution. |
| A-E-021 | E2 | `docs/acceptance/test_matrix.yaml:2–8,3090–3097,3210–3217`; `docs/requirements/registry.yaml:5842–5857,6091–6106`; `docs/acceptance/evidence/downloads-nzb-and-repair.yaml:11–19`; `security-and-dependencies.yaml:109–116,140–143`; `.github/workflows/ci.yml:152–164`; `crates/server/src/api.rs:430,3201–3206` | PAR2 is classified inactive in the matrix despite active implementation and evidence. Handoff requirement CFW-021 is mandatory while configured external integration is optional. CI contains advisory and SBOM steps. | Release package contents were not executed. |
| A-E-022 | E3 | `docs/specifications/USENET_BROWSER_MASTER_PLAN_v21.md:428,473,477,545–548,662,695,701–702,1749–1762`; `docs/design/BINDIGGITY_DESIGN_SYSTEM.md:222–246,335–343,419–438,541–555,585–596,633–646` | Approved expectations include typed saved searches, independent duplicate evidence, separate destructive authorization, policy publication fences and rendered accessibility verification. Existing competitive crosswalk identifies appropriate product benchmarks. | Historical design references only. |
| A-E-023 | E2 | `frontend/src/components/SavedViewsPanel.tsx:48–84`; `BrowseView.tsx:84–87,195–219,407–415`; `browseCatalog.ts:350–388`; `RulesReviewView.tsx:101–123`; `frontend/src/App.test.tsx:775–782,1316–1346` | Saved searches omit phrase, branch and within-group refinements with a warning. Rule picker concatenates searches by content type without general deduplication. Test mock returns the same photo IDs for several types. | Duplicate-key attribution is E4 until a component stack confirms it. |
| A-E-024 | E1 | Parent Windows baseline | Formatting, binary build, clippy and frontend build passed. Rust tests blocked by paging-file pressure and MSVC PDB limits. Frontend reported 72 failures, 473 passes and duplicate keys `301`, `302`. npm audits clean. | Unavailable successful complete baseline suites. |
| A-E-025 | E5 | Review environment | Production usage, live comparative research, real-provider behavior, hardware qualification, screen reader, axe and rendered appearance checks unavailable. | No conclusions about measured adoption or complete WCAG conformity. |

## 5. Detailed findings

### A-F-001: Blocking can delete downloaded files despite an unchecked deletion choice

- **Primary audit ID / related IDs** — 16 / 13, 15, 56.
- **Type / severity / confidence / evidence class** — `defect` / `P1` / `high` / `E2`.
- **Affected requirements, components, platforms, maturity** — FIC-026, FIC-050–051, PRD-008. Category dialogs, context menus, policy API and automatic cleanup. All platforms. `partial`.
- **Observed condition** — With optional automation and automatic deletion enabled, leaving the category dialog’s disk-deletion checkbox unchecked still invokes automatic cleanup. Direct file and set block confirmations describe reversible visibility and download restrictions without explaining physical deletion. The engine computes a separate automatic-deletion permission, but this cleanup path calls ordinary deletion.
- **Expected condition and source** — FIC-051 requires separate authorization for removing bytes. FIC-026 requires accurate impact and scope. The amendments permit automatic cleanup, creating a decision point about how an explicit unchecked choice interacts with that preference.
- **Evidence references and reproduction steps** — A-E-016, A-E-022. In a disposable fixture with a verified, unprotected download, enable automatic deletion, open category Block, leave disk deletion unchecked and inspect the resulting copy and rule state. Repeat through file and set menus.
- **Impact, likelihood/exposure and preconditions** — Irreversible loss of managed downloads. Exposure requires the nondefault automation switch and an eligible existing copy.
- **Root cause or suspected cause** — An omitted request Boolean means both “no requested deletion” and “allow the automatic path.” Different entry points describe only the block effect.
- **Simplest recommended remedy** — Represent explicit keep, explicit delete and inherited policy separately. Make the effective action visible before committing, honor an explicit keep choice and enforce the approved deletion permission at execution.
- **Alternatives and tradeoffs** — Require a separate destructive confirmation whenever automation would delete existing copies. More interaction, simpler safety reasoning.
- **Dependencies, migration/compatibility risks, relative effort** — Policy contract, settings and existing client defaults. Preserve existing rules without widening consent. `M`.
- **Acceptance criteria and verification procedure** — Exercise every block surface with automation on/off, keep/delete/inherit, protected and modified copies, exceptions and concurrent unblock. Explicit keep preserves bytes. Accurate deletion counts are returned. Undo describes exactly what it restores.
- **Recommended disposition** — `fix_now`.
- **Counterexample, mitigations, reviewer, disproof outcome** — The setting is initially off, includes explanatory text, and protected or changed copies have safeguards. Specialist A traced those mitigations. They do not resolve the conflicting explicit choice.
- **Limitations / open questions** — Owner decision required on whether the global preference is sufficient initial authorization. No destructive operation was executed.

### A-F-002: Set membership reads omit predicate visibility rules and scoped exceptions

- **Primary audit ID / related IDs** — 13 / 11, 14, 16, 56.
- **Type / severity / confidence / evidence class** — `security_privacy_risk` / `P1` / `high` / `E2`.
- **Affected requirements, components, platforms, maturity** — FIC-026, FIC-050, PRD-008. Catalog member SQL, inspector, set menus, selection resolution. All platforms. `partial`.
- **Observed condition** — `eligible_members` checks enabled logical-file, membership and real-set rules directly. It does not evaluate predicate rules or relevant exceptions. The API serializes the resulting files, including names and normalized metadata. Normal browsing has a materially richer policy evaluator.
- **Expected condition and source** — FIC-050 requires the applicable policy scope to govern every appearance. A set opened from a filtered result should present the same eligible population as the originating query.
- **Evidence references and reproduction steps** — A-E-012, A-E-004, A-E-022. Create a mixed-sender set, hide one sender through a predicate, compare normal browse, expanded members, inspector and set export resolution. Add a rule-specific exception and repeat.
- **Impact, likelihood/exposure and preconditions** — Hidden or blocked metadata can reappear, exempt members can disappear, and an export may include hidden files or fail because it received blocked file IDs. Exposure occurs in sets affected by nontrivial rules.
- **Root cause or suspected cause** — A separate abbreviated implementation of eligibility in catalog reads.
- **Simplest recommended remedy** — Reuse the canonical visibility compiler for the member read, with correct membership context and exception scopes. Apply it before pagination.
- **Alternatives and tradeoffs** — Authorize each returned file individually as an interim safeguard. This increases query cost and requires careful page filling.
- **Dependencies, migration/compatibility risks, relative effort** — Catalog query and policy ownership, set counts, inspector and selection APIs. No schema migration inherently required. `M`.
- **Acceptance criteria and verification procedure** — Compare IDs and counts across browse, set page, inspector, category selection, direct export and download manifest for direct, predicate, membership, set and exception cases. Repeat over multiple pages.
- **Recommended disposition** — `fix_now`.
- **Counterexample, mitigations, reviewer, disproof outcome** — Specialist A verified downstream retrieval checks and direct structural filters. Those reduce exposure but do not correct membership metadata or hidden-file inclusion.
- **Limitations / open questions** — Exact cross-membership semantics should be confirmed against the approved policy model. No unauthorized media retrieval was demonstrated.

### A-F-003: Group-removal choices and completion messages disagree with the actual removal

- **Primary audit ID / related IDs** — 16 / 11, 13, 14.
- **Type / severity / confidence / evidence class** — `defect` / `P2` / `high` / `E2`.
- **Affected requirements, components, platforms, maturity** — PRD-008, FIC-026–027, EFM-031 and group-removal workflow. All platforms. `partial`.
- **Observed condition** — Every exclusive file with a local copy is marked protected. Selecting only “Also delete the downloaded files from disk” leaves `override_protections` false, so those candidates are removed from the deletion set. Selecting the broader override can also release copy records independently of disk removal. For a synchronous failed unlink, the UI still announces group removal even though the backend retains the group.
- **Expected condition and source** — Independent checkboxes must explain and implement independent effects. Successful, partial and failed removal require distinct completion states.
- **Evidence references and reproduction steps** — A-E-015. Use an exclusive ordinary downloaded file, an explicitly protected file, a bookmarked file and a shared file. Exercise all four checkbox combinations. Introduce a controlled unlink failure and compare synchronous and asynchronous completion.
- **Impact, likelihood/exposure and preconditions** — Unexpected disk retention, loss of tracking, confusing recovery and encouragement to enable a broader override than intended.
- **Root cause or suspected cause** — A single protection bit conflates an ordinary local copy with explicit protection, bookmarks and other references. UI success messaging assumes an HTTP success means full completion.
- **Simplest recommended remedy** — Track protection reasons separately. Let explicit deletion of ordinary copies exclude only the local-copy protection reason. Return authoritative completion and retained-reason counts.
- **Alternatives and tradeoffs** — Disable the disk option unless its actual prerequisites are met and explain the consequences. Simpler, but still groups distinct authorizations together.
- **Dependencies, migration/compatibility risks, relative effort** — Removal planner, deletion journal, scheduler and UI response handling. `M`.
- **Acceptance criteria and verification procedure** — Verify the full option matrix across short and stepped removal. Failed unlinks leave an actionable remaining-group state. Shared files and unapproved protected references survive. No group is announced removed while still retained.
- **Recommended disposition** — `before_release`.
- **Counterexample, mitigations, reviewer, disproof outcome** — Verified deletion checking, journaling, crawl cancellation and shared-file preservation reduce damage. Specialist A confirmed the protected-candidate exclusion precedes copy removal.
- **Limitations / open questions** — Whether an ordinary retained disk file should remain managed after group removal needs an explicit product decision.

### A-F-004: Threaded refresh can claim a whole branch is selected while retaining an older file list

- **Primary audit ID / related IDs** — 13 / 11, 14, 16, 50.
- **Type / severity / confidence / evidence class** — `defect` / `P2` / `high` / `E2`.
- **Affected requirements, components, platforms, maturity** — PRD-003, FIC query and selection semantics, F-004 continuity objective. Thread tree, row refresh and selection bar. All frontend platforms. `partial`.
- **Observed condition** — When the user is away from the top, `updateNodes` retains the previous leaf array and cursor while copying fresh counts and publication metadata. `markBranch` and `selectBranch` treat a missing cursor as completeness. A branch that previously held two files can therefore display three while selection uses only the original two.
- **Expected condition and source** — A branch-level operation should resolve all eligible files represented by its label or explicitly describe a snapshot. The ordinary grouped view already checks pending state and visible count.
- **Evidence references and reproduction steps** — A-E-009, A-E-011. Open a complete two-file branch, scroll away from the top, ingest a third matching file, refresh the tree, then select the branch and inspect selected IDs. Repeat with a fresh response requiring another page.
- **Impact, likelihood/exposure and preconditions** — Silent under-selection for download or NZB export while browsing an active group. A deletion or removal can also leave stale IDs.
- **Root cause or suspected cause** — Scroll-position preservation is coupled to a stale completeness inference. Freshness metadata is updated independently of membership.
- **Simplest recommended remedy** — Track whether retained leaf membership is current. Require complete, exact, current membership before using local IDs. Otherwise use `filesOfBranch` and show a partial state until completed.
- **Alternatives and tradeoffs** — Always resolve branch selection server-side. More network work, simpler correctness.
- **Dependencies, migration/compatibility risks, relative effort** — Thread cache, selection marks, query snapshots and bulk-action confirmation. `M`.
- **Acceptance criteria and verification procedure** — Add delayed refresh tests for insertion, removal, reordering and same-count membership replacement. Compare displayed count, selected IDs, manifest and exported IDs while scrolled away from the top.
- **Recommended disposition** — `before_release`.
- **Counterexample, mitigations, reviewer, disproof outcome** — The implementation already handles partially loaded branches and avoids moving rows under the pointer. Specialist A found that the no-cursor branch bypasses the partial-selection checks.
- **Limitations / open questions** — Static state-transition analysis. Browser scheduling and workload frequency remain unmeasured.

### A-F-005: Pending lists have no consistent terminal recovery, and direct block events can leave stale views

- **Primary audit ID / related IDs** — 11 / 13, 15, 50.
- **Type / severity / confidence / evidence class** — `defect` / `P2` / `high` / `E2`.
- **Affected requirements, components, platforms, maturity** — PRD-003, FIC-026, FIC-050, EFM-023–024. Refresh hooks, threaded browser, catalogue summary and SSE. All frontend platforms. `partial`.
- **Observed condition** — `useLiveRefresh` bounds ordinary retries but treats `"soon"` as indefinitely repeatable. Thread initial loads and flat summary reads have separate unbounded pending loops. A summary error breaks polling without clearing the original pending indicator. The workspace also misses the direct `file_blocked` event. Failed tree renewal can preserve previously visible data.
- **Expected condition and source** — The design requires truthful loading, stale and failed states, recoverable actions, bounded background work and reconciliation when policy changes.
- **Evidence references and reproduction steps** — A-E-010, A-E-013. Simulate perpetual pending responses, a failing summary after a successful page, hidden-window operation, and a direct block in a second client while a tree is open. Inspect requests, status, displayed membership and recovery after network restoration.
- **Impact, likelihood/exposure and preconditions** — Persistent counting notices, unnecessary requests, stale blocked entries and misleading refresh success. Most exposed on large or slow catalogs.
- **Root cause or suspected cause** — Multiple retry state machines and incomplete event invalidation.
- **Simplest recommended remedy** — Consolidate pending handling behind the visibility-aware coordinator. Give long waits a meaningful stalled state, bounded backoff, cancellation and manual retry. Subscribe to direct block changes and invalidate affected cached views immediately.
- **Alternatives and tradeoffs** — Server-provided completion notifications or task identifiers reduce polling but require a larger API change.
- **Dependencies, migration/compatibility risks, relative effort** — Aggregate lifecycle, SSE protocol, view cache and status presentation. `M`.
- **Acceptance criteria and verification procedure** — Fake-timer tests demonstrate no rapid or hidden-tab polling, stalled-state presentation, cancellation on navigation and recovery after failure. Two-client tests confirm that direct blocks invalidate lists without unrelated activity.
- **Recommended disposition** — `before_release`.
- **Counterexample, mitigations, reviewer, disproof outcome** — Existing backoff reaches four seconds, ordinary live refresh retries are bounded, and generation guards reject many stale responses. Specialist A confirmed these protections do not cover every pending path.
- **Limitations / open questions** — The correct maximum wait should be informed by representative aggregate workloads. No actual infinite production loop was reproduced.

### A-F-006: NZB export checks policy before assembly but lacks a final publication check and advance password disclosure

- **Primary audit ID / related IDs** — 16 / 02, 13, 56.
- **Type / severity / confidence / evidence class** — `security_privacy_risk` / `P1` / `high` / `E2`.
- **Affected requirements, components, platforms, maturity** — PRD-014, CFW-021, FIC-050, EFM-030. Export API, engine serializer, selection tray, inspector and context menus. All platforms. `partial`.
- **Observed condition** — The request authenticates and checks each requested ID before building the document. Assembly subsequently uses independent catalog reads and looks up a shared archive password. The inspected path performs no final policy-generation or session revalidation before returning the document. Several frontend paths automatically save XML before revealing that it contains an archive password.
- **Expected condition and source** — FIC-050 and EFM-030 require authorization through publication. Exporting sensitive archive credentials warrants an informed choice before saving or sharing the result.
- **Evidence references and reproduction steps** — A-E-014, A-E-022. In a controlled isolated fixture, delay assembly after admission, revoke access or block a selected file, then release the operation and inspect its outcome. Separately compare a password-bearing export from the tray, inspector and exchange screen.
- **Impact, likelihood/exposure and preconditions** — Exported restricted article metadata or credentials can persist outside the application. The race requires concurrent change during assembly. Password inclusion requires a shared stored archive password.
- **Root cause or suspected cause** — Authorization is performed as an initial step. Export implementations independently decide when to save and disclose sensitive metadata.
- **Simplest recommended remedy** — Bind exports to an authorized generation and revalidate the session and effective eligibility immediately before publication. Use one export coordinator with an advance password disclosure and an explicit include/omit choice.
- **Alternatives and tradeoffs** — Omit archive passwords by default and expose credential-bearing exports through a separate action. This adds a step for interoperability.
- **Dependencies, migration/compatibility risks, relative effort** — Session middleware, policy publication model, export response settings and compatibility with downstream NZB tools. `M`.
- **Acceptance criteria and verification procedure** — Delayed export tests reject newly denied publication, cancellation and logout prevent saving, incomplete consent is bound to the approved population, and every entry point obtains the same password choice before writing.
- **Recommended disposition** — `fix_now`.
- **Counterexample, mitigations, reviewer, disproof outcome** — Initial policy validation, deduplicated IDs, tray cancellation and explicit incomplete-export consent are present. Specialist A verified these paths. They do not establish final authorization or advance password disclosure.
- **Limitations / open questions** — No timed race reproduced. Archive passwords are distinct from provider and application login credentials. The owner must confirm the intended default for archive-password interchange.

### A-F-007: Duplicate comparison overstates exact source equivalence

- **Primary audit ID / related IDs** — 14 / 03, 11, 50, 56.
- **Type / severity / confidence / evidence class** — `defect` / `P2` / `high` / `E2`.
- **Affected requirements, components, platforms, maturity** — CFW-013, FIC identity semantics. Duplicate reports, history and presentation folding. All platforms. `partial`.
- **Observed condition** — The report classifies files sharing any article as `SameSource` and describes the files as having the same articles. The presentation fold uses the first article as a source key. Different multipart compositions can satisfy either proxy. The report also suppresses additional evidence labels once a candidate ID has been inserted.
- **Expected condition and source** — CFW-013 distinguishes exact source identity, verified byte equality and possible alternatives, with independent explanations.
- **Evidence references and reproduction steps** — A-E-007, A-E-022. Compare synthetic assemblies `[A,B]`, `[A,C]` and `[D,B]`, plus a separate pair with equal verified content. Inspect report facts, collapse grouping and displayed reasons.
- **Impact, likelihood/exposure and preconditions** — Variants or incomplete alternatives may be presented as equivalent and folded out of view. Highest exposure occurs with supplemental NZBs and conflicting multipart reconstruction.
- **Root cause or suspected cause** — A first-segment key and an any-overlap existence query are used as substitutes for complete source identity.
- **Simplest recommended remedy** — Use canonical ordered segment and variant identity for exact-source equality. Label partial intersections separately. Retain all applicable evidence facts.
- **Alternatives and tradeoffs** — Restrict folding to verified content equality until canonical source identity is available. This displays additional rows.
- **Dependencies, migration/compatibility risks, relative effort** — Reconstruction identity, download history keys and duplicate DTOs. Version persisted history keys if semantics change. `M`.
- **Acceptance criteria and verification procedure** — Verify exact matches, partial overlaps, reordered or missing segments, conflicting variants, equal content from different sources and equal names with different content. Reassess the existing `met` evidence entry.
- **Recommended disposition** — `before_release`.
- **Counterexample, mitigations, reviewer, disproof outcome** — Folding is reversible and presentation-only. Fuzzy filename matches are correctly labeled as uncertain. Specialist A confirmed those safeguards without resolving the source-identity mismatch.
- **Limitations / open questions** — The frequency of overlapping assemblies in current catalog data is unknown.

### A-F-008: React duplicate-key warnings have a plausible rule-picker source

- **Primary audit ID / related IDs** — 11 / 13, 16.
- **Type / severity / confidence / evidence class** — `validation_gap` / `P3` / `medium` / `E1` warning, `E4` attribution.
- **Affected requirements, components, platforms, maturity** — PRD-003 and rule authoring UX. `RulesReviewView.FilePicker`, App test fixtures and React reconciliation. Frontend. `implemented_unverified`.
- **Observed condition** — Parent observed duplicate keys `301` and `302`. The rule picker concatenates multiple content-type query results, removing only a match to the optional direct ID. The App fixture supplies IDs 301–303 for several distinct content types.
- **Expected condition and source** — Stable unique identities for sibling results, especially where a file is selected for a persistent policy.
- **Evidence references and reproduction steps** — A-E-023–024. After restoring the test environment, isolate the App rule-authoring test, capture the warning’s component stack and compare repeated versus realistic type-specific fixture responses.
- **Impact, likelihood/exposure and preconditions** — Test noise can hide genuine reconciliation defects. Production duplication requires overlapping results.
- **Root cause or suspected cause** — Fixture reuse and insufficient defensive deduplication. Attribution remains provisional.
- **Simplest recommended remedy** — Return type-appropriate fixture rows, deduplicate merged candidates by exact decimal ID before truncating, and fail tests on unexpected key warnings.
- **Alternatives and tradeoffs** — Use a single server-side cross-type search. This requires an API change.
- **Dependencies, migration/compatibility risks, relative effort** — Frontend test environment. `S`.
- **Acceptance criteria and verification procedure** — Reproduce the original warning with a component stack, verify its removal and assert that each candidate is rendered and selected once.
- **Recommended disposition** — `before_release`.
- **Counterexample, mitigations, reviewer, disproof outcome** — Production content-type partitions may be disjoint. Specialist A also verified that threaded file keys include their path, so assigning the warning to threaded rendering is unsupported.
- **Limitations / open questions** — Original stack output was unavailable.

### A-F-009: The completion ledger and release capability flags contradict current implementation

- **Primary audit ID / related IDs** — 51 / 01, 02, 15, 56.
- **Type / severity / confidence / evidence class** — `unexpected_gap` / `P2` / `high` / `E2`.
- **Affected requirements, components, platforms, maturity** — CFW-006, CFW-021, AID-015, MRC-011, DEP-016 and qualification reporting. Cross-platform. `mixed`.
- **Observed condition** — The amendments still describe zero requirement evidence, inactive automation, unresolved subject parsing and absent SBOM generation. Newer evidence and source contradict those descriptions. AID-015 says automatic historical crawling is missing while the scheduler implements it. MRC-011 says every open tree row is drawn despite `LongList`. PAR2 is recorded as conditionally inactive while the public repair implementation and evidence are present.
- **Expected condition and source** — The amendments and machine-readable qualification records should identify the same effective release scope and genuinely remaining work.
- **Evidence references and reproduction steps** — A-E-001–003, A-E-005, A-E-017, A-E-020–022. Compare each recorded gap with the named implementation and its acceptance artifacts. Inspect capability activation against the distributed feature set.
- **Impact, likelihood/exposure and preconditions** — Incorrect release scope, redundant implementation work, inaccurate qualification reporting and missed conditional checks.
- **Root cause or suspected cause** — Several independently maintained status sources evolve at different rates.
- **Simplest recommended remedy** — Establish one dated reconciliation inventory, update obsolete amendments and evidence gaps, activate applicable capabilities for the intended package and derive completion counts from the existing validator.
- **Alternatives and tradeoffs** — Generate a current status document entirely from machine-readable evidence plus explicit owner decisions. Higher initial effort, lower maintenance.
- **Dependencies, migration/compatibility risks, relative effort** — Parent traceability and release owners. Preserve the frozen master-plan hash. `M`.
- **Acceptance criteria and verification procedure** — Every shipped conditional feature activates corresponding checks. Every outstanding gap identifies the remaining behavior precisely. Ordinary coverage and release-gate results agree with the recorded scope.
- **Recommended disposition** — `before_dependency`.
- **Counterexample, mitigations, reviewer, disproof outcome** — Specialist A verified the newer `--release` mechanism and evidence-reference checks. They demonstrate progress but cannot correct stale prose or inactive capability flags.
- **Limitations / open questions** — If a deliberately reduced release excludes repair, document the package-level exclusion and demonstrate that the feature is unavailable there.

### A-F-010: Saved searches omit active search constraints

- **Primary audit ID / related IDs** — 56 / 01, 03, 13, 50, 51.
- **Type / severity / confidence / evidence class** — `unexpected_gap` / `P2` / `high` / `E2`.
- **Affected requirements, components, platforms, maturity** — CFW-009, PRD-003, FIC query composition. Saved views, query DTOs and browsing. All platforms. `partial`.
- **Observed condition** — Saved-search creation persists the AST, presentation and thread configuration but omits the current search phrase, selected category branch and within-group refinements. The UI warns that these will be omitted.
- **Expected condition and source** — CFW-009 describes retaining the named query, scope, filters, ordering and hierarchy. Users reopening the current search reasonably expect the same effective search constraints, evaluated against current policy.
- **Evidence references and reproduction steps** — A-E-022–023. Apply a phrase, category and group refinement together, save the search, reopen it, compare the actual request and eligible result population, then repeat after a policy change.
- **Impact, likelihood/exposure and preconditions** — Reopened results can be substantially broader, weakening repeat-search effectiveness and increasing the chance of unintended bulk selection.
- **Root cause or suspected cause** — The persisted AST does not encompass all effective client-side query inputs.
- **Simplest recommended remedy** — Persist a versioned saved-query envelope containing the supported effective refinements, with an explicit migration for existing rows.
- **Alternatives and tradeoffs** — Disable saving unsupported combinations or label the operation as saving filters only. Lower cost, reduced utility.
- **Dependencies, migration/compatibility risks, relative effort** — Saved-query compatibility, backup/restore, watches, query validation and policy-generation handling. `M`.
- **Acceptance criteria and verification procedure** — Round-trip representative combined searches, grouped and threaded views, dynamic time constraints, legacy records and changed policies. Reopening never starts an unapproved crawl.
- **Recommended disposition** — `before_release`.
- **Counterexample, mitigations, reviewer, disproof outcome** — Existing omission disclosure and saved thread configuration are positive. Specialist A verified the underlying omission remains.
- **Limitations / open questions** — If explicitly approved as a reduced saved-search scope, record the decision and change the feature’s claims accordingly.

### A-F-011: NZB import silently interprets unsupported legacy encodings as Windows-1252

- **Primary audit ID / related IDs** — 17 / 03, 14, 56.
- **Type / severity / confidence / evidence class** — `design_risk` / `P3` / `high` / `E2`.
- **Affected requirements, components, platforms, maturity** — PRD-014, CFW-007, header and interchange interpretation. Engine NZB decoder and import preview. All platforms. `partial`.
- **Observed condition** — `decode_document` strips a UTF-8 BOM, accepts valid UTF-8 and otherwise decodes the entire document as Windows-1252. It does not choose other declared legacy encodings. Header parsing separately uses encoding labels.
- **Expected condition and source** — The amendments describe non-UTF-8 NZB acceptance. Unsupported or ambiguous encodings should be recognized and disclosed before text is used in filing, grouping or matching.
- **Evidence references and reproduction steps** — A-E-004–006, A-E-018. Prepare harmless equivalent documents in UTF-8, Windows-1252 and a supported non-Western declared encoding. Compare previewed subject and sender, imported metadata and re-export.
- **Impact, likelihood/exposure and preconditions** — Incorrect display names, missed matching, mistaken grouping and corrupted textual metadata for affected imports.
- **Root cause or suspected cause** — A compatibility heuristic for common Western indexers is used as the universal fallback.
- **Simplest recommended remedy** — Define a supported encoding policy. Detect BOMs and supported declarations, preserve the deliberate UTF-8 compatibility exception and warn or reject ambiguous unsupported inputs.
- **Alternatives and tradeoffs** — Document UTF-8 and Windows-1252 as the exclusive supported inputs and provide an explicit encoding choice for legacy files.
- **Dependencies, migration/compatibility risks, relative effort** — Existing `encoding_rs` use, import preview and canonical identity preservation. `S`.
- **Acceptance criteria and verification procedure** — Test declared and misdeclared encodings, non-Western names, combining characters, malformed sequences, escaped ampersands and stable message identifiers through round-trip.
- **Recommended disposition** — `planned`.
- **Counterexample, mitigations, reviewer, disproof outcome** — Existing UTF-8 and Latin-1 compatibility cases are implemented. Specialist A found no evidence that the broader encoding claim is fulfilled.
- **Limitations / open questions** — Live corpus prevalence and the owner’s intended charset support boundary are unknown.

### A-F-012: Accessibility and frontend qualification cannot establish release conformance

- **Primary audit ID / related IDs** — 12 / 11, 51, 56.
- **Type / severity / confidence / evidence class** — `validation_gap` / `P3` / `high` / `E1`.
- **Affected requirements, components, platforms, maturity** — PRD-011 and design-system accessibility acceptance. Shared React UI, browser and WebView2. `blocked`.
- **Observed condition** — Static token contrast assertions and semantic UI tests exist. The parent’s frontend run reported 72 failures alongside unavailable local storage. The central setup stubs `matchMedia`, while App tests contain local storage fallback logic. Rendered accessibility was not measured.
- **Expected condition and source** — The design system requires keyboard and assistive-technology workflows, focus handling, actual contrast, reflow, forced colors and reduced motion across supported appearances.
- **Evidence references and reproduction steps** — A-E-020, A-E-022–025. Restore a supported deterministic test environment, execute the frontend suite, then assess menu navigation, native modals, tree focus, virtualized results, blocking and stalled loading in a real browser and WebView2.
- **Impact, likelihood/exposure and preconditions** — Accessibility regressions and ordinary interaction regressions may remain undetected. No specific contrast violation is asserted.
- **Root cause or suspected cause** — Host-version-sensitive global storage setup alongside an incomplete rendered accessibility qualification process.
- **Simplest recommended remedy** — Centralize deterministic storage setup for all test modules, document supported tooling versions, restore a clean suite and add the rendered acceptance checks already specified.
- **Alternatives and tradeoffs** — Pin a known-compatible test runtime first, followed by compatibility coverage for newer Node releases.
- **Dependencies, migration/compatibility risks, relative effort** — CI and frontend ownership, real browser and assistive-technology access. `M`.
- **Acceptance criteria and verification procedure** — Zero unexplained frontend failures and duplicate-key warnings. Exercise keyboard-only workflows, 320 CSS px reflow, zoom, reduced motion, forced colors, focus restoration, actual text/control contrast and announced pending/error transitions. Record results separately by host.
- **Recommended disposition** — `before_release`.
- **Counterexample, mitigations, reviewer, disproof outcome** — Specialist A verified real accessibility mechanisms in the implementation. Their presence supports implementation maturity but does not demonstrate rendered conformity.
- **Limitations / open questions** — Full test failure attribution requires a clean rerun. No screen reader, axe or physical browser execution occurred.

## 6. Positive assurances

### Representative workflow trace

| Workflow | Requirements | Static assurance | Remaining concern |
|---|---|---|---|
| Follow group → schedule crawl → browse during ingestion | PRD-005, AID-015/018 | Bounded automatic work, independent provider progress, manual-start handling, positional cursors and measured progress | A-F-004, A-F-005 |
| Filter → apply wildcard → negate unknown | PRD-003, FIC-009 | Escaping, ASCII-insensitive wildcard matching, SQL NULL preservation and explicit unknown handling | Non-ASCII matching expectations need documentation |
| Reconstruct → group → download to derived folder | PRD-002, CFW-017 | Prefix index separation, deterministic grouping keys, normalized companion names and safe folder handling | Real posting corpus and key-search limits unqualified |
| Select files → export NZB | PRD-014, CFW-021 | Explicit IDs, duplicate elimination, cancellable background tray and incomplete-export choice | A-F-006 |
| Hide/block → invalidate content | PRD-008, FIC-050–051 | Direct stream revocation and cache eviction, rule-based filtering and separately scoped automatic cleanup | A-F-001, A-F-002, A-F-005 |
| Set retention → prune → widen retention | SRL-023–025 | Preview, confirmation, rule recheck, cross-group safeguards and restoration of crawl eligibility | Preview is an upper bound and lacks detailed retained reasons |
| Repair damaged download | CFW-006 | Explicit repair workflow and separate `.repaired` publication | A-F-009 and blocked Rust execution |
| Choose Windows exFAT root | PRD-009, EFM-032 | Explicit warning, nonaffirmative default, cancel and retry paths | Physical drive unverified |

### Automation control inventory

All listed controls have a recognizable implementation path. This materially improves the prior F-008 condition.

| Control | Static result |
|---|---|
| `offline_mode` | Provider/network admission and scheduling checks |
| `pause_all` | Scheduler, grouping and maintenance checks |
| `optional_automation` | Master checks for multiple optional background operations |
| `auto_crawl` | Effective per-group scheduling default |
| `auto_prefetch` | Media prefetch eligibility |
| `auto_maintenance` | Daily maintenance while eligible |
| `auto_backup` | Tier A scheduling |
| `auto_backup_full` | Tier B scheduling |
| `auto_backup_cleanup` | Automatic backup retention |
| `auto_delete_on_block` | Newly blocked copy cleanup, subject to A-F-001 |
| `auto_extract` | Archive inventory inspection only, consistent with the prohibition on automatic unpacking |

The adaptive controller reduces connection counts under pressure or refusal, trials an increase and rolls back ineffective increases. The evidence inventory correctly identifies the remaining limits of per-login coordination, resource dimensions and live-provider validation.

### UX and accessibility strengths

- Consistent named panels, contextual menus and actionable error paths.
- Native dialog modality and explicit handling of layered Escape behavior.
- Masked input cut and copy suppression in the replacement text menu.
- Path-qualified tree identities and virtualization of long result lists.
- Explicit approximate-count language and separate unknown-progress presentation.
- Confirmation targeting and immutable manifest IDs for consequential bulk operations.
- A cancellable NZB tray that permits continued browsing.
- Reduced-motion styles and existing palette contrast assertions.

These are static implementation assurances backed by A-E-010–020.

## 7. Cross-domain dependencies and open questions

### Competitive reference and product scope

The following comparison uses the project's recorded historical crosswalk in `USENET_BROWSER_MASTER_PLAN_v21.md:1749–1762`. No claim is made about current competitor versions, prices or feature availability.

| Historical reference | Relevant practice | BinDiggity assessment |
|---|---|---|
| Pan | Offline reading and reversible personal rules | Appropriate fit. Resolve policy consistency and deletion consent first. |
| SABnzbd | Queue management, supplemental NZB, verification, history and provider controls | Strong direction. Improve exact selection, duplicate evidence and repair qualification. |
| NZBGet | Health and recovery evidence, explicit alternatives | PAR2 support is valuable. Preserve uncertainty and original files. |
| Easynews | Visual selection, saved searches and media workflows | Local browsing is useful. Saved-search fidelity and large-list stability need closure. |
| NZBHydra2 | Duplicate comparison | Independent identity facts are valuable. Improve multipart equivalence without adding remote aggregation. |
| NewsLeecher | Monitoring and discovery | Local watches align with the product. Remote global search and unattended acquisition have no demonstrated requirement here. |

**Scope optimization.** Consolidating export handling, policy eligibility and pending-state coordination offers higher immediate product value than adding another downloader integration, another presentation mode or a new catalog backend. The existing measured decision to leave the hybrid cold store disconnected is reasonable within the stated benchmark limitations. Production utilization data cannot establish whether any individual view or feature is underused.

### Completion inventory

| Category | Current assessment |
|---|---|
| Recorded mandatory evidence | 32 met, 61 partial, 303 none |
| Previously missing product features | Significant implementation progress, incomplete qualification |
| Intentional conditional exclusions | Hardware acceleration, watched inbox, ZIP export and classifier capabilities remain inactive in the matrix |
| Conditional status discrepancy | PAR2 implementation and evidence exist despite inactive capability flag |
| External handoff | Configured integration intentionally absent. Mandatory fallback and local-ownership semantics remain applicable |
| Catalog scale | Synthetic evidence extends to 100 million articles for selected workloads, with thread expansion to 10 million. Billion-scale and mixed-load qualification remain outstanding |
| Media | Color profiles, unsupported formats, some remote video conversion and subtitle cases remain documented gaps |
| Retention | Age-based policies implemented. Size-based controls, detailed keep reasons and recovery provenance remain partial |
| Provider behavior | Multi-provider simulation exists. Live coverage, shared-login coordination and adaptive tuning remain unverified |
| Release readiness | Signing, real deployment validation and complete mandatory evidence remain unresolved |

### Decisions for the parent and domain owners

1. **Policy and deletion owners** should settle explicit keep versus inherited automation and reconcile FIC-051 with the amendments.
2. **Catalog and query owners** should provide a shared member-eligibility implementation and define branch completeness during retained-position refresh.
3. **Authentication and export owners** should establish the final publication boundary for long exports and an archive-password disclosure policy.
4. **Reconstruction owners** should define exact multipart source equality and its relationship to duplicate-history keys.
5. **Release and traceability owners** should reconcile active capabilities, evidence inventories and stale amendments before treating status counts as release claims.
6. **Product owners** should decide whether partial saved-query restoration is an approved scope reduction and specify the supported legacy character sets.

## 8. Missing checks and blockers

| Check | Status | Required follow-up |
|---|---|---|
| Complete Rust workspace tests | `blocked` | Resolve host paging-file and MSVC PDB limits. Execute the complete baseline suite on a qualified host. |
| Frontend suite | `blocked` | Establish deterministic storage globals and rerun all 545 reported tests. Separate environmental failures from remaining product defects. |
| React duplicate keys | `partial` | Capture the stack and isolate the rule-picker fixture hypothesis. |
| Policy and destructive-action matrices | `implemented_unverified` | Exercise predicates, exemptions, automatic cleanup overrides, modified files and concurrent changes in disposable fixtures. |
| Active-crawl pagination and selection | `implemented_unverified` | Verify ten or more pages, reordered branches, off-top selection, stable IDs, pending counts and policy changes. |
| Long-running export authorization | `implemented_unverified` | Exercise revocation during assembly, cancellation, incomplete approvals and password-bearing documents. |
| Accessibility qualification | `blocked` | Browser and WebView2 keyboard, screen reader, contrast, zoom, reduced motion and forced-colors assessment. |
| Real provider and deployment | `blocked` | Validate decoding, scan cadence, provider limits, shared accounts and representative catalog scale. |
| Physical exFAT consent | `blocked` | Exercise Yes, No and Cancel on an actual supported drive, including subsequent reopen. |
| Live competitive and utilization assessment | `unknown` | Obtain authorized current research and representative usability data if required for product decisions. |

**Handoff conclusion.** Prioritize A-F-001, A-F-002 and A-F-006 before release qualification. Resolve A-F-003 through A-F-005 alongside the active browsing and scheduler work. Reconcile A-F-009 before using completion metrics to approve the release scope.

No remediation was performed. All findings are submitted for parent reconciliation at the requested baseline.