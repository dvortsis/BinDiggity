# Deployment

`bindiggity-app` serves the browser UI and the HTTP API. It opens the private data root, loads the catalog and configured NNTP pools, and uses the matching `bindiggity-media-worker` executable to decode thumbnails.

## Docker and Unraid

1. Reserve a dedicated DNS hostname for BinDiggity across all ports. Configure an HTTPS reverse proxy on the Docker host to forward to `http://127.0.0.1:8080` and preserve the original browser `Host` header. For example, with Nginx use `proxy_set_header Host $http_host`. Leave the browser's `Origin` header intact. For HTTPS on port 443 use the bare hostname. If users connect to `https://usenet.example.org:8443`, set `BINDIGGITY_PUBLIC_PORT=8443` and forward `Host: usenet.example.org:8443`. The application checks the public authority independently of its internal listener.
2. Provision an Argon2id PHC password hash in `/etc/bindiggity/admin.hash` on the Docker host (create one with `printf '%s\n' 'your password' | docker run --rm -i --entrypoint /app/bindiggity-app <image> --hash-password`, or run `bindiggity-app --hash-password` from a local build), or export `BINDIGGITY_ADMIN_HASH_PATH` pointing to the existing file. Keep it outside the build context. Use an owner-readable file (UID 10001, mode 0400 on Linux) so the container can read the Compose secret. Docker login uses the original password over HTTPS and issues a Secure, HttpOnly, SameSite=Strict host-only cookie.
3. Use persistent local storage supporting SQLite WAL. The root Compose file uses the named volume `data`. The packaging Compose file uses a host directory, by default `packaging/docker/UsenetData`. Precreate a bind-mounted root with UID/GID 10001 and mode 0700. Both configurations mount the root at `/var/lib/bindiggity/UsenetData`.
4. From the repository root, start the application with the following commands. Both Compose files default `BINDIGGITY_HOSTNAME_IS_DEDICATED` to `false`. Set it to `true` once the hostname is reserved.

```sh
export BINDIGGITY_DEDICATED_HOSTNAME=usenet.example.org
export BINDIGGITY_HOSTNAME_IS_DEDICATED=true
docker compose up --build -d
docker compose ps
```

Open the dedicated HTTPS URL to sign in. The image health check runs `/app/bindiggity-app --healthcheck` inside the container and verifies an HTTP 200 from `/api/v1/health` using the configured public host. The image runs as UID/GID 10001. Its static UI under `/app/dist` belongs to root. [Dockerfile](../Dockerfile) · [Compose configuration](../docker-compose.yml)

On Unraid, choose a direct SSD pool path outside Mover such as `/mnt/cache/appdata/bindiggity/UsenetData`. An ext4, XFS, Btrfs or ZFS pool can host the catalog. The catalog rejects FUSE/shfs paths under `/mnt/user`, network shares and overlay filesystems. To use the packaging Compose file, set `BINDIGGITY_DATA_PATH` to the prepared directory and run `docker compose -f packaging/docker/compose.yml up --build -d`. For the Unraid template, configure the same dedicated hostname, private root and read-only admin hash mount. [Unraid template](../packaging/unraid/bindiggity.xml) · [Packaging Compose configuration](../packaging/docker/compose.yml)

### Hot and optional cold storage

The catalog has a hot SQLite root and a cold RocksDB store. By default the cold store lives in `<data root>/cold`, so a single-volume deployment needs no extra configuration.

| Root | Contents | Recommended storage |
| --- | --- | --- |
| Hot (`BINDIGGITY_DATA_ROOT`) | SQLite catalog and WAL, credentials, cache, staging, downloads, runtime, backups | Local NVMe or SSD |
| Cold (`BINDIGGITY_COLD_ROOT`, optional) | RocksDB article, location and segment column families | Local NVMe or SSD. Use a spanned pool when one device is too small. |

To span the cold store across devices, use an OS-level pool and point one cold root at it. Suitable pools are an Unraid Btrfs or ZFS pool, or a Windows Storage Spaces virtual disk formatted NTFS. RocksDB then stays one directory, so matched backups can take an online `Checkpoint`. The engine can describe extra RocksDB `db_paths` slots (`DualRootConfig.path_slot_mapping`) as a fallback. Such a multi-directory layout can only be backed up or restored while the engine is stopped and the store is closed, copying every slot. The store currently opens slot 0 only.

To place the cold store on another volume:
1. Prepare a directory that does not overlap the data root. Make it owner-only, with UID/GID 10001 and mode 0700 in Docker, or created by the running user on Windows.
2. Mount it, for example at `/var/lib/bindiggity/UsenetCold`.
3. Set `BINDIGGITY_COLD_ROOT` to the container path. Both Compose files and the Unraid template include the variable and a commented or optional mount.

An empty or unset `BINDIGGITY_COLD_ROOT` selects the default. When the variable is set, startup rejects a cold root that is not owner-only, that equals the data root or nests with it, or whose path or existing tree contains a symlink, junction or reparse point. The runtime does not yet open the cold store from this setting. [Dual root configuration](../crates/engine/src/storage/private_root.rs)

RocksDB memory budgets ([cold-store configuration](../crates/cold-store/src/config.rs)):

| Host RAM | Budget | Block cache | Memtables (write buffer manager) |
| --- | --- | --- | --- |
| 8 GiB | `Budget8GiB` (default) | 3.25 GiB | 512 MiB |
| 16 GiB | `Budget16GiB` | 7 GiB | 768 MiB |

Each column family's write buffer is the smaller of one-eighth of the memtable budget and 64 MiB. Leave headroom for SQLite's page cache, the media worker and the OS page cache. Keep free space on the cold volume for compaction and a full checkpoint. Matched backups first create the checkpoint under `<cold root>/checkpoints/`.

### Video playback

The browser plays what it supports by itself. For other files, BinDiggity runs FFmpeg in the same sandbox as the image decoder: without network access, and with only the one file as input. The Docker image contains a small LGPL build with its source and licences under `/app/third-party/ffmpeg/`. Outside Docker, on Linux:

1. Build it with [`packaging/ffmpeg/build.sh`](../packaging/ffmpeg/build.sh), or use an installed FFmpeg.
2. Set `BINDIGGITY_FFMPEG` to the path of `ffmpeg`. `ffprobe` must be in the same directory. Without the variable, BinDiggity looks for both next to `bindiggity-app`.

**Settings → Automation → Video playback** shows whether it was found. Repackaging keeps the original picture and sound and is on by default. Conversion re-encodes up to 720p, uses a lot of processor time and is off until you allow it. At most two videos are processed at once.

### Building from source

`bindiggity-cold-store` statically compiles RocksDB 11.8.1 with a C++ containment shim, and generates bindings with bindgen. To build, install:
- the Rust toolchain;
- a C++20 compiler: MSVC Build Tools on Windows, or `g++` on Linux;
- CMake;
- LLVM/Clang with `libclang`.

The Docker build stage installs `cmake clang libclang-dev g++ pkg-config`. On Windows, point the build at LLVM and the Visual Studio CMake, for example:

```powershell
$env:LIBCLANG_PATH = "$env:USERPROFILE\scoop\apps\llvm\current\bin"
$env:CMAKE = "C:\Program Files (x86)\Microsoft Visual Studio\18\BuildTools\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe"
$env:PATH = "$(Split-Path $env:CMAKE);$env:LIBCLANG_PATH;$env:PATH"
cargo build --release --bin bindiggity-app --bin bindiggity-media-worker
```

### Upgrading from schmoozeNET

For each runtime setting, `BINDIGGITY_*` takes precedence. The application reads the corresponding `SCHMOOZE_*` variable only when the new name is absent. The Docker image already sets `BINDIGGITY_BIND`, `BINDIGGITY_MODE`, `BINDIGGITY_STATIC_DIR`, `BINDIGGITY_MEDIA_WORKER` and `BINDIGGITY_DATA_ROOT` through `ENV`. Use the new names for overrides. Reattach your existing volume or host directory at `/var/lib/bindiggity/UsenetData`, the image’s default data root. If you change the container mount destination, set `BINDIGGITY_DATA_ROOT` to match. An existing `.schmoozenet-root.json` retains its root UUID.

After upgrading, unlock the loopback session or sign in to Docker once to receive the renamed session cookie, `bindiggity_session` or `__Host-bindiggity_session` respectively.

### Mounted credentials and certificates

The environment variables below contain **container paths**. Mount the corresponding files read-only, keep secret values out of Compose and image layers, and restrict access to the host sources.

| Setting | File contents and use |
| --- | --- |
| `BINDIGGITY_ADMIN_PASSWORD_HASH_FILE` | Argon2id PHC hash with at least 19456 KiB of memory and 2 iterations; `--hash-password` produces one. Weaker hashes stop startup. Compose mounts this at `/run/secrets/bindiggity_admin_hash`. |
| `BINDIGGITY_ADMIN_PASSWORD_FILE` | Alternative admin password file. To use it, replace the hash file setting and mount with this setting and its read-only secret. The application checks the hash file first and trims trailing line endings from either file. |
| `BINDIGGITY_PROVIDER_CREDENTIALS_FILE` | Optional version 1 JSON file with an `entries` object keyed by decimal endpoint ID and an optional `name_entries` object keyed by provider name. Each entry requires a `host` string, numeric `port`, `tls_mode` (`implicit_tls` or `starttls`), and nonempty `username` and `password` strings. |
| `BINDIGGITY_VAULT_KEY_FILE` | Linux and Docker. Secret key file of at least 32 bytes that encrypts provider credentials saved in the app. Create it with `openssl rand -base64 48 > vault.key`, keep it outside the data root and out of catalog backups, and mount it read-only, readable by UID 10001. An existing unencrypted vault is encrypted at the next start. Without the key the saved credentials stay locked and must be re-entered, so keep a safe copy. If the setting is absent, credentials are stored unencrypted and each save logs a warning. |
| `BINDIGGITY_CA_CERT_FILE` | Optional PEM CA certificates to add to the built-in NNTP trust roots, for example when using a private provider CA. TLS certificate and hostname verification still apply. |

Credential lookup checks the private vault by ID, then mounted `entries` by ID, then mounted `name_entries` by name. The first entry found must match the provider's host (case-insensitive), port, and TLS mode. A mismatch leaves the connection unauthenticated. A mounted file with missing pin fields reports `credentials_locked` and supplies no credentials.

To add a provider, open **Settings → Providers**, enter the endpoint's TLS configuration and credentials, and save. Changes reload the running provider pools. Then open **Groups**, select **Add & Follow Group**, and use **Crawl Now** to queue a header crawl. The first crawl of a group reads its newest 50,000 headers, and later ones continue from the newest header already crawled. A crawl of more than 10 million headers asks for confirmation with its size and estimated time; the server refuses one that was not confirmed. **Crawl options** on a group lets you choose the newest headers, dates, an article range or the full group, shows the estimated size first, and can stop when the catalog reaches a size you set. Headers read before the limit are kept. Restart the service after replacing a mounted secret or CA file to load its new contents.

## Windows standalone and portable

Build or obtain `bindiggity-app.exe`, the matching `bindiggity-media-worker.exe`, and the compiled frontend. Place both executables together. Set `BINDIGGITY_STATIC_DIR` to the built UI directory. This PowerShell example runs the service in a browser with an explicit portable root.

```powershell
$env:BINDIGGITY_MODE = 'loopback'
$env:BINDIGGITY_DATA_ROOT = 'D:\UsenetData'
$env:BINDIGGITY_BIND = '127.0.0.1:8765'
$env:BINDIGGITY_STATIC_DIR = (Resolve-Path '.\frontend\dist').Path
.\bindiggity-app.exe
```

Choose a private, local NTFS root whose parent exists. For interactive selection, unset `BINDIGGITY_DATA_ROOT` and launch `bindiggity-app.exe --pick-root`. Subsequent launches can reuse `%LOCALAPPDATA%\BinDiggity\root.json`. The locator identifies the volume and the private root UUID. Supplying an explicit data root takes precedence. [Windows bootstrap](../crates/desktop/src/bootstrap.rs)

Open the loopback URL for the listener, such as `http://127.0.0.1:8765/`. Paste the contents of the owner-only `<root>/runtime/bootstrap.nonce` into the unlock form. A launcher can also hand off the nonce in the URL fragment `#bootstrap=<nonce>`. The UI removes the fragment and exchanges the one-time nonce for a session. Restart the service to generate a fresh nonce if another unlock is needed.

The engine locks the root for the running instance. On Windows, provider credentials use current-user DPAPI with root-specific entropy, and the media worker runs under AppContainer and Job Object restrictions. Packaging the native Tauri 2 WebView2 window shell and signing a Windows distribution with Authenticode remain follow-on release work. [Windows packaging](../packaging/windows/README.md)

## Pause and offline operation

Use **Settings & Activity** to change the persistent switches. Enable `offline_mode` to suppress provider traffic. Local catalog browsing and eligible local jobs such as grouping can continue. Enable `pause_all` to stop the runner claiming new jobs, including local grouping. An already claimed job can finish. For an offline catalog replacement, stop the engine and wait for it to exit. [Job runner](../crates/server/src/worker.rs)

## Backup and restore

In **Storage & Backups**, create the appropriate backup and record the receipt's relative path, full BLAKE3 digest, byte size and schema version. Copy the completed file from the private root to separate protected storage and verify its size and digest there.

- **Tier A, portable JSON.** Choose **Create Tier A Backup (JSON)** for user intent such as searches, bookmarks, virtual scopes, policies, settings and non-secret endpoint configuration. On the destination, back up existing state first. Paste the verified bundle into **Tier A bundle JSON**, select **Restore Tier A**, review the replacement warning and select **Confirm Restore Tier A**. Check the restored policies, bookmarks and switches, then re-enter provider credentials as needed.
- **Tier B, catalog recovery.** Choose **Create Tier B Backup (SQLite)**. The online backup API produces a standalone, checked snapshot while the source catalog is live. Back up downloads and other private-root files separately. To restore, stop the application and run it once with `--restore-tier-b <snapshot> --blake3 <digest from the receipt>` and the same data root. In Docker:

  ```sh
  docker compose stop bindiggity
  docker compose run --rm bindiggity --restore-tier-b /var/lib/bindiggity/UsenetData/backups/<snapshot>.sqlite --blake3 <digest>
  docker compose up -d bindiggity
  ```

  The command refuses to run while the application holds the data root. It checks the digest, integrity and schema version, applies any newer migrations to a staged copy, and only then swaps it in. The replaced catalog is kept in `backups/replaced-catalog-…`; delete that folder once you are satisfied. The staged copy needs free space equal to the snapshot. [Backup implementation](../crates/engine/src/storage/lifecycle.rs)
- **Matched Tier B, hybrid hot + cold pair.** This is an engine API (`create_matched_tier_b_backup` / `restore_matched_tier_b_backup`). The **Create Tier B Backup (SQLite)** button does not yet call it. [Matched backup implementation](../crates/engine/src/storage/hybrid_backup.rs)
  - **Backup.** The destination must be a fresh directory disjoint from the hot root, the cold root and each other.
    - The backup waits for the coordinator's writer boundary. It fails if a batch is staged, the store is frozen after an out-of-space error, or jobs are paused.
    - At that boundary it pins one SQLite read transaction and takes an online RocksDB `Checkpoint`. It then releases writers before copying.
    - The result contains `hot/catalog.sqlite`, `cold/…` and `backup_manifest.json`. The manifest records the catalog UUID, `last_applied_batch_id`, `catalog_revision`, `policy_generation`, the RocksDB sequence, and the size and BLAKE3 hash of every file.
    - Copy the whole directory to protected storage and verify it there.
  - **Restore.**
    1. Stop the engine.
    2. Choose two fresh, disjoint target roots and a descriptor path outside them.
    3. Restore. It rejects:
       - extra or missing files;
       - any size or hash mismatch;
       - a mismatched UUID, batch, revision or sequence;
       - a failed `PRAGMA quick_check`;
       - any entry in `cf_stage`.
       It verifies in scratch directories beside the targets, installs both roots, adds a restore gate to the SQLite catalog, and publishes the descriptor with `jobs_paused` and `needs_reconciliation` set.
    4. Reconcile with `mark_reconciled` before ingest or jobs run again.
  - **Spanned stores.** A multi-slot `path_slot_mapping` store is not covered by the online path. Stop the engine and copy the hot root and every slot while the store is closed.

## Logs, sessions and limits

- **Logs** are written to standard error (`docker logs`). Set `BINDIGGITY_LOG` to `error`, `warn`, `info` (default), `debug` or `trace`. Startup, shutdown, logins, failed logins, job failures and download recovery are recorded. Subjects, filenames, message-IDs and credentials are not logged.
- **Sessions.** In Docker mode a session ends after 7 days without a request or 30 days in total, and at most 32 sessions are kept. Sign in again when that happens.
- **Login throttling.** After 10 failed password attempts within one minute, further attempts from any client receive `429` until the minute passes.
- **File size.** Files larger than 128 MiB cannot yet be previewed or downloaded.
- **Jobs.** Two crawls, several downloads (set by the resource profile) and one grouping refresh can run at the same time. A job that fails for a transient provider reason is retried after a pause that doubles from 1 second up to 60 seconds. On shutdown the running download or crawl is returned to the queue.
- **Interrupted downloads.** At startup the application finishes or abandons any download that was being published when the process stopped and removes its leftover `.inflight` file.
- **Other variables.** `BINDIGGITY_ADMIN_PASSWORD_HASH` (hash as a plain variable; prefer the `_FILE` form), `BINDIGGITY_ADMIN_PASSWORD_FILE` (plaintext password file, hashed at startup). An empty `BINDIGGITY_PUBLIC_PORT` means unset. `BINDIGGITY_HOSTNAME_IS_DEDICATED` accepts `true`/`false`/`1`/`0`/`yes`/`no`; anything else stops startup.

## Supported platforms

| Target | State |
| --- | --- |
| Linux x86-64 in Docker (kernel 5.13 or later for Landlock) | Built and tested in CI |
| Windows 11 x86-64 | Built and tested in CI; no installer or signed build yet |
| Linux ARM64 | Expected to build; not tested |
| macOS, BSD | Not supported |

## Upgrading

Migrations are forward-only and run in one transaction at startup; a catalog written by a newer version is refused. Before upgrading, create a Tier B backup and copy it off the data volume. To roll back, stop the application, restore that snapshot as described under Backup and restore, and start the previous version.
