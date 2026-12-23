//! Each thumbnail uses fresh pipes and a fresh, single-job worker.
use serde_json::{Value, json};
use std::{
    io::{self, Read, Write},
    path::Path,
    sync::mpsc,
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
    process: platform::Process,
    input: Box<dyn Write + Send>,
    output: Box<dyn Read + Send>,
}

pub struct WorkerBroker(platform::Launcher);
impl WorkerBroker {
    /// The host supplies the installed worker executable, independently of job input.
    pub fn new(executable: &Path) -> io::Result<Self> {
        Ok(Self(platform::Launcher::new(executable.canonicalize()?)?))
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
        let worker = self.0.spawn(false)?;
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
    fn exchange<T: Send>(
        self,
        deadline: Instant,
        job: impl FnOnce(&mut dyn Write, &mut dyn Read) -> io::Result<T> + Send,
    ) -> io::Result<T> {
        let Worker {
            mut input,
            mut output,
            process,
        } = self;
        thread::scope(|scope| {
            let (tx, rx) = mpsc::sync_channel(1);
            scope.spawn(move || {
                let result = status(&mut output, "SANDBOX_READY")
                    .and_then(|()| job(&mut input, &mut output));
                let _ = tx.send(result);
            });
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
