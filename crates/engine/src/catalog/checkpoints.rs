//! Copies the write-ahead log back into the database without keeping any write waiting.
//!
//! Left to itself, SQLite does that inside a commit. The log can only be copied as far as the
//! oldest open read allows, so during a long read it grows, and the first commit after that
//! copies everything at once: minutes on a slow drive, during which nobody can write. Here it
//! happens on a thread and a connection of its own. Commits only say how long the log is.
use super::{
    containment::{CatalogRuntimeConfig, open_contained_checkpoint_connection},
    repository::{checkpoint_passive, persistence},
};
use bindiggity_contracts::ContractError;
use rusqlite::{Connection, InterruptHandle};
use std::{
    path::PathBuf,
    sync::{Arc, Condvar, Mutex, MutexGuard},
    time::{Duration, Instant},
};

/// From this many times `checkpoint_bytes` on, long writes let the copying catch up. SQLite
/// begins the log anew only when a write finds all of it copied.
const LARGE: i64 = 4;
/// How long to wait for a reader that still needs the rest of the log.
const RETRY: Duration = Duration::from_secs(2);

/// Everything is in pages of the log.
#[derive(Default)]
struct State {
    log: i64,
    copied: i64,
    running: bool,
    /// A pass goes on, or begins at once. Not while a reader holds the log.
    copying: bool,
    closed: bool,
    interrupt: Option<InterruptHandle>,
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    dir: PathBuf,
    config: CatalogRuntimeConfig,
    /// Copying after every commit would write the same index pages again and again.
    worth_copying: i64,
    large: i64,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn is_due(&self, state: &State) -> bool {
        let rest = state.log - state.copied;
        !state.closed && (rest >= self.worth_copying || (state.log >= self.large && rest > 0))
    }

    /// A commit has left this many pages in the log.
    fn committed(self: &Arc<Self>, pages: i64) {
        let mut state = self.lock();
        if pages < state.log {
            state.copied = 0;
        }
        state.log = pages;
        if state.running || !self.is_due(&state) {
            return;
        }
        let shared = Arc::clone(self);
        let spawned = std::thread::Builder::new()
            .name("catalog-checkpoint".into())
            .spawn(move || shared.run());
        match spawned {
            Ok(_) => (state.running, state.copying) = (true, true),
            Err(err) => tracing::warn!(%err, "unable to copy the catalog's log"),
        }
    }

    fn run(&self) {
        struct Ended<'a>(&'a Shared);
        impl Drop for Ended<'_> {
            fn drop(&mut self) {
                let mut state = self.0.lock();
                (state.running, state.copying) = (false, false);
                state.interrupt = None;
                self.0.changed.notify_all();
            }
        }
        // Dropped last, so nobody takes the thread for ended while it has the catalog open.
        let ended = Ended(self);
        loop {
            let db = open_contained_checkpoint_connection(&self.dir, &self.config);
            let result = db.and_then(|db| self.copy(&db));
            let mut state = self.lock();
            if let Err(err) = result {
                if !state.closed {
                    tracing::warn!(%err, "unable to copy the catalog's log");
                }
                drop(state);
                return;
            }
            // A commit since then has seen this thread as running and started no other one.
            if !self.is_due(&state) {
                (state.running, state.copying) = (false, false);
                state.interrupt = None;
                self.changed.notify_all();
                // From here on another thread may run.
                std::mem::forget(ended);
                return;
            }
        }
    }

    fn copy(&self, db: &Connection) -> Result<(), ContractError> {
        self.lock().interrupt = Some(db.get_interrupt_handle());
        loop {
            let mut state = self.lock();
            if !self.is_due(&state) {
                state.copying = false;
                return Ok(());
            }
            state.copying = true;
            let before = state.copied;
            drop(state);
            let pass = checkpoint_passive(db)?;
            let mut state = self.lock();
            // Otherwise a commit has begun the log anew, or is about to say how long it is now.
            let same_log = pass.wal_frames <= state.log;
            if same_log {
                state.copied = pass.checkpointed_frames;
            }
            if pass.busy || (same_log && state.copied == before && self.is_due(&state)) {
                // Long writes don't wait for a reader. The log grows until that has ended.
                state.copying = false;
                self.changed.notify_all();
                let woken = self
                    .changed
                    .wait_timeout_while(state, RETRY, |state| !state.closed);
                drop(woken);
            }
        }
    }
}

pub(super) struct Checkpoints(Arc<Shared>);

/// Keeps the thread from opening the catalog for as long as it lives.
pub(super) struct Closed<'a>(&'a Shared);

impl Drop for Closed<'_> {
    fn drop(&mut self) {
        self.0.lock().closed = false;
    }
}

impl Checkpoints {
    pub fn new(dir: PathBuf, config: CatalogRuntimeConfig) -> Self {
        let worth_copying = i64::from(config.checkpoint_bytes / config.page_size).max(1);
        Self(Arc::new(Shared {
            state: Mutex::default(),
            changed: Condvar::new(),
            dir,
            worth_copying,
            large: worth_copying * LARGE,
            config,
        }))
    }

    /// From now on, commits of this connection no longer copy the log themselves.
    pub fn take_over(&self, writer: &mut Connection) -> Result<(), ContractError> {
        let shared = Arc::clone(&self.0);
        {
            let mut state = shared.lock();
            (state.log, state.copied) = (0, 0);
        }
        writer
            .wal_hook(Some(move |_: &mut rusqlite::hooks::Wal, pages| {
                shared.committed(i64::from(pages));
                Ok(())
            }))
            .map_err(persistence)
    }

    /// Before a long write: waits while a large log is being copied, so that the log stops
    /// growing. Returns at once when an open read holds it up.
    pub fn catch_up(&self, wait: Duration) {
        let until = Instant::now() + wait;
        let mut state = self.0.lock();
        while state.copying && state.log >= self.0.large {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            let woken = self.0.changed.wait_timeout(state, left);
            state = woken.unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    /// Ends a pass that goes on, and returns once the thread no longer has the catalog open.
    pub fn close(&self) -> Closed<'_> {
        self.stop();
        Closed(&self.0)
    }

    fn stop(&self) {
        let mut state = self.0.lock();
        state.closed = true;
        while state.running {
            if let Some(interrupt) = &state.interrupt {
                interrupt.interrupt();
            }
            self.0.changed.notify_all();
            let woken = (self.0.changed).wait_timeout(state, Duration::from_millis(20));
            state = woken.unwrap_or_else(|e| e.into_inner()).0;
        }
    }
}

impl Drop for Checkpoints {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::super::{SqliteCatalog, browse_tests::sql, test_support::unique_temp_dir};
    use super::*;

    const CHECKPOINT_BYTES: u32 = 1 << 20;

    fn open(label: &str) -> (PathBuf, SqliteCatalog) {
        let dir = unique_temp_dir(label);
        let config = CatalogRuntimeConfig {
            checkpoint_bytes: CHECKPOINT_BYTES,
            ..Default::default()
        };
        let cat = SqliteCatalog::open_with_config(&dir, config).unwrap();
        sql(
            &cat,
            "CREATE TABLE filler(n INTEGER PRIMARY KEY, bytes BLOB)",
        );
        (dir, cat)
    }

    /// Commits this much.
    fn write(cat: &SqliteCatalog, bytes: u32) {
        sql(
            cat,
            &format!("INSERT INTO filler(bytes) VALUES(randomblob({bytes}))"),
        );
    }

    /// Length of the log and what is copied of it, in pages.
    fn log(cat: &SqliteCatalog) -> (i64, i64) {
        let db = &cat.lock().unwrap().conn;
        db.query_row("PRAGMA wal_checkpoint(NOOP)", [], |r| {
            Ok((r.get(1)?, r.get(2)?))
        })
        .unwrap()
    }

    fn within_10_s(what: &str, mut done: impl FnMut() -> bool) {
        let started = Instant::now();
        while !done() {
            assert!(started.elapsed() < Duration::from_secs(10), "{what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn no_commit_copies_the_log_that_grew_during_a_long_read() {
        let (dir, cat) = open("checkpoint_thread");
        let reader = cat.open_dedicated_read_connection().unwrap();
        reader
            .execute_batch("BEGIN; SELECT count(*) FROM filler")
            .unwrap();
        for _ in 0..12 {
            write(&cat, CHECKPOINT_BYTES);
        }
        let (long, copied) = log(&cat);
        assert!(long > 12 * 256 && copied < 256, "{long} {copied}");
        reader.execute_batch("COMMIT").unwrap();
        {
            let _no_thread = cat.checkpoints.close();
            write(&cat, 1);
            assert!(log(&cat).1 < 256, "the commit copied it: {:?}", log(&cat));
        }
        write(&cat, 1);
        within_10_s("the thread copies the log", || {
            let (long, copied) = log(&cat);
            long == copied
        });
        write(&cat, 1);
        assert!(log(&cat).0 < 256, "the log began anew: {:?}", log(&cat));
        drop(reader);
        drop(cat);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn long_writes_wait_for_the_copying_but_not_for_a_reader() {
        let (dir, cat) = open("checkpoint_wait");
        let reader = cat.open_dedicated_read_connection().unwrap();
        reader
            .execute_batch("BEGIN; SELECT count(*) FROM filler")
            .unwrap();
        for _ in 0..8 {
            write(&cat, CHECKPOINT_BYTES);
        }
        let started = Instant::now();
        cat.let_checkpoint_catch_up();
        assert!(started.elapsed() < Duration::from_secs(5));
        reader.execute_batch("COMMIT").unwrap();
        // With one more commit in between, the thread goes on at once or after a pause.
        within_10_s("the log is copied", || {
            cat.let_checkpoint_catch_up();
            let (long, copied) = log(&cat);
            long == copied
        });
        drop(reader);
        drop(cat);
        assert!(!dir.join("catalog.db-wal").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
