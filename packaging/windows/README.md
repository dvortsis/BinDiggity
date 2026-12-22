# Windows packaging

The Windows 11 x64 browser deployment uses `bindiggity-app.exe`, a sibling `bindiggity-media-worker.exe` and the compiled frontend pointed to by `BINDIGGITY_STATIC_DIR`. The launcher supports an explicit portable data root or a Win32 folder picker with `--pick-root`. See the deployment guide for the PowerShell launch command and loopback unlock flow. [Deployment guide](../../docs/DEPLOYMENT.md)

Put `ffmpeg.exe` and `ffprobe.exe` from [`packaging/ffmpeg/build-windows.sh`](../ffmpeg/build-windows.sh) beside the app to repackage and convert videos. Every Windows CI run also keeps them for 14 days as the artifact `ffmpeg-windows`.

The Tauri 2 WebView2 native window shell and installer packaging remain follow-on work. Production Authenticode signing also requires release signing credentials.
