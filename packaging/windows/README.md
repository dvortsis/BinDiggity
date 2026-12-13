# Windows Packaging (Installer & Portable)

- Target: Windows 11 x86-64 (`crates/desktop` + `crates/server` + `crates/media-worker` + `frontend/dist`).
- Pre-WebView Win32 folder picker initializes `<root>/runtime/webview2` before WebView2 starts (`SEC-016`).
- Production Authenticode signing keys remain `blocked_external_env` until provided.
