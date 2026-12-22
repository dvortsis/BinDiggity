use super::{DecodeError, Result};
use mail_parser::{MessageParser, MessageRef, PartKind};

#[derive(Debug, PartialEq, Eq)]
pub enum MimePayload {
    Text(String),
    Binary(Vec<u8>),
    Unsupported(String),
    Malformed,
}

#[derive(Debug)]
pub struct MimeLeaf {
    pub name: Option<String>,
    pub payload: MimePayload,
}

pub fn decode_mime(raw: &[u8]) -> Result<Vec<MimeLeaf>> {
    let message = MessageParser::new().parse(raw).ok_or(DecodeError::Format)?;
    let mut leaves = Vec::new();
    collect(message.root(), &mut leaves);
    Ok(leaves)
}

fn collect(message: MessageRef<'_>, leaves: &mut Vec<MimeLeaf>) {
    for part in message.parts() {
        let transfer = part
            .content_transfer_encoding()
            .unwrap_or("7bit")
            .trim()
            .to_ascii_lowercase();
        let charset = part.content_type().and_then(|c| c.attribute("charset"));
        let payload = if !matches!(
            transfer.as_str(),
            "7bit" | "8bit" | "binary" | "base64" | "quoted-printable"
        ) {
            MimePayload::Unsupported(transfer)
        } else if part.has_problems() {
            MimePayload::Malformed
        } else {
            match part.kind() {
                PartKind::Multipart => continue,
                PartKind::Message(inner) => {
                    collect(inner, leaves);
                    continue;
                }
                PartKind::Text | PartKind::Html => {
                    if let Some(label) = charset {
                        match encoding_rs::Encoding::for_label(label.as_bytes()) {
                            None => MimePayload::Unsupported(label.to_owned()),
                            Some(enc)
                                if matches!(transfer.as_str(), "7bit" | "8bit" | "binary") =>
                            {
                                let (s, _, errors) = enc.decode(part.raw_body());
                                if errors {
                                    MimePayload::Malformed
                                } else {
                                    MimePayload::Text(s.into_owned())
                                }
                            }
                            Some(_) => match part.text_checked() {
                                Some((s, probs)) if probs.is_empty() => {
                                    MimePayload::Text(s.into_owned())
                                }
                                _ => MimePayload::Malformed,
                            },
                        }
                    } else {
                        match part.text_checked() {
                            Some((s, probs)) if probs.is_empty() => {
                                MimePayload::Text(s.into_owned())
                            }
                            _ => MimePayload::Malformed,
                        }
                    }
                }
                PartKind::Binary | PartKind::InlineBinary => {
                    let (bytes, probs) = part.decoded_checked();
                    if probs.is_empty() {
                        MimePayload::Binary(bytes.into_owned())
                    } else {
                        MimePayload::Malformed
                    }
                }
            }
        };
        leaves.push(MimeLeaf {
            name: part.attachment_name().map(str::to_owned),
            payload,
        });
    }
}

/// Decode a single traditional begin/zero/end uuencode block. The untrusted
/// filename is metadata only and never opened as a filesystem path.
pub fn decode_uuencode(raw: &[u8]) -> Result<(Vec<u8>, Vec<u8>)> {
    let mut lines = raw
        .split(|&b| b == b'\n')
        .map(|l| l.strip_suffix(b"\r").unwrap_or(l));
    let header = lines
        .next()
        .and_then(|l| l.strip_prefix(b"begin "))
        .ok_or(DecodeError::Format)?;
    let split = header
        .iter()
        .position(|&b| b == b' ')
        .ok_or(DecodeError::Format)?;
    let (mode, name) = (&header[..split], &header[split + 1..]);
    if mode.len() != 3 || !mode.iter().all(|b| matches!(b, b'0'..=b'7')) || name.is_empty() {
        return Err(DecodeError::Format);
    }
    let mut data = Vec::new();
    while let Some(line) = lines.next() {
        let (&count, encoded) = line.split_first().ok_or(DecodeError::Format)?;
        let n = usize::from(sextet(count)?);
        if n > 45 || encoded.len() != n.div_ceil(3) * 4 {
            return Err(DecodeError::Format);
        }
        if n == 0 {
            if lines.next() != Some(b"end".as_slice()) || lines.any(|l| !l.is_empty()) {
                return Err(DecodeError::Format);
            }
            return Ok((name.to_vec(), data));
        }
        let mut remaining = n;
        for group in encoded.as_chunks::<4>().0 {
            let [a, b, c, d] = [
                sextet(group[0])?,
                sextet(group[1])?,
                sextet(group[2])?,
                sextet(group[3])?,
            ];
            let decoded = [(a << 2) | (b >> 4), (b << 4) | (c >> 2), (c << 6) | d];
            let take = remaining.min(3);
            data.extend_from_slice(&decoded[..take]);
            remaining -= take;
        }
    }
    Err(DecodeError::Format)
}

/// One article of a uuencoded post. Posters split the encoded text at line ends, so
/// each article decodes on its own, but only the first has `begin` and the last `end`.
#[derive(Debug, PartialEq, Eq)]
pub struct UuFragment {
    pub name: Option<Vec<u8>>,
    pub ended: bool,
    pub data: Vec<u8>,
}

/// Decodes the uuencoded lines of one article body (CRLF line ends, dot-unstuffed).
/// Text before the first encoded line and after the last one is ignored. Trailing
/// spaces that a gateway stripped from a line are restored.
pub fn decode_uu_fragment(body: &[u8]) -> Result<UuFragment> {
    let mut lines = body
        .split(|&b| b == b'\n')
        .map(|l| l.strip_suffix(b"\r").unwrap_or(l))
        .peekable();
    let mut fragment = UuFragment {
        name: None,
        ended: false,
        data: Vec::with_capacity(body.len() / 4 * 3),
    };
    // A full line carries 45 bytes and starts with 'M'. A shorter one is only
    // trusted after `begin`, because ordinary words can look like one.
    let full = |l: &[u8]| l.first() == Some(&b'M') && uu_line(l).is_some();
    loop {
        let line = lines.peek().ok_or(DecodeError::Format)?;
        if let Some(rest) = line.strip_prefix(b"begin ") {
            if let [m @ .., b' '] = rest.get(..4).unwrap_or_default()
                && m.iter().all(|b| matches!(b, b'0'..=b'7'))
                && rest.len() > 4
            {
                fragment.name = Some(rest[4..].to_vec());
                lines.next();
                break;
            }
        } else if full(line) {
            break;
        }
        lines.next();
    }
    let mut zero = false;
    for line in lines {
        if line == b"end" && (zero || !fragment.data.is_empty()) {
            fragment.ended = true;
            break;
        }
        if line.is_empty() {
            continue;
        }
        let Some(data) = uu_line(line) else { break };
        zero = data.is_empty();
        fragment.data.extend_from_slice(&data);
    }
    if fragment.data.is_empty() && !fragment.ended {
        return Err(DecodeError::Format);
    }
    Ok(fragment)
}

fn uu_line(line: &[u8]) -> Option<Vec<u8>> {
    let (&count, encoded) = line.split_first()?;
    let n = usize::from(sextet(count).ok()?);
    let width = n.div_ceil(3) * 4;
    // Some encoders append a checksum character.
    if n > 45 || encoded.len() > width + 1 {
        return None;
    }
    let mut out = Vec::with_capacity(n + 2);
    for at in (0..width).step_by(4) {
        let mut v = [0u8; 4];
        for (i, v) in v.iter_mut().enumerate() {
            *v = sextet(encoded.get(at + i).copied().unwrap_or(b' ')).ok()?;
        }
        let [a, b, c, d] = v;
        out.extend_from_slice(&[(a << 2) | (b >> 4), (b << 4) | (c >> 2), (c << 6) | d]);
    }
    out.truncate(n);
    Some(out)
}

fn sextet(byte: u8) -> Result<u8> {
    if !(32..=96).contains(&byte) {
        return Err(DecodeError::Format);
    }
    Ok((byte - 32) & 63)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uu_encode(data: &[u8]) -> Vec<String> {
        data.chunks(45)
            .map(|chunk| {
                let mut line = String::from((32 + chunk.len() as u8) as char);
                for g in chunk.chunks(3) {
                    let b = [g[0], *g.get(1).unwrap_or(&0), *g.get(2).unwrap_or(&0)];
                    for v in [
                        b[0] >> 2,
                        (b[0] & 3) << 4 | b[1] >> 4,
                        (b[1] & 15) << 2 | b[2] >> 6,
                        b[2] & 63,
                    ] {
                        line.push(if v == 0 { '`' } else { (32 + v) as char });
                    }
                }
                line
            })
            .collect()
    }

    #[test]
    fn uu_fragments_rejoin_in_order_and_ignore_surrounding_text() {
        let data: Vec<u8> = (0..1000u32).map(|i| (i * 7 % 256) as u8).collect();
        let lines = uu_encode(&data);
        let first = format!(
            "Holiday picture, part 1\r\n\r\nbegin 644 my photo.jpg\r\n{}\r\n",
            lines[..10].join("\r\n")
        );
        let last = format!(
            "part 2\r\n{}\r\n`\r\nend\r\n-- \r\nsignature\r\n",
            lines[10..].join("\r\n")
        );
        let a = decode_uu_fragment(first.as_bytes()).unwrap();
        let b = decode_uu_fragment(last.as_bytes()).unwrap();
        assert_eq!(a.name.as_deref(), Some(&b"my photo.jpg"[..]));
        assert!(!a.ended && b.ended && b.name.is_none());
        assert_eq!([a.data, b.data].concat(), data);
        assert!(decode_uu_fragment(b"just some text\r\nand more\r\n").is_err());
    }

    #[test]
    fn decode_uuencode_and_mime_base64_attachments() {
        let uu = b"begin 644 hello.txt\r\n%2&5L;&\\`\r\n`\r\nend\r\n";
        let (name, bytes) = decode_uuencode(uu).unwrap();
        assert_eq!(name, b"hello.txt");
        assert_eq!(bytes, b"Hello");

        let mime = concat!(
            "From: a@b.test\r\n",
            "Subject: MIME\r\n",
            "Content-Type: multipart/mixed; boundary=\"bnd\"\r\n",
            "\r\n",
            "--bnd\r\n",
            "Content-Type: text/plain; charset=utf-8\r\n",
            "\r\n",
            "body text\r\n",
            "--bnd\r\n",
            "Content-Type: application/octet-stream; name=\"data.bin\"\r\n",
            "Content-Transfer-Encoding: base64\r\n",
            "\r\n",
            "AQIDBA==\r\n",
            "--bnd--\r\n",
        );
        let leaves = decode_mime(mime.as_bytes()).unwrap();
        assert_eq!(leaves.len(), 2);
        assert!(matches!(&leaves[0].payload, MimePayload::Text(t) if t.trim() == "body text"));
        assert_eq!(leaves[1].name.as_deref(), Some("data.bin"));
        assert_eq!(leaves[1].payload, MimePayload::Binary(vec![1, 2, 3, 4]));
    }
}
