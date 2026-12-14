use super::Worker;
use std::{
    io,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
};

pub(super) struct Process(pub Child);
impl Drop for Process {
    fn drop(&mut self) {
        // Child retains its PID until reaped.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

type Spawn = (bool, mpsc::SyncSender<io::Result<Worker>>);
pub(super) struct Launcher {
    requests: Option<mpsc::Sender<Spawn>>,
    thread: Option<thread::JoinHandle<()>>,
}
impl Launcher {
    pub(super) fn new(executable: PathBuf) -> io::Result<Self> {
        let (tx, rx) = mpsc::channel::<Spawn>();
        let broker_pid = std::process::id().to_string();
        let thread = thread::Builder::new()
            .name("worker-spawner".into())
            .spawn(move || {
                for (self_test, reply) in rx {
                    let mut cmd = Command::new(&executable);
                    cmd.env_clear()
                        .args(["--require-sandbox", "--broker-pid", &broker_pid]);
                    if self_test {
                        cmd.arg("--self-test");
                    }
                    let result = cmd
                        .stdin(Stdio::piped())
                        .stdout(Stdio::piped())
                        .stderr(Stdio::null())
                        .spawn()
                        .map(|mut child| Worker {
                            input: Box::new(child.stdin.take().expect("piped stdin")),
                            output: Box::new(child.stdout.take().expect("piped stdout")),
                            process: Process(child),
                        });
                    let _ = reply.send(result);
                }
            })?;
        Ok(Self {
            requests: Some(tx),
            thread: Some(thread),
        })
    }

    pub(super) fn spawn(&self, self_test: bool) -> io::Result<Worker> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.requests
            .as_ref()
            .unwrap()
            .send((self_test, tx))
            .map_err(|_| io::Error::other("spawner stopped"))?;
        rx.recv().map_err(|_| io::Error::other("spawner stopped"))?
    }
}
impl Drop for Launcher {
    fn drop(&mut self) {
        self.requests.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
