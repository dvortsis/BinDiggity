//! Runs FFmpeg or ffprobe on standard input. The broker names the job; the arguments are built
//! here, after the process confined itself, so no file name, address or option comes from media
//! or from a request.

use crate::linux::{self, Limits};
use serde::Deserialize;
use std::io;
use std::os::unix::process::CommandExt;
use std::process::Command;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Container {
    Mp4,
    Webm,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Video {
    Copy,
    CopyHevc,
    Vp9,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Audio {
    None,
    Copy,
    /// AAC from a transport stream carries its settings in every packet; MP4 wants them once.
    CopyAac,
    Opus,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Job {
    Version,
    Inspect,
    /// Lists pictures of the first video stream in a period of its own clock.
    Pictures {
        from_ms: i64,
        /// Only the first one when absent.
        to_ms: Option<i64>,
    },
    Stream {
        container: Container,
        video: Video,
        audio: Audio,
        start_ms: u64,
    },
}

const INPUT: &str = "/proc/self/fd/0";
/// Demuxers that read one self-contained file. Playlists and lists of files are not among them.
const FORMATS: &str =
    "mov,mp4,m4a,3gp,3g2,mj2,matroska,webm,avi,mpegts,mpeg,mpegvideo,asf,flv,ogg,rm";

fn seconds(ms: i64) -> String {
    format!(
        "{}{}.{:03}",
        if ms < 0 { "-" } else { "" },
        ms.abs() / 1000,
        ms.abs() % 1000
    )
}

impl Job {
    pub fn limits(self) -> &'static Limits {
        match self {
            Self::Version | Self::Inspect | Self::Pictures { .. } => &linux::INSPECT,
            Self::Stream { video, audio, .. } if video == Video::Vp9 || audio == Audio::Opus => {
                &linux::CONVERT
            }
            Self::Stream { .. } => &linux::REPACKAGE,
        }
    }

    fn arguments(self) -> Vec<String> {
        let mut args: Vec<String> = Vec::new();
        let mut add = |list: &[&str]| args.extend(list.iter().map(|arg| arg.to_string()));
        let input = [
            "-protocol_whitelist",
            "file,pipe",
            "-format_whitelist",
            FORMATS,
            "-probesize",
            "20M",
            "-analyzeduration",
            "20M",
        ];
        match self {
            Self::Version => add(&["-version"]),
            Self::Inspect => {
                add(&["-v", "quiet"]);
                add(&input);
                add(&[
                    "-show_entries",
                    "format=format_name,start_time,duration:stream=codec_type,codec_name,width,height,pix_fmt:stream_disposition=attached_pic",
                    "-of",
                    "json",
                    INPUT,
                ]);
            }
            Self::Pictures { from_ms, to_ms } => {
                let interval = match to_ms {
                    Some(to) => format!("{}%{}", seconds(from_ms), seconds(to)),
                    None => format!("{}%+#1", seconds(from_ms)),
                };
                add(&["-v", "quiet"]);
                add(&input);
                add(&[
                    "-select_streams",
                    "V:0",
                    "-read_intervals",
                    &interval,
                    "-show_entries",
                    "packet=pts_time,flags",
                    "-of",
                    "csv=p=0",
                    INPUT,
                ]);
            }
            Self::Stream {
                container,
                video,
                audio,
                start_ms,
            } => {
                add(&["-nostdin", "-v", "quiet"]);
                add(&input);
                let start = seconds(i64::try_from(start_ms).unwrap_or(i64::MAX));
                add(&["-ss", &start, "-i", INPUT, "-map", "0:V:0"]);
                if audio != Audio::None {
                    add(&["-map", "0:a:0"]);
                }
                match video {
                    Video::Copy => add(&["-c:v", "copy"]),
                    Video::CopyHevc => add(&["-c:v", "copy", "-tag:v", "hvc1"]),
                    Video::Vp9 => add(&[
                        "-c:v",
                        "libvpx-vp9",
                        "-vf",
                        "scale=-2:min(720\\,trunc(ih/2)*2)",
                        "-pix_fmt",
                        "yuv420p",
                        "-fpsmax",
                        "30",
                        "-deadline",
                        "realtime",
                        "-cpu-used",
                        "8",
                        "-row-mt",
                        "1",
                        "-threads",
                        "4",
                        "-b:v",
                        "2500k",
                        "-maxrate",
                        "4000k",
                        "-bufsize",
                        "5000k",
                        "-g",
                        "120",
                    ]),
                }
                match audio {
                    Audio::None => {}
                    Audio::Copy => add(&["-c:a", "copy"]),
                    Audio::CopyAac => add(&["-c:a", "copy", "-bsf:a", "aac_adtstoasc"]),
                    Audio::Opus => add(&["-c:a", "libopus", "-b:a", "128k", "-ac", "2"]),
                }
                add(&["-sn", "-dn", "-map_metadata", "-1", "-map_chapters", "-1"]);
                add(&[
                    "-avoid_negative_ts",
                    "make_zero",
                    "-max_muxing_queue_size",
                    "1024",
                ]);
                match container {
                    Container::Mp4 => add(&[
                        "-movflags",
                        "frag_keyframe+delay_moov+default_base_moof",
                        "-frag_duration",
                        "1000000",
                        "-f",
                        "mp4",
                    ]),
                    Container::Webm => add(&["-cluster_time_limit", "1000", "-f", "webm"]),
                }
                add(&["pipe:1"]);
            }
        }
        args
    }

    /// Replaces this process with the tool. Returns only when that failed.
    pub fn exec(self, tool: &std::path::Path) -> io::Error {
        Command::new(tool).args(self.arguments()).env_clear().exec()
    }
}
