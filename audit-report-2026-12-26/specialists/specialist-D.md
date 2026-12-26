# Specialist D — Security, delivery and governance audit

**Baseline:** `3e36ea499d30600b1af85a6b314b1fdb1e3bb08e`  
**Assessment date:** 2026-12-26  
**Release assessment:** **Hold public release pending remediation and qualification.**

The current implementation contains substantial security and delivery improvements since the December 22 audit. The most consequential remaining issues concern restore interruption safety, installer data preservation, release qualification, and the protection of sensitive information on weaker storage configurations.

This handoff identifies **14 findings — 3 P1, 9 P2 and 2 P3**. No P0 condition was established. All findings are based on static inspection or explicitly qualified inference.

---

## 1. Baseline, mode, scope and exclusions

| Item | Assessment |
|---|---|
| Specialist | D — Security, delivery and governance |
| Mode | Independent, headless, read-only static audit |
| Assigned IDs | 07, 29, 31, 32, 33, 34, 36, 37, 38, 39 |
| Deferred | 44, reserved for Phase 4 |
| Baseline | `3e36ea499d30600b1af85a6b314b1fdb1e3bb08e` |
| Branch | `main` |
| Comparison | Prior audit at `1744f77` |
| Repository maturity | Active development / pre-release |
| Initial and final status | Existing untracked `debug.log` and `frontend/debug.log` only |
| Files changed | None |
| Builds and tests executed | None |
| Delegation | None |
| AgentMemory | MCP tools unavailable. No external memory writes attempted. |
| Independent runtime verification | Unavailable under the assigned guardrails |

HEAD and tracked working-tree state were checked again at completion. Git reported an inaccessible global ignore file, but no tracked modifications.

### Scope inspected

- Server authentication, routing, stream authorization, SSE, static content, media, playback, backups, startup and job coordination.
- Windows shell, bootstrap, browser configuration, file opening, private-root handling, logging and worker launch.
- Linux worker isolation, FFmpeg execution, Windows confinement and shared video arguments.
- Credential storage, NNTP TLS configuration, managed paths, deletion, NZB parsing, archive inspection, catalog migrations, backup and restore.
- RocksDB Message-ID index and the Rust/C++ containment boundary.
- CI, release workflows, dependency controls, third-party notices, packaging and installation scripts.
- Repository documentation, previous findings and selected compatibility history.

### Evidence conventions

- **E1** — Direct execution evidence. No new E1 evidence was produced by this specialist.
- **E2** — Verified static source or configuration.
- **E3** — Documentation, historical audit records or parent-supplied results.
- **E4** — Inference requiring further verification.
- **E5** — Unavailable evidence or environment.

Parent-provided executions retain their original provenance. They are identified separately from independently observed behavior.

### Parent verification incorporated

| Check | Parent result |
|---|---|
| Traceability | PASS, 401 requirements, 411 checks |
| Mandatory evidence | 32 met, 61 partial, 303 none |
| Lockfile policy | PASS, 407 Cargo packages and 167 npm entries |
| Rust format, build, Clippy | PASS |
| Rust workspace tests | Blocked by Windows paging-file exhaustion, then MSVC PDB limit with one job |
| Frontend build | PASS |
| Frontend tests | FAIL, 72 failed and 473 passed |
| npm audit | Zero reported production and development advisories |
| Local cargo-deny | Unavailable |

The Rust test failures do not establish application test failures. The frontend failures are genuine unresolved verification failures, although their attribution to Node 26 remains unconfirmed.

---

## 2. Summary and prior findings

### Principal conclusions

1. Authentication and credential handling have improved substantially. The earlier missing password-hash floor, missing login throttling and absent Docker session expiration are implemented.
2. Linux credential encryption is available, but remains optional. The standard deployment examples continue to permit plaintext provider credentials.
3. The hybrid RocksDB cold store remains outside the normal catalog architecture. A distinct RocksDB Message-ID index **is opened by production crawl and NZB paths**.
4. The release workflow produces and tests packages, but does not enforce the repository's mandatory evidence release gate.
5. Tier B restore stages and checks a snapshot before installing it. The final replacement sequence has an interruption window involving the existing WAL.
6. Installer cleanup assumes exclusive ownership of program directories without adequately protecting custom data locations.
7. No independently verified security certification, licensing determination or production readiness conclusion is supported.

### December 22 finding reconciliation

| Prior ID | Current status | Evidence and disposition |
|---|---|---|
| F-011 | **Partial** | Optional Linux encryption and plaintext migration implemented. Default plaintext remains. D-E-008, D-F-005. |
| F-014 | **Implemented, runtime unverified** | Throttle, idle expiration, absolute expiration, session limit and dedicated tests now exist. Global lockout exposure remains. D-E-003, D-F-006. |
| F-019 | **Substantially resolved** | SHA-pinned actions, digest-pinned Docker bases, checksum-verified cargo-deny and npm audit exist. Native inputs and advisory execution still need assurance. D-E-019–022, D-F-011. |
| F-020 | **Substantially resolved** | GPL-3.0-or-later selected. Notices and CycloneDX generation exist in packages. Corresponding-source and distribution verification remain. D-E-022–024, D-F-012. |
| F-021 | **Configuration resolved, publication unverified** | Template, Compose and publish workflow agree on `ghcr.io/dvortsis/bindiggity`. Registry ownership, actual image availability and digest remain E5. |
| F-023 | **Reopened in part** | README, deployment and installation documentation exist, but material disagreements have accumulated. D-F-010. |
| F-026 | **Resolved at supplied baseline** | Parent reports zero npm advisories across all dependencies. This does not clear the failing frontend tests. |
| F-029 | **Mostly resolved** | Manual compaction, immutable asset caching and `idx_policy_rules_target` exist. Repository asset footprint and measured cost remain unqualified. D-E-030. |
| F-030 | **Accepted scope** | Installation documentation explicitly supports x86-64 Windows and Linux. macOS and ARM are outside the declared distribution support matrix. |
| F-032 | **Implemented, runtime unverified** | Argon2id floor of 19,456 KiB and two iterations enforced for supplied hashes. Regression tests exist. D-E-002. |

---

## 3. Per-area coverage

| ID | Area | Maturity | Area disposition | Evidence | Findings |
|---|---|---|---|---|---|
| 07 | Security and privacy | mixed | partial | E2, E3, E4, E5 | 004–009, 014 |
| 29 | Dependencies and supply chain | partial | partial | E2, E3, E5 | 011, 012 |
| 31 | Development workflow and governance | partial | reviewed_findings | E2, E3, E5 | 003, 013 |
| 32 | Documentation and knowledge | partial | reviewed_findings | E2, E3 | 010 |
| 33 | Compatibility and portability | mixed | partial | E2, E3, E5 | 002, 004, 009 |
| 34 | Deployment and packaging | partial | partial | E2, E3, E5 | 002, 005, 011 |
| 36 | Updates and compatibility | partial | reviewed_findings | E2, E3, E4 | 001, 002, 010, 013 |
| 37 | Operations and supportability | partial | reviewed_findings | E2, E3, E4 | 001, 006, 008, 014 |
| 38 | Cost and efficiency | mixed | partial | E2, E3, E4, E5 | 007, 008 |
| 39 | Legal and licensing | partial | partial | E2, E3, E5 | 005, 012 |

All ten assigned IDs are applicable. A `partial` disposition reflects substantive unavailable checks or unresolved implementation boundaries.

---

## 4. Evidence observations

All repository references below are relative to the baseline checkout. Line ranges refer to `3e36ea4` unless another revision is identified.

### Authentication, HTTP and media delivery

**D-E-001 — E2 — Authority validation and request authentication**

`crates/server/src/auth.rs:210–230,335–425,618–645,722–741`, `crates/server/src/api.rs:291–301,475–488,2640–2655`, `crates/server/src/static_ui.rs:17–43`.

The server constructs the expected authority from configured deployment data, rejects missing or multiple Host headers and conflicting or malformed Origin headers, and requires Origin for unsafe methods. Mutations require the CSRF token after session lookup. Duplicate occurrences of the session cookie fail extraction. The inspected path does not derive trust from forwarded host or client-address headers. Static fallback also checks authority.

**D-E-002 — E2 — Administrator hash policy**

`crates/desktop/src/app.rs:45–70`, `crates/server/src/lib.rs:55–89,108–128`.

The startup path accepts a hash file, a plaintext password file that is hashed during initialization, or a configured hash. Supplied hashes must be salted Argon2id values with at least 19,456 KiB of memory and two iterations. Tests cover generated hashes and rejected weak parameters.

**D-E-003 — E2 — Login control and sessions**

`crates/server/src/auth.rs:13–29,125–156,439–486,513–617,648–673,699–741,849–942`.

Login permits are capped at four concurrent verifications. Ten recent failed attempts within 60 seconds globally prevent further password attempts. Successful authentication issues fresh random session and CSRF values. Docker sessions have seven-day idle and thirty-day absolute lifetimes. Session count is capped at 32 with eviction. Loopback sessions deliberately have no time-based expiry.

**D-E-004 — E2 — Cookie and static-response controls**

`crates/server/src/auth.rs:699–719`, `crates/server/src/static_ui.rs:14–15,44–71,75–117`, `crates/server/src/range.rs:207–245`.

Docker cookies use the `__Host-` prefix, `Secure`, `HttpOnly`, `SameSite=Strict`, and root path. Loopback cookies omit Secure on HTTP. Static content restricts framing, objects, base changes, form destinations and referrers. Ko-fi is the explicit remote frame exception. Hashed assets receive private immutable caching. Originals receive defensive content type, disposition and cache headers.

**D-E-005 — E2 — Stream revocation implementation**

`crates/server/src/api.rs:1141–1181`, `crates/server/src/range.rs:20–35,300–338,370–476`, `crates/server/src/playback_api.rs:28–39,651–715`, `crates/server/src/sse.rs:146–156,250–330`.

Production reader streams use 16 KiB outgoing chunks and a one-element channel. Generated playback uses 64 KiB chunks, a one-element client channel, and authorization immediately before sending. SSE checks live sessions and observes revocation. The explicit 250 ms asynchronous authorization timeout belongs to the optional checked authorizer. The regular `serve_reader_with_range` path supplies `None`.

**D-E-006 — E2 — Policy fallback and timing tests**

`crates/server/src/api.rs:90–104,691–710`, `crates/server/src/auth.rs:87–112,247–303,675–697`, `crates/server/tests/phase6_revocation_and_race_gate.rs:22–66`, `crates/server/tests/phase7_unlimited_revocation_gate.rs:146–195`.

Startup installs per-file policy evaluation. Temporary allowed results have a one-second cache with an invalidation mechanism. Unknown policy state denies delivery. The direct-block handler applies an in-memory block before completing persistence. Transport-bound regression tests exist, including a 250 ms deadline. They were not executed during this audit.

**D-E-007 — E2 — Request size and resource admission**

`crates/server/src/api.rs:304–306,318–358,431–448,3014–3094`, `crates/server/src/backups_api.rs:24–33`, `crates/engine/src/nzb/mod.rs:21–28,390–431`.

The common server admission semaphore permits 128 handlers. NZB routes allow 193 MiB HTTP bodies and parse documents up to 192 MiB. Tier A restore allows a 64 MiB request. NZB handlers receive buffered bytes and can allocate additional parsing structures. The inspected admission mechanism counts handlers without weighting request memory.

### Credentials, privacy and storage

**D-E-008 — E2 — Credential encryption and fallback**

`crates/engine/src/storage/credentials.rs:108–164,178–284,297–338,363–380`, `crates/desktop/src/app.rs:289–294`.

Windows DPAPI is bound to the current user with the root UUID supplied as entropy. Linux can derive a root-specific vault key from an external key file, encrypt with ChaCha20-Poly1305, generate a random 12-byte nonce and authenticate the version header plus root UUID. Existing readable plaintext vaults are migrated when a key is supplied. A missing key for an existing encrypted vault locks access. New saves without a configured key use plaintext and emit a warning.

**D-E-009 — E2 — Provider identity and TLS**

`crates/engine/src/storage/credentials.rs:43–59,92–105,313–338,451–521,538–570`, `crates/engine/src/nntp/mod.rs:97–110,243–255,629–658`, `Cargo.toml:43–45,58`.

Credentials selected by ID or name must match host, port and TLS mode. Draft connection testing also checks endpoint identity. The NNTP configuration creates a validated server name, uses rustls safe protocol defaults and a certificate root store, and supplements the default roots with explicitly supplied certificates. TLS 1.2 support is enabled alongside rustls's TLS 1.3 configuration. No certificate-verification disabling path was observed in these flows.

**D-E-010 — E2 — Bootstrap and private-root boundary**

`crates/desktop/src/app.rs:72–108`, `crates/desktop/src/shell/mod.rs:201–230,517–539`, `crates/desktop/src/bootstrap.rs:59–69,117–151,184–231,236–297`, `crates/engine/src/storage/private_root.rs:49–81,364–434`, `crates/engine/src/storage/windows_acl.rs:193–242`.

Loopback initialization persists the bootstrap nonce and URL under `runtime`. Unix temporary files are created with mode 0600. Windows shell initialization uses the same writer and puts its browser profile under the selected root. The root manager checks private permissions where supported and skips those checks for the accepted permissionless volume mode. The root locator retains the permission exception and volume identity.

**D-E-011 — E2 — WebView2 controls**

`crates/desktop/src/lib.rs:19–30`, `crates/desktop/src/shell/view.rs:35–44,147–166,197–220,281–319,347–355`, `frontend/src/App.tsx:204–224`, `crates/server/src/about_api.rs:13–21,56–61`.

The shell validates the canonical loopback authority, restricts new windows to the detached viewer and a fixed link list, disables release developer tools, and supplies browser network-reduction flags including `msOneAuthWAM`. The frontend removes the bootstrap fragment from browser history before posting it. The inspected wrapper registers navigation and new-window controls. A comprehensive WebView2 resource interception policy was not established.

**D-E-012 — E2 — Browser persistence and third-party content**

`frontend/src/components/recentSearches.ts:1–21`, `frontend/src/components/AppShell.tsx:336–338`, `frontend/src/components/AboutView.tsx:25,39–75`, `frontend/src/viewer/playback.ts:81–86`, `frontend/src/viewer/subtitles.ts:32–36`, `crates/desktop/src/shell_state.rs:38–50`.

Recent search text is stored in localStorage, capped at eight entries, with a manual clear command. Playback choices, language and presentation preferences use browser storage. Shell state includes port, window placement and appearance. Browser donations load a user-initiated sandboxed payment frame, with no-referrer policy. External links use `noreferrer`.

**D-E-013 — E2 — Backup sensitivity**

`migrations/0016_archive_passwords.sql:1–27`, `crates/engine/src/storage/lifecycle.rs:459–490,524–566,739–774,1046–1072`, `crates/server/src/backups_api.rs:163–218`.

Archive passwords are stored as catalog text. Tier B copies SQLite pages, including catalog content. Tier A writes serialized JSON. Both are integrity-managed data copies with no application-level backup encryption observed. The full backup space calculation includes the catalog size and a low-disk reserve.

**D-E-014 — E2 — Logging and error boundaries**

`crates/desktop/src/logging.rs:11–43,58–102`, `crates/server/src/failure_text.rs:161–171`, `crates/server/src/automation.rs:240–263`, `crates/engine/src/policies/mod.rs:305–331,474–485,1250–1276`, `crates/contracts/src/error.rs:24–29`, `crates/engine/src/storage/mod.rs:47–77`.

The Windows logger rotates five approximately 5 MB files. Its panic hook records location without panic text. Several application log sites interpolate complete errors. Managed-path errors can embed the rejected relative path or filename, and their Display implementation preserves that detail. Credential parsing uses fixed errors. No actual credential disclosure was observed.

### Sandboxes, files and parsers

**D-E-015 — E2 — Linux media confinement**

`crates/desktop/src/worker_linux.rs:29–48,75–98`, `crates/media-worker/src/main.rs:54–100,138–155`, `crates/media-worker/src/linux.rs:37–72,148–211,213–272,272–340`.

A persistent `worker-spawner` thread starts workers with an empty environment and expected broker PID. Lockdown installs parent-death signaling, resource ceilings, no-new-privileges, Landlock and architecture-checked seccomp. Tool execution adds explicit file permissions for the tool, loader, libraries and input, and permits required tool syscalls. The decoder does not receive the tool syscall set. Unsupported Landlock availability fails initialization.

**D-E-016 — E2 — Windows media confinement**

`crates/desktop/src/worker_windows.rs:180–205,255–304,316–388`, `crates/media-worker/src/windows.rs:15–48`, `crates/desktop/src/video_tools_windows.rs:115–136`.

The broker uses a capability-free AppContainer, Job Object limits, explicit standard handles, job-list attributes and suspended creation. It verifies confinement before resuming. Its environment allowlist contains `LOCALAPPDATA`, `SystemDrive`, `SystemRoot`, `TEMP` and `TMP`. The worker independently checks AppContainer and job membership. Windows video processes use the same confined launch path.

**D-E-017 — E2 — FFmpeg arguments and production worker modes**

`crates/video-job/src/lib.rs:95–109,123–160,193–209,219–302`, `crates/desktop/src/video_tools.rs:206–226`, `crates/desktop/src/app.rs:256–276`, `crates/desktop/src/worker_broker.rs:27–45,79–126`, `crates/media-worker/src/main.rs:66–100,138–155`.

FFmpeg jobs generate typed arguments, fixed protocols, fixed input/output descriptions and numeric parameters. The broker canonicalizes executable paths. Bundled executables or explicit operator configuration supply their locations. Production thumbnail processing uses `spawn(false)`. Diagnostic operations remain compiled into the worker and require its self-test argument. An HTTP route enabling that mode was not identified.

**D-E-018 — E2 — Managed file validation and shell dispatch**

`crates/engine/src/downloads/mod.rs:18–42`, `crates/server/src/saved_files_api.rs:86–138`, `crates/desktop/src/file_opener.rs:34–57,96–115`, `crates/engine/src/storage/mod.rs:47–77,113–133`, `crates/engine/src/storage/directory.rs:206–238`, `crates/engine/src/presets.rs:101–121`, `crates/engine/src/policies/mod.rs:305–331,461–516`.

The direct-open extension allowlist resides in the engine. It excludes scripts, executable extensions, SVG and playlists, while allowing selected media, text, PDFs and archives. The API checks the managed copy using a file handle and then releases that handle before passing a reconstructed pathname to ShellExecute. Managed deletion separately verifies content and applies identity checks.

**D-E-019 — E2 — Parsers and archive boundaries**

`crates/engine/src/nzb/mod.rs:21–28,169–216,390–431,509–545`, `crates/engine/src/archives/mod.rs:13–15,78–86,116–142,310–315,565–571`.

NZB parsing bounds document size, files, segments, fields and groups. Entity resolution is restricted to supported character references. Document declarations are treated as inert. Archive inspection limits entries, member path lengths and selected header sizes. The reviewed archive code is a listing and inspection path. No general extraction or ZipSlip-producing destination writer was established.

### Supply chain, licensing and CI

**D-E-020 — E2 — Dependency and source policy**

`Cargo.toml:16–23,32–61`, `Cargo.lock:1877–1879,2784–2786,2864–2866`, `frontend/package.json:1–30`, `deny.toml:2–49`, `scripts/audit_lockfiles.py:16–41,108–142,146–205`.

The project declares GPL-3.0-or-later, a Rust version and workspace dependencies. Dependency policy restricts registries, licenses and known prohibited AI packages. The custom checker verifies registry source information, checksum format and package-license expressions against shipped targets. The frozen contracts crate has an explicit exception. Name-based screening is finite.

**D-E-021 — E2 — CI reuse and qualification controls**

`.github/workflows/ci.yml:1–54,65–82,122–164`, `.github/actions/windows-ffmpeg/action.yml:12–39`, `scripts/validate_traceability.py:19–48,71–73,138–145`.

CI uses read permissions by default, grants the plan job read access to Actions metadata and saves Rust dependency caches only on main. Its skip logic requires a push, main cache presence, a two-parent merge, matching tree, branch ancestry and a successful PR workflow. Frontend checks use runner-provided Node. CI invokes ordinary validation. The validator's stricter `--release` branch rejects unmet mandatory requirements.

**D-E-022 — E2 — Package and publish workflows**

`.github/workflows/release.yml:13–55,59–100`, `.github/workflows/linux-package.yml:39–90`, `.github/workflows/windows-package.yml:18–66`.

Release is manually initiated. Publishing checks the main branch and version tag, builds both target packages, gathers checksums and promotes the tested Docker image. Only the publish job declares contents/packages write permissions. The dependency graph does not require a successful CI run or the mandatory-evidence release mode. The image push occurs before draft release creation.

**D-E-023 — E2 — FFmpeg native supply chain**

`packaging/docker/Dockerfile:3–29,39–63`, `packaging/ffmpeg/windows-source.sha256:1`, `packaging/ffmpeg/build-windows.sh:15–60`, `packaging/ffmpeg/build.sh:12–49`, `packaging/ffmpeg/configure-flags.txt:1–25`.

Docker base images have digest references. Windows FFmpeg source is checksum-verified. Linux resolves Debian package sources and native dependencies during the build. Windows resolves MSYS2 packages. The builds disable general automatic feature discovery, network support and shared FFmpeg libraries, check LGPL output, and archive FFmpeg sources and selected build inputs. Windows additionally checks imported DLL names.

**D-E-024 — E2 — SBOM and notices**

`LICENSE:1–6`, `scripts/generate_third_party.py:19–73,81–113,116–181`, `packaging/windows/build.sh:20–28`, `packaging/docker/Dockerfile:30–45,58–63`.

The generator enumerates Cargo dependency trees and production npm packages, includes extra native components, collects license texts and emits CycloneDX and notices. Packaging copies the project license, third-party inventory and FFmpeg license/source directories. These are implemented distribution controls. Their completeness in final artifacts remains unverified.

**D-E-025 — E2 — RocksDB ABI and runtime usage**

`crates/cold-store/Cargo.toml:10–12`, `crates/cold-store/build.rs:2–24`, `crates/cold-store/cpp/contained_fs.cc:13–22,81–115,149–192,206–266`, `crates/cold-store/src/containment.rs:10–56`, `crates/cold-store/src/message_index.rs:40–74`, `crates/engine/src/catalog/message_index.rs:38–138`, `crates/engine/src/catalog/crawl_ingest.rs:683`, `crates/engine/src/nzb/mod.rs:618,772,1006`.

The Rust dependencies pin RocksDB bindings and bundled RocksDB 11.8.1. The C++ compilation checks the exact native version and uses headers from the sys crate. Message-ID index opening and destruction install the contained environment. Runtime crawl and NZB operations initialize this index. The shim checks pathnames before delegating filesystem operations.

### Deployment, migrations and operations

**D-E-026 — E2 — Docker and Unraid deployment**

`docker-compose.yml:3–36,41–45`, `packaging/docker/compose.yml:3–28,30–57`, `packaging/docker/Dockerfile:53–76`, `packaging/unraid/bindiggity.xml:4–19`, `scripts/test_packages.py:131–175`.

Compose binds the backend to host loopback, uses file-based administrator credentials, read-only filesystem configuration, dropped capabilities and a process limit. Vault-key configuration remains commented. Unraid uses UID/GID `99:100`, port 8765, a masked administrator hash environment variable and the same basic hardening. Its test translates the port into a general host port publication and simulates the shared parent directory.

**D-E-027 — E2 — Windows installation and data preservation**

`packaging/windows/installer.nsi:10–28,72–117,119–150,175–188,217–279`, `scripts/test_windows_packages.py:77–97`, `crates/desktop/src/bootstrap.rs:236–279`.

The installer is per-user, probes four executable names, requests a running application to quit and recursively removes the UI and third-party directories during upgrade and uninstall. It manually decodes the root locator for an informational uninstall message. It removes the AppContainer profile. The package test preserves a data folder directly under the program root. The root picker accepts arbitrary eligible parents.

**D-E-028 — E2 — Linux installation and service operation**

`packaging/linux/install.sh:23–25,49–79,82–120`, `packaging/linux/bindiggity:31–76,85–105`, `packaging/linux/bindiggity.service:1–16`.

Linux accepts custom data paths, stores configuration in a user-owned shell configuration file, swaps program directories and deletes the prior program directory. Uninstall recursively removes the installed program tree. The service uses a restrictive umask, no-new-privileges, automatic restart and a 40-second stop timeout. The normal link and open commands wait for ten health-check attempts. Issuing a new link restarts the service.

**D-E-029 — E2 — Forward migration and schema compatibility**

`crates/engine/src/catalog/repository.rs:776–790,797–812,834–884,885–999,1035–1044`, `migrations/0009_hybrid_cold_store.sql`, `migrations/0012_downloads.sql`, `migrations/0018_unsettled_file_operations.sql`.

The migration array explicitly contains sixteen migrations, numbered 1–9 and 12–18. Version 18 is the maximum accepted version. Versions above it are rejected. Large upgrades from before version 14 check used catalog bytes plus 64 MiB against available space. Schema changes are applied in an immediate transaction. Inspection of the prior baseline shows an older maximum schema version of 9.

**D-E-030 — E2 — Backup restore and compaction**

`crates/desktop/src/main.rs:16–49`, `crates/engine/src/storage/lifecycle.rs:579–732`, `crates/engine/src/catalog/compact.rs:1–13,330–345`, `crates/engine/src/catalog/repository.rs:797–804`, `migrations/0014_scale_catalog.sql:116`.

Tier B restore accepts an optional expected digest, creates a staged copy, runs SQLite quick-check, confirms catalog identity and opens that copy with the executing binary's migration logic. It retains the old catalog and sidecars before deleting live sidecars and renaming the new database. Compaction has a separate interrupted-operation recovery protocol. The policy target index exists.

**D-E-031 — E2 — Startup health and graceful termination**

`crates/server/src/startup.rs:25–68`, `crates/server/src/lib.rs:177–213,245–298`, `crates/desktop/src/main.rs:82–100,103–147`, `packaging/docker/Dockerfile:75`, `packaging/docker/compose.yml:6–9`, `packaging/unraid/bindiggity.xml:13`.

Slow initialization serves an HTTP 503 starting page. Health checking requires a 200 response. Shutdown can wait sequentially for HTTP draining, workers, scheduler, daily automation, backup and compaction, followed by account-state persistence. Docker and Unraid specify 20 seconds of grace.

**D-E-032 — E2 — Pause, offline and durable removal**

`crates/server/src/worker.rs:816–878`, `crates/server/src/api.rs:3519–3535`, `crates/server/src/connections.rs:250–255`, `crates/server/src/group_removal.rs:35–59,70–98,135–154`, `crates/engine/src/jobs/group_crawl.rs:174–193`, `crates/engine/src/catalog/group_removal.rs:68–75,565–574`.

Pause suppresses new claims, while offline suppresses network work and triggers network-job requeue. Pending removal choices are stored under `group_removals`. Recovery clears the stored choice when `group_epochs` returns any error. The queried function can report both missing-record and general database failures.

**D-E-033 — E2 — Resource accounting**

`crates/engine/src/jobs/crawl.rs:35,1699–1712,1776`, `crates/engine/src/catalog/repository.rs:1413–1415`, `crates/engine/src/media/prefetch.rs:21,176–179,208–238`, `crates/server/src/playback_api.rs:28–39,57–65,341–365`, `crates/engine/src/media/playback.rs:448–460`, `crates/engine/src/retrieval/mod.rs:25`.

Crawl estimates use 400 bytes per header. Catalog accounting includes the Message-ID index. Prefetch is constrained by switches, profile and three maximum candidates. Generated playback is limited to two concurrent streams and a policy-selected recipe. In-memory retrieval has a 128 MiB ceiling, with a finished local file accepted separately.

**D-E-034 — E2 — Frozen contract delta**

`crates/contracts/src/query.rs:4,82–165,241–244,317–324`; comparison against `1744f77`, commits `9c296b2` and `a17779d`.

The frozen query contract gained media attributes and a `Matches` predicate while retaining semantic version 1. The inspected comparison showed no changes to `migrations/0001_init.sql`, `crates/engine/src/catalog/interface.rs` or the v21 master plan. Approval records for the query changes were outside available evidence.

### Documentation and unavailable evidence

**D-E-035 — E3 — Documentation disagreements**

`README.md:10–11,20`, `docs/SECURITY_MODEL.md:13–21,61–62`, `docs/ARCHITECTURE.md:7,28,32–36`, `docs/DEPLOYMENT.md:29–39,54,89–92,111–112,144–156,186–209`, `docs/DATA_MODEL.md:13–31`, `docs/INSTALL.md:16–39,147–150`, `docs/specifications/PLAN_AMENDMENTS_v21.1.md:14,24–26,34–35,78,98–106`.

Documents disagree about the native shell, Message-ID indexing, evidence qualification, Linux vault encryption, release automation and current roadmap. Deployment's specific 128 MiB subtitle statement remains consistent with the inspected media path.

**D-E-036 — E3 — Parent execution evidence**

Parent-supplied Windows 11 verification results dated 2026-12-26, as summarized in Section 1. No independent re-execution or raw log inspection.

**D-E-037 — E4 — Deployment and interruption exposure**

Assumes an interrupted catalog replacement, a permitted custom data folder inside an installer-owned directory, a prolonged migration, or a locally shared permissionless volume. The operational consequences follow from source ordering and configuration. Their frequency and runtime manifestations require controlled qualification.

**D-E-038 — E5 — External and dynamic verification**

Unavailable checks include live GitHub branch protection, approval history, actual GHCR ownership and published digests, current RustSec results, WebView2 traffic observation, Linux and Windows process confinement tests, real installer lifecycle execution, recovery fault injection and final artifact/license examination.

---

## 5. Detailed findings

### D-F-001: Tier B restore can leave an incomplete live catalog transition

- **Primary audit ID / related IDs:** 36 / 07, 37.
- **Type / severity / confidence / evidence class:** defect / P1 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** Catalog durability and restore integrity, `storage/lifecycle.rs`, Windows and Linux, partial.
- **Observed condition:** Restore preserves the old database and sidecars, removes the live WAL and shared-memory sidecars, then renames the staged database into place. Startup has explicit compaction recovery but an equivalent restore transition was not established.
- **Expected condition and source of expectation:** The deployment restore procedure and storage durability requirements require a failed or interrupted restore to preserve an unambiguous recoverable catalog.
- **Evidence references and reproduction steps:** D-E-029–030. Inspect `swap_catalog` at `lifecycle.rs:692–732` and normal startup at `repository.rs:797–804`. No fault injection performed.
- **Impact, likelihood/exposure and preconditions:** An interruption or final rename failure after sidecar removal can leave the old main database without its outstanding WAL. Previously committed data may disappear from the active catalog until manually recovered.
- **Root cause or suspected cause:** The live replacement comprises separate filesystem operations without a durable restore-state transition.
- **Simplest recommended remedy:** Establish a recoverable restore protocol that preserves the old database and its sidecars as a unit, records the intended transition, and reconciles interrupted replacements before ordinary catalog opening.
- **Alternatives and tradeoffs:** Safely checkpoint the old state before replacement where possible. This still requires explicit recovery for failed replacement and unsupported filesystem semantics.
- **Dependencies, migration/compatibility risks, relative effort:** Storage and catalog ownership, filesystem-specific synchronization and old backup handling. **L**.
- **Acceptance criteria and verification procedure:** Exercise interruption at each transition with outstanding committed WAL records, rename failure and low disk. Restart must select a complete old or new catalog, verify identity and preserve recovery copies.
- **Recommended disposition:** `fix_now`.
- **Counterexample, mitigations, reviewer and disproof outcome:** Specialist D confirmed retained originals and staged quick-check significantly reduce risk. The retained hard-link/copy directory provides manual recovery, but ordinary startup does not establish automatic restoration of removed sidecars. P1 retained.
- **Limitations / open questions:** Actual data-loss frequency is unmeasured. Power-loss behavior remains unverified.

### D-F-002: Installer cleanup can remove custom data folders inside program-owned trees

- **Primary audit ID / related IDs:** 34 / 33, 36, 37.
- **Type / severity / confidence / evidence class:** defect / P1 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** Installation, update, uninstall and data preservation, Windows NSIS and Linux scripts, partial.
- **Observed condition:** Linux update and uninstall recursively delete program trees. Windows recursively deletes UI and third-party subtrees. Custom data selection does not establish disjointness from those cleanup targets.
- **Expected condition and source of expectation:** Installer and uninstall documentation explicitly promise preservation of catalog, settings and downloads.
- **Evidence references and reproduction steps:** D-E-027–028. Compare `install.sh:49–89` and `bindiggity:69–76` with NSIS `175–188,256–279` and `bootstrap.rs:236–279`. Review synthetic overlapping-location cases without using personal data.
- **Impact, likelihood/exposure and preconditions:** A user choosing an otherwise valid data location inside a directory later replaced or recursively removed can lose catalog, downloads and colocated backups. Defaults are disjoint.
- **Root cause or suspected cause:** Installer-owned paths and application-owned data roots have no shared exclusion invariant.
- **Simplest recommended remedy:** Reject overlapping roots when selecting data or installing. Check canonicalized existing roots before cleanup and preserve unexpected data-bearing directories.
- **Alternatives and tradeoffs:** Replace recursive cleanup with a manifest of installed files. This increases packaging bookkeeping but protects unrelated files.
- **Dependencies, migration/compatibility risks, relative effort:** Existing custom installations need a safe detection and relocation procedure. **M**.
- **Acceptance criteria and verification procedure:** Clean install, upgrade, failed upgrade and uninstall must preserve sentinel data under permitted custom locations. Overlapping and redirected locations must be refused safely or preserved.
- **Recommended disposition:** `fix_now`.
- **Counterexample, mitigations, reviewer and disproof outcome:** Specialist D checked the Windows package test. It preserves `UsenetData` directly beneath the installation root, which is outside the two recursively deleted branches. That case does not cover all selectable locations.
- **Limitations / open questions:** No installer was executed. Actual customer adoption of overlapping locations is unknown.

### D-F-003: Public image publication is independent of mandatory qualification and CI completion

- **Primary audit ID / related IDs:** 31 / 29, 34, 36, 39.
- **Type / severity / confidence / evidence class:** validation_gap / P1 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** Release governance, mandatory acceptance evidence, GitHub Actions, partial.
- **Observed condition:** The publish job depends on version and collected packages. Neither successful full CI at the intended revision nor `validate_traceability.py --release` is a required workflow dependency. Parent evidence leaves 364 mandatory requirements without full evidence.
- **Expected condition and source of expectation:** The repository provides an explicit release validation mode. The amendments identify qualification as a release blocker.
- **Evidence references and reproduction steps:** D-E-021–022, D-E-035–036. Compare `release.yml:20–55,78–100`, `ci.yml:132–164` and `validate_traceability.py:138–145`.
- **Impact, likelihood/exposure and preconditions:** A manually initiated publish can promote a tested package while other product, security or regression gates remain unresolved. The container push occurs before the draft release is created.
- **Root cause or suspected cause:** Packaging qualification and product-release qualification are separate workflows with no enforced dependency.
- **Simplest recommended remedy:** Require successful revision-bound CI, mandatory release validation and explicit release authorization before any external image push.
- **Alternatives and tradeoffs:** Define a separately approved prerelease capability scope and a distinct restricted publication channel. Preserve the full release gate.
- **Dependencies, migration/compatibility risks, relative effort:** Owner-approved release policy, acceptance evidence ownership and remote repository configuration. **M**.
- **Acceptance criteria and verification procedure:** An unmet mandatory gate or failed CI must prevent publication. Verify the promoted artifact is the tested artifact for the approved commit.
- **Recommended disposition:** `before_release`.
- **Counterexample, mitigations, reviewer and disproof outcome:** Specialist D confirmed main-only publishing, version checks, artifact reuse, restricted write permissions and package tests. Those controls do not independently establish product qualification. P1 retained.
- **Limitations / open questions:** Remote rules and external human approvals are E5. This finding concerns the audited workflow's enforceable prerequisites.

### D-F-004: The exFAT exception covers sensitive runtime and browser data

- **Primary audit ID / related IDs:** 07 / 33, 34, 39.
- **Type / severity / confidence / evidence class:** security_privacy_risk / P2 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** SEC-001, SEC-010, SEC-012, Windows private roots and shell, partial.
- **Observed condition:** The accepted exFAT exception skips permission verification for a root containing bootstrap material, browser profile, catalog, logs and backups. Shell startup also writes the initial nonce to disk.
- **Expected condition and source of expectation:** The approved storage exception permits exFAT after informed consent. Authentication bootstrap and browser session material still require a clearly bounded trust model.
- **Evidence references and reproduction steps:** D-E-010–013, D-E-016, D-E-035. Trace `shell/mod.rs:209–230` to `app.rs:95–108` and `private_root.rs:392–434`.
- **Impact, likelihood/exposure and preconditions:** Other locally permitted users or programs may read or alter sensitive runtime data on mounted permissionless storage. The unconsumed startup code has a narrower but security-sensitive exposure window.
- **Root cause or suspected cause:** A volume-wide exception applies to runtime security state as well as user-selected bulk content.
- **Simplest recommended remedy:** Keep shell bootstrap material in memory and place browser state and other security-sensitive runtime data in a protected per-user location. Explicitly describe residual catalog and backup exposure.
- **Alternatives and tradeoffs:** Restrict the permissionless option to selected content storage, or retain the broader exception with explicit owner risk acceptance and reduced functionality.
- **Dependencies, migration/compatibility risks, relative effort:** Existing root identity, WebView profile migration and portable-volume behavior. **L**.
- **Acceptance criteria and verification procedure:** Demonstrate that a second local account cannot obtain reusable shell authentication state from an accepted exFAT root. Verify worker access separately on NTFS and exFAT.
- **Recommended disposition:** `before_release`.
- **Counterexample, mitigations, reviewer and disproof outcome:** Specialist D confirmed explicit warnings, persisted consent, root identity checks, DPAPI and independent AppContainer launch controls. Permissionless storage remains material. No AppContainer confinement bypass is established.
- **Limitations / open questions:** Cross-account filesystem behavior and WebView2 storage protection need Windows execution.

### D-F-005: Default Linux deployment leaves provider credentials and backup contents dependent on filesystem privacy

- **Primary audit ID / related IDs:** 07 / 34, 37, 39.
- **Type / severity / confidence / evidence class:** security_privacy_risk / P2 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** Credential confidentiality, backup privacy, Docker, Unraid and Linux, partial.
- **Observed condition:** No vault key produces plaintext provider credentials. Both Compose examples leave vault-key setup commented. Unraid supplies the administrator hash through an environment variable. Tier B includes catalog-stored archive passwords, and Tier A contains potentially sensitive user intent.
- **Expected condition and source of expectation:** Security-model credential protection and deployment guidance require clear secret handling and restricted backup access.
- **Evidence references and reproduction steps:** D-E-008, D-E-013, D-E-026. Inspect `credentials.rs:363–380`, both Compose configurations and the Unraid template.
- **Impact, likelihood/exposure and preconditions:** Copied roots, backups, shared administrative tooling or exposed container configuration may disclose sensitive data. A password verifier is sensitive even though it is not a plaintext password.
- **Root cause or suspected cause:** Encryption is optional and covers the provider vault only. Deployment defaults prioritize initialization convenience.
- **Simplest recommended remedy:** Provide first-class key-file provisioning for all remote templates, prefer file-based administrator secrets, and explicitly identify backup sensitivity and protected off-volume storage requirements.
- **Alternatives and tradeoffs:** Require encrypted storage before credential persistence, or provision an explicitly acknowledged plaintext mode for installations unable to manage a separate key.
- **Dependencies, migration/compatibility risks, relative effort:** Key recovery, existing plaintext migration, secret file ownership and Unraid configuration. **M**.
- **Acceptance criteria and verification procedure:** Verify encrypted saves, missing/wrong-key locking, migration, mount permissions, backup inspection and recovery using synthetic credentials.
- **Recommended disposition:** `before_release`.
- **Counterexample, mitigations, reviewer and disproof outcome:** Specialist D confirmed owner-only Unix root checks, runtime warnings, optional authenticated encryption and Docker secret support. The default posture remains weaker than the available configuration.
- **Limitations / open questions:** Host full-disk encryption and external backup protection are installation-specific.

### D-F-006: Global login throttling can deny legitimate administrator access

- **Primary audit ID / related IDs:** 07 / 37.
- **Type / severity / confidence / evidence class:** design_risk / P2 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** SEC-001, SEC-005, Docker and remote authentication, implemented_unverified.
- **Observed condition:** A single global collection of recent authentication failures is checked before password verification. All clients share its limit.
- **Expected condition and source of expectation:** The single-user service requires both password guessing resistance and reasonable administrative availability.
- **Evidence references and reproduction steps:** D-E-003. `auth.rs:513–540,557–576,849–875`.
- **Impact, likelihood/exposure and preconditions:** On a remotely reachable installation, repeated failed authentication activity can prevent the legitimate owner from creating a session.
- **Root cause or suspected cause:** The global throttle doubles as an availability gate for every client.
- **Simplest recommended remedy:** Preserve bounded verification concurrency and global protection, add source-aware throttling at a trusted network boundary and document a safe administrator recovery procedure.
- **Alternatives and tradeoffs:** Restrict remote access to a trusted network or VPN. Avoid trusting arbitrary forwarded-address headers.
- **Dependencies, migration/compatibility risks, relative effort:** Reverse-proxy and deployment trust configuration. **S**.
- **Acceptance criteria and verification procedure:** Independent synthetic clients must demonstrate bounded failed-login work, recovery after the configured interval and continued availability under the approved deployment model.
- **Recommended disposition:** `before_release`.
- **Counterexample, mitigations, reviewer and disproof outcome:** Specialist D confirmed the throttle is intentional, existing sessions remain available and verification concurrency is constrained. The availability tradeoff remains.
- **Limitations / open questions:** Actual exposure depends on upstream access restrictions.

### D-F-007: Large import admission does not account for aggregate memory consumption

- **Primary audit ID / related IDs:** 38 / 07, 37.
- **Type / severity / confidence / evidence class:** design_risk / P2 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** NZB ingestion, resource profiles, HTTP availability, all platforms, partial.
- **Observed condition:** The application permits 128 concurrent handlers and input bodies of up to 193 MiB for NZB requests. Request admission does not distinguish large buffered imports from small lookups.
- **Expected condition and source of expectation:** Resource budgeting and bounded ingestion should constrain aggregate process memory as well as individual input size.
- **Evidence references and reproduction steps:** D-E-007, D-E-019, D-E-033. Compare `api.rs:304–306,342–358,3014–3094`.
- **Impact, likelihood/exposure and preconditions:** Overlapping authenticated imports or previews may produce substantial memory pressure, especially in containers. The theoretical maximum for the buffered bodies alone is approximately 24.1 GiB, excluding parser allocations.
- **Root cause or suspected cause:** The common semaphore budgets request count, while buffered input and parsed structures have variable costs.
- **Simplest recommended remedy:** Introduce a separate, profile-aware large-document admission budget before buffering and parsing. Release reservations on cancellation and completion.
- **Alternatives and tradeoffs:** Incremental parsing or temporary-file staging reduces memory demand but changes cancellation, filesystem and validation behavior.
- **Dependencies, migration/compatibility risks, relative effort:** HTTP extractors, cancellation handling and resource profiles. **M**.
- **Acceptance criteria and verification procedure:** Concurrent synthetic document workloads must stay within a published memory budget, maintain ordinary request availability and reject or queue excess work predictably.
- **Recommended disposition:** `before_release`.
- **Counterexample, mitigations, reviewer and disproof outcome:** Specialist D confirmed authentication, individual document limits and total handler admission. Those controls reduce exposure but do not establish an aggregate byte ceiling.
- **Limitations / open questions:** The 24.1 GiB figure is arithmetic, not measured RSS. Real concurrency and allocator behavior remain unmeasured.

### D-F-008: Container readiness and shutdown timing do not cover the complete lifecycle

- **Primary audit ID / related IDs:** 37 / 34, 36, 38.
- **Type / severity / confidence / evidence class:** design_risk / P2 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** Health checking, migrations, graceful termination, Docker, Unraid and Linux service, partial.
- **Observed condition:** Slow migration responds with 503 while health checking requires 200. Container termination allows 20 seconds. The server's sequential shutdown timeouts can total 30 seconds before final persistence. Linux's normal launcher waits ten health-check attempts.
- **Expected condition and source of expectation:** Deployment procedures should distinguish legitimate initialization from failure and allow the documented orderly shutdown path to finish.
- **Evidence references and reproduction steps:** D-E-028, D-E-031. `lib.rs:245–298`, Dockerfile line 75, Compose and Unraid stop configuration.
- **Impact, likelihood/exposure and preconditions:** Long migrations may appear unhealthy to automation. A slow shutdown may be forcibly terminated before the application completes its own bounded recovery and accounting work.
- **Root cause or suspected cause:** Deployment time budgets and application lifecycle budgets evolved separately.
- **Simplest recommended remedy:** Define separate initialization, readiness and liveness behavior. Align stop grace with the measured worst supported shutdown and explicit margin. Improve launcher feedback during upgrades.
- **Alternatives and tradeoffs:** Keep the current readiness semantics, prohibit health-triggered restart during migrations and document a sufficiently conservative supervisor configuration.
- **Dependencies, migration/compatibility risks, relative effort:** Packaging, startup, operations documentation and lifecycle testing. **S**.
- **Acceptance criteria and verification procedure:** Qualify prolonged migrations, slow active downloads, backup, compaction, blocked clients and termination. Healthy initialization must progress without an automatic restart loop.
- **Recommended disposition:** `before_release`.
- **Counterexample, mitigations, reviewer and disproof outcome:** Specialist D confirmed the current deployment guide explicitly warns against migration restarts and systemd has a 40-second timeout. Docker health failure alone does not prove a restart. The configured timing mismatch remains.
- **Limitations / open questions:** Timeout maxima are not measured shutdown durations. Supervisor behavior varies.

### D-F-009: Windows direct opening releases verified file identity before shell dispatch

- **Primary audit ID / related IDs:** 07 / 33, 34.
- **Type / severity / confidence / evidence class:** security_privacy_risk / P2 / medium / E2.
- **Affected requirements, components, platforms and implementation maturity:** SEC-003, file containment, Windows local-copy opening, partial.
- **Observed condition:** `saved()` opens and validates a managed file. `open()` intentionally closes that file, rebuilds the pathname and asks Windows to open it according to the final extension.
- **Expected condition and source of expectation:** A user action on a verified managed copy should dispatch the intended copy while preserving the approved extension and path restrictions.
- **Evidence references and reproduction steps:** D-E-018. Trace `saved_files_api.rs:86–138` to `file_opener.rs:34–57,96–115`.
- **Impact, likelihood/exposure and preconditions:** A concurrent writer capable of changing the managed namespace can cause the shell to resolve a different object after validation. Permissionless storage increases the relevance of that precondition.
- **Root cause or suspected cause:** The shell integration accepts a pathname after the verification handle has been released.
- **Simplest recommended remedy:** Preserve identity and restrictive sharing through dispatch where supported. Restrict direct opening on untrusted storage, or open a verified private copy.
- **Alternatives and tradeoffs:** Offer folder reveal only for weakly protected roots. This reduces convenience but avoids promising identity continuity.
- **Dependencies, migration/compatibility risks, relative effort:** Windows shell behavior, sharing modes, root capabilities and file size. **M**.
- **Acceptance criteria and verification procedure:** Controlled identity-change tests must demonstrate refusal or dispatch of the verified content. Cover NTFS, accepted exFAT and redirected parent paths.
- **Recommended disposition:** `before_release`.
- **Counterexample, mitigations, reviewer and disproof outcome:** Specialist D confirmed the extension allowlist, per-component managed opening, policy authorization and Windows-only loopback attachment. No arbitrary command execution was established.
- **Limitations / open questions:** Practical object replacement and downstream file-association behavior were not exercised.

### D-F-010: Security, architecture and rollback documentation disagree with production behavior

- **Primary audit ID / related IDs:** 32 / 07, 33, 36, 37.
- **Type / severity / confidence / evidence class:** defect / P2 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** Security model, README, reference architecture, migration runbook and plan amendments, partial.
- **Observed condition:** Documentation still describes the native shell as planned, underreports runtime RocksDB use, misstates qualification progress and lists implemented R5/R6 work as future work. Rollback guidance does not make the required restore-binary version explicit.
- **Expected condition and source of expectation:** Repository authority rules designate the amendments as current status. Operators require guidance that matches actual storage, authentication and recovery behavior.
- **Evidence references and reproduction steps:** D-E-008, D-E-011, D-E-021–025, D-E-029–030, D-E-035–036.
- **Impact, likelihood/exposure and preconditions:** Operators may misunderstand storage dependencies, network guarantees or encryption. A rollback attempted with the newer binary can migrate the old snapshot to a schema the previous binary refuses.
- **Root cause or suspected cause:** Several independently maintained status and deployment documents have diverged.
- **Simplest recommended remedy:** Update the documentation from the verified runtime paths. State which binary must restore a pre-upgrade snapshot and provide a tested recovery sequence using protected copies.
- **Alternatives and tradeoffs:** Maintain a single implementation-status matrix and link supporting documents to it. Preserve the frozen v21 specification.
- **Dependencies, migration/compatibility risks, relative effort:** Resolve D-F-001 and validate supported downgrade procedures. **S**.
- **Acceptance criteria and verification procedure:** Cross-check public documentation against a clean installation, a real schema upgrade and a rollback rehearsal. Verify all status claims against the evidence registry.
- **Recommended disposition:** `before_release`.
- **Counterexample, mitigations, reviewer and disproof outcome:** Specialist D verified that `docs/ARCHITECTURE.md` and `DEPLOYMENT.md` correctly distinguish the hybrid store from the derived index in several places. The 128 MiB subtitle requirement is supported by current code and is explicitly excluded from this finding.
- **Limitations / open questions:** Historical status statements can remain when clearly dated. The reason for skipped migration numbers was not established.

### D-F-011: Native build inputs and runtime images lack complete reproducibility evidence

- **Primary audit ID / related IDs:** 29 / 31, 34, 39.
- **Type / severity / confidence / evidence class:** validation_gap / P2 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** Dependency provenance, native packages, FFmpeg caching, release artifacts, partial.
- **Observed condition:** Build-stage base images and external Actions are pinned. Debian source resolution, native development packages and MSYS2 dependencies remain time-dependent. The Windows FFmpeg cache key is based on packaging files. The optional Caddy runtime image uses a version tag.
- **Expected condition and source of expectation:** Release provenance should identify security-sensitive build inputs and permit reconstruction or controlled refresh of shipped native components.
- **Evidence references and reproduction steps:** D-E-020–024, D-E-026. Inspect FFmpeg composite-action cache key, package installations and Docker stages.
- **Impact, likelihood/exposure and preconditions:** Fresh and cached builds of the same revision may incorporate different native dependency states. Native security updates may require deliberate cache invalidation.
- **Root cause or suspected cause:** Reproducibility controls cover source archives and Rust/npm locks more comprehensively than distribution toolchains and build caches.
- **Simplest recommended remedy:** Capture resolved package versions, checksums and build provenance. Bind cached FFmpeg output to a reviewed native dependency snapshot or explicit refresh epoch. Record deployment image digests.
- **Alternatives and tradeoffs:** Retain floating security-update inputs with scheduled rebuilds, fresh scanning and signed artifact provenance. This trades exact reconstruction for faster updates.
- **Dependencies, migration/compatibility risks, relative effort:** CI cache policy, package mirrors and release process. **M**.
- **Acceptance criteria and verification procedure:** Compare two clean and one cached build. All material input differences must be explained and represented in provenance. Confirm a native dependency update invalidates the appropriate cache.
- **Recommended disposition:** `before_release`.
- **Counterexample, mitigations, reviewer and disproof outcome:** Specialist D confirmed checksum validation, locked Cargo builds, pinned actions, digest-pinned Docker build bases and main-only Rust cache saves. No cache poisoning or compromised dependency was established.
- **Limitations / open questions:** Current registry metadata, security advisories and artifact contents are E5.

### D-F-012: Distributed license and corresponding-source completeness require artifact-level verification

- **Primary audit ID / related IDs:** 39 / 29, 34.
- **Type / severity / confidence / evidence class:** validation_gap / P2 / medium / E2.
- **Affected requirements, components, platforms and implementation maturity:** GPL project distribution, FFmpeg LGPL distribution, native static components, notices and SBOM, partial.
- **Observed condition:** Packaging includes FFmpeg source, flags, scripts and selected native license texts. Linux builds statically incorporate additional libraries, including libc. The audited build logic does not establish complete source/relink sufficiency for every incorporated native component or every distributed artifact.
- **Expected condition and source of expectation:** The selected distribution licenses and release policy require a verified inventory of shipped software and the source, notice and redistribution materials applicable to it.
- **Evidence references and reproduction steps:** D-E-020, D-E-023–024. Compare the generated component records and copied source directory with the actual linked artifact inventory.
- **Impact, likelihood/exposure and preconditions:** Public distribution without complete required materials may require package replacement, additional source publication or legal remediation.
- **Root cause or suspected cause:** The build verifies selected license declarations and produces notices, but complete distribution-level validation remains unavailable.
- **Simplest recommended remedy:** Conduct a release-artifact inventory and qualified license review covering the project, FFmpeg, libc, libvpx, Opus, bundled native code, frontend assets and source availability.
- **Alternatives and tradeoffs:** Use distribution arrangements that simplify source and relinking compliance where appropriate. Evaluate portability and sandbox consequences before changing native linkage.
- **Dependencies, migration/compatibility risks, relative effort:** Actual release binaries, exact source packages, SBOM and qualified legal review. **M**.
- **Acceptance criteria and verification procedure:** Reconcile the published artifact against its declared SBOM, notices, licenses and retrievable corresponding source. Record the review decision and any obligations for each distribution format.
- **Recommended disposition:** `before_release`.
- **Counterexample, mitigations, reviewer and disproof outcome:** Specialist D confirmed LGPL checks, source archives, license texts, DLL checks and CycloneDX generation. The previous absence of these mechanisms is resolved. No legal violation is asserted.
- **Limitations / open questions:** License interpretation, jurisdictions and actual distribution circumstances require a qualified reviewer. This is not legal certification.

### D-F-013: Frozen query-contract extensions lack available compatibility and approval evidence

- **Primary audit ID / related IDs:** 31 / 32, 36.
- **Type / severity / confidence / evidence class:** validation_gap / P3 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** Frozen shared DTOs, semantic version 1, saved queries and communication contracts, implemented_unverified.
- **Observed condition:** The previous baseline comparison contains 62 added lines in `crates/contracts/src/query.rs`, including new serialized enum variants. The semantic version remains 1.
- **Expected condition and source of expectation:** The repository requires lead escalation for frozen-contract changes and preserves versioned query semantics.
- **Evidence references and reproduction steps:** D-E-034. Compare `1744f77..3e36ea4` for the frozen files and review the identified commits.
- **Impact, likelihood/exposure and preconditions:** Older consumers and restored saved queries may handle new variants differently. Missing compatibility records make the intended version boundary difficult to determine.
- **Root cause or suspected cause:** Change-control evidence is separate from the source change and was not available to this review.
- **Simplest recommended remedy:** Retain an approval reference and compatibility statement. Add old/new serialized query fixtures and define behavior for unsupported variants.
- **Alternatives and tradeoffs:** A semantic version increment is appropriate only if compatibility analysis shows the existing version cannot represent the new behavior safely.
- **Dependencies, migration/compatibility risks, relative effort:** Lead, contract owner, frontend and backup compatibility. **S**.
- **Acceptance criteria and verification procedure:** Older query fixtures must remain interpretable, and unsupported newer queries must fail clearly without partial application. Approval provenance must be traceable.
- **Recommended disposition:** `before_dependency`.
- **Counterexample, mitigations, reviewer and disproof outcome:** Specialist D confirmed the changes are additive and existing semantics may remain valid. No unauthorized change or mandatory version increment is concluded.
- **Limitations / open questions:** PR approvals and remote review history were unavailable.

### D-F-014: Sensitive path text can enter structured error logs

- **Primary audit ID / related IDs:** 07 / 32, 37, 39.
- **Type / severity / confidence / evidence class:** security_privacy_risk / P3 / high / E2.
- **Affected requirements, components, platforms and implementation maturity:** SEC-009, log privacy, managed-download operations and support diagnostics, partial.
- **Observed condition:** Managed-path validation constructs errors containing filenames or relative paths. Those errors can propagate to full error interpolation in automatic deletion and other diagnostic logging paths. Deployment guidance states filenames are never logged.
- **Expected condition and source of expectation:** SEC-009 and the project's declared logging policy require controlled diagnostic fields and exclusion of sensitive content.
- **Evidence references and reproduction steps:** D-E-014. Follow `policies/mod.rs:305–331,474–485,1250–1276` through `automation.rs:257–263` and `contracts/src/error.rs:26–27`.
- **Impact, likelihood/exposure and preconditions:** Filesystem error conditions involving malformed or altered stored paths may expose sensitive filenames to log readers or exported support bundles.
- **Root cause or suspected cause:** Diagnostic formatting uses full domain error strings at security-sensitive logging boundaries.
- **Simplest recommended remedy:** Emit stable error categories and opaque identifiers for storage failures. Apply a common redaction mechanism before displaying or recording application errors.
- **Alternatives and tradeoffs:** Provide an explicit, temporary local diagnostic mode with clear privacy warnings and restricted retention.
- **Dependencies, migration/compatibility risks, relative effort:** Logging taxonomy and support documentation. **S**.
- **Acceptance criteria and verification procedure:** Synthetic filename, subject, credential and Message-ID markers must be absent from normal logs and exported diagnostic reports across representative error paths.
- **Recommended disposition:** `before_release`.
- **Counterexample, mitigations, reviewer and disproof outcome:** Specialist D confirmed fixed credential parsing errors, fixed login messages and the location-only Windows panic hook. No observed credential disclosure. The broader filename exclusion claim remains unsupported.
- **Limitations / open questions:** Actual emitted production log contents were not inspected. Trigger frequency is unknown.

---

## 6. Positive assurances and threat model

### Threat and trust-boundary inventory

| Asset or boundary | Actors and exposure | Verified controls | Remaining qualification |
|---|---|---|---|
| Administrator credential and session | Remote clients, proxy operators, other users on a shared host | Argon2id floor, fresh session material, cookie controls, expiry, throttle | Global lockout and upstream access controls |
| Loopback bootstrap | Local accounts, browser profile, selected storage | One-time exchange, exact authority, early fragment removal | exFAT, startup code persistence and browser profile |
| HTTP API | Browser origins, reverse proxy, authenticated owner | Host/Origin validation, CSRF on mutations, session checks | Expensive GET behavior and dynamic proxy verification |
| Catalog and Message-ID index | NNTP data, imports, local filesystem writers | SQLite transactions, checked paths, contained RocksDB environment | Name-based races and permissionless volumes |
| Untrusted media | Posted files, malformed containers, decoder processes | Process isolation, typed arguments, fixed protocols, resource ceilings | Actual cross-platform confinement and transport timing |
| Provider secrets | Local accounts, container operators, backup owners | DPAPI, optional AEAD vault, endpoint matching, TLS | Plaintext defaults and key recovery |
| Downloads and local opening | Untrusted filenames, concurrent local writers, OS associations | Managed components, allowlist, deletion identity checks | Shell handoff identity |
| Backups and restore | Operator-selected snapshots and copied roots | Staging, digest support, SQLite check, retained previous catalog | Restore transition and backup confidentiality |
| Logs and browser preferences | Local users and support recipients | Rotating logs, fixed credential errors, manual recent-search clearing | Path redaction, retention and logout behavior |
| Third-party pages | GitHub, Ko-fi and payment services | User action, fixed links, restrictive frame policy, no-referrer | Privacy notice and actual browser network behavior |
| Release infrastructure | Contributors, CI maintainers, package registries, release operator | Pinned actions, scoped permissions, checksums, locked packages | Release gate, native-input provenance and signing |

### Additional assurances

**Authentication and CSRF**

- The inspected authority checks reject alternate Host values and conflicting Origin headers. This materially supports DNS-rebinding resistance.
- Forwarded headers were not used to reconstruct the configured authority in the inspected authentication path.
- Bootstrap consumption is serialized. Successful login generates new session material.
- The ordinary authenticated read endpoints accept an absent Origin, consistent with browser media usage. Media GETs can trigger retrieval, cache creation and metadata recording. This deserves explicit treatment as resource-consuming behavior, although no administrative GET-only mutation bypass was established.
- Header personalization and media cache controls are materially stronger than generic static serving.

**Sandboxing**

- Linux lockdown precedes worker request processing and tool execution.
- Normal thumbnail and video workflows have distinct process and syscall requirements.
- Windows confinement combines AppContainer, Job Object, handle restrictions and suspended startup.
- Exactly five environment variables are supplied in the audited Windows launch block.
- Video jobs are generated from typed data. The reviewed code does not concatenate arbitrary imported filenames into shell commands.
- Production diagnostic worker operations remain compiled. The inspected broker does not expose them through ordinary thumbnail requests.

**Cryptography and storage**

- The encrypted Linux provider vault has root binding and authenticated metadata.
- Provider credential reuse requires matching endpoint identity.
- An unreadable encrypted vault is treated as locked.
- The inspected NNTP client uses certificate and hostname verification.
- Windows private directories have explicit DACL and owner checks where supported.
- Managed deletion includes content verification and identity checks.
- NZB declarations do not establish arbitrary external-entity fetching in the reviewed parser.
- Archive handling is bounded inspection. General archive extraction was not observed.

**Delivery and supply chain**

- The Docker images used as build bases carry content digests.
- External Actions inspected in the four assigned workflows and Windows FFmpeg composite action are SHA-pinned.
- Cargo builds use locked dependency resolution in CI.
- The application package contains license and SBOM generation steps.
- The Docker runtime is non-root. Compose drops capabilities and enables a read-only root filesystem.
- No prohibited AI/ML runtime dependency was identified through the parent lockfile result and inspected manifests. The finite denylist cannot demonstrate absence of all possible embedded functionality.

### Disproof qualifications

These are implementation-level assurances. None establishes universal sandbox enforcement, absence of security defects, actual certificate-negotiation behavior, registry authenticity or full runtime compliance.

In particular, the 250 ms revocation constant should not be described as a universal deadline covering every production stream. Its checked-authorizer integration, ordinary reader path, generated playback and kernel/proxy buffering require separate runtime evidence.

---

## 7. Cross-domain dependencies and open questions

### Recommended dependency order

| Order | Work | Dependencies |
|---|---|---|
| 1 | D-F-001 and D-F-002, protect recovery and installer-owned data boundaries | Catalog, storage, desktop, packaging |
| 2 | D-F-003, enforce release qualification | Parent acceptance analysis, CI, release owner |
| 3 | D-F-004, 005 and 009, settle storage and credential trust boundaries | Security, Windows shell, deployment |
| 4 | D-F-006, 007, 008 and 014, bound availability and diagnostic exposure | Server, jobs, operations |
| 5 | D-F-011 and 012, qualify distribution inputs and accompanying materials | Supply chain, packaging, licensing |
| 6 | D-F-010 and 013, reconcile documentation and compatibility records | Lead, contract owner, documentation |
| 7 | Complete dynamic qualification | Independent testing, supported execution environments |

### Further operational observations for parent reconciliation

**Group-removal recovery**

`crates/server/src/group_removal.rs:146–152` treats any `group_epochs` error as evidence that removal completed, then attempts to clear the pending choice. `crates/engine/src/catalog/group_removal.rs:565–574` can return other database failures.

This is a concrete recovery concern for the specialist responsible for catalog/jobs reliability. Preserve pending removals on indeterminate read failures and distinguish confirmed absence from transient failure. Suggested preliminary rating is P2, pending deduplication with that specialist's findings.

**Migration numbering**

The active migration table intentionally jumps from 9 to 12. The inspected locally reachable history did not establish migrations 10 and 11 or an approved reservation explanation. There is no demonstrated runtime failure from the numbering gap itself. Preserve existing numbering and document the reason. Check historical/interim schema compatibility before accepting a version 10 or 11 database.

**Rollback**

The older baseline rejects schemas above version 9. The current restore routine opens its staged snapshot with the current binary, bringing it forward. Restoring a pre-upgrade backup with the wrong binary may therefore defeat rollback. A real downgrade rehearsal should establish the correct executable, snapshot, root lock and backup handling sequence.

**WebView2 network confinement**

The implementation uses navigation handlers, fixed external destinations, browser switches and CSP. Those mechanisms have different scopes. Validate main/detached windows, background services, authentication components, downloads, redirects and browser subresources with the shipped WebView2 version.

**Windows packaging**

`CloseApp` probes four executable filenames but omits `ffprobe.exe`. The uninstaller's manual root JSON decoding is used for display, and a destructive operation driven directly by that decoded value was not identified. The installer accepts a Windows 10-or-later check while displaying Windows 11 requirements. The supported OS boundary should be reconciled.

Per-user installation under `%LOCALAPPDATA%` and unsigned packages are deliberate deployment choices. The reviewed DLL import check applies to the FFmpeg pair. Complete application, installer and WebView2 native-loader behavior remains unverified. No DLL search-order compromise is asserted.

**CI reuse**

The inspected main-only Rust cache save condition, SHA-pinned Actions, two-parent matching-tree checks and ancestry checks materially constrain reuse. No supported claim of cache poisoning or skipped-check exploitation was established. The plan's successful-run lookup and cache-presence checks do not replace independent revision-bound release qualification.

**Data retention and privacy**

Provider passwords, archive passwords, recent searches, browser storage, backup history, logs and WebView data require separate retention and deletion descriptions. A user clearing browser search history does not necessarily remove saved searches, backup copies or catalog-derived content. Qualified privacy review should determine what disclosures and retention controls are appropriate for the actual distribution jurisdictions.

### Cost model

The following figures are projections from code and documented assumptions, not performance measurements.

| Workload | Indicative catalog estimate |
|---|---:|
| 1 million articles | 400 MB |
| 10 million articles | 4 GB |
| 100 million articles | 40 GB |
| 1 billion articles | 400 GB |

The estimate is based on `CATALOG_BYTES_PER_HEADER = 400`. Real storage includes a workload-dependent mixture of SQLite pages, Message-ID index, WAL, temporary files, retained backups, thumbnails, downloads and compaction workspace. Confirm whether the measured estimate already incorporates the index before adding it separately.

Two retained full backups of a 40 GB catalog can consume roughly 80 GB in addition to the live catalog, before staging and free-space reserves.

Other cost considerations:

- RocksDB's static C++ build and bindgen contribute substantial build and CI requirements. The runtime Message-ID index gives the dependency an actual production purpose.
- FFmpeg conversion consumes CPU, while native playback and repackaging avoid some conversion work. The inspected two-stream limit and conversion policy are useful controls.
- Prefetch and repeated requests for uncached media can amplify NNTP transfer relative to visible consumption.
- On-demand index rebuilds trade startup cost for later work during the first affected write/import.
- Resource claims should be measured against realistic provider limits, duplicate rates, article sizes, media formats and concurrent workloads.

---

## 8. Missing checks and blockers

| Priority | Required verification | Status | Release significance |
|---|---|---|---|
| P1 | Complete Rust workspace tests on a host without the current linker/resource limitations | E5 | Required |
| P1 | Resolve and rerun the 72 failing frontend tests under the supported Node toolchain | Parent failure | Required |
| P1 | Restore interruption and installer data-preservation fault tests | E5 | Required |
| P1 | Revision-bound CI and mandatory evidence release gate | E2 gap | Required |
| P1 | Windows AppContainer/Job Object and Linux Landlock/seccomp execution qualification | E5 | Required |
| P1 | Live authorization and revocation transport-bound tests across original and generated delivery | E5 | Required |
| P2 | Current RustSec/cargo-deny results for both shipped targets | E5 | Required |
| P2 | Real Unraid deployment, reverse proxy and filesystem behavior | E5 | Required for Unraid support |
| P2 | WebView2 external traffic and permissionless-volume tests | E5 | Required for Windows support |
| P2 | Release artifacts, native component inventory, corresponding source and licensing review | E5 | Required before public distribution |
| P2 | Branch protection, workflow trust settings, protected environments and approval history | E5 | Required governance confirmation |
| P2 | GHCR image ownership, actual published image digest and release promotion | E5 | Required before template distribution |
| P2 | Backup privacy, key recovery and retention assessment | E5 | Required |
| P3 | Frozen contract approval and historical migration-number rationale | E5 | Required compatibility record |
| P3 | Representative storage, memory, bandwidth and CI-cost measurements | E5 | Required before publishing capacity claims |

### Final specialist disposition

- **Public release:** Hold.
- **Continued development:** Proceed with prioritized remediation.
- **Assigned coverage:** All ten areas addressed.
- **Deferred area 44:** Untouched.
- **Independent execution:** None.
- **Repository modifications:** None.
- **Prior findings:** Ten reconciled.
- **Residual uncertainty:** Dynamic security, deployment, qualification and legal evidence remain incomplete.

### Worker report

```json
{
  "task_id": "specialist-D-wave-1-security-delivery-governance",
  "status": "ready_for_review",
  "requirements": [
    "07",
    "29",
    "31",
    "32",
    "33",
    "34",
    "36",
    "37",
    "38",
    "39"
  ],
  "commit_sha": "3e36ea499d30600b1af85a6b314b1fdb1e3bb08e",
  "files_changed": [],
  "tests_passed": 0,
  "tests_failed": 0,
  "tests_skipped": 0,
  "contract_changed": false,
  "security_impact": "Read-only review. Material unresolved controls concern storage privacy, resource admission, file identity continuity, diagnostic redaction and release qualification. No security changes performed.",
  "performance_impact": "No runtime changes. Identified aggregate import memory exposure, lifecycle timing mismatches and capacity qualification needs.",
  "blockers": [
    "Independent execution prohibited by assigned read-only audit mode",
    "Parent Rust test execution blocked by Windows resource and linker limitations",
    "Parent frontend test suite has 72 unresolved failures",
    "Mandatory release evidence incomplete",
    "Current local cargo-deny results unavailable",
    "Remote governance and final distribution artifacts unavailable",
    "AgentMemory MCP unavailable"
  ],
  "evidence_paths": [
    "crates/server/src/",
    "crates/desktop/src/",
    "crates/media-worker/src/",
    "crates/video-job/src/lib.rs",
    "crates/engine/src/",
    "crates/cold-store/",
    "crates/contracts/src/query.rs",
    "migrations/",
    "frontend/src/",
    ".github/workflows/",
    ".github/actions/windows-ffmpeg/action.yml",
    "packaging/",
    "scripts/validate_traceability.py",
    "scripts/audit_lockfiles.py",
    "scripts/generate_third_party.py",
    "scripts/test_packages.py",
    "scripts/test_windows_packages.py",
    "docs/",
    "audit-report/FINDINGS.csv"
  ],
  "remaining_work": [
    "Parent reconciliation and stable finding ID assignment for D-F-001 through D-F-014",
    "Reconcile group-removal recovery concern with catalog and jobs specialist",
    "Resolve restore, installer preservation and publication qualification findings",
    "Complete dynamic security and cross-platform package qualification",
    "Conduct artifact-level licensing and provenance review",
    "Retain audit ID 44 for Phase 4"
  ]
}
```

The worker test counters reflect this specialist's zero-execution assignment. Parent results are recorded separately in Section 1.