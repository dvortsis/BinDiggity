//! Thumbnails kept on disk, so that a page seen before opens without fetching anything.
//!
//! `cache/thumbs/<2 hex digits>/<file id>-<edge>-<evidence>-v<recipe>.<jpg|png>`. The folder is
//! disposable: there is no catalog row for it, and an index in memory is built from the file
//! names on first use. Whether a file may be shown is decided by the caller on every request.

use crate::storage::lifecycle::disk_is_low;
use crate::storage::{Directory, OpenMode, PrivateRootManager};
use bindiggity_contracts::{ContractError, FileId};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::sync::{
    Arc, Mutex, MutexGuard,
    atomic::{AtomicU64, Ordering},
};
use std::time::{Duration, Instant, SystemTime};

const FOLDER: &str = "thumbs";
/// Raise this when the worker makes different pictures. Older ones are then removed.
const RECIPE: u32 = 1;
/// The worker refuses to make anything larger.
const MAX_BYTES: u64 = 2 * 1024 * 1024;
const MAX_UNUSED: Duration = Duration::from_secs(30 * 24 * 3600);
/// How exact the time of last use on disk is. A write for each view would be waste.
const TOUCH_AFTER: Duration = Duration::from_secs(24 * 3600);

/// The type of a picture made by the worker, from its first bytes.
pub fn thumbnail_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else {
        None
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
struct Key {
    file_id: i64,
    edge: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Entry {
    /// Which articles the picture was made from.
    evidence: u64,
    png: bool,
    bytes: u64,
    /// Position in [`Index::order`].
    turn: u64,
    /// Time of last use as written to disk.
    used: SystemTime,
}

fn shard(key: Key) -> String {
    format!("{:02x}", key.file_id & 0xff)
}

fn leaf(key: Key, entry: &Entry) -> String {
    let extension = if entry.png { "png" } else { "jpg" };
    format!(
        "{}-{}-{:016x}-v{RECIPE}.{extension}",
        key.file_id, key.edge, entry.evidence
    )
}

/// Key, evidence and whether it is a PNG. `None` for anything this version did not write.
fn parse(name: &str) -> Option<(Key, u64, bool)> {
    let (stem, extension) = name.split_once('.')?;
    let mut parts = stem.split('-');
    let key = Key {
        file_id: parts.next()?.parse().ok().filter(|id| *id > 0)?,
        edge: parts.next()?.parse().ok()?,
    };
    let evidence = u64::from_str_radix(parts.next()?, 16).ok()?;
    let recipe = parts.next()?.strip_prefix('v')?.parse().ok();
    let png = match extension {
        "jpg" => false,
        "png" => true,
        _ => return None,
    };
    (recipe == Some(RECIPE) && parts.next().is_none()).then_some((key, evidence, png))
}

#[derive(Default)]
struct Index {
    entries: BTreeMap<Key, Entry>,
    /// A revoked entry remains inaccessible until unlink succeeds.
    retries: BTreeMap<Key, (Instant, Duration)>,
    /// Longest unused first.
    order: BTreeMap<u64, Key>,
    next_turn: u64,
    bytes: u64,
}

impl Index {
    fn insert(&mut self, key: Key, mut entry: Entry) {
        self.forget(key);
        entry.turn = self.next_turn;
        self.next_turn += 1;
        self.bytes += entry.bytes;
        self.order.insert(entry.turn, key);
        self.entries.insert(key, entry);
    }

    fn forget(&mut self, key: Key) {
        self.retries.remove(&key);
        if let Some(old) = self.entries.remove(&key) {
            self.order.remove(&old.turn);
            self.bytes -= old.bytes;
        }
    }

    fn of_file(&self, file_id: FileId) -> impl Iterator<Item = Key> + '_ {
        let edge = |edge| Key {
            file_id: file_id.get(),
            edge,
        };
        self.entries
            .range(edge(0)..=edge(u32::MAX))
            .map(|(k, _)| *k)
    }
}

pub(crate) struct ThumbStore {
    root: Arc<PrivateRootManager>,
    budget: u64,
    /// `None` until first use. Held during every change of a published file.
    index: Mutex<Option<Index>>,
    staged: AtomicU64,
}

impl ThumbStore {
    pub fn new(root: Arc<PrivateRootManager>, budget: u64) -> Self {
        Self {
            root,
            budget,
            index: Mutex::default(),
            staged: AtomicU64::new(0),
        }
    }

    pub fn budget(&self) -> u64 {
        self.budget
    }

    /// Number of pictures and their total size.
    pub fn usage(&self) -> (usize, u64) {
        self.with_index(|index| (index.entries.len(), index.bytes))
    }

    pub fn get(&self, file_id: FileId, edge: u32, evidence: u64) -> Option<Vec<u8>> {
        let key = Key {
            file_id: file_id.get(),
            edge,
        };
        self.with_index(|index| {
            if index.retries.contains_key(&key) {
                return None;
            }
            let mut entry = *index.entries.get(&key)?;
            let bytes = (entry.evidence == evidence)
                .then(|| self.read(key, &entry))
                .flatten();
            let Some(bytes) = bytes else {
                self.delete(index, &[key]);
                return None;
            };
            let now = SystemTime::now();
            if now.duration_since(entry.used).unwrap_or_default() > TOUCH_AFTER {
                entry.used = now;
                if let Err(err) = self.touch(key, &entry) {
                    tracing::debug!(error = %err, "unable to note the use of a thumbnail");
                }
            }
            index.insert(key, entry);
            Some(bytes)
        })
    }

    /// Keeps a picture. A failure only means that it is made again next time.
    pub fn put(&self, file_id: FileId, edge: u32, evidence: u64, bytes: &[u8]) {
        let key = Key {
            file_id: file_id.get(),
            edge,
        };
        let size = bytes.len() as u64;
        let Some(kind) = thumbnail_type(bytes) else {
            return;
        };
        if size > MAX_BYTES.min(self.budget) || disk_is_low(self.root.cache_path()) {
            return;
        }
        let entry = Entry {
            evidence,
            png: kind == "image/png",
            bytes: size,
            turn: 0,
            used: SystemTime::now(),
        };
        if let Err(err) = self.publish(key, entry, bytes) {
            tracing::warn!(error = %err, "unable to keep a thumbnail on disk");
        }
    }

    pub fn revoke_files(&self, file_ids: impl IntoIterator<Item = FileId>) {
        let mut file_ids = file_ids.into_iter().peekable();
        if file_ids.peek().is_none() {
            return;
        }
        self.with_index(|index| {
            let keys: BTreeSet<_> = file_ids
                .flat_map(|id| index.of_file(id))
                .filter(|key| !index.retries.contains_key(key))
                .collect();
            self.revoke(index, &keys.into_iter().collect::<Vec<_>>());
        });
    }

    fn revoke(&self, index: &mut Index, keys: &[Key]) {
        self.delete(index, keys);
        for key in keys {
            if index.entries.contains_key(key) {
                let delay = index
                    .retries
                    .get(key)
                    .map_or(Duration::from_secs(1), |(_, last)| {
                        (*last * 2).min(Duration::from_secs(60))
                    });
                index.retries.insert(*key, (Instant::now() + delay, delay));
            }
        }
    }

    pub fn files(&self) -> BTreeSet<FileId> {
        self.with_index(|index| {
            index
                .entries
                .keys()
                .map(|key| FileId(key.file_id))
                .collect()
        })
    }

    /// Called with exclusive startup ownership, before any publishers start.
    pub fn clear_checked(&self) -> Result<(), ContractError> {
        let mut index = self.index.lock().map_err(persist)?;
        *index = None;
        let Some(folder) = self.root.cache_dir(FOLDER, false)? else {
            return Ok(());
        };
        let base = self.root.cache_path().join(FOLDER);
        for item in std::fs::read_dir(&base).map_err(persist)? {
            let item = item.map_err(persist)?;
            let name = item
                .file_name()
                .into_string()
                .map_err(|_| persist("invalid thumbnail shard"))?;
            if name.len() != 2 || !name.bytes().all(|b| b.is_ascii_hexdigit()) {
                continue;
            }
            let shard = folder.child(&name, false)?;
            for verify in [false, true] {
                for file in std::fs::read_dir(item.path()).map_err(persist)? {
                    let file = file.map_err(persist)?;
                    let leaf = file
                        .file_name()
                        .into_string()
                        .map_err(|_| persist("invalid thumbnail name"))?;
                    if leaf.ends_with(".tmp") || leaf.ends_with(".jpg") || leaf.ends_with(".png") {
                        if verify || !file.file_type().map_err(persist)?.is_file() {
                            return Err(persist("thumbnail remains in old cache"));
                        }
                        shard.remove(&leaf)?;
                    }
                }
                shard.sync()?;
            }
        }
        folder.sync()
    }

    pub fn clear(&self) {
        self.with_index(|index| {
            let keys: Vec<_> = index.entries.keys().copied().collect();
            self.delete(index, &keys);
        });
    }

    fn with_index<T>(&self, work: impl FnOnce(&mut Index) -> T) -> T {
        let mut guard: MutexGuard<'_, Option<Index>> = self
            .index
            .lock()
            // The index may be half changed. Reading the folder again repairs it.
            .unwrap_or_else(|poisoned| {
                self.index.clear_poison();
                let mut guard = poisoned.into_inner();
                *guard = None;
                guard
            });
        let index = guard.get_or_insert_with(|| {
            let mut index = self.scan().unwrap_or_else(|err| {
                tracing::warn!(error = %err, "unable to read the thumbnail folder");
                Index::default()
            });
            self.make_room(&mut index, 0);
            index
        });
        if !index.retries.is_empty() {
            let now = Instant::now();
            let due: Vec<_> = index
                .retries
                .iter()
                .filter_map(|(&key, &(at, _))| (at <= now).then_some(key))
                .collect();
            self.revoke(index, &due);
        }
        work(index)
    }

    fn directory(&self, key: Key, create: bool) -> Result<Option<Arc<Directory>>, ContractError> {
        match self.root.cache_dir(FOLDER, create)? {
            Some(folder) => folder.child(&shard(key), create).map(Some),
            None => Ok(None),
        }
    }

    fn read(&self, key: Key, entry: &Entry) -> Option<Vec<u8>> {
        let directory = self.directory(key, false).ok()??;
        let file = directory.leaf(&leaf(key, entry), OpenMode::Read).ok()??;
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
        (bytes.len() as u64 == entry.bytes && thumbnail_type(&bytes).is_some()).then_some(bytes)
    }

    fn touch(&self, key: Key, entry: &Entry) -> Result<(), ContractError> {
        let file = match self.directory(key, false)? {
            Some(directory) => directory.leaf(&leaf(key, entry), OpenMode::Update)?,
            None => None,
        };
        file.map_or(Ok(()), |file| file.set_modified(entry.used))
            .map_err(persist)
    }

    fn publish(&self, key: Key, entry: Entry, bytes: &[u8]) -> Result<(), ContractError> {
        // The first use removes what a crash left staged, so it must come before staging.
        self.with_index(|_| ());
        let directory = self
            .directory(key, true)?
            .ok_or_else(|| persist("missing thumbnail folder"))?;
        let name = leaf(key, &entry);
        let staged = format!("{name}.{}.tmp", self.staged.fetch_add(1, Ordering::Relaxed));
        let written = directory
            .leaf(&staged, OpenMode::New)?
            .ok_or_else(|| persist("could not stage a thumbnail"))
            .and_then(|mut file: File| {
                file.write_all(bytes)
                    .and_then(|()| file.sync_all())
                    .map_err(persist)
            })
            .and_then(|()| {
                self.with_index(|index| {
                    if index.retries.contains_key(&key) {
                        return Err(persist("thumbnail revocation pending"));
                    }
                    if let Some(old) = index.entries.get(&key)
                        && leaf(key, old) != name
                    {
                        self.delete(index, &[key]);
                    }
                    self.make_room(index, entry.bytes);
                    directory.replace(&staged, &name)?;
                    index.insert(key, entry);
                    Ok(())
                })
            });
        if written.is_err() {
            let _ = directory.unlink(&staged);
        }
        written
    }

    /// Removes the longest unused pictures until `incoming` more bytes fit, and those that
    /// nobody looked at for a month.
    fn make_room(&self, index: &mut Index, incoming: u64) {
        let limit = self.budget.saturating_sub(incoming);
        let now = SystemTime::now();
        let mut left = index.bytes;
        let keys: Vec<_> = index
            .order
            .values()
            .filter(|key| !index.retries.contains_key(key))
            .take_while(|key| {
                let entry = &index.entries[key];
                let expired = now.duration_since(entry.used).unwrap_or_default() > MAX_UNUSED;
                let remove = expired || left > limit;
                if remove {
                    left -= entry.bytes;
                }
                remove
            })
            .copied()
            .collect();
        self.delete(index, &keys);
    }

    /// Removes pictures, syncing each folder once. One that cannot be removed now stays in the
    /// index, so that the next attempt finds it.
    fn delete(&self, index: &mut Index, keys: &[Key]) {
        let mut shards: BTreeMap<i64, Vec<Key>> = BTreeMap::new();
        for key in keys {
            shards.entry(key.file_id & 0xff).or_default().push(*key);
        }
        for keys in shards.into_values() {
            let result = self.directory(keys[0], false).and_then(|directory| {
                for key in &keys {
                    if let Some(directory) = &directory
                        && let Err(err) = directory.unlink(&leaf(*key, &index.entries[key]))?
                        && err.kind() != ErrorKind::NotFound
                    {
                        tracing::warn!(error = %err, "unable to remove a thumbnail");
                        continue;
                    }
                    index.forget(*key);
                }
                directory.map_or(Ok(()), |directory| directory.sync())
            });
            if let Err(err) = result {
                tracing::warn!(error = %err, "unable to remove thumbnails");
            }
        }
    }

    /// Builds the index from the file names, and removes what older versions, crashes and
    /// changed limits left behind.
    fn scan(&self) -> Result<Index, ContractError> {
        let mut index = Index::default();
        let Some(folder) = self.root.cache_dir(FOLDER, false)? else {
            return Ok(index);
        };
        let mut found = Vec::new();
        for number in 0..=0xff_u32 {
            if let Err(err) = self.scan_shard(&folder, &format!("{number:02x}"), &mut found) {
                tracing::warn!(error = %err, "unable to read part of the thumbnail folder");
            }
        }
        found.sort_by_key(|(_, entry)| entry.used);
        for (key, entry) in found {
            // Two versions of one picture: the newer one stays.
            if index.entries.contains_key(&key) {
                self.delete(&mut index, &[key]);
            }
            index.insert(key, entry);
        }
        Ok(index)
    }

    fn scan_shard(
        &self,
        folder: &Arc<Directory>,
        name: &str,
        found: &mut Vec<(Key, Entry)>,
    ) -> Result<(), ContractError> {
        let path = self.root.cache_path().join(FOLDER).join(name);
        if !path.is_dir() {
            return Ok(());
        }
        // Refuses a link in place of the folder before anything is listed or removed.
        let directory = folder.child(name, false)?;
        for item in std::fs::read_dir(path).map_err(persist)? {
            let item = item.map_err(persist)?;
            let file_name = item.file_name();
            let (Some(file_name), Ok(meta)) = (file_name.to_str(), item.metadata()) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            match parse(file_name) {
                Some((key, evidence, png)) if shard(key) == name => {
                    let entry = Entry {
                        evidence,
                        png,
                        bytes: meta.len(),
                        turn: 0,
                        used: meta.modified().map_err(persist)?,
                    };
                    found.push((key, entry));
                }
                _ => {
                    let _ = directory.unlink(file_name);
                }
            }
        }
        Ok(())
    }
}

fn persist(err: impl std::fmt::Display) -> ContractError {
    ContractError::Persistence(err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::test_support::unique_temp_dir;
    use std::path::{Path, PathBuf};

    struct Fixture {
        dir: PathBuf,
        root: Arc<PrivateRootManager>,
    }

    impl Fixture {
        fn new(name: &str) -> Self {
            let dir = unique_temp_dir(name);
            let root = Arc::new(PrivateRootManager::open(&dir.join("root")).unwrap());
            Self { dir, root }
        }

        fn store(&self, budget: u64) -> ThumbStore {
            ThumbStore::new(self.root.clone(), budget)
        }

        fn files(&self) -> Vec<String> {
            fn walk(path: &Path, out: &mut Vec<String>) {
                for item in std::fs::read_dir(path).into_iter().flatten().flatten() {
                    if item.file_type().unwrap().is_dir() {
                        walk(&item.path(), out);
                    } else {
                        out.push(item.file_name().into_string().unwrap());
                    }
                }
            }
            let mut out = Vec::new();
            walk(&self.root.path().join("cache"), &mut out);
            out.sort();
            out
        }

        fn age(&self, shard: &str, name: &str, days: u64) {
            let path = self.root.path().join("cache/thumbs").join(shard).join(name);
            std::fs::File::options()
                .write(true)
                .open(path)
                .and_then(|f| {
                    f.set_modified(SystemTime::now() - Duration::from_secs(days * 24 * 3600))
                })
                .unwrap();
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn jpeg(size: usize) -> Vec<u8> {
        let mut bytes = vec![7; size];
        bytes[..3].copy_from_slice(&[0xff, 0xd8, 0xff]);
        bytes
    }

    #[test]
    fn revoked_thumbnail_retries_until_unlinked() {
        let f = Fixture::new("thumbs_retry");
        let store = f.store(1000);
        let key = Key {
            file_id: 1,
            edge: 256,
        };
        store.put(FileId(1), 256, 9, &jpeg(40));
        let path = f.root.cache_path().join("thumbs/01").join(&f.files()[0]);
        // A directory at the leaf forces unlink to fail on both Windows and Unix.
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        store.revoke_files([FileId(1)]);
        let due = |seconds| {
            let mut guard = store.index.lock().unwrap();
            let retry = guard.as_mut().unwrap().retries.get_mut(&key).unwrap();
            assert_eq!(retry.1, Duration::from_secs(seconds));
            retry.0 = Instant::now();
        };
        due(1);
        assert_eq!(store.usage(), (1, 40));
        std::fs::remove_dir(&path).unwrap();
        std::fs::write(&path, jpeg(40)).unwrap();
        assert!(store.get(FileId(1), 256, 9).is_none());
        assert!(path.exists());
        due(2);
        assert_eq!(store.usage(), (0, 0));
        assert!(!path.exists());
        assert!(
            store
                .index
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .retries
                .is_empty()
        );
    }

    #[test]
    fn thumbnails_survive_a_restart_and_leave_with_their_file() {
        let f = Fixture::new("thumbs_restart");
        let store = f.store(1000);
        assert_eq!(store.get(FileId(1), 256, 9), None);
        assert!(f.files().is_empty());
        let png = [b"\x89PNG\r\n\x1a\n".as_slice(), &[1; 30]].concat();
        store.put(FileId(1), 256, 9, &jpeg(40));
        store.put(FileId(1), 512, 9, &png);
        store.put(FileId(257), 256, 9, &jpeg(50));
        store.put(FileId(2), 256, 9, b"not a picture");
        assert_eq!(store.usage(), (3, 128));

        let store = f.store(1000);
        assert_eq!(store.usage(), (3, 128));
        assert_eq!(store.get(FileId(1), 256, 9), Some(jpeg(40)));
        assert_eq!(store.get(FileId(1), 512, 9), Some(png));
        store.revoke_files([FileId(1), FileId(404)]);
        assert_eq!(store.get(FileId(1), 256, 9), None);
        assert_eq!(store.usage(), (1, 50));
        assert_eq!(f.files(), ["257-256-0000000000000009-v1.jpg"]);
        store.clear();
        assert_eq!(store.usage(), (0, 0));
        assert!(f.files().is_empty());

        // Files are removed even when nothing was read since the start.
        store.put(FileId(3), 256, 9, &jpeg(40));
        f.store(1000).revoke_files([FileId(3)]);
        assert!(f.files().is_empty());
    }

    #[test]
    fn the_longest_unused_thumbnails_leave_first() {
        let f = Fixture::new("thumbs_limit");
        let store = f.store(100);
        for id in 1..=3 {
            store.put(FileId(id), 256, 0, &jpeg(30));
        }
        assert!(store.get(FileId(1), 256, 0).is_some());
        store.put(FileId(4), 256, 0, &jpeg(40));
        assert_eq!(store.usage(), (3, 100));
        assert_eq!(store.get(FileId(2), 256, 0), None);
        store.put(FileId(5), 256, 0, &jpeg(101));
        assert_eq!(store.usage(), (3, 100), "too large to keep");

        // The order of use is known again after a restart, and a lower limit applies.
        f.age("03", "3-256-0000000000000000-v1.jpg", 1);
        f.age("04", "4-256-0000000000000000-v1.jpg", 3);
        let store = f.store(60);
        assert_eq!(store.usage(), (2, 60));
        assert_eq!(store.get(FileId(4), 256, 0), None);

        // A look renews an old thumbnail. One that nobody looks at goes after a month.
        f.age("01", "1-256-0000000000000000-v1.jpg", 29);
        f.age("03", "3-256-0000000000000000-v1.jpg", 31);
        let store = f.store(60);
        assert_eq!(store.usage(), (1, 30));
        assert!(store.get(FileId(1), 256, 0).is_some());
        let file = f.root.path().join("cache/thumbs/01");
        let file = file.join("1-256-0000000000000000-v1.jpg");
        let used = std::fs::metadata(file).unwrap().modified().unwrap();
        assert!(used.elapsed().unwrap_or_default() < TOUCH_AFTER);
    }

    #[test]
    fn outdated_and_damaged_thumbnails_are_removed() {
        let f = Fixture::new("thumbs_stale");
        let store = f.store(1000);
        store.put(FileId(1), 256, 1, &jpeg(40));
        assert_eq!(store.get(FileId(1), 256, 2), None, "made from other posts");
        assert!(f.files().is_empty());

        store.put(FileId(1), 256, 1, &jpeg(40));
        store.put(FileId(1), 256, 2, &jpeg(50));
        assert_eq!(f.files(), ["1-256-0000000000000002-v1.jpg"]);
        let folder = f.root.path().join("cache/thumbs/01");
        std::fs::write(folder.join("1-256-0000000000000002-v1.jpg"), b"cut").unwrap();
        assert_eq!(store.get(FileId(1), 256, 2), None);
        assert_eq!(store.usage(), (0, 0));

        for leftover in [
            "1-256-0000000000000002-v0.jpg",
            "1-256-0000000000000002-v1.jpg.0.tmp",
            "2-256-0000000000000002-v1.jpg",
            "other.txt",
        ] {
            std::fs::write(folder.join(leftover), jpeg(10)).unwrap();
        }
        assert_eq!(f.store(1000).usage(), (0, 0));
        assert!(f.files().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_place_of_a_folder_is_never_followed() {
        let f = Fixture::new("thumbs_link");
        let outside = f.dir.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::create_dir_all(f.root.path().join("cache/thumbs")).unwrap();
        std::fs::write(outside.join("mine.txt"), b"mine").unwrap();
        std::os::unix::fs::symlink(&outside, f.root.path().join("cache/thumbs/01")).unwrap();
        let store = f.store(1000);
        store.put(FileId(1), 256, 1, &jpeg(40));
        assert_eq!(store.usage(), (0, 0));
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 1);
    }
}
