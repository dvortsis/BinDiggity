//! F-001 acceptance: a download far above the old 128 MiB ceiling stays within a small,
//! constant amount of memory. Alone in its binary because it measures the whole process.
//!
//! `BINDIGGITY_LARGE_MB=2048 cargo test --release -p bindiggity-engine --test
//! large_download_memory -- --nocapture` runs the full 2 GiB case.
#![cfg(target_os = "linux")]

mod support;

use bindiggity_engine::catalog::SqliteCatalog;
use bindiggity_engine::downloads::download_and_publish;
use bindiggity_engine::storage::{DestinationRoot, PrivateRootManager};
use std::sync::Arc;
use std::time::{Duration, Instant};
use support::{Server, Synthetic, register_synthetic, temp_root};

fn peak_rss() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|l| l.starts_with("VmHWM:")).unwrap();
    line.split_whitespace()
        .nth(1)
        .unwrap()
        .parse::<u64>()
        .unwrap()
        * 1024
}

#[tokio::test(flavor = "multi_thread")]
async fn large_download_peak_memory_is_bounded() {
    let mb: u64 = std::env::var("BINDIGGITY_LARGE_MB")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(384);
    let dir = temp_root("dl_memory");
    let root = PrivateRootManager::open(&dir).unwrap();
    let catalog = SqliteCatalog::open(&dir.join("catalog")).unwrap();
    let file = Synthetic::new("big.bin", mb * 1024 * 1024 + 123, 768 * 1000);
    let id = register_synthetic(&dir, 1, &file);
    let server = {
        let file = file.clone();
        Server::start(
            Duration::ZERO,
            Arc::new(move |id| file.index(id).map(|i| file.body(i))),
        )
        .await
    };
    let pool = server.pool(1, 20);
    let started = Instant::now();
    download_and_publish(
        &root,
        &catalog,
        &[&pool],
        id,
        DestinationRoot::Downloads,
        "big.bin",
    )
    .await
    .unwrap();
    let took = started.elapsed();
    let peak = peak_rss();
    println!(
        "{mb} MiB in {took:.1?} ({:.0} MiB/s including the test server), peak RSS {} MiB",
        mb as f64 / took.as_secs_f64(),
        peak >> 20
    );
    file.assert_file(&dir.join("downloads/big.bin"));
    drop((catalog, root));
    let _ = std::fs::remove_dir_all(&dir);
    // Includes the test server, which runs in this process.
    assert!(peak < 256 * 1024 * 1024, "peak RSS was {} MiB", peak >> 20);
}
