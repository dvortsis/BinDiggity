# Windows packaging

Windows 11 x64 has two programs. `BinDiggity.exe` is the application with its own window. `bindiggity-app.exe` is the same application for a console and a browser. Both need `bindiggity-media-worker.exe` and the built interface in a folder named `ui` next to them. The C runtime is inside the programs. [Deployment guide](../../docs/DEPLOYMENT.md)

Put `ffmpeg.exe` and `ffprobe.exe` from [`packaging/ffmpeg/build-windows.sh`](../ffmpeg/build-windows.sh) beside the app to repackage and convert videos. Every Windows CI run also keeps them for 14 days as the artifact `ffmpeg-windows`.

- `BinDiggity.exe --self-check` tests an installed copy on a temporary data folder, without a window.
- `BinDiggity.exe --window-check` also tests the real window. It needs a temporary folder in `BINDIGGITY_DATA_ROOT`.

`BinDiggity.ico` holds the sizes 16, 32, 48 and 192 from `frontend/public/branding/favicons`. `installer.bmp` is `frontend/public/branding/logos/about-logo.webp` on dark blue.

## Installer and portable zip

`build.sh` puts the finished parts together as `BinDiggity-<version>-windows-x64-setup.exe` and `BinDiggity-<version>-windows-x64-portable.zip`. Both hold the same files. The [workflow](../../.github/workflows/windows-package.yml) builds the parts, runs `build.sh` and tests the results with `scripts/test_windows_packages.py`: self-check, installation, update of a running copy, and removal.

`installer.nsi` is for NSIS 3. It installs for the current user, without administrator rights and without downloading anything:

- The program goes to `%LOCALAPPDATA%\Programs\BinDiggity`, with an entry in the Start menu. A desktop shortcut and starting at sign-in are choices, and an update keeps them.
- An update or removal closes the running application first. If it cannot, nothing is changed.
- Removal also deletes the sign-in entry and the sandbox profile `BinDiggity.MediaWorker`. It keeps the data folder and shows where it is.
- `/S` installs or removes silently. `/D=<folder>`, last and without quotes, chooses another folder.

The files are not signed, so Windows shows a warning when the installer starts. Production Authenticode signing requires release signing credentials.
