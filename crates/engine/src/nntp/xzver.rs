//! `XZVER`: `XOVER` rows as a raw deflate stream inside one yEnc block. Unlike
//! `XFEATURE COMPRESS GZIP` it changes a single reply, not the session, ends like
//! any other multiline reply and carries a checksum, so a damaged reply can be
//! discarded and asked for again without compression on the same connection.

use flate2::{Decompress, FlushDecompress, Status};

/// Why a complete reply could not be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub(super) enum Fault {
    #[error("no yEnc header or trailer")]
    Framing,
    #[error("wrong size")]
    Size,
    #[error("wrong checksum")]
    Checksum,
    #[error("damaged deflate stream")]
    Deflate,
    #[error("too large when unpacked")]
    TooLarge,
}

/// Unpacks a reply body, still dot-stuffed and without its terminator, into the
/// CRLF-separated rows. `max` bounds the result.
pub(super) fn unpack(body: &[u8], max: usize) -> Result<Vec<u8>, Fault> {
    if body.is_empty() {
        return Ok(Vec::new());
    }
    let mut lines = body
        .split(|&b| b == b'\n')
        .map(|line| line.strip_suffix(b"\r").unwrap_or(line));
    if !lines
        .next()
        .is_some_and(|line| line.starts_with(b"=ybegin "))
    {
        return Err(Fault::Framing);
    }
    let mut packed = Vec::with_capacity(body.len());
    let trailer = loop {
        let line = lines.next().ok_or(Fault::Framing)?;
        // An encoded line never starts with "=y": "y" needs no escape.
        if let Some(trailer) = line.strip_prefix(b"=yend") {
            break trailer;
        }
        // Undo the dot-stuffing.
        let line = line.strip_prefix(b".").unwrap_or(line);
        let mut escaped = false;
        for &byte in line {
            if escaped {
                packed.push(byte.wrapping_sub(64 + 42));
                escaped = false;
            } else if byte == b'=' {
                escaped = true;
            } else {
                packed.push(byte.wrapping_sub(42));
            }
        }
        if escaped {
            return Err(Fault::Framing);
        }
    };
    if lines.any(|line| !line.is_empty()) {
        return Err(Fault::Framing);
    }
    // Servers disagree on which of the two they send, so check what is there.
    for field in trailer.split(|&b| b == b' ') {
        let text = std::str::from_utf8(field).map_err(|_| Fault::Framing)?;
        if let Some(size) = text.strip_prefix("size=")
            && size.parse() != Ok(packed.len())
        {
            return Err(Fault::Size);
        }
        if let Some(crc) = text.strip_prefix("crc32=").or(text.strip_prefix("crc="))
            && u32::from_str_radix(crc, 16) != Ok(crc32fast::hash(&packed))
        {
            return Err(Fault::Checksum);
        }
    }
    inflate(&packed, max)
}

fn inflate(packed: &[u8], max: usize) -> Result<Vec<u8>, Fault> {
    // Raw deflate is usual, but descriptions of the command also mention zlib. A
    // raw stream that looks like a zlib header would start with an odd empty block.
    let zlib = packed.len() > 1
        && packed[0] == 0x78
        && u16::from_be_bytes([packed[0], packed[1]]).is_multiple_of(31);
    let mut stream = Decompress::new(zlib);
    let mut rows = Vec::new();
    loop {
        if rows.len() == rows.capacity() {
            // One byte more than allowed is enough to notice.
            let room = (max + 1).saturating_sub(rows.len());
            if room == 0 {
                return Err(Fault::TooLarge);
            }
            rows.reserve_exact(rows.len().max(64 * 1024).min(room));
        }
        let before = (stream.total_in(), rows.len());
        let status = stream
            .decompress_vec(
                &packed[stream.total_in() as usize..],
                &mut rows,
                FlushDecompress::None,
            )
            .map_err(|_| Fault::Deflate)?;
        if status == Status::StreamEnd {
            return if rows.len() > max {
                Err(Fault::TooLarge)
            } else if stream.total_in() as usize == packed.len() {
                Ok(rows)
            } else {
                Err(Fault::Deflate)
            };
        }
        // No progress although there is room: the stream ends too early.
        if before == (stream.total_in(), rows.len()) && rows.len() < rows.capacity() {
            return Err(Fault::Deflate);
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::io::Write;

    /// A whole reply body in the form a server sends it, without the terminator.
    pub fn pack(rows: &[u8]) -> Vec<u8> {
        let mut encoder =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(rows).unwrap();
        wrap(&encoder.finish().unwrap())
    }

    fn wrap(packed: &[u8]) -> Vec<u8> {
        let mut body = b"=ybegin line=128 size=-1\r\n".to_vec();
        for line in packed.chunks(128) {
            let line = crate::reconstruction::encode_line(line);
            if line.starts_with(b".") {
                body.push(b'.');
            }
            body.extend(line);
            body.extend(b"\r\n");
        }
        let crc = crc32fast::hash(packed);
        body.extend(format!("=yend size={} crc32={crc:08x}\r\n", packed.len()).bytes());
        body
    }

    fn rows(count: u32) -> Vec<u8> {
        (1..=count)
            .flat_map(|n| {
                let id = crc32fast::hash(&n.to_le_bytes());
                format!("{n}\tpost {id:x}\ta@b\t\t<{id:08x}@x>\t\t1\t1\r\n").into_bytes()
            })
            .collect()
    }

    #[test]
    fn rows_survive_the_round_trip_and_damage_is_noticed() {
        let plain = rows(5_000);
        let body = pack(&plain);
        assert!(body.windows(3).any(|w| w == b"\n.."), "no stuffed line");
        assert!(body.len() < plain.len() / 2);
        assert_eq!(unpack(&body, plain.len()).unwrap(), plain);
        assert_eq!(unpack(b"", 10), Ok(Vec::new()));
        assert_eq!(unpack(&body, plain.len() - 1), Err(Fault::TooLarge));

        let text = |body: &[u8], from: &str, to: &str| {
            let at = body
                .windows(from.len())
                .rposition(|w| w == from.as_bytes())
                .unwrap();
            [&body[..at], to.as_bytes(), &body[at + from.len()..]].concat()
        };
        let bad = |body: &[u8]| unpack(body, plain.len()).unwrap_err();
        assert_eq!(
            bad(&text(&body, "=yend size=", "=yend size=1")),
            Fault::Size
        );
        assert_eq!(bad(&text(&body, "crc32=", "crc32=f")), Fault::Checksum);
        assert_eq!(bad(&text(&body, "=yend", "=yxxx")), Fault::Framing);
        assert_eq!(bad(&text(&body, "=ybegin", "ybegin")), Fault::Framing);
        // A flipped byte is caught by the checksum before anything is unpacked.
        let mut flipped = body.clone();
        flipped[300] ^= 1;
        assert!(unpack(&flipped, plain.len()).is_err());
    }

    #[test]
    fn other_wrappings_and_cut_streams() {
        let plain = rows(50);
        let mut zlib = flate2::write::ZlibEncoder::new(Vec::new(), Default::default());
        zlib.write_all(&plain).unwrap();
        assert_eq!(
            unpack(&wrap(&zlib.finish().unwrap()), 1 << 20),
            Ok(plain.clone())
        );

        let mut raw = flate2::write::DeflateEncoder::new(Vec::new(), Default::default());
        raw.write_all(&plain).unwrap();
        let raw = raw.finish().unwrap();
        for len in 0..raw.len() {
            assert_eq!(unpack(&wrap(&raw[..len]), 1 << 20), Err(Fault::Deflate));
        }
        let trailing = [&raw[..], b"x"].concat();
        assert_eq!(unpack(&wrap(&trailing), 1 << 20), Err(Fault::Deflate));
    }

    #[test]
    fn a_bomb_stops_at_the_limit() {
        // 64 MB of zeros pack into some 64 KB.
        let body = pack(&vec![0; 64 << 20]);
        assert!(body.len() < 200_000);
        assert_eq!(unpack(&body, 1 << 20), Err(Fault::TooLarge));
    }
}
