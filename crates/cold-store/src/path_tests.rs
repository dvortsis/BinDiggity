use super::*;
use crate::test_paths::{assert_external_intact, redirect_directory, redirect_file};
use tempfile::tempdir;

#[test]
fn rejects_parent_components_before_normalizing() {
    let dir = tempdir().unwrap();
    assert!(matches!(
        checked_path(&dir.path().join("missing/../elsewhere")),
        Err(PathError::UnsafePathRedirection(_))
    ));
}

#[test]
fn rejects_redirected_ancestor_even_with_missing_leaf() {
    let dir = tempdir().unwrap();
    let external = dir.path().join("external");
    fs::create_dir(&external).unwrap();
    fs::write(external.join("sentinel"), b"external data").unwrap();
    let root = dir.path().join("root");
    redirect_directory(&root, &external);
    assert!(matches!(
        checked_path(&root.join(".")),
        Err(PathError::UnsafePathRedirection(_))
    ));
    assert!(matches!(
        checked_path(&root.join("missing")),
        Err(PathError::UnsafePathRedirection(_))
    ));
    assert_external_intact(&external);
}

#[test]
fn recursive_scan_rejects_junction_or_link_at_manifest_name() {
    let dir = tempdir().unwrap();
    let external = dir.path().join("external");
    fs::create_dir(&external).unwrap();
    fs::write(external.join("sentinel"), b"external data").unwrap();
    let root = dir.path().join("cold");
    fs::create_dir(&root).unwrap();
    redirect_directory(&root.join("CURRENT"), &external);
    assert!(matches!(
        verify_no_reparse_tree(&root),
        Err(PathError::UnsafePathRedirection(_))
    ));
    assert_external_intact(&external);
}

#[test]
fn recursive_scan_rejects_database_file_symlink() {
    let dir = tempdir().unwrap();
    let external = dir.path().join("external");
    fs::create_dir(&external).unwrap();
    fs::write(external.join("sentinel"), b"external data").unwrap();
    let root = dir.path().join("cold");
    fs::create_dir(&root).unwrap();
    if !redirect_file(&root.join("CURRENT"), &external.join("sentinel")) {
        eprintln!("Skipping file symlink check: Windows file symlink creation is unavailable");
        return;
    }
    assert!(matches!(
        verify_no_reparse_tree(&root),
        Err(PathError::UnsafePathRedirection(_))
    ));
    assert_external_intact(&external);
}

#[cfg(windows)]
#[test]
fn an_extended_length_path_is_checked_and_becomes_a_drive_path() {
    let dir = tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    assert!(base.to_str().unwrap().starts_with(r"\\?\"));
    let root = base.join("index");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("LOG"), b"log").unwrap();

    let drive = drive_form(checked_path(&root).unwrap());
    assert!(!drive.to_str().unwrap().starts_with(r"\\?\"));
    assert_eq!(drive.canonicalize().unwrap(), root);
    // As RocksDB names a file.
    let log = PathBuf::from(format!("{}/LOG", drive.display()));
    assert!(log.starts_with(&drive));
    assert_eq!(fs::read(checked_path(&log).unwrap()).unwrap(), b"log");

    // `cmd` cannot start in an extended-length directory.
    let external = dir.path().join("external");
    fs::create_dir(&external).unwrap();
    fs::write(external.join("sentinel"), b"external data").unwrap();
    redirect_directory(&dir.path().join("link"), &external);
    assert!(matches!(
        checked_path(&base.join("link").join("LOG")),
        Err(PathError::UnsafePathRedirection(_))
    ));
    for name in ["index.", "index ", "NUL", "index/LOG", "a:b"] {
        assert!(matches!(
            checked_path(&PathBuf::from(format!(r"{}\{name}", base.display()))),
            Err(PathError::UnsafePathRedirection(_))
        ));
    }
    let no_root = PathBuf::from(r"\\?\C:");
    assert_eq!(drive_form(no_root.clone()), no_root);
}
