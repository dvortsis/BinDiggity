//! Makes sure that article numbers on record are those of the provider about to be crawled.
//!
//! Until this check, every crawl read from the first provider, whichever one it was for, and
//! recorded its numbers for the other. Providers also renumber a newsgroup now and then. In
//! both cases the ranges on record say nothing about what this provider was asked for.
use super::crawl::nntp_err;
use crate::catalog::SqliteCatalog;
use crate::nntp::Pool;
use bindiggity_contracts::{ContractError, EpochId, GroupId, ScopedArticleNumber};
use std::sync::Arc;

/// Stored posts that are compared with the provider.
const SAMPLES: u64 = 8;

async fn blocking<T: Send + 'static>(
    catalog: &Arc<SqliteCatalog>,
    work: impl FnOnce(&SqliteCatalog) -> Result<T, ContractError> + Send + 'static,
) -> Result<T, ContractError> {
    let db = catalog.clone();
    tokio::task::spawn_blocking(move || work(&db))
        .await
        .map_err(|e| ContractError::Persistence(format!("numbering check: {e}")))?
}

/// The epoch to crawl instead of `epoch`: the same one, unless its numbers are not this
/// provider's. Then it is replaced, and the newsgroup counts as unread there. Compares once.
pub async fn settle_numbering(
    catalog: &Arc<SqliteCatalog>,
    pool: &Pool,
    group_name: &str,
    group_id: GroupId,
    epoch: EpochId,
) -> Result<EpochId, ContractError> {
    if blocking(catalog, move |db| db.numbering_is_checked(epoch)).await? {
        return Ok(epoch);
    }
    let mut client = pool.acquire().await.map_err(nntp_err)?;
    let info = client
        .group(group_name, group_id, epoch)
        .await
        .map_err(nntp_err)?;
    let (low, high) = (info.low.article_number, info.high.article_number);
    if info.count == 0 || high == 0 || low > high {
        return Ok(epoch);
    }
    let samples = blocking(catalog, move |db| {
        db.numbering_samples(epoch, (low, high), SAMPLES)
    })
    .await?;
    let (mut same, mut other) = (0, 0);
    for (article_number, message_id) in &samples {
        let at = ScopedArticleNumber {
            article_number: *article_number,
            ..info.low
        };
        let reply = client.overview(at, at).await.map_err(nntp_err)?;
        // A post that is gone says nothing.
        match reply.records.first() {
            Some(row) if row.message_id == *message_id => same += 1,
            Some(_) => other += 1,
            None => {}
        }
    }
    drop(client);
    let foreign = if samples.is_empty() {
        blocking(catalog, move |db| db.numbers_only_above(epoch, high)).await?
    } else {
        other > 1 || other > same
    };
    if foreign {
        tracing::warn!(
            group = group_name,
            endpoint = pool.endpoint_id().get(),
            same,
            other,
            "article numbers on record are not this provider's; reading the newsgroup afresh"
        );
        return blocking(catalog, move |db| db.replace_epoch(epoch)).await;
    }
    if samples.is_empty() || same > 0 {
        blocking(catalog, move |db| db.set_numbering_checked(epoch, true)).await?;
    }
    Ok(epoch)
}
