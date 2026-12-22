//! What limits header crawling at a real provider: waiting for the first line,
//! the size of requests, compression or the number of connections. Stores nothing.
//!
//! `cargo run --release -p bindiggity-engine --example probe_overview -- <data folder> <provider id> <group> [connections]`
//!
//! Signs in to a provider saved in BinDiggity, with its saved login and only at
//! the address it was saved for. The login is never printed or written, and the
//! catalog is not opened. BinDiggity must be closed, because the data folder
//! belongs to one program at a time.
//!
//! Reads about 22,000 headers (some 6 MB) per connection, and the same again if
//! the provider offers compression. Pipelining can save at most the "first line"
//! share of a request. With XZVER the first line includes the whole transfer.

use bindiggity_contracts::{EpochId, GroupId, ProviderEndpointId, ScopedArticleNumber};
use bindiggity_engine::nntp::{Endpoint, Pool, default_root_cert_store};
use bindiggity_engine::storage::{PrivateRootManager, load_credentials};
use std::num::NonZeroUsize;
use std::path::Path;
use std::time::{Duration, Instant};

type Error = Box<dyn std::error::Error + Send + Sync>;

/// Whatever the account allows, a probe does not need more.
const MAX_CONNECTIONS: usize = 4;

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
    let [folder, provider, group, rest @ ..] = args.as_slice() else {
        return Err(
            "usage: probe_overview <data folder> <provider id> <group> [connections]".into(),
        );
    };
    let limit = rest
        .first()
        .map_or(Ok(1), |n| n.parse())
        .ok()
        .and_then(NonZeroUsize::new)
        .filter(|n| n.get() <= MAX_CONNECTIONS)
        .ok_or("connections must be 1 to 4")?;
    let connections = limit.get() as u64;
    let folder = Path::new(folder);
    // Opening a folder that is not there would create it.
    if !folder.join(PrivateRootManager::MARKER).is_file() {
        return Err("this is not a BinDiggity data folder".into());
    }
    let root = PrivateRootManager::open(folder)?;
    let id = ProviderEndpointId::new(provider.parse()?).ok_or("invalid provider id")?;
    let mut saved = load_credentials(&root, None)?;
    if saved.credentials_locked {
        return Err("the saved logins cannot be unlocked by this user".into());
    }
    let login = saved
        .entries
        .remove(&id)
        .ok_or("no login is saved for this provider")?;
    // Fresh articles for every run, so that no cache helps the later ones.
    let mut offset = 0;
    for compress in [false, true] {
        let pool = Pool::new_with_tls_mode(
            Endpoint {
                id: ProviderEndpointId(1),
                host: login.host.trim().to_owned(),
                port: login.port,
                server_name: login.host.trim().to_owned(),
                roots: default_root_cert_store(
                    std::env::var_os("BINDIGGITY_CA_CERT_FILE")
                        .as_deref()
                        .map(Path::new),
                )?,
                credentials: Some((login.username.clone(), login.password.clone())),
                compress,
            },
            limit,
            login.tls_mode == "starttls",
        )?;
        let client = pool.acquire().await?;
        if !compress {
            println!("capabilities: {:?}", client.capabilities());
        } else if !["COMPRESS", "XZVER"]
            .iter()
            .any(|name| client.capabilities().contains_key(*name))
        {
            println!("the provider offers no compression that BinDiggity knows");
            break;
        }
        drop(client);
        for shape in SHAPES {
            let (replies, received) = (pool.compressed_overviews(), pool.load().bytes_received);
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
                "compress={compress} connections={connections} request={:>6}: {:>7.0} headers/s, {:>6.0} KB/s of headers, {:>5.0} KB/s received, {} of {} replies by XZVER, first line after {:.2} s of {:.2} s per request",
                shape.1,
                headers as f64 / took,
                bytes as f64 / took / 1000.0,
                (pool.load().bytes_received - received) as f64 / took / 1000.0,
                pool.compressed_overviews() - replies,
                connections * shape.0,
                waited.as_secs_f64() / (connections * shape.0) as f64,
                took / shape.0 as f64,
            );
        }
    }
    Ok(())
}
