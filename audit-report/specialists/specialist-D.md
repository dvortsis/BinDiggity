# Specialist D report: security, supply chain, governance, docs, portability, deployment, upgrades, operations, cost, licensing

## 1. Baseline and method

- **Baseline:** `/home/user/BinDiggity`, commit `1744f77` (branch `claude/project-thread-x3qs1z` == `main`), audit AUD-2026-12-22.
- **Execution mode:** active development / late pre-release.
- **Assigned audit IDs:** 07, 29, 31, 32, 33, 34, 36, 37, 38, 39.
- **Method:** static review only (Read/grep/python3 inspection). No cargo, npm, docker, git-mutating or network commands were run. No file was modified other than this report.
- **Parent evidence reused (not rerun):** `/tmp/audit/npm_audit.json`, `/tmp/audit/lock.log`, `/tmp/audit/trace.log`, `/tmp/audit/fe_build.log`, `/tmp/audit/fe_test.log`. The background `cargo test` log (`/tmp/audit/test.log`) was still compiling when read, so no Rust test result is cited here.
- **Evidence classes:** every finding below is E2 (verified static) unless marked otherwise. Nothing here is E1 (reproduced).

### Scope inspected

`crates/server/src/{auth.rs,lib.rs,static_ui.rs}` in full; `api.rs` router, middleware, auth, media and provider handlers; `range.rs` header code; `crates/desktop/src/{main.rs,lib.rs,worker_broker.rs,worker_linux.rs,container_fs.rs}` in full, `worker_windows.rs` by targeted grep; `crates/media-worker/src/*` in full; `crates/engine/src/storage/credentials.rs` (lines 1-330), `private_root.rs` and `storage/mod.rs` by targeted read; `crates/engine/src/nntp/mod.rs` TLS, STARTTLS and AUTHINFO paths; `crates/engine/src/catalog/repository.rs` migration runner; `Dockerfile`, both Compose files, `packaging/**`, `deny.toml`, `scripts/audit_lockfiles.py`, `.github/workflows/ci.yml`, `Cargo.toml`, crate manifests, `Cargo.lock` and `package-lock.json` (parsed), `docs/{SECURITY_MODEL,DEPLOYMENT,DEVELOPMENT_RULES}.md`, `AGENTS.md`, master plan §13 and line 1036, `docs/requirements/registry.yaml` (SEC/DEP families), `docs/orchestration/{blockers.json,checkpoint.md}`, `docs/acceptance/QUALIFICATION_REPORT.md` (head).

### Exclusions and limits

- `crates/cold-store/cpp/contained_fs.cc` was only skimmed (version `static_assert`, deny path). Its containment logic is not reviewed here.
- `worker_windows.rs`, `windows_acl.rs`, `ntfs_hardlink.rs` were checked by grep only; Windows runtime behaviour is unverified (Linux audit host).
- Parser internals (NZB, archives, yEnc, XZVER) were checked only for the presence of size bounds.
- GitHub remote settings (branch protection, required checks, secret scanning) are not accessible: E5.
- No live advisory database was queried for the 221 Cargo packages; only the parent's npm audit output was available.

## 2. Summary

The request-level security design is sound and consistently applied: every route authenticates, every state-changing route is CSRF- and Origin-checked, untrusted media is served as an attachment under a sandbox CSP, NNTP TLS validation is never weakened, and the media worker sandbox fails closed. I found no exploitable authentication bypass, path traversal or credential leak.

The material weaknesses are around that core rather than in it:

1. **Docker login has no brute-force throttle and sessions never expire** (D-01, D-02). Both are explicit master-plan controls.
2. **Provider credentials are stored in plaintext on Linux/Docker**, while the security contract says a Docker key-file unlock exists (D-03).
3. **CI only runs on Windows.** The Linux sandbox, the container filesystem checks and the Docker image, which are the product's primary deployment, are never built or tested by CI. CI also runs no vulnerability scan (D-04, D-05).
4. **The Unraid template pulls from an image namespace the repository owner does not appear to control**, with a `:latest` tag and no publishing workflow (D-08).
5. **The server has no logging.** `tracing` events go nowhere and there is no startup banner, version string or failed-login record (D-11).
6. **Several authoritative documents describe controls that are not implemented** (D-12).

Counts: 0 critical, 0 high, 9 medium, 8 low. Three items are planned work and are not counted as defects.

## 3. Per-area coverage

| ID | Area | Applicability | Maturity | Disposition | Key evidence | Findings |
|---|---|---|---|---|---|---|
| 07 | Security and privacy | Applicable | Implemented; Windows native shell not built | Reviewed, findings recorded | `auth.rs`, `api.rs:180-309,2087-2102`, `static_ui.rs`, `range.rs:178-209`, `credentials.rs`, `nntp/mod.rs:125-260`, `media-worker/src/*` | D-01, D-02, D-03, D-15 |
| 29 | Dependency and supply chain | Applicable | Lockfiles and licence audit in place; no advisory scan, SBOM or digest pins | Reviewed, findings recorded | `ci.yml`, `deny.toml`, `audit_lockfiles.py`, `Cargo.lock`, `npm_audit.json`, `Dockerfile:1,8,18` | D-05, D-06, D-07 |
| 31 | Workflow and governance | Applicable | Local gates defined; CI partial | Partially reviewed (remote branch protection is E5) | `ci.yml`, `DEVELOPMENT_RULES.md`, `git log` (55 commits, no tags) | D-04, D-05 |
| 32 | Documentation | Applicable | Operator guide good; several stale or aspirational statements | Reviewed, findings recorded | `DEPLOYMENT.md`, `SECURITY_MODEL.md`, `AGENTS.md`, `QUALIFICATION_REPORT.md` | D-10, D-12 |
| 33 | Portability | Applicable | Windows x64 and Linux x86-64 implemented; others unsupported | Reviewed, findings recorded | cfg survey (66 `windows`, 55 `unix`, 9 `linux`), `desktop/src/lib.rs:5-7`, `main.rs:185-189`, `linux.rs:92-97` | D-14 |
| 34 | Deployment and packaging | Applicable | Docker image and Compose implemented; Unraid template draft; Windows installer not started | Reviewed, findings recorded | `Dockerfile`, Compose files, `bindiggity.xml`, `packaging/windows/README.md` | D-08, D-09, D-10 |
| 36 | Updates and migrations | Applicable | Migration runner implemented; no update mechanism | Reviewed, findings recorded | `repository.rs:540-666`, `lifecycle.rs:24,728` | D-13 |
| 37 | Operations and supportability | Applicable | Health check and diagnostics API exist; no logs | Reviewed, findings recorded | `Cargo.lock` (no subscriber), `worker.rs:446,456,567`, `main.rs:209-254` | D-09, D-11 |
| 38 | Cost and efficiency | Applicable (self-hosted, no paid services) | n/a | Reviewed, findings recorded (minor) | `du`: `docs/assets` 130 MB, `.git` 121 MB; `.dockerignore`; `nntp/mod.rs:140` | D-16 |
| 39 | Legal and licensing | Applicable | Licence allowlist enforced; distribution licence open (DEC-001) | Partially reviewed (no legal opinion; DEC-001 open) | `Cargo.toml:17`, `deny.toml:6-20`, `audit_lockfiles.py:93-125`, `git ls-files` | D-07 |

## 4. Findings

### D-01: Docker password login has no failure throttling or lockout
- Primary audit ID / related IDs: 07 / 37
- Type / severity / confidence / evidence class: Security/privacy risk / Medium (P2) / high / E2
- Affected requirements, components, platforms and implementation maturity: master plan §13.1 "rate limits" (line 719); SEC-001, SEC-005. `crates/server` Docker mode. Implemented.
- Observed condition: the only limit on `POST /api/v1/auth/login` is a semaphore of four concurrent verifications (`crates/server/src/auth.rs:14`, `:376-384`). A failed attempt returns 401 immediately with no delay, counter or lockout (`auth.rs:401-406`). Failures are not logged (see D-11).
- Expected condition and source of expectation: plan line 719 lists rate limits among required Frontend/API controls.
- Evidence references and reproduction steps: read `login_docker` at `auth.rs:350-420`. Not exercised.
- Impact, likelihood/exposure and preconditions: an attacker who can reach the HTTPS hostname and sends the right `Host` and `Origin` can guess continuously at four parallel Argon2 verifications. With the default parameters (19 MiB, t=2) that is on the order of a hundred or more guesses per second (E4, not measured). A weak admin password would fall. Each guess also costs the host 19 MiB and CPU, so it doubles as a load vector. Exposure depends on whether the proxy is internet-facing.
- Root cause or suspected cause: concurrency cap was treated as the rate limit.
- Simplest recommended remedy: add a global failure limiter to `AuthManager` (single owner account, so per-IP state is unnecessary and the proxy hides client IPs anyway). Keep `consecutive_failures: u32` and `locked_until: Instant` in `AuthInner`. Before acquiring the permit, return 429 `login_throttled` with `Retry-After` if `now < locked_until`. On failure, increment and set `locked_until = now + min(2^(n-3), 60) s` once `n >= 3`. On success, reset both.
- Alternatives and tradeoffs: per-source-IP limiting needs trusted `X-Forwarded-For` handling, which the server deliberately does not have. A global limiter lets an attacker delay the owner's login by up to 60 s; that is acceptable for a single-user tool.
- Dependencies, migration/compatibility risks, relative effort: none; S.
- Acceptance criteria and verification procedure: unit test: five wrong passwords, then a correct one inside the window is refused with 429; after the window it succeeds and resets the counter. Frontend shows the throttle message.
- Recommended disposition: fix now.
- Limitations / open questions: guess rate is an estimate.

### D-02: Sessions never expire and the session table is unbounded
- Primary audit ID / related IDs: 07
- Type / severity / confidence / evidence class: Security/privacy risk / Medium (P2) / high / E2
- Affected requirements, components, platforms and implementation maturity: master plan §13.1 "expiration/revocation" (line 725); SEC-008. `crates/server`, both modes. Implemented.
- Observed condition: `SessionInfo` holds only `token` and `csrf_token` (`auth.rs:32-35`). Sessions are inserted on login/bootstrap (`auth.rs:344-346`, `:416-418`) and removed only by logout (`auth.rs:458-464`). `authenticate` checks presence only (`auth.rs:431-439`). The cookie carries no `Max-Age` or `Expires` (`auth.rs:487-496`). There is no cap on the number of sessions.
- Expected condition and source of expectation: plan line 725 requires expiration for remote HTTPS sessions.
- Evidence references: as above.
- Impact, likelihood/exposure and preconditions: a stolen or forgotten session (shared computer, browser profile copy) stays valid until the container restarts. Each successful login adds a permanent map entry. Likelihood is low for a single owner; impact is full account access.
- Root cause: expiry not implemented.
- Simplest recommended remedy: add `created: Instant` and `last_seen: Instant` to the stored session. In `authenticate`, reject and remove a session older than an absolute limit (suggest 30 days) or idle longer than a limit (suggest 7 days), and bump `last_seen` (take the write lock only when the stored value is more than a minute old). Cap the table at a small number (suggest 16) and evict the oldest on insert. Fire the revocation channel on eviction so open streams stop.
- Alternatives and tradeoffs: adding `Max-Age` to the cookie alone does not protect against a stolen token; server-side expiry is the control.
- Dependencies, migration/compatibility risks, relative effort: the limits are operational defaults and belong with DEC-002; S.
- Acceptance criteria and verification procedure: unit tests with an injectable clock for idle expiry, absolute expiry and eviction; SSE and range streams end when their session is evicted.
- Recommended disposition: fix now (values subject to DEC-002).
- Limitations / open questions: loopback mode issues one session per process start (one-time nonce), so only the Docker mode is materially affected.

### D-03: Provider credentials are stored in plaintext on Linux/Docker; the documented key-file unlock does not exist
- Primary audit ID / related IDs: 07 / 32
- Type / severity / confidence / evidence class: Unexpected gap + security/privacy risk / Medium (P2) / high / E2
- Affected requirements, components, platforms and implementation maturity: master plan §13.2 (line 729): "recoverable provider secrets need authenticated encryption or OS-backed protection... Docker supports manual unlock or unattended restart using separately protected secret/key file mount". `crates/engine/src/storage/credentials.rs`, Linux only.
- Observed condition: the vault is `runtime/provider_credentials.json` (`credentials.rs:20`). DPAPI wrapping is applied only under `#[cfg(windows)]` (`credentials.rs:184-185`, `:236-237`). On Linux the serialized JSON, including `username` and `password`, is written as-is (`credentials.rs:235-248`). Protection is the 0600 file in the 0700 root (`private_root.rs:338-348`). `docs/SECURITY_MODEL.md:19` states "Windows DPAPI ... or Docker key-file unlock (`credentials_locked_reentry_required` graceful degradation on mismatch)". No such identifier or key-file handling exists in `crates/` (grep for `credentials_locked_reentry`, `key_file`, `KEY_FILE` returns nothing).
- Expected condition and source of expectation: plan line 729 and `SECURITY_MODEL.md:19`.
- Evidence references: as above.
- Impact, likelihood/exposure and preconditions: anyone who can read the data volume (host root, a backup of appdata, another container given the same path, a discarded disk) obtains the Usenet provider username and password. Unraid appdata backups commonly copy this directory verbatim. The docs lead an operator to believe the file is encrypted.
- Root cause: Linux branch of the vault was never given an encryption layer; the doc describes the intended design.
- Simplest recommended remedy: two steps.
  1. Now: correct `SECURITY_MODEL.md:19` and add a sentence to `DEPLOYMENT.md` saying that on Docker the vault is protected by file permissions only, and that `BINDIGGITY_PROVIDER_CREDENTIALS_FILE` (a read-only mounted secret) keeps credentials off the data volume.
  2. Before release: add optional `BINDIGGITY_CREDENTIAL_KEY_FILE` (32 random bytes, mounted read-only). When set, seal the vault with an AEAD (ChaCha20-Poly1305 or AES-256-GCM via `aws-lc-rs`, which is already in `Cargo.lock`), with a version byte, a random nonce and the root UUID as associated data. On decrypt failure report `credentials_locked` (the existing path at `credentials.rs:196-203` already degrades this way).
- Alternatives and tradeoffs: a key file on the same host protects backups and the data volume, not a compromised host; the plan already says to distinguish those. Requiring the key file would break existing installs, so keep it optional with a visible "unencrypted" status in the providers response.
- Dependencies, migration/compatibility risks, relative effort: step 1 XS. Step 2 M; needs a one-way migration of an existing plaintext vault and a direct `aws-lc-rs` (or `chacha20poly1305`) dependency, which is an ADR-001 dependency decision.
- Acceptance criteria and verification procedure: with a key file, the on-disk vault contains no plaintext username; a wrong key yields `credentials_locked` and no outbound AUTHINFO; without a key file behaviour is unchanged and the API reports the unencrypted state.
- Recommended disposition: step 1 fix now; step 2 before release (decision required on dependency).
- Limitations / open questions: Windows DPAPI path not exercised on this host.

### D-04: CI runs only on Windows, so the Linux sandbox and the Docker image are never built or tested
- Primary audit ID / related IDs: 31 / 29, 33, 34
- Type / severity / confidence / evidence class: Validation gap / Medium (P2) / high / E2
- Affected requirements, components, platforms and implementation maturity: `DEVELOPMENT_RULES.md:5` quality gates; plan line 1036 (qualify Docker Linux x86-64). `.github/workflows/ci.yml`.
- Observed condition: the single job has `runs-on: windows-latest` (`ci.yml:9`). Code compiled only on Linux is therefore never checked by CI: `crates/media-worker/src/linux.rs` (Landlock + seccomp), `crates/desktop/src/{worker_linux.rs,container_fs.rs}`, and 55 `#[cfg(unix)]` blocks. No step builds the `Dockerfile`. `cargo clippy` and `cargo test` run without `--locked` (`ci.yml:17-18`), so a stale `Cargo.lock` would be silently re-resolved in CI. The workflow has no `permissions:` block.
- Expected condition and source of expectation: the primary shipping artifact is the Linux container; gates should cover it. The checkpoint records manual Linux runs, which shows the need is recognised but not automated.
- Evidence references: `ci.yml:1-30`; cfg survey in section 3.
- Impact, likelihood/exposure and preconditions: a change that breaks the seccomp allowlist, the Landlock call or the Dockerfile merges green. Sandbox regressions fail closed (thumbnails stop), so the impact is functional rather than a silent security hole, but it reaches users.
- Root cause: CI was written during Windows-first development.
- Simplest recommended remedy: add a second job on `ubuntu-24.04` running `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked --workspace` (apt-install `cmake clang libclang-dev g++ pkg-config`, matching `Dockerfile:10`), and a third job running `docker build .`. Add `--locked` to the Windows steps. Add top-level `permissions: contents: read`.
- Alternatives and tradeoffs: a matrix job is shorter but the Linux job needs extra packages; separate jobs are clearer. RocksDB compile time is several minutes per job; add `Swatinem/rust-cache` pinned by SHA if that matters.
- Dependencies, migration/compatibility risks, relative effort: the sandbox tests need Landlock on the runner kernel (GitHub Ubuntu runners have it; verify on first run). S.
- Acceptance criteria and verification procedure: a PR that removes `SYS_futex` from `linux.rs` fails CI; a PR that breaks the Dockerfile fails CI.
- Recommended disposition: fix now.
- Limitations / open questions: branch protection and required checks on GitHub could not be inspected (E5).

### D-05: No vulnerability scanning in CI; `deny.toml` is never consumed by cargo-deny; actions and tools are partly unpinned
- Primary audit ID / related IDs: 29 / 31
- Type / severity / confidence / evidence class: Validation gap / Medium (P2) / high / E2
- Affected requirements, components, platforms and implementation maturity: plan line 723 "Qualified pinned dependencies"; DEP-003, DEP-015, DEP-018.
- Observed condition:
  - `deny.toml` has an `[advisories]` section (`deny.toml:2-4`), but nothing runs `cargo deny`. The only consumer is `scripts/audit_lockfiles.py`, which reads the licence allowlist, the ban list and the source policy (`audit_lockfiles.py:145-164`). It performs no advisory lookup. No `cargo audit` or `npm audit` step exists (`ci.yml`).
  - `dtolnay/rust-toolchain@master` is a moving branch (`ci.yml:12`), while the other two actions are SHA-pinned (`ci.yml:11,19`). `pip install pyyaml` is unversioned (`ci.yml:22`).
  - There is no Dependabot or Renovate configuration (`.github/` contains only `workflows/`).
  - Base images are tag-pinned, not digest-pinned: `node:22-bookworm-slim`, `rust:1.99.1-bookworm`, `debian:bookworm-slim` (`Dockerfile:1,8,18`).
- Expected condition and source of expectation: plan line 723; `deny.toml` header says it is the cargo-deny policy for ADR-001.
- Impact, likelihood/exposure and preconditions: a published advisory against any of 221 Cargo packages (TLS, image decoders, RocksDB, SQLite) would not be noticed. The image decoders process hostile input by design, so decoder CVEs matter here even with the sandbox. A compromised `rust-toolchain` branch would run in CI with the default token.
- Root cause: custom lockfile script covered licences and bans; advisories were left out.
- Simplest recommended remedy: in the new Linux job add `EmbarkStudios/cargo-deny-action` (SHA-pinned) with `command: check advisories bans licenses sources`, and `npm audit --omit=dev --audit-level=high` in `frontend/`. Replace `dtolnay/rust-toolchain@master` with a commit SHA (the toolchain is already fixed by `rust-toolchain.toml`, so `rustup show` alone would also work). Pin `pyyaml==<version>`. Add `.github/dependabot.yml` for `cargo`, `npm` (directory `/frontend`), `github-actions` and `docker`, weekly.
- Alternatives and tradeoffs: digest-pinning base images gives reproducibility but needs Dependabot to keep security patches flowing; adopt both together or neither.
- Dependencies, migration/compatibility risks, relative effort: the first cargo-deny run may surface licence expressions the custom script special-cases (`libsqlite3-sys`, workspace `UNLICENSED`); add `[licenses.private] ignore = true` and a clarify entry. S.
- Acceptance criteria and verification procedure: CI fails on a deliberately added crate with a known RustSec advisory; all `uses:` lines are 40-hex SHAs.
- Recommended disposition: fix now.
- Limitations / open questions: I did not query RustSec for the current lockfile, so whether any advisory applies today is unknown (E5).

### D-06: Five npm advisories in the development toolchain (not shipped)
- Primary audit ID / related IDs: 29
- Type / severity / confidence / evidence class: Security/privacy risk / Low (P3) / medium / E2 for presence, E4 for reachability
- Affected requirements, components, platforms and implementation maturity: `frontend/package.json` devDependencies.
- Observed condition: `/tmp/audit/npm_audit.json` reports 2 critical (`vitest` 3.2.7, `tinypool`), 2 high (`jsdom` 26.1.0, `parse5`) and 1 moderate (`@vitest/mocker`). All are dev-only: the runtime dependencies are only `react` and `react-dom` (`frontend/package.json:11-14`), and the image copies only `frontend/dist` (`Dockerfile:22`).
- Expected condition and source of expectation: DEP-003.
- Impact, likelihood/exposure and preconditions: none for deployed users. Exposure is to developer and CI machines running `npm test` or the Vitest dev server. The advisories concern mock registration, file reads through the mocker and worker-option prototype pollution; `vitest run` over local test files does not obviously reach them (E4).
- Simplest recommended remedy: upgrade `vitest` to the fixed major (audit suggests 5.1.2) and `jsdom` to 31.x; both are semver-major, so rerun the 158 tests. Then gate CI on `npm audit --omit=dev` (D-05) so dev-only noise does not block releases.
- Dependencies, migration/compatibility risks, relative effort: Vitest major upgrades change config defaults; S to M.
- Acceptance criteria and verification procedure: `npm audit` reports zero high or critical; `npm test` still passes 158/158.
- Recommended disposition: before release.
- Limitations / open questions: reachability not demonstrated either way.

### D-07: No SBOM and no third-party notices for the distributed binaries and image
- Primary audit ID / related IDs: 39 / 29
- Type / severity / confidence / evidence class: Unexpected gap / Medium (P2) / high / E2
- Affected requirements, components, platforms and implementation maturity: DEP-016 "SBOM" (`registry.yaml:2277`), DEP-004; plan line 723. Release packaging.
- Observed condition: no SBOM is generated anywhere (no `cyclonedx`, `sbom` or `cargo-about` reference in `scripts/`, `.github/` or `docs/`). The repository has no `LICENSE`, `NOTICE` or `THIRD_PARTY` file (`git ls-files` shows none). The image and Windows binaries statically link RocksDB 11.8.1, LZ4, Zstandard, SQLite, aws-lc and about 200 Rust crates, and the UI bundles React. Their licences (Apache-2.0, BSD, MIT, ISC and others on the allowlist in `deny.toml:8-19`) require the licence text or attribution to accompany binary distribution. Separately, only `crates/cold-store/Cargo.toml` inherits `license.workspace`; the other five crates have no licence field, and `UNLICENSED` (`Cargo.toml:17`) is an npm convention rather than an SPDX identifier.
- Expected condition and source of expectation: DEP-016; upstream licence terms.
- Impact, likelihood/exposure and preconditions: publishing the image or a Windows package without notices would breach attribution terms of bundled components. No impact while nothing is distributed.
- Root cause: release packaging has not started; the project's own licence is the open decision DEC-001 (not re-reported here).
- Simplest recommended remedy: generate notices and an SBOM at build time rather than by hand. Add `cargo about generate` (with a small `about.toml` reusing the `deny.toml` allowlist) to produce `THIRD_PARTY_NOTICES.html`, copy it to `/app/` in the Dockerfile and expose it from the UI's About view. Add `cargo cyclonedx` and `npm sbom --omit=dev` output as CI artifacts. Add `publish = false` to `[workspace.package]` consumers and make every crate inherit `license.workspace`.
- Alternatives and tradeoffs: `cargo-about` does not see the C/C++ sources vendored inside `librocksdb-sys`, `lz4-sys`, `zstd-sys`, `libsqlite3-sys` and `aws-lc-sys`; add those five upstream licence texts by hand in `about.toml`.
- Dependencies, migration/compatibility risks, relative effort: independent of DEC-001 for third-party notices; M.
- Acceptance criteria and verification procedure: the image contains a notices file listing every package in `Cargo.lock` plus the vendored C/C++ libraries; CI uploads an SBOM for Rust and npm.
- Recommended disposition: before release.
- Limitations / open questions: this is an engineering observation, not legal advice. Provenance and licence of the 130 MB of raster branding art in `docs/assets/branding` are not recorded in the repository (its README describes contents only) and should be confirmed by the owner.

### D-08: Unraid template points at an image namespace that does not match the repository owner, uses `:latest`, and cannot be reached by a containerised reverse proxy
- Primary audit ID / related IDs: 34 / 07, 29
- Type / severity / confidence / evidence class: Defect + security/privacy risk / Medium (P2) / medium / E2 (E4 for namespace ownership)
- Affected requirements, components, platforms and implementation maturity: SEC-023 artifact verification; plan line 1036 (qualify Unraid deployment). `packaging/unraid/bindiggity.xml`. Draft.
- Observed condition:
  - `<Repository>ghcr.io/bindiggity/bindiggity:latest</Repository>` (`bindiggity.xml:4`). The git remotes are `github.com/dvortsis/BinDiggity`, and there is no workflow that builds or pushes any image. Whether the `bindiggity` GitHub namespace belongs to the owner is unknown.
  - `--publish=127.0.0.1:8080:8080` in `ExtraParams` (`bindiggity.xml:7`). On Unraid the usual reverse proxies (SWAG, Nginx Proxy Manager) are themselves bridge-network containers and cannot reach the host's loopback address.
  - No `BINDIGGITY_PUBLIC_PORT` entry, although Unraid proxies are often on a non-443 port and the server then rejects every request with `host_mismatch` (`auth.rs:232-236`, `:266-271`).
  - The data-root entry does not say the directory must be owned by UID 10001 with mode 0700 (`bindiggity.xml:9`); Unraid creates appdata as `nobody:users`, and startup then fails the 0700/owner check (`container_fs.rs:18-24`).
  - No `WebUI`, `Icon`, `Support` or `Project` elements.
- Expected condition and source of expectation: a template that installs the owner's image and works with the documented proxy topology.
- Impact, likelihood/exposure and preconditions: if the template is shared before the namespace is secured, whoever registers it controls what Unraid users pull, and `:latest` gives them every future pull too. Independently, a user following the template gets a container no proxy can reach.
- Root cause: template written ahead of a publishing pipeline.
- Simplest recommended remedy: change the repository to the owner's namespace with a version tag (`ghcr.io/dvortsis/bindiggity:0.1.0`) or mark the template clearly as "local build only" until a release workflow exists. Replace the loopback publish with a normal `<Config Type="Port">` (default 8080) and state in the overview that the port must be firewalled to the proxy, or document attaching the container to the proxy's custom Docker network with no published port. Add `BINDIGGITY_PUBLIC_PORT` (advanced, optional) and the UID/mode requirement to the data-root description. Add `Support` and `Project` URLs.
- Alternatives and tradeoffs: publishing the port on the LAN exposes plain HTTP to the LAN. Authentication is still mandatory and cookies are `Secure`, so login only works through the HTTPS proxy, but the custom-network option is tighter.
- Dependencies, migration/compatibility risks, relative effort: needs D-09 (empty `PUBLIC_PORT`) fixed first; a release workflow is planned work; S.
- Acceptance criteria and verification procedure: template installs on an Unraid test host behind SWAG on port 443 and on a non-default port; image reference resolves to an owner-controlled registry path.
- Recommended disposition: fix now (template text); image publication is planned work.
- Limitations / open questions: no Unraid host available (known external blocker); namespace ownership needs the owner's confirmation.

### D-09: Deployment rough edges: empty `BINDIGGITY_PUBLIC_PORT` is fatal, Compose has no restart policy
- Primary audit ID / related IDs: 34 / 37
- Type / severity / confidence / evidence class: Defect / Low (P3) / high / E2
- Affected requirements, components, platforms and implementation maturity: `crates/desktop/src/main.rs`, both Compose files.
- Observed condition:
  - `public_port()` returns an error for an empty string (`main.rs:92-102`: the `Ok(value) if !value.is_empty()` guard falls through to `Err`). Unraid passes unfilled variables as empty strings, a case the code already handles for `BINDIGGITY_COLD_ROOT` (`server/src/lib.rs:28-34`). A `.env` line `BINDIGGITY_PUBLIC_PORT=` has the same effect.
  - Neither `docker-compose.yml` nor `packaging/docker/compose.yml` sets `restart:`, so the service does not come back after a host reboot or a crash. Neither sets `pids_limit` or a memory limit, although the default RocksDB budget assumes an 8 GiB host (`DEPLOYMENT.md:43-46`).
- Expected condition and source of expectation: consistent empty-variable handling; plan §13.2 speaks of "unattended restart".
- Impact, likelihood/exposure and preconditions: confusing startup failure on Unraid once the variable is added to the template (D-08); service stays down after reboot on plain Compose installs.
- Simplest recommended remedy: in `public_port()` treat `Ok("")` like `NotPresent` (return `Ok(None)`). Add `restart: unless-stopped` and `pids_limit: 256` to both Compose services.
- Dependencies, migration/compatibility risks, relative effort: none; XS.
- Acceptance criteria and verification procedure: unit test for empty value; `docker compose config` shows the restart policy.
- Recommended disposition: fix now.
- Limitations / open questions: none.

### D-10: No documented or built-in way to create the required Argon2id admin hash
- Primary audit ID / related IDs: 34 / 32
- Type / severity / confidence / evidence class: Unexpected gap / Low (P3) / high / E2
- Affected requirements, components, platforms and implementation maturity: Docker and Unraid first-run.
- Observed condition: `DEPLOYMENT.md:8` says "Provision an Argon2id PHC password hash" and gives no command. The binary has no hashing subcommand: `main.rs:193-207` recognises only `--healthcheck` (and `--pick-root` on Windows). The server-side function already exists (`server/src/lib.rs:44-55`) but is reachable only through `BINDIGGITY_ADMIN_PASSWORD_FILE`. The accepted-but-undocumented `BINDIGGITY_ADMIN_PASSWORD_HASH` environment variable (`main.rs:44-48`) is not in the settings table (`DEPLOYMENT.md:77-82`).
- Expected condition and source of expectation: a clean install should be possible from the guide alone.
- Impact, likelihood/exposure and preconditions: operators improvise with third-party tools or fall back to the plaintext password file.
- Simplest recommended remedy: add `bindiggity-app --hash-password` that reads one line from stdin, calls `hash_admin_password` and prints the PHC string. Document it as `docker run --rm -i <image> --hash-password < pw.txt > admin.hash`. Either document `BINDIGGITY_ADMIN_PASSWORD_HASH` or remove it.
- Dependencies, migration/compatibility risks, relative effort: none; XS.
- Acceptance criteria and verification procedure: output passes `validate_admin_hash`; documented command works with the read-only, cap-dropped image.
- Recommended disposition: fix now.
- Limitations / open questions: none.

### D-11: The server has no logging: `tracing` events are discarded and nothing records startup, version or failed logins
- Primary audit ID / related IDs: 37 / 07
- Type / severity / confidence / evidence class: Unexpected gap / Medium (P2) / high / E2
- Affected requirements, components, platforms and implementation maturity: plan §13.3 root layout includes `logs/` (`private_root.rs:20` creates it); SEC-024 explicit diagnostics. All platforms.
- Observed condition: `tracing` is a dependency, but `Cargo.lock` contains no `tracing-subscriber` (or any other subscriber), and no code installs one. The two production `tracing` calls (`crates/cold-store/src/store.rs:260`, `crates/engine/src/jobs/crawl.rs:610`) therefore emit nothing. The only operator-visible output is three `eprintln!` calls for job persistence failures (`crates/server/src/worker.rs:446,456,567`) and the top-level `Error:` on a failed start. A successful start prints nothing: no bind address, mode, data root, schema version or application version. Authentication failures are silent (`auth.rs:401-406`). There is no `--version` flag and `/api/v1/health` does not report the application version (`api.rs:370-399`; no `CARGO_PKG_VERSION` use anywhere).
- Expected condition and source of expectation: an operator needs `docker logs` to show what started and why something failed; plan lists `logs/` as a root directory.
- Impact, likelihood/exposure and preconditions: support and incident handling depend on guesswork. A brute-force attempt (D-01) leaves no trace. Bug reports cannot state a version.
- Root cause: logging backend never wired.
- Simplest recommended remedy: add `tracing-subscriber` (fmt layer to stderr, level from `BINDIGGITY_LOG`, default `info`) in `main.rs`. Log one startup line (version, mode, bind, data root, schema version), one line per login outcome (no password, no token), sandbox-unavailable errors and job failures. Replace the three `eprintln!` calls with `tracing::error!`. Add `--version` and a `version` field in the health response. Keep the existing rule of no subjects, filenames or secrets in logs (`SECURITY_MODEL.md:23`).
- Alternatives and tradeoffs: writing to `<root>/logs/` needs rotation; stderr is enough for Docker and can be redirected on Windows.
- Dependencies, migration/compatibility risks, relative effort: one new dependency (MIT, tokio-rs maintained), an ADR-001 addition; `HealthResponse` lives in the frozen `crates/contracts`, so the version field needs Lead approval or a separate endpoint. S.
- Acceptance criteria and verification procedure: `docker logs` shows the startup line and a line for a failed login; a test asserts no log line contains the submitted password or session token.
- Recommended disposition: fix now.
- Limitations / open questions: none.

### D-12: Authoritative documents describe controls and tooling that are not implemented, and basic repository documents are missing
- Primary audit ID / related IDs: 32 / 07, 31
- Type / severity / confidence / evidence class: Defect (documentation) / Medium (P2) / high / E2
- Affected requirements, components, platforms and implementation maturity: `docs/SECURITY_MODEL.md`, `AGENTS.md`, `docs/DEVELOPMENT_RULES.md`, `docs/acceptance/QUALIFICATION_REPORT.md`.
- Observed condition:
  - `SECURITY_MODEL.md:13` describes, in the present tense, WebView2 request filters, `NavigationStarting` and `NewWindowRequested` handlers. No WebView or Tauri code exists: `crates/desktop/Cargo.toml` has no such dependency, and the only related code is the helper `allows_webview_request` (`crates/desktop/src/lib.rs:11-20`). `packaging/windows/README.md:5` correctly calls the shell follow-on work. `SECURITY_MODEL.md:17` likewise describes `WEBVIEW2_USER_DATA_FOLDER` handling.
  - `SECURITY_MODEL.md:19` claims a Docker key-file unlock (see D-03).
  - `AGENTS.md:13` calls `crates/desktop` the "Tauri 2 native bootstrap ... private WebView2, detached windows". `AGENTS.md:15` lists the frontend stack as "Radix + TanStack + Vitest + Playwright + axe-core"; `frontend/package.json` contains only React, Vite, Vitest and jsdom.
  - `DEVELOPMENT_RULES.md:5` requires "frontend lint"; `package.json` has no lint script and CI runs none.
  - `QUALIFICATION_REPORT.md:16,32,40,53` still names `schmooze-app`, `SCHMOOZE_ADMIN_PASSWORD_HASH_FILE` and the `__Host-schmoozenet_session` cookie, and is pinned to baseline `35c87b2`, not the current commit. `ADR-001:7` still names the product schmoozeNET.
  - No root `README.md` (a README banner exists at `docs/assets/branding/banners/github-readme.png`), no `SECURITY.md`, no `CHANGELOG.md`.
  - `DEPLOYMENT.md` does not state the supported platform matrix (Windows 11 x64, Linux x86-64 containers) or that thumbnails in Docker require a kernel with Landlock enabled (`media-worker/src/linux.rs:53-64` fails closed otherwise).
- Expected condition and source of expectation: `DEVELOPMENT_RULES.md:6` "Honest Status Reporting"; docs should match observed behaviour.
- Impact, likelihood/exposure and preconditions: a reader of the security contract over-estimates the protections in place; contributors are told to use tools that are not installed; a new user landing on the repository has no entry point.
- Simplest recommended remedy: in `SECURITY_MODEL.md` mark the WebView2 and key-file items "Planned (not implemented)" and describe the current loopback-browser flow. Correct `AGENTS.md:13,15`. Drop "lint" from the rule or add ESLint. Add a header to the qualification report stating it is a historical record for `35c87b2` with pre-rename names. Add a short root `README.md` (what it is, status, links to `docs/DEPLOYMENT.md` and `docs/SECURITY_MODEL.md`, supported platforms) and a `SECURITY.md` with a private reporting contact. Add a "Requirements" paragraph to `DEPLOYMENT.md` (x86-64, kernel with Landlock, local filesystem).
- Dependencies, migration/compatibility risks, relative effort: none; S.
- Acceptance criteria and verification procedure: every present-tense control in `SECURITY_MODEL.md` maps to code; `README.md` exists and links resolve.
- Recommended disposition: fix now.
- Limitations / open questions: `ARCHITECTURE.md`, `DATA_MODEL.md` and `PRODUCT_REQUIREMENTS.md` were only grepped, not read in full. `DEPLOYMENT.md` environment names, ports, paths and commands were compared with `main.rs`, the Dockerfile and both Compose files and are accurate apart from the gaps listed here and in D-10.

### D-13: No documented upgrade procedure or pre-migration backup; schema ceiling is defined twice
- Primary audit ID / related IDs: 36
- Type / severity / confidence / evidence class: Unexpected gap / Low (P3) / high / E2
- Affected requirements, components, platforms and implementation maturity: DAT-021 recoverable migrations; plan line 1036 (upgrade, failure, downgrade rejection).
- Observed condition: migrations are forward-only and applied automatically on open (`repository.rs:540-666`). An older binary correctly refuses a newer schema (`repository.rs:611-616`). Consequently, once a new version has migrated the catalog, rolling back the image leaves the service unable to start, and nothing takes a backup first: there is no pre-migration snapshot in the open path, and `DEPLOYMENT.md` has no "Upgrading" section other than the schmoozeNET rename (`DEPLOYMENT.md:67-71`). `MAX_SCHEMA_VERSION` (`repository.rs:611`) and `MAX_RESTORABLE_SCHEMA_VERSION` (`lifecycle.rs:24`) are separate literals that must be bumped together.
- Expected condition and source of expectation: DAT-021; operators need a rollback path.
- Impact, likelihood/exposure and preconditions: a bad release cannot be rolled back without a backup the operator may not have taken.
- Simplest recommended remedy: add an "Upgrading" section: create a Tier B backup, stop, replace the image, start, verify; to roll back, restore the Tier B snapshot with the old image. Optionally, when `current_version > 0 && current_version < MAX`, copy the catalog with the SQLite backup API to `backups/pre-migration-v<N>.db` before running migrations. Define one `pub const SCHEMA_VERSION` and use it in both places.
- Dependencies, migration/compatibility risks, relative effort: automatic snapshot needs free space equal to the catalog; make it skippable. Docs XS, snapshot S.
- Acceptance criteria and verification procedure: upgrade test from a v8 fixture leaves a restorable pre-migration file; doc section present.
- Recommended disposition: docs fix now; snapshot before release.
- Limitations / open questions: update delivery and signature verification are planned work (section 6).

### D-14: Unsupported platforms fail with an unrelated compile error; ARM64 is implied but untested
- Primary audit ID / related IDs: 33
- Type / severity / confidence / evidence class: Design risk / Low (P3) / medium / E2 (compile failure inferred from source, not built: E4)
- Affected requirements, components, platforms and implementation maturity: DEP-009 native platforms. macOS, BSD, Linux aarch64.
- Observed condition: `worker_broker` is compiled only for Linux and Windows (`crates/desktop/src/lib.rs:5-7`), but `main.rs:185-189` references it unconditionally, so `bindiggity-app` does not compile on macOS or BSD. Several `#[cfg(unix)]` blocks use Linux-only facilities, for example `/proc/self/fd` (`crates/server/src/worker.rs:106`). The media worker itself fails closed at run time on other systems (`media-worker/src/main.rs:69-70`). The seccomp filter has an `aarch64` audit-arch constant (`linux.rs:94-95`), but no ARM64 build, image or test exists and the Unraid template and Dockerfile declare no platform.
- Expected condition and source of expectation: supported targets are Windows 11 x64 and Linux x86-64 (plan line 1036); other targets should be rejected clearly.
- Impact, likelihood/exposure and preconditions: a developer on macOS gets a confusing error; an ARM64 user may assume support.
- Simplest recommended remedy: add `#[cfg(not(any(target_os = "linux", windows)))] compile_error!("BinDiggity supports Windows and Linux only");` at the top of `crates/desktop/src/main.rs`, and state the matrix in the README and `DEPLOYMENT.md` (D-12). Leave the aarch64 seccomp branch but document ARM64 as unqualified.
- Dependencies, migration/compatibility risks, relative effort: none; XS.
- Acceptance criteria and verification procedure: documented matrix; explicit error on other targets.
- Recommended disposition: fix now (XS) or accept.
- Limitations / open questions: not compiled on macOS.

### D-15: Minor security hardening items
- Primary audit ID / related IDs: 07 / 29
- Type / severity / confidence / evidence class: Security/privacy risk / Low (P3) / high / E2
- Observed condition and remedy, itemised:
  1. **No Argon2 parameter floor.** `validate_admin_hash` accepts any parseable Argon2id parameters (`server/src/lib.rs:57-67`), and verification uses the parameters in the hash (`auth.rs:394-396`). A hash made with a few KiB of memory is accepted silently. Remedy: reject or warn below m=19456 KiB, t=2 (the values `hash_admin_password` itself uses).
  2. **Self-test operations ship in the production worker.** `Probe` (opens an arbitrary path, makes TCP and UDP attempts, spawns a shell) and `Stall` are compiled into the release binary and enabled by `--self-test` (`media-worker/src/main.rs:19-26,81-133`). They run inside the sandbox and only the broker supplies arguments, so risk is small, but DEP-019 says no test tooling ships. Remedy: gate them behind a `self-test` Cargo feature enabled only for the test build.
  3. **Default data root and nested data directories are not ignored.** `.gitignore` and `.dockerignore` list `UsenetData/` only. The no-configuration default root is `./bindiggity-data` (`main.rs:115`), which on Linux contains the plaintext vault (D-03); it is neither git- nor docker-ignored. In `.dockerignore` the pattern is root-anchored, so the packaging Compose default `packaging/docker/UsenetData` (`packaging/docker/compose.yml:28`) is inside the build context. Remedy: add `bindiggity-data/`, `schmoozenet-data/` to both files and use `**/UsenetData/` in `.dockerignore`.
  4. **No HSTS in Docker mode.** Optional: emit `Strict-Transport-Security` on Docker-mode responses, since that mode is HTTPS-only by contract.
  5. **Bootstrap nonce file is left on disk after use.** `runtime/bootstrap.nonce` (`main.rs:83`) is one-time on the server side (`auth.rs:327-339`), so the stale file is harmless, but removing it after a successful bootstrap avoids confusion.
- Recommended disposition: items 1-3 fix now (each XS); 4-5 optional.

### D-16: Efficiency: 130 MB of raster artwork in git, loose build context, two TLS crypto backends
- Primary audit ID / related IDs: 38 / 29
- Type / severity / confidence / evidence class: Optimization / Low (P3) / medium / E2
- Observed condition: `docs/assets` is 130 MB and `.git` is already 121 MB after 55 commits; the README for that directory says several items are reference boards and mockups, not production assets, while the UI ships only 692 KB from `frontend/public`. `.dockerignore` does not exclude `docs/`, `audit-report/`, `packaging/` or `.github/` (BuildKit sends only referenced paths, so the cost is real only with the legacy builder). `rustls` is compiled with both `ring` (workspace feature, `Cargo.toml:38`) and `aws-lc-rs` (used at `nntp/mod.rs:140`), so two crypto libraries are built and linked; `aws-lc-sys` adds a C/CMake build.
- Simplest recommended remedy: move non-shipping artwork (`reference/`, `screen-examples/`, native-resolution banners) to Git LFS or a release asset; extend `.dockerignore`; pick one provider (keep `aws-lc-rs`, drop the `ring` feature from the workspace `rustls` entry, leaving `ring` as a dev-only transitive of `rcgen`).
- Dependencies, migration/compatibility risks, relative effort: rewriting history to shrink `.git` is disruptive and not recommended; only stop the growth. Provider change is an ADR-001 item (DEP-006 one primary implementation). S.
- Recommended disposition: defer; do the `.dockerignore` part with D-15.
- Limitations / open questions: no build-time or image-size measurements were taken. There are no paid services, telemetry or cloud dependencies; operating cost is the operator's own hardware.

### Planned work (recorded, not defects)

- **D-P1 (34, 36): Windows installer, Tauri/WebView2 shell and Authenticode signing.** Documented as follow-on (`packaging/windows/README.md:5`, checkpoint line 61) and blocked on signing keys. Uninstall and data-retention behaviour cannot be assessed until an installer exists.
- **D-P2 (36, 29): Signed update source, release workflow, image publication and Cosign signing.** No release pipeline exists (`.github/workflows` has only `ci.yml`; no tags). Plan line 729 makes update checks opt-in and signed. Blocked on signing keys. D-08 depends on this.
- **D-P3 (34): Cold-store runtime cutover.** `BINDIGGITY_COLD_ROOT` is validated but not opened (`DEPLOYMENT.md:39`, checkpoint line 57). Docs state this accurately.

## 5. Positive assurances

- **Authentication coverage is complete.** I enumerated all routes in `build_router` and `phase_five_router` (`api.rs:180-309`). Every handler in the first router calls `authenticate` with the correct method, including the shared helpers `job_transition` (`api.rs:1582`) and `file_hide_toggle` (`api.rs:2005`). The second router is wrapped in `authenticate_request` (`api.rs:2087-2102`). Only `health`, `auth/status`, `auth/bootstrap` and `auth/login` are reachable without a session, and each still validates `Host`/`Origin`.
- **CSRF protection is uniform.** Non-GET/HEAD requests need an exact `Origin` match and a constant-time-compared `X-CSRF-Token` (`auth.rs:273-301`, `:441-454`). No CORS layer or forwarded-header trust exists anywhere in `crates/server` or `crates/desktop`.
- **Host validation defeats DNS rebinding.** Exact single `Host` header match on every request, including static assets (`auth.rs:253-271`, `static_ui.rs:24-26`). Docker mode fails closed with 403 until a dedicated hostname is declared (`auth.rs:104-125`, `:227-231`).
- **Cookie attributes are correct.** `__Host-` prefix with `Secure; HttpOnly; SameSite=Strict; Path=/` in Docker mode (`auth.rs:487-496`). Duplicate cookies are rejected (`auth.rs:510-531`).
- **Tokens are strong.** 256-bit values derived from OS randomness via UUIDv4 and BLAKE3 (`auth.rs:84-91`). The bootstrap nonce is one-time and never placed in a query string (`auth.rs:327-339`; fragment removed in `frontend/src/App.tsx:167-170`).
- **Untrusted content cannot run in the app origin.** Originals are served as `application/octet-stream` with `Content-Disposition: attachment`, a server-generated filename, `nosniff` and `default-src 'none'; sandbox` (`range.rs:178-209`). Thumbnails are re-encoded PNG with the same CSP (`api.rs:936-948`).
- **Static UI serving is traversal-safe.** Rejects backslash, percent, NUL, colon and trailing dot or space, canonicalises each existing component under the root and serves only an extension allowlist, with a strict CSP and `frame-ancestors 'none'` (`static_ui.rs:13,69-112`).
- **Download and archive names are sanitised.** Control characters, separators, reserved Windows device names, trailing dot or space and `..` are rejected, with a `file_<id>.bin` fallback (`server/src/worker.rs:58-88`, `engine/src/storage/mod.rs:35-66`, `engine/src/media/mod.rs:402-421`).
- **Credentials are not echoed.** Provider responses expose only `has_credentials` and `credentials_locked` (`api.rs:1126-1133`). `ProviderCredentials` has a redacting `Debug` and parse errors use a fixed message (`credentials.rs:32-36,92-94`). Buffers use `Zeroizing`.
- **NNTP TLS is not weakened.** rustls safe default versions (TLS 1.2 and 1.3), WebPKI roots plus optional extra CA, hostname verification, no custom verifier (`nntp/mod.rs:75-90,137-145`). STARTTLS requires `382` or the connection fails; no plaintext fallback; AUTHINFO is sent only after the handshake (`nntp/mod.rs:176-200,239-248,351-357`). Credentials containing CR, LF or NUL are rejected (`credentials.rs:49-52`).
- **Media worker sandbox fails closed.** Linux: parent-death signal, fd closure, rlimits, `NO_NEW_PRIVS`, Landlock with an empty ruleset (error if the kernel lacks it), and a 21-syscall seccomp allowlist with architecture check (`linux.rs:15-156`). Windows: the worker refuses to run unless it is in a Job and an AppContainer (`windows.rs:15-47`); the job caps processes at 1, memory at 640 MiB and CPU at 15 s (`worker_windows.rs:141-147`). Decode limits: 16 MiB input, 16384 px side, 32 MP, 160 MiB allocation (`thumbnail.rs:8-41`). A broker deadline kills the worker (`worker_broker.rs:105-136`).
- **Parser bounds exist** for NZB (16 MiB, 10k files, 200k segments), archives (10k entries, 2 MiB RAR5 header), NNTP lines (1 MiB), overview (32 MiB) and request bodies (`nzb/mod.rs:17-23`, `archives/mod.rs:13-15`, `nntp/wire.rs:10`, `api.rs:267-299`).
- **Container hardening is good.** Non-root UID 10001, root-owned read-only UI, `read_only`, `cap_drop: ALL`, `no-new-privileges`, loopback-only publish, file-based secrets, exec-form health check that honours the configured host (`Dockerfile:19-33`, `docker-compose.yml:4-22`, `main.rs:209-254`). SIGTERM is handled with a bounded drain (`server/src/lib.rs:85-116`). Network and overlay filesystems are rejected for the live catalog (`container_fs.rs:32-55`).
- **Migrations are atomic and downgrade-protected.** One `IMMEDIATE` transaction covers all pending migrations and the version rows, committed once (`repository.rs:546-548,617-627,666`); a newer schema is refused (`repository.rs:611-616`).
- **Lockfile hygiene.** Both lockfiles are committed; the Docker build uses `--locked` and `npm ci`; the audit script enforces crates.io-only sources with checksums, a licence allowlist with a copyleft veto, and the AI-library ban (`audit_lockfiles.py:145-188`; parent run passed, `/tmp/audit/lock.log`).
- **No telemetry or outbound services** other than configured NNTP endpoints were found in the reviewed server and desktop code.

## 6. Cross-domain dependencies

- **To specialist A (traceability, 01-03):** `docs/requirements/registry.yaml` shows 396 requirements at `verification_status: specified` and 5 `deferred_conditional`, all with empty `evidence_paths`, while the qualification report says "Qualified". The validator passing (`/tmp/audit/trace.log`) proves structure, not verification. This affects the weight of every SEC/DEP citation above.
- **To specialists B/C (parsers, storage):** filename validation is implemented three times with near-identical bodies (`storage/mod.rs:35`, `server/src/worker.rs:64`, `media/mod.rs:402`); a single shared function would prevent drift. `contained_fs.cc` and the hard-link/TOCTOU residual risks (W1, W3) are documented and were not re-audited here.
- **D-01 and D-02** default values belong under DEC-002.
- **D-03 step 2, D-11 and D-16** each add or remove a dependency and need an ADR-001 entry.
- **D-08** depends on D-09 and on planned release work (D-P2).
- **D-11** touches `HealthResponse` in the frozen contracts crate if the version is added there.

## 7. Blockers

- GitHub repository settings (branch protection, required reviews, secret scanning, package namespace ownership): not accessible (E5).
- No Unraid host, no Windows host, no signing keys: known external blockers; Unraid and Windows runtime behaviour is unverified.
- RustSec advisory status of the current `Cargo.lock`: not checked (no cargo tools or network use permitted in this audit).
- Background `cargo test`/clippy logs were incomplete at the time of writing.

## 8. Evidence index

| Ref | Source |
|---|---|
| E-D01 | `crates/server/src/auth.rs:14,32-35,84-125,246-303,305-420,422-531` |
| E-D02 | `crates/server/src/api.rs:180-309,370-399,1110-1143,1576-1584,1999-2007,2087-2102` |
| E-D03 | `crates/server/src/static_ui.rs:13-112`; `crates/server/src/range.rs:178-209` |
| E-D04 | `crates/server/src/lib.rs:28-67,70-117` |
| E-D05 | `crates/desktop/src/main.rs:16-254`; `crates/desktop/src/lib.rs:1-27` |
| E-D06 | `crates/engine/src/storage/credentials.rs:20-60,92-107,108-175,177-250` |
| E-D07 | `crates/engine/src/nntp/mod.rs:75-90,125-260,323-360` |
| E-D08 | `crates/media-worker/src/{main.rs,linux.rs,windows.rs,thumbnail.rs}`; `crates/desktop/src/{worker_broker.rs,worker_linux.rs,container_fs.rs}`; `worker_windows.rs:141-147,231,256-272` |
| E-D09 | `crates/engine/src/catalog/repository.rs:540-666`; `crates/engine/src/storage/lifecycle.rs:24,728` |
| E-D10 | `Dockerfile:1-33`; `docker-compose.yml:1-37`; `packaging/docker/compose.yml:1-41`; `packaging/unraid/bindiggity.xml:1-19`; `packaging/windows/README.md` |
| E-D11 | `.github/workflows/ci.yml:1-30`; `deny.toml:1-38`; `scripts/audit_lockfiles.py:93-191`; `Cargo.toml:14-18,38`; crate manifests |
| E-D12 | `/tmp/audit/npm_audit.json`; `/tmp/audit/lock.log`; `frontend/package.json` |
| E-D13 | `docs/SECURITY_MODEL.md:7-23`; `docs/DEPLOYMENT.md:1-133`; `AGENTS.md:8-16`; `docs/DEVELOPMENT_RULES.md:3-8`; `docs/acceptance/QUALIFICATION_REPORT.md:1-16,32,40,53` |
| E-D14 | Master plan lines 719, 723, 725, 729, 1036; `docs/requirements/registry.yaml:859,2263,2277,2319`; `docs/orchestration/{blockers.json,checkpoint.md:56-61}` |
| E-D15 | `git log` (55 commits, no tags), `git remote -v`, `git ls-files` (467 files; no LICENSE/README/SECURITY/CHANGELOG/dependabot), `du -sh docs/assets .git` |
