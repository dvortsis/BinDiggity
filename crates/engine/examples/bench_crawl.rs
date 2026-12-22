//! End-to-end header crawl throughput: TLS, overview parsing and the durable catalog.
//!
//! `cargo run --release -p bindiggity-engine --example bench_crawl -- [articles] [chunk] [connections]`

use bindiggity_contracts::{EpochId, GroupId, ProviderEndpointId};
use bindiggity_engine::catalog::{ProviderEndpointInput, SqliteCatalog};
use bindiggity_engine::jobs::crawl::{CrawlOptions, run_header_crawl_with_progress};
use bindiggity_engine::nntp::{Endpoint, Pool};
use bindiggity_nntp_sim::{SimArticle, SimConfig, SimGroup, SimServer};
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::time::Instant;

const GROUP: &str = "alt.binaries.bench";
const PARTS: u64 = 40;

/// Interleaved multipart posts, the shape of a busy binaries group.
fn article(number: u64) -> SimArticle {
    let (post, part) = ((number - 1) / PARTS, (number - 1) % PARTS + 1);
    let hash = blake3::hash(&post.to_le_bytes()).to_hex();
    SimArticle {
        article_number: number,
        message_id: format!("<{part}of{PARTS}.{}@example.org>", &hash[..22]),
        subject: format!(
            "[{:02}/60] - \"{}.part{:02}.rar\" yEnc ({part}/{PARTS})",
            post % 60 + 1,
            &hash[..24],
            post % 60 + 1
        ),
        from: format!("poster{} <p{}@example.org>", post % 500, post % 500),
        date: "Sun, 13 Dec 2026 12:00:00 +0000".into(),
        declared_bytes: 740_000 + part,
        raw_body_lines: Vec::new(),
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let arg = |i, default| {
        std::env::args()
            .nth(i)
            .map_or(Ok(default), |s| s.parse::<u64>())
    };
    let (articles, chunk, connections) = (arg(1, 500_000)?, arg(2, 5_000)?, arg(3, 5)?);
    let group = SimGroup {
        name: GROUP.into(),
        articles: (1..=articles).map(|n| (n, article(n))).collect(),
    };
    let sim = SimServer::start(SimConfig {
        groups: [(GROUP.into(), group)].into(),
        ..Default::default()
    })
    .await?;
    let mut roots = rustls::RootCertStore::empty();
    roots.add(sim.cert_der.clone().into())?;
    let pool = Pool::new(
        Endpoint {
            id: ProviderEndpointId(1),
            host: "127.0.0.1".into(),
            port: sim.addr.port(),
            server_name: "localhost".into(),
            credentials: None,
            compress: false,
            roots,
        },
        NonZeroUsize::new(connections as usize).ok_or("connections must be positive")?,
    )?;
    let dir = std::env::temp_dir().join(format!("bindiggity-bench-crawl-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let db = Arc::new(SqliteCatalog::open(&dir)?);
    let endpoint = db.upsert_provider_endpoint(
        None,
        &ProviderEndpointInput {
            name: "bench".into(),
            host: "127.0.0.1".into(),
            port: 563,
            tls_mode: "implicit_tls".into(),
            role: "primary".into(),
            max_connections: 5,
        },
    )?;
    let (group_id, epoch_id): (GroupId, EpochId) =
        db.ensure_followed_newsgroup(endpoint.endpoint_id, GROUP, true)?;

    let start = Instant::now();
    let mut lap = (start, 0);
    let summary = run_header_crawl_with_progress(
        &db,
        &pool,
        GROUP,
        group_id,
        epoch_id,
        chunk,
        None,
        CrawlOptions {
            max_fetch_workers: Some(16),
            ..Default::default()
        },
        |p| {
            if p.done - lap.1 >= articles.div_ceil(10) {
                let rate = (p.done - lap.1) as f64 / lap.0.elapsed().as_secs_f64();
                println!("{:>10} articles  {rate:>8.0}/s", p.done);
                lap = (Instant::now(), p.done);
            }
        },
    )
    .await?;
    let seconds = start.elapsed().as_secs_f64();
    println!(
        "{} inserted in {seconds:.1} s: {:.0} articles/s",
        summary.inserted,
        summary.inserted as f64 / seconds
    );
    drop(db);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
