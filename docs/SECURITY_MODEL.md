# Security & Privacy Contract

Authoritative threat model: [USENET_BROWSER_MASTER_PLAN_v21.md](specifications/USENET_BROWSER_MASTER_PLAN_v21.md) (§13, §15.5).

## Trust Boundaries
1. **Same-Origin Browser Auth (`crates/server`):**
   - **Windows Tauri/WebView2:** Ephemeral loopback `http://127.0.0.1:<ephemeral_port>`; one-time 256-bit native memory nonce exchanged via `POST /api/v1/auth/bootstrap` -> `HttpOnly; SameSite=Strict; Path=/` cookie + `X-CSRF-Token`. All WebView2 windows (main & detached) register `AddWebResourceRequestedFilterWithRequestSourceKinds("*", ALL, COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL)`, `NavigationStarting`, and `NewWindowRequested` BEFORE first navigation, confining every request/redirect/worker/subresource to the exact `(127.0.0.1, ephemeral_port)` origin (closing RFC 6265 §8.5 cross-port leakage).
   - **Docker / Unraid:** Fail-closed explicit `dedicated_hostname` + `hostname_is_dedicated = true`; reject login with zero `Set-Cookie` if absent or declared shared. Issue host-only `__Host-schmoozenet_session` (`Secure; HttpOnly; SameSite=Strict; Path=/`). Validate exact `Host` on all requests; exact `Origin` + `X-CSRF-Token` on login & mutations; allow absent `Origin` on authenticated read-only `GET`/`HEAD` while rejecting foreign `Origin` if present.
   - **Untrusted Originals & Revocation:** Media/download routes emit `Cache-Control: private, no-store`, `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`, `Content-Security-Policy: default-src 'none'; sandbox`, `Content-Disposition: attachment` for originals. Logout/block stops server writes within `<= 64 KiB / <= 250 ms` of revocation commit.
2. **Private Storage & Credentials:**
   - Pre-WebView Win32 folder picker (or portable CLI/sentinel) validates root before WebView2 starts (`WEBVIEW2_USER_DATA_FOLDER` inside `<root>/runtime/webview2`). Non-sensitive locator `%LOCALAPPDATA%\schmoozeNET\root.json` stores `{root_path, root_uuid, volume_guid}` only.
   - Owner-only ACLs (`0700` Linux; current-user + `SYSTEM` DACL Windows); handle-relative / non-reparse access rejecting symlinks/junctions; reject SMB/NFS/overlayfs for live SQLite.
   - Windows DPAPI (`CryptProtectData`, current-user) or Docker key-file unlock (`credentials_locked_reentry_required` graceful degradation on mismatch).
3. **Sandboxed Media Worker (`crates/media-worker`):**
   - Windows: `CreateProcessW(CREATE_SUSPENDED)` with `PROC_THREAD_ATTRIBUTE_JOB_LIST` (atomic assignment; broker sole owner of non-inheritable Job Object `KILL_ON_JOB_CLOSE`), AppContainer (zero network/FS capabilities), `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` allowlist.
   - Linux: Spawned exclusively from one long-lived non-Tokio `worker-spawner` OS thread; `prctl(PR_SET_PDEATHSIG, SIGKILL)` + `getppid()` check + `RLIMIT_*` + `PR_SET_NO_NEW_PRIVS` + Landlock + seccomp-bpf denying `execve`/`execveat`/`fork`/`clone`/`socket`/`connect`/`bind`; emits `SANDBOX_READY` before first untrusted byte.
4. **NNTP:** Mandatory TLS 1.2/1.3 with certificate/hostname verification; zero plaintext credential fallback; zero raw secrets/subjects/filenames in logs.
