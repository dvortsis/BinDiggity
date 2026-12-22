use super::xzver::{Fault, Inflater};
use super::{Error, Result, Tap};
use flate2::{Compression, Decompress, FlushDecompress, Status, write::DeflateEncoder};
use std::{io::Write, mem, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::client::TlsStream;

// Bound memory even when a peer never sends a newline, including after inflation.
const MAX_LINE: usize = 1024 * 1024;
const CHUNK: usize = 32 * 1024;
pub(super) const IO_TIMEOUT: Duration = Duration::from_secs(30);

pub(super) struct Wire {
    tls: TlsStream<TcpStream>,
    tap: Tap,
    /// Received bytes not yet charged to the bandwidth cap.
    owed: u64,
    encoder: Option<DeflateEncoder<Vec<u8>>>,
    decoder: Option<Decompress>,
    raw: Vec<u8>,
    raw_pos: usize,
    plain: Vec<u8>,
    pos: usize,
    stream_end: bool,
    chunk: Vec<u8>,
}

impl Wire {
    pub(super) fn new(tls: TlsStream<TcpStream>, tap: Tap) -> Self {
        Self {
            tls,
            tap,
            owed: 0,
            encoder: None,
            decoder: None,
            raw: Vec::new(),
            raw_pos: 0,
            plain: Vec::new(),
            pos: 0,
            stream_end: false,
            chunk: Vec::new(),
        }
    }

    pub(super) fn compress(&mut self) {
        self.raw = self.plain.split_off(self.pos);
        self.raw_pos = 0;
        self.encoder = Some(DeflateEncoder::new(Vec::new(), Compression::default()));
        self.decoder = Some(Decompress::new(false));
    }

    pub(super) fn compressed(&self) -> bool {
        self.encoder.is_some() && self.decoder.is_some()
    }

    pub(super) async fn command(&mut self, command: &str) -> Result<()> {
        let mut data = command.as_bytes().to_vec();
        data.extend_from_slice(b"\r\n");
        if let Some(enc) = &mut self.encoder {
            enc.write_all(&data)?;
            enc.flush()?;
            data = mem::take(enc.get_mut());
        }
        self.tap.record(data.len());
        timeout(IO_TIMEOUT, async {
            self.tls.write_all(&data).await?;
            self.tls.flush().await
        })
        .await
        .map_err(|_| Error::Interrupted)??;
        Ok(())
    }

    async fn refill(&mut self) -> Result<()> {
        self.plain.clear();
        self.pos = 0;
        // On the heap: a buffer this size would bloat every future that holds it.
        let mut chunk = mem::take(&mut self.chunk);
        chunk.resize(CHUNK, 0);
        let result = self.refill_with(&mut chunk).await;
        self.chunk = chunk;
        result
    }

    async fn refill_with(&mut self, chunk: &mut [u8]) -> Result<()> {
        loop {
            if self.stream_end {
                return Err(Error::Interrupted);
            }
            if let Some(dec) = &mut self.decoder {
                let before = (dec.total_in(), dec.total_out());
                let status = dec
                    .decompress(&self.raw[self.raw_pos..], chunk, FlushDecompress::None)
                    .map_err(|_| Error::Protocol)?;
                self.raw_pos += (dec.total_in() - before.0) as usize;
                let produced = (dec.total_out() - before.1) as usize;
                self.stream_end = status == Status::StreamEnd;
                if produced != 0 {
                    self.plain.extend_from_slice(&chunk[..produced]);
                    return Ok(());
                }
                if self.stream_end {
                    return Err(Error::Interrupted);
                }
                if self.raw_pos < self.raw.len() {
                    if dec.total_in() == before.0 {
                        return Err(Error::Protocol);
                    }
                    continue;
                }
            }
            let n = self.tls.read(chunk).await?;
            if n == 0 {
                return Err(Error::Interrupted);
            }
            self.tap.record(n);
            self.owed += n as u64;
            if self.decoder.is_none() {
                self.plain.extend_from_slice(&chunk[..n]);
                return Ok(());
            }
            self.raw.clear();
            self.raw.extend_from_slice(&chunk[..n]);
            self.raw_pos = 0;
        }
    }

    /// Waits for the bandwidth cap. Call it before each timed read, not inside one: waiting for
    /// the cap is not a stalled server.
    pub(super) async fn settle(&mut self) {
        self.tap.governor.pay(mem::take(&mut self.owed)).await;
    }

    pub(super) async fn line(&mut self) -> Result<Vec<u8>> {
        self.settle().await;
        timeout(IO_TIMEOUT, self.read_line())
            .await
            .map_err(|_| Error::Interrupted)?
    }

    /// The next byte, which stays unread.
    pub(super) async fn peek(&mut self) -> Result<u8> {
        self.fill().await?;
        Ok(self.plain[self.pos])
    }

    /// Waits until at least one byte is there.
    async fn fill(&mut self) -> Result<()> {
        if self.pos == self.plain.len() {
            self.settle().await;
            timeout(IO_TIMEOUT, self.refill())
                .await
                .map_err(|_| Error::Interrupted)??;
        }
        Ok(())
    }

    /// Reads one zlib stream and unpacks it. Bytes after it stay unread. After a
    /// fault the position in the connection is lost.
    pub(super) async fn zlib(&mut self, max: usize) -> Result<std::result::Result<Vec<u8>, Fault>> {
        let mut inflater = Inflater::new(true, max);
        loop {
            self.fill().await?;
            match inflater.push(&self.plain[self.pos..]) {
                Ok((used, ended)) => {
                    self.pos += used;
                    if ended {
                        return Ok(Ok(inflater.into_rows()));
                    }
                }
                Err(fault) => return Ok(Err(fault)),
            }
        }
    }

    /// Reads a multiline block through its terminating `.` line and returns it
    /// still dot-stuffed, without the terminator. The caller is positioned right
    /// after the status line, which counts as a line start.
    pub(super) async fn body(&mut self, max: usize) -> Result<Vec<u8>> {
        let mut body = Vec::new();
        loop {
            self.fill().await?;
            let from = body.len();
            body.extend_from_slice(&self.plain[self.pos..]);
            if let Some(end) = terminator(&body, from) {
                self.pos = self.plain.len() - (body.len() - end - 3);
                body.truncate(end);
                return if body.len() > max {
                    Err(Error::Limit)
                } else {
                    Ok(body)
                };
            }
            self.pos = self.plain.len();
            if body.len() > max.saturating_add(3) {
                return Err(Error::Limit);
            }
        }
    }

    async fn read_line(&mut self) -> Result<Vec<u8>> {
        let mut line = Vec::new();
        loop {
            if self.pos == self.plain.len() {
                self.refill().await?;
            }
            let available = &self.plain[self.pos..];
            let newline = available.iter().position(|&b| b == b'\n');
            let n = newline.map_or(available.len(), |i| i + 1);
            if n > MAX_LINE - line.len() {
                return Err(Error::Limit);
            }
            line.extend_from_slice(&available[..n]);
            self.pos += n;
            if newline.is_some() {
                if !line.ends_with(b"\r\n") {
                    return Err(Error::Protocol);
                }
                line.truncate(line.len() - 2);
                return Ok(line);
            }
        }
    }
}

/// Offset of the terminating `.\r\n` line, given that `body[..from]` holds none
/// apart from a possible prefix of one in its last bytes.
fn terminator(body: &[u8], from: usize) -> Option<usize> {
    if body.starts_with(b".\r\n") {
        return Some(0);
    }
    let mut at = from.saturating_sub(4);
    // A yEnc line never contains LF, so this visits about one byte per line.
    while let Some(i) = memchr::memchr(b'\n', &body[at..]) {
        let lf = at + i;
        if lf > 0 && body[lf - 1] == b'\r' && body[lf + 1..].starts_with(b".\r\n") {
            return Some(lf + 1);
        }
        at = lf + 1;
    }
    None
}

#[cfg(test)]
mod body_tests {
    use super::terminator;

    #[test]
    fn terminator_is_found_at_any_split_and_not_inside_stuffed_lines() {
        let body = b"a\r\n..b\r\n.. \r\nc.\r\n.\r\n222 next";
        let end = 17;
        assert_eq!(&body[end..end + 3], b".\r\n");
        for split in 0..body.len() {
            let first = terminator(&body[..split], 0);
            let found = first.or_else(|| terminator(body, split));
            assert_eq!(found, Some(end), "split at {split}");
        }
        assert_eq!(terminator(b".\r\n", 0), Some(0));
        assert_eq!(terminator(b"..\r\n", 0), None);
    }
}
