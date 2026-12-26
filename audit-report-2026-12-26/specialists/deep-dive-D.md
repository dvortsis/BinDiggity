# Specialist D: Blind-Spot Audit (Phase 5 deep dive)

**Baseline:** `3e36ea4`. HEAD `2fa2329` adds only audit reports; `crates`, `frontend/src`, `packaging` and `docs` are unchanged.

**Method:** static reading, plus one read-only permission query on this machine. I ran no builds, tests or programs and changed no files.

**Result:** seven new findings: one P2, three P3 and three P4. I found no P0 or P1 issue, no route missing session or CSRF checks, and no working sandbox escape.

| ID | Sev | Conf | Finding |
|---|---|---|---|
| D-F-015 | P2 | high | Slow unauthenticated request bodies can use up all 128 handler slots |
| D-F-016 | P3 | high | `sets_of_file` ignores rule-based blocks (not covered by F-013) |
| D-F-017 | P3 | medium | The FFmpeg sandbox can call `prlimit64` on the server process |
| D-F-018 | P4 | high | Leftover plaintext vault temp files survive turning encryption on |
| D-F-019 | P3 | medium | The loopback session cookie reaches other local ports |
| D-F-020 | P4 | medium | Windows workers share one persistent writable AppContainer folder |
| D-F-021 | P4 | high | A second start fails with no visible message; `--quit` can report success early |

Requirement IDs are the closest match by registry title.

---

## Findings

### D-F-015: Unauthenticated slow request bodies can exhaust all API handler slots
- **Primary / related audit IDs:** 07 / 33, 34, 37
- **Type / severity / confidence / evidence:** security and availability / **P2** / high / **E2** (saturation itself not executed)
- **Affected:** SEC-005, SEC-014, PRD-012. Docker/Unraid remote mode; loopback has little exposure. Maturity: implemented.
  - `crates/server/src/api.rs:306` `HANDLERS`; `:342-369` `off_runtime`; `:300` layer order
  - Handlers that read the body first: `bootstrap_handler:581`, `login_handler:617`, `query_handler:927`, `create_selection_handler:1041`, `downloads_enqueue_handler:1352`, `crawl_estimate_handler:2126`, `jobs_enqueue_handler:2154`, `grouping_refresh_handler:2235`, and the set lock, reject, reorder, merge and split handlers from `:2346` to `:2476`
- **Observed:** `off_runtime` is the outermost layer. It takes one of 128 global permits and a blocking thread, then runs the handler, including its `Json` extractor. These handlers check Host, Origin and session only after the whole body has arrived. No body timeout exists, so a client that sends its body very slowly holds a slot without credentials or the correct Host.
- **Expected:** unauthenticated clients cannot hold a global slot indefinitely. The sub-routers already do this with `route_layer(authenticate_request)` (`api.rs:295`, `:485`).
- **Evidence and reproduction:** D-E-059, D-E-060. In a disposable instance, hold 128 incomplete login bodies open and measure `/api/v1/health`.
- **Impact, likelihood, preconditions:** the whole API stalls, including `/health`, so the container is marked unhealthy.
  - The Unraid template publishes port 8765 on the server (`docs/DEPLOYMENT.md:25`), so any LAN client that reaches it can do this directly.
  - The standard Compose file binds to 127.0.0.1, so exposure there depends on the proxy.
- **Root cause:** the concurrency permit covers network body reading, and the older routes authenticate inside the handler.
- **Simplest remedy:** move all routes except health, status, bootstrap and login under `authenticate_request`. For login and bootstrap, add a small body limit and a read timeout of about 10 s, applied before the permit is taken.
- **Alternatives and tradeoffs:** a global body timeout is simpler but could cut off slow NZB uploads. Relying on proxy buffering leaves Unraid's direct port exposed.
- **Dependencies, risk, effort:** no migration. Error precedence changes: 401/403 comes before 400/415. Effort **S–M**.
- **Acceptance and verification:** with 128 or more stalled unauthenticated bodies, `/health` and an authenticated query still answer within 2 s. Stalled bodies end at the timeout. A bad Host is rejected before the body is read.
- **Disposition:** `before_release`
- **Disproof check:** a disconnect releases the slot (`:345-346`), and axum's default body limit bounds size, but neither bounds time. axum 0.8.9's `serve` builds its connection without a timer or timeout. A search for timeout layers found none. **Survives.**
- **Limitations:** Caddy and Nginx buffering were not tested.

### D-F-016: `GET /files/{id}/sets` ignores rule-based blocks and exceptions
- **Primary / related audit IDs:** 07 / 13, 14; sibling of **F-013**
- **Type / severity / confidence / evidence:** privacy and policy consistency / **P3** / high / **E2**
- **Affected:** PRD-008, SEC-020. All platforms. Maturity: implemented.
  - `crates/engine/src/catalog/hand_made_sets.rs:308-350` `SqliteCatalog::sets_of_file`, filter at `:309-317`
  - `crates/server/src/api.rs:2548-2550` route handler
- **Observed:** the query has its own policy filter, covering only `logical_file`, `membership` and `real_set` rules. It omits `predicate` and `source_observation` rules and all exceptions. The route adds no visibility check.
- **Expected:** the same answer as `evaluate_permissions` (`policies/mod.rs:235-301`), which `duplicates`, `statuses`, `visible_file` and the review inbox already use.
- **Evidence and reproduction:** D-E-061. Hide one sender with a predicate rule, then request the sets of one of that sender's files.
- **Impact, likelihood, preconditions:** requires a signed-in user. Set titles and positions of rule-hidden files are still returned, and counts include hidden members. Files allowed by an exception are wrongly left out.
- **Root cause:** a second hand-written copy of the visibility rule.
- **Simplest remedy:** fix it together with F-013, using one shared visibility helper for both queries.
- **Alternatives and tradeoffs:** checking only the requested file in the route is smaller, but counts and positions stay wrong.
- **Dependencies, risk, effort:** no schema change. Large sets need a cost check. Effort **S** alongside F-013.
- **Acceptance and verification:** for direct, predicate, source and excepted rules, IDs, counts and positions match the normal browse result.
- **Disposition:** `fix_now`, in the F-013 work package
- **Disproof check:** F-013 names only `eligible_members`, so fixing that function leaves this one unchanged. The existing test (`hand_made_sets_tests.rs:148-152`) covers only a personal hide. **Survives.**
- **Limitations:** not executed against a catalog.

### D-F-017: The FFmpeg seccomp filter allows `prlimit64` on other processes
- **Primary / related audit IDs:** 07 / 34
- **Type / severity / confidence / evidence:** sandbox containment / **P3** / medium / **E2** for the filter, **E4** for the effect
- **Affected:** SEC-012, SEC-014. Linux and Docker, video tools only. Maturity: implemented.
  - `crates/media-worker/src/linux.rs:215-246` `TOOL` (`:230` `SYS_prlimit64`, `:225` `SYS_fcntl`)
  - `:304-307` `seccomp`, which matches syscall numbers only
- **Observed:** `prlimit64` is allowed with any arguments, including a process ID other than the caller's. The server and its worker run under the same user ID.
- **Expected:** a compromised decoder can affect only itself.
- **Evidence and reproduction:** D-E-062. Verify with a sandbox self-test that targets a dummy process under the same user ID.
- **Impact, likelihood, preconditions:** needs code execution inside FFmpeg first. It could then lower the server's resource limits and cause a denial of service outside the sandbox. I found no path to data access.
- **Root cause:** the allowlist has no argument filter for syscalls that can name another process.
- **Simplest remedy:** allow `prlimit64` only when both halves of argument 0 are zero, in the style of the existing `clone` check (`:314-328`).
- **Alternatives and tradeoffs:** a separate user ID or PID namespace is stronger but conflicts with the unprivileged container design. Removing the syscall may break libc start-up.
- **Dependencies, risk, effort:** x86_64 and aarch64 both need testing. Effort **S**.
- **Acceptance and verification:** a call naming another process returns `EPERM`, a call on itself works, and all video jobs still pass on both architectures.
- **Disposition:** `before_release`
- **Disproof check:** Landlock as configured handles only filesystem rights, and dropped capabilities do not matter between processes of one user. Image decoding uses `BASE` only and is unaffected. **Survives as source evidence.**
- **Limitations:** the same-user kernel rule is from general knowledge and was not tested. Whether `fcntl` ownership and signal commands offer a similar path is an open question.

### D-F-018: Crash leftovers of the credential vault stay in plaintext after encryption is enabled
- **Primary / related audit IDs:** 07 / 33; related to F-039
- **Type / severity / confidence / evidence:** secret at rest / **P4** / high / **E2**
- **Affected:** SEC-016, PRD-009. Linux and Docker. Maturity: implemented.
  - `crates/engine/src/storage/credentials.rs:363-393` `write_vault`, temp name at `:377`
  - `:252-285` `use_vault_key_file`
- **Observed:** the vault is written to `runtime/.providers-<uuid>.tmp` and then renamed. The temp file is removed only when an error is returned, not after a crash or power loss. Nothing else in the code refers to that name. Enabling a key rewrites only the main vault and logs that it "is now encrypted".
- **Expected:** once the app reports encryption, no app-managed plaintext copy remains.
- **Evidence and reproduction:** D-E-063. Place a dummy `.providers-*.tmp` in a disposable root, start with a key file, and check whether it remains.
- **Impact, likelihood, preconditions:** needs a crash in a short window while no key was set, then someone obtaining a copy of the data volume. Unlikely, but it exposes provider passwords.
- **Root cause:** crash recovery covers `.root-*.tmp` (`private_root.rs:85-98`) but not this file.
- **Simplest remedy:** delete `runtime/.providers-*.tmp` when the root is opened, under the engine lock, using the existing `.root-*.tmp` pattern.
- **Alternatives and tradeoffs:** unnamed temp files avoid leftovers but are not supported on every filesystem.
- **Dependencies, risk, effort:** none. Effort **S**.
- **Acceptance and verification:** a leftover file is gone after start-up, with and without a key, and the main vault is unchanged.
- **Disposition:** `planned`
- **Disproof check:** files are owner-only, and Windows temp files are DPAPI-sealed. Neither protects a copied Linux volume. **Survives.**
- **Limitations:** old plaintext may also remain in filesystem snapshots or SSD blocks, which the documentation should mention.

### D-F-019: In browser mode the loopback session cookie is sent to other local ports
- **Primary / related audit IDs:** 07 / 39
- **Type / severity / confidence / evidence:** session exposure / **P3** / medium / **E2** for source, **E4** for takeover
- **Affected:** SEC-005, SEC-006. `bindiggity-app` with an ordinary browser. Maturity: implemented, with a documented gap.
  - `crates/server/src/auth.rs:699-703` `session_set_cookie_header`
  - `:315-329` `auth_status`; `:585-589` `expired`; `:722-743` `extract_cookie`
- **Observed:** cookies are not separated by port, so another service on `127.0.0.1` visited in the same browser receives `bindiggity_session`. `auth_status` returns the CSRF token to anyone presenting that cookie, and loopback sessions never expire.
- **Expected:** `docs/SECURITY_MODEL.md:13` names this cross-port leak as something to close and states that the planned filters are **not implemented**.
- **Evidence and reproduction:** D-E-064. Run a harmless local page on another port and check which cookie names it receives.
- **Impact, likelihood, preconditions:** needs an untrusted or compromised local service that the user opens in the same browser. It could then act as the user until the app restarts or the user signs out. A second service using the same cookie name can also sign the user out, because duplicates are refused.
- **Root cause:** all loopback services share one cookie host.
- **Simplest remedy:** serve and announce a random per-install address in `127.0.0.0/8`, so the host-only cookie is no longer shared. Add an idle expiry for loopback sessions.
- **Alternatives and tradeoffs:** a port-specific cookie name stops collisions but not the leak. Keeping the token in page memory breaks direct media URLs.
- **Dependencies, risk, effort:** bookmarks and explicit `BINDIGGITY_BIND` settings must keep working. Effort **M**.
- **Acceptance and verification:** a service on another `127.0.0.1` port receives no BinDiggity cookie, two instances do not sign each other out, and an idle session expires.
- **Disposition:** `planned`; until then, state the risk in `INSTALL.md`
- **Disproof check:** `HttpOnly` and `SameSite=Strict` do not separate ports. `BinDiggity.exe` is mitigated by its own browser profile and navigation limit, and Docker by its `__Host-` cookie on a dedicated hostname. **Survives for browser mode only.**
- **Limitations:** browser behaviour was not executed.

### D-F-020: Confined Windows workers share one persistent, writable profile folder
- **Primary / related audit IDs:** 07 / 34, 39
- **Type / severity / confidence / evidence:** sandbox containment and documentation / **P4** / medium / **E2** plus an observed folder permission; misuse **E4**
- **Affected:** SEC-012, SEC-015. Windows. Maturity: implemented.
  - `crates/desktop/src/worker_windows.rs:104-167` `profile`
  - `:180-205` `job`; `:289-304` `environment`; `:306-314` `start_confined`
- **Observed:** every image and video process uses the AppContainer `BinDiggity.MediaWorker`. On this machine its folder grants that container full, inherited access. The job object limits CPU, memory and process count, but not disk use or UI access.
- **Expected:** the code comment says "no access to files" (`:306`), and `SECURITY_MODEL.md:24` says "zero network/FS capabilities". Linux sets the file-size limit to 0.
- **Evidence and reproduction:** D-E-065. Use a sandbox self-test that tries to write inside its own profile folder.
- **Impact, likelihood, preconditions:** needs a compromised decoder. It could keep data between jobs or fill the user's disk. It gains no access to the catalog or credentials.
- **Root cause:** Windows creates per-container storage by default, and this was not accounted for.
- **Simplest remedy:** deny the container write access to its folder, or empty the folder between jobs. Correct both statements and add job UI restrictions.
- **Alternatives and tradeoffs:** a profile per run isolates best but adds start-up cost and cleanup work.
- **Dependencies, risk, effort:** FFmpeg and Windows start-up must work without writable temp space. Effort **S–M**.
- **Acceptance and verification:** a confined self-test cannot leave a file for a later job, and thumbnails and video still work.
- **Disposition:** `planned`
- **Disproof check:** the uninstaller deletes the profile (`installer.nsi:279`), but nothing clears it during use. **Survives.**
- **Limitations:** no confined write was attempted. Interference between running workers was not established.

### D-F-021: A second start can fail with no visible message, and `--quit` can report success early
- **Primary / related audit IDs:** 39 / 07, 34
- **Type / severity / confidence / evidence:** reliability / **P4** / high / **E2**
- **Affected:** PRD-010. `BinDiggity.exe`. Maturity: implemented.
  - `crates/desktop/src/shell/mod.rs:73-79`, `:92-98` `run`; `:183-239` `start`
  - `crates/desktop/src/shell/tray.rs:64-76` `Instance::claim`; `:80-111` `ask_running`
- **Observed:**
  - The instance mutex is taken first, but the tray window that a second start looks for is created only after folder selection and browser start-up.
  - A second start gives up after 5 s and writes the error to stderr, which this windowed program does not show. Mutex creation errors are reported the same way.
  - If the running process cannot be opened, `--quit` returns success without waiting (`:98-110`).
- **Expected:** the user sees why nothing opened, and `--quit` succeeds only once the app has ended.
- **Evidence and reproduction:** D-E-066. Leave the first start at the folder dialog for more than 5 s, then start the program again.
- **Impact, likelihood, preconditions:** likely during a slow first start. The program appears to do nothing. A process in the same session that holds the mutex name has the same effect.
- **Root cause:** the contact window is created last, and only `start` errors use a message box.
- **Simplest remedy:** show the existing message box for failures without `--quit`, and treat a missing process handle as an error for `--quit`.
- **Alternatives and tradeoffs:** creating the message window right after the mutex also removes the 5 s gap, but needs commands queued during start-up.
- **Dependencies, risk, effort:** `--quit` must stay silent for the installer. Effort **S**.
- **Acceptance and verification:** a second start during a long first start shows a message or opens the window. `--quit` never returns 0 while the app is running.
- **Disposition:** `planned`
- **Disproof check:** start-up errors do show a message box (`mod.rs:102-105`), and the installer rechecks for locked files after `--quit`. That limits upgrade risk but not the silent failure. **Survives.**
- **Limitations:** not executed.

---

## Evidence observations

| ID | Class | Observation |
|---|---|---|
| D-E-059 | E2 | `off_runtime` wraps every API route and takes its permit before extractors run. Routes at `api.rs:252-290` authenticate inside the handler; merged routers authenticate before the body. |
| D-E-060 | E2 | No timeout or concurrency layer exists in the workspace. axum 0.8.9 `serve` sets no connection timer, so hyper's header timeout has no timer to run on. |
| D-E-061 | E2 | `sets_of_file` repeats the incomplete policy filter of `eligible_members` (F-013). |
| D-E-062 | E2 | The seccomp filter inspects arguments only for `clone`. |
| D-E-063 | E2 | `.providers-` appears only where the temp file is created. |
| D-E-064 | E2 | `SECURITY_MODEL.md:13` acknowledges the cross-port cookie gap. It also still calls the shipped WebView2 shell "planned" (documentation drift, see F-037). |
| D-E-065 | E1 (permission read), E2 | The worker profile folder exists on this machine with full, inherited access for its container SID. |
| D-E-066 | E2 | The mutex is claimed at `mod.rs:92`; the tray window is created at `mod.rs:234`. |
| D-E-067 | E2 | **Rejected candidate:** `read_media_facts` discards the row from `visible_file`, but hidden and blocked files return an error (`catalog/read.rs:308-310`). An unknown ID only yields `facts: null`. |
| D-E-068 | E2 | GET requests without `Origin` are accepted. Same-site pages could therefore trigger GETs that use provider quota (media, thumbnail, playback, repair plan). Refusing `Sec-Fetch-Site: same-site` and `cross-site` would close this. It extends an earlier observation, so it is not a new finding. |
| D-E-069 | E2 | The `crawls/estimate` success response lacks the `no-store` and `nosniff` headers that `json_ok` adds (`api.rs:2139`). No exploitable effect found. |
| D-E-070 | E2 | Playback inspection and keyframe lookup have no concurrency slot of their own, unlike streams, subtitles and stills (`playback_api.rs:180-199`, `:385-409`). Signed-in users only. |
| D-E-071 | E2 | After a WebView2 renderer crash, the page reloads with no retry limit or delay (`view.rs:231-248`). |
| D-E-072 | E2 | With a key set, a plaintext vault is still accepted, which migration needs. Key-file permissions are not checked. Decrypted credential fields are ordinary strings, not wiped on drop. |

## HTTP route audit

"Pre-body" means the session is checked before the body is read.

| Route group (`/api/v1`) | Session | Origin + CSRF on writes | Policy / input checks | Result |
|---|---|---|---|---|
| `GET health`, `GET auth/status`, static UI | none, by design | n/a (Host/Origin checked) | canonical static paths, CSP | clean |
| `POST auth/bootstrap`, `auth/login` | creates it | Origin | one-time nonce; Argon2id with throttle (F-040) | **D-F-015** |
| `auth/logout`, `files/hidden`, `files/{id}/block`, `hide`, `unhide` | in handler | yes | positive ID | clean |
| `query`, `selections`, `POST downloads`, `POST jobs`, `crawls/estimate`, `grouping/refresh` | in handler, after body | yes | worker validates download path components | **D-F-015** |
| `sets/{id}/members`, `lock`, `reject-member`, `reorder`, `split`, `sets/merge` | in handler | yes | members: F-013 | **D-F-015** (writes) |
| `events` | in handler | n/a | ends on revocation | clean (F-031 known) |
| `media/{id}`, `media/{id}/thumbnail` | in handler | n/a | retrieval policy; Range rechecks each chunk | clean (F-028, F-029 known) |
| `jobs/{id}`, `pause`, `resume`, `cancel`; `cache/*` | in handler | yes | ID checks | clean |
| `query/*`, `POST sets`, `add-members`, `dissolve` | pre-body | yes | compiled queries | clean |
| `files/{id}/sets` | pre-body | n/a | incomplete policy filter | **D-F-016** |
| `files/{id}`, `duplicates`, `media-facts`, `files/status`, `files/export` | pre-body | yes | visibility checked; CSV formulas disarmed | clean |
| `providers*`, `provider-usage*`, `bandwidth` | pre-body | yes | typed input | clean |
| `groups*`, `policies*`, `categories/*`, `virtual-scopes*` | pre-body | yes | typed rules and plans | clean (F-012 known) |
| `playback/*`, `settings/playback`, `settings/thumbnails` | pre-body | yes | retrieval policy; typed FFmpeg jobs | clean (D-E-070) |
| `nzb/*`, `jobs/{id}/supplemental-nzb*`, `archives/*`, `repair-plan` | pre-body | yes | body limit; retrieval policy | clean (F-008, F-014 known) |
| `files/{id}/passwords*` | pre-body | yes | retrieval policy on all four | clean |
| `downloads/{id}`, `open`, `content`, `partials`, `location*`, `preset`, `destination-presets*`, `download-history` | pre-body | yes | record IDs only; no-follow open | clean (F-042 known) |
| `backups*`, `storage/*` | pre-body | yes | receipt IDs; 64 MiB restore limit | clean (F-022 known) |
| `automation/*`, `watches*`, `review-items*`, `saved-searches*`, `bookmarks*`, `settings/*`, `prefetch`, `decision-evidence`, `about` | pre-body | yes | typed input; review inbox checks visibility | clean |

## Examined and clean
- [x] **Shell IPC:** the message carries only "open" or "quit". The web message handler accepts only a parsed colour.
- [x] **Navigation and external links:** exact own-origin check, a fixed list of external addresses, and no caller-supplied shell arguments. Developer tools are on only in debug builds.
- [x] **Sign-in nonce:** 256-bit, one-time, compared in constant time, and never sent in a URL to the server.
- [x] **Linux sandbox:** Landlock is mandatory; sockets, `ptrace`, `io_uring` and process creation are denied; descriptors are closed; the worker ends with its parent.
- [x] **Windows sandbox:** no capabilities, suspended start, handle allowlist, single process, kill-on-close job, absolute program path.
- [x] **FFmpeg command lines:** built only from typed jobs; protocols and formats are allowlisted; no user-supplied file names; output size is bounded.
- [x] **Image decoding:** input, dimensions, pixels, memory and output are limited; metadata is dropped.
- [x] **Vault cryptography:** context-separated key, fresh random nonce per write, authenticated header and root ID. A wrong key locks the vault and never overwrites it.
- [x] **Sessions:** 256-bit random tokens, constant-time CSRF comparison, duplicate cookies refused, idle and absolute expiry in Docker mode.
- [x] **Download paths:** each component is validated, including Windows device names, and opened without following links.
- [x] **Range and SSE:** revocation interrupts both, and policy is rechecked before each media chunk.

## Limits
- D-F-015, D-F-017 and D-F-019 need a runtime test in a disposable environment to confirm their live effect.
- `engine/src/media/probe.rs` and `engine/src/media/playback.rs` were not read line by line. The FFmpeg conclusions rest on the job definitions and both sandbox launchers.
- FFmpeg, WebView2 and kernel vulnerabilities, and real proxy behaviour, were out of reach of this static review.