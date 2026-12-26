//! Finds the article that carries a Message-ID.
//!
//! The index is derived from the `articles` table and brought up to date at the
//! start of each writing transaction, so other code can insert articles without
//! knowing about it, and a crash or a restored catalog only costs reading rows
//! again. Everything here runs under the catalog's writer lock.
use super::repository::persistence;
use bindiggity_cold_store::{ColdStoreError, MessageIndex};
use bindiggity_contracts::ContractError;
use rusqlite::{Connection, OptionalExtension};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
};

const DIR: &str = "message-index";
const CATCH_UP_ROWS: usize = 50_000;

struct Open {
    index: MessageIndex,
    token: String,
    /// Every committed article up to this ID is in the index.
    through: i64,
}

impl Open {
    fn state(token: &str, through: i64) -> Vec<u8> {
        format!("{token}:{through}").into_bytes()
    }
}

pub(crate) struct Messages {
    dir: PathBuf,
    open: Mutex<Option<Open>>,
    /// The files of the index are damaged, so it is made anew before it is used again.
    damaged: AtomicBool,
}

impl Messages {
    pub fn new(catalog_dir: &Path) -> Self {
        Self {
            dir: catalog_dir.join(DIR),
            open: Mutex::new(None),
            damaged: AtomicBool::new(false),
        }
    }

    pub fn disk_bytes(&self) -> u64 {
        crate::storage::lifecycle::tree_bytes(&self.dir)
    }

    fn lock(&self) -> MutexGuard<'_, Option<Open>> {
        self.open.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn failed(&self, err: ColdStoreError) -> ContractError {
        if err.is_corruption() {
            tracing::warn!(error = %err, "the message index is damaged and will be made anew");
            self.damaged.store(true, Ordering::Release);
        }
        persistence(err)
    }

    /// Open the index if needed and add what was committed since the last call.
    /// Call this in a writing transaction before it inserts any article.
    pub fn begin(&self, tx: &Connection) -> Result<(), ContractError> {
        let mut guard = self.lock();
        let last: i64 = tx
            .query_row(
                "SELECT seq FROM sqlite_sequence WHERE name='articles'",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(persistence)?
            .unwrap_or(0);
        // Fewer articles than indexed means that an older catalog was restored.
        if self.damaged.load(Ordering::Acquire)
            || guard.as_ref().is_none_or(|open| open.through > last)
        {
            *guard = None;
            *guard = Some(self.open(tx, last)?);
        }
        let Some(open) = guard.as_mut() else {
            return Err(persistence("message index is not open"));
        };
        let mut rows = tx
            .prepare_cached(
                "SELECT article_id,message_id FROM articles
                 WHERE article_id>? ORDER BY article_id LIMIT ?",
            )
            .map_err(persistence)?;
        while open.through < last {
            let batch: Vec<(i64, Option<String>)> = rows
                .query_map([open.through, CATCH_UP_ROWS as i64], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .and_then(Iterator::collect)
                .map_err(persistence)?;
            let through = match batch.last() {
                Some((id, _)) if batch.len() == CATCH_UP_ROWS => *id,
                _ => last,
            };
            open.index
                .add(
                    batch
                        .iter()
                        .filter_map(|(id, message)| Some((message.as_deref()?, *id))),
                    Some(&Open::state(&open.token, through)),
                )
                .map_err(|err| self.failed(err))?;
            open.through = through;
        }
        Ok(())
    }

    fn open(&self, tx: &Connection, last: i64) -> Result<Open, ContractError> {
        let token: String = tx
            .query_row("SELECT token FROM message_index_owner", [], |r| r.get(0))
            .map_err(persistence)?;
        // The index can always be rebuilt, so one that does not open or belongs to
        // another state of the catalog is replaced. One that is in use is not.
        let usable = !self.damaged.load(Ordering::Acquire);
        if usable && let Ok(index) = MessageIndex::open(&self.dir) {
            let state = match index.state() {
                Err(err) if err.is_corruption() => Some(Vec::new()),
                state => state.map_err(persistence)?,
            };
            let through = match state.as_deref().map(std::str::from_utf8) {
                None => Some(0),
                Some(Ok(state)) => state
                    .split_once(':')
                    .filter(|(owner, _)| *owner == token)
                    .and_then(|(_, through)| through.parse().ok())
                    .filter(|&through| through <= last),
                Some(Err(_)) => None,
            };
            if let Some(through) = through {
                return Ok(Open {
                    index,
                    token,
                    through,
                });
            }
        }
        if self.dir.exists() {
            bindiggity_cold_store::verify_no_reparse_tree(&self.dir).map_err(persistence)?;
            MessageIndex::destroy(&self.dir).map_err(persistence)?;
        }
        let index = MessageIndex::open(&self.dir).map_err(persistence)?;
        self.damaged.store(false, Ordering::Release);
        Ok(Open {
            index,
            token,
            through: 0,
        })
    }

    /// The stored article of each Message-ID that has one. `begin` comes first.
    pub fn find<'a>(
        &self,
        tx: &Connection,
        message_ids: &[&'a str],
    ) -> Result<HashMap<&'a str, i64>, ContractError> {
        let candidates = || match self.lock().as_ref() {
            Some(open) => open
                .index
                .candidates(message_ids)
                .map_err(|err| self.failed(err)),
            None => Err(persistence("message index is not open")),
        };
        let candidates = match candidates() {
            Err(_) if self.damaged.load(Ordering::Acquire) => {
                self.begin(tx)?;
                candidates()?
            }
            found => found?,
        };
        let mut verify = tx
            .prepare_cached("SELECT 1 FROM articles WHERE article_id=? AND message_id=?")
            .map_err(persistence)?;
        let mut found = HashMap::new();
        for (&message, article) in message_ids.iter().zip(candidates) {
            if let Some(article) = article
                && verify
                    .exists(rusqlite::params![article, message])
                    .map_err(persistence)?
            {
                found.insert(message, article);
            }
        }
        Ok(found)
    }

    /// Make an article findable inside the transaction that inserted it. If that
    /// is rolled back, the entry fails verification or is replaced.
    pub fn inserted(&self, message_id: &str, article: i64) -> Result<(), ContractError> {
        match self.lock().as_ref() {
            Some(open) => open
                .index
                .add([(message_id, article)], None)
                .map_err(|err| self.failed(err)),
            None => Err(persistence("message index is not open")),
        }
    }
}
