//! Lead-owned independent RFC 3977 / RFC 8054 / RFC 8143 NNTP test simulator.
//! Implementation workers MUST NOT modify this crate to fit their code.

use flate2::Compression;
use flate2::write::DeflateEncoder;
use std::collections::BTreeMap;
use std::io::Write;

#[derive(Clone, Debug)]
pub struct SimArticle {
    pub article_number: u64,
    pub message_id: String,
    pub subject: String,
    pub from: String,
    pub date: String,
    pub raw_body_lines: Vec<String>,
}

#[derive(Clone, Debug)]
pub enum SimFault {
    TruncatedMultilineBeforeDot,
    InvalidLineInOverview,
    EpochRenumberedReset,
}

#[derive(Clone, Debug)]
pub struct SimTranscript {
    pub group_name: String,
    pub articles: BTreeMap<u64, SimArticle>,
    pub supports_compress_deflate: bool,
    pub fault: Option<SimFault>,
}

pub fn compress_deflate_payload(raw: &[u8]) -> Vec<u8> {
    let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
    enc.write_all(raw).unwrap();
    enc.finish().unwrap()
}

/// Formats an NNTP multiline block with RFC 3977 dot-stuffing and terminal `.\r\n`.
pub fn format_multiline_dot_stuffed(lines: &[String]) -> Vec<u8> {
    let mut out = Vec::new();
    for line in lines {
        if line.starts_with('.') {
            out.push(b'.');
        }
        out.extend_from_slice(line.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(b".\r\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dot_stuffing_preserves_leading_dots() {
        let formatted = format_multiline_dot_stuffed(&[".hidden".to_string(), "ok".to_string()]);
        assert_eq!(formatted, b"..hidden\r\nok\r\n.\r\n");
    }
}
