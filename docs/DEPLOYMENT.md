# Deployment

`schmooze-app` serves the browser UI and the HTTP API. It opens the private data root, loads the catalog and configured NNTP pools, and uses the matching `schmooze-media-worker` executable to decode thumbnails.

## Docker and Unraid

1. Reserve a dedicated DNS hostname for schmoozeNET across all ports. Configure an HTTPS reverse proxy on the Docker host to forward to `http://127.0.0.1:8080` and preserve the original browser `Host` header. For example, with Nginx use `proxy_set_header Host $http_host`. Leave the browser's `Origin` header intact. For HTTPS on port 443 use the bare hostname. If users connect to `https://usenet.example.org:8443`, set `SCHMOOZE_PUBLIC_PORT=8443` and forward `Host: usenet.example.org:8443`. The application checks the public authority independently of its internal listener.
2. Provision an Argon2id PHC password hash in `/etc/schmoozenet/admin.hash` on the Docker host, or export `SCHMOOZE_ADMIN_HASH_PATH` pointing to the existing file. Keep it outside the build context. Use an owner-readable file (UID 10001, mode 0400 on Linux) so the container can read the Compose secret. Docker login uses the original password over HTTPS and issues a Secure, HttpOnly, SameSite=Strict host-only cookie.
3. Use persistent local storage supporting SQLite WAL. The root Compose file uses the named volume `data`. The packaging Compose file uses a host directory, by default `packaging/docker/UsenetData`. Precreate a bind-mounted root with UID/GID 10001 and mode 0700. Both configurations mount the root at `/var/lib/schmoozenet/UsenetData`.
4. From the repository root, start the application with the following commands. Both Compose files default `SCHMOOZE_HOSTNAME_IS_DEDICATED` to `false`. Set it to `true` once the hostname is reserved.

```sh
export SCHMOOZE_DEDICATED_HOSTNAME=usenet.example.org
export SCHMOOZE_HOSTNAME_IS_DEDICATED=true
docker compose up --build -d
docker compose ps
```

Open the dedicated HTTPS URL to sign in. The image health check runs `/app/schmooze-app --healthcheck` inside the container and verifies an HTTP 200 from `/api/v1/health` using the configured public host. The image runs as UID/GID 10001. Its static UI under `/app/dist` belongs to root. [Dockerfile](../Dockerfile) · [Compose configuration](../docker-compose.yml)

On Unraid, choose a direct SSD pool path outside Mover such as `/mnt/cache/appdata/schmoozenet/UsenetData`. An ext4, XFS, Btrfs or ZFS pool can host the catalog. The catalog rejects FUSE/shfs paths under `/mnt/user`, network shares and overlay filesystems. To use the packaging Compose file, set `SCHMOOZE_DATA_PATH` to the prepared directory and run `docker compose -f packaging/docker/compose.yml up --build -d`. For the Unraid template, configure the same dedicated hostname, private root and read-only admin hash mount. [Unraid template](../packaging/unraid/schmoozenet.xml) · [Packaging Compose configuration](../packaging/docker/compose.yml)

### Mounted credentials and certificates

The environment variables below contain **container paths**. Mount the corresponding files read-only, keep secret values out of Compose and image layers, and restrict access to the host sources.

| Setting | File contents and use |
| --- | --- |
| `SCHMOOZE_ADMIN_PASSWORD_HASH_FILE` | Argon2id PHC hash. Compose mounts this at `/run/secrets/schmooze_admin_hash`. |
| `SCHMOOZE_ADMIN_PASSWORD_FILE` | Alternative admin password file. To use it, replace the hash file setting and mount with this setting and its read-only secret. The application checks the hash file first and trims trailing line endings from either file. |
| `SCHMOOZE_PROVIDER_CREDENTIALS_FILE` | Optional version 1 JSON file with an `entries` object keyed by decimal endpoint ID and an optional `name_entries` object keyed by provider name. Each entry requires a `host` string, numeric `port`, `tls_mode` (`implicit_tls` or `starttls`), and nonempty `username` and `password` strings. |
| `SCHMOOZE_CA_CERT_FILE` | Optional PEM CA certificates to add to the built-in NNTP trust roots, for example when using a private provider CA. TLS certificate and hostname verification still apply. |

Credential lookup checks the private vault by ID, then mounted `entries` by ID, then mounted `name_entries` by name. The first entry found must match the provider's host (case-insensitive), port, and TLS mode. A mismatch leaves the connection unauthenticated. A mounted file with missing pin fields reports `credentials_locked` and supplies no credentials.

To add a provider, open **Providers & Newsgroups** in Settings, enter the endpoint's TLS configuration and credentials, and save. Changes reload the running provider pools. Select **Add & Follow Group**, then **Crawl Now** to queue a header crawl. Restart the service after replacing a mounted secret or CA file to load its new contents.

## Windows standalone and portable

Build or obtain `schmooze-app.exe`, the matching `schmooze-media-worker.exe`, and the compiled frontend. Place both executables together. Set `SCHMOOZE_STATIC_DIR` to the built UI directory. This PowerShell example runs the service in a browser with an explicit portable root.

```powershell
$env:SCHMOOZE_MODE = 'loopback'
$env:SCHMOOZE_DATA_ROOT = 'D:\UsenetData'
$env:SCHMOOZE_BIND = '127.0.0.1:8765'
$env:SCHMOOZE_STATIC_DIR = (Resolve-Path '.\frontend\dist').Path
.\schmooze-app.exe
```

Choose a private, local NTFS root whose parent exists. For interactive selection, unset `SCHMOOZE_DATA_ROOT` and launch `schmooze-app.exe --pick-root`. Subsequent launches can reuse `%LOCALAPPDATA%\schmoozeNET\root.json`. The locator identifies the volume and the private root UUID. Supplying an explicit data root takes precedence. [Windows bootstrap](../crates/desktop/src/bootstrap.rs)

Open the loopback URL for the listener, such as `http://127.0.0.1:8765/`. Paste the contents of the owner-only `<root>/runtime/bootstrap.nonce` into the unlock form. A launcher can also hand off the nonce in the URL fragment `#bootstrap=<nonce>`. The UI removes the fragment and exchanges the one-time nonce for a session. Restart the service to generate a fresh nonce if another unlock is needed.

The engine locks the root for the running instance. On Windows, provider credentials use current-user DPAPI with root-specific entropy, and the media worker runs under AppContainer and Job Object restrictions. Packaging the native Tauri 2 WebView2 window shell and signing a Windows distribution with Authenticode remain follow-on release work. [Windows packaging](../packaging/windows/README.md)

## Pause and offline operation

Use **Settings & Activity** to change the persistent switches. Enable `offline_mode` to suppress provider traffic. Local catalog browsing and eligible local jobs such as grouping can continue. Enable `pause_all` to stop the runner claiming new jobs, including local grouping. An already claimed job can finish. For an offline catalog replacement, stop the engine and wait for it to exit. [Job runner](../crates/server/src/worker.rs)

## Backup and restore

In **Storage & Backups**, create the appropriate backup and record the receipt's relative path, full BLAKE3 digest, byte size and schema version. Copy the completed file from the private root to separate protected storage and verify its size and digest there.

- **Tier A, portable JSON.** Choose **Create Tier A Backup (JSON)** for user intent such as searches, bookmarks, virtual scopes, policies, settings and non-secret endpoint configuration. On the destination, back up existing state first. Paste the verified bundle into **Tier A bundle JSON**, select **Restore Tier A**, review the replacement warning and select **Confirm Restore Tier A**. Check the restored policies, bookmarks and switches, then re-enter provider credentials as needed.
- **Tier B, catalog recovery.** Choose **Create Tier B Backup (SQLite)**. The online backup API produces a standalone, checked snapshot while the source catalog is live. Back up downloads and other private-root files separately. For manual recovery, verify the receipt and schema compatibility, stop all instances using the destination root, and preserve the entire old catalog directory, including its WAL/SHM sidecars, for rollback. Prepare a fresh private catalog directory with the original ownership and permissions. Place a copy of the snapshot there as `catalog/catalog.db`, without old sidecars. Restart with the matching private root, check the root UUID and catalog contents in **Storage & Backups**, and run **Run DB Maintenance**. If validation fails, stop the engine before restoring the preserved directory. [Backup implementation](../crates/engine/src/storage/lifecycle.rs)
