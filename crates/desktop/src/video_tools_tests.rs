use super::*;
use bindiggity_engine::media::playback::{AudioOutput, OutputContainer, VideoOutput};
use std::fs::File;
use std::process::Command;
use std::sync::Arc;

const TIMEOUT: Duration = Duration::from_secs(30);

/// `BINDIGGITY_TEST_FFMPEG`, or the system's FFmpeg, makes the samples. CI sets the variable, so
/// there a missing tool fails the test.
fn ffmpeg() -> Option<PathBuf> {
    let required = std::env::var_os("BINDIGGITY_TEST_FFMPEG").map(PathBuf::from);
    if let Some(path) = &required {
        assert!(path.is_file(), "{} is missing", path.display());
    }
    let found = required.or_else(|| Some(PathBuf::from("/usr/bin/ffmpeg")).filter(|p| p.is_file()));
    if found.is_none() {
        eprintln!("NOT RUN: FFmpeg is not installed");
    }
    found
}

/// The program that runs in the sandbox: the small build that ships when
/// `BINDIGGITY_TEST_SHIPPED_FFMPEG` names it, or else the one that makes the samples.
fn confined(ffmpeg: &Path) -> PathBuf {
    std::env::var_os("BINDIGGITY_TEST_SHIPPED_FFMPEG").map_or_else(|| ffmpeg.into(), PathBuf::from)
}

fn tools(ffmpeg: &Path, samples: &Samples) -> VideoTools {
    VideoTools::new(&worker(), &confined(ffmpeg), &samples.0).unwrap()
}

fn worker() -> PathBuf {
    std::env::current_exe()
        .unwrap()
        .parent()
        .and_then(Path::parent)
        .unwrap()
        .join(format!(
            "bindiggity-media-worker{}",
            std::env::consts::EXE_SUFFIX
        ))
}

struct Samples(PathBuf);
impl Samples {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!("bindiggity_{label}_{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    /// Ten seconds of a test picture and a tone, with a picture that decodes alone every 2 s.
    fn make(&self, ffmpeg: &Path, name: &str, codecs: &[&str]) -> PathBuf {
        let path = self.0.join(name);
        let status = Command::new(ffmpeg)
            .args(["-v", "error", "-y"])
            .args(["-f", "lavfi", "-i", "testsrc=size=320x180:rate=25"])
            .args(["-f", "lavfi", "-i", "sine=frequency=440"])
            .args(["-t", "10", "-g", "50", "-pix_fmt", "yuv420p"])
            .args(codecs)
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
        path
    }
}
impl Drop for Samples {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn memory(path: &Path) -> MediaInput {
    MediaInput::Memory(Arc::new(std::fs::read(path).unwrap()))
}

fn collect(tools: &VideoTools, input: &MediaInput, recipe: StreamRecipe, start: u64) -> Vec<u8> {
    let RunningStream { mut output, stop } = tools.stream(input, recipe, start).unwrap();
    let mut bytes = Vec::new();
    output.read_to_end(&mut bytes).unwrap();
    drop(stop);
    bytes
}

#[test]
fn samples_are_inspected_seeked_and_repackaged_in_the_sandbox() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let samples = Samples::new("video_seek");
    let tools = tools(&ffmpeg, &samples);
    assert!(tools.describe().starts_with("FFmpeg "));

    let avc = ["-c:v", "mpeg4", "-c:a", "aac"];
    let indexed = samples.make(&ffmpeg, "indexed.mkv", &avc);
    // Its index is at the end, so it can only be read by seeking.
    let index_last = samples.make(&ffmpeg, "index_last.mp4", &avc);
    let unindexed = samples.make(&ffmpeg, "unindexed.ts", &avc);
    for (input, slack) in [
        (memory(&indexed), 0),
        (MediaInput::File(File::open(&indexed).unwrap()), 0),
        (memory(&index_last), 0),
        (MediaInput::File(File::open(&index_last).unwrap()), 0),
        (memory(&unindexed), 100),
    ] {
        let info = tools.inspect(&input, TIMEOUT).unwrap();
        let duration = info.duration_ms.unwrap();
        assert!((9_900..=10_200).contains(&duration), "{duration}");
        assert_eq!(info.audio_codec.as_deref(), Some("aac"));
        let video = info.video.as_ref().unwrap();
        assert_eq!((video.width, video.height), (320, 180));

        for (at, keyframe) in [(0, 0), (1_900, 0), (4_500, 4_000), (9_900, 8_000)] {
            let found = tools.keyframe_before(&input, &info, at, TIMEOUT).unwrap();
            assert!(found <= at + slack, "{found} is after {at}");
            assert!(found.abs_diff(keyframe) <= 100, "{at}: {found}");
            // Asking for the position that was found must find it again.
            let again = tools
                .keyframe_before(&input, &info, found, TIMEOUT)
                .unwrap();
            assert_eq!(again, found);
        }

        let recipe = StreamRecipe {
            container: OutputContainer::Mp4,
            video: VideoOutput::Copy,
            audio: AudioOutput::CopyAac,
        };
        let all = collect(&tools, &input, recipe, 0);
        assert_eq!(&all[4..8], b"ftyp");
        let start = tools
            .keyframe_before(&input, &info, 8_500, TIMEOUT)
            .unwrap();
        let rest = collect(&tools, &input, recipe, start);
        let rest = MediaInput::Memory(Arc::new(rest));
        let rest = tools.inspect(&rest, TIMEOUT).unwrap();
        let left = rest.duration_ms.unwrap();
        assert!((1_700..=2_500).contains(&left), "{left}");
    }
}

#[test]
fn a_conversion_plays_from_the_exact_position_and_ends_when_dropped() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let samples = Samples::new("video_convert");
    let tools = tools(&ffmpeg, &samples);
    let old = samples.make(&ffmpeg, "old.avi", &["-c:v", "mpeg4", "-c:a", "ac3"]);
    let input = memory(&old);
    let recipe = StreamRecipe {
        container: OutputContainer::Webm,
        video: VideoOutput::Vp9,
        audio: AudioOutput::Opus,
    };
    let converted = MediaInput::Memory(Arc::new(collect(&tools, &input, recipe, 7_000)));
    let info = tools.inspect(&converted, TIMEOUT).unwrap();
    assert_eq!(info.video.unwrap().codec, "vp9");
    assert_eq!(info.audio_codec.as_deref(), Some("opus"));

    let RunningStream { mut output, stop } = tools.stream(&input, recipe, 0).unwrap();
    let mut first = [0; 4];
    output.read_exact(&mut first).unwrap();
    drop(stop);
    let mut rest = Vec::new();
    output.read_to_end(&mut rest).unwrap();
}

#[test]
fn files_that_are_not_video_are_refused() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let samples = Samples::new("video_refused");
    let tools = tools(&ffmpeg, &samples);
    // A playlist must not make the worker open anything else.
    let playlist = b"#EXTM3U\n#EXTINF:1,\nfile:///etc/passwd\n#EXT-X-ENDLIST\n".to_vec();
    for bytes in [vec![], vec![0x55; 100_000], playlist] {
        let result = tools.inspect(&MediaInput::Memory(Arc::new(bytes)), TIMEOUT);
        assert!(result.map_or(true, |info| info.video.is_none()));
    }
}

#[test]
fn reports_are_read_defensively() {
    let info = parse_report(
        br#"{"streams":[
            {"codec_type":"video","codec_name":"mjpeg","disposition":{"attached_pic":1}},
            {"codec_type":"video","codec_name":"h264","width":640,"height":480,"pix_fmt":"yuv420p"},
            {"codec_type":"audio","codec_name":"aac"}],
          "format":{"format_name":"mpegts","start_time":"1.400000"}}"#,
    )
    .unwrap();
    assert_eq!(info.video.unwrap().codec, "h264");
    assert_eq!((info.start_ms, info.duration_ms), (1_400, None));
    assert_eq!(parse_report(b"{}"), None);
    assert_eq!(parse_report(b"not json"), None);
    assert_eq!(
        parse_pictures(b"0.083,K__\nN/A,__\n2.0001,___\n"),
        [(83, true), (2_001, false)]
    );
}

#[cfg(windows)]
#[test]
fn a_confined_tool_reads_its_input_and_no_path() {
    use crate::worker_broker::platform::{Limits, start_confined};
    let Some(ffmpeg) = ffmpeg() else { return };
    let samples = Samples::new("video_path");
    let sample = samples.make(&ffmpeg, "a sample.mp4", &["-c:v", "mpeg4", "-c:a", "aac"]);
    let ffprobe = confined(&ffmpeg).with_file_name("ffprobe.exe");
    let formats = |url: &str| {
        let (_process, mut output) = start_confined(
            &ffprobe,
            &format!("ffprobe -v quiet -show_entries format=format_name -of csv=p=0 \"{url}\""),
            File::open(&sample).unwrap().into(),
            Limits {
                cpu_seconds: 20,
                memory_bytes: 1 << 30,
            },
            |_| Ok(()),
        )
        .unwrap();
        let mut report = String::new();
        output.read_to_string(&mut report).unwrap();
        report
    };
    assert!(formats("fd:").contains("mp4"));
    assert_eq!(formats(sample.to_str().unwrap()), "");
}
