//! Reads dimensions, duration and codecs from a media container's own header.
//!
//! Input is untrusted. Every read is bounded, every offset is checked, and nothing is decoded.
//! A value that the header does not state stays `None`. Nothing is guessed from the file name.

use serde::{Deserialize, Serialize};
use std::io::{Read, Seek, SeekFrom};

/// Largest index (`moov`) read from an MP4 file. Hours of video stay well below this.
const MAX_MOOV: u64 = 32 * 1024 * 1024;
const MAX_HEAD: u64 = 4 * 1024 * 1024;
const MAX_BOXES: usize = 4096;
const MAX_DIMENSION: u64 = 1 << 20;
/// Ten years. A longer duration means the header is damaged.
const MAX_DURATION_MS: f64 = 315_576_000_000.0;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaFacts {
    pub container: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub duration_ms: Option<u64>,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    /// Thousandths of a frame per second, so 29.97 is stored as 29970.
    pub frame_rate_milli: Option<u32>,
    /// Bits per second across the whole file.
    pub bit_rate: Option<u64>,
    pub audio_sample_rate: Option<u32>,
    pub audio_channels: Option<u32>,
    /// The container and its tracks state clearly different durations.
    #[serde(default)]
    pub duration_conflict: bool,
}

impl MediaFacts {
    fn new(container: &str) -> Self {
        Self {
            container: container.into(),
            ..Default::default()
        }
    }

    fn dimensions(mut self, width: u64, height: u64) -> Self {
        if (1..=MAX_DIMENSION).contains(&width) && (1..=MAX_DIMENSION).contains(&height) {
            self.width = Some(width as u32);
            self.height = Some(height as u32);
        }
        self
    }

    fn duration(&mut self, ms: f64) {
        if ms.is_finite() && ms > 0.0 && ms < MAX_DURATION_MS {
            self.duration_ms = Some(ms.round() as u64);
        }
    }

    fn frame_rate(&mut self, fps: f64) {
        if fps.is_finite() && (0.01..=1000.0).contains(&fps) {
            self.frame_rate_milli = Some((fps * 1000.0).round() as u32);
        }
    }

    fn overall_bit_rate(&mut self, size: u64) {
        if let Some(ms) = self.duration_ms.filter(|&ms| ms > 0) {
            self.bit_rate = u64::try_from(u128::from(size) * 8000 / u128::from(ms))
                .ok()
                .filter(|&rate| rate > 0);
        }
    }
}

fn be(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0, |n, &b| (n << 8) | u64::from(b))
}

fn le(bytes: &[u8]) -> u64 {
    bytes.iter().rev().fold(0, |n, &b| (n << 8) | u64::from(b))
}

fn field(data: &[u8], at: usize, len: usize) -> Option<&[u8]> {
    data.get(at..at.checked_add(len)?)
}

fn be_at(data: &[u8], at: usize, len: usize) -> Option<u64> {
    field(data, at, len).map(be)
}

fn le_at(data: &[u8], at: usize, len: usize) -> Option<u64> {
    field(data, at, len).map(le)
}

fn read_at(source: &mut (impl Read + Seek), at: u64, len: u64) -> Option<Vec<u8>> {
    source.seek(SeekFrom::Start(at)).ok()?;
    let mut data = Vec::new();
    source.take(len).read_to_end(&mut data).ok()?;
    Some(data)
}

/// Returns `None` when the content is not a supported media container.
pub fn probe_media(source: &mut (impl Read + Seek)) -> Option<MediaFacts> {
    let size = source.seek(SeekFrom::End(0)).ok()?;
    let head = read_at(source, 0, 64)?;
    if head.starts_with(b"\x89PNG\r\n\x1a\n") && head.get(12..16) == Some(b"IHDR") {
        return Some(MediaFacts::new("png").dimensions(be_at(&head, 16, 4)?, be_at(&head, 20, 4)?));
    }
    if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") {
        return Some(MediaFacts::new("gif").dimensions(le_at(&head, 6, 2)?, le_at(&head, 8, 2)?));
    }
    if head.starts_with(b"BM") && le_at(&head, 14, 4)? >= 40 {
        // A negative height means the rows are stored top down.
        let side = |at| le_at(&head, at, 4).map(|n| u64::from((n as u32 as i32).unsigned_abs()));
        return Some(MediaFacts::new("bmp").dimensions(side(18)?, side(22)?));
    }
    if head.starts_with(b"\xff\xd8\xff") {
        return jpeg(&read_at(source, 0, MAX_HEAD)?);
    }
    if head.starts_with(b"RIFF") {
        return match head.get(8..12)? {
            b"WEBP" => webp(&head),
            b"AVI " => avi(&read_at(source, 0, MAX_HEAD)?, size),
            _ => None,
        };
    }
    if head.starts_with(b"\x1a\x45\xdf\xa3") {
        return matroska(&read_at(source, 0, MAX_HEAD)?, size);
    }
    if head.get(4..8) == Some(b"ftyp") {
        return mp4(source, &head, size);
    }
    None
}

fn jpeg(data: &[u8]) -> Option<MediaFacts> {
    let mut at = 2;
    for _ in 0..MAX_BOXES {
        // Any number of fill bytes may precede a marker.
        while data.get(at) == Some(&0xff) && data.get(at + 1) == Some(&0xff) {
            at += 1;
        }
        if data.get(at) != Some(&0xff) {
            return None;
        }
        let marker = *data.get(at + 1)?;
        let len = be_at(data, at + 2, 2)? as usize;
        match marker {
            0xc0..=0xcf if !matches!(marker, 0xc4 | 0xc8 | 0xcc) => {
                return Some(
                    MediaFacts::new("jpeg")
                        .dimensions(be_at(data, at + 7, 2)?, be_at(data, at + 5, 2)?),
                );
            }
            0xd9 | 0xda => return None,
            _ if len < 2 => return None,
            _ => at += 2 + len,
        }
    }
    None
}

fn webp(head: &[u8]) -> Option<MediaFacts> {
    let (width, height) = match head.get(12..16)? {
        b"VP8 " if head.get(23..26) == Some(b"\x9d\x01\x2a") => {
            (le_at(head, 26, 2)? & 0x3fff, le_at(head, 28, 2)? & 0x3fff)
        }
        b"VP8L" if head.get(20) == Some(&0x2f) => {
            let bits = le_at(head, 21, 4)?;
            ((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1)
        }
        b"VP8X" => (le_at(head, 24, 3)? + 1, le_at(head, 27, 3)? + 1),
        _ => return None,
    };
    Some(MediaFacts::new("webp").dimensions(width, height))
}

/// Child boxes as `(type, payload)`. Stops at the first box that does not fit.
fn boxes(mut data: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    let mut left = MAX_BOXES;
    std::iter::from_fn(move || {
        left = left.checked_sub(1)?;
        let kind = field(data, 4, 4)?;
        let (header, len) = match be_at(data, 0, 4)? {
            0 => (8, data.len()),
            1 => (16, usize::try_from(be_at(data, 8, 8)?).ok()?),
            n => (8, n as usize),
        };
        let payload = data.get(header..len)?;
        data = &data[len..];
        Some((kind, payload))
    })
}

fn child<'a>(data: &'a [u8], path: &[&[u8; 4]]) -> Option<&'a [u8]> {
    path.iter().try_fold(data, |data, name| {
        boxes(data)
            .find(|(kind, _)| kind == name)
            .map(|(_, payload)| payload)
    })
}

/// Duration in milliseconds from an `mvhd` or `mdhd` box.
fn box_duration(data: &[u8]) -> Option<f64> {
    let (scale, duration) = if data.first()? == &1 {
        (be_at(data, 20, 4)?, be_at(data, 24, 8)?)
    } else {
        (be_at(data, 12, 4)?, be_at(data, 16, 4)?)
    };
    let unknown = duration == 0 || duration == u64::from(u32::MAX) || duration == u64::MAX;
    (scale > 0 && !unknown).then(|| duration as f64 * 1000.0 / scale as f64)
}

fn codec_name(fourcc: &[u8]) -> Option<String> {
    let known = match fourcc {
        b"avc1" | b"avc3" | b"H264" | b"h264" | b"X264" | b"x264" => "h264",
        b"hvc1" | b"hev1" | b"HEVC" | b"hevc" => "hevc",
        b"av01" | b"AV01" => "av1",
        b"vp08" | b"VP80" => "vp8",
        b"vp09" | b"VP90" => "vp9",
        b"mp4v" | b"XVID" | b"xvid" | b"DIVX" | b"divx" | b"DX50" | b"FMP4" => "mpeg4",
        b"MJPG" | b"mjpg" | b"jpeg" => "mjpeg",
        b"mp4a" => "aac",
        b"ac-3" => "ac3",
        b"ec-3" => "eac3",
        b"Opus" => "opus",
        b"fLaC" => "flac",
        b".mp3" => "mp3",
        b"alac" => "alac",
        _ => "",
    };
    if !known.is_empty() {
        return Some(known.into());
    }
    let text = std::str::from_utf8(fourcc)
        .ok()?
        .trim()
        .to_ascii_lowercase();
    (!text.is_empty() && text.bytes().all(|b| b.is_ascii_graphic())).then_some(text)
}

fn mp4(source: &mut (impl Read + Seek), head: &[u8], size: u64) -> Option<MediaFacts> {
    let mut at = 0u64;
    let mut moov = None;
    for _ in 0..MAX_BOXES {
        let header = read_at(source, at, 16)?;
        let Some(kind) = field(&header, 4, 4) else {
            break;
        };
        let (skip, len) = match be_at(&header, 0, 4)? {
            0 => (8, size.checked_sub(at)?),
            1 => (16, be_at(&header, 8, 8)?),
            n => (8, n),
        };
        if len < skip || at.checked_add(len)? > size {
            break;
        }
        if kind == b"moov" {
            if len > MAX_MOOV {
                return None;
            }
            moov = Some(read_at(source, at + skip, len - skip)?);
            break;
        }
        at += len;
    }
    let moov = moov?;
    let mut facts = MediaFacts::new(if head.get(8..12) == Some(b"qt  ") {
        "mov"
    } else {
        "mp4"
    });
    let movie_ms = child(&moov, &[b"mvhd"]).and_then(box_duration);
    let mut longest_track: Option<f64> = None;
    for (_, track) in boxes(&moov).filter(|(kind, _)| kind == b"trak") {
        let Some(mdia) = child(track, &[b"mdia"]) else {
            continue;
        };
        let handler = child(mdia, &[b"hdlr"]).and_then(|h| field(h, 8, 4));
        let track_ms = child(mdia, &[b"mdhd"]).and_then(box_duration);
        let entry =
            child(mdia, &[b"minf", b"stbl", b"stsd"]).and_then(|stsd| boxes(stsd.get(8..)?).next());
        match (handler, entry) {
            (Some(b"vide"), Some((codec, entry))) if facts.video_codec.is_none() => {
                facts.video_codec = codec_name(codec);
                if let (Some(w), Some(h)) = (be_at(entry, 24, 2), be_at(entry, 26, 2)) {
                    facts = facts.dimensions(w, h);
                }
                let frames = child(mdia, &[b"minf", b"stbl", b"stts"]).and_then(|stts| {
                    let count = (be_at(stts, 4, 4)? as usize).min(stts.len() / 8);
                    (0..count)
                        .map(|i| be_at(stts, 8 + i * 8, 4))
                        .try_fold(0u64, |sum, n| sum.checked_add(n?))
                });
                if let (Some(frames), Some(ms)) = (frames, track_ms) {
                    facts.frame_rate(frames as f64 * 1000.0 / ms);
                }
            }
            (Some(b"soun"), Some((codec, entry))) if facts.audio_codec.is_none() => {
                facts.audio_codec = codec_name(codec);
                facts.audio_channels = be_at(entry, 16, 2).filter(|&n| n > 0).map(|n| n as u32);
                facts.audio_sample_rate = be_at(entry, 24, 2).filter(|&n| n > 0).map(|n| n as u32);
            }
            _ => continue,
        }
        if let Some(ms) = track_ms {
            longest_track = Some(longest_track.map_or(ms, |longest| longest.max(ms)));
        }
    }
    if let (Some(movie), Some(track)) = (movie_ms, longest_track) {
        let gap = (movie - track).abs();
        facts.duration_conflict = gap > 1000.0 && gap > movie.max(track) * 0.1;
    }
    if let Some(ms) = movie_ms.or(longest_track) {
        facts.duration(ms);
    }
    facts.overall_bit_rate(size);
    Some(facts)
}

/// One EBML element: `(id, payload, bytes consumed)`. An unknown size runs to the end.
fn ebml(data: &[u8]) -> Option<(u32, &[u8], usize)> {
    let id_len = data.first()?.leading_zeros() as usize + 1;
    if id_len > 4 {
        return None;
    }
    let id = be_at(data, 0, id_len)? as u32;
    let first = *data.get(id_len)?;
    let size_len = first.leading_zeros() as usize + 1;
    if size_len > 8 {
        return None;
    }
    let mask = (1u64 << (7 * size_len)) - 1;
    let size = be_at(data, id_len, size_len)? & mask;
    let start = id_len + size_len;
    // The file may continue past the part that was read.
    let end = if size == mask {
        data.len()
    } else {
        start
            .saturating_add(usize::try_from(size).unwrap_or(usize::MAX))
            .min(data.len())
    };
    Some((id, data.get(start..end)?, end))
}

fn elements(mut data: &[u8]) -> impl Iterator<Item = (u32, &[u8])> {
    let mut left = MAX_BOXES;
    std::iter::from_fn(move || {
        left = left.checked_sub(1)?;
        let (id, payload, used) = ebml(data)?;
        data = &data[used..];
        Some((id, payload))
    })
}

fn uint(data: &[u8]) -> Option<u64> {
    (data.len() <= 8).then(|| be(data))
}

fn float(data: &[u8]) -> Option<f64> {
    match data.len() {
        4 => Some(f64::from(f32::from_bits(be(data) as u32))),
        8 => Some(f64::from_bits(be(data))),
        _ => None,
    }
}

fn matroska(data: &[u8], size: u64) -> Option<MediaFacts> {
    const SEGMENT: u32 = 0x1853_8067;
    const INFO: u32 = 0x1549_A966;
    const TRACKS: u32 = 0x1654_AE6B;
    const CLUSTER: u32 = 0x1F43_B675;
    let mut top = elements(data);
    let (_, header) = top.next()?;
    let doc_type = elements(header).find(|(id, _)| *id == 0x4282)?.1;
    let mut facts = MediaFacts::new(match doc_type {
        b"webm" => "webm",
        b"matroska" => "mkv",
        _ => return None,
    });
    let segment = top.find(|(id, _)| *id == SEGMENT)?.1;
    for (id, payload) in elements(segment).take_while(|(id, _)| *id != CLUSTER) {
        match id {
            INFO => {
                let (mut scale, mut ticks) = (1_000_000, None);
                for (id, value) in elements(payload) {
                    match id {
                        0x2A_D7B1 => scale = uint(value)?,
                        0x4489 => ticks = float(value),
                        _ => {}
                    }
                }
                if let Some(ticks) = ticks {
                    facts.duration(ticks * scale as f64 / 1_000_000.0);
                }
            }
            TRACKS => {
                for (_, track) in elements(payload).filter(|(id, _)| *id == 0xAE) {
                    facts = matroska_track(facts, track);
                }
            }
            _ => {}
        }
    }
    facts.overall_bit_rate(size);
    Some(facts)
}

fn matroska_track(mut facts: MediaFacts, track: &[u8]) -> MediaFacts {
    let find = |wanted| {
        elements(track)
            .find(|(id, _)| *id == wanted)
            .map(|(_, v)| v)
    };
    let codec = find(0x86).and_then(|id| {
        let id = std::str::from_utf8(id).ok()?.trim_end_matches('\0');
        let name = match id {
            "V_MPEG4/ISO/AVC" => "h264",
            "V_MPEGH/ISO/HEVC" => "hevc",
            "V_MPEG4/ISO/ASP" | "V_MPEG4/ISO/SP" => "mpeg4",
            "A_MPEG/L3" => "mp3",
            _ if id.starts_with("A_AAC") => "aac",
            _ if id.starts_with("A_DTS") => "dts",
            _ if id.starts_with("A_PCM") => "pcm",
            _ => id.get(2..)?,
        };
        (name.len() <= 32 && name.bytes().all(|b| b.is_ascii_graphic()))
            .then(|| name.to_ascii_lowercase())
    });
    match find(0x83).and_then(uint) {
        Some(1) if facts.video_codec.is_none() => {
            facts.video_codec = codec;
            if let Some(ns) = find(0x23_E383).and_then(uint).filter(|&ns| ns > 0) {
                facts.frame_rate(1e9 / ns as f64);
            }
            let side = |wanted| {
                elements(find(0xE0)?)
                    .find(|(id, _)| *id == wanted)
                    .and_then(|(_, v)| uint(v))
            };
            if let (Some(w), Some(h)) = (side(0xB0), side(0xBA)) {
                facts = facts.dimensions(w, h);
            }
        }
        Some(2) if facts.audio_codec.is_none() => {
            facts.audio_codec = codec;
            for (id, value) in find(0xE1).into_iter().flat_map(elements) {
                match id {
                    0xB5 => {
                        facts.audio_sample_rate = float(value)
                            .filter(|hz| (1.0..=10_000_000.0).contains(hz))
                            .map(|hz| hz.round() as u32);
                    }
                    0x9F => {
                        facts.audio_channels = uint(value)
                            .filter(|n| (1..=1024).contains(n))
                            .map(|n| n as u32);
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
    facts
}

/// RIFF chunks as `(id, payload)`.
fn chunks(mut data: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    let mut left = MAX_BOXES;
    std::iter::from_fn(move || {
        left = left.checked_sub(1)?;
        let id = field(data, 0, 4)?;
        let len = le_at(data, 4, 4)? as usize;
        let payload = data.get(8..)?;
        let payload = &payload[..len.min(payload.len())];
        data = data.get(8 + len + (len & 1)..).unwrap_or_default();
        Some((id, payload))
    })
}

fn avi(data: &[u8], size: u64) -> Option<MediaFacts> {
    let list = |data, name: &'static [u8]| {
        chunks(data)
            .filter(move |(id, payload)| *id == b"LIST" && payload.starts_with(name))
            .map(|(_, payload)| &payload[4..])
    };
    let header = list(data.get(12..)?, b"hdrl").next()?;
    let main = chunks(header).find(|(id, _)| id == b"avih")?.1;
    let mut facts = MediaFacts::new("avi").dimensions(le_at(main, 32, 4)?, le_at(main, 36, 4)?);
    let (frame_us, frames) = (le_at(main, 0, 4)?, le_at(main, 16, 4)?);
    if frame_us > 0 {
        facts.frame_rate(1e6 / frame_us as f64);
        facts.duration(frames as f64 * frame_us as f64 / 1000.0);
    }
    for stream in list(header, b"strl") {
        let find = |name: &[u8]| chunks(stream).find(|(id, _)| *id == name).map(|(_, v)| v);
        let (Some(info), Some(format)) = (find(b"strh"), find(b"strf")) else {
            continue;
        };
        match info.get(..4) {
            Some(b"vids") if facts.video_codec.is_none() => {
                facts.video_codec = field(format, 16, 4).and_then(codec_name);
            }
            Some(b"auds") if facts.audio_codec.is_none() => {
                facts.audio_codec = le_at(format, 0, 2).map(|tag| {
                    match tag {
                        1 => "pcm",
                        0x55 => "mp3",
                        0xff => "aac",
                        0x2000 => "ac3",
                        0x2001 => "dts",
                        _ => return format!("wave-{tag:04x}"),
                    }
                    .into()
                });
                facts.audio_channels = le_at(format, 2, 2).filter(|&n| n > 0).map(|n| n as u32);
                facts.audio_sample_rate = le_at(format, 4, 4)
                    .filter(|n| (1..=10_000_000).contains(n))
                    .map(|n| n as u32);
            }
            _ => {}
        }
    }
    facts.overall_bit_rate(size);
    Some(facts)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Cursor;

    fn probe(data: &[u8]) -> Option<MediaFacts> {
        probe_media(&mut Cursor::new(data))
    }

    fn mp4_box(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut out = (payload.len() as u32 + 8).to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(payload);
        out
    }

    fn timing(scale: u32, duration: u32) -> Vec<u8> {
        let mut out = vec![0; 12];
        out.extend(scale.to_be_bytes());
        out.extend(duration.to_be_bytes());
        out
    }

    fn track(handler: &[u8; 4], ms: u32, codec: &[u8; 4], entry: &[u8], frames: u32) -> Vec<u8> {
        let mut hdlr = vec![0; 8];
        hdlr.extend_from_slice(handler);
        let mut stsd = vec![0, 0, 0, 0, 0, 0, 0, 1];
        stsd.extend(mp4_box(codec, entry));
        let mut stts = vec![0, 0, 0, 0, 0, 0, 0, 1];
        stts.extend(frames.to_be_bytes());
        stts.extend(40u32.to_be_bytes());
        let stbl = mp4_box(
            b"stbl",
            &[mp4_box(b"stsd", &stsd), mp4_box(b"stts", &stts)].concat(),
        );
        let mdia = [
            mp4_box(b"mdhd", &timing(1000, ms)),
            mp4_box(b"hdlr", &hdlr),
            mp4_box(b"minf", &stbl),
        ]
        .concat();
        mp4_box(b"trak", &mp4_box(b"mdia", &mdia))
    }

    /// A video whose index follows its data, as most cameras write it.
    pub(crate) fn sample_mp4(movie_ms: u32, track_ms: u32) -> Vec<u8> {
        let mut video = vec![0; 70];
        video[24..26].copy_from_slice(&1920u16.to_be_bytes());
        video[26..28].copy_from_slice(&1080u16.to_be_bytes());
        let mut audio = vec![0; 28];
        audio[16..18].copy_from_slice(&2u16.to_be_bytes());
        audio[24..26].copy_from_slice(&48000u16.to_be_bytes());
        let moov = [
            mp4_box(b"mvhd", &timing(1000, movie_ms)),
            track(b"vide", track_ms, b"avc1", &video, track_ms / 40),
            track(b"soun", track_ms, b"mp4a", &audio, 1),
        ]
        .concat();
        [
            mp4_box(b"ftyp", b"isom\0\0\0\0"),
            mp4_box(b"mdat", &[0; 100_000]),
            mp4_box(b"moov", &moov),
        ]
        .concat()
    }

    fn element(id: &[u8], payload: &[u8]) -> Vec<u8> {
        let mut out = id.to_vec();
        out.extend((payload.len() as u32 | 0x1000_0000).to_be_bytes());
        out.extend_from_slice(payload);
        out
    }

    fn sample_webm() -> Vec<u8> {
        let info = [
            element(&[0x2A, 0xD7, 0xB1], &1_000_000u32.to_be_bytes()),
            element(&[0x44, 0x89], &12_500f64.to_be_bytes()),
        ]
        .concat();
        let video = [
            element(&[0xB0], &1280u16.to_be_bytes()),
            element(&[0xBA], &720u16.to_be_bytes()),
        ]
        .concat();
        let audio = [
            element(&[0xB5], &44_100f32.to_be_bytes()),
            element(&[0x9F], &[6]),
        ]
        .concat();
        let tracks = [
            element(
                &[0xAE],
                &[
                    element(&[0x83], &[1]),
                    element(&[0x86], b"V_VP9"),
                    element(&[0x23, 0xE3, 0x83], &33_366_667u32.to_be_bytes()),
                    element(&[0xE0], &video),
                ]
                .concat(),
            ),
            element(
                &[0xAE],
                &[
                    element(&[0x83], &[2]),
                    element(&[0x86], b"A_OPUS"),
                    element(&[0xE1], &audio),
                ]
                .concat(),
            ),
        ]
        .concat();
        let segment = [
            element(&[0x15, 0x49, 0xA9, 0x66], &info),
            element(&[0x16, 0x54, 0xAE, 0x6B], &tracks),
            element(&[0x1F, 0x43, 0xB6, 0x75], &[0; 50]),
        ]
        .concat();
        let mut out = element(&[0x1A, 0x45, 0xDF, 0xA3], &element(&[0x42, 0x82], b"webm"));
        // A live recording leaves the segment size unknown.
        out.extend([
            0x18, 0x53, 0x80, 0x67, 0x01, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        ]);
        out.extend(segment);
        out
    }

    fn sample_avi() -> Vec<u8> {
        let chunk =
            |id: &[u8], data: &[u8]| [id, &(data.len() as u32).to_le_bytes(), data].concat();
        let mut avih = vec![0; 56];
        avih[..4].copy_from_slice(&40_000u32.to_le_bytes());
        avih[16..20].copy_from_slice(&250u32.to_le_bytes());
        avih[32..36].copy_from_slice(&640u32.to_le_bytes());
        avih[36..40].copy_from_slice(&480u32.to_le_bytes());
        let mut video = vec![0; 40];
        video[16..20].copy_from_slice(b"XVID");
        let mut audio = vec![0; 18];
        audio[..2].copy_from_slice(&0x55u16.to_le_bytes());
        audio[2..4].copy_from_slice(&2u16.to_le_bytes());
        audio[4..8].copy_from_slice(&44_100u32.to_le_bytes());
        let stream = |kind: &[u8], format: &[u8]| {
            let mut strh = kind.to_vec();
            strh.resize(56, 0);
            let body = [
                &b"strl"[..],
                &chunk(b"strh", &strh),
                &chunk(b"strf", format),
            ]
            .concat();
            chunk(b"LIST", &body)
        };
        let hdrl = [
            &b"hdrl"[..],
            &chunk(b"avih", &avih),
            &stream(b"vids", &video),
            &stream(b"auds", &audio),
        ]
        .concat();
        chunk(b"RIFF", &[&b"AVI "[..], &chunk(b"LIST", &hdrl)].concat())
    }

    #[test]
    fn reads_image_dimensions() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend([0, 0, 2, 0, 0, 0, 1, 0]);
        let jpeg = [
            &b"\xff\xd8\xff\xe0\0\x04ab\xff\xff\xc2\0\x0b\x08"[..],
            &[0x01, 0x00, 0x02, 0x00, 3, 0, 0, 0],
        ]
        .concat();
        let gif = b"GIF89a\0\x02\0\x01rest".to_vec();
        let mut webp = b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0\0\0\0\0".to_vec();
        webp.extend([0xff, 0x01, 0, 0xff, 0, 0]);
        for (name, data) in [("png", png), ("jpeg", jpeg), ("gif", gif), ("webp", webp)] {
            let facts = probe(&data).unwrap_or_else(|| panic!("{name}"));
            assert_eq!(facts.container, name);
            assert_eq!(
                (facts.width, facts.height),
                (Some(512), Some(256)),
                "{name}"
            );
            assert_eq!(facts.duration_ms, None);
        }
    }

    #[test]
    fn reads_an_mp4_whose_index_is_last() {
        let data = sample_mp4(10_000, 10_000);
        let facts = probe(&data).unwrap();
        assert_eq!(
            facts,
            MediaFacts {
                container: "mp4".into(),
                width: Some(1920),
                height: Some(1080),
                duration_ms: Some(10_000),
                video_codec: Some("h264".into()),
                audio_codec: Some("aac".into()),
                frame_rate_milli: Some(25_000),
                bit_rate: Some(data.len() as u64 * 8 / 10),
                audio_sample_rate: Some(48_000),
                audio_channels: Some(2),
                duration_conflict: false,
            }
        );
        assert!(
            probe(&sample_mp4(60_000, 10_000))
                .unwrap()
                .duration_conflict
        );
    }

    #[test]
    fn reads_webm_and_avi() {
        let facts = probe(&sample_webm()).unwrap();
        assert_eq!(facts.container, "webm");
        assert_eq!((facts.width, facts.height), (Some(1280), Some(720)));
        assert_eq!(facts.duration_ms, Some(12_500));
        assert_eq!(facts.frame_rate_milli, Some(29_970));
        assert_eq!(facts.video_codec.as_deref(), Some("vp9"));
        assert_eq!(facts.audio_codec.as_deref(), Some("opus"));
        assert_eq!(
            (facts.audio_sample_rate, facts.audio_channels),
            (Some(44_100), Some(6))
        );
        let facts = probe(&sample_avi()).unwrap();
        assert_eq!((facts.width, facts.height), (Some(640), Some(480)));
        assert_eq!(facts.duration_ms, Some(10_000));
        assert_eq!(facts.video_codec.as_deref(), Some("mpeg4"));
        assert_eq!(facts.audio_codec.as_deref(), Some("mp3"));
    }

    #[test]
    fn damaged_input_never_panics_or_invents_values() {
        assert_eq!(probe(b""), None);
        assert_eq!(probe(b"plain text that is long enough"), None);
        for sample in [sample_mp4(1000, 1000), sample_webm(), sample_avi()] {
            let head = sample.len().min(400);
            for cut in 0..head {
                let _ = probe(&sample[..cut]);
            }
            let tail = sample.len().saturating_sub(900);
            for at in (0..head).chain(tail..sample.len()) {
                for value in [0, 1, 0x7f, 0xff] {
                    let mut data = sample.clone();
                    data[at] = value;
                    if let Some(facts) = probe(&data) {
                        assert!(facts.width.is_none_or(|w| w > 0));
                    }
                }
            }
        }
    }
}
