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

fn sextet(byte: u8) -> Result<u8> {
    if !(32..=96).contains(&byte) {
        return Err(DecodeError::Format);
    }
    Ok((byte - 32) & 63)
}

#[cfg(test)]
mod tests {
    use super::*;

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
