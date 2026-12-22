//! Display text for raw Usenet header bytes: RFC 2047 encoded words and
//! undeclared 8-bit charsets.

use mail_parser::Encoding;
use std::borrow::Cow;

/// Decode encoded words, joining adjacent ones as RFC 2047 section 6.2 requires.
/// Anything malformed stays exactly as received.
pub(super) fn decode_header_text(raw: &[u8]) -> String {
    let text = decode_unlabelled(raw);
    if !text.contains("=?") {
        return text.into_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_ref();
    // Bytes of consecutive words in one charset. Encoders split multi-byte
    // characters between words, so decode them together.
    let mut run: Option<(&'static encoding_rs::Encoding, Vec<u8>)> = None;
    while let Some(start) = rest.find("=?") {
        let (gap, tail) = rest.split_at(start);
        let word = encoded_word(tail);
        if word.is_none() || run.is_none() || !gap.trim().is_empty() {
            flush(&mut run, &mut out);
            out.push_str(gap);
        }
        let Some((charset, bytes, len)) = word else {
            out.push_str("=?");
            rest = &tail[2..];
            continue;
        };
        match &mut run {
            Some((current, buffer)) if *current == charset => buffer.extend(bytes),
            _ => {
                flush(&mut run, &mut out);
                run = Some((charset, bytes));
            }
        }
        rest = &tail[len..];
    }
    flush(&mut run, &mut out);
    out.push_str(rest);
    // A decoded word can smuggle line breaks or NULs into display text.
    out.replace(|c: char| c.is_control() && c != '\t', " ")
}

fn flush(run: &mut Option<(&'static encoding_rs::Encoding, Vec<u8>)>, out: &mut String) {
    if let Some((charset, bytes)) = run.take() {
        out.push_str(&charset.decode_without_bom_handling(&bytes).0);
    }
}

fn decode_unlabelled(raw: &[u8]) -> Cow<'_, str> {
    match std::str::from_utf8(raw) {
        Ok(text) => Cow::Borrowed(text),
        // Old posts carry unlabelled Latin-1. Every byte maps to a character, so
        // distinct names stay distinct instead of collapsing to U+FFFD.
        Err(_) => encoding_rs::WINDOWS_1252.decode_without_bom_handling(raw).0,
    }
}

/// Parse `=?charset[*lang]?B|Q?text?=` at the start of `text`; returns its length too.
fn encoded_word(text: &str) -> Option<(&'static encoding_rs::Encoding, Vec<u8>, usize)> {
    let mut fields = text.strip_prefix("=?")?.splitn(3, '?');
    let (label, encoding, tail) = (fields.next()?, fields.next()?, fields.next()?);
    let payload = &tail[..tail.find("?=")?];
    let charset = label.split('*').next()?;
    let codec = encoding_rs::Encoding::for_label(charset.as_bytes())?;
    let bytes = match encoding {
        "B" | "b" => {
            let (bytes, malformed) = Encoding::Base64.decode_checked(payload.as_bytes());
            (!malformed && payload.trim_end_matches('=').len() % 4 != 1)
                .then(|| bytes.into_owned())?
        }
        "Q" | "q" => decode_q(payload)?,
        _ => return None,
    };
    let len = 2 + label.len() + 1 + encoding.len() + 1 + payload.len() + 2;
    Some((codec, bytes, len))
}

fn decode_q(payload: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(payload.len());
    let mut bytes = payload.bytes();
    while let Some(b) = bytes.next() {
        out.push(match b {
            b'_' => b' ',
            b'=' => {
                let mut hex = || char::from(bytes.next()?).to_digit(16);
                (hex()? * 16 + hex()?) as u8
            }
            _ => b,
        });
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::decode_header_text as decode;

    #[test]
    fn encoded_words_and_legacy_bytes_become_display_text() {
        for (raw, expected) in [
            (&b"plain [1/2] text"[..], "plain [1/2] text"),
            (b"=?UTF-8?Q?Caf=C3=A9_photos?= (1/3)", "Café photos (1/3)"),
            (b"=?iso-8859-1?q?Caf=E9?=", "Café"),
            (b"=?UTF-8*en?B?Q2Fmw6k=?=", "Café"),
            // One character split over two words, and folded white space between them.
            (b"=?utf-8?B?w?= x", "=?utf-8?B?w?= x"),
            (b"=?utf-8?Q?=C3?= \t=?utf-8?Q?=A9?= z", "é z"),
            (b"=?utf-8?Q?a?= b =?utf-8?Q?c?=", "a b c"),
            // Unknown charset, unknown encoding, truncation.
            (b"=?x-nope?Q?a?=", "=?x-nope?Q?a?="),
            (b"=?utf-8?X?a?=", "=?utf-8?X?a?="),
            (b"what=?", "what=?"),
            (b"=?utf-8?Q?a=0D=0Ab?=", "a  b"),
            (b"Caf\xe9.jpg", "Café.jpg"),
            ("Café.jpg".as_bytes(), "Café.jpg"),
        ] {
            assert_eq!(decode(raw), expected, "{}", String::from_utf8_lossy(raw));
        }
    }
}
