//! What FFmpeg or ffprobe is asked to do with its standard input. Every argument is built here
//! from a typed job, so no file name, address or option comes from media or from a request.
//!
//! On Linux the media worker builds them after it confined itself, and then becomes the tool.
//! Windows cannot replace a process, so there the broker starts the tool confined.

use serde::Deserialize;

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
    /// One small JPEG of the first video stream.
    Still {
        skip_ms: u64,
        /// Looks only at pictures that decode by themselves, which is quick and spans more time.
        key_pictures: bool,
    },
    Stream {
        container: Container,
        video: Video,
        audio: Audio,
        start_ms: u64,
    },
}

/// Fits a picture in 512 by 512 square pixels without enlarging it. `thumbnail` keeps every
/// candidate in memory, so the scaling comes first.
const STILL_SIZE: &str = "scale=\
w=max(2\\,trunc(min(512\\,max(iw*sar\\,ih))*min(1\\,dar)/2)*2):\
h=max(2\\,trunc(min(512\\,max(iw*sar\\,ih))*min(1\\,1/dar)/2)*2)";

/// Standard input, opened so that it can be seeked. FFmpeg before 6.0 has no `fd:` protocol.
#[cfg(not(windows))]
const INPUT: &str = "/proc/self/fd/0";
#[cfg(not(windows))]
const PROTOCOLS: &str = "file,pipe";
#[cfg(windows)]
const INPUT: &str = "fd:";
#[cfg(windows)]
const PROTOCOLS: &str = "fd,pipe";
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

/// Address space on Linux and committed memory on Windows, for every job.
pub const MEMORY_BYTES: u64 = 3 * 1024 * 1024 * 1024;

impl Job {
    /// Processor time that the job may use.
    pub fn cpu_seconds(self) -> u64 {
        match self {
            Self::Version | Self::Inspect | Self::Pictures { .. } | Self::Still { .. } => 20,
            Self::Stream { video, audio, .. } if video == Video::Vp9 || audio == Audio::Opus => {
                12 * 60 * 60
            }
            Self::Stream { .. } => 30 * 60,
        }
    }

    pub fn arguments(self) -> Vec<String> {
        let mut args: Vec<String> = Vec::new();
        let mut add = |list: &[&str]| args.extend(list.iter().map(|arg| arg.to_string()));
        let input = [
            "-protocol_whitelist",
            PROTOCOLS,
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
                    "format=format_name,start_time,duration:stream=codec_type,codec_name,width,height,pix_fmt,has_b_frames:stream_disposition=attached_pic",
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
                    "packet=pts_time,dts_time,flags",
                    "-of",
                    "csv=p=0",
                    INPUT,
                ]);
            }
            Self::Still {
                skip_ms,
                key_pictures,
            } => {
                add(&["-nostdin", "-v", "quiet"]);
                add(&input);
                // The end of a partly fetched file is half a picture.
                add(&["-fflags", "+discardcorrupt", "-threads", "4"]);
                if key_pictures {
                    add(&["-skip_frame", "nokey"]);
                }
                // Even a seek to zero can skip the first pictures.
                if skip_ms > 0 {
                    let skip = seconds(i64::try_from(skip_ms).unwrap_or(i64::MAX));
                    add(&["-ss", &skip]);
                }
                let candidates = if key_pictures { 8 } else { 150 };
                let filter = format!("{STILL_SIZE},thumbnail=n={candidates}");
                add(&["-i", INPUT, "-map", "0:V:0", "-vf", &filter]);
                add(&["-frames:v", "1", "-map_metadata", "-1"]);
                add(&["-c:v", "mjpeg", "-pix_fmt", "yuvj420p", "-q:v", "4"]);
                add(&["-f", "mjpeg", "pipe:1"]);
            }
            Self::Stream {
                container,
                video,
                audio,
                start_ms,
            } => {
                add(&["-nostdin", "-v", "quiet"]);
                add(&input);
                // Even a seek to zero makes AVI and FLV files with B-frames skip their first pictures.
                if start_ms > 0 {
                    let start = seconds(i64::try_from(start_ms).unwrap_or(i64::MAX));
                    add(&["-ss", &start]);
                }
                add(&["-i", INPUT, "-map", "0:V:0"]);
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
                if matches!(audio, Audio::Copy | Audio::CopyAac) {
                    // Sound from before the start would put the picture behind the reported position.
                    add(&["-copypriorss:a", "0"]);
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
}
