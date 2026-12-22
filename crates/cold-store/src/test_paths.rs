//! Disposable fixtures for containment regression tests.
use std::{fs, path::Path};

pub(crate) fn redirect_directory(link: &Path, target: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        // cmd receives only fixed fixture names, including the relative target.
        // mklink /J does not require the symbolic-link privilege.
        let parent = link.parent().unwrap();
        let name = link.file_name().unwrap().to_str().unwrap();
        assert!(name.chars().all(|c| c.is_ascii_alphanumeric() || c == '.'));
        assert_eq!(target.file_name().unwrap(), "external");
        let relative = if parent.join("external") == target {
            "external"
        } else {
            assert_eq!(parent.parent().unwrap().join("external"), target);
            r"..\external"
        };
        let result = std::process::Command::new("cmd")
            .current_dir(parent)
            .args(["/d", "/c", "mklink", "/J", name, relative])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
}

pub(crate) fn redirect_file(link: &Path, target: &Path) -> bool {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).unwrap();
        true
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_file(target, link).is_ok()
    }
}

pub(crate) fn assert_external_intact(path: &Path) {
    assert_eq!(fs::read(path.join("sentinel")).unwrap(), b"external data");
    assert_eq!(fs::read_dir(path).unwrap().count(), 1);
}
