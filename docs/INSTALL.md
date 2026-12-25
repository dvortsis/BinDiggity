# Install BinDiggity

> **There is no release yet.** The files and the Docker image named here do not exist publicly until the first one. Until then, [build them yourself](#build-the-files-yourself).

## Choose an option

| You have | Use | How you open it |
|---|---|---|
| A Windows 11 PC | [Installer](#windows) | Its own window |
| A Windows 11 PC, but nothing should be installed | [Portable zip](#windows) | Its own window |
| A Linux PC or server without Docker | [Linux download](#linux-without-docker) | Browser on that computer |
| A server with Docker | [Docker Compose](#docker-compose) | Browser on any device |
| A server with Docker, and you write your own commands | [Docker](#docker) | Browser on any device |
| An Unraid server | [Unraid template](#unraid) | Browser on any device |

All of them need a 64-bit Intel or AMD processor (x86-64) and your own Usenet provider account. ARM, such as a Raspberry Pi, is not supported.

**Disk.** Put the data on a local SSD with plenty of space. Network shares do not work, because the catalog could be damaged there.

**HTTPS.** If you open BinDiggity from other devices, it only accepts HTTPS and a hostname that nothing else uses, such as `usenet.example.org`. With Docker Compose this can be set up for you. With the other options you need a reverse proxy, such as Caddy, Nginx Proxy Manager or SWAG. It has to pass on the original `Host` header.

## Windows

- **Installer:** download `BinDiggity-0.1.0-windows-x64-setup.exe` and run it. It needs no administrator rights. The file is not signed, so Windows shows a warning: choose **More info**, then **Run anyway**.
- **Portable:** download `BinDiggity-0.1.0-windows-x64-portable.zip`, unpack it to a folder of your own and start `BinDiggity.exe`.

BinDiggity asks where to keep its data at the first start. Choose a place outside the program's own folder.

| Drive | Data folder |
|---|---|
| NTFS, also an encrypted one | Recommended. Only your Windows account can read it |
| exFAT, such as many external drives and VeraCrypt volumes | Works after a warning, see below |
| FAT32, or a network drive | Not possible |

**Before you agree to exFAT:**

- exFAT has no permissions. While the drive is connected, every account and program on the computer can read and change BinDiggity's data. Your provider password stays encrypted for your Windows account.
- exFAT has no journal, so files are damaged more easily when the drive goes away during a write. **Quit** BinDiggity before you dismount or unplug the drive. In VeraCrypt's preferences, leave the option off that forces an automatic dismount although files are open.
- BinDiggity's backups are in the data folder, so they are on the same drive. Copy one to another drive now and then.

**If the drive is not there** when BinDiggity starts, it asks you to mount or connect it. If it goes away while BinDiggity runs, BinDiggity closes with a message. Mount the drive and start it again; downloads continue.

| To | Do this |
|---|---|
| Open a downloaded file | **Open** or **Show in folder** on the **Downloads** page, in the preview pane or in the file's right-click menu |
| Close the window, but continue downloads | Just close it. The icon next to the clock opens it again |
| End BinDiggity | **Quit** in the icon's menu |
| Update | Run the newer installer. With the portable zip, quit BinDiggity and replace its folder |
| Remove it | **Installed apps** in Windows. With the portable zip, quit BinDiggity and delete its folder. Your data stays |

## Linux without Docker

It needs a current distribution with systemd, such as Ubuntu 22.04, Debian 12, Fedora or anything newer. Sign in as the user who will use BinDiggity, not as root.

1. Download `BinDiggity-0.1.0-linux-x64.tar.gz`, then unpack and install it:

   ```sh
   tar xzf BinDiggity-0.1.0-linux-x64.tar.gz
   cd BinDiggity-0.1.0-linux-x64
   ./install.sh --data /path/to/a/big/disk/UsenetData
   ```

   Without `--data`, everything is kept in `~/.local/share/bindiggity`. The folder that contains `UsenetData` has to belong to you.
2. Open the link it shows. The link signs in one browser, once.

BinDiggity now runs in the background and starts with the computer.

| To | Do this |
|---|---|
| Open it again | Use the BinDiggity icon, or `bindiggity open` |
| Sign in with another browser, or after a restart | `bindiggity new-link`. The first browser is signed out |
| Open it from another computer | `ssh -L 8765:127.0.0.1:8765 you@server` there, then open the link there |
| Stop or start it | `systemctl --user stop bindiggity` or `start` |
| Read its log | `journalctl --user -u bindiggity` |
| Update | Run `./install.sh` from the newer download |
| Remove it | `bindiggity uninstall`. Your data stays |
| Try it without installing | `./bindiggity run`, then `./bindiggity link` in a second terminal |

If your shell does not find `bindiggity`, sign out and in again, or use `~/.local/bin/bindiggity`.

**From other devices with a password.** Point your reverse proxy at `http://127.0.0.1:8765`. Create the password file, then fill in the lines at the end of `~/.config/bindiggity/bindiggity.conf` and restart the service:

```sh
(umask 077; ~/.local/lib/bindiggity/bindiggity-app --hash-password > ~/.config/bindiggity/admin.hash)
```

It waits for you to type the password and press Enter. The password is visible while you type.

## Docker Compose

1. Make a folder, and put `compose.yml` and `example.env` from the release in it. Rename `example.env` to `.env`.
2. Create the password file. Type the password and press Enter:

   ```sh
   docker run --rm -i --entrypoint /app/bindiggity-app ghcr.io/dvortsis/bindiggity:0.1.0 --hash-password > admin.hash
   sudo chown 10001:10001 admin.hash && sudo chmod 400 admin.hash
   ```
3. In `.env`, enter your hostname and set `BINDIGGITY_HOSTNAME_IS_DEDICATED=true`.
4. Choose how HTTPS works:
   - **You have a reverse proxy on this machine:** point it at `http://127.0.0.1:8080`.
   - **You have none:** remove the `#` before `COMPOSE_PROFILES=https`. If the hostname works on the internet and ports 80 and 443 reach this machine, the certificate is made for you. If the hostname only works at home, also remove the `#` before `BINDIGGITY_HTTPS_OPTIONS`. Your browser then warns about the certificate the first time.
5. Start it with `docker compose up -d`, and open `https://` and your hostname.

**Update:** set `BINDIGGITY_VERSION` in `.env` to the new version, then run `docker compose up -d`.

**Remove:** `docker compose down`. Your data stays in a Docker volume. `docker compose down -v` deletes it too.

## Docker

Create `admin.hash` as in step 2 above, and point your reverse proxy at `http://127.0.0.1:8080`. Then:

```sh
docker run -d --name bindiggity --restart unless-stopped --stop-timeout 20 \
  --read-only --tmpfs /tmp --cap-drop ALL --security-opt no-new-privileges --pids-limit 256 \
  -p 127.0.0.1:8080:8080 \
  -v bindiggity:/var/lib/bindiggity/UsenetData \
  -v "$PWD/admin.hash:/run/secrets/admin.hash:ro" \
  -e BINDIGGITY_ADMIN_PASSWORD_HASH_FILE=/run/secrets/admin.hash \
  -e BINDIGGITY_DEDICATED_HOSTNAME=usenet.example.org \
  -e BINDIGGITY_HOSTNAME_IS_DEDICATED=true \
  ghcr.io/dvortsis/bindiggity:0.1.0
```

## Unraid

You need a reverse proxy with HTTPS, such as Nginx Proxy Manager or SWAG. This template has not been tried on a real Unraid server yet.

1. Open the Unraid terminal and get the template:

   ```sh
   wget -O /boot/config/plugins/dockerMan/templates-user/my-BinDiggity.xml \
     https://raw.githubusercontent.com/dvortsis/BinDiggity/main/packaging/unraid/bindiggity.xml
   ```
2. In the same terminal, make the password hash. Type the password and press Enter, then copy the line that starts with `$argon2id$`:

   ```sh
   docker run --rm -i --entrypoint /app/bindiggity-app ghcr.io/dvortsis/bindiggity:0.1.0 --hash-password
   ```
3. In **Docker → Add Container**, choose **BinDiggity** under **Template**. Fill in the hostname and the password hash, and set **Hostname is used for nothing else** to `true`.
4. Check the data folder. It has to name a pool directly, such as `/mnt/cache/appdata/bindiggity`. Folders under `/mnt/user` are refused.
5. Choose **Apply**, and point your reverse proxy at port 8765 of the server. Then open `https://` and your hostname.

If the log says that permission was denied, run `chown 99:100 /mnt/cache/appdata/bindiggity`.

## Good to know

- **Before an update**, make a backup in **Storage & Backups**. An older version cannot open data that a newer one has used.
- **Saved provider passwords** are encrypted on Windows. On Linux and in Docker they are protected by file permissions, unless you set up a [key file](DEPLOYMENT.md#mounted-credentials-and-certificates).
- **All settings, backups and troubleshooting** are in the [deployment guide](DEPLOYMENT.md).
- `SHA256SUMS.txt` in the release lets you check your downloads: `sha256sum -c --ignore-missing SHA256SUMS.txt`.

## Build the files yourself

For Linux and Docker you need Docker and a copy of this repository. The first build takes 10 to 30 minutes.

```sh
# The commit, for the About page
export BINDIGGITY_BUILD="$(git log -1 --format='%H %cI')"
# The Docker image, for Docker, Compose and Unraid
docker build -f packaging/docker/Dockerfile --build-arg BINDIGGITY_BUILD -t ghcr.io/dvortsis/bindiggity:0.1.0 .
# The Linux download, in the folder "packages"
docker build -f packaging/docker/Dockerfile --build-arg BINDIGGITY_BUILD --target linux-download --output packages .
```

On Unraid, build the image on the server itself, or copy it there with `docker save` and `docker load`.

The Windows files need a Windows PC with the [build tools](DEPLOYMENT.md#building-from-source). The steps are in the [workflow that builds them](../.github/workflows/windows-package.yml).
