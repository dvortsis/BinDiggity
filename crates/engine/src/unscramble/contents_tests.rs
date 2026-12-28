use super::*;

const LARGE: u64 = 100_000_000;

/// A RAR5 header without a valid checksum, which nothing here reads.
fn block(kind: u8, fields: &[u8]) -> Vec<u8> {
    let mut block = vec![0; 4];
    block.push(1 + fields.len() as u8);
    block.push(kind);
    block.extend(fields);
    block
}

/// The start of a RAR5 volume that holds a part of one large file.
fn rar5(archive_flags: &[u8], name: &str) -> Vec<u8> {
    let mut bytes = b"Rar!\x1a\x07\x01\0".to_vec();
    bytes.extend(block(1, &[&[0], archive_flags].concat()));
    let mut file = vec![
        2,
        0x80,
        0x80,
        0x40,
        0,
        0x80,
        0x80,
        0x40,
        0x20,
        0,
        0,
        name.len() as u8,
    ];
    file.extend(name.as_bytes());
    bytes.extend(block(2, &file));
    bytes.resize(700_000, 7);
    bytes
}

fn rar4(flags: u16) -> Vec<u8> {
    let mut bytes = b"Rar!\x1a\x07\0".to_vec();
    bytes.extend([0, 0, 0x73]);
    bytes.extend(flags.to_le_bytes());
    bytes.extend(13u16.to_le_bytes());
    bytes.resize(1000, 0);
    bytes
}

fn zip(name: &str) -> Vec<u8> {
    let mut bytes = b"PK\x03\x04\x14\0\0\0\0\0\0\0\0\0\0\0\0\0".to_vec();
    bytes.extend(1000u32.to_le_bytes());
    bytes.extend(1000u32.to_le_bytes());
    bytes.extend((name.len() as u16).to_le_bytes());
    bytes.extend([0, 0]);
    bytes.extend(name.as_bytes());
    bytes
}

fn packet(kind: &[u8; 16], body: &[u8]) -> Vec<u8> {
    let checked = [&[9; 16][..], kind, body].concat();
    let length = (32 + checked.len()) as u64;
    [
        PAR2_MAGIC,
        &length.to_le_bytes(),
        &Md5::digest(&checked)[..],
        &checked,
    ]
    .concat()
}

fn description(name: &str, head: u8) -> Vec<u8> {
    let mut body = vec![1; 32];
    body.extend([head; 16]);
    body.extend(5000u64.to_le_bytes());
    body.extend(name.as_bytes());
    body.resize(body.len().next_multiple_of(4), 0);
    packet(b"PAR 2.0\0FileDesc", &body)
}

#[test]
fn rar_volumes_say_their_place_and_what_they_hold() {
    let read = |bytes: &[u8]| {
        let found = read_start(bytes, LARGE);
        assert_eq!(found.format, Format::Rar);
        (found.volume, found.title)
    };
    let title = Some("Harbour.Walk".to_owned());
    // Repair files know a volume by its first 16 KiB, which are not always there.
    assert!(read_start(&rar5(&[0], "a.mkv"), LARGE).head_md5.is_some());
    assert!(read_start(&rar4(0), LARGE).head_md5.is_none());
    assert_eq!(
        read(&rar5(&[0], "Harbour.Walk.mkv")),
        (Volume::Whole, title.clone())
    );
    assert_eq!(
        read(&rar5(&[1], "Harbour.Walk/film.mkv")),
        (Volume::Number(1), title.clone())
    );
    assert_eq!(
        read(&rar5(&[3, 4], "Harbour.Walk.mkv")),
        (Volume::Number(5), title)
    );
    assert_eq!(
        read(&rar5(&[3, 0x80, 1], "3f2a9c0b7de14f6a8b1c2d3e4f5a6b7c.mkv")),
        (Volume::Number(129), None)
    );
    assert_eq!(read(&rar4(0)).0, Volume::Whole);
    assert_eq!(read(&rar4(0x111)).0, Volume::Number(1));
    assert_eq!(read(&rar4(0x011)).0, Volume::Unknown);
    // Encrypted headers, and nothing after the signature.
    let mut encrypted = b"Rar!\x1a\x07\x01\0".to_vec();
    encrypted.extend(block(4, &[0, 0, 0]));
    assert_eq!(read(&encrypted), (Volume::Unknown, None));
    assert_eq!(read(b"Rar!\x1a\x07\x01\0"), (Volume::Unknown, None));
}

#[test]
fn other_archives_are_known_too() {
    let read = |bytes: &[u8], size| {
        let found = read_start(bytes, size);
        (found.format, found.title)
    };
    let title = Some("Harbour Walk".to_owned());
    assert_eq!(
        read(&zip("Harbour Walk/one.jpg"), LARGE),
        (Format::Zip, title)
    );
    // An office document is no archive that anyone looks for.
    assert_eq!(read(&zip("[Content_Types].xml"), LARGE).0, Format::Other);
    let mut seven = b"7z\xbc\xaf\x27\x1c\0\x04\0\0\0\0".to_vec();
    seven.extend(9000u64.to_le_bytes());
    seven.extend(100u64.to_le_bytes());
    seven.extend([0; 4]);
    assert_eq!(read(&seven, 9132).0, Format::SevenZip);
    assert_eq!(read(&seven, 5000).0, Format::SevenZipPiece);
    let gzip = b"\x1f\x8b\x08\x08\0\0\0\0\0\x03harbour walk.tar\0data";
    assert_eq!(
        read(gzip, LARGE),
        (Format::Gzip, Some("harbour walk.tar".to_owned()))
    );
    assert_eq!(read(b"\xff\xd8\xff\xe0", 4).0, Format::Photo);
    assert_eq!(read(b"\x1a\x45\xdf\xa3", LARGE).0, Format::Video);
    assert_eq!(read(b"\0\0\0\x18ftypisom", LARGE).0, Format::Video);
    assert_eq!(read(b"\0\0\0\x18ftypM4A ", LARGE).0, Format::Other);
    assert_eq!(read(b"", 0).0, Format::Other);
    assert_eq!(read(b"<nzb></nzb>", 11).0, Format::Nzb);
}

#[test]
fn repair_files_list_what_they_protect() {
    let descriptions = [
        description("harbour.walk.part1.rar", 1),
        description("harbour.walk.part2.rar", 2),
        // Every packet is repeated in larger files.
        description("harbour.walk.part2.rar", 2),
    ]
    .concat();
    let found = read_start(&descriptions, descriptions.len() as u64);
    assert_eq!(found.format, Format::Par2);
    assert_eq!(found.title.as_deref(), Some("harbour.walk"));
    assert_eq!(found.volume, Volume::Whole);
    assert_eq!(
        found.protects,
        [(1, "harbour.walk.part1.rar"), (2, "harbour.walk.part2.rar")].map(|(head, name)| {
            Protected {
                head_md5: [head; 16],
                bytes: 5000,
                name: name.into(),
            }
        })
    );

    // A block of repair data that is longer than the article comes first here.
    let mut slice = packet(
        b"PAR 2.0\0RecvSlic",
        &[&7u32.to_le_bytes()[..], &[0; 64]].concat(),
    );
    slice[8..16].copy_from_slice(&9_000_000u64.to_le_bytes());
    let found = read_start(&[slice, descriptions.clone()].concat(), LARGE);
    assert_eq!(found.volume, Volume::Recovery(7));
    assert_eq!(found.protects.len(), 2);

    // A changed name is no proof of anything.
    let mut damaged = descriptions;
    let at = damaged.windows(7).position(|w| w == b"harbour").unwrap();
    damaged[at] = b'x';
    assert_eq!(read_start(&damaged, LARGE).protects.len(), 1);
}

#[test]
fn every_format_has_a_name_of_its_own() {
    for (format, name) in FORMATS {
        assert_eq!(format.as_str(), name);
        assert_eq!(Format::parse(name), Some(format));
    }
}
