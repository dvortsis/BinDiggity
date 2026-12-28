//! What a file is, going by its first bytes instead of its name.

use super::names::{clean_name, is_scrambled, stem};
use crate::archives::{ArchiveInspection, inspect_archive_bytes};
use crate::nzb::summary::{NzbSummary, is_nzb, summarize};
use bindiggity_contracts::ContentType;
use md5::{Digest, Md5};

/// PAR2 knows each file by the checksum of this many bytes at its start.
const HEAD: usize = 16 * 1024;
const PAR2_MAGIC: &[u8] = b"PAR2\0PKT";
const PAR2_HEADER: usize = 64;
/// Descriptions that are kept of one repair file.
const MAX_PROTECTED: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Format {
    Nzb,
    Rar,
    Zip,
    SevenZip,
    /// The first piece of a 7z archive that was cut into numbered ones.
    SevenZipPiece,
    Gzip,
    Tar,
    Par2,
    Photo,
    Video,
    /// Nothing that is looked for.
    Other,
    /// One article from the middle of a larger file, posted as if it were a file.
    Piece,
}

const FORMATS: [(Format, &str); 12] = [
    (Format::Nzb, "nzb"),
    (Format::Rar, "rar"),
    (Format::Zip, "zip"),
    (Format::SevenZip, "7z"),
    (Format::SevenZipPiece, "7z.001"),
    (Format::Gzip, "gz"),
    (Format::Tar, "tar"),
    (Format::Par2, "par2"),
    (Format::Photo, "photo"),
    (Format::Video, "video"),
    (Format::Other, "other"),
    (Format::Piece, "piece"),
];

impl Format {
    pub fn as_str(self) -> &'static str {
        (FORMATS.iter())
            .find(|(format, _)| *format == self)
            .map_or("other", |(_, name)| name)
    }

    pub fn parse(name: &str) -> Option<Self> {
        (FORMATS.iter())
            .find(|(_, known)| *known == name)
            .map(|(format, _)| *format)
    }

    /// The type that such a file belongs to. `None` for what is only noted.
    pub fn content_type(self) -> Option<ContentType> {
        use Format::*;
        match self {
            Nzb => Some(ContentType::Nzb),
            Rar | Zip | SevenZip | SevenZipPiece | Gzip | Tar | Par2 => Some(ContentType::Archives),
            Photo | Video | Other | Piece => None,
        }
    }

    /// The ending of the name of such a file.
    pub fn extension(self) -> Option<&'static str> {
        self.content_type().map(|_| self.as_str())
    }
}

/// Which of the files that belong together this one is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Volume {
    #[default]
    Whole,
    /// Counted from 1.
    Number(u64),
    /// One of several, but the file does not say which.
    Unknown,
    /// Repair data, by the number of its first block.
    Recovery(u32),
}

/// What a repair file says about one of the files that it protects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Protected {
    /// Of the first 16 KiB.
    pub head_md5: [u8; 16],
    pub bytes: u64,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contents {
    pub format: Format,
    /// What it is about, without an extension. Never a random name.
    pub title: Option<String>,
    pub volume: Volume,
    pub nzb: Option<NzbSummary>,
    pub protects: Vec<Protected>,
    /// The checksum by which repair files know this file.
    pub head_md5: Option<[u8; 16]>,
}

impl Contents {
    fn of(format: Format) -> Self {
        Self {
            format,
            title: None,
            volume: Volume::Whole,
            nzb: None,
            protects: Vec::new(),
            head_md5: None,
        }
    }

    /// An article that does not begin a file.
    pub fn piece() -> Self {
        Self::of(Format::Piece)
    }
}

fn is_photo(b: &[u8]) -> bool {
    let webp = b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP");
    let tiff = b.starts_with(b"II*\0") || b.starts_with(b"MM\0*");
    b.starts_with(b"\xff\xd8\xff")
        || b.starts_with(b"\x89PNG\r\n\x1a\n")
        || b.starts_with(b"GIF8")
        || webp
        || tiff
}

fn is_video(b: &[u8]) -> bool {
    let avi = b.starts_with(b"RIFF") && b.get(8..12) == Some(b"AVI ");
    // Matroska, WMV, MPEG and FLV.
    let known: [&[u8]; 5] = [
        b"\x1a\x45\xdf\xa3",
        b"\x30\x26\xb2\x75\x8e\x66\xcf\x11",
        b"\0\0\x01\xba",
        b"\0\0\x01\xb3",
        b"FLV\x01",
    ];
    let transport = b.first() == Some(&0x47) && b.get(188) == Some(&0x47);
    // Photos and sound use the same container.
    let mp4 = b.get(4..8) == Some(b"ftyp")
        && !(b.get(8..12)).is_some_and(|brand| {
            let others: [&[u8]; 5] = [b"heic", b"heix", b"mif1", b"avif", b"M4A "];
            others.contains(&brand)
        });
    avi || transport || mp4 || known.iter().any(|magic| b.starts_with(magic))
}

fn vint(b: &[u8], at: &mut usize) -> Option<u64> {
    let mut value = 0;
    for shift in 0..10 {
        let byte = *b.get(*at)?;
        *at += 1;
        value |= u64::from(byte & 0x7f) << (7 * shift);
        if byte & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

/// Which volume a RAR archive says it is.
fn rar_volume(b: &[u8]) -> Volume {
    if b.starts_with(b"Rar!\x1a\x07\x01\0") {
        let read = || -> Option<Volume> {
            let mut at = 12;
            let _size = vint(b, &mut at)?;
            // The headers of an encrypted archive tell nothing.
            if vint(b, &mut at)? != 1 {
                return None;
            }
            let flags = vint(b, &mut at)?;
            for bit in [1, 2] {
                if flags & bit != 0 {
                    vint(b, &mut at)?;
                }
            }
            let archive = vint(b, &mut at)?;
            Some(match (archive & 1 != 0, archive & 2 != 0) {
                (false, _) => Volume::Whole,
                (true, false) => Volume::Number(1),
                (true, true) => Volume::Number(vint(b, &mut at)?.saturating_add(1)),
            })
        };
        return read().unwrap_or(Volume::Unknown);
    }
    let main = b.get(9) == Some(&0x73);
    let Some(flags) = b.get(10..12).filter(|_| main) else {
        return Volume::Unknown;
    };
    let flags = u16::from_le_bytes([flags[0], flags[1]]);
    match (flags & 1 != 0, flags & 0x100 != 0, flags & 0x10 != 0) {
        (false, ..) => Volume::Whole,
        // The first of `name.rar`, `name.r00`, `name.r01`.
        (true, true, false) => Volume::Whole,
        (true, true, true) => Volume::Number(1),
        (true, false, _) => Volume::Unknown,
    }
}

/// What the files in an archive are called together: the folder that holds them, or the one file.
fn archive_title(archive: &ArchiveInspection) -> Option<String> {
    let folder = |path: &str| {
        let path = path.replace('\\', "/");
        let (first, rest) = path.trim_start_matches('/').split_once('/')?;
        (!rest.is_empty()).then(|| first.to_owned())
    };
    let first = archive.entries.first()?;
    let title = match folder(&first.member_path) {
        Some(name)
            if (archive.entries.iter()).all(|e| {
                folder(&e.member_path).as_ref() == Some(&name) || e.member_path == name
            }) =>
        {
            name
        }
        None if archive.entries.len() == 1 => {
            let leaf = first.member_path.rsplit(['/', '\\']).next()?;
            stem(leaf).to_owned()
        }
        _ => return None,
    };
    clean_name(&title).filter(|title| !is_scrambled(title))
}

/// Documents and programs that are ZIP files inside.
fn is_packed_document(archive: &ArchiveInspection) -> bool {
    archive.entries.first().is_some_and(|entry| {
        let name = entry.member_path.as_str();
        [
            "mimetype",
            "[Content_Types].xml",
            "AndroidManifest.xml",
            "_rels/.rels",
        ]
        .contains(&name)
            || name.starts_with("META-INF/")
    })
}

/// The name that gzip keeps of the file it packed.
fn gzip_title(b: &[u8]) -> Option<String> {
    let flags = *b.get(3)?;
    let mut at = 10;
    if flags & 4 != 0 {
        at += 2 + usize::from(u16::from_le_bytes(b.get(10..12)?.try_into().ok()?));
    }
    let name = b.get(at..).filter(|_| flags & 8 != 0)?;
    let name = &name[..name
        .iter()
        .position(|&c| c == 0)
        .filter(|&end| end < 4096)?];
    clean_name(&String::from_utf8_lossy(name)).filter(|name| !is_scrambled(name))
}

struct Repair {
    protects: Vec<Protected>,
    first_block: Option<u32>,
}

/// Reads the descriptions in a PAR2 file. Each packet is checked, because its names are taken as
/// proof.
fn read_par2(b: &[u8]) -> Repair {
    let mut repair = Repair {
        protects: Vec::new(),
        first_block: None,
    };
    let mut at = 0;
    while let Some(next) = b
        .get(at..)
        .and_then(|b| memchr::memmem::find(b, PAR2_MAGIC))
    {
        at += next;
        let Some(header) = b.get(at..at + PAR2_HEADER) else {
            break;
        };
        let length = u64::from_le_bytes(header[8..16].try_into().unwrap_or_default());
        let length = usize::try_from(length).unwrap_or(usize::MAX);
        let kind = &header[48..64];
        // Repair data is often longer than what is there of it.
        if kind == b"PAR 2.0\0RecvSlic"
            && repair.first_block.is_none()
            && let Some(number) = b.get(at + PAR2_HEADER..at + PAR2_HEADER + 4)
        {
            repair.first_block = Some(u32::from_le_bytes(number.try_into().unwrap_or_default()));
        }
        let packet = (at.checked_add(length))
            .filter(|_| length >= PAR2_HEADER && length % 4 == 0)
            .and_then(|end| b.get(at..end));
        let Some(packet) = packet else {
            at += PAR2_MAGIC.len();
            continue;
        };
        let intact = || Md5::digest(&packet[32..])[..] == packet[16..32];
        if kind == b"PAR 2.0\0FileDesc" && packet.len() > PAR2_HEADER + 56 && intact() {
            let body = &packet[PAR2_HEADER..];
            let name = &body[56..];
            let name = &name[..name.iter().position(|&c| c == 0).unwrap_or(name.len())];
            let head_md5: [u8; 16] = body[32..48].try_into().unwrap_or_default();
            let known = repair.protects.iter().any(|p| p.head_md5 == head_md5);
            if !known
                && repair.protects.len() < MAX_PROTECTED
                && let Some(name) = clean_name(&String::from_utf8_lossy(name))
            {
                repair.protects.push(Protected {
                    head_md5,
                    bytes: u64::from_le_bytes(body[48..56].try_into().unwrap_or_default()),
                    name,
                });
            }
        }
        at += length;
    }
    repair
}

/// The name that most of the protected files share.
fn repair_title(protects: &[Protected]) -> Option<String> {
    let mut votes: Vec<(&str, usize)> = Vec::new();
    for file in protects {
        let name = stem(&file.name);
        match votes.iter_mut().find(|(known, _)| *known == name) {
            Some((_, count)) => *count += 1,
            None => votes.push((name, 1)),
        }
    }
    let (name, count) = votes.into_iter().rev().max_by_key(|(_, count)| *count)?;
    (count > 1 || protects.len() == 1)
        .then(|| name.to_owned())
        .filter(|name| !is_scrambled(name))
}

/// Reads the start of a file of `file_bytes` bytes, which is all of it for a small one.
pub fn read_start(start: &[u8], file_bytes: u64) -> Contents {
    let whole = start.len() as u64 >= file_bytes;
    let mut found = Contents::of(Format::Other);
    // PAR2 pads nothing: a shorter file has the checksum of all of it.
    found.head_md5 =
        (whole || start.len() >= HEAD).then(|| Md5::digest(&start[..start.len().min(HEAD)]).into());
    let inspect = || inspect_archive_bytes(start).ok();
    if is_nzb(start) {
        let summary = summarize(start, whole);
        found.format = Format::Nzb;
        found.title = summary.title.clone();
        found.nzb = Some(summary);
    } else if start.starts_with(b"Rar!\x1a\x07\0") || start.starts_with(b"Rar!\x1a\x07\x01\0") {
        found.format = Format::Rar;
        found.volume = rar_volume(start);
        found.title = inspect().as_ref().and_then(archive_title);
    } else if start.starts_with(b"PK\x03\x04") {
        let archive = inspect();
        if !archive.as_ref().is_some_and(is_packed_document) {
            found.format = Format::Zip;
            found.title = archive.as_ref().and_then(archive_title);
        }
    } else if start.starts_with(b"7z\xbc\xaf\x27\x1c") {
        // Its first header says how long it is.
        let number = |at: usize| {
            (start.get(at..at + 8)).map(|b| u64::from_le_bytes(b.try_into().unwrap_or_default()))
        };
        let length = number(12)
            .zip(number(20))
            .and_then(|(offset, size)| offset.checked_add(size)?.checked_add(32));
        found.format = match length {
            Some(length) if length > file_bytes => Format::SevenZipPiece,
            _ => Format::SevenZip,
        };
    } else if start.starts_with(b"\x1f\x8b\x08") {
        found.format = Format::Gzip;
        found.title = gzip_title(start);
    } else if start.starts_with(PAR2_MAGIC) {
        let repair = read_par2(start);
        found.format = Format::Par2;
        found.title = repair_title(&repair.protects);
        found.volume = repair.first_block.map_or(Volume::Whole, Volume::Recovery);
        found.protects = repair.protects;
    } else if start.get(257..262) == Some(b"ustar") {
        found.format = Format::Tar;
        found.title = inspect().as_ref().and_then(archive_title);
    } else if is_photo(start) {
        found.format = Format::Photo;
    } else if is_video(start) {
        found.format = Format::Video;
    }
    found
}

#[cfg(test)]
#[path = "contents_tests.rs"]
mod tests;
