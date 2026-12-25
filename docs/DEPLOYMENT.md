# Deployment

To install BinDiggity, start with [Install BinDiggity](INSTALL.md). This guide has the details behind it.

`bindiggity-app` serves the browser UI and the HTTP API. It opens the private data root, loads the catalog and configured NNTP pools, and uses the matching `bindiggity-media-worker` executable to decode thumbnails.

## Docker and Unraid

1. Reserve a dedicated DNS hostname for BinDiggity across all ports. Configure an HTTPS reverse proxy on the Docker host to forward to `http://127.0.0.1:8080` and preserve the original browser `Host` header. For example, with Nginx use `proxy_set_header Host $http_host`. Leave the browser's `Origin` header intact. For HTTPS on port 443 use the bare hostname. If users connect to `https://usenet.example.org:8443`, set `BINDIGGITY_PUBLIC_PORT=8443` and forward `Host: usenet.example.org:8443`. The application checks the public authority independently of its internal listener.
2. Provision an Argon2id PHC password hash in `/etc/bindiggity/admin.hash` on the Docker host (create one with `printf '%s\n' 'your password' | docker run --rm -i --entrypoint /app/bindiggity-app <image> --hash-password`, or run `bindiggity-app --hash-password` from a local build), or export `BINDIGGITY_ADMIN_HASH_PATH` pointing to the existing file. Keep it outside the build context. Use an owner-readable file (UID 10001, mode 0400 on Linux) so the container can read the Compose secret. Docker login uses the original password over HTTPS and issues a Secure, HttpOnly, SameSite=Strict host-only cookie.
3. Use persistent local storage supporting SQLite WAL. Both Compose files use the named volume `data`, mounted at `/var/lib/bindiggity/UsenetData`. With the packaging Compose file, `BINDIGGITY_DATA_PATH` selects a host directory instead. Precreate it with mode 0700, owned by UID/GID 10001 or by the user that you set as `BINDIGGITY_USER`.
4. From the repository root, start the application with the following commands. Both Compose files default `BINDIGGITY_HOSTNAME_IS_DEDICATED` to `false`. Set it to `true` once the hostname is reserved.

```sh
export BINDIGGITY_DEDICATED_HOSTNAME=usenet.example.org
export BINDIGGITY_HOSTNAME_IS_DEDICATED=true
docker compose up --build -d
docker compose ps
```

Open the dedicated HTTPS URL to sign in. The image health check runs `/app/bindiggity-app --healthcheck` inside the container and verifies an HTTP 200 from `/api/v1/health` using the configured public host. The image runs as UID/GID 10001. Its static UI under `/app/dist` belongs to root. [Dockerfile](../packaging/docker/Dockerfile) · [Compose configuration](../docker-compose.yml)

The two Compose files differ in where the image comes from. The root file builds it from this repository. The [packaging file](../packaging/docker/compose.yml) runs the image `ghcr.io/dvortsis/bindiggity:0.1.0`, reads its settings from [`.env`](../packaging/docker/example.env), and can start Caddy for HTTPS. The image is not published yet. Until it is, build it under the same name with `docker build -f packaging/docker/Dockerfile -t ghcr.io/dvortsis/bindiggity:0.1.0 .`.

On Unraid, choose a direct SSD pool path outside Mover such as `/mnt/cache/appdata/bindiggity`. An ext4, XFS, Btrfs or ZFS pool can host the catalog. The catalog rejects FUSE/shfs paths under `/mnt/user`, network shares and overlay filesystems. The template runs the container as `nobody:users` (99:100), the owner of Unraid's application folders, and mounts the parent folder, so that BinDiggity creates its private `UsenetData` folder itself. It publishes port 8765 on the server, because reverse proxies on Unraid run in containers and cannot reach the server's loopback address. A request with another `Host` than the configured hostname is refused, and the session cookie only works over HTTPS. [Unraid template](../packaging/unraid/bindiggity.xml)

### Catalog storage

The catalog is one SQLite database in `<data root>/catalog`, on a local NVMe or SSD. Next to it, `message-index` holds a RocksDB index of Message-IDs. It is derived data: with the application stopped you can delete it, and the next crawl or import rebuilds it. Allow about 400 bytes per article, measured from 1 to 100 million synthetic articles.

**Upgrading a large catalog.** The first start after an update can rewrite part of the catalog. For 10 million articles (4.8 GB) this took 45 to 80 seconds and up to 3.3 GB of extra disk space, and both grow with the catalog.
- Startup needs as much free space as the catalog uses, plus 64 MB. With less, it stops with a message and changes nothing.
- The log says when the upgrade starts and ends. After 10 seconds, the browser shows a page that waits for it.
- Stopping it, a crash or a full disk loses nothing. The next start begins the upgrade again.
- The Docker health check fails until it is finished. Don't let anything restart the container for that reason.
- An older version cannot open an upgraded catalog. Make a backup first if you may want to go back.
- Temporary files took up to 0.6 GB for 10 million articles. The Docker image keeps them on the data volume. Elsewhere they go to the system's temporary directory, or to `SQLITE_TMPDIR` on Linux.

`BINDIGGITY_COLD_ROOT` has no effect on the running application, because the hybrid store is not connected to it. If it is set, startup still refuses an unsafe path. [ADR-003](decisions/ADR-003-sqlite-catalog-with-derived-rocksdb-index.md)

### Video playback

The browser plays what it supports by itself. For other files, BinDiggity runs FFmpeg in the same sandbox as the image decoder: without network access, and with only the one file as input. It also takes the picture that a video shows in lists. The Docker image contains a small LGPL build with its source and licences under `/app/third-party/ffmpeg/`. The [Linux and Windows downloads](INSTALL.md) contain such a build too. When you build BinDiggity yourself:

1. Build it, or use an installed FFmpeg.
   - Linux: [`packaging/ffmpeg/build.sh`](../packaging/ffmpeg/build.sh).
   - Windows: [`packaging/ffmpeg/build-windows.sh`](../packaging/ffmpeg/build-windows.sh) in an MSYS2 UCRT64 shell. The script lists the packages it needs. An installed FFmpeg must be version 6 or later and a static build, because the sandbox cannot read DLLs in most folders.
2. Set `BINDIGGITY_FFMPEG` to the path of `ffmpeg` (`ffmpeg.exe` on Windows). `ffprobe` must be in the same directory. Without the variable, BinDiggity looks for both next to `bindiggity-app`.

**Settings → Automation → Video playback** shows whether it was found. Repackaging keeps the original picture and sound and is on by default. Conversion re-encodes up to 720p, uses a lot of processor time and is off until you allow it. At most two videos are processed at once. On Windows, a video that is not downloaded is copied to `scratch` in the data folder while it plays, up to 128 MB each for two videos, and so are the first 8 MB while its thumbnail is made.

The player offers two menus when FFmpeg is there:

- **Subtitles** lists text subtitles inside the video, and subtitle files (`.srt`, `.ass`, `.ssa`, `.vtt`) that the same sender posted beside it under the same name. The last language is chosen again for the next video. Subtitles stored as pictures cannot be shown. Tracks inside a video over 128 MiB need the video to be downloaded.
- **Quality** converts to 720p, 480p or 360p when conversion is allowed. "Auto" starts with the original where the browser can play it, and goes one size down when the video keeps stopping. It does that only when the server already has the whole video, because a smaller picture does not help while the news server is the slow part.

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

To add a provider, open **Settings → Providers**, enter the endpoint's TLS configuration and credentials, and save. Changes reload the running provider pools. Then open **Groups** and **Find groups**, enter a name under **Add a group by name**, select **Follow**, and then **Start**. A crawl reads the newest posts first and then older ones, up to **Headers per refresh** (500,000 at first, or no limit). While BinDiggity runs, followed groups are refreshed on their own and read further back each time until the whole group is covered, or until the limit you set for keeping posts. Reading older posts waits while less than 5 GB is free on the catalog's drive. A group that several providers carry is read from each of them, one after the other. **Settings → Automation → Default refresh** sets this for all groups, and **Settings** on a group lets it differ. **Start** and **Stop** on a group work on all its crawls together: **Start** reads until the group is covered, also when automatic refresh is off, and **Stop** lasts until you start it again. **Crawl order…** decides which group goes first when several wait; without an order they take turns. A crawl of more than 10 million headers asks for confirmation with its size and estimated time; the server refuses one that was not confirmed. **Crawl a part of it**, under **Settings** on a group, lets you choose the newest headers, dates, an article range or the full group, shows the estimated size first, and can stop when the catalog reaches a size you set. Headers read before the limit are kept. The top bar, **Queue** and the group count the new files while a crawl runs. **Find missing files**, under **Settings** on a group, shows for each provider how many of its headers were read. **Recrawl…** reads them again, all of them, the newest or by date, and adds the posts that are missing. Posts you removed, and those past the limit for keeping posts, stay away. Restart the service after replacing a mounted secret or CA file to load its new contents.

## Windows standalone and portable

### Install, update and remove

- **Installer:** `BinDiggity-<version>-windows-x64-setup.exe` installs for the current user in `%LOCALAPPDATA%\Programs\BinDiggity`, without administrator rights. It is not signed, so Windows shows a warning first: choose **More info**, then **Run anyway**.
- **Portable zip:** unpack `BinDiggity-<version>-windows-x64-portable.zip` to a folder of your own. It holds the same files and adds nothing to the Start menu. The place of the data folder is still remembered in `%LOCALAPPDATA%\BinDiggity`.
- **Update:** run the newer installer. It closes BinDiggity first and keeps your data, the desktop shortcut and starting at sign-in as they are. For the portable zip, quit BinDiggity and replace the folder.
- **Remove:** use **Installed apps** in Windows. The catalog, downloads and settings stay in the data folder, and the last page shows where that is.

### With its own window

Start `BinDiggity.exe`. It is the same application with a window, and it needs `bindiggity-media-worker.exe` and the `ui` folder next to it. The first start asks for the data folder. There is no code to paste.

- **Closing the window** keeps BinDiggity running, so that crawls and downloads continue. The icon in the notification area opens the window again. Its menu has **Quit**, and a switch for keeping BinDiggity running.
- **A second start** shows the window that is already open. `BinDiggity.exe --quit` ends the running copy and waits for it, and `--background` starts without showing the window.
- **Settings** of the window (size, place, port) are in `<root>/config/shell.json`, the browser data in `<root>/runtime/webview2`, and the logs in `<root>/logs` (five files of 5 MB).
- **WebView2** is part of Windows 11. The window opens only BinDiggity's own address. Edge's background services and its sign-in to Microsoft accounts are switched off, so WebView2 should contact no other computer. Microsoft updates WebView2 and can change these switches.

`BinDiggity.exe` and `bindiggity-app.exe` cannot use the same data folder at the same time.

### In a browser

Build or obtain `bindiggity-app.exe`, the matching `bindiggity-media-worker.exe`, and the compiled frontend. Place both executables together, with the built UI in a folder named `ui` next to them, or set `BINDIGGITY_STATIC_DIR` to its directory. The programs contain the C runtime, so Windows needs no Visual C++ package. This PowerShell example runs the service in a browser with an explicit portable root.

```powershell
$env:BINDIGGITY_MODE = 'loopback'
$env:BINDIGGITY_DATA_ROOT = 'D:\UsenetData'
$env:BINDIGGITY_BIND = '127.0.0.1:8765'
$env:BINDIGGITY_STATIC_DIR = (Resolve-Path '.\frontend\dist').Path
.\bindiggity-app.exe
```

Choose a private, local NTFS root whose parent exists. An exFAT drive also works, such as a VeraCrypt volume, but it has no permissions, so every account and program on the computer can read and change the data. The app asks about that when you pick the folder. With `BINDIGGITY_DATA_ROOT`, set `BINDIGGITY_ALLOW_DRIVE_WITHOUT_PERMISSIONS=true` to agree. See [Install BinDiggity](INSTALL.md#windows) for what else to know about exFAT. If the drive goes away, `bindiggity-app.exe` ends with an error within about ten seconds.

For interactive selection, unset `BINDIGGITY_DATA_ROOT` and launch `bindiggity-app.exe --pick-root`. Subsequent launches can reuse `%LOCALAPPDATA%\BinDiggity\root.json`. The locator identifies the volume and the private root UUID. Supplying an explicit data root takes precedence. [Windows bootstrap](../crates/desktop/src/bootstrap.rs)

Open the loopback URL for the listener, such as `http://127.0.0.1:8765/`. Paste the contents of the owner-only `<root>/runtime/bootstrap.nonce` into the unlock form. A launcher can also hand off the nonce in the URL fragment `#bootstrap=<nonce>`. The UI removes the fragment and exchanges the one-time nonce for a session. Restart the service to generate a fresh nonce if another unlock is needed.

To test an installed copy, run `bindiggity-app.exe --self-check`. It uses a temporary data folder and contacts no newsgroup server. It checks the catalog, the interface, sign-in, the sandboxed picture decoder and FFmpeg if it is included, and exits with an error if one of them fails.

The engine locks the root for the running instance. On Windows, provider credentials use current-user DPAPI with root-specific entropy, and the media worker runs under AppContainer and Job Object restrictions. Authenticode signing is still to come. [Windows packaging](../packaging/windows/README.md)

## Pause and offline operation

Use **Settings & Activity** to change the persistent switches. Enable `offline_mode` to suppress provider traffic. Local catalog browsing and eligible local jobs such as grouping can continue. Enable `pause_all` to stop the runner claiming new jobs, including local grouping. An already claimed job can finish. For an offline catalog replacement, stop the engine and wait for it to exit. [Job runner](../crates/server/src/worker.rs)

## Backup and restore

Backups are under **Settings, Storage**. Open **Details** of a backup for its path, BLAKE3 digest and catalog version. Copy the completed file from the private root to separate protected storage and verify its size and digest there.

- **Automatic backups.** **Back up settings every day** and **Back up the full catalog every week** are off until you turn them on. The weekly backup waits until no crawl or download is running, and is skipped with a note when the disk has less free space than the catalog's size plus 2 GB. **Remove old automatic backups** keeps the newest 7 settings backups and the newest 2 full ones; both numbers can be changed. An old one is removed only after that many newer ones were read back and matched their digests. Backups made by hand, and all backups from versions before this setting existed, stay until you delete them.
- **Settings backup (Tier A, portable JSON).** Select **Back Up Settings Now** for user intent such as searches, bookmarks, virtual scopes, policies, settings and non-secret endpoint configuration. To go back to one, select **Restore** beside it. On another installation, back up existing state first, then use **Restore settings from a file**. Check the restored policies, bookmarks and switches, then re-enter provider credentials as needed.
- **Full catalog backup (Tier B).** Select **Back Up Full Catalog Now**. The online backup API produces a standalone, checked snapshot while the source catalog is live. Back up downloads and other private-root files separately. To restore, stop the application and run it once with `--restore-tier-b <snapshot> --blake3 <digest from the receipt>` and the same data root. In Docker:

  ```sh
  docker compose stop bindiggity
  docker compose run --rm bindiggity --restore-tier-b /var/lib/bindiggity/UsenetData/backups/<snapshot>.sqlite --blake3 <digest>
  docker compose up -d bindiggity
  ```

  The command refuses to run while the application holds the data root. It checks the digest, integrity and schema version, applies any newer migrations to a staged copy, and only then swaps it in. The replaced catalog is kept in `backups/replaced-catalog-…`; delete that folder once you are satisfied. The staged copy needs free space equal to the snapshot. [Backup implementation](../crates/engine/src/storage/lifecycle.rs)
- **Matched Tier B, hybrid hot + cold pair.** This is an engine API (`create_matched_tier_b_backup` / `restore_matched_tier_b_backup`). The **Back Up Full Catalog Now** button does not yet call it. [Matched backup implementation](../crates/engine/src/storage/hybrid_backup.rs)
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

## Give space back to the disk

After old posts are removed, the catalog file keeps its size and reuses the space for new posts. To make the file smaller, use **Settings, Storage, Give space back to the disk, Compact catalog**. The panel shows how much comes back, how much free space the copy needs and about how long it takes.

- Crawls, downloads and changes wait while it runs. Browsing continues. You can cancel until the new file is put in place.
- It is never started automatically, and it needs room for a second, smaller catalog. It does not help when the disk is already full.
- If the application stops during a run, the next start finishes or undoes it. Leave `catalog.db.compact` and `catalog.db.before-compact` in the `catalog` folder alone until the application has started once.

## Logs, sessions and limits

- **Logs** are written to standard error (`docker logs`). Set `BINDIGGITY_LOG` to `error`, `warn`, `info` (default), `debug` or `trace`. Startup, shutdown, logins, failed logins, job failures and download recovery are recorded. Subjects, filenames, message-IDs and credentials are not logged.
- **Sessions.** In Docker mode a session ends after 7 days without a request or 30 days in total, and at most 32 sessions are kept. Sign in again when that happens.
- **Login throttling.** After 10 failed password attempts within one minute, further attempts from any client receive `429` until the minute passes.
- **File size.** Files larger than 128 MiB cannot yet be previewed or downloaded.
- **Jobs.** Crawls of three groups (Groups → Groups crawled at once, 1 to 20), one crawl for each group, several downloads (set by the resource profile) and one grouping refresh can run at the same time. A job that fails for a transient provider reason is retried after a pause that doubles from 1 second up to 60 seconds. On shutdown the running download or crawl is returned to the queue.
- **Download folders.** Files whose subjects have a title in common are saved in a folder with that title, without the number that counts the files. That includes a file downloaded alone, if the catalog has others that were posted with it. If the subject only names the file, the common part of the filenames is used. A file that has its subject to itself goes directly into the downloads folder. A folder or preset that you choose yourself always wins.
- **Opening downloaded files.** The Windows app opens a downloaded file or shows it in its folder. In Docker, on Linux and in a browser that signs in to a server, the files are on the server, so the page shows the folder there and offers **Save a copy** instead.
- **Interrupted downloads.** At startup the application finishes or abandons any download that was being published when the process stopped and removes its leftover `.inflight` file.
- **Other variables.** `BINDIGGITY_ADMIN_PASSWORD_HASH` (hash as a plain variable; prefer the `_FILE` form), `BINDIGGITY_ADMIN_PASSWORD_FILE` (plaintext password file, hashed at startup). An empty `BINDIGGITY_PUBLIC_PORT` means unset. `BINDIGGITY_HOSTNAME_IS_DEDICATED` accepts `true`/`false`/`1`/`0`/`yes`/`no`; anything else stops startup.

## Supported platforms

| Target | State |
| --- | --- |
| Linux x86-64 in Docker (kernel 5.13 or later for Landlock) | Built, started and signed in to in CI |
| Linux x86-64 without Docker (Ubuntu 22.04, Debian 12 or newer, kernel 5.13 or later) | Installed as a service in CI on Ubuntu 24.04 |
| Unraid | The template's container is started in CI; not tried on a real server |
| Windows 11 x86-64 | Built and tested in CI, with an unsigned installer and a portable zip |
| Linux ARM64 | Expected to build; not tested |
| macOS, BSD | Not supported |

## Upgrading

Migrations are forward-only and run in one transaction at startup; a catalog written by a newer version is refused. Before upgrading, create a Tier B backup and copy it off the data volume. To roll back, stop the application, restore that snapshot as described under Backup and restore, and start the previous version.
