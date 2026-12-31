//! Each thumbnail uses fresh pipes and a fresh, single-job worker.
use serde_json::{Value, json};
use std::{
    io::{self, Read, Write},
    path::Path,
    sync::{Arc, Condvar, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

#[cfg(target_os = "linux")]
#[path = "worker_linux.rs"]
pub(crate) mod platform;
#[cfg(windows)]
#[path = "worker_windows.rs"]
pub(crate) mod platform;

struct Worker {
    ready: bool,
    process: platform::Process,
    input: Box<dyn Write + Send>,
    output: Box<dyn Read + Send>,
}

#[derive(Default)]
struct Reserve {
    idle: Vec<Worker>,
    stopping: bool,
}
type Shared = Arc<(Mutex<Reserve>, Condvar)>;
pub struct WorkerBroker(
    Arc<platform::Launcher>,
    Shared,
    Option<thread::JoinHandle<()>>,
);

impl Drop for WorkerBroker {
    fn drop(&mut self) {
        self.1.0.lock().unwrap().stopping = true;
        self.1.1.notify_one();
        if let Some(thread) = self.2.take() {
            let _ = thread.join();
        }
        self.1.0.lock().unwrap().idle.clear();
    }
}

fn replenish(launcher: Arc<platform::Launcher>, reserve: Shared) {
    let limit = thread::available_parallelism().map_or(1, |n| n.get().min(4));
    let (lock, wake) = &*reserve;
    loop {
        let state = wake
            .wait_while(lock.lock().unwrap(), |s| {
                !s.stopping && s.idle.len() >= limit
            })
            .unwrap();
        if state.stopping {
            return;
        }
        drop(state);
        let result = launcher.spawn(false).and_then(Worker::warm);
        let mut state = lock.lock().unwrap();
        if state.stopping {
            return;
        }
        match result {
            Ok(worker) => state.idle.push(worker),
            Err(_) => {
                drop(wake.wait_timeout(state, Duration::from_secs(1)).unwrap());
            }
        }
    }
}

impl WorkerBroker {
    /// The host supplies the installed worker executable, independently of job input.
    pub fn new(executable: &Path) -> io::Result<Self> {
        let launcher = Arc::new(platform::Launcher::new(executable.canonicalize()?)?);
        let reserve: Shared = Default::default();
        let thread = thread::Builder::new()
            .name("thumbnail-reserve".into())
            .spawn({
                let launcher = launcher.clone();
                let reserve = reserve.clone();
                move || replenish(launcher, reserve)
            })?;
        Ok(Self(launcher, reserve, Some(thread)))
    }

    pub fn thumbnail(&self, bytes: &[u8], edge: u32, timeout: Duration) -> io::Result<Vec<u8>> {
        if bytes.len() > 16 * 1024 * 1024 || !(1..=512).contains(&edge) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "thumbnail limits exceeded",
            ));
        }
        let deadline = Instant::now()
            .checked_add(timeout)
            .ok_or_else(|| io::Error::other("invalid timeout"))?;
        let idle = self.1.0.lock().unwrap().idle.pop();
        self.1.1.notify_one();
        let worker = match idle {
            Some(worker) => worker,
            None => self.0.spawn(false)?,
        };
        worker.exchange(deadline, |input, output| {
            send(
                input,
                &serde_json::to_vec(&json!({"op":"thumbnail","edge":edge}))?,
            )?;
            send(input, bytes)?;
            status(output, "OK")?;
            receive(output, 2 * 1024 * 1024)
        })
    }
}

impl bindiggity_engine::media::ThumbnailDecoder for WorkerBroker {
    fn decode_thumbnail(
        &self,
        raw_bytes: &[u8],
        edge: u32,
        timeout: Duration,
    ) -> Result<Vec<u8>, bindiggity_contracts::ContractError> {
        self.thumbnail(raw_bytes, edge, timeout)
            .map_err(|err| match err.kind() {
                io::ErrorKind::InvalidInput => {
                    bindiggity_contracts::ContractError::InvalidQuery(err.to_string())
                }
                _ => bindiggity_contracts::ContractError::MandatorySandboxUnavailable(
                    err.to_string(),
                ),
            })
    }
}

fn send(out: &mut dyn Write, bytes: &[u8]) -> io::Result<()> {
    out.write_all(&(bytes.len() as u32).to_be_bytes())?;
    out.write_all(bytes)?;
    out.flush()
}

pub(crate) fn receive(input: &mut dyn Read, limit: usize) -> io::Result<Vec<u8>> {
    let mut len = [0; 4];
    input.read_exact(&mut len)?;
    let len = u32::from_be_bytes(len) as usize;
    if len > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "oversized worker response",
        ));
    }
    let mut data = vec![0; len];
    input.read_exact(&mut data)?;
    Ok(data)
}

pub(crate) fn status(input: &mut dyn Read, expected: &str) -> io::Result<()> {
    let message: Value = serde_json::from_slice(&receive(input, 4096)?)?;
    if message != json!({"status": expected}) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unexpected worker status",
        ));
    }
    Ok(())
}

impl Worker {
    fn warm(self) -> io::Result<Self> {
        let Self {
            process,
            input,
            mut output,
            ..
        } = self;
        thread::scope(|scope| {
            let (tx, rx) = mpsc::sync_channel(1);
            thread::Builder::new().spawn_scoped(scope, move || {
                let _ = tx.send(status(&mut output, "SANDBOX_READY").map(|()| output));
            })?;
            // The process must die before scope joins a blocked pipe reader.
            match rx.recv_timeout(Duration::from_secs(5)) {
                Ok(Ok(output)) => Ok(Self {
                    process,
                    input,
                    output,
                    ready: true,
                }),
                failed => {
                    drop(process);
                    Err(match failed {
                        Ok(Err(e)) => e,
                        _ => io::Error::new(io::ErrorKind::TimedOut, "sandbox handshake"),
                    })
                }
            }
        })
    }
    fn exchange<T: Send>(
        self,
        deadline: Instant,
        job: impl FnOnce(&mut dyn Write, &mut dyn Read) -> io::Result<T> + Send,
    ) -> io::Result<T> {
        let Worker {
            ready,
            mut input,
            mut output,
            process,
        } = self;
        thread::scope(|scope| {
            let (tx, rx) = mpsc::sync_channel(1);
            thread::Builder::new().spawn_scoped(scope, move || {
                let result = if ready {
                    Ok(())
                } else {
                    status(&mut output, "SANDBOX_READY")
                }
                .and_then(|()| job(&mut input, &mut output));
                let _ = tx.send(result);
            })?;
            let result = rx.recv_timeout(deadline.saturating_duration_since(Instant::now()));
            // Kill and reap before the scope joins the pipe thread, including a blocked write.
            drop(process);
            result.map_err(|err| match err {
                mpsc::RecvTimeoutError::Timeout => {
                    io::Error::new(io::ErrorKind::TimedOut, "media worker deadline")
                }
                mpsc::RecvTimeoutError::Disconnected => {
                    io::Error::other("media worker I/O thread exited")
                }
            })?
        })
    }
}

#[cfg(test)]
#[path = "worker_tests.rs"]
mod tests;

#[cfg(test)]
#[test]
fn reserve_replenishes_handshaken_single_use_workers_and_drains_on_drop() {
    let exe = std::env::current_exe().unwrap();
    let path = exe.parent().unwrap().parent().unwrap().join(format!(
        "bindiggity-media-worker{}",
        std::env::consts::EXE_SUFFIX
    ));
    let broker = WorkerBroker::new(&path).unwrap();
    let reserve = broker.1.clone();
    let limit = thread::available_parallelism().map_or(1, |n| n.get().min(4));
    let full = || {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let state = reserve.0.lock().unwrap();
            assert!(state.idle.len() <= limit);
            if state.idle.len() == limit {
                assert!(state.idle.iter().all(|w| w.ready));
                return;
            }
            drop(state);
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
    };
    full();
    let gif=b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff!\xf9\x04\x01\0\0\0\0,\0\0\0\0\x01\0\x01\0\0\x02\x01D\0;";
    assert!(
        broker
            .thumbnail(gif, 64, Duration::from_secs(5))
            .unwrap()
            .starts_with(b"\x89PNG")
    );
    full();
    drop(broker);
    assert!(reserve.0.lock().unwrap().idle.is_empty());
    assert_eq!(Arc::strong_count(&reserve), 1);
}
