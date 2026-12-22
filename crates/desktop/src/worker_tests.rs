use super::*;
use std::{
    fs,
    net::{TcpListener, UdpSocket},
    path::PathBuf,
    process::{Child, Command},
    time::Duration,
};
use uuid::Uuid;

fn executable() -> PathBuf {
    let test = std::env::current_exe().unwrap();
    test.parent().unwrap().parent().unwrap().join(format!(
        "bindiggity-media-worker{}",
        std::env::consts::EXE_SUFFIX
    ))
}

struct TestDir(PathBuf);
impl TestDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("bindiggity-worker-test-{}", Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn confined_worker_denies_file_network_and_child() {
    let dir = TestDir::new();
    let secret = dir.0.join("secret");
    fs::write(&secret, b"unpublished secret").unwrap();
    let tcp = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = tcp.local_addr().unwrap().port();
    let udp_rx = UdpSocket::bind(("127.0.0.1", 0)).unwrap();
    let udp_port = udp_rx.local_addr().unwrap().port();
    udp_rx
        .set_read_timeout(Some(Duration::from_millis(250)))
        .unwrap();
    let broker = WorkerBroker::new(&executable()).unwrap();
    let worker = broker.0.spawn(true).unwrap();
    let report: Value = worker
        .exchange(Instant::now() + Duration::from_secs(10), |input, output| {
            send(
                input,
                &serde_json::to_vec(
                    &json!({"op":"probe","secret":secret,"port":port,"udp_port":udp_port}),
                )?,
            )?;
            Ok(serde_json::from_slice(&receive(output, 4096)?)?)
        })
        .unwrap();
    assert_eq!(report["file"], json!(true));
    assert_eq!(report["tcp"], json!(true));
    assert_eq!(report["child"], json!(true));
    #[cfg(target_os = "linux")]
    assert_eq!(
        report["udp"],
        json!(true),
        "Linux seccomp must deny UDP: {report:?}"
    );
    #[cfg(windows)]
    {
        let mut udp_buf = [0u8; 64];
        let udp_blocked = report["udp"] == json!(true)
            || udp_rx.recv_from(&mut udp_buf).is_err_and(|e| {
                matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                )
            });
        assert!(udp_blocked, "UDP packet escaped AppContainer: {report:?}");
    }
    #[cfg(not(windows))]
    let _ = udp_rx;
}

#[test]
fn broker_deadline_interrupts_stalled_pipe() {
    let broker = WorkerBroker::new(&executable()).unwrap();
    let worker = broker.0.spawn(true).unwrap();
    let started = Instant::now();
    let result = worker.exchange(started + Duration::from_secs(3), |input, output| {
        send(input, br#"{"op":"stall","spin":false}"#)?;
        status(output, "STALLING")?;
        receive(output, 64)
    });
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
    assert!(started.elapsed() < Duration::from_secs(8));
}

#[test]
fn broker_decodes_pictures_in_confined_process() {
    // 1x1 RGBA PNG.
    let png = [
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6,
        0, 0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 156, 99, 248, 207, 192, 240,
        31, 0, 5, 0, 1, 255, 137, 153, 61, 29, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];
    let broker = WorkerBroker::new(&executable()).unwrap();
    let thumbnail = broker.thumbnail(&png, 64, Duration::from_secs(10)).unwrap();
    // An opaque picture becomes a JPEG. Its frame header holds precision, height and width.
    assert!(thumbnail.starts_with(&[0xff, 0xd8, 0xff]));
    let header = thumbnail.windows(4).position(|w| w == [0xff, 0xc0, 0, 17]);
    assert_eq!(&thumbnail[header.unwrap() + 4..][..5], &[8, 0, 1, 0, 1]);

    // A 1x1 transparent GIF becomes a PNG.
    let gif = b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff!\xf9\x04\x01\0\0\0\0,\0\0\0\0\x01\0\x01\0\0\x02\x01D\0;";
    let thumbnail = broker.thumbnail(gif, 64, Duration::from_secs(10)).unwrap();
    assert_eq!(&thumbnail[..8], &png[..8]);
    assert_eq!(&thumbnail[16..24], &[0, 0, 0, 1, 0, 0, 0, 1]);
}

fn publish(marker: &Path, pid: u32) -> io::Result<()> {
    let tmp = marker.with_extension("tmp");
    fs::write(&tmp, pid.to_string())?;
    fs::rename(tmp, marker)
}
fn park() -> ! {
    loop {
        thread::park();
    }
}

fn broker_fixture(mode: &str, marker: &Path) -> io::Result<()> {
    let broker = WorkerBroker::new(&executable())?;
    #[cfg(windows)]
    if mode == "suspended" {
        broker.0.start(true, |pid| {
            publish(marker, pid)?;
            park()
        })?;
        unreachable!()
    }
    let mut worker = broker.0.spawn(true)?;
    status(&mut worker.output, "SANDBOX_READY")?;
    send(
        &mut worker.input,
        &serde_json::to_vec(&json!({"op":"stall","spin":mode=="spin"}))?,
    )?;
    status(&mut worker.output, "STALLING")?;
    #[cfg(windows)]
    let pid = worker.process.pid;
    #[cfg(target_os = "linux")]
    let pid = worker.process.0.id();
    publish(marker, pid)?;
    park()
}

struct BrokerChild(Child);
impl Drop for BrokerChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn killing_broker_reaps_workers() {
    const MARKER: &str = "BINDIGGITY_TEST_BROKER_MARKER";
    if let Some(path) = std::env::var_os(MARKER) {
        broker_fixture(
            &std::env::var("BINDIGGITY_TEST_STALL").unwrap(),
            Path::new(&path),
        )
        .unwrap();
        return;
    }
    #[cfg(windows)]
    let modes = ["suspended", "sleep"];
    #[cfg(target_os = "linux")]
    let modes = ["spin", "sleep"];
    for mode in modes {
        let dir = TestDir::new();
        let marker = dir.0.join("worker.pid");
        let mut child = BrokerChild(
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "worker_broker::tests::killing_broker_reaps_workers",
                    "--nocapture",
                ])
                .env(MARKER, &marker)
                .env("BINDIGGITY_TEST_STALL", mode)
                .spawn()
                .unwrap(),
        );
        let start = Instant::now();
        let pid: u32 = loop {
            if let Ok(text) = fs::read_to_string(&marker) {
                break text.parse().unwrap();
            }
            assert!(
                child.0.try_wait().unwrap().is_none(),
                "broker exited before {mode}"
            );
            assert!(
                start.elapsed() < Duration::from_secs(12),
                "broker never reached {mode}"
            );
            thread::sleep(Duration::from_millis(20));
        };
        #[cfg(windows)]
        let handle = unsafe {
            use std::os::windows::io::{FromRawHandle, OwnedHandle};
            use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE};
            let h = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
            assert!(!h.is_null(), "{}", io::Error::last_os_error());
            OwnedHandle::from_raw_handle(h)
        };
        // std kills via TerminateProcess on Windows and SIGKILL on Linux.
        child.0.kill().unwrap();
        child.0.wait().unwrap();
        #[cfg(windows)]
        unsafe {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::{
                Foundation::WAIT_OBJECT_0, System::Threading::WaitForSingleObject,
            };
            assert_eq!(
                WaitForSingleObject(handle.as_raw_handle(), 2000),
                WAIT_OBJECT_0
            );
        }
        #[cfg(target_os = "linux")]
        {
            let end = Instant::now() + Duration::from_secs(2);
            loop {
                match fs::read_to_string(format!("/proc/{pid}/stat")) {
                    Err(e) if e.kind() == io::ErrorKind::NotFound => break,
                    Ok(stat)
                        if stat
                            .rsplit_once(") ")
                            .is_some_and(|(_, tail)| tail.starts_with("Z ")) =>
                    {
                        break;
                    }
                    Ok(_) => (),
                    Err(e) => panic!("{e}"),
                }
                assert!(Instant::now() < end, "worker {pid} survived broker");
                thread::sleep(Duration::from_millis(10));
            }
        }
    }
}
