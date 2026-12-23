//! One request per confined process. Each control or binary frame has a u32 big-endian length.
#[cfg(target_os = "linux")]
mod linux;
mod thumbnail;
#[cfg(windows)]
mod windows;

use serde::Deserialize;
use serde_json::json;
use std::io::{self, Read, Write};
use std::path::PathBuf;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Thumbnail {
        edge: u32,
    },
    Probe {
        secret: PathBuf,
        port: u16,
        udp_port: u16,
    },
    Stall {
        spin: bool,
    },
}

fn frame(input: &mut impl Read, limit: usize) -> io::Result<Vec<u8>> {
    let mut len = [0; 4];
    input.read_exact(&mut len)?;
    let len = u32::from_be_bytes(len) as usize;
    if len > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "oversized frame",
        ));
    }
    let mut bytes = vec![0; len];
    input.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn emit(out: &mut impl Write, data: &[u8]) -> io::Result<()> {
    out.write_all(&(data.len() as u32).to_be_bytes())?;
    out.write_all(data)?;
    out.flush()
}

fn denied<T>(result: io::Result<T>) -> bool {
    result.is_err_and(|e| e.kind() == io::ErrorKind::PermissionDenied)
}

fn run() -> io::Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    #[cfg(target_os = "linux")]
    {
        let parent = args
            .windows(2)
            .find(|a| a[0] == "--broker-pid")
            .and_then(|a| a[1].to_str())
            .and_then(|s| s.parse().ok())
            .filter(|p| *p > 0)
            .ok_or_else(|| io::Error::other("missing expected broker pid"))?;
        let value = |name: &str| args.windows(2).find(|a| a[0] == name).map(|a| &a[1]);
        if let Some(tool) = value("--tool") {
            let tool = std::path::Path::new(tool);
            let job: bindiggity_video_job::Job = value("--job")
                .and_then(|job| serde_json::from_slice(job.as_encoded_bytes()).ok())
                .ok_or_else(|| io::Error::other("invalid job"))?;
            linux::lockdown(parent, &linux::tool(job.cpu_seconds()), Some(tool))?;
            emit(&mut io::stdout(), br#"{"status":"SANDBOX_READY"}"#)?;
            // Returns only when the tool could not be started.
            return Err(std::os::unix::process::CommandExt::exec(
                std::process::Command::new(tool)
                    .args(job.arguments())
                    .env_clear(),
            ));
        }
        linux::lockdown(parent, &linux::DECODE, None)?;
    }
    #[cfg(windows)]
    windows::lockdown()?;
    #[cfg(not(any(target_os = "linux", windows)))]
    return Err(io::Error::new(io::ErrorKind::Unsupported, "unsupported OS"));
    let self_test = args.iter().any(|s| s == "--self-test");
    let mut out = io::stdout().lock();
    emit(&mut out, br#"{"status":"SANDBOX_READY"}"#)?;
    let mut input = io::stdin().lock();
    match serde_json::from_slice(&frame(&mut input, 4096)?)? {
        Request::Thumbnail { edge } => {
            let result = thumbnail::thumbnail(&frame(&mut input, thumbnail::MAX_INPUT)?, edge)?;
            emit(&mut out, br#"{"status":"OK"}"#)?;
            emit(&mut out, &result)
        }
        Request::Probe {
            secret,
            port,
            udp_port,
        } if self_test => {
            let address = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, port));
            let udp_address = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, udp_port));
            let file_res = std::fs::File::open(secret);
            let file = denied(file_res);
            let tcp_res =
                std::net::TcpStream::connect_timeout(&address, std::time::Duration::from_secs(1));
            let tcp = tcp_res.as_ref().is_err_and(|e| {
                matches!(
                    e.kind(),
                    io::ErrorKind::PermissionDenied | io::ErrorKind::TimedOut
                )
            });
            let udp_res = std::net::UdpSocket::bind((std::net::Ipv4Addr::LOCALHOST, 0))
                .and_then(|s| s.send_to(b"probe", udp_address));
            let udp = denied(udp_res);
            #[cfg(windows)]
            let child = std::process::Command::new("cmd.exe")
                .args(["/d", "/c", "exit", "0"])
                .status();
            #[cfg(unix)]
            let child = std::process::Command::new("/bin/sh")
                .args(["-c", "exit 0"])
                .status();
            // Windows reports ERROR_NOT_ENOUGH_QUOTA at the job's active-process limit.
            #[cfg(windows)]
            let quota = child
                .as_ref()
                .is_err_and(|e| e.raw_os_error() == Some(1816));
            #[cfg(not(windows))]
            let quota = false;
            emit(
                &mut out,
                &serde_json::to_vec(
                    &json!({"file":file, "tcp":tcp, "udp":udp, "child":quota || denied(child)}),
                )?,
            )
        }
        Request::Stall { spin } if self_test => {
            emit(&mut out, br#"{"status":"STALLING"}"#)?;
            if spin {
                loop {
                    std::hint::spin_loop();
                }
            }
            loop {
                std::thread::sleep(std::time::Duration::from_secs(60));
            }
        }
        _ => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "self-test disabled",
        )),
    }
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("media worker: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
