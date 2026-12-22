//! FFmpeg and ffprobe behind the media worker's sandbox (`MRC-020`, `MRC-022`).

use crate::worker_broker::platform::{Launcher, Process};
use crate::worker_broker::status;
use bindiggity_contracts::ContractError;
use bindiggity_engine::media::playback::{
    MediaInfo, MediaInput, PlaybackEngine, RunningStream, StreamRecipe, VideoInfo,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::FromRawFd;
use std::path::{Path, PathBuf};
use std::process::{ChildStdout, Stdio};
use std::sync::mpsc;
use std::time::Duration;

const START_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_REPORT_BYTES: u64 = 1024 * 1024;
/// How far back to look for a picture that decodes by itself when the container has no index.
const KEYFRAME_SEARCH_MS: i64 = 60_000;

pub struct VideoTools {
    launcher: Launcher,
    ffmpeg: PathBuf,
    ffprobe: PathBuf,
    description: String,
}

fn unavailable(err: io::Error) -> ContractError {
    ContractError::MandatorySandboxUnavailable(err.to_string())
}

/// Runs `read` on its own thread and ends the worker when it takes too long.
fn before_deadline<T: Send + 'static>(
    process: Process,
    timeout: Duration,
    read: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<(Process, T)> {
    let (tx, rx) = mpsc::sync_channel(1);
    let reader = std::thread::spawn(move || {
        let _ = tx.send(read());
    });
    let result = rx.recv_timeout(timeout);
    if result.is_err() {
        drop(process);
        let _ = reader.join();
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "video worker deadline",
        ));
    }
    Ok((process, result.expect("checked above")?))
}

/// A sealed, anonymous copy of the bytes that can be opened and seeked like a file.
fn memory_file(bytes: &[u8]) -> io::Result<File> {
    // SAFETY: the name is NUL-terminated; on success this owns the new descriptor.
    let mut file = unsafe {
        let fd = libc::memfd_create(
            c"media".as_ptr(),
            libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
        );
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        File::from_raw_fd(fd)
    };
    file.write_all(bytes)?;
    let seals = libc::F_SEAL_WRITE | libc::F_SEAL_GROW | libc::F_SEAL_SHRINK | libc::F_SEAL_SEAL;
    // SAFETY: scalar arguments on a descriptor owned by `file`.
    if unsafe {
        libc::fcntl(
            std::os::fd::AsRawFd::as_raw_fd(&file),
            libc::F_ADD_SEALS,
            seals,
        )
    } < 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(file)
}

fn descriptor(input: &MediaInput) -> io::Result<Stdio> {
    Ok(match input {
        MediaInput::Memory(bytes) => memory_file(bytes)?.into(),
        MediaInput::File(file) => file.try_clone()?.into(),
    })
}

fn milliseconds(seconds: &str) -> Option<i64> {
    let value: f64 = seconds.trim().parse().ok()?;
    // Rounded up, so that asking for this position again does not find the picture before it.
    let ms = (value * 1000.0 - 1e-6).ceil();
    (ms.is_finite() && ms.abs() < 1e15).then_some(ms as i64)
}

#[derive(Deserialize)]
struct Report {
    #[serde(default)]
    streams: Vec<ReportStream>,
    format: Option<ReportFormat>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ReportStream {
    codec_type: String,
    codec_name: String,
    width: u32,
    height: u32,
    pix_fmt: String,
    disposition: std::collections::HashMap<String, u8>,
}

#[derive(Deserialize)]
struct ReportFormat {
    format_name: String,
    start_time: Option<String>,
    duration: Option<String>,
}

fn parse_report(report: &[u8]) -> Option<MediaInfo> {
    let report: Report = serde_json::from_slice(report).ok()?;
    let format = report.format?;
    let mut info = MediaInfo {
        container: format.format_name,
        duration_ms: format
            .duration
            .as_deref()
            .and_then(milliseconds)
            .and_then(|ms| u64::try_from(ms).ok())
            .filter(|ms| *ms > 0),
        start_ms: format
            .start_time
            .as_deref()
            .and_then(milliseconds)
            .unwrap_or(0),
        ..Default::default()
    };
    for stream in report.streams {
        let cover = stream.disposition.get("attached_pic") == Some(&1);
        match stream.codec_type.as_str() {
            "video" if !cover && info.video.is_none() => {
                info.video = Some(VideoInfo {
                    codec: stream.codec_name,
                    width: stream.width,
                    height: stream.height,
                    pixel_format: stream.pix_fmt,
                });
            }
            "audio" if info.audio_codec.is_none() => info.audio_codec = Some(stream.codec_name),
            _ => {}
        }
    }
    Some(info)
}

/// `(position in ms, decodes by itself)` per line of the picture list.
fn parse_pictures(list: &[u8]) -> Vec<(i64, bool)> {
    String::from_utf8_lossy(list)
        .lines()
        .filter_map(|line| {
            let mut fields = line.split(',');
            let at = milliseconds(fields.next()?)?;
            Some((at, fields.next()?.contains('K')))
        })
        .collect()
}

impl VideoTools {
    /// Checks that both tools start inside the sandbox.
    pub fn new(worker: &Path, ffmpeg: &Path) -> io::Result<Self> {
        let ffmpeg = ffmpeg.canonicalize()?;
        let mut tools = Self {
            launcher: Launcher::new(worker.canonicalize()?)?,
            ffprobe: ffmpeg.with_file_name("ffprobe").canonicalize()?,
            ffmpeg,
            description: String::new(),
        };
        for tool in [&tools.ffprobe, &tools.ffmpeg] {
            let report = tools.report(tool, &json!({"op":"version"}), Stdio::null())?;
            let report = String::from_utf8_lossy(&report);
            let mut words = report.split_whitespace();
            let (Some(_), Some("version"), Some(version)) =
                (words.next(), words.next(), words.next())
            else {
                return Err(io::Error::other("FFmpeg did not start in the sandbox"));
            };
            let description = format!("FFmpeg {version}");
            tools.description = description;
        }
        Ok(tools)
    }

    fn start(&self, tool: &Path, job: &Value, input: Stdio) -> io::Result<(Process, ChildStdout)> {
        let (process, mut output) = self.launcher.tool(tool, job, input)?;
        before_deadline(process, START_TIMEOUT, move || {
            status(&mut output, "SANDBOX_READY")?;
            Ok(output)
        })
    }

    fn report(&self, tool: &Path, job: &Value, input: Stdio) -> io::Result<Vec<u8>> {
        self.report_within(tool, job, input, START_TIMEOUT)
    }

    fn report_within(
        &self,
        tool: &Path,
        job: &Value,
        input: Stdio,
        timeout: Duration,
    ) -> io::Result<Vec<u8>> {
        let (process, output) = self.start(tool, job, input)?;
        let (_, report) = before_deadline(process, timeout, move || {
            let mut report = Vec::new();
            output.take(MAX_REPORT_BYTES).read_to_end(&mut report)?;
            Ok(report)
        })?;
        Ok(report)
    }
}

impl PlaybackEngine for VideoTools {
    fn describe(&self) -> &str {
        &self.description
    }

    fn inspect(&self, input: &MediaInput, timeout: Duration) -> Result<MediaInfo, ContractError> {
        let report = descriptor(input)
            .and_then(|input| {
                self.report_within(&self.ffprobe, &json!({"op":"inspect"}), input, timeout)
            })
            .map_err(unavailable)?;
        parse_report(&report)
            .ok_or_else(|| ContractError::InvalidQuery("not a readable video file".into()))
    }

    fn keyframe_before(
        &self,
        input: &MediaInput,
        info: &MediaInfo,
        at_ms: u64,
        timeout: Duration,
    ) -> Result<u64, ContractError> {
        let target = i64::try_from(at_ms)
            .unwrap_or(i64::MAX / 2)
            .saturating_add(info.start_ms);
        let list = |from_ms: i64, to_ms: Option<i64>| {
            descriptor(input)
                .and_then(|input| {
                    self.report_within(
                        &self.ffprobe,
                        &json!({"op":"pictures","from_ms":from_ms,"to_ms":to_ms}),
                        input,
                        timeout,
                    )
                })
                .map(|report| parse_pictures(&report))
                .map_err(unavailable)
        };
        // An indexed container goes straight to the right picture. Others land near it.
        let direct = list(target, None)?
            .first()
            .filter(|(at, key)| *key && *at <= target)
            .map(|(at, _)| *at);
        let found = match direct {
            Some(at) => Some(at),
            None => list(target - KEYFRAME_SEARCH_MS, Some(target))?
                .into_iter()
                .filter(|(at, key)| *key && *at <= target)
                .map(|(at, _)| at)
                .max()
                // The sound may begin a little before the first picture.
                .or((target - KEYFRAME_SEARCH_MS <= info.start_ms).then_some(info.start_ms)),
        };
        found
            .map(|at| u64::try_from(at - info.start_ms).unwrap_or(0))
            .ok_or_else(|| ContractError::InvalidQuery("no seek point near this position".into()))
    }

    fn stream(
        &self,
        input: &MediaInput,
        recipe: StreamRecipe,
        start_ms: u64,
    ) -> Result<RunningStream, ContractError> {
        let mut job = json!(recipe);
        job["op"] = json!("stream");
        job["start_ms"] = json!(start_ms);
        let (process, output) = descriptor(input)
            .and_then(|input| self.start(&self.ffmpeg, &job, input))
            .map_err(unavailable)?;
        Ok(RunningStream {
            output: Box::new(output),
            stop: Box::new(process),
        })
    }
}

#[cfg(test)]
#[path = "video_tools_tests.rs"]
mod tests;
