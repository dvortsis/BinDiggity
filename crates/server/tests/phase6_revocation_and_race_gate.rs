use bindiggity_contracts::FileId;
use bindiggity_desktop::worker_broker::WorkerBroker;
use bindiggity_engine::{
    catalog::generate_synthetic_corpus,
    jobs::coordinator::Coordinator,
    storage::{DestinationRoot, FilesystemIntentManager},
};
use image::{ImageBuffer, ImageFormat, Rgb};
use serde_json::json;
use std::{fs, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
};
#[path = "support/phase6_http.rs"]
mod http;
#[path = "support/signed_in.rs"]
mod signed_in;
use signed_in::fixture;

#[tokio::test]
async fn live_transport_revocation_bound() {
    for route in ["auth/logout", "files/1/block", "policies"] {
        let f = fixture().await;
        let c = &f.client;
        let size = 2 * 1024 * 1024;
        f.state
            .media
            .insert_throttled(FileId(1), vec![42; size], Duration::from_millis(50));
        let mut socket = TcpStream::connect(c.addr).await.unwrap();
        let request = format!(
            "GET /api/v1/media/1 HTTP/1.1\r\nHost: {}\r\nCookie: {}\r\nRange: bytes=0-\r\nConnection: close\r\n\r\n",
            c.addr, c.cookie
        );
        socket.write_all(request.as_bytes()).await.unwrap();
        let mut stream = BufReader::new(socket);
        let mut line = String::new();
        stream.read_line(&mut line).await.unwrap();
        assert!(line.starts_with("HTTP/1.1 206 "), "{line}");
        loop {
            line.clear();
            assert_ne!(stream.read_line(&mut line).await.unwrap(), 0);
            if line == "\r\n" {
                break;
            }
        }
        assert_eq!(stream.read_u8().await.unwrap(), 42);
        let body = if route == "policies" {
            let filename = generate_synthetic_corpus(6, 1).remove(0).filename.unwrap();
            json!({"axis":"block","target_kind":"predicate","predicate_json":json!({"node":"leaf","value":{"op":"eq","field":"filename","value":filename}}).to_string()})
        } else {
            json!({})
        };
        assert_eq!(c.post(&format!("/api/v1/{route}"), body).await.status, 200);
        // Include any unread bytes from before the acknowledgement in the upper bound.
        let mut tail = Vec::new();
        let result =
            tokio::time::timeout(Duration::from_millis(250), stream.read_to_end(&mut tail))
                .await
                .expect("stream exceeded revocation deadline");
        if let Err(err) = result {
            assert!(
                matches!(
                    err.kind(),
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
                ),
                "{err}"
            );
        }
        assert!(
            tail.len() <= 65_536,
            "{route}: {} trailing bytes",
            tail.len()
        );
        assert!(tail.iter().all(|&b| b == 42));
        let status = c.get("/api/v1/media/1").await.status;
        assert_eq!(status, if route == "auth/logout" { 401 } else { 403 });
    }
}

/// Saving a block waits for the disk. The running stream must not.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_block_stops_the_stream_before_it_is_saved() {
    let f = fixture().await;
    let media = |millis| {
        f.state.media.insert_throttled(
            FileId(1),
            vec![42; 2 * 1024 * 1024],
            Duration::from_millis(millis),
        );
    };
    let db = rusqlite::Connection::open(f.root.path().join("catalog/catalog.db")).unwrap();

    // A block that cannot be saved is refused, and the file stays available.
    media(0);
    db.execute_batch(
        "CREATE TRIGGER refuse_rules BEFORE INSERT ON policy_rules
         BEGIN SELECT RAISE(ABORT, 'refused'); END",
    )
    .unwrap();
    assert_eq!(
        f.client
            .post("/api/v1/files/1/block", json!({}))
            .await
            .status,
        400
    );
    assert_eq!(f.client.get("/api/v1/media/1").await.status, 200);
    db.execute_batch("DROP TRIGGER refuse_rules").unwrap();

    media(25);
    let mut stream = TcpStream::connect(f.client.addr).await.unwrap();
    let request = format!(
        "GET /api/v1/media/1 HTTP/1.1\r\nHost: {}\r\nCookie: {}\r\nConnection: close\r\n\r\n",
        f.client.addr, f.client.cookie
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    stream.read_u8().await.unwrap();

    // Another writer holds the catalog, so the block cannot be saved yet.
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    let mut rest = Vec::new();
    let stopped = async {
        let ended =
            tokio::time::timeout(Duration::from_secs(2), stream.read_to_end(&mut rest)).await;
        db.execute_batch("ROLLBACK").unwrap();
        ended
    };
    let (blocked, ended) = tokio::join!(f.client.post("/api/v1/files/1/block", json!({})), stopped);
    assert!(
        ended.is_ok(),
        "the stream ran on while the block was being saved"
    );
    assert_eq!(blocked.status, 200);
    assert_eq!(f.client.get("/api/v1/media/1").await.status, 403);
}

#[tokio::test]
async fn concurrent_png_preview_thumbnail_download_and_purge() {
    let f = fixture().await;
    let c = &f.client;
    Coordinator(&f.state.catalog)
        .set_switch("offline_mode", true, None)
        .unwrap();
    let mut png = std::io::Cursor::new(Vec::new());
    ImageBuffer::from_fn(256, 256, |x, y| Rgb([x as u8, y as u8, 42u8]))
        .write_to(&mut png, ImageFormat::Png)
        .unwrap();
    let png = png.into_inner();
    FilesystemIntentManager::new(&f.root, &f.state.catalog)
        .publish(
            FileId(1),
            DestinationRoot::Cache,
            "original.png",
            png.as_slice(),
        )
        .unwrap();
    let exe = std::env::current_exe().unwrap();
    let worker = exe.parent().unwrap().parent().unwrap().join(format!(
        "bindiggity-media-worker{}",
        std::env::consts::EXE_SUFFIX
    ));
    assert!(
        worker.is_file(),
        "missing {}: run cargo build --workspace --bins",
        worker.display()
    );
    f.state
        .attach_thumbnail_decoder(Arc::new(WorkerBroker::new(&worker).unwrap()));
    let (media, thumb, download, purge) = tokio::join!(
        c.get("/api/v1/media/1"),
        c.get("/api/v1/media/1/thumbnail?edge=128"),
        c.post(
            "/api/v1/downloads",
            json!({"file_id":"1","dest_rel_path":"result.png"})
        ),
        c.post("/api/v1/cache/purge", json!({}))
    );
    assert_eq!(media.status, 200);
    assert_eq!(media.body, png);
    assert_eq!(
        download.status,
        200,
        "{}",
        String::from_utf8_lossy(&download.body)
    );
    assert_eq!(purge.status, 200);
    assert_eq!(
        f.state
            .catalog
            .get_local_copy_for_path(FileId(1), "downloads/result.png")
            .unwrap()
            .as_deref(),
        Some("downloads/result.png")
    );
    assert_eq!(
        blake3::hash(&fs::read(f.root.path().join("downloads/result.png")).unwrap()),
        blake3::hash(&png)
    );
    let after = c.get("/api/v1/media/1").await;
    assert_eq!(after.status, 200);
    assert_eq!(after.body, png);
    assert_eq!(
        thumb.status,
        200,
        "{}",
        String::from_utf8_lossy(&thumb.body)
    );
    let decoded = image::load_from_memory_with_format(&thumb.body, ImageFormat::Jpeg).unwrap();
    assert_eq!((decoded.width(), decoded.height()), (128, 128));
}
