//! Choosing how a video is played (`MRC-020` to `MRC-022`).
//!
//! The browser plays what it can directly. Otherwise a [`PlaybackEngine`] repackages the streams
//! without re-encoding, or converts them when the user allowed that. Engines run in a confined
//! worker: they get one already authorised file as input and return bytes, nothing else.

use super::MediaCoordinator;
use crate::catalog::SqliteCatalog;
use crate::retrieval::MAX_IN_MEMORY_RETRIEVE_BYTES;
use bindiggity_contracts::{ContractError, FileId};
use serde::{Deserialize, Serialize};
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
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct VideoInfo {
    pub codec: String,
    pub width: u32,
    pub height: u32,
    pub pixel_format: String,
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
    /// The one conversion profile: VP9, at most 720 lines and 30 pictures a second.
    Vp9,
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
    /// A copied picture starts exactly at `start_ms` when [`Self::keyframe_before`] reported it.
    fn stream(
        &self,
        input: &MediaInput,
        info: &MediaInfo,
        recipe: StreamRecipe,
        start_ms: u64,
    ) -> Result<RunningStream, ContractError>;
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

/// Picks the least work that this browser can play. `codecs` are the ones it reported, and
/// `direct_failed` says that it already failed to play the file as it is.
pub fn choose(info: &MediaInfo, codecs: &[&str], direct_failed: bool) -> Playback {
    let Some(video) = &info.video else {
        return Playback::Unsupported("No video was found in this file.");
    };
    let plays = |codec: &str| codecs.contains(&codec);
    // Browsers decode only the common 8-bit form of H.264.
    let video_plays = plays(&video.codec)
        && (video.codec != "h264" || matches!(video.pixel_format.as_str(), "yuv420p" | "yuvj420p"));
    let audio = info.audio_codec.as_deref();
    let audio_plays = audio.is_none_or(plays);
    let fits = |videos: &[&str], audios: &[&str]| {
        videos.contains(&video.codec.as_str()) && audio.is_none_or(|codec| audios.contains(&codec))
    };
    // WebM is a subset of Matroska, and the probe reports both under one name.
    let browser_container = info.container.split(',').any(|name| match name {
        "mp4" | "ogg" => true,
        "matroska" => fits(&WEBM_VIDEO, &WEBM_AUDIO),
        _ => false,
    });
    if !direct_failed && browser_container && video_plays && audio_plays {
        return Playback::Direct;
    }
    if u64::from(video.width) * u64::from(video.height) > MAX_PIXELS {
        return Playback::Unsupported("The picture is too large to convert.");
    }
    let copy = if video.codec == "hevc" {
        VideoOutput::CopyHevc
    } else {
        VideoOutput::Copy
    };
    let audio_copy = match audio {
        None => AudioOutput::None,
        Some("aac") => AudioOutput::CopyAac,
        Some(_) => AudioOutput::Copy,
    };
    if video_plays && audio_plays {
        let container = if fits(&WEBM_VIDEO, &WEBM_AUDIO) {
            Some(OutputContainer::Webm)
        } else if fits(&MP4_VIDEO, &MP4_AUDIO) {
            Some(OutputContainer::Mp4)
        } else {
            None
        };
        if let Some(container) = container {
            return Playback::Generated(StreamRecipe {
                container,
                video: copy,
                audio: audio_copy,
            });
        }
    }
    let opus = if audio.is_some() {
        AudioOutput::Opus
    } else {
        AudioOutput::None
    };
    if opus == AudioOutput::Opus && !plays("opus") {
        return Playback::Unsupported("This browser cannot play the converted sound.");
    }
    if video_plays {
        return Playback::Generated(StreamRecipe {
            container: if MP4_VIDEO.contains(&video.codec.as_str()) {
                OutputContainer::Mp4
            } else {
                OutputContainer::Webm
            },
            video: copy,
            audio: opus,
        });
    }
    if !plays("vp9") {
        return Playback::Unsupported("This browser cannot play the converted video.");
    }
    Playback::Generated(StreamRecipe {
        container: OutputContainer::Webm,
        video: VideoOutput::Vp9,
        audio: match audio {
            Some(codec) if plays(codec) && WEBM_AUDIO.contains(&codec) => AudioOutput::Copy,
            _ => opus,
        },
    })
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
        let size = self
            .catalog
            .get_file_segments(file_id)?
            .iter()
            .map(|segment| segment.range_end)
            .max()
            .unwrap_or(0);
        if size > MAX_IN_MEMORY_RETRIEVE_BYTES {
            return Ok(None);
        }
        self.get_or_retrieve(file_id)
            .await
            .map(|bytes| Some(MediaInput::Memory(bytes)))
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
                reordered: false,
            }),
            audio_codec: audio.map(Into::into),
            ..Default::default()
        }
    }

    fn recipe(container: OutputContainer, video: VideoOutput, audio: AudioOutput) -> Playback {
        Playback::Generated(StreamRecipe {
            container,
            video,
            audio,
        })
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
            assert_eq!(choose(&info, &CHROME, direct_failed), expected, "{info:?}");
        }
        assert_eq!(
            choose(&info(mkv, "hevc", Some("aac")), &["hevc", "aac"], false),
            recipe(Mp4, V::CopyHevc, A::CopyAac)
        );
    }

    #[test]
    fn what_cannot_play_is_named_instead_of_tried() {
        let mut ten_bit = info("matroska", "h264", Some("aac"));
        ten_bit.video.as_mut().unwrap().pixel_format = "yuv420p10le".into();
        assert!(matches!(
            choose(&ten_bit, &CHROME, false),
            Playback::Generated(recipe) if recipe.video == VideoOutput::Vp9
        ));
        assert!(matches!(
            choose(&ten_bit, &["h264", "aac"], false),
            Playback::Unsupported(_)
        ));
        let mut huge = info("avi", "mpeg4", None);
        huge.video.as_mut().unwrap().width = 60_000;
        assert!(matches!(
            choose(&huge, &CHROME, false),
            Playback::Unsupported(_)
        ));
        assert!(matches!(
            choose(&MediaInfo::default(), &CHROME, false),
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
        };
        assert!(policy.allows(&recipe));
        recipe.audio = AudioOutput::Opus;
        assert!(!policy.allows(&recipe));
    }
}
