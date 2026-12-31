use super::Worker;
use std::{
    io,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::mpsc,
    thread,
};

pub(crate) struct Process(pub Child);
impl Drop for Process {
    fn drop(&mut self) {
        // Child retains its PID until reaped.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Spawn {
    args: Vec<String>,
    input: Stdio,
    reply: mpsc::SyncSender<io::Result<Child>>,
}

pub(crate) struct Launcher {
    requests: Option<mpsc::Sender<Spawn>>,
    thread: Option<thread::JoinHandle<()>>,
}
impl Launcher {
    /// Every worker is started from one thread that lives as long as the launcher: the kernel
    /// ends a worker when the thread that started it exits.
    pub(crate) fn new(executable: PathBuf) -> io::Result<Self> {
        let (tx, rx) = mpsc::channel::<Spawn>();
        let broker_pid = std::process::id().to_string();
        let thread = thread::Builder::new()
            .name("worker-spawner".into())
            .spawn(move || {
                for Spawn { args, input, reply } in rx {
                    let result = Command::new(&executable)
                        .env_clear()
                        .args(["--require-sandbox", "--broker-pid", &broker_pid])
                        .args(args)
                        .stdin(input)
                        .stdout(Stdio::piped())
                        .stderr(Stdio::null())
                        .spawn();
                    let _ = reply.send(result);
                }
            })?;
        Ok(Self {
            requests: Some(tx),
            thread: Some(thread),
        })
    }

    fn start(
        &self,
        args: Vec<String>,
        input: Stdio,
    ) -> io::Result<(Process, Option<ChildStdin>, ChildStdout)> {
        let (reply, rx) = mpsc::sync_channel(1);
        self.requests
            .as_ref()
            .unwrap()
            .send(Spawn { args, input, reply })
            .map_err(|_| io::Error::other("spawner stopped"))?;
        let mut child = rx
            .recv()
            .map_err(|_| io::Error::other("spawner stopped"))??;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().expect("piped stdout");
        Ok((Process(child), stdin, stdout))
    }

    pub(super) fn spawn(&self, self_test: bool) -> io::Result<Worker> {
        let args = self_test.then(|| "--self-test".to_owned());
        let (process, input, output) = self.start(args.into_iter().collect(), Stdio::piped())?;
        Ok(Worker {
            ready: false,
            input: Box::new(input.expect("piped stdin")),
            output: Box::new(output),
            process,
        })
    }

    /// Runs `tool` confined, with `input` as its standard input.
    pub(crate) fn tool(
        &self,
        tool: &Path,
        job: &serde_json::Value,
        input: Stdio,
    ) -> io::Result<(Process, ChildStdout)> {
        let tool = tool
            .to_str()
            .ok_or_else(|| io::Error::other("the tool's path is not valid text"))?;
        let args = ["--tool", tool, "--job", &job.to_string()].map(str::to_owned);
        let (process, _, output) = self.start(args.into(), input)?;
        Ok((process, output))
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
