//! Icon, version and manifest of the Windows programs, and the commit that all are built from.
use std::{env, path::Path, process::Command};

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    let text = String::from_utf8(out.stdout).ok()?;
    (out.status.success() && !text.trim().is_empty()).then(|| text.trim().to_owned())
}

/// The commit and its time, from `BINDIGGITY_BUILD` or else from Git. A Docker build has no Git
/// history, so it gets the variable. Without both, the About page says that the build is unknown.
fn record_commit() {
    println!("cargo:rerun-if-env-changed=BINDIGGITY_BUILD");
    // The log changes with each commit, HEAD with each switch to another branch.
    for name in ["HEAD", "logs/HEAD"] {
        if let Some(path) = git(&["rev-parse", "--git-path", name])
            && Path::new(&path).exists()
        {
            println!("cargo:rerun-if-changed={path}");
        }
    }
    let build = env::var("BINDIGGITY_BUILD")
        .ok()
        .filter(|text| !text.trim().is_empty())
        .or_else(|| git(&["log", "-1", "--format=%H %cI"]))
        .unwrap_or_default();
    println!("cargo:rustc-env=BINDIGGITY_BUILD={}", build.trim());
}

fn main() {
    record_commit();
    println!("cargo:rerun-if-changed=../../packaging/windows/BinDiggity.ico");
    println!("cargo:rerun-if-changed=windows.manifest");
    #[cfg(windows)]
    winresource::WindowsResource::new()
        .set_icon("../../packaging/windows/BinDiggity.ico")
        .set_manifest_file("windows.manifest")
        .set("FileDescription", "BinDiggity")
        .set("ProductName", "BinDiggity")
        .compile()
        .expect("the Windows resources must compile");
}
