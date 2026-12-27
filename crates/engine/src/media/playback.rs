//! Choosing how a video is played (`MRC-020` to `MRC-022`).
//!
//! The browser plays what it can directly. Otherwise a [`PlaybackEngine`] repackages the streams
//! without re-encoding, or converts them when the user allowed that. Engines run in a confined
//! worker: they get one already authorised file as input and return bytes, nothing else.

use super::MediaCoordinator;
use crate::catalog::{FileSegmentRef, SqliteCatalog};
use crate::retrieval::MAX_IN_MEMORY_RETRIEVE_BYTES;
use bindiggity_contracts::{ContractError, FileId};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

pub(crate) const POLICY_KEY: &str = "playback_policy";
/// Larger pictures are refused instead of decoded.
const MAX_PIXELS: u64 = 8192 * 4352;

/// One authorised file, handed to the worker as an open descriptor.
pub enum MediaInput {
    Memory(Arc<Vec<u8>>),
    File(std::fs::File),
}

/// What the file's own headers say.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct MediaInfo {
    pub container: String,
    /// `None` when the file does not say, or is cut short.
    pub duration_ms: Option<u64>,
    pub start_ms: i64,
    pub video: Option<VideoInfo>,
    pub audio_codec: Option<String>,
    /// Whether the engine can convert the sound.
    pub audio_decodes: bool,
    pub subtitles: Vec<SubtitleTrack>,
}

/// A subtitle inside a video. The language and title are untrusted text.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct SubtitleTrack {
    pub stream: u32,
    pub codec: String,
    pub language: Option<String>,
    pub title: Option<String>,
    pub default: bool,
    pub forced: bool,
}

const TEXT_SUBTITLES: [&str; 6] = ["subrip", "ass", "ssa", "mov_text", "webvtt", "text"];

impl SubtitleTrack {
    /// Others are pictures, which would have to be drawn into the video.
    pub fn is_text(&self) -> bool {
        TEXT_SUBTITLES.contains(&self.codec.as_str())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct VideoInfo {
    pub codec: String,
    pub width: u32,
    pub height: u32,
    pub pixel_format: String,
    /// Whether the engine can convert the picture.
    pub decodes: bool,
    /// Pictures are stored in another order than they are shown (B-frames).
    pub reordered: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputContainer {
    Mp4,
    Webm,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoOutput {
    Copy,
    /// Copied with the tag that browsers expect for HEVC in MP4.
    CopyHevc,
    /// Converted to VP9 in the size of the recipe, at most 30 pictures a second.
    Vp9,
}

/// The only sizes a video is converted to, largest first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Quality {
    #[default]
    #[serde(rename = "720p")]
    P720,
    #[serde(rename = "480p")]
    P480,
    #[serde(rename = "360p")]
    P360,
}

impl Quality {
    pub const ALL: [Self; 3] = [Self::P720, Self::P480, Self::P360];

    pub fn lines(self) -> u32 {
        match self {
            Self::P720 => 720,
            Self::P480 => 480,
            Self::P360 => 360,
        }
    }
}

/// What the viewer asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Picture {
    /// The least work that plays.
    #[default]
    Auto,
    /// Never converts the picture.
    Original,
    #[serde(untagged)]
    Size(Quality),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioOutput {
    None,
    Copy,
    /// Copied into the form that MP4 needs.
    CopyAac,
    Opus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamRecipe {
    pub container: OutputContainer,
    pub video: VideoOutput,
    pub audio: AudioOutput,
    /// The size of a converted picture, which also sets the rate of converted sound.
    pub quality: Quality,
}

impl StreamRecipe {
    /// Whether anything is decoded and encoded again.
    pub fn converts(&self) -> bool {
        self.video == VideoOutput::Vp9 || self.audio == AudioOutput::Opus
    }

    pub fn mime(&self) -> &'static str {
        match self.container {
            OutputContainer::Mp4 => "video/mp4",
            OutputContainer::Webm => "video/webm",
        }
    }
}

/// A running worker. Dropping `stop` ends the worker, which also ends `output`.
pub struct RunningStream {
    pub output: Box<dyn std::io::Read + Send>,
    pub stop: Box<dyn Send + Sync>,
}

pub trait PlaybackEngine: Send + Sync {
    /// Name and version, for display.
    fn describe(&self) -> &str;
    fn inspect(&self, input: &MediaInput, timeout: Duration) -> Result<MediaInfo, ContractError>;
    /// The start of the last picture at or before `at_ms` that can be decoded by itself.
    fn keyframe_before(
        &self,
        input: &MediaInput,
        info: &MediaInfo,
        at_ms: u64,
        timeout: Duration,
    ) -> Result<u64, ContractError>;
    /// One picture after the first `skip_ms`, as a JPEG of at most 512 by 512. Empty when there
    /// is none. `key_pictures` looks only at pictures that decode by themselves.
    fn still(
        &self,
        input: &MediaInput,
        skip_ms: u64,
        key_pictures: bool,
        timeout: Duration,
    ) -> Result<Vec<u8>, ContractError>;
    /// Deletes what was written to disk for inputs from memory that are gone by now.
    fn drop_unused_copies(&self) {}
    /// A copied picture starts exactly at `start_ms` when [`Self::keyframe_before`] reported it.
    fn stream(
        &self,
        input: &MediaInput,
        info: &MediaInfo,
        recipe: StreamRecipe,
        start_ms: u64,
    ) -> Result<RunningStream, ContractError>;
    /// One text subtitle as WebVTT on the video's own clock. `input` is the video with the number
    /// of the stream, or a subtitle file in UTF-8.
    fn subtitles(
        &self,
        input: &MediaInput,
        stream: Option<u32>,
        timeout: Duration,
    ) -> Result<Vec<u8>, ContractError>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaybackPolicy {
    /// Repackage streams that the browser can play in another container.
    pub remux: bool,
    /// Convert streams that it cannot play. Uses a lot of processor time.
    pub transcode: bool,
}

impl Default for PlaybackPolicy {
    fn default() -> Self {
        Self {
            remux: true,
            transcode: false,
        }
    }
}

impl PlaybackPolicy {
    pub fn load(catalog: &SqliteCatalog) -> Result<Self, ContractError> {
        Ok(crate::settings::read(&*catalog.checkout_reader()?, POLICY_KEY)?.unwrap_or_default())
    }

    pub fn save(&self, catalog: &SqliteCatalog) -> Result<(), ContractError> {
        let json =
            serde_json::to_string(self).map_err(|e| ContractError::Persistence(e.to_string()))?;
        crate::settings::write(&catalog.lock()?.conn, POLICY_KEY, &json)
    }

    pub fn allows(&self, recipe: &StreamRecipe) -> bool {
        if recipe.converts() {
            self.transcode
        } else {
            self.remux
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Playback {
    Direct,
    Generated(StreamRecipe),
    Unsupported(&'static str),
}

const MP4_VIDEO: [&str; 4] = ["h264", "hevc", "av1", "vp9"];
const MP4_AUDIO: [&str; 6] = ["aac", "mp3", "opus", "flac", "ac3", "eac3"];
const WEBM_VIDEO: [&str; 3] = ["vp8", "vp9", "av1"];
const WEBM_AUDIO: [&str; 2] = ["opus", "vorbis"];
const NO_CONVERTED_SOUND: &str = "This browser cannot play the converted sound.";
const UNKNOWN_PICTURE: &str = "BinDiggity cannot read the picture format of this video.";
const UNKNOWN_SOUND: &str = "BinDiggity cannot read the sound format of this video.";

/// Whether the browser can show this picture without converting it.
pub fn picture_plays(info: &MediaInfo, codecs: &[&str]) -> bool {
    // Browsers decode only the common 8-bit form of H.264.
    info.video.as_ref().is_some_and(|video| {
        codecs.contains(&video.codec.as_str())
            && (video.codec != "h264"
                || matches!(video.pixel_format.as_str(), "yuv420p" | "yuvj420p"))
    })
}

/// The conversion sizes that are not larger than the picture itself.
pub fn sizes(info: &MediaInfo, codecs: &[&str]) -> Vec<Quality> {
    let Some(video) = &info.video else {
        return Vec::new();
    };
    let sound = info.audio_codec.is_none() || info.audio_decodes;
    let possible = codecs.contains(&"vp9") && video.decodes && sound && !too_large(video);
    Quality::ALL
        .into_iter()
        .filter(|size| possible && size.lines() <= video.height)
        .collect()
}

fn too_large(video: &VideoInfo) -> bool {
    u64::from(video.width) * u64::from(video.height) > MAX_PIXELS
}

/// Picks the least work that this browser can play and that gives the picture asked for.
/// `codecs` are the ones the browser reported, and `direct_failed` says that it already failed to
/// play the file as it is.
pub fn choose(
    info: &MediaInfo,
    codecs: &[&str],
    direct_failed: bool,
    picture: Picture,
) -> Playback {
    let Some(video) = &info.video else {
        return Playback::Unsupported("No video was found in this file.");
    };
    let plays = |codec: &str| codecs.contains(&codec);
    let video_plays = picture_plays(info, codecs);
    let audio = info.audio_codec.as_deref();
    let audio_plays = audio.is_none_or(plays);
    let fits = |videos: &[&str], audios: &[&str]| {
        videos.contains(&video.codec.as_str()) && audio.is_none_or(|codec| audios.contains(&codec))
    };
    let resize = match picture {
        // A picture that is small enough already stays as it is.
        Picture::Size(quality) if quality.lines() <= video.height => Some(quality),
        _ => None,
    };
    if picture == Picture::Original && !video_plays {
        return Playback::Unsupported("This browser cannot show the original picture.");
    }
    // WebM is a subset of Matroska, and the probe reports both under one name.
    let browser_container = info.container.split(',').any(|name| match name {
        "mp4" | "ogg" => true,
        "matroska" => fits(&WEBM_VIDEO, &WEBM_AUDIO),
        _ => false,
    });
    if resize.is_none() && !direct_failed && browser_container && video_plays && audio_plays {
        return Playback::Direct;
    }
    if too_large(video) {
        return Playback::Unsupported("The picture is too large to convert.");
    }
    let quality = resize.unwrap_or_default();
    let opus = if audio.is_some() {
        AudioOutput::Opus
    } else {
        AudioOutput::None
    };
    if resize.is_none() && video_plays {
        let copy = if video.codec == "hevc" {
            VideoOutput::CopyHevc
        } else {
            VideoOutput::Copy
        };
        let container = if fits(&WEBM_VIDEO, &WEBM_AUDIO) {
            Some(OutputContainer::Webm)
        } else if fits(&MP4_VIDEO, &MP4_AUDIO) {
            Some(OutputContainer::Mp4)
        } else {
            None
        };
        if let Some(container) = container.filter(|_| audio_plays) {
            return Playback::Generated(StreamRecipe {
                container,
                video: copy,
                audio: match audio {
                    None => AudioOutput::None,
                    Some("aac") => AudioOutput::CopyAac,
                    Some(_) => AudioOutput::Copy,
                },
                quality,
            });
        }
        if opus == AudioOutput::Opus && !info.audio_decodes {
            return Playback::Unsupported(UNKNOWN_SOUND);
        }
        if opus == AudioOutput::Opus && !plays("opus") {
            return Playback::Unsupported(NO_CONVERTED_SOUND);
        }
        return Playback::Generated(StreamRecipe {
            container: if MP4_VIDEO.contains(&video.codec.as_str()) {
                OutputContainer::Mp4
            } else {
                OutputContainer::Webm
            },
            video: copy,
            audio: opus,
            quality,
        });
    }
    if !video.decodes {
        return Playback::Unsupported(UNKNOWN_PICTURE);
    }
    if !plays("vp9") {
        return Playback::Unsupported(if codecs.is_empty() {
            "It is not known which formats this browser can play."
        } else {
            "This browser cannot play VP9, the format that videos are converted to."
        });
    }
    let copied = audio.is_some_and(|codec| plays(codec) && WEBM_AUDIO.contains(&codec));
    // A smaller size is for a slow connection, so its sound becomes smaller too.
    let audio = if copied && (quality == Quality::P720 || !plays("opus")) {
        AudioOutput::Copy
    } else {
        opus
    };
    if audio == AudioOutput::Opus && !info.audio_decodes {
        return Playback::Unsupported(UNKNOWN_SOUND);
    }
    if audio == AudioOutput::Opus && !plays("opus") {
        return Playback::Unsupported(NO_CONVERTED_SOUND);
    }
    Playback::Generated(StreamRecipe {
        container: OutputContainer::Webm,
        video: VideoOutput::Vp9,
        audio,
        quality,
    })
}

/// Whether the worker can read a file without a new download.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InputState {
    /// Downloaded, or still in memory.
    Ready,
    /// Small enough to be fetched whole.
    Fetch,
    /// It has to be downloaded first.
    TooLarge,
}

/// About the size of a file, from the posted sizes of its articles. Where each article belongs in
/// the file is known only once it was fetched.
fn size_of(segments: &[FileSegmentRef]) -> u64 {
    let mut posted: HashMap<i64, u64> = HashMap::new();
    for segment in segments {
        let sum = posted.entry(segment.variant_id).or_default();
        *sum = sum.saturating_add(segment.declared_bytes.unwrap_or(0));
    }
    // yEnc makes a file about 3% larger.
    posted.into_values().max().unwrap_or(0) / 100 * 97
}

impl MediaCoordinator {
    pub(super) async fn finished_copy(
        &self,
        file_id: FileId,
    ) -> Result<Option<std::fs::File>, ContractError> {
        let Some(root) = self.storage_root() else {
            return Ok(None);
        };
        let copies = self.finished_copies(file_id)?;
        tokio::task::spawn_blocking(move || {
            for (path, size) in copies {
                if let Some(file) = crate::storage::open_managed_file(&root, &path)?
                    && file.metadata().is_ok_and(|meta| meta.len() == size)
                {
                    return Ok(Some(file));
                }
            }
            Ok(None)
        })
        .await
        .map_err(|e| ContractError::Persistence(e.to_string()))?
    }

    /// Opens one file for the worker: its finished local copy, or else the whole verified file
    /// when it is small enough to hold in memory. `None` when it has to be downloaded first.
    pub async fn open_input(&self, file_id: FileId) -> Result<Option<MediaInput>, ContractError> {
        self.check_access(file_id)?;
        if let Some(file) = self.finished_copy(file_id).await? {
            return Ok(Some(MediaInput::File(file)));
        }
        let size = self.whole_size(file_id)?;
        if size > MAX_IN_MEMORY_RETRIEVE_BYTES {
            return Ok(None);
        }
        self.get_or_retrieve(file_id)
            .await
            .map(|bytes| Some(MediaInput::Memory(bytes)))
    }

    fn whole_size(&self, file_id: FileId) -> Result<u64, ContractError> {
        Ok(size_of(&self.catalog.get_file_segments(file_id)?))
    }

    /// What [`Self::open_input`] would have to do.
    pub fn input_state(&self, file_id: FileId) -> Result<InputState, ContractError> {
        self.check_access(file_id)?;
        Ok(
            if self.is_cached(file_id) || !self.finished_copies(file_id)?.is_empty() {
                InputState::Ready
            } else if self.whole_size(file_id)? > MAX_IN_MEMORY_RETRIEVE_BYTES {
                InputState::TooLarge
            } else {
                InputState::Fetch
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHROME: [&str; 7] = ["h264", "vp8", "vp9", "aac", "mp3", "opus", "vorbis"];

    fn info(container: &str, video: &str, audio: Option<&str>) -> MediaInfo {
        MediaInfo {
            container: container.into(),
            video: Some(VideoInfo {
                codec: video.into(),
                width: 1280,
                height: 720,
                pixel_format: "yuv420p".into(),
                decodes: true,
                reordered: false,
            }),
            audio_codec: audio.map(Into::into),
            audio_decodes: true,
            ..Default::default()
        }
    }

    fn recipe(container: OutputContainer, video: VideoOutput, audio: AudioOutput) -> Playback {
        Playback::Generated(StreamRecipe {
            container,
            video,
            audio,
            quality: Quality::P720,
        })
    }

    #[test]
    fn what_the_engine_cannot_read_is_not_offered_for_conversion() {
        let mkv = "matroska,webm";
        let mut unknown = info(mkv, "ffv1", Some("aac"));
        unknown.video.as_mut().unwrap().decodes = false;
        let choose = |info: &MediaInfo| choose(info, &CHROME, false, Picture::Auto);
        assert_eq!(choose(&unknown), Playback::Unsupported(UNKNOWN_PICTURE));
        assert_eq!(sizes(&unknown, &CHROME), []);

        // A picture that the browser can play itself needs no decoder.
        unknown.video.as_mut().unwrap().codec = "h264".into();
        assert!(matches!(choose(&unknown), Playback::Generated(recipe) if !recipe.converts()));

        for video in ["h264", "mpeg4"] {
            let mut unknown = info(mkv, video, Some("truehd"));
            unknown.audio_decodes = false;
            assert_eq!(choose(&unknown), Playback::Unsupported(UNKNOWN_SOUND));
            assert_eq!(sizes(&unknown, &CHROME), []);
        }
    }

    #[test]
    fn the_size_comes_from_all_articles_of_one_copy() {
        const MIB: u64 = 1024 * 1024;
        // As a crawl stores them: every article starts at zero.
        let segment = |variant_id: i64, part_number: i64| FileSegmentRef {
            segment_id: variant_id * 1000 + part_number,
            message_id: format!("{variant_id}-{part_number}"),
            part_number,
            range_start: 0,
            range_end: MIB,
            variant_id,
            declared_bytes: Some(MIB),
        };
        let twice: Vec<_> = (1..=2)
            .flat_map(|variant| (1..=200).map(move |part| segment(variant, part)))
            .collect();
        let size = size_of(&twice);
        assert!((190 * MIB..200 * MIB).contains(&size), "{size}");
        assert_eq!(size_of(&[]), 0);
    }

    #[test]
    fn the_least_work_that_plays_is_chosen() {
        use AudioOutput as A;
        use OutputContainer::{Mp4, Webm};
        use VideoOutput as V;
        let mp4 = "mov,mp4,m4a,3gp,3g2,mj2";
        let mkv = "matroska,webm";
        for (info, direct_failed, expected) in [
            (info(mp4, "h264", Some("aac")), false, Playback::Direct),
            (
                info(mp4, "h264", Some("aac")),
                true,
                recipe(Mp4, V::Copy, A::CopyAac),
            ),
            (
                info(mkv, "h264", Some("aac")),
                false,
                recipe(Mp4, V::Copy, A::CopyAac),
            ),
            (info(mkv, "vp9", Some("opus")), false, Playback::Direct),
            (
                info(mkv, "vp9", Some("opus")),
                true,
                recipe(Webm, V::Copy, A::Copy),
            ),
            (
                info(mkv, "h264", None),
                false,
                recipe(Mp4, V::Copy, A::None),
            ),
            // Only the sound needs converting.
            (
                info(mkv, "h264", Some("ac3")),
                false,
                recipe(Mp4, V::Copy, A::Opus),
            ),
            (
                info("avi", "mpeg4", Some("mp3")),
                false,
                recipe(Webm, V::Vp9, A::Opus),
            ),
            (
                info(mkv, "hevc", Some("opus")),
                false,
                recipe(Webm, V::Vp9, A::Copy),
            ),
        ] {
            assert_eq!(
                choose(&info, &CHROME, direct_failed, Picture::Auto),
                expected,
                "{info:?}"
            );
        }
        assert_eq!(
            choose(
                &info(mkv, "hevc", Some("aac")),
                &["hevc", "aac"],
                false,
                Picture::Auto
            ),
            recipe(Mp4, V::CopyHevc, A::CopyAac)
        );
    }

    #[test]
    fn a_chosen_size_converts_and_the_original_never_does() {
        use AudioOutput as A;
        let smaller = |info: &MediaInfo, quality| {
            let chosen = choose(info, &CHROME, false, Picture::Size(quality));
            let Playback::Generated(recipe) = chosen else {
                panic!("{chosen:?}")
            };
            assert_eq!(
                (recipe.container, recipe.video, recipe.quality),
                (OutputContainer::Webm, VideoOutput::Vp9, quality)
            );
            recipe.audio
        };
        let mp4 = info("mov,mp4", "h264", Some("aac"));
        assert_eq!(smaller(&mp4, Quality::P480), A::Opus);
        let webm = info("matroska,webm", "vp9", Some("vorbis"));
        assert_eq!(smaller(&webm, Quality::P720), A::Copy);
        assert_eq!(smaller(&webm, Quality::P360), A::Opus);
        let silent = info("mov,mp4", "h264", None);
        assert_eq!(smaller(&silent, Quality::P360), A::None);
        let mut tiny = mp4.clone();
        tiny.video.as_mut().unwrap().height = 240;
        assert_eq!(
            choose(&tiny, &CHROME, false, Picture::Size(Quality::P360)),
            Playback::Direct
        );

        let original = |info: &MediaInfo| choose(info, &CHROME, false, Picture::Original);
        assert_eq!(original(&mp4), Playback::Direct);
        assert_eq!(
            original(&info("matroska", "h264", Some("ac3"))),
            recipe(OutputContainer::Mp4, VideoOutput::Copy, A::Opus)
        );
        assert!(matches!(
            original(&info("avi", "mpeg4", Some("mp3"))),
            Playback::Unsupported(_)
        ));
    }

    #[test]
    fn only_sizes_up_to_the_picture_are_offered() {
        let offered = |height, codecs: &[&str]| {
            let mut info = info("avi", "mpeg4", None);
            info.video.as_mut().unwrap().height = height;
            sizes(&info, codecs)
        };
        assert_eq!(offered(1080, &CHROME), Quality::ALL);
        assert_eq!(offered(576, &CHROME), [Quality::P480, Quality::P360]);
        assert_eq!(offered(240, &CHROME), []);
        assert_eq!(offered(1080, &["h264"]), []);
        assert_eq!(offered(1080, &[]), []);
    }

    #[test]
    fn what_cannot_play_is_named_instead_of_tried() {
        let mut ten_bit = info("matroska", "h264", Some("aac"));
        ten_bit.video.as_mut().unwrap().pixel_format = "yuv420p10le".into();
        assert!(matches!(
            choose(&ten_bit, &CHROME, false, Picture::Auto),
            Playback::Generated(recipe) if recipe.video == VideoOutput::Vp9
        ));
        assert!(matches!(
            choose(&ten_bit, &["h264", "aac"], false, Picture::Auto),
            Playback::Unsupported(_)
        ));
        let mut huge = info("avi", "mpeg4", None);
        huge.video.as_mut().unwrap().width = 60_000;
        assert!(matches!(
            choose(&huge, &CHROME, false, Picture::Auto),
            Playback::Unsupported(_)
        ));
        assert!(matches!(
            choose(&MediaInfo::default(), &CHROME, false, Picture::Auto),
            Playback::Unsupported(_)
        ));
    }

    #[test]
    fn conversion_needs_permission_and_repackaging_does_not() {
        let policy = PlaybackPolicy::default();
        let mut recipe = StreamRecipe {
            container: OutputContainer::Mp4,
            video: VideoOutput::Copy,
            audio: AudioOutput::Copy,
            quality: Quality::P720,
        };
        assert!(policy.allows(&recipe));
        recipe.audio = AudioOutput::Opus;
        assert!(!policy.allows(&recipe));
    }
}
