//! Playback plans and generated streams (`MRC-020` to `MRC-022`), with a scripted engine, and the
//! schedule and prefetch endpoints (`AID-013` to `AID-015`, `AID-018`).
use bindiggity_contracts::{ContentType, ContractError, FileId};
use bindiggity_engine::catalog::IngestRecord;
use bindiggity_engine::media::playback::{
    MediaInfo, MediaInput, PlaybackEngine, Quality, RunningStream, StreamRecipe, SubtitleTrack,
    VideoInfo,
};
use bindiggity_engine::storage::{DestinationRoot, FilesystemIntentManager};
use serde_json::{Value, json};
use std::io::Read;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

#[path = "support/phase6_http.rs"]
mod http;
#[path = "support/signed_in.rs"]
mod signed_in;
use signed_in::{Fixture, fixture};

const MKV: &str = "codecs=h264,aac,vp9,opus";
const OLD_BROWSER: &str = "codecs=vp9,opus";

#[derive(Default)]
struct Engine {
    running: Arc<AtomicUsize>,
    streams: Mutex<Vec<(StreamRecipe, u64)>>,
    no_duration: AtomicBool,
    subtitles_read: Mutex<Vec<(Vec<u8>, Option<u32>)>>,
}

/// Produces bytes until it is stopped, like a long video.
struct Endless(Arc<AtomicBool>);
impl Read for Endless {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if self.0.load(Ordering::SeqCst) {
            return Ok(0);
        }
        std::thread::sleep(Duration::from_millis(5));
        buffer.fill(7);
        Ok(buffer.len())
    }
}
struct Stop(Arc<AtomicBool>, Arc<AtomicUsize>);
impl Drop for Stop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
        self.1.fetch_sub(1, Ordering::SeqCst);
    }
}

impl PlaybackEngine for Engine {
    fn describe(&self) -> &str {
        "Scripted engine"
    }
    fn inspect(&self, input: &MediaInput, _: Duration) -> Result<MediaInfo, ContractError> {
        let mut bytes = Vec::new();
        match input {
            MediaInput::Memory(memory) => bytes.extend_from_slice(memory),
            MediaInput::File(file) => {
                file.try_clone().unwrap().read_to_end(&mut bytes).unwrap();
            }
        }
        assert_eq!(bytes, b"a video");
        Ok(MediaInfo {
            container: "matroska,webm".into(),
            duration_ms: (!self.no_duration.load(Ordering::SeqCst)).then_some(60_000),
            start_ms: 0,
            video: Some(VideoInfo {
                codec: "h264".into(),
                width: 640,
                height: 480,
                pixel_format: "yuv420p".into(),
                decodes: true,
                reordered: false,
            }),
            audio_codec: Some("aac".into()),
            audio_decodes: true,
            subtitles: vec![
                SubtitleTrack {
                    stream: 2,
                    codec: "subrip".into(),
                    language: Some("eng".into()),
                    ..Default::default()
                },
                SubtitleTrack {
                    stream: 3,
                    codec: "hdmv_pgs_subtitle".into(),
                    ..Default::default()
                },
            ],
        })
    }
    fn keyframe_before(
        &self,
        _: &MediaInput,
        _: &MediaInfo,
        at_ms: u64,
        _: Duration,
    ) -> Result<u64, ContractError> {
        Ok(at_ms / 2_000 * 2_000)
    }
    fn still(
        &self,
        _: &MediaInput,
        _: u64,
        _: bool,
        _: Duration,
    ) -> Result<Vec<u8>, ContractError> {
        Ok(b"\xff\xd8\xff\xe0 a still".to_vec())
    }
    fn stream(
        &self,
        _: &MediaInput,
        _: &MediaInfo,
        recipe: StreamRecipe,
        start_ms: u64,
    ) -> Result<RunningStream, ContractError> {
        self.streams.lock().unwrap().push((recipe, start_ms));
        self.running.fetch_add(1, Ordering::SeqCst);
        let stopped = Arc::new(AtomicBool::new(false));
        Ok(RunningStream {
            output: Box::new(Endless(stopped.clone())),
            stop: Box::new(Stop(stopped, self.running.clone())),
        })
    }
    fn subtitles(
        &self,
        input: &MediaInput,
        stream: Option<u32>,
        _: Duration,
    ) -> Result<Vec<u8>, ContractError> {
        let MediaInput::Memory(bytes) = input else {
            self.subtitles_read.lock().unwrap().push((vec![], stream));
            return Ok(b"WEBVTT\n\n00:09.000 --> 00:12.000\nInside\n".to_vec());
        };
        let read = (bytes.to_vec(), stream);
        self.subtitles_read.lock().unwrap().push(read);
        Ok(b"WEBVTT\n\n00:01.000 --> 00:02.000\nBeside\n".to_vec())
    }
}

async fn with_engine() -> (Fixture, Arc<Engine>) {
    let f = fixture().await;
    for id in 1..=3 {
        FilesystemIntentManager::new(&f.root, &f.state.catalog)
            .publish(
                FileId(id),
                DestinationRoot::Cache,
                &format!("video-{id}.mkv"),
                &b"a video"[..],
            )
            .unwrap();
    }
    let engine = Arc::new(Engine::default());
    f.state
        .media_coordinator
        .attach_playback_engine(engine.clone());
    (f, engine)
}

/// Asks for a stream as a media element does, and returns the head of the response.
async fn request_stream(f: &Fixture, file: u32, query: &str, range: &str) -> (TcpStream, String) {
    let mut socket = TcpStream::connect(f.client.addr).await.unwrap();
    let request = format!(
        "GET /api/v1/playback/{file}/stream?{query} HTTP/1.1\r\nHost: {}\r\nCookie: {}\r\nRange: {range}\r\nConnection: close\r\n\r\n",
        f.client.addr, f.client.cookie
    );
    socket.write_all(request.as_bytes()).await.unwrap();
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        head.push(socket.read_u8().await.unwrap());
    }
    (
        socket,
        String::from_utf8(head).unwrap().to_ascii_lowercase(),
    )
}

/// Opens a stream and reads the first bytes of its body.
async fn open_stream(f: &Fixture, file: u32, query: &str) -> TcpStream {
    let (mut socket, head) = request_stream(f, file, query, "bytes=0-").await;
    assert!(head.starts_with("http/1.1 200 "), "{head}");
    assert!(head.contains("content-type: video/mp4"), "{head}");
    assert!(head.contains("x-content-type-options: nosniff"), "{head}");
    let mut first = [0; 64];
    socket.read_exact(&mut first).await.unwrap();
    socket
}

async fn ends(mut socket: TcpStream) {
    let mut rest = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(2), socket.read_to_end(&mut rest))
        .await
        .expect("the stream went on");
}

async fn until_running(engine: &Engine, count: usize) {
    for _ in 0..100 {
        if engine.running.load(Ordering::SeqCst) == count {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!(
        "{} workers are running, not {count}",
        engine.running.load(Ordering::SeqCst)
    );
}

#[tokio::test]
async fn videos_have_thumbnails_with_their_length_and_a_switch() {
    let (f, _) = with_engine().await;
    let c = &f.client;
    struct Unused;
    impl bindiggity_server::ThumbnailDecoder for Unused {
        fn decode_thumbnail(
            &self,
            _: &[u8],
            _: u32,
            _: Duration,
        ) -> Result<Vec<u8>, ContractError> {
            unreachable!()
        }
    }
    f.state
        .media_coordinator
        .attach_thumbnail_decoder(Arc::new(Unused));
    rusqlite::Connection::open(f.root.path().join("catalog/catalog.db"))
        .unwrap()
        .execute_batch(
            "UPDATE files SET content_type='videos';
             INSERT INTO file_media_facts(file_id,container,duration_ms,duration_conflict,evidence,read_at_utc)
             VALUES(1,'matroska',754000,0,'verified_bytes',1)",
        )
        .unwrap();
    let stored = "/api/v1/media/1/thumbnail?edge=512&stored=true";
    assert_eq!(c.get(stored).await.status, 404);
    let thumbnail = c.get("/api/v1/media/1/thumbnail?edge=512").await;
    assert_eq!(thumbnail.status, 200);
    assert_eq!(thumbnail.header("content-type"), Some("image/jpeg"));
    assert_eq!(thumbnail.header("x-media-duration-ms"), Some("754000"));

    assert_eq!(c.get(stored).await.body, thumbnail.body);

    let path = "/api/v1/settings/thumbnails";
    let settings = c.get(path).await.json();
    assert_eq!(settings["policy"], json!({"remote_stills":true}));
    assert_eq!(settings["max_fetch_bytes"], 8_000_000);
    assert_eq!(settings["engine_available"], true);
    let saved = c.post(path, json!({"remote_stills":false})).await.json();
    assert_eq!(saved["policy"], json!({"remote_stills":false}));
    assert_eq!(c.get(path).await.json()["policy"], saved["policy"]);
    assert_eq!(c.post(path, json!({"other":1})).await.status, 422);
}

#[tokio::test]
async fn plans_follow_the_browser_the_policy_and_blocks() {
    let (f, _) = with_engine().await;
    let c = &f.client;
    let settings = c.get("/api/v1/settings/playback").await.json();
    assert_eq!(settings["engine_available"], true);
    assert_eq!(settings["policy"], json!({"remux":true,"transcode":false}));

    let plan = c.get(&format!("/api/v1/playback/1?{MKV}")).await.json();
    assert_eq!(
        (&plan["status"], &plan["mode"]),
        (&json!("ready"), &json!("remux"))
    );
    assert_eq!(plan["duration_ms"], 60_000);
    let plan = c
        .get(&format!("/api/v1/playback/1?{OLD_BROWSER}"))
        .await
        .json();
    assert_eq!(
        (&plan["status"], &plan["mode"], &plan["transcode_available"]),
        (&json!("unsupported"), &json!("transcode"), &json!(true))
    );
    let refused = c
        .get(&format!("/api/v1/playback/1/stream?{OLD_BROWSER}"))
        .await;
    assert_eq!(refused.status, 503);

    let saved = c
        .post(
            "/api/v1/settings/playback",
            json!({"remux":true,"transcode":true}),
        )
        .await;
    assert_eq!(saved.status, 200);
    let plan = c
        .get(&format!("/api/v1/playback/1?{OLD_BROWSER}"))
        .await
        .json();
    assert_eq!(plan["status"], "ready");

    assert_eq!(c.post("/api/v1/files/1/block", json!({})).await.status, 200);
    let plan = c.get(&format!("/api/v1/playback/1?{MKV}")).await.json();
    assert_eq!(plan["status"], "blocked");
    let refused = c.get(&format!("/api/v1/playback/1/stream?{MKV}")).await;
    assert_eq!(refused.status, 403);
}

#[tokio::test]
async fn seeks_report_the_position_that_can_be_shown() {
    let (f, engine) = with_engine().await;
    let c = &f.client;
    let seek = |query: &'static str, at: u64| async move {
        c.get(&format!("/api/v1/playback/1/seek?{query}&t_ms={at}"))
            .await
    };
    assert_eq!(
        seek(MKV, 9_500).await.json(),
        json!({"requested_ms":9_500,"actual_ms":8_000})
    );
    assert_eq!(seek(MKV, 70_000).await.json()["actual_ms"], 58_000);
    c.post(
        "/api/v1/settings/playback",
        json!({"remux":true,"transcode":true}),
    )
    .await;
    assert_eq!(seek(OLD_BROWSER, 9_500).await.json()["actual_ms"], 9_500);

    // Another file, because what is known about the first is kept.
    engine.no_duration.store(true, Ordering::SeqCst);
    let refused = c
        .get(&format!("/api/v1/playback/2/seek?{MKV}&t_ms=5000"))
        .await;
    assert_eq!(refused.status, 400);
}

#[tokio::test]
async fn a_generated_stream_ends_when_replaced_left_or_revoked() {
    let (f, engine) = with_engine().await;
    let first = open_stream(&f, 1, MKV).await;
    until_running(&engine, 1).await;
    let second = open_stream(&f, 1, &format!("{MKV}&start_ms=8000")).await;
    ends(first).await;
    until_running(&engine, 1).await;
    assert_eq!(engine.streams.lock().unwrap()[1].1, 8_000);

    drop(second);
    until_running(&engine, 0).await;

    let blocked = open_stream(&f, 1, MKV).await;
    let signed_out = open_stream(&f, 2, MKV).await;
    until_running(&engine, 2).await;
    let status = f
        .client
        .post("/api/v1/files/1/block", json!({}))
        .await
        .status;
    assert_eq!(status, 200);
    ends(blocked).await;
    until_running(&engine, 1).await;
    let status = f.client.post("/api/v1/auth/logout", json!({})).await.status;
    assert_eq!(status, 200);
    ends(signed_out).await;
    until_running(&engine, 0).await;
}

#[tokio::test]
async fn a_chosen_size_is_converted_only_when_that_is_allowed() {
    let (f, engine) = with_engine().await;
    let c = &f.client;
    let small = format!("{MKV}&quality=360p");
    let plan = c.get(&format!("/api/v1/playback/1?{MKV}")).await.json();
    assert_eq!(
        (&plan["mode"], &plan["sizes"], &plan["original_plays"]),
        (&json!("remux"), &json!(["480p", "360p"]), &json!(true))
    );
    let plan = c.get(&format!("/api/v1/playback/1?{small}")).await.json();
    assert_eq!(plan["status"], "unsupported");
    let refused = c.get(&format!("/api/v1/playback/1/stream?{small}")).await;
    assert_eq!(refused.status, 503);
    c.post(
        "/api/v1/settings/playback",
        json!({"remux":true,"transcode":true}),
    )
    .await;
    let plan = c.get(&format!("/api/v1/playback/1?{small}")).await.json();
    assert_eq!(
        (&plan["mode"], &plan["converted_to"]),
        (&json!("transcode"), &json!("360p"))
    );
    // A converted picture starts exactly where it was asked to.
    let seek = c
        .get(&format!("/api/v1/playback/1/seek?{small}&t_ms=9500"))
        .await;
    assert_eq!(seek.json()["actual_ms"], 9_500);
    let refused = c
        .get(&format!("/api/v1/playback/1?{MKV}&quality=4000p"))
        .await;
    assert_eq!(refused.status, 400);
    let mut socket = request_stream(&f, 1, &small, "bytes=0-").await.0;
    socket.read_u8().await.unwrap();
    assert_eq!(engine.streams.lock().unwrap()[0].0.quality, Quality::P360);
}

#[tokio::test]
async fn subtitles_are_listed_read_once_and_moved_to_the_start_of_the_stream() {
    let (f, engine) = with_engine().await;
    let c = &f.client;
    // The files of one upload: a video and a subtitle file with its name.
    let (_, _, epoch) = f
        .state
        .catalog
        .ensure_provider_group_epoch("sim", "localhost", 563, "alt.test")
        .unwrap();
    for (id, name, content_type) in [
        (101, "trip.mkv", ContentType::Videos),
        (102, "trip.de.srt", ContentType::Unidentified),
    ] {
        f.state
            .catalog
            .ingest_batch(&[IngestRecord {
                message_id: Some(format!("<{id}@test.invalid>")),
                subject: format!("\"{name}\" yEnc (1/1)"),
                sender: Some("a".into()),
                post_date_utc: Some(1_700_000_000 + id),
                declared_bytes: Some(7),
                epoch_id: epoch,
                article_number: 1_000 + id,
                observed_at_utc: 1_700_000_000,
                file_id: FileId(id),
                filename: Some(name.into()),
                content_type,
                known_bytes: Some(7),
                part_number: 1,
                range_start: 0,
                range_end: 6,
            }])
            .unwrap();
        FilesystemIntentManager::new(&f.root, &f.state.catalog)
            .publish(FileId(id), DestinationRoot::Cache, name, &b"a video"[..])
            .unwrap();
    }
    let list = c.get("/api/v1/playback/101/subtitles").await.json();
    assert_eq!(
        (&list["inside"], &list["local"]),
        (&json!("ready"), &json!(true))
    );
    let tracks: Vec<_> = list["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            (
                t["id"].clone(),
                t["language"].clone(),
                t["playable"].clone(),
            )
        })
        .collect();
    assert_eq!(
        tracks,
        [
            (json!("s2"), json!("eng"), json!(true)),
            (json!("s3"), Value::Null, json!(false)),
            (json!("f102"), json!("de"), json!(true)),
        ]
    );

    let read = |track: &'static str| async move {
        c.get(&format!("/api/v1/playback/101/subtitles/{track}"))
            .await
    };
    let moved = read("s2.vtt?start_ms=10000").await;
    assert_eq!(moved.status, 200);
    assert_eq!(
        moved.header("content-type"),
        Some("text/vtt; charset=utf-8")
    );
    assert_eq!(moved.header("cache-control"), Some("private, no-store"));
    assert_eq!(
        String::from_utf8_lossy(&moved.body),
        "WEBVTT\n\n00:00:00.000 --> 00:00:02.000\nInside\n\n"
    );
    assert_eq!(read("s2.vtt").await.status, 200);
    assert_eq!(read("f102.vtt").await.status, 200);
    assert_eq!(
        *engine.subtitles_read.lock().unwrap(),
        [(vec![], Some(2)), (b"a video".to_vec(), None)]
    );
    // A picture subtitle, a stream that is none, a file that is not beside it, and nonsense.
    for refused in [
        "s3.vtt", "s0.vtt", "f3.vtt", "s2", "x2.vtt", "s-1.vtt", ".vtt",
    ] {
        assert_eq!(read(refused).await.status, 404, "{refused}");
    }
    c.post("/api/v1/files/102/block", json!({})).await;
    assert_eq!(read("f102.vtt").await.status, 403);
    let list = c.get("/api/v1/playback/101/subtitles").await.json();
    assert_eq!(list["tracks"].as_array().unwrap().len(), 2);
}

/// A media element whose stream was replaced asks for the rest of it. That must not end the
/// stream that replaced it.
#[tokio::test]
async fn the_rest_of_an_old_stream_is_refused_and_replaces_nothing() {
    let (f, engine) = with_engine().await;
    let _current = open_stream(&f, 1, &format!("{MKV}&start_ms=8000")).await;
    let (_, head) = request_stream(&f, 1, MKV, "bytes=65536-").await;
    assert!(head.starts_with("http/1.1 409 "), "{head}");
    assert_eq!(engine.streams.lock().unwrap().len(), 1);
    until_running(&engine, 1).await;
}

#[tokio::test]
async fn only_two_videos_are_generated_at_once() {
    let (f, engine) = with_engine().await;
    let _first = open_stream(&f, 1, MKV).await;
    let second = open_stream(&f, 2, MKV).await;
    let refused = f
        .client
        .get(&format!("/api/v1/playback/3/stream?{MKV}"))
        .await;
    assert_eq!(refused.status, 503);
    until_running(&engine, 2).await;
    drop(second);
    until_running(&engine, 1).await;
    let _third = open_stream(&f, 3, MKV).await;
    until_running(&engine, 2).await;
}

#[tokio::test]
async fn without_an_engine_only_direct_playback_is_offered() {
    let f = fixture().await;
    let c = &f.client;
    let settings = c.get("/api/v1/settings/playback").await.json();
    assert_eq!(settings["engine_available"], false);
    let plan = c.get(&format!("/api/v1/playback/1?{MKV}")).await.json();
    assert_eq!(
        (&plan["status"], &plan["mode"]),
        (&json!("ready"), &json!("direct"))
    );
    let plan = c
        .get(&format!("/api/v1/playback/1?{MKV}&direct_failed=true"))
        .await
        .json();
    assert_eq!(plan["status"], "unsupported");
}

#[tokio::test]
async fn pauses_and_quiet_hours_hold_automatic_scans() {
    let f = fixture().await;
    let c = &f.client;
    let before = c.get("/api/v1/automation/schedule").await;
    assert_eq!(before.status, 200);
    let before = before.json();
    assert_eq!(before["groups"][0]["group_name"], "alt.test");

    assert_eq!(before["schedule"]["headers_per_refresh"], 500_000);
    for (limit, status) in [
        (json!(2_000), 200),
        (json!(null), 200),
        (json!(10), 400),
        (json!(20_000_000), 400),
    ] {
        let body = json!({"headers_per_refresh": limit, "read_older": true});
        let saved = c.put("/api/v1/automation/refresh", body).await;
        assert_eq!(saved.status, status, "{limit}");
        if status == 200 {
            assert_eq!(saved.json()["schedule"]["headers_per_refresh"], limit);
        }
    }
    // Leaving the limit out must not switch it off.
    let missing = c
        .put("/api/v1/automation/refresh", json!({"read_older": true}))
        .await;
    assert!((400..500).contains(&missing.status));

    let paused = c
        .post(
            "/api/v1/automation/pause",
            json!({"scope":"optional","minutes":30}),
        )
        .await;
    assert_eq!(
        paused.status,
        200,
        "{}",
        String::from_utf8_lossy(&paused.body)
    );
    assert_ne!(paused.json()["scan_hold"], Value::Null);
    let resumed = c
        .post("/api/v1/automation/resume", json!({"scope":"optional"}))
        .await;
    assert_eq!(resumed.status, 200);
    assert_eq!(resumed.json()["scan_hold"], before["scan_hold"]);

    let too_long = c
        .post(
            "/api/v1/automation/pause",
            json!({"scope":"optional","minutes":100_000_000}),
        )
        .await;
    assert_eq!(too_long.status, 400);
}

#[tokio::test]
async fn a_newsgroup_has_its_own_settings_order_start_and_stop() {
    let f = fixture().await;
    let c = &f.client;
    let before = c.get("/api/v1/automation/schedule").await.json();
    let group = &before["groups"][0];
    let id = group["group_id"].as_str().unwrap().to_owned();
    let path = format!("/api/v1/automation/groups/{id}");
    let defaults = json!({"auto_refresh":true,"headers_per_refresh":500_000,"read_older":true});
    assert_eq!(group["effective"], defaults);
    assert_eq!(group["settings"]["auto_refresh"], Value::Null);
    assert_eq!(group["started"], false);

    let own = json!({"auto_refresh":false,"headers_per_refresh":{"most":null},"read_older":null,"providers":null});
    let saved = c.put(&path, own.clone()).await;
    assert_eq!(saved.status, 200);
    let group = &saved.json()["groups"][0];
    assert_eq!(group["settings"], own);
    assert_eq!(
        group["effective"],
        json!({"auto_refresh":false,"headers_per_refresh":null,"read_older":true})
    );
    // A limit out of range, an unknown field, and an ID that is none.
    let small = json!({"headers_per_refresh":{"most":10}});
    assert_eq!(c.put(&path, small).await.status, 400);
    let unknown = c.put(&path, json!({"often":true})).await;
    assert!((400..500).contains(&unknown.status));
    let nonsense = c.put("/api/v1/automation/groups/x", json!({})).await;
    assert_eq!(nonsense.status, 400);
    // Some accounts instead of all that have it, but at least one.
    let chosen = c.put(&path, json!({"providers":["1"]})).await.json();
    assert_eq!(chosen["groups"][0]["settings"]["providers"], json!(["1"]));
    for source in chosen["groups"][0]["sources"].as_array().unwrap() {
        assert_eq!(source["used"], source["endpoint_id"] == "1");
        // It names the provider of each crawl on the page.
        assert!(source["epoch_id"].is_string(), "{source}");
    }
    assert_eq!(c.put(&path, json!({"providers":[]})).await.status, 400);
    // Back to the defaults.
    let cleared = c.put(&path, json!({})).await.json();
    assert_eq!(cleared["groups"][0]["effective"], defaults);

    let order = |ids: Value| c.put("/api/v1/automation/crawl-order", json!({"group_ids": ids}));
    let ordered = order(json!([id])).await;
    assert_eq!(ordered.json()["crawl_order"], json!([id]));
    assert_eq!(order(json!([id, id])).await.status, 400);
    assert_eq!(order(json!([])).await.json()["crawl_order"], json!([]));

    let at_once = |count: Value| {
        c.put(
            "/api/v1/automation/groups-at-once",
            json!({ "count": count }),
        )
    };
    assert_eq!(before["schedule"]["groups_at_once"], 3);
    let two = at_once(json!(2)).await.json();
    assert_eq!(two["schedule"]["groups_at_once"], 2);
    for count in [0, 21] {
        assert_eq!(at_once(json!(count)).await.status, 400);
    }

    let scope = json!({"scope":"group","id":id,"minutes":null});
    let stopped = c.post("/api/v1/automation/pause", scope).await.json();
    assert_ne!(stopped["schedule"]["groups"][&id], Value::Null);
    let started = c.post(&format!("{path}/start"), json!({})).await;
    let missing = c
        .post("/api/v1/automation/groups/999/start", json!({}))
        .await;
    assert_eq!(missing.status, 400);
    if before["connections"].as_array().unwrap().is_empty() {
        // Without a provider there is nothing to start, and the stop stays.
        assert_eq!(started.status, 400);
    } else {
        assert_eq!(started.json()["schedule"]["groups"][&id], Value::Null);
        assert_eq!(started.json()["groups"][0]["started"], true);
    }
}

#[tokio::test]
async fn a_pause_does_not_lose_the_cleanup_of_a_blocked_file() {
    let f = fixture().await;
    let c = &f.client;
    FilesystemIntentManager::new(&f.root, &f.state.catalog)
        .publish(
            FileId(1),
            DestinationRoot::Downloads,
            "copy.mkv",
            &b"a video"[..],
        )
        .unwrap();
    let copy = f.root.path().join("downloads/copy.mkv");
    assert!(copy.is_file());
    let switched = c
        .post(
            "/api/v1/automation/switches/auto_delete_on_block",
            json!({"enabled":true}),
        )
        .await;
    assert_eq!(switched.status, 200);
    let paused = c
        .post("/api/v1/automation/pause", json!({"scope":"optional"}))
        .await;
    assert_eq!(paused.status, 200);
    assert_eq!(c.post("/api/v1/files/1/block", json!({})).await.status, 200);
    for _ in 0..100 {
        if !copy.exists() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the downloaded copy was kept");
}
