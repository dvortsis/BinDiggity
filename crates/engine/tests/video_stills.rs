//! Thumbnails of videos: what is fetched for them, and when nothing is (MRC-011, MRC-016).

mod support;

use bindiggity_contracts::{ContractError, FileId, ProviderEndpointId};
use bindiggity_engine::catalog::SqliteCatalog;
use bindiggity_engine::jobs::coordinator::Coordinator;
use bindiggity_engine::media::playback::{
    MediaInfo, MediaInput, PlaybackEngine, RunningStream, StreamRecipe,
};
use bindiggity_engine::media::{
    MAX_STILL_FETCH, MediaCoordinator, ThumbnailDecoder, ThumbnailPolicy,
};
use bindiggity_engine::storage::{DestinationRoot, FilesystemIntentManager, PrivateRootManager};
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use support::{Posted, Server, Synthetic, register_synthetic, temp_root};

const PART: usize = 1_000_000;
const JPEG: [u8; 4] = [0xff, 0xd8, 0xff, 0xe0];

/// Answers with a JPEG header and records what it was given.
#[derive(Default)]
struct Engine {
    inputs: Mutex<Vec<Vec<u8>>>,
    /// Inputs from memory, until they are reported gone.
    held: Mutex<Vec<Weak<Vec<u8>>>>,
    fails: bool,
    /// Makes no picture while this is set.
    waits: AtomicBool,
}

impl PlaybackEngine for Engine {
    fn describe(&self) -> &str {
        "Scripted engine"
    }
    fn inspect(&self, _: &MediaInput, _: Duration) -> Result<MediaInfo, ContractError> {
        Ok(MediaInfo::default())
    }
    fn keyframe_before(
        &self,
        _: &MediaInput,
        _: &MediaInfo,
        _: u64,
        _: Duration,
    ) -> Result<u64, ContractError> {
        unreachable!()
    }
    fn still(
        &self,
        input: &MediaInput,
        _: u64,
        _: bool,
        _: Duration,
    ) -> Result<Vec<u8>, ContractError> {
        while self.waits.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(1));
        }
        let mut bytes = Vec::new();
        match input {
            MediaInput::Memory(memory) => {
                bytes.extend_from_slice(memory);
                self.held.lock().unwrap().push(Arc::downgrade(memory));
            }
            MediaInput::File(file) => {
                file.try_clone().unwrap().read_to_end(&mut bytes).unwrap();
            }
        }
        self.inputs.lock().unwrap().push(bytes);
        Ok(if self.fails { Vec::new() } else { JPEG.into() })
    }
    fn subtitles(
        &self,
        _: &MediaInput,
        _: Option<u32>,
        _: Duration,
    ) -> Result<Vec<u8>, ContractError> {
        unreachable!()
    }
    fn drop_unused_copies(&self) {
        let mut held = self.held.lock().unwrap();
        held.retain(|input| input.strong_count() > 0);
    }
    fn stream(
        &self,
        _: &MediaInput,
        _: &MediaInfo,
        _: StreamRecipe,
        _: u64,
    ) -> Result<RunningStream, ContractError> {
        unreachable!()
    }
}

/// Makes the smaller sizes from the still.
struct Decoder;
impl ThumbnailDecoder for Decoder {
    fn decode_thumbnail(
        &self,
        raw: &[u8],
        edge: u32,
        _: Duration,
    ) -> Result<Vec<u8>, ContractError> {
        assert_eq!(raw, JPEG);
        Ok([&JPEG[..], &edge.to_be_bytes()].concat())
    }
}

struct Fixture {
    dir: PathBuf,
    root: Arc<PrivateRootManager>,
    catalog: Arc<SqliteCatalog>,
    media: Arc<MediaCoordinator>,
    engine: Arc<Engine>,
}

impl Fixture {
    fn new(label: &str, engine: Engine, server: Option<&Server>) -> Self {
        let dir = temp_root(label);
        let root = Arc::new(PrivateRootManager::open(&dir).unwrap());
        let catalog = Arc::new(SqliteCatalog::open(&dir.join("catalog")).unwrap());
        let media = MediaCoordinator::new(catalog.clone(), 32 << 20, 1 << 20);
        let pools = server.map(|server| Arc::new(server.pool(1, 8)));
        media.attach_storage_and_pools(root.clone(), pools.into_iter().collect());
        media.attach_thumbnail_decoder(Arc::new(Decoder));
        let engine = Arc::new(engine);
        media.attach_playback_engine(engine.clone());
        Self {
            dir,
            root,
            catalog,
            media,
            engine,
        }
    }

    /// The catalog helpers register archives.
    fn videos(&self) {
        support::open_db(&self.dir)
            .execute("UPDATE files SET content_type='videos'", [])
            .unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn serve(files: Vec<Arc<Synthetic>>) -> Arc<support::BodyFn> {
    Arc::new(move |id| {
        files
            .iter()
            .find_map(|file| file.index(id).map(|i| file.body(i)))
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_large_video_costs_its_first_megabytes_once() {
    let file = Synthetic::new("huge.mkv", 4 << 30, PART);
    let server = Server::start(Duration::ZERO, serve(vec![file.clone()])).await;
    let fx = Fixture::new("still_once", Engine::default(), Some(&server));
    let id = register_synthetic(&fx.dir, 1, &file);
    fx.videos();

    let (small, large) = tokio::join!(
        fx.media.get_or_create_thumbnail(id, 256),
        fx.media.get_or_create_thumbnail(id, 512)
    );
    assert_eq!(small.unwrap()[4..], 256u32.to_be_bytes());
    assert_eq!(large.unwrap()[..], JPEG);
    {
        let inputs = fx.engine.inputs.lock().unwrap();
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].len() as u64, MAX_STILL_FETCH);
        assert_eq!(inputs[0][PART..PART + 16], *b"0000000000000001");
        assert!(fx.engine.held.lock().unwrap().is_empty());
    }
    assert_eq!(server.stats.bodies.load(Ordering::SeqCst), 8);

    // Another start of the application finds it on disk.
    let media = MediaCoordinator::new(fx.catalog.clone(), 1 << 20, 1 << 20);
    media.attach_storage_and_pools(fx.root.clone(), vec![]);
    media.attach_thumbnail_decoder(Arc::new(Decoder));
    assert_eq!(
        media.get_or_create_thumbnail(id, 512).await.unwrap()[..],
        JPEG
    );

    fx.catalog.record_personal_block(id).unwrap();
    assert!(matches!(
        fx.media.get_or_create_thumbnail(id, 512).await,
        Err(ContractError::Unauthorized(_))
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_fetched_when_the_user_does_not_want_it() {
    let file = Synthetic::new("huge.mkv", 1 << 30, PART);
    let server = Server::start(Duration::ZERO, serve(vec![file.clone()])).await;
    let fx = Fixture::new("still_off", Engine::default(), Some(&server));
    let id = register_synthetic(&fx.dir, 1, &file);
    fx.videos();
    let refused = async |reason: &str| {
        let err = fx.media.get_or_create_thumbnail(id, 256).await.unwrap_err();
        assert!(err.to_string().contains(reason), "{err}");
        assert_eq!(server.stats.bodies.load(Ordering::SeqCst), 0);
    };

    assert_eq!(
        ThumbnailPolicy::load(&fx.catalog).unwrap(),
        ThumbnailPolicy {
            remote_stills: true
        }
    );
    let policy = |remote_stills| ThumbnailPolicy { remote_stills }.save(&fx.catalog);
    policy(false).unwrap();
    refused("thumbnails of videos that are not downloaded are switched off").await;

    // A download is on this computer, so it needs no permission.
    FilesystemIntentManager::new(&fx.root, &fx.catalog)
        .publish(id, DestinationRoot::Downloads, "huge.mkv", &b"a video"[..])
        .unwrap();
    fx.media.get_or_create_thumbnail(id, 256).await.unwrap();
    assert_eq!(fx.engine.inputs.lock().unwrap()[0], b"a video");
    std::fs::remove_file(fx.dir.join("downloads/huge.mkv")).unwrap();
    fx.media.purge_all();

    policy(true).unwrap();
    for (switch, reason) in [
        ("pause_all", "optional work is paused"),
        ("offline_mode", "offline mode enabled"),
    ] {
        let switches = Coordinator(&fx.catalog);
        switches.set_switch(switch, true, None).unwrap();
        refused(reason).await;
        switches.set_switch(switch, false, None).unwrap();
    }
    let allow = |optional| {
        let account = ProviderEndpointId(1);
        fx.media.governor().load_usage(account, 0, None, optional);
    };
    allow(false);
    refused("reserved for requested downloads").await;

    // None of these is remembered as a fault of the file.
    allow(true);
    fx.media.get_or_create_thumbnail(id, 256).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_video_that_cannot_be_shown_is_given_up_early_and_remembered() {
    // An MP4 whose index follows 10 MiB of picture data.
    let mut data = b"\0\0\0\x18ftypisom\0\0\0\0isommp42".to_vec();
    data.extend_from_slice(&(10u32 << 20).to_be_bytes());
    data.extend_from_slice(b"mdat");
    data.resize(11 << 20, 7);
    let late = Posted::new("late.mp4", data, PART / 2);
    let broken = Synthetic::new("broken.mkv", 1 << 30, PART);
    let bodies: std::collections::HashMap<_, _> = late.articles().into_iter().collect();
    let rest = serve(vec![broken.clone()]);
    let body = move |id: &str| bodies.get(id).cloned().or_else(|| rest(id));
    let server = Server::start(Duration::ZERO, Arc::new(body)).await;
    let engine = Engine {
        fails: true,
        ..Default::default()
    };
    let fx = Fixture::new("still_late", engine, Some(&server));
    let late = late.register(&fx.dir, 1);
    let broken = register_synthetic(&fx.dir, 2, &broken);
    fx.videos();

    for _ in 0..2 {
        assert!(fx.media.get_or_create_thumbnail(late, 256).await.is_err());
        assert_eq!(server.stats.bodies.load(Ordering::SeqCst), 2);
    }
    assert!(fx.engine.inputs.lock().unwrap().is_empty());
    for _ in 0..2 {
        assert!(fx.media.get_or_create_thumbnail(broken, 256).await.is_err());
        assert_eq!(server.stats.bodies.load(Ordering::SeqCst), 10);
    }
    assert_eq!(fx.engine.inputs.lock().unwrap().len(), 3);
    assert!(fx.engine.held.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_video_without_offsets_costs_one_article() {
    let uuencoded = format!("begin 644 old.avi\r\n{}\r\n", "M".repeat(61));
    let base64 = "AAAA".repeat(18) + "\r\n";
    let body = move |id: &str| match id.starts_with("<uu") {
        true => Some(uuencoded.clone().into_bytes()),
        false => Some(base64.clone().into_bytes()),
    };
    let server = Server::start(Duration::ZERO, Arc::new(body)).await;
    let fx = Fixture::new("still_uu", Engine::default(), Some(&server));
    let post = |id, name: &str| {
        let parts: Vec<_> = (1..=20)
            .map(|part| (format!("<{name}{part}@x>"), PART as u64))
            .collect();
        support::register(&fx.dir, id, "old.avi", &parts)
    };
    let (uu, mime) = (post(1, "uu"), post(2, "mime"));
    fx.videos();

    for _ in 0..2 {
        let err = fx.media.get_or_create_thumbnail(uu, 256).await.unwrap_err();
        assert!(err.to_string().contains("download it to open it"), "{err}");
        assert_eq!(server.stats.bodies.load(Ordering::SeqCst), 1);
    }
    for _ in 0..2 {
        assert!(fx.media.get_or_create_thumbnail(mime, 256).await.is_err());
        assert_eq!(server.stats.bodies.load(Ordering::SeqCst), 2);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn two_videos_are_read_at_a_time_and_an_unwanted_one_is_dropped() {
    let files: Vec<_> = (0..5)
        .map(|i| Synthetic::new(&format!("v{i}.mkv"), 1 << 30, PART))
        .collect();
    let (now, most) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let body = {
        let (files, now, most) = (serve(files.clone()), now.clone(), most.clone());
        move |id: &str| {
            most.fetch_max(now.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(20));
            now.fetch_sub(1, Ordering::SeqCst);
            files(id)
        }
    };
    let server = Server::start(Duration::ZERO, Arc::new(body)).await;
    let engine = Engine {
        waits: AtomicBool::new(true),
        ..Default::default()
    };
    let fx = Fixture::new("still_two", engine, Some(&server));
    let ids: Vec<FileId> = files
        .iter()
        .zip(1..)
        .map(|(file, id)| register_synthetic(&fx.dir, id, file))
        .collect();
    fx.videos();

    let start = |&id: &FileId| {
        let media = fx.media.clone();
        tokio::spawn(async move { media.get_or_create_thumbnail(id, 256).await })
    };
    let bodies = || server.stats.bodies.load(Ordering::SeqCst);
    let first: Vec<_> = ids[..2].iter().map(start).collect();
    let fetched = async {
        while bodies() < 16 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(30), fetched)
        .await
        .expect("the first two are fetched");
    // The last ones wait behind the first two, and are scrolled away meanwhile.
    let last: Vec<_> = ids[2..].iter().map(start).collect();
    tokio::time::sleep(Duration::from_millis(200)).await;
    for task in &last {
        task.abort();
    }
    for task in last {
        assert!(task.await.unwrap_err().is_cancelled());
    }
    fx.engine.waits.store(false, Ordering::SeqCst);
    for task in first {
        task.await.unwrap().unwrap();
    }
    assert_eq!(bodies(), 16);
    // Two articles of each video at a time.
    assert!(most.load(Ordering::SeqCst) <= 4);
}
