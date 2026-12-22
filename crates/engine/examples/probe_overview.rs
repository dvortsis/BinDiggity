//! What limits header crawling at a real provider: waiting for the first line,
//! the size of requests, compression or the number of connections. Stores nothing.
//!
//! `NNTP_USER=… NNTP_PASS=… cargo run --release -p bindiggity-engine --example probe_overview -- <host> <port> <group> [connections]`
//!
//! Reads about 22,000 headers (some 6 MB) per connection, twice with compression. Pipelining can save at
//! most the "first line" share of a request.

use bindiggity_contracts::{EpochId, GroupId, ProviderEndpointId, ScopedArticleNumber};
use bindiggity_engine::nntp::{Endpoint, Pool, default_root_cert_store};
use std::num::NonZeroUsize;
use std::time::{Duration, Instant};

type Error = Box<dyn std::error::Error + Send + Sync>;

/// Requests per connection and headers per request.
const SHAPES: [(u64, u64); 3] = [(4, 500), (2, 5_000), (1, 10_000)];

/// Send `requests` one after another; returns the total wait for first lines and
/// the number of headers and bytes.
async fn read(
    pool: Pool,
    group: String,
    offset: u64,
    (requests, size): (u64, u64),
) -> Result<(Duration, u64, u64), Error> {
    let mut client = pool.acquire().await?;
    let high = client.group(&group, GroupId(1), EpochId(1)).await?.high;
    let at = |article_number| ScopedArticleNumber {
        article_number,
        ..high
    };
    let mut total = (Duration::ZERO, 0, 0);
    for n in 0..requests {
        let last = high
            .article_number
            .checked_sub(offset + n * size)
            .filter(|&last| last >= size)
            .ok_or("the group is too small")?;
        let (asked, mut first) = (Instant::now(), None);
        let summary = client
            .overview_stream(at(last - size + 1), at(last), 1, |_| {
                first.get_or_insert_with(|| asked.elapsed());
                Ok(())
            })
            .await?;
        total.0 += first.unwrap_or_else(|| asked.elapsed());
        total.1 += summary.total_records;
        total.2 += summary.total_bytes;
    }
    Ok(total)
}

#[tokio::main]
async fn main() -> Result<(), Error> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [host, port, group, rest @ ..] = args.as_slice() else {
        return Err("usage: probe_overview <host> <port> <group> [connections]".into());
    };
    let connections: u64 = rest.first().map_or(Ok(1), |n| n.parse())?;
    // Fresh articles for every run, so that no cache helps the later ones.
    let mut offset = 0;
    for compress in [false, true] {
        let credentials = std::env::var("NNTP_USER")
            .ok()
            .zip(std::env::var("NNTP_PASS").ok());
        let pool = Pool::new(
            Endpoint {
                id: ProviderEndpointId(1),
                host: host.clone(),
                port: port.parse()?,
                server_name: host.clone(),
                roots: default_root_cert_store(
                    std::env::var_os("NNTP_CA").as_deref().map(AsRef::as_ref),
                )?,
                credentials,
                compress,
            },
            NonZeroUsize::new(connections as usize).ok_or("connections must be positive")?,
        )?;
        let client = pool.acquire().await?;
        if !compress {
            println!("capabilities: {:?}", client.capabilities());
        } else if !client
            .capabilities()
            .get("COMPRESS")
            .is_some_and(|methods| methods.iter().any(|m| m == "DEFLATE"))
        {
            println!("the provider does not offer COMPRESS DEFLATE");
            break;
        }
        drop(client);
        for shape in SHAPES {
            let started = Instant::now();
            let mut tasks = tokio::task::JoinSet::new();
            for _ in 0..connections {
                tasks.spawn(read(pool.clone(), group.clone(), offset, shape));
                offset += shape.0 * shape.1;
            }
            let (mut waited, mut headers, mut bytes) = (Duration::ZERO, 0, 0);
            while let Some(result) = tasks.join_next().await {
                let part = result??;
                waited += part.0;
                headers += part.1;
                bytes += part.2;
            }
            let took = started.elapsed().as_secs_f64();
            println!(
                "compress={compress} connections={connections} request={:>6}: {:>7.0} headers/s, {:>6.0} KB/s, first line after {:.2} s of {:.2} s per request",
                shape.1,
                headers as f64 / took,
                bytes as f64 / took / 1000.0,
                waited.as_secs_f64() / (connections * shape.0) as f64,
                took / shape.0 as f64,
            );
        }
    }
    Ok(())
}
