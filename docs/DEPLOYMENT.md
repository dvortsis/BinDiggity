# Deployment

## Windows standalone and portable

Use a Windows 11 x64 application bundle containing the launcher, built frontend and matching `schmooze-media-worker.exe`. For a launcher that implements the Phase 6 `schmooze-app` settings, the following PowerShell example selects a root explicitly, limits the listener to loopback and points the server at the built assets. Confirm the asset directory against the installed layout.

```powershell
$env:SCHMOOZE_DATA_ROOT = 'D:\UsenetData'
$env:SCHMOOZE_BIND = '127.0.0.1:8765'
$env:SCHMOOZE_STATIC_DIR = (Resolve-Path '.\frontend\dist').Path
.\schmooze-app.exe
```

On interactive first launch, select a private local NTFS directory in the native pre-WebView root picker. Its parent must exist. The bootstrap prepares the private WebView2 profile under `runtime/webview2`. The non-sensitive `root.json` locator records the canonical path, root UUID and volume GUID. Keep the root identity marker with the data when moving a portable installation. Re-select the correct volume if the locator becomes stale.

The engine validates private ACLs and takes an exclusive OS lock on `runtime/engine.lock`. If startup reports contention, close the instance that owns the root. Removing the lock file while an instance is running can compromise exclusivity. Provider credentials use current-user DPAPI (`CryptProtectData`) with root-specific entropy. After moving machines or changing Windows users, re-enter credentials if decryption fails. The broker launches the media worker in an AppContainer and a constrained Job Object. Keep that matching binary available for media operations. [Windows packaging](../packaging/windows/README.md) · [Bootstrap](../crates/desktop/src/bootstrap.rs)

## Docker and Unraid

The Dockerfile in this checkout starts only the media worker. Use the command below with a qualified **application image** that includes and launches `schmooze-app`, its worker and static assets. The launcher and its environment wiring require verification on the integrated Phase 6 build. [Dockerfile](../packaging/docker/Dockerfile) · [Compose baseline](../packaging/docker/compose.yml)

1. Assign an exclusive HTTPS hostname to this application and terminate TLS at a reverse proxy. Route that host to the loopback-published port in the example. Set `SCHMOOZE_DEDICATED_HOSTNAME` to the bare hostname and explicitly attest `SCHMOOZE_HOSTNAME_IS_DEDICATED=true`. Another service on a different port of the same host would share its cookie scope. Docker authentication uses `__Host-schmoozenet_session` with Secure, HttpOnly, SameSite=Strict, Path=/ and no Domain attribute.
2. Create a private, persistent directory on a stable local pool. On Unraid, use a direct pool path such as `/mnt/cache/appdata/schmoozenet/UsenetData`, outside Mover. The directory must belong to UID/GID 10001 with mode 0700. The catalog check opens the directory and checks the underlying filesystem. XFS, Btrfs, ZFS and ext4 on a direct pool qualify. A `/mnt/user/...` share backed by FUSE/shfs fails even if its data sits on that same pool. NFS, SMB/CIFS and overlay mounts also fail. Reserve tmpfs for temporary files. [Filesystem check](../crates/desktop/src/container_fs.rs)
3. Set `APP_IMAGE` to the qualified release image reference and adapt the hostname and port. Supply deployment secrets through restricted read-only secret files according to the image packaging.

```sh
docker run --name schmoozenet \
  --read-only --cap-drop=ALL --security-opt no-new-privileges:true \
  --user 10001:10001 --tmpfs /tmp \
  --mount type=bind,src=/mnt/cache/appdata/schmoozenet/UsenetData,dst=/var/lib/schmoozenet/UsenetData \
  -e SCHMOOZE_DATA_ROOT=/var/lib/schmoozenet/UsenetData \
  -e SCHMOOZE_BIND=0.0.0.0:8765 -p 127.0.0.1:8765:8765 \
  -e SCHMOOZE_DEDICATED_HOSTNAME=usenet.example.org \
  -e SCHMOOZE_HOSTNAME_IS_DEDICATED=true "${APP_IMAGE:?set APP_IMAGE}"
```

## Pause and offline operation

Use **Settings & Activity** to change the persistent switches. Enable `offline_mode` to suppress provider traffic. Local catalog browsing and eligible local jobs such as grouping can continue. Enable `pause_all` to stop the runner claiming new jobs, including local grouping. An already claimed job can finish. For an offline catalog replacement, stop the engine and wait for it to exit. [Job runner](../crates/server/src/worker.rs)

## Backup and restore

In **Storage & Backups**, create the appropriate backup and record the receipt's relative path, full BLAKE3 digest, byte size and schema version. Copy the completed file from the private root to separate protected storage and verify its size and digest there.

- **Tier A, portable JSON.** Choose **Create Tier A Backup (JSON)** for user intent such as searches, bookmarks, virtual scopes, policies, settings and non-secret endpoint configuration. On the destination, back up existing state first. Paste the verified bundle into **Tier A bundle JSON**, select **Restore Tier A**, review the replacement warning and select **Confirm Restore Tier A**. Check the restored policies, bookmarks and switches, then re-enter provider credentials as needed.
- **Tier B, catalog recovery.** Choose **Create Tier B Backup (SQLite)**. The online backup API produces a standalone, checked snapshot while the source catalog is live. Back up downloads and other private-root files separately. For manual recovery, verify the receipt and schema compatibility, stop all instances using the destination root, and preserve the entire old catalog directory, including its WAL/SHM sidecars, for rollback. Prepare a fresh private catalog directory with the original ownership and permissions. Place a copy of the snapshot there as `catalog/catalog.db`, without old sidecars. Restart with the matching private root, check the root UUID and catalog contents in **Storage & Backups**, and run **Run DB Maintenance**. If validation fails, stop the engine before restoring the preserved directory. [Backup implementation](../crates/engine/src/storage/lifecycle.rs)
