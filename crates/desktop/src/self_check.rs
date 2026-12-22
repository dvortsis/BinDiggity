//! `--self-check`: proves that an installed copy works, on a temporary data folder and
//! without contacting a newsgroup server.
use crate::app::{self, AppResult};
use bindiggity_engine::storage::PrivateRootManager;
use bindiggity_server::{DeploymentMode, StopHandle, serve_until_stopped};
use serde_json::json;
use std::{
    fs,
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    path::PathBuf,
    sync::mpsc,
    thread,
    time::Duration,
};

const START_TIMEOUT: Duration = Duration::from_secs(60);
const REPLY_TIMEOUT: Duration = Duration::from_secs(20);

/// A 1x1 picture.
const PICTURE: [u8; 70] = [
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0,
    0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 156, 99, 248, 207, 192, 240, 31, 0,
    5, 0, 1, 255, 137, 153, 61, 29, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

struct TemporaryFolder(PathBuf);
impl Drop for TemporaryFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Writes one line for each part that works. The first part that does not is the error.
pub fn run(out: &mut dyn Write) -> AppResult<()> {
    writeln!(out, "BinDiggity {}", env!("CARGO_PKG_VERSION"))?;
    let ui = app::static_dir()?
        .ok_or("the interface is missing: no ui folder next to the application")?;
    let worker = app::media_worker()?
        .ok_or("the media worker is missing: it belongs next to the application")?;
    let folder = TemporaryFolder(
        std::env::temp_dir().join(format!("bindiggity-self-check-{}", uuid::Uuid::new_v4())),
    );
    let root = PrivateRootManager::open(&folder.0)?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let addr = listener.local_addr()?;
    let mode = app::loopback_mode(addr, root.path())?;
    let DeploymentMode::WindowsLoopback {
        bootstrap_nonce: code,
        ..
    } = mode.clone()
    else {
        return Err("the self-check signs in with a one-time code".into());
    };

    let stop = StopHandle::default();
    let (started, ready) = mpsc::channel();
    let server = thread::spawn({
        let stop = stop.clone();
        move || {
            serve_until_stopped(
                listener,
                Some(ui),
                move |_| {
                    let state = app::initialize(root, mode)?;
                    let _ = started.send(state.clone());
                    Ok(state)
                },
                stop,
            )
            .map_err(|err| err.to_string())
        }
    });
    let state = match ready.recv_timeout(START_TIMEOUT) {
        Ok(state) => state,
        Err(mpsc::RecvTimeoutError::Timeout) => return Err("start-up takes too long".into()),
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            server.join().map_err(|_| "start-up panicked")??;
            return Err("the server ended during start-up".into());
        }
    };
    let engine = state.media_coordinator.playback_engine();
    drop(state);

    let result = (|| -> AppResult<()> {
        expect_ok(addr, "GET", "/api/v1/health", "")?;
        writeln!(out, "ok: catalog and server")?;

        let page = String::from_utf8(expect_ok(addr, "GET", "/", "")?)?;
        let assets = assets(&page);
        if assets.is_empty() {
            return Err("the interface is not a finished build".into());
        }
        for asset in assets {
            expect_ok(addr, "GET", asset, "")?;
        }
        let code = json!({ "nonce": code }).to_string();
        expect_ok(addr, "POST", "/api/v1/auth/bootstrap", &code)?;
        writeln!(out, "ok: interface and sign-in")?;

        let broker = crate::worker_broker::WorkerBroker::new(&worker)?;
        broker.thumbnail(&PICTURE, 64, REPLY_TIMEOUT)?;
        writeln!(out, "ok: sandboxed picture decoder")?;

        match (&engine, app::ffmpeg()?) {
            (Some(engine), _) => writeln!(out, "ok: sandboxed {}", engine.describe())?,
            (None, None) => writeln!(out, "not included: FFmpeg")?,
            (None, Some(_)) => return Err("FFmpeg is present but does not work".into()),
        }
        Ok(())
    })();
    drop(engine);
    stop.stop();
    let ended = server.join().map_err(|_| "the server panicked")?;
    result?;
    ended?;
    writeln!(out, "Self-check passed.")?;
    Ok(())
}

/// The scripts and styles that the page loads.
fn assets(page: &str) -> Vec<&str> {
    page.split('"')
        .filter(|value| value.starts_with("/assets/"))
        .collect()
}

fn expect_ok(addr: SocketAddr, method: &str, path: &str, body: &str) -> AppResult<Vec<u8>> {
    let mut stream = TcpStream::connect_timeout(&addr, REPLY_TIMEOUT)?;
    stream.set_read_timeout(Some(REPLY_TIMEOUT))?;
    stream.set_write_timeout(Some(REPLY_TIMEOUT))?;
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nOrigin: http://{addr}\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )?;
    let mut reply = Vec::new();
    stream.read_to_end(&mut reply)?;
    let status = reply.get(9..12).map(String::from_utf8_lossy);
    if status.as_deref() != Some("200") {
        return Err(format!(
            "{method} {path} answered {}",
            status.as_deref().unwrap_or("nothing")
        )
        .into());
    }
    let head = reply
        .windows(4)
        .position(|end| end == b"\r\n\r\n")
        .ok_or("incomplete reply")?;
    Ok(reply.split_off(head + 4))
}

#[cfg(test)]
mod tests {
    use super::assets;

    #[test]
    fn assets_are_read_from_the_page() {
        let page = r#"<link rel="icon" href="/icon.svg"><script src="/assets/a-1.js"></script>
            <link rel="stylesheet" href="/assets/b-2.css">"#;
        assert_eq!(assets(page), ["/assets/a-1.js", "/assets/b-2.css"]);
        assert!(assets("qualification UI").is_empty());
    }
}
