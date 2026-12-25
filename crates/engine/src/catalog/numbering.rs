//! Article numbers belong to one provider: another one lists the same posts under other numbers.
//! This keeps the numbers on record (`numbering_epochs`) tied to the provider that gave them.
use super::{SqliteCatalog, repository::persistence};
use bindiggity_contracts::{ContractError, EpochId, ProviderEndpointId};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

/// Epochs whose numbers were compared with their provider. Not part of a backup.
pub(crate) const CHECKED_KEY: &str = "crawl_numbering_checked";

fn load_checked(db: &Connection) -> Result<Vec<i64>, ContractError> {
    let saved: Option<String> = db
        .query_row(
            "SELECT effective_value_json FROM settings WHERE key=?",
            [CHECKED_KEY],
            |r| r.get(0),
        )
        .optional()
        .map_err(persistence)?;
    // An unreadable list only costs a second comparison.
    Ok(saved
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default())
}

fn change_checked(db: &Connection, epoch: EpochId, checked: bool) -> Result<(), ContractError> {
    let mut all = load_checked(db)?;
    if all.contains(&epoch.get()) == checked {
        return Ok(());
    }
    all.retain(|&id| id != epoch.get());
    if checked {
        all.push(epoch.get());
    }
    db.execute(
        "INSERT INTO settings(key,effective_value_json,updated_at_utc) VALUES(?1,?2,unixepoch())
         ON CONFLICT(key) DO UPDATE SET effective_value_json=?2,updated_at_utc=unixepoch()",
        params![
            CHECKED_KEY,
            serde_json::to_string(&all).map_err(persistence)?
        ],
    )
    .map_err(persistence)?;
    Ok(())
}

impl SqliteCatalog {
    /// The provider that an epoch belongs to, and the epoch in use now for the same newsgroup
    /// there. They differ once [`Self::replace_epoch`] has replaced the first.
    pub fn epoch_provider(
        &self,
        epoch: EpochId,
    ) -> Result<Option<(ProviderEndpointId, EpochId)>, ContractError> {
        self.with_reader(|db| {
            db.query_row(
                "SELECT e.endpoint_id,coalesce((SELECT a.epoch_id FROM numbering_epochs a
                        WHERE a.endpoint_id=e.endpoint_id AND a.group_id=e.group_id
                          AND a.status='active' ORDER BY a.epoch_seq DESC LIMIT 1),e.epoch_id)
                 FROM numbering_epochs e WHERE e.epoch_id=?",
                [epoch.get()],
                |r| Ok((ProviderEndpointId(r.get(0)?), EpochId(r.get(1)?))),
            )
            .optional()
            .map_err(persistence)
        })
    }

    pub fn numbering_is_checked(&self, epoch: EpochId) -> Result<bool, ContractError> {
        self.with_reader(|db| Ok(load_checked(db)?.contains(&epoch.get())))
    }

    /// Remember whether the numbers of an epoch are known to be its provider's.
    pub fn set_numbering_checked(
        &self,
        epoch: EpochId,
        checked: bool,
    ) -> Result<(), ContractError> {
        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        change_checked(&tx, epoch, checked)?;
        tx.commit().map_err(persistence)
    }

    /// Up to `count` stored articles spread over `low..=high`, as number and Message-ID.
    pub fn numbering_samples(
        &self,
        epoch: EpochId,
        (low, high): (u64, u64),
        count: u64,
    ) -> Result<Vec<(u64, String)>, ContractError> {
        self.with_reader(|db| {
            let mut next = db
                .prepare_cached(
                    "SELECT l.article_number,a.message_id
                     FROM article_locations l CROSS JOIN articles a ON a.article_id=l.article_id
                     WHERE l.epoch_id=?1 AND l.article_number BETWEEN ?2 AND ?3
                       AND a.message_id IS NOT NULL
                     ORDER BY l.article_number LIMIT 1",
                )
                .map_err(persistence)?;
            let bound = |edge: &str| {
                db.query_row(
                    &format!(
                        "SELECT {edge}(article_number) FROM article_locations
                         WHERE epoch_id=?1 AND article_number BETWEEN ?2 AND ?3"
                    ),
                    params![epoch.get(), low as i64, high as i64],
                    |r| r.get::<_, Option<i64>>(0),
                )
                .map_err(persistence)
            };
            let (Some(first), Some(last)) = (bound("min")?, bound("max")?) else {
                return Ok(Vec::new());
            };
            let step = ((last - first) / count.max(2) as i64).max(1);
            let mut found: Vec<(u64, String)> = Vec::new();
            for n in 0..count as i64 {
                let from = first + n * step;
                let row = next
                    .query_row(params![epoch.get(), from, last], |r| {
                        Ok((r.get::<_, i64>(0)? as u64, r.get(1)?))
                    })
                    .optional()
                    .map_err(persistence)?;
                match row {
                    Some(row) if found.last().is_none_or(|(seen, _)| *seen < row.0) => {
                        found.push(row);
                    }
                    Some(_) => {}
                    None => break,
                }
            }
            Ok(found)
        })
    }

    /// Whether every number on record lies above `high`, the newest one of the provider.
    pub fn numbers_only_above(&self, epoch: EpochId, high: u64) -> Result<bool, ContractError> {
        self.with_reader(|db| {
            db.query_row(
                "SELECT coalesce(min(range_start)>?2,0) FROM crawl_ranges WHERE epoch_id=?1",
                params![epoch.get(), high as i64],
                |r| r.get(0),
            )
            .map_err(persistence)
        })
    }

    /// Start over with the numbers of a newsgroup at one provider. Posts and files stay, and so
    /// does the record of where they were seen; only what counts as read is forgotten.
    pub fn replace_epoch(&self, epoch: EpochId) -> Result<EpochId, ContractError> {
        let mut handle = self.lock()?;
        let tx = handle
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persistence)?;
        let (endpoint, name, active): (i64, String, bool) = tx
            .query_row(
                "SELECT e.endpoint_id,g.group_name,e.status='active'
                 FROM numbering_epochs e JOIN newsgroups g USING(group_id) WHERE e.epoch_id=?",
                [epoch.get()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(persistence)?;
        if active {
            tx.execute(
                "UPDATE numbering_epochs SET status='obsolete' WHERE epoch_id=?",
                [epoch.get()],
            )
            .map_err(persistence)?;
        }
        let (_, new) = super::repository::ensure_group_epoch(&tx, endpoint, &name, None)?;
        let new = EpochId(new);
        change_checked(&tx, epoch, false)?;
        change_checked(&tx, new, true)?;
        tx.commit().map_err(persistence)?;
        Ok(new)
    }
}
