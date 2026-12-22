# Windows packaging

Windows 11 x64 has two programs. `BinDiggity.exe` is the application with its own window. `bindiggity-app.exe` is the same application for a console and a browser. Both need `bindiggity-media-worker.exe` and the built interface in a folder named `ui` next to them. The C runtime is inside the programs. [Deployment guide](../../docs/DEPLOYMENT.md)

- `BinDiggity.exe --self-check` tests an installed copy on a temporary data folder, without a window.
- `BinDiggity.exe --window-check` also tests the real window. It needs a temporary folder in `BINDIGGITY_DATA_ROOT`.

`BinDiggity.ico` holds the sizes 16, 32, 48 and 192 from `frontend/public/branding/favicons`. The installer is still to come. Production Authenticode signing also requires release signing credentials.
