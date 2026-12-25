//! The built programs, started the way an installed copy is.
//! Needs `cargo build --workspace --bins` for the media worker.
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};
#[cfg(windows)]
use std::{
    thread,
    time::{Duration, Instant},
};

const APP: &str = env!("CARGO_BIN_EXE_bindiggity-app");

struct TestDir(PathBuf);
impl TestDir {
    fn new() -> Self {
        Self::on(&std::env::temp_dir())
    }

    fn on(base: &Path) -> Self {
        let path = base.join(format!("bindiggity-installed-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn child(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(&path).unwrap();
        path
    }
}
impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The FFmpeg build that ships for Windows, which CI makes before the tests.
fn shipped_ffmpeg() -> Option<std::ffi::OsString> {
    std::env::var_os("BINDIGGITY_TEST_SHIPPED_FFMPEG")
}

fn self_check(ui: &Path, temporary: &Path) -> Output {
    let mut command = Command::new(APP);
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("BINDIGGITY_") {
            command.env_remove(name);
        }
    }
    if let Some(ffmpeg) = shipped_ffmpeg() {
        command.env("BINDIGGITY_FFMPEG", ffmpeg);
    }
    command
        .arg("--self-check")
        .env("BINDIGGITY_STATIC_DIR", ui)
        .env("TMPDIR", temporary)
        .env("TMP", temporary)
        .output()
        .unwrap()
}

#[test]
fn self_check_reports_each_part_and_leaves_nothing_behind() {
    let dir = TestDir::new();
    let (ui, temporary) = (dir.child("ui"), dir.child("temporary"));
    fs::create_dir(ui.join("assets")).unwrap();
    fs::write(ui.join("assets/app-1.js"), "1").unwrap();
    fs::write(
        ui.join("index.html"),
        r#"<script src="/assets/app-1.js"></script>"#,
    )
    .unwrap();
    let done = self_check(&ui, &temporary);
    let text = String::from_utf8_lossy(&done.stdout);
    let errors = String::from_utf8_lossy(&done.stderr);
    assert!(done.status.success(), "{text}\n{errors}");
    for line in [
        "ok: catalog and server",
        "ok: interface and sign-in",
        "ok: sandboxed picture decoder",
        "Self-check passed.",
    ] {
        assert!(text.contains(line), "{text}\n{errors}");
    }
    if shipped_ffmpeg().is_some() {
        assert!(text.contains("ok: sandboxed FFmpeg "), "{text}\n{errors}");
    }
    assert_eq!(fs::read_dir(&temporary).unwrap().count(), 0);

    // An interface with a missing file is an incomplete installation.
    fs::remove_file(ui.join("assets/app-1.js")).unwrap();
    let broken = self_check(&ui, &temporary);
    assert!(!broken.status.success());
    let errors = String::from_utf8_lossy(&broken.stderr);
    assert!(errors.contains("/assets/app-1.js answered 404"), "{errors}");
    assert_eq!(fs::read_dir(&temporary).unwrap().count(), 0);
}

/// The real window on the real interface, whose build CI puts into `BINDIGGITY_TEST_UI`.
#[cfg(windows)]
#[test]
fn the_app_window_signs_in_opens_a_viewer_and_quits() {
    window_check(&TestDir::new(), false);
}

/// CI names an exFAT drive in `BINDIGGITY_TEST_EXFAT`. It has no permissions and no hard links.
#[cfg(windows)]
#[test]
fn the_app_window_works_with_its_data_on_an_exfat_drive() {
    match std::env::var_os("BINDIGGITY_TEST_EXFAT") {
        Some(drive) => window_check(&TestDir::on(drive.as_ref()), true),
        None => eprintln!("skipped: BINDIGGITY_TEST_EXFAT is not set"),
    }
}

/// The application has shorter limits of its own, so this one is for a process that is stuck.
#[cfg(windows)]
const WINDOW_CHECK: Duration = Duration::from_secs(180);

#[cfg(windows)]
fn window_check(dir: &TestDir, without_permissions: bool) {
    let Some(ui) = std::env::var_os("BINDIGGITY_TEST_UI") else {
        eprintln!("skipped: BINDIGGITY_TEST_UI is not set");
        return;
    };
    let root = dir.0.join("root");
    // Files, because a browser process that stays behind could keep a pipe open.
    let (out, err) = (dir.0.join("out.txt"), dir.0.join("err.txt"));
    let mut app = Command::new(env!("CARGO_BIN_EXE_BinDiggity"))
        .arg("--window-check")
        .env("BINDIGGITY_STATIC_DIR", ui)
        .env("BINDIGGITY_DATA_ROOT", &root)
        .env(
            "BINDIGGITY_ALLOW_DRIVE_WITHOUT_PERMISSIONS",
            without_permissions.to_string(),
        )
        .stdout(fs::File::create(&out).unwrap())
        .stderr(fs::File::create(&err).unwrap())
        .spawn()
        .unwrap();
    let started = Instant::now();
    let status = loop {
        match app.try_wait().unwrap() {
            None if started.elapsed() < WINDOW_CHECK => thread::sleep(Duration::from_millis(100)),
            status => break status,
        }
    };
    if status.is_none() {
        let _ = app.kill();
        let _ = app.wait();
    }
    let read = |path: &Path| match fs::read(path) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(err) => format!("{}: {err}", path.display()),
    };
    let (text, errors) = (read(&out), read(&err));
    let log = read(&root.join("logs/bindiggity.log"));
    let status = status
        .unwrap_or_else(|| panic!("still running after {WINDOW_CHECK:?}\n{text}\n{errors}\n{log}"));
    assert!(status.success(), "{status}\n{text}\n{errors}\n{log}");
    for line in ["ok: it closes", "ok: the maximised window"] {
        assert!(text.contains(line), "{text}\n{errors}\n{log}");
    }
    assert!(log.contains("shutdown complete"), "{log}");
    // The next start opens the same port and place, and the browser's data stayed private.
    let state = fs::read_to_string(root.join("config/shell.json")).unwrap();
    assert!(state.contains("\"port\":1"), "{state}");
    assert!(root.join("runtime/webview2").is_dir());
}

/// See `.cargo/config.toml`. A DLL name stands in the import table as plain text.
#[cfg(all(windows, target_env = "msvc"))]
#[test]
fn programs_contain_the_c_runtime() {
    let app = Path::new(APP);
    for program in [
        app.to_owned(),
        env!("CARGO_BIN_EXE_BinDiggity").into(),
        app.with_file_name("bindiggity-media-worker.exe"),
    ] {
        let bytes = fs::read(&program).unwrap().to_ascii_lowercase();
        for dll in ["vcruntime140", "msvcp140", "api-ms-win-crt-"] {
            let imported = bytes
                .windows(dll.len())
                .any(|found| found == dll.as_bytes());
            assert!(!imported, "{} needs {dll}", program.display());
        }
    }
}
