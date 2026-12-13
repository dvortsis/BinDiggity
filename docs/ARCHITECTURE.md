# Architecture Contract Index

Authoritative architecture: [USENET_BROWSER_MASTER_PLAN_v21.md](specifications/USENET_BROWSER_MASTER_PLAN_v21.md) (§2–§4, §10, §17).

## Topology
- **Local-first modular monolith** (`crates/engine`) with one engine per private storage root (`engine.lock` OS exclusivity).
- **Unified Interface:** One React/TypeScript frontend (`frontend/`) over one authenticated HTTP/SSE/Range API (`crates/server`) shared identically by Windows Tauri/WebView2 (`crates/desktop`) and Docker/Unraid WebUI.
- **Mandatory Trust Boundary:** Untrusted media decoding executes in `crates/media-worker` under OS-enforced process/network/FS confinement (`AppContainer` + `JobObject` on Windows; `Landlock` + `seccomp-bpf` + `RLIMIT_*` + `PR_SET_PDEATHSIG` on Linux).

## Versioned Semantic Contracts vs Operational Defaults
- **Immutable `semantic_version: 1` contracts (NEVER runtime switches):**
  - 3-valued `UNKNOWN` propagation (`TRUE`/`FALSE`/`UNKNOWN`; `NOT UNKNOWN == UNKNOWN`).
  - Nonempty `ALL` and correlated `ANY(A AND B)` over eligible population `E`.
  - Known-empty `NONE` (`TRUE` only when collection is known-empty, `UNKNOWN` when incomplete).
  - Set gate `G` vs explicit member selector `Q`, and hierarchy refinement without requalification (`FIC-040..042`).
  - Typed entity/occurrence identities (`FileId`, `SetId`, `MembershipId`, `LocalCopyId`, `ArticleId`, `EpochId`) serialized as 64-bit decimal strings (`FIC-001`, `FIC-037`).
  - Frozen server-side manifests (`FIC-016`, `FIC-044`) and operation-specific policy matrix (`FIC-024..028`, `FIC-050`).
- **Configurable operational defaults (`PROPOSED_DEFAULT`):** Cache size caps/TTLs, connection limits, scan cadence, prefetch caps, resource profiles, backup schedules, UI density, end-of-set behavior.
