# Security & Privacy Contract

Authoritative threat model: [USENET_BROWSER_MASTER_PLAN_v21.md](specifications/USENET_BROWSER_MASTER_PLAN_v21.md) (§13, §15.5).

## Upgrade compatibility

Loopback now issues `bindiggity_session` and HTTPS Docker deployments issue `__Host-bindiggity_session`. Users must re-authenticate once after upgrading from the previous cookie names.

The application prefers each `BINDIGGITY_*` runtime setting and uses its `SCHMOOZE_*` equivalent only when the new variable is absent. Docker image `ENV BINDIGGITY_*` defaults count as configured values. Mount the existing private volume at `/var/lib/bindiggity/UsenetData` or explicitly set `BINDIGGITY_DATA_ROOT` to its new container destination.

## Trust Boundaries
1. **Same-Origin Browser Auth (`crates/server`):**
   - **Windows loopback (browser today; Tauri/WebView2 shell planned):** The WebView2 request filters described in this bullet are a design requirement for the planned shell and are **not implemented**; the current build relies on the loopback Host/Origin checks, the one-time nonce and `SameSite=Strict` cookies. Ephemeral loopback `http://127.0.0.1:<ephemeral_port>`; one-time 256-bit native memory nonce exchanged via `POST /api/v1/auth/bootstrap` -> `HttpOnly; SameSite=Strict; Path=/` cookie + `X-CSRF-Token`. All WebView2 windows (main & detached) register `AddWebResourceRequestedFilterWithRequestSourceKinds("*", ALL, COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL)`, `NavigationStarting`, and `NewWindowRequested` BEFORE first navigation, confining every request/redirect/worker/subresource to the exact `(127.0.0.1, ephemeral_port)` origin (closing RFC 6265 §8.5 cross-port leakage).
   - **Docker / Unraid:** Fail-closed explicit `dedicated_hostname` + `hostname_is_dedicated = true`; reject login with zero `Set-Cookie` if absent or declared shared. Issue host-only `__Host-bindiggity_session` (`Secure; HttpOnly; SameSite=Strict; Path=/`). Validate exact `Host` on all requests; exact `Origin` + `X-CSRF-Token` on login & mutations; allow absent `Origin` on authenticated read-only `GET`/`HEAD` while rejecting foreign `Origin` if present.
   - **Untrusted Originals & Revocation:** Media/download routes emit `Cache-Control: private, no-store`, `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`, `Content-Security-Policy: default-src 'none'; sandbox`, `Content-Disposition: attachment` for originals. Logout/block stops server writes within `<= 64 KiB / <= 250 ms` of revocation commit.
2. **Private Storage & Credentials:**
   - Pre-WebView Win32 folder picker (or portable CLI/sentinel) validates root before WebView2 starts (`WEBVIEW2_USER_DATA_FOLDER` inside `<root>/runtime/webview2`). Non-sensitive locator `%LOCALAPPDATA%\BinDiggity\root.json` stores `{root_path, root_uuid, volume_guid}` only.
   - Owner-only ACLs (`0700` Linux; current-user + `SYSTEM` DACL Windows); handle-relative / non-reparse access rejecting symlinks/junctions; reject SMB/NFS/overlayfs for live SQLite.
   - Windows: provider credentials are sealed with DPAPI (`CryptProtectData`, current-user; `credentials_locked_reentry_required` on mismatch). Linux/Docker: with `BINDIGGITY_VAULT_KEY_FILE` set, the vault is sealed with ChaCha20-Poly1305 under a key derived from that file and the root UUID; a missing or wrong key reports the vault as locked and never overwrites it. **Without a key file the vault is not encrypted** and is protected only by the owner-only (`0700`/`0600`) private root, and every save logs a warning. A key file protects a copied data volume or backup, not a running host where both files are readable. Credentials can instead be supplied read-only through `BINDIGGITY_PROVIDER_CREDENTIALS_FILE`. Manual unlock and key rotation are not implemented.
   - **Sessions and login:** password sessions expire after 7 days idle or 30 days total and at most 32 are kept; failed password logins are limited to 10 per minute across all clients (`429 login_throttled`). Loopback sessions do not expire because the bootstrap nonce is single-use.
3. **Sandboxed Media Worker (`crates/media-worker`):**
   - Windows: `CreateProcessW(CREATE_SUSPENDED)` with `PROC_THREAD_ATTRIBUTE_JOB_LIST` (atomic assignment; broker sole owner of non-inheritable Job Object `KILL_ON_JOB_CLOSE`), AppContainer (zero network/FS capabilities), `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` allowlist.
   - Linux: Spawned exclusively from one long-lived non-Tokio `worker-spawner` OS thread; `prctl(PR_SET_PDEATHSIG, SIGKILL)` + `getppid()` check + `RLIMIT_*` + `PR_SET_NO_NEW_PRIVS` + Landlock + seccomp-bpf denying `execve`/`execveat`/`fork`/`clone`/`socket`/`connect`/`bind`; emits `SANDBOX_READY` before first untrusted byte.
   - **FFmpeg and ffprobe** run in the same confinement, with the video as standard input and one-way pipes out. Their arguments come from a typed job (`crates/video-job`), never from media or a request. Linux: the worker confines itself, then `exec`s the tool. Windows cannot replace a process, so the broker starts `ffmpeg.exe` suspended with the attributes above, checks from outside that it is in the job and the AppContainer, and only then resumes it. It gets a read-only handle and only the five environment variables that Windows needs to start it. Limits per run: 3 GB of memory, one process, and 20 seconds (inspect), 30 minutes (repackage) or 12 hours (convert) of processor time.
4. **NNTP:** Mandatory TLS 1.2/1.3 with certificate/hostname verification; zero plaintext credential fallback; zero raw secrets/subjects/filenames in logs.
5. **Hybrid Cold Store (`crates/cold-store`, `crates/engine/src/catalog/hybrid_*`):** See the section below.

## Hybrid Cold Store Controls

### Cold-root containment (Proof-1)
- **Root validation.** `ColdStore::open` normalizes the root (rejecting `..`, Win32 device names, ADS and non-disk prefixes). It then `lstat`s every ancestor, rejecting symlinks, Windows reparse points (`FILE_ATTRIBUTE_REPARSE_POINT`) and non-file/non-directory entries. Finally it walks the existing tree with `verify_no_reparse_tree`. On Windows, RocksDB receives a checked extended-length path (`\\?\C:\…`) as `C:\…`, because it joins names with `/`. The Message-ID index is opened the same way.
- **`BINDIGGITY_COLD_ROOT`.** When set, `validate_cold_root` additionally requires an existing cold root to be an owner-only directory (`0700` and the engine's UID, or the current-user + `SYSTEM` DACL). It rejects a root that equals the hot root or nests with it in either direction; the default `<hot_root>/cold` is the one exception. Extra `db_paths` slots must be disjoint from the hot root and from each other. [Dual root validation](../crates/engine/src/storage/private_root.rs)
- **C++ `FileSystemWrapper` shim.** RocksDB runs on a composite Env whose `ContainedFileSystem` (`BinDiggityContainedFS`) intercepts every path-taking `FileSystem` call. This covers file creation and open, reopen and reuse, mmap buffers, existence and size queries, delete, directory create, delete and list, rename, link, lock, logger, free-space, truncate, sync and `db_paths` registration. Both paths of a rename or link are checked, and directory listings check the directory and each child.
- **How the shim checks a path.** Each call passes through `bd_path_allowed`, which requires an absolute path under the root that passes the same `checked_path` ancestor checks. A denial returns `IOError("BD_UNSAFE_PATH <path>")`, which Rust maps to `ColdStoreError::UnsafePathRedirection`. The shim is pinned to RocksDB 11.8.1 with a `static_assert`, so a RocksDB upgrade must re-audit the intercepted surface. [Shim](../crates/cold-store/cpp/contained_fs.cc) · [Path checks](../crates/cold-store/src/path_checks.rs)

### Policy re-authorization (`hybrid_policy`)
- **Point decisions.** Each decision is re-evaluated from canonical facts inside one `PairedReadView`, which holds the SQLite read transaction and the RocksDB snapshot of the same `PublishedCut`. A hot `files` row is used when present. Otherwise the lazy singleton's cold header and owner key are read.
- **Stamping and caching.** Decisions are stamped with the cut's `catalog_revision` and `policy_generation`. There is no promotion or denial cache.
- **Streaming.** The stream authorizer is meant to be called at stream start and again before releasing each bounded chunk, so a policy commit applies mid-stream.
- **Fail-closed cases.** Malformed predicate rules fail closed. A file whose source epochs are all retiring or pruned is denied. [Hybrid policy](../crates/engine/src/catalog/hybrid_policy.rs)

### ENOSPC and staging fail-closed behaviour
- **Freezing.** Any error after Step A (the synced RocksDB write of the batch and its `cf_stage` record) sets `frozen_for_enospc`, including `StorageFull` from Step B. Commits, lookups and backups are then refused until `replay_pending_local` / startup recovery succeeds.
- **Recovery.** Recovery verifies the staged record's BLAKE3 digest and identity. It replays Step B only when SQLite is exactly one batch behind, or clears the stage when the batch was already applied. A gap, UUID mismatch, multiple stages or corruption refuses to open.
- **Unchecked state.** The coordinator opens frozen and unfreezes only after startup recovery publishes a consistent cut, so it never serves unchecked state.
- **Out-of-space margins.** The crawl ingest path checks the disk reserve before each write transaction. Compaction-debt counters treat unknown RocksDB properties as `u64::MAX`, so drain gates fail closed.

### Backup integrity
- **Rejected inputs.** A matched Tier B backup is taken only at a clean writer boundary. Capture and restore both reject any entry in `cf_stage`, so a checkpoint carrying an in-flight batch is never declared clean. Restore also rejects:
  - unexpected or missing files;
  - BLAKE3 or size mismatches;
  - a mismatched UUID, batch, revision or sequence;
  - a failed `PRAGMA quick_check`;
  - any symlink, junction or reparse point in the backup tree.
- **Installation.** Verification runs in scratch directories beside fresh target roots. A restore gate keeps jobs paused until the operator reconciles the pair. [Matched backup](../crates/engine/src/storage/hybrid_backup.rs)

### Residual risks (Stage 2 review)
- **W1: name-based rather than handle-relative containment.** `checked_path`, `verify_no_reparse_tree` and the C++ shim check a path string, then RocksDB reopens the same string. A process able to write inside the cold root could swap a checked component for a symlink or junction between check and use (TOCTOU). Closing this would need handle-relative resolution throughout: `openat2(RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS | RESOLVE_NO_MAGICLINKS)` on Linux, and `NtCreateFile` with `RootDirectory` + `OBJ_DONT_REPARSE` on Windows. Until then, the mitigation is that only the engine's own account (and `SYSTEM`/root) can write to the owner-only cold root.
- **W3: hard links are not detected.** A hard link is an ordinary directory entry, not a reparse point. The cold-root checks do not compare link counts or file identities, so they cannot tell a hard link to a file outside the root from a regular file. RocksDB could then read or overwrite that file's contents. Owner-only ACLs on the cold root confine who can create such entries. Linux `fs.protected_hardlinks=1` additionally prevents linking files the account does not own. Operators must not grant other accounts write access to the cold root, its slots or backup directories. The private-root marker and credential files still enforce `nlink == 1` separately.
