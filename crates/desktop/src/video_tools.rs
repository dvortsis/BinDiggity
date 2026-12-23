//! FFmpeg and ffprobe behind the media worker's sandbox (`MRC-020`, `MRC-022`).

use crate::worker_broker::platform::Process;
use bindiggity_contracts::ContractError;
use bindiggity_engine::media::playback::{
    MediaInfo, MediaInput, PlaybackEngine, RunningStream, StreamRecipe, SubtitleTrack, VideoInfo,
    VideoOutput,
};
use bindiggity_engine::media::subtitles::{clean_language, clean_tag};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

#[cfg(target_os = "linux")]
#[path = "video_tools_linux.rs"]
mod platform;
#[cfg(windows)]
#[path = "video_tools_windows.rs"]
mod platform;

const START_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_REPORT_BYTES: u64 = 1024 * 1024;
const MAX_SUBTITLES: usize = 64;
const MAX_SUBTITLE_BYTES: u64 = 4 * 1024 * 1024;
/// How far back to look for a picture that decodes by itself when the container has no index.
const KEYFRAME_SEARCH_MS: i64 = 60_000;
/// FFmpeg looks this much earlier than asked (3/23 s) when pictures are stored out of order.
const REORDERED_SEEK_LEAD_MS: u64 = 131;

pub struct VideoTools {
    runner: platform::Runner,
    ffmpeg: PathBuf,
    ffprobe: PathBuf,
    description: String,
    /// The formats that this FFmpeg can decode, by the names that ffprobe reports.
    decoders: HashSet<String>,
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
    index: u32,
    codec_type: String,
    codec_name: String,
    width: u32,
    height: u32,
    pix_fmt: String,
    has_b_frames: u32,
    disposition: HashMap<String, u8>,
    tags: ReportTags,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ReportTags {
    language: String,
    title: String,
}

#[derive(Deserialize)]
struct ReportFormat {
    format_name: String,
    start_time: Option<String>,
    duration: Option<String>,
}

/// The names on lines such as ` D.V.LS h264   H.264 / AVC`, where `D` means that it decodes.
fn parse_codecs(list: &[u8]) -> HashSet<String> {
    String::from_utf8_lossy(list)
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let decodes = words.next().filter(|flags| flags.len() == 6)?;
            let name = words.next().filter(|name| *name != "=")?;
            decodes.starts_with('D').then(|| name.to_owned())
        })
        .collect()
}

fn parse_report(report: &[u8], decoders: &HashSet<String>) -> Option<MediaInfo> {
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
        let is = |mark: &str| stream.disposition.get(mark) == Some(&1);
        let cover = is("attached_pic");
        match stream.codec_type.as_str() {
            "video" if !cover && info.video.is_none() => {
                info.video = Some(VideoInfo {
                    decodes: decoders.contains(&stream.codec_name),
                    codec: stream.codec_name,
                    width: stream.width,
                    height: stream.height,
                    pixel_format: stream.pix_fmt,
                    reordered: stream.has_b_frames > 0,
                });
            }
            "audio" if info.audio_codec.is_none() => {
                info.audio_decodes = decoders.contains(&stream.codec_name);
                info.audio_codec = Some(stream.codec_name);
            }
            "subtitle" if info.subtitles.len() < MAX_SUBTITLES => {
                info.subtitles.push(SubtitleTrack {
                    stream: stream.index,
                    default: is("default"),
                    forced: is("forced"),
                    codec: stream.codec_name,
                    language: clean_language(&stream.tags.language),
                    title: clean_tag(&stream.tags.title),
                });
            }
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
            let shown = milliseconds(fields.next()?);
            // AVI often has only the time at which a picture is decoded.
            let decoded = milliseconds(fields.next()?);
            Some((shown.or(decoded)?, fields.next()?.contains('K')))
        })
        .collect()
}

/// Where FFmpeg has to start so that a copied picture begins at the seek point `start_ms`. In
/// containers whose index it follows, its own lead would end at the seek point before. MP4 has
/// no such lead, and transport streams need it, because they are searched without an index.
fn copy_start(info: &MediaInfo, start_ms: u64) -> u64 {
    let reordered = info.video.as_ref().is_some_and(|video| video.reordered);
    let indexed = info
        .container
        .split(',')
        .any(|name| matches!(name, "matroska" | "avi" | "flv"));
    if start_ms > 0 && reordered && indexed {
        start_ms.saturating_add(REORDERED_SEEK_LEAD_MS)
    } else {
        start_ms
    }
}

impl VideoTools {
    /// Checks that both tools start inside the sandbox. `scratch` is a private directory where
    /// Windows keeps a file from memory while it plays. Linux needs no copy on disk.
    pub fn new(worker: &Path, ffmpeg: &Path, scratch: &Path) -> io::Result<Self> {
        let ffmpeg = ffmpeg.canonicalize()?;
        let mut tools = Self {
            runner: platform::Runner::new(worker, scratch)?,
            ffprobe: ffmpeg
                .with_file_name(format!("ffprobe{}", std::env::consts::EXE_SUFFIX))
                .canonicalize()?,
            ffmpeg,
            description: String::new(),
            decoders: HashSet::new(),
        };
        for tool in [&tools.ffprobe, &tools.ffmpeg] {
            let report = tools.report(
                tool,
                &json!({"op":"version"}),
                None,
                START_TIMEOUT,
                MAX_REPORT_BYTES,
            )?;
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
        tools.decoders = parse_codecs(&tools.report(
            &tools.ffmpeg,
            &json!({"op":"codecs"}),
            None,
            START_TIMEOUT,
            MAX_REPORT_BYTES,
        )?);
        if tools.decoders.is_empty() {
            return Err(io::Error::other("FFmpeg did not list what it can read"));
        }
        Ok(tools)
    }

    fn report(
        &self,
        tool: &Path,
        job: &Value,
        input: Option<&MediaInput>,
        timeout: Duration,
        limit: u64,
    ) -> io::Result<Vec<u8>> {
        let (process, output) = self.runner.start(tool, job, input)?;
        let (_, report) = before_deadline(process, timeout, move || {
            let mut report = Vec::new();
            output.take(limit).read_to_end(&mut report)?;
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
        let report = self
            .report(
                &self.ffprobe,
                &json!({"op":"inspect"}),
                Some(input),
                timeout,
                MAX_REPORT_BYTES,
            )
            .map_err(unavailable)?;
        parse_report(&report, &self.decoders)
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
            self.report(
                &self.ffprobe,
                &json!({"op":"pictures","from_ms":from_ms,"to_ms":to_ms}),
                Some(input),
                timeout,
                MAX_REPORT_BYTES,
            )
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

    fn still(
        &self,
        input: &MediaInput,
        skip_ms: u64,
        key_pictures: bool,
        timeout: Duration,
    ) -> Result<Vec<u8>, ContractError> {
        let job = json!({"op":"still","skip_ms":skip_ms,"key_pictures":key_pictures});
        self.report(&self.ffmpeg, &job, Some(input), timeout, MAX_REPORT_BYTES)
            .map_err(unavailable)
    }

    #[cfg(windows)]
    fn drop_unused_copies(&self) {
        self.runner.drop_unused_copies();
    }

    fn stream(
        &self,
        input: &MediaInput,
        info: &MediaInfo,
        recipe: StreamRecipe,
        start_ms: u64,
    ) -> Result<RunningStream, ContractError> {
        let mut job = json!(recipe);
        job["op"] = json!("stream");
        job["start_ms"] = json!(match recipe.video {
            VideoOutput::Vp9 => start_ms,
            VideoOutput::Copy | VideoOutput::CopyHevc => copy_start(info, start_ms),
        });
        let (process, output) = self
            .runner
            .start(&self.ffmpeg, &job, Some(input))
            .map_err(unavailable)?;
        Ok(RunningStream {
            output: Box::new(output),
            stop: Box::new(process),
        })
    }

    fn subtitles(
        &self,
        input: &MediaInput,
        stream: Option<u32>,
        timeout: Duration,
    ) -> Result<Vec<u8>, ContractError> {
        let job = json!({"op":"subtitles","stream":stream});
        let mut text = self
            .report(&self.ffmpeg, &job, Some(input), timeout, MAX_SUBTITLE_BYTES)
            .map_err(unavailable)?;
        if text.len() as u64 == MAX_SUBTITLE_BYTES {
            // Cut short, so the last cue is not complete.
            let end = text.windows(2).rposition(|pair| pair == b"\n\n");
            text.truncate(end.map_or(0, |at| at + 2));
        }
        if !text.starts_with(b"WEBVTT") {
            return Err(ContractError::InvalidQuery(
                "these subtitles could not be read".into(),
            ));
        }
        Ok(text)
    }
}

#[cfg(test)]
#[path = "video_tools_tests.rs"]
mod tests;
