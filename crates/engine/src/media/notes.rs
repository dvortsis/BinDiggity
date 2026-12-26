//! What was learned from a file while it was on its way to the screen: that it is complete, its
//! digest, and what its header says.
//!
//! The catalog has one writer, and a crawl keeps it busy for most of the time. So nobody waits
//! for these: they are written in the background, together, in one transaction. Whatever is lost
//! when the application ends is learned again when the file is next opened.

use super::facts;
use super::probe::MediaFacts;
use crate::catalog::{CATALOG_BUSY, SqliteCatalog};
use bindiggity_contracts::{ContractError, FileId};
use std::collections::BTreeMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::Duration;
use tokio::sync::Notify;

/// More than this waits only while the catalog cannot be written.
const MAX_WAITING: usize = 10_000;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Note {
    /// Digest and size of a file that was put together and verified.
    pub verified: Option<(String, u64)>,
    pub facts: Option<MediaFacts>,
}

#[derive(Default)]
struct State {
    waiting: BTreeMap<FileId, Note>,
    /// Taken by the writer and not yet stored.
    writing: BTreeMap<FileId, Note>,
    running: bool,
}

pub(super) struct Notes {
    catalog: Weak<SqliteCatalog>,
    state: Mutex<State>,
    settled: Notify,
    stored: Condvar,
}

impl Notes {
    pub fn new(catalog: &Arc<SqliteCatalog>) -> Arc<Self> {
        Arc::new(Self {
            catalog: Arc::downgrade(catalog),
            state: Mutex::default(),
            settled: Notify::new(),
            stored: Condvar::new(),
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Call it on a Tokio runtime.
    pub fn add(self: &Arc<Self>, file_id: FileId, note: Note) {
        if note == Note::default() {
            return;
        }
        let mut state = self.state();
        if state.waiting.len() >= MAX_WAITING && !state.waiting.contains_key(&file_id) {
            state.waiting.pop_first();
        }
        let waiting = state.waiting.entry(file_id).or_default();
        waiting.verified = note.verified.or(waiting.verified.take());
        waiting.facts = note.facts.or(waiting.facts.take());
        if !std::mem::replace(&mut state.running, true) {
            let notes = Arc::clone(self);
            tokio::task::spawn_blocking(move || notes.write());
        }
    }

    /// What a header said that is not in the catalog yet.
    pub fn facts(&self, file_id: FileId) -> Option<MediaFacts> {
        let state = self.state();
        [&state.waiting, &state.writing]
            .into_iter()
            .find_map(|notes| notes.get(&file_id)?.facts.clone())
    }

    /// For files that are gone or blocked.
    pub fn files(&self) -> Vec<FileId> {
        self.state().waiting.keys().copied().collect()
    }

    pub fn forget(&self, matches: impl Fn(FileId) -> bool) {
        self.state().waiting.retain(|&id, _| !matches(id));
    }

    fn write(&self) {
        loop {
            let batch = {
                let mut state = self.state();
                state.writing = std::mem::take(&mut state.waiting);
                if state.writing.is_empty() {
                    state.running = false;
                    break;
                }
                state.writing.clone()
            };
            let result = match self.catalog.upgrade() {
                Some(catalog) => store(&catalog, &batch),
                None => Ok(()),
            };
            let mut state = self.state();
            state.writing.clear();
            self.stored.notify_all();
            let Err(err) = result else { continue };
            if matches!(&err, ContractError::Persistence(m) if m.starts_with(CATALOG_BUSY)) {
                // The next note starts the writer again.
                for (id, note) in batch {
                    state.waiting.entry(id).or_insert(note);
                }
                state.running = false;
                break;
            }
            tracing::warn!(error = %err, "unable to store what was read from opened files");
        }
        self.settled.notify_waiters();
    }

    /// Drops what is waiting, and waits for what is being stored, so that the catalog is no
    /// longer in use when this returns.
    pub fn close(&self) {
        let mut state = self.state();
        state.waiting.clear();
        let storing = |state: &mut State| !state.writing.is_empty();
        let _ = self
            .stored
            .wait_timeout_while(state, Duration::from_secs(5), storing);
    }

    /// Waits until everything noted so far is stored, or cannot be stored now.
    pub async fn settle(&self) {
        loop {
            let settled = self.settled.notified();
            tokio::pin!(settled);
            settled.as_mut().enable();
            if !self.state().running {
                return;
            }
            settled.await;
        }
    }
}

fn store(catalog: &SqliteCatalog, batch: &BTreeMap<FileId, Note>) -> Result<(), ContractError> {
    let verified: Vec<_> = batch
        .iter()
        .filter_map(|(&id, note)| {
            let (digest, size) = note.verified.as_ref()?;
            Some((id, digest.as_str(), *size))
        })
        .collect();
    catalog.record_opened_files(&verified, |tx| {
        for (&id, note) in batch {
            if let Some(found) = &note.facts {
                facts::write(tx, id, found)?;
            }
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::CatalogReadRepository;
    use crate::catalog::test_support::{seed_epoch, unique_temp_dir};
    use crate::media::facts::media_facts;

    fn seeded(name: &str) -> (Arc<SqliteCatalog>, std::path::PathBuf) {
        let dir = unique_temp_dir(name);
        let catalog = Arc::new(SqliteCatalog::open(&dir).unwrap());
        seed_epoch(&catalog);
        catalog
            .lock()
            .unwrap()
            .conn
            .execute_batch(
                "INSERT INTO files(file_id,content_type,completeness,availability,created_revision)
                 VALUES(1,'photos','unknown','unknown',1),(2,'photos','unknown','unknown',1);
                 UPDATE files SET completeness='structurally_complete',blake3_hex='first'
                 WHERE file_id=2;",
            )
            .unwrap();
        (catalog, dir)
    }

    fn digest(catalog: &SqliteCatalog, id: i64) -> Option<String> {
        catalog
            .with_reader(|db| {
                db.query_row("SELECT blake3_hex FROM files WHERE file_id=?", [id], |r| {
                    r.get(0)
                })
                .map_err(|e| ContractError::Persistence(e.to_string()))
            })
            .unwrap()
    }

    fn revision(catalog: &SqliteCatalog) -> i64 {
        catalog.current_publication_meta().unwrap().catalog_revision
    }

    #[tokio::test]
    async fn notes_wait_for_the_writer_without_holding_anyone_up_and_are_stored_together() {
        let (catalog, dir) = seeded("notes");
        let notes = Notes::new(&catalog);
        let facts = MediaFacts {
            container: "jpeg".into(),
            width: Some(640),
            ..Default::default()
        };
        let before = revision(&catalog);
        {
            let _crawl = catalog.lock().unwrap();
            for (id, digest) in [(1, "one"), (2, "other"), (3, "gone")] {
                let note = Note {
                    verified: Some((digest.into(), 5)),
                    facts: Some(facts.clone()),
                };
                notes.add(FileId(id), note);
            }
            assert_eq!(notes.facts(FileId(1)), Some(facts.clone()));
        }
        notes.settle().await;
        assert_eq!(digest(&catalog, 1).as_deref(), Some("one"));
        assert_eq!(
            digest(&catalog, 2).as_deref(),
            Some("first"),
            "a digest that was recorded is never replaced by another"
        );
        let stored = media_facts(&catalog, FileId(1)).unwrap().unwrap();
        assert_eq!(stored.facts, facts);
        assert!(media_facts(&catalog, FileId(3)).unwrap().is_none());
        assert!(revision(&catalog) - before <= 2);
        // Opening the same file again changes nothing.
        let before = revision(&catalog);
        let same = Note {
            verified: Some(("one".into(), 5)),
            facts: Some(facts),
        };
        notes.add(FileId(1), same);
        notes.settle().await;
        assert_eq!(revision(&catalog), before);
        drop((notes, catalog));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn notes_are_kept_while_the_catalog_is_compacted() {
        let (catalog, dir) = seeded("notes_busy");
        let notes = Notes::new(&catalog);
        let note = |digest: &str| Note {
            verified: Some((digest.into(), 5)),
            facts: None,
        };
        {
            let _compacting = catalog.refuse_writes();
            notes.add(FileId(1), note("one"));
            notes.settle().await;
            assert_eq!(digest(&catalog, 1), None);
        }
        notes.add(FileId(2), note("first"));
        notes.settle().await;
        assert_eq!(digest(&catalog, 1).as_deref(), Some("one"));
        drop((notes, catalog));
        let _ = std::fs::remove_dir_all(dir);
    }
}
