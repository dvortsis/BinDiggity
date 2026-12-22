//! `XZVER`: overview rows, compressed. Two forms exist. Published descriptions put
//! a raw deflate stream inside one yEnc block, which ends like any other multiline
//! reply. Eweka announces `[COMPRESS=GZIP]` and sends a bare zlib stream, with the
//! terminator inside it and nothing after it. Both carry a checksum and change a
//! single reply, not the session.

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

/// Unpacks a stream that arrives in pieces, up to `max` bytes.
pub(super) struct Inflater {
    stream: Decompress,
    rows: Vec<u8>,
    max: usize,
}

impl Inflater {
    pub fn new(zlib: bool, max: usize) -> Self {
        Self {
            stream: Decompress::new(zlib),
            rows: Vec::new(),
            max,
        }
    }

    /// Takes in `input` and unpacks everything it gives. Returns how much of it
    /// belonged to the stream, and whether the stream has ended.
    pub fn push(&mut self, input: &[u8]) -> Result<(usize, bool), Fault> {
        let mut used = 0;
        loop {
            if self.rows.len() == self.rows.capacity() {
                // One byte more than allowed is enough to notice.
                let room = (self.max + 1).saturating_sub(self.rows.len());
                if room == 0 {
                    return Err(Fault::TooLarge);
                }
                self.rows
                    .reserve_exact(self.rows.len().max(64 * 1024).min(room));
            }
            let before = self.rows.len();
            let total = self.stream.total_in();
            let status = self
                .stream
                .decompress_vec(&input[used..], &mut self.rows, FlushDecompress::None)
                .map_err(|_| Fault::Deflate)?;
            let taken = (self.stream.total_in() - total) as usize;
            used += taken;
            if status == Status::StreamEnd {
                return if self.rows.len() > self.max {
                    Err(Fault::TooLarge)
                } else {
                    Ok((used, true))
                };
            }
            // With a full buffer there may be more to come without new input.
            if self.rows.len() < self.rows.capacity() {
                if used == input.len() {
                    return Ok((used, false));
                }
                if taken == 0 && self.rows.len() == before {
                    return Err(Fault::Deflate);
                }
            }
        }
    }

    pub fn into_rows(self) -> Vec<u8> {
        self.rows
    }
}

fn inflate(packed: &[u8], max: usize) -> Result<Vec<u8>, Fault> {
    // Raw deflate is usual, but descriptions of the command also mention zlib. A
    // raw stream that looks like a zlib header would start with an odd empty block.
    let zlib = packed.len() > 1
        && packed[0] == 0x78
        && u16::from_be_bytes([packed[0], packed[1]]).is_multiple_of(31);
    let mut inflater = Inflater::new(zlib, max);
    match inflater.push(packed)? {
        (used, true) if used == packed.len() => Ok(inflater.into_rows()),
        _ => Err(Fault::Deflate),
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
    fn a_stream_unpacks_whatever_the_pieces_and_leaves_the_rest() {
        let plain = rows(20_000);
        let mut zlib = flate2::write::ZlibEncoder::new(Vec::new(), Default::default());
        zlib.write_all(&plain).unwrap();
        let packed = zlib.finish().unwrap();
        let sent = [&packed[..], b"205 bye"].concat();
        for piece in [1, 7, 4_096, sent.len()] {
            let mut inflater = Inflater::new(true, plain.len());
            let mut at = 0;
            loop {
                let end = (at + piece).min(sent.len());
                let (used, ended) = inflater.push(&sent[at..end]).unwrap();
                at += used;
                if ended {
                    break;
                }
            }
            assert_eq!(at, packed.len());
            assert_eq!(inflater.into_rows(), plain);
        }
    }

    #[test]
    fn a_bomb_stops_at_the_limit() {
        // 64 MB of zeros pack into some 64 KB.
        let body = pack(&vec![0; 64 << 20]);
        assert!(body.len() < 200_000);
        assert_eq!(unpack(&body, 1 << 20), Err(Fault::TooLarge));
    }
}
