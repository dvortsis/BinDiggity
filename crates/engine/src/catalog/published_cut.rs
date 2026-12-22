//! Publish a RocksDB sequence and a SQLite WAL read point as one cut.
use super::{
    hybrid_coordinator::{HybridCoordinator, publication},
    repository::persistence,
};
use bindiggity_cold_store::{ColdStore, cf::Family};
use bindiggity_contracts::ContractError;
use rusqlite::Transaction;
use std::sync::{Arc, RwLockReadGuard};

type Result<T> = std::result::Result<T, ContractError>;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PublishedCutMeta {
    pub catalog_uuid: String,
    pub last_applied_batch_id: u64,
    pub catalog_revision: i64,
    pub policy_generation: i64,
}

type ColdEntry = (Box<[u8]>, Box<[u8]>);
pub type PrefixRows<'a> = Box<dyn Iterator<Item = Result<ColdEntry>> + 'a>;

/// Scoped access to the RocksDB snapshot. The cold-store crate owns the
/// concrete RocksDB dependency. No operation falls back to the live DB.
pub trait ColdSnapshot: Send + Sync {
    fn get_cf(&self, family: Family, key: &[u8]) -> Result<Option<Vec<u8>>> {
        self.get_bounded(family, key, u64::MAX)
    }
    fn get_bounded(&self, family: Family, key: &[u8], max_bytes: u64) -> Result<Option<Vec<u8>>>;
    fn prefix(&self, family: Family, prefix: &[u8]) -> PrefixRows<'_>;
}

type Get<S> = fn(&S, &ColdStore, Family, &[u8], u64) -> Result<Option<Vec<u8>>>;
type Prefix<S> = for<'a> fn(&'a S, &'a ColdStore, Family, &[u8]) -> PrefixRows<'a>;

struct OwnedSnapshot<S> {
    // Drop order is part of the safety invariant in pin_snapshot.
    snapshot: S,
    owner: Arc<ColdStore>,
    get: Get<S>,
    prefix: Prefix<S>,
}

impl<S: Send + Sync> ColdSnapshot for OwnedSnapshot<S> {
    fn get_bounded(&self, family: Family, key: &[u8], max_bytes: u64) -> Result<Option<Vec<u8>>> {
        (self.get)(&self.snapshot, &self.owner, family, key, max_bytes)
    }
    fn prefix(&self, family: Family, prefix: &[u8]) -> PrefixRows<'_> {
        (self.prefix)(&self.snapshot, &self.owner, family, prefix)
    }
}

pub(super) fn pin_snapshot(owner: Arc<ColdStore>) -> Arc<dyn ColdSnapshot> {
    // SAFETY: the Arc allocation has a stable address. OwnedSnapshot keeps a
    // strong owner until *after* dropping the RocksDB snapshot. The concrete
    // snapshot never escapes: the erased methods return owned bytes or an
    // iterator borrowing the wrapper. No mutable access to the DB is exposed.
    let store = unsafe { &*Arc::as_ptr(&owner) };
    Arc::new(OwnedSnapshot {
        snapshot: store.snapshot(),
        owner,
        get: |snapshot, store, family, key, remaining| {
            snapshot
                .get_pinned_cf(&store.cf_handle(family), key)
                .map_err(persistence)?
                .map(|value| {
                    if value.len() as u64 > remaining {
                        Err(ContractError::InvalidQuery(
                            "scan byte limit reached".into(),
                        ))
                    } else {
                        Ok(value.to_vec())
                    }
                })
                .transpose()
        },
        prefix: |snapshot, store, family, prefix| {
            let mut iter = snapshot.raw_iterator_cf(&store.cf_handle(family));
            let prefix = prefix.to_vec();
            iter.seek(&prefix);
            let mut finished = false;
            Box::new(std::iter::from_fn(move || {
                if finished {
                    return None;
                }
                let Some((key, value)) = iter.item() else {
                    finished = true;
                    return iter.status().err().map(|e| Err(persistence(e)));
                };
                if !key.starts_with(&prefix) {
                    finished = true;
                    return None;
                }
                let row = (Box::from(key), Box::from(value));
                iter.next();
                Some(Ok(row))
            }))
        },
    })
}

/// Both members are copied under the same publication latch.
pub struct PublishedCut {
    pub meta: PublishedCutMeta,
    snapshot: Arc<dyn ColdSnapshot>,
}

pub struct PairedReadView<'a> {
    pub cut: PublishedCutMeta,
    pub sqlite_tx: &'a Transaction<'a>,
    pub cold_snapshot: &'a dyn ColdSnapshot,
}

impl HybridCoordinator {
    fn read_latch(&self) -> Result<RwLockReadGuard<'_, PublishedCutMeta>> {
        self.pub_latch
            .read()
            .map_err(|_| persistence("publication latch poisoned"))
    }

    pub fn with_paired_cut<T>(
        &self,
        f: impl FnOnce(&PairedReadView<'_>) -> Result<T>,
    ) -> Result<T> {
        self.pair_with_hook(|_| Ok(()), f)
    }

    fn pair_with_hook<T>(
        &self,
        mut captured: impl FnMut(usize) -> Result<()>,
        f: impl FnOnce(&PairedReadView<'_>) -> Result<T>,
    ) -> Result<T> {
        let reader = self.catalog.checkout_reader()?;
        for attempt in 0..=3 {
            let fallback = attempt == 3;
            let latch = self.read_latch()?;
            let cut = PublishedCut {
                meta: latch.clone(),
                snapshot: self
                    .published_snapshot
                    .lock()
                    .map_err(|_| persistence("published snapshot poisoned"))?
                    .clone(),
            };
            // On fallback hold the latch through the first SELECT, which pins
            // the deferred transaction's WAL read point. No writer/pool wait.
            let held = fallback.then_some(latch);
            if !fallback {
                captured(attempt)?;
            }
            let tx = reader.unchecked_transaction().map_err(persistence)?;
            if publication(&tx)?.as_ref() != Some(&cut.meta) {
                tx.rollback().map_err(persistence)?;
                if fallback {
                    return Err(ContractError::StaleRevision);
                }
                continue;
            }
            drop(held);
            return f(&PairedReadView {
                cut: cut.meta,
                sqlite_tx: &tx,
                cold_snapshot: cut.snapshot.as_ref(),
            });
        }
        unreachable!("the latched attempt always returns")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::hybrid_coordinator::{
        ColdMutation, CrawlSubrange, StagedBatchPayload, tests::Fixture,
    };
    use bindiggity_cold_store::{
        cf::{CATALOG_UUID, LAST_APPLIED_BATCH_ID},
        codec::Codec,
    };
    use std::{sync::mpsc::sync_channel, thread};

    #[test]
    fn concurrent_range_commits_retry_then_pin_both_stores_in_fallback() {
        let fixture = Fixture::new();
        let c = fixture.open().unwrap();
        crate::catalog::test_support::seed_epoch(&c.catalog);
        let (advance, requests) = sync_channel(0);
        let (done, reply) = sync_channel(0);
        thread::scope(|scope| {
            let c = &c;
            scope.spawn(move || {
                for batch_id in 1..=4 {
                    requests.recv().unwrap();
                    let regular = batch_id % 2 == 0;
                    let payload = StagedBatchPayload {
                        catalog_uuid: c.published().unwrap().catalog_uuid,
                        batch_id,
                        bump_catalog_revision: regular,
                        bump_policy_generation: batch_id == 4,
                        crawl_ranges: vec![CrawlSubrange {
                            epoch_id: 1,
                            start: 1,
                            end: 1,
                            state: "processed".into(),
                        }],
                        ..Default::default()
                    };
                    let changes = if regular {
                        vec![ColdMutation {
                            family: Family::Mid,
                            key: b"<latest>".to_vec(),
                            value: Some(batch_id.encode()),
                        }]
                    } else {
                        vec![]
                    };
                    c.commit_batch(payload, changes).unwrap();
                    done.send(()).unwrap();
                }
            });
            let advance_writer = || {
                advance.send(()).unwrap();
                reply.recv().unwrap();
            };
            let mut retries = 0;
            c.pair_with_hook(
                |attempt| {
                    assert_eq!(attempt, retries);
                    retries += 1;
                    advance_writer();
                    Ok(())
                },
                |view| {
                    // A fourth commit completes during the callback, including
                    // updating the very key this read is about to inspect.
                    advance_writer();
                    assert_eq!(view.cut.last_applied_batch_id, 3);
                    assert_eq!(view.cut.catalog_revision, 2);
                    assert_eq!(view.cut.policy_generation, 1);
                    assert_eq!(publication(view.sqlite_tx)?.unwrap(), view.cut);
                    let get =
                        |family, key| view.cold_snapshot.get_cf(family, key).unwrap().unwrap();
                    assert_eq!(get(Family::Default, LAST_APPLIED_BATCH_ID), 3u64.encode());
                    assert_eq!(
                        get(Family::Default, CATALOG_UUID),
                        uuid::Uuid::parse_str(&view.cut.catalog_uuid)
                            .unwrap()
                            .as_bytes()
                    );
                    assert_eq!(get(Family::Mid, b"<latest>"), 2u64.encode());
                    Ok(())
                },
            )
            .unwrap();
            assert_eq!(retries, 3);
        });
    }

    #[test]
    fn staged_cold_writes_are_invisible_even_when_step_b_fails() {
        let fixture = Fixture::new();
        let c = fixture.open().unwrap();
        let old = c.published().unwrap();
        let check = || {
            c.with_paired_cut(|view| {
                assert_eq!(view.cut, old);
                assert_eq!(view.cold_snapshot.get_cf(Family::Mid, b"<pending>")?, None);
                Ok(())
            })
            .unwrap()
        };
        let payload = StagedBatchPayload {
            catalog_uuid: old.catalog_uuid.clone(),
            batch_id: 1,
            ..Default::default()
        };
        let change = ColdMutation {
            family: Family::Mid,
            key: b"<pending>".to_vec(),
            value: Some(3u64.encode()),
        };
        assert!(
            c.commit_batch_with_hook(payload, vec![change], || {
                check();
                Err(std::io::ErrorKind::StorageFull.into())
            })
            .is_err()
        );
        check();
        c.replay_pending_local().unwrap();
        c.with_paired_cut(|v| {
            assert_eq!(
                v.cold_snapshot.get_cf(Family::Mid, b"<pending>")?,
                Some(3u64.encode())
            );
            Ok(())
        })
        .unwrap();
    }
}
