use super::{DecodeError, Result, file_crc32_matches};
use std::{collections::BTreeMap, io::Write, ops::Range};

#[derive(Debug)]
pub struct Part {
    pub file_size: u64,
    pub range: Range<u64>,
    pub name: Vec<u8>,
    pub part_crc32: Option<u32>,
    /// For multipart data this is verified over the assembled variant.
    pub file_crc32: Option<u32>,
}

struct Header {
    part: Part,
    number: Option<u64>,
    needs_range: bool,
}

/// Feed dot-unstuffed lines without CRLF. Use a private staging sink until
/// both the NNTP terminator and finish() succeed.
pub struct YencDecoder<W> {
    sink: W,
    header: Option<Header>,
    written: u64,
    crc: crc32fast::Hasher,
    scratch: Vec<u8>,
    finished: bool,
    failed: bool,
    /// Upper bound on decoded bytes accepted for one part, independent of the
    /// size the (untrusted) article declares for itself.
    max_part_bytes: u64,
}

type Fields<'a> = BTreeMap<&'a str, &'a str>;
fn fields(raw: &[u8]) -> Result<Fields<'_>> {
    let mut fields = Fields::new();
    for token in std::str::from_utf8(raw)
        .map_err(|_| DecodeError::Format)?
        .split_ascii_whitespace()
    {
        let (key, value) = token.split_once('=').ok_or(DecodeError::Format)?;
        if fields.insert(key, value).is_some() {
            return Err(DecodeError::Format);
        }
    }
    Ok(fields)
}

fn num(s: &str) -> Result<u64> {
    if !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(DecodeError::Format);
    }
    s.parse().map_err(|_| DecodeError::Bounds)
}
fn required(f: &Fields<'_>, key: &str) -> Result<u64> {
    num(f.get(key).ok_or(DecodeError::Format)?)
}
/// Some posting programs print the number without its leading zeros.
fn checksum(f: &Fields<'_>, key: &str) -> Result<Option<u32>> {
    f.get(key)
        .map(|v| {
            if !(1..=8).contains(&v.len()) || !v.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(DecodeError::Format);
            }
            u32::from_str_radix(v, 16).map_err(|_| DecodeError::Format)
        })
        .transpose()
}

impl<W: Write> YencDecoder<W> {
    pub fn new(sink: W) -> Self {
        Self {
            sink,
            header: None,
            written: 0,
            crc: crc32fast::Hasher::new(),
            scratch: Vec::new(),
            finished: false,
            failed: false,
            max_part_bytes: u64::MAX,
        }
    }

    /// Rejects any part whose declared or decoded length exceeds `max_part_bytes`.
    pub fn with_max_part_bytes(mut self, max_part_bytes: u64) -> Self {
        self.max_part_bytes = max_part_bytes;
        self
    }

    pub fn push_line(&mut self, line: &[u8]) -> Result<()> {
        if self.failed || self.finished {
            return Err(DecodeError::Format);
        }
        self.failed = true;
        self.line(line)?;
        self.failed = false;
        Ok(())
    }

    fn line(&mut self, line: &[u8]) -> Result<()> {
        let Some(header) = self.header.as_mut() else {
            let raw = line.strip_prefix(b"=ybegin ").ok_or(DecodeError::Format)?;
            let i = raw
                .windows(6)
                .position(|w| w == b" name=")
                .ok_or(DecodeError::Format)?;
            let f = fields(&raw[..i])?;
            let name = &raw[i + 6..];
            let size = required(&f, "size")?;
            let number = f.get("part").map(|s| num(s)).transpose()?;
            if required(&f, "line")? == 0 || number == Some(0) || name.is_empty() {
                return Err(DecodeError::Format);
            }
            if let Some(total) = f.get("total") {
                let total = num(total)?;
                if number.is_none_or(|n| n > total) {
                    return Err(DecodeError::Format);
                }
            }
            self.header = Some(Header {
                part: Part {
                    file_size: size,
                    name: name.to_vec(),
                    range: 0..size,
                    part_crc32: None,
                    file_crc32: None,
                },
                number,
                needs_range: number.is_some(),
            });
            return Ok(());
        };
        if header.needs_range {
            let f = fields(line.strip_prefix(b"=ypart ").ok_or(DecodeError::Format)?)?;
            let start = required(&f, "begin")?
                .checked_sub(1)
                .ok_or(DecodeError::Bounds)?;
            let end = required(&f, "end")?;
            if end <= start || end > header.part.file_size {
                return Err(DecodeError::Bounds);
            }
            header.part.range = start..end;
            header.needs_range = false;
            return Ok(());
        }
        let expected = header.part.range.end - header.part.range.start;
        if expected > self.max_part_bytes {
            return Err(DecodeError::Bounds);
        }
        if let Some(raw) = line.strip_prefix(b"=yend ") {
            let f = fields(raw)?;
            if required(&f, "size")? != self.written || self.written != expected {
                return Err(DecodeError::Bounds);
            }
            if let Some(part) = f.get("part")
                && Some(num(part)?) != header.number
            {
                return Err(DecodeError::Format);
            }
            let part_crc = checksum(&f, "pcrc32")?;
            let file_crc = checksum(&f, "crc32")?;
            let actual = self.crc.clone().finalize();
            // A part that is the whole file is also checked against the file's checksum.
            let whole_crc = file_crc.filter(|_| expected == header.part.file_size);
            if part_crc.is_some_and(|crc| crc != actual)
                || whole_crc.is_some_and(|crc| !file_crc32_matches(crc, actual))
            {
                return Err(DecodeError::Checksum);
            }
            header.part.part_crc32 = part_crc.or(whole_crc).map(|_| actual);
            header.part.file_crc32 = file_crc;
            self.finished = true;
            return Ok(());
        }
        if line.starts_with(b"=ybegin ")
            || line.starts_with(b"=ypart ")
            || line.iter().rev().take_while(|&&b| b == b'=').count() % 2 != 0
            || line.iter().any(|b| matches!(b, 0 | 10 | 13))
        {
            return Err(DecodeError::Format);
        }
        self.scratch.resize(line.len(), 0);
        // Non-raw (`raw=false`): NNTP already removed dot-stuffing and CRLF.
        let n = simd_yenc::decode(false, line, &mut self.scratch, &mut Default::default());
        let written = self
            .written
            .checked_add(n as u64)
            .filter(|&v| v <= expected)
            .ok_or(DecodeError::Bounds)?;
        self.sink.write_all(&self.scratch[..n])?;
        self.crc.update(&self.scratch[..n]);
        self.written = written;
        Ok(())
    }

    pub fn finish(self) -> Result<(Part, W)> {
        if !self.finished || self.failed {
            return Err(DecodeError::Format);
        }
        Ok((self.header.ok_or(DecodeError::Format)?.part, self.sink))
    }
}

/// Lines allowed before `=ybegin`. Some posting tools add a short text preamble.
const MAX_PREAMBLE_LINES: usize = 64;

/// Decodes one whole yEnc article body as returned by `Client::bodies`: dot-stuffed,
/// CRLF line ends, no NNTP terminator. Applies the same header, bounds and checksum
/// rules as [`YencDecoder`], but decodes the data section in one vectorized pass.
pub fn decode_yenc_body(body: &[u8], max_part_bytes: u64) -> Result<(Part, Vec<u8>)> {
    fn split_line(rest: &[u8]) -> Result<(&[u8], &[u8])> {
        let lf = memchr::memchr(b'\n', rest).ok_or(DecodeError::Format)?;
        let line = rest[..lf].strip_suffix(b"\r").ok_or(DecodeError::Format)?;
        Ok((line, &rest[lf + 1..]))
    }

    let mut decoder = YencDecoder::new(Vec::new()).with_max_part_bytes(max_part_bytes);
    let mut rest = body;
    let mut preamble = 0;
    let begin = loop {
        let (line, tail) = split_line(rest)?;
        rest = tail;
        if line.starts_with(b"=ybegin ") {
            break line;
        }
        preamble += 1;
        if preamble > MAX_PREAMBLE_LINES {
            return Err(DecodeError::Format);
        }
    };
    decoder.push_line(begin)?;
    if decoder.header.as_ref().is_some_and(|h| h.needs_range) {
        let (line, tail) = split_line(rest)?;
        decoder.push_line(line)?;
        rest = tail;
    }
    let range = &decoder
        .header
        .as_ref()
        .ok_or(DecodeError::Format)?
        .part
        .range;
    let expected = range.end - range.start;
    if expected > max_part_bytes {
        return Err(DecodeError::Bounds);
    }
    // Decoded output never exceeds its input, so an inflated declared size cannot
    // make this allocate more than the article that was actually received.
    let mut data = Vec::with_capacity(rest.len());
    let (consumed, end) =
        simd_yenc::decode_incremental(rest, &mut data, &mut simd_yenc::DecoderState::default());
    if end != simd_yenc::DecodeEnd::Control || consumed < 2 {
        return Err(DecodeError::Format);
    }
    let (trailer, _) = split_line(&rest[consumed - 2..])?;
    if data.len() as u64 != expected {
        return Err(DecodeError::Bounds);
    }
    decoder.written = expected;
    decoder.crc.update(&data);
    decoder.push_line(trailer)?;
    let (part, _) = decoder.finish()?;
    Ok((part, data))
}

/// Independent reference encoder: escapes only NUL, LF, CR and `=`.
#[cfg(test)]
pub(crate) fn encode_line(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() * 2);
    for &byte in data {
        let encoded = byte.wrapping_add(42);
        if matches!(encoded, 0 | b'\n' | b'\r' | b'=') {
            out.push(b'=');
            out.push(encoded.wrapping_add(64));
        } else {
            out.push(encoded);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(lines: &[Vec<u8>]) -> Result<(Part, Vec<u8>)> {
        let mut decoder = YencDecoder::new(Vec::new());
        for line in lines {
            decoder.push_line(line)?;
        }
        decoder.finish()
    }

    fn article(lines: &[Vec<u8>]) -> Vec<u8> {
        let mut body = Vec::new();
        for line in lines {
            if line.starts_with(b".") {
                body.push(b'.');
            }
            body.extend_from_slice(line);
            body.extend_from_slice(b"\r\n");
        }
        body
    }

    #[test]
    fn whole_body_decode_agrees_with_the_line_decoder() {
        for len in [1usize, 2, 127, 128, 129, 5000, 70_001] {
            let data: Vec<u8> = (0..len as u32)
                .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
                .collect();
            let crc = crc32fast::hash(&data);
            let mut lines = vec![
                format!(
                    "=ybegin part=2 total=3 line=128 size={} name=a b.bin",
                    len * 3
                )
                .into_bytes(),
                format!("=ypart begin={} end={}", len + 1, len * 2).into_bytes(),
            ];
            lines.extend(data.chunks(128).map(encode_line));
            lines.push(format!("=yend size={len} part=2 pcrc32={crc:08x}").into_bytes());
            let by_line = decode(&lines).unwrap();
            let (part, bytes) = decode_yenc_body(&article(&lines), u64::MAX).unwrap();
            assert_eq!(bytes, data);
            assert_eq!(bytes, by_line.1);
            assert_eq!(part.range, by_line.0.range);
            assert_eq!(part.name, b"a b.bin");
            assert_eq!(part.part_crc32, Some(crc));

            let mut corrupt = lines.clone();
            let last = corrupt.len() - 1;
            corrupt[last] = format!("=yend size={len} part=2 pcrc32={:08x}", crc ^ 1).into_bytes();
            assert!(matches!(
                decode_yenc_body(&article(&corrupt), u64::MAX),
                Err(DecodeError::Checksum)
            ));
            let mut truncated = lines.clone();
            truncated.pop();
            assert!(matches!(
                decode_yenc_body(&article(&truncated), u64::MAX),
                Err(DecodeError::Format)
            ));
            assert!(matches!(
                decode_yenc_body(&article(&lines), len as u64 - 1),
                Err(DecodeError::Bounds)
            ));
            let mut with_text = vec![b"posted with a tool".to_vec(), Vec::new()];
            with_text.extend(lines);
            assert_eq!(
                decode_yenc_body(&article(&with_text), u64::MAX).unwrap().1,
                data
            );
        }
    }

    #[test]
    fn part_larger_than_cap_is_rejected_before_any_byte_is_buffered() {
        let data = every_byte(4096);
        let crc = crc32fast::hash(&data);
        let lines = single_part(&data, format!("=yend size=4096 crc32={crc:08x}"));
        let mut decoder = YencDecoder::new(Vec::new()).with_max_part_bytes(4095);
        decoder.push_line(&lines[0]).unwrap();
        assert!(matches!(
            decoder.push_line(&lines[1]),
            Err(DecodeError::Bounds)
        ));
        let mut decoder = YencDecoder::new(Vec::new()).with_max_part_bytes(4096);
        for line in &lines {
            decoder.push_line(line).unwrap();
        }
        assert_eq!(decoder.finish().unwrap().1, data);
    }

    fn every_byte(len: usize) -> Vec<u8> {
        (0..=255u8).cycle().take(len).collect()
    }

    fn encoded(data: &[u8]) -> impl Iterator<Item = Vec<u8>> + '_ {
        data.chunks(128).map(encode_line)
    }

    fn single_part(data: &[u8], trailer: String) -> Vec<Vec<u8>> {
        let mut lines =
            vec![format!("=ybegin line=128 size={} name=all bytes.bin", data.len()).into_bytes()];
        lines.extend(encoded(data));
        lines.push(trailer.into_bytes());
        lines
    }

    fn multipart(size: u64, bounds: &str, data: &[u8], trailer: String) -> Vec<Vec<u8>> {
        let mut lines = vec![
            format!("=ybegin part=2 total=3 line=128 size={size} name=f.bin").into_bytes(),
            format!("=ypart {bounds}").into_bytes(),
        ];
        lines.extend(encoded(data));
        lines.push(trailer.into_bytes());
        lines
    }

    #[test]
    fn single_part_round_trips_every_byte_value_with_crc() {
        let data = every_byte(1000);
        let crc = crc32fast::hash(&data);
        let lines = single_part(&data, format!("=yend size=1000 crc32={crc:08x}"));
        // The reference encoder must have exercised every critical escape.
        assert!(lines.iter().any(|l| l.windows(2).any(|w| w == b"=}")));
        assert!(lines.iter().any(|l| l.windows(2).any(|w| w == b"=@")));

        let (part, out) = decode(&lines).unwrap();
        assert_eq!(out, data);
        assert_eq!(part.file_size, 1000);
        assert_eq!(part.range, 0..1000);
        assert_eq!(part.name, b"all bytes.bin");
        assert_eq!(part.part_crc32, Some(crc));
        assert_eq!(part.file_crc32, Some(crc));
    }

    #[test]
    fn checksums_without_leading_zeros_are_read_and_still_checked() {
        // Real trailers, whose values are 09524778, 0dd3c6bf and 0853e1db.
        for (text, value) in [
            ("9524778", 0x0952_4778),
            ("dd3c6bf", 0x0dd3_c6bf),
            ("853E1DB", 0x0853_e1db),
            ("0", 0),
        ] {
            let raw = format!("size=1 pcrc32={text}");
            let f = fields(raw.as_bytes()).unwrap();
            assert_eq!(checksum(&f, "pcrc32").unwrap(), Some(value));
        }
        for text in ["", "123456789", "0x1234", "-1"] {
            let raw = format!("size=1 pcrc32={text}");
            let f = fields(raw.as_bytes()).unwrap();
            assert!(checksum(&f, "pcrc32").is_err(), "{text}");
        }
        // A payload whose own checksum starts with a zero.
        let (data, crc) = (0u32..)
            .map(|n| n.to_le_bytes().to_vec())
            .map(|data| (crc32fast::hash(&data), data))
            .find(|(crc, _)| crc >> 28 == 0)
            .map(|(crc, data)| (data, crc))
            .unwrap();
        let short = |crc: u32| single_part(&data, format!("=yend size=4 pcrc32={crc:x}"));
        assert_eq!(decode(&short(crc)).unwrap().0.part_crc32, Some(crc));
        assert!(matches!(
            decode(&short(crc ^ 1)),
            Err(DecodeError::Checksum)
        ));
    }

    #[test]
    fn whole_file_checksum_may_lack_the_final_inversion() {
        // Declared and real values of files posted by four senders.
        for (declared, real) in [
            (0x098b_d045, 0xf674_2fba),
            (0x411c_00e0, 0xbee3_ff1f),
            (0xf4b9_752e, 0x0b46_8ad1),
            (0x2ce7_b06e, 0xd318_4f91),
            (0xa5d4_ffe9, 0x5a2b_0016),
        ] {
            assert!(file_crc32_matches(declared, real));
            assert!(!file_crc32_matches(declared ^ 1, real));
        }
        let data = every_byte(300);
        let crc = crc32fast::hash(&data);
        let post =
            |trailer: String| decode(&single_part(&data, format!("=yend size=300 {trailer}")));
        let (part, _) = post(format!("crc32={:08x}", !crc)).unwrap();
        assert_eq!(part.part_crc32, Some(crc));
        for trailer in [
            format!("crc32={:08x}", !crc ^ 1),
            // The programs seen get the checksum of a part right.
            format!("pcrc32={:08x}", !crc),
        ] {
            assert!(matches!(post(trailer), Err(DecodeError::Checksum)));
        }
    }

    #[test]
    fn multipart_bounds_convert_one_based_inclusive_to_half_open() {
        let data = every_byte(300);
        let body = &data[100..200];
        let pcrc = crc32fast::hash(body);
        let lines = multipart(
            300,
            "begin=101 end=200",
            body,
            format!(
                "=yend size=100 part=2 pcrc32={pcrc:08X} crc32={:08x}",
                crc32fast::hash(&data)
            ),
        );
        let (part, out) = decode(&lines).unwrap();
        assert_eq!(out, body);
        assert_eq!(part.range, 100..200);
        assert_eq!(part.file_size, 300);
        assert_eq!(part.part_crc32, Some(pcrc));
        // The whole-file CRC is carried for verification over the assembled file.
        assert_eq!(part.file_crc32, Some(crc32fast::hash(&data)));

        // A single-byte part: [300, 300] -> [299, 300).
        let last = &data[299..];
        let lines = multipart(
            300,
            "begin=300 end=300",
            last,
            format!("=yend size=1 part=2 pcrc32={:08x}", crc32fast::hash(last)),
        );
        let (part, out) = decode(&lines).unwrap();
        assert_eq!(part.range, 299..300);
        assert_eq!(out, last);
    }

    #[test]
    fn invalid_part_bounds_are_rejected() {
        for bounds in ["begin=0 end=10", "begin=11 end=10", "begin=1 end=301"] {
            let mut decoder = YencDecoder::new(Vec::new());
            decoder
                .push_line(b"=ybegin part=2 total=3 line=128 size=300 name=f.bin")
                .unwrap();
            let result = decoder.push_line(format!("=ypart {bounds}").as_bytes());
            assert!(matches!(result, Err(DecodeError::Bounds)), "{bounds}");
            assert!(decoder.finish().is_err());
        }
    }

    #[test]
    fn multipart_requires_ypart_before_data() {
        let mut decoder = YencDecoder::new(Vec::new());
        decoder
            .push_line(b"=ybegin part=1 total=2 line=128 size=300 name=f.bin")
            .unwrap();
        assert!(matches!(
            decoder.push_line(&encode_line(b"data")),
            Err(DecodeError::Format)
        ));
    }

    #[test]
    fn part_crc_mismatch_is_rejected_and_poisons_decoder() {
        let data = every_byte(300);
        let body = &data[..100];
        let wrong = crc32fast::hash(body) ^ 1;
        let lines = multipart(
            300,
            "begin=1 end=100",
            body,
            format!("=yend size=100 part=2 pcrc32={wrong:08x}"),
        );
        let mut decoder = YencDecoder::new(Vec::new());
        let (trailer, content) = lines.split_last().unwrap();
        for line in content {
            decoder.push_line(line).unwrap();
        }
        assert!(matches!(
            decoder.push_line(trailer),
            Err(DecodeError::Checksum)
        ));
        assert!(matches!(
            decoder.push_line(trailer),
            Err(DecodeError::Format)
        ));
        assert!(matches!(decoder.finish(), Err(DecodeError::Format)));
    }

    #[test]
    fn single_part_file_crc_mismatch_is_rejected() {
        let data = every_byte(256);
        let wrong = crc32fast::hash(&data).wrapping_add(1);
        let lines = single_part(&data, format!("=yend size=256 crc32={wrong:08x}"));
        assert!(matches!(decode(&lines), Err(DecodeError::Checksum)));
    }

    #[test]
    fn size_mismatches_are_rejected() {
        let data = every_byte(256);
        let lines = single_part(&data, "=yend size=255".to_owned());
        assert!(matches!(decode(&lines), Err(DecodeError::Bounds)));

        // More payload than the header declared.
        let mut lines = single_part(&data, "=yend size=256".to_owned());
        lines[0] = b"=ybegin line=128 size=200 name=f.bin".to_vec();
        assert!(matches!(decode(&lines), Err(DecodeError::Bounds)));
    }

    #[test]
    fn missing_trailer_or_header_is_incomplete() {
        let data = every_byte(64);
        let mut lines = single_part(&data, "=yend size=64".to_owned());
        lines.pop();
        assert!(matches!(decode(&lines), Err(DecodeError::Format)));

        assert!(matches!(
            decode(&[encode_line(&data)]),
            Err(DecodeError::Format)
        ));
        assert!(matches!(
            decode(&[b"=ybegin line=128 size=64".to_vec()]),
            Err(DecodeError::Format)
        ));
    }
}
