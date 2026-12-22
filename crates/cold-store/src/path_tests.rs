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
