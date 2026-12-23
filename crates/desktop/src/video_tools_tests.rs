use super::*;
use bindiggity_engine::media::playback::{AudioOutput, OutputContainer, Quality, VideoOutput};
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

fn memory_text(text: &str) -> MediaInput {
    MediaInput::Memory(Arc::new(text.as_bytes().to_vec()))
}

fn collect(tools: &VideoTools, input: &MediaInput, recipe: StreamRecipe, start: u64) -> Vec<u8> {
    let info = tools.inspect(input, TIMEOUT).unwrap();
    let RunningStream { mut output, stop } = tools.stream(input, &info, recipe, start).unwrap();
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
            quality: Quality::P720,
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

/// FFmpeg seeks earlier when pictures are stored out of order, which moved a copied stream to the
/// seek point before the reported one.
#[test]
fn a_copied_stream_starts_at_the_reported_picture() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let samples = Samples::new("video_start");
    let tools = tools(&ffmpeg, &samples);
    for (name, codecs) in [
        ("plain.mkv", ["-bf", "0", "-c:v", "mpeg4", "-c:a", "aac"]),
        (
            "reordered.mkv",
            ["-bf", "2", "-c:v", "mpeg4", "-c:a", "aac"],
        ),
        (
            "reordered.mp4",
            ["-bf", "2", "-c:v", "mpeg4", "-c:a", "aac"],
        ),
        ("reordered.ts", ["-bf", "2", "-c:v", "mpeg4", "-c:a", "aac"]),
        (
            "reordered.avi",
            ["-bf", "2", "-c:v", "mpeg4", "-c:a", "aac"],
        ),
    ] {
        let input = memory(&samples.make(&ffmpeg, name, &codecs));
        let info = tools.inspect(&input, TIMEOUT).unwrap();
        assert_eq!(
            info.video.as_ref().unwrap().reordered,
            name != "plain.mkv",
            "{name}"
        );
        let duration = info.duration_ms.unwrap();
        for audio in [AudioOutput::CopyAac, AudioOutput::Opus] {
            let recipe = StreamRecipe {
                container: OutputContainer::Mp4,
                video: VideoOutput::Copy,
                audio,
                quality: Quality::P720,
            };
            for at in [0, 4_500, 8_500] {
                let start = match at {
                    0 => 0,
                    _ => tools.keyframe_before(&input, &info, at, TIMEOUT).unwrap(),
                };
                let rest = collect(&tools, &input, recipe, start);
                let rest = tools
                    .inspect(&MediaInput::Memory(Arc::new(rest)), TIMEOUT)
                    .unwrap();
                let end = start + rest.duration_ms.unwrap();
                assert!(
                    end.abs_diff(duration) <= 250,
                    "{name} from {start} ms ends at {end} ms, not {duration}"
                );
            }
        }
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
        quality: Quality::P720,
    };
    let converted = MediaInput::Memory(Arc::new(collect(&tools, &input, recipe, 7_000)));
    let info = tools.inspect(&converted, TIMEOUT).unwrap();
    assert_eq!(info.video.unwrap().codec, "vp9");
    assert_eq!(info.audio_codec.as_deref(), Some("opus"));

    let info = tools.inspect(&input, TIMEOUT).unwrap();
    let RunningStream { mut output, stop } = tools.stream(&input, &info, recipe, 0).unwrap();
    let mut first = [0; 4];
    output.read_exact(&mut first).unwrap();
    drop(stop);
    let mut rest = Vec::new();
    output.read_to_end(&mut rest).unwrap();
}

#[test]
fn a_smaller_size_gives_a_smaller_picture() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let samples = Samples::new("video_size");
    let tools = tools(&ffmpeg, &samples);
    let large = ["-t", "1", "-s", "854x480", "-c:v", "mpeg4", "-c:a", "aac"];
    let input = memory(&samples.make(&ffmpeg, "large.mp4", &large));
    let recipe = StreamRecipe {
        container: OutputContainer::Webm,
        video: VideoOutput::Vp9,
        audio: AudioOutput::Opus,
        quality: Quality::P360,
    };
    let small = collect(&tools, &input, recipe, 0);
    let small = tools
        .inspect(&MediaInput::Memory(Arc::new(small)), TIMEOUT)
        .unwrap();
    assert_eq!(small.video.unwrap().height, 360);
}

/// Cue times and texts, without the markup that a format may keep.
fn cues(vtt: &[u8]) -> Vec<String> {
    let text = String::from_utf8(vtt.to_vec()).unwrap();
    assert!(text.starts_with("WEBVTT"), "{text}");
    text.lines()
        .filter(|line| !line.is_empty() && !line.starts_with("WEBVTT"))
        .map(Into::into)
        .collect()
}

#[test]
fn text_subtitles_become_webvtt_on_the_clock_of_the_video() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let samples = Samples::new("video_subtitles");
    let tools = tools(&ffmpeg, &samples);
    let srt = "1\n00:00:01,000 --> 00:00:02,500\nFirst line\nsecond line\n\n2\n00:00:07,250 --> 00:00:08,000\nStraße\n";
    let file = samples.0.join("sample.srt");
    std::fs::write(&file, srt).unwrap();
    let expected = [
        "00:01.000 --> 00:02.500",
        "First line",
        "second line",
        "00:07.250 --> 00:08.000",
        "Straße",
    ];
    for (name, codec) in [
        ("subrip.mkv", "srt"),
        ("styled.mkv", "ass"),
        ("web.mkv", "webvtt"),
        ("text.mp4", "mov_text"),
    ] {
        let path = samples.0.join(name);
        let status = Command::new(&ffmpeg)
            .args(["-v", "error", "-y"])
            .args(["-f", "lavfi", "-i", "testsrc=size=320x180:rate=25"])
            .arg("-i")
            .arg(&file)
            .args(["-t", "10", "-c:v", "mpeg4", "-c:s", codec])
            .args(["-metadata:s:s:0", "language=ger"])
            .args(["-metadata:s:s:0", "title=Full text"])
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
        let input = memory(&path);
        let info = tools.inspect(&input, TIMEOUT).unwrap();
        let [track] = &info.subtitles[..] else {
            panic!("{name}: {:?}", info.subtitles)
        };
        assert!(track.is_text(), "{track:?}");
        assert_eq!(track.language.as_deref(), Some("ger"));
        if name.ends_with("mkv") {
            assert_eq!(track.title.as_deref(), Some("Full text"));
        }
        let vtt = tools
            .subtitles(&input, Some(track.stream), TIMEOUT)
            .unwrap();
        assert_eq!(cues(&vtt), expected, "{name}");
    }

    // Subtitle files, as they are posted beside a video.
    let ass = "[Script Info]\nScriptType: v4.00+\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:00:01.00,0:00:02.50,Default,,0,0,0,,{\\an8}First line\\Nsecond line\n";
    let vtt = "WEBVTT\n\n00:01.000 --> 00:02.500\nFirst line\nsecond line\n";
    for (text, lines) in [(srt, 5), (ass, 3), (vtt, 3)] {
        let input = memory_text(text);
        let vtt = tools.subtitles(&input, None, TIMEOUT).unwrap();
        assert_eq!(cues(&vtt), expected[..lines]);
    }
    // Neither a video nor a playlist is a subtitle file.
    let video = memory(&samples.0.join("subrip.mkv"));
    let playlist = memory_text("#EXTM3U\n#EXTINF:1,\nfile:///etc/passwd\n#EXT-X-ENDLIST\n");
    for input in [video, playlist] {
        assert!(tools.subtitles(&input, None, TIMEOUT).is_err());
    }
}

#[test]
fn very_long_subtitles_end_with_a_whole_cue() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let samples = Samples::new("video_long_subtitles");
    let tools = tools(&ffmpeg, &samples);
    let line = "x".repeat(200);
    let mut srt = String::new();
    for n in 0..25_000 {
        let (minute, second) = (n / 60, n % 60);
        srt += &format!(
            "{}\n{:02}:{:02}:{second:02},000 --> {:02}:{:02}:{second:02},900\n{line}\n\n",
            n + 1,
            minute / 60,
            minute % 60,
            minute / 60,
            minute % 60
        );
    }
    let vtt = tools.subtitles(&memory_text(&srt), None, TIMEOUT).unwrap();
    assert!(vtt.len() as u64 <= MAX_SUBTITLE_BYTES);
    assert!(vtt.len() as u64 > MAX_SUBTITLE_BYTES - 1_000);
    assert!(vtt.ends_with(format!("{line}\n\n").as_bytes()));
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
    let decoders = parse_codecs(
        b"Codecs:\n D..... = Decoding supported\n .E.... = Encoding supported\n -------\n \
          ..V..S ffv1    FFmpeg video codec #1\n DEV.LS h264    H.264 (decoders: h264)\n",
    );
    assert_eq!(decoders, HashSet::from(["h264".to_owned()]));
    let info = parse_report(
        br#"{"streams":[
            {"codec_type":"video","codec_name":"mjpeg","disposition":{"attached_pic":1}},
            {"codec_type":"video","codec_name":"h264","width":640,"height":480,"pix_fmt":"yuv420p"},
            {"codec_type":"audio","codec_name":"aac"},
            {"index":3,"codec_type":"subtitle","codec_name":"subrip","disposition":{"forced":1},
             "tags":{"language":"und","title":" \n"}}],
          "format":{"format_name":"mpegts","start_time":"1.400000"}}"#,
        &decoders,
    )
    .unwrap();
    assert_eq!(
        info.subtitles,
        [SubtitleTrack {
            stream: 3,
            codec: "subrip".into(),
            forced: true,
            ..Default::default()
        }]
    );
    let video = info.video.unwrap();
    assert_eq!((video.codec.as_str(), video.decodes), ("h264", true));
    assert_eq!(
        (info.audio_codec.as_deref(), info.audio_decodes),
        (Some("aac"), false)
    );
    assert_eq!((info.start_ms, info.duration_ms), (1_400, None));
    assert_eq!(parse_report(b"{}", &decoders), None);
    assert_eq!(parse_report(b"not json", &decoders), None);
    assert_eq!(
        parse_pictures(b"0.083,0.000,K__\nN/A,N/A,__\n2.0001,N/A,___\nN/A,4.0,K__\n"),
        [(83, true), (2_001, false), (4_000, true)]
    );
}

/// Width, height, and the mean brightness of a part of the picture.
fn picture(bytes: &[u8]) -> (u32, u32, f64) {
    let picture = image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg)
        .unwrap()
        .to_luma8();
    let sum: u64 = picture.iter().map(|&value| u64::from(value)).sum();
    let (width, height) = picture.dimensions();
    (width, height, sum as f64 / f64::from(width * height))
}

/// Twenty seconds that open with four black ones, in every container and codec that matters.
/// Each is read whole and cut short, as after fetching only its start.
#[test]
fn stills_skip_the_opening_and_keep_the_shape_of_the_picture() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let samples = Samples::new("video_still");
    let tools = tools(&ffmpeg, &samples);
    let make = |name: &str, input: &str, output: &str| {
        let status = Command::new(&ffmpeg)
            .current_dir(&samples.0)
            .args(["-v", "error", "-y"])
            .args(input.split(' ').chain(output.split(' ')))
            .arg(name)
            .status()
            .unwrap();
        assert!(status.success(), "{name}");
        samples.0.join(name)
    };
    make(
        "source.mkv",
        "-f lavfi -i color=black:s=640x360:r=10:d=4 -f lavfi -i testsrc2=size=640x360:rate=10:d=16",
        "-filter_complex [0][1]concat=n=2:v=1 -pix_fmt yuv420p -g 20 -c:v mpeg4 -q:v 3",
    );
    const PLAIN: &str = "-i source.mkv";
    const TURNED: &str = "-display_rotation 90 -i source.mkv";
    const HEVC: &str = "-c:v libx265 -preset ultrafast -pix_fmt yuv420p10le \
        -x265-params log-level=error:keyint=20";
    // Television pictures are stored narrower than they are shown.
    const PAL: &str = "-vf scale=720:576,setsar=64/45 -c:v mpeg2video -g 20";
    for (name, input, output, size) in [
        ("plain.mkv", PLAIN, "-c copy", (512, 288)),
        ("plain.avi", PLAIN, "-c copy", (512, 288)),
        ("ten_bit.mkv", PLAIN, HEVC, (512, 288)),
        ("television.ts", PLAIN, PAL, (512, 288)),
        (
            "index_first.mp4",
            PLAIN,
            "-c copy -movflags faststart",
            (512, 288),
        ),
        (
            "turned.mp4",
            TURNED,
            "-c copy -movflags faststart",
            (288, 512),
        ),
    ] {
        let whole = std::fs::read(make(name, input, output)).unwrap();
        let start = whole[..whole.len() * 6 / 10].to_vec();
        for bytes in [whole, start] {
            let input = MediaInput::Memory(Arc::new(bytes));
            for key_pictures in [true, false] {
                let still = tools.still(&input, 5_000, key_pictures, TIMEOUT).unwrap();
                assert!(!still.is_empty(), "{name}, {key_pictures}");
                let (width, height, brightness) = picture(&still);
                assert_eq!((width, height), size, "{name}");
                assert!(brightness > 60.0, "{name}: {brightness}");
            }
        }
    }

    let last = make("index_last.mp4", PLAIN, "-c copy");
    let whole = std::fs::read(&last).unwrap();
    let start = MediaInput::Memory(Arc::new(whole[..whole.len() / 2].to_vec()));
    let whole = MediaInput::File(File::open(&last).unwrap());
    let text = MediaInput::Memory(Arc::new(b"not a video".repeat(1000)));
    for (input, skip_ms, found) in [
        (&whole, 5_000, true),
        (&whole, 60_000, false),
        (&start, 5_000, false),
        (&text, 0, false),
    ] {
        let still = tools.still(input, skip_ms, false, TIMEOUT).unwrap();
        assert_eq!(!still.is_empty(), found, "{skip_ms}");
    }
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
