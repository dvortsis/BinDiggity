use std::{env, path::PathBuf};
fn main() {
    let sys = PathBuf::from(
        env::var_os("DEP_ROCKSDB_CARGO_MANIFEST_DIR")
            .expect("librocksdb-sys must export the directory of its bundled sources"),
    );
    println!("cargo:rerun-if-changed=cpp/contained_fs.h");
    println!("cargo:rerun-if-changed=cpp/contained_fs.cc");
    let mut build = cc::Build::new();
    build
        .cpp(true)
        .std("c++20")
        .include(sys.join("rocksdb/include"))
        .define("NDEBUG", "1")
        .file("cpp/contained_fs.cc");
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        build
            .flag("/EHsc")
            .define("OS_WIN", None)
            .define("NOMINMAX", None);
    }
    build.compile("bindiggity_contained_fs");
}
