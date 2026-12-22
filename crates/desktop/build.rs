//! Icon, version and manifest of the Windows programs.
fn main() {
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
