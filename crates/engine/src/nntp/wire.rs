use super::{Error, Result};
use flate2::{Compression, Decompress, FlushDecompress, Status, write::DeflateEncoder};
use std::{io::Write, mem, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::client::TlsStream;

// Bound memory even when a peer never sends a newline, including after inflation.
const MAX_LINE: usize = 1024 * 1024;
const CHUNK: usize = 8192;
pub(super) const IO_TIMEOUT: Duration = Duration::from_secs(30);

pub(super) struct Wire {
    tls: TlsStream<TcpStream>,
    encoder: Option<DeflateEncoder<Vec<u8>>>,
    decoder: Option<Decompress>,
    raw: Vec<u8>,
    raw_pos: usize,
    plain: Vec<u8>,
    pos: usize,
    stream_end: bool,
}

impl Wire {
    pub(super) fn new(tls: TlsStream<TcpStream>) -> Self {
        Self {
            tls,
            encoder: None,
            decoder: None,
            raw: Vec::new(),
            raw_pos: 0,
            plain: Vec::new(),
            pos: 0,
            stream_end: false,
        }
    }

    pub(super) fn compress(&mut self) {
        self.raw = self.plain.split_off(self.pos);
        self.raw_pos = 0;
        self.encoder = Some(DeflateEncoder::new(Vec::new(), Compression::default()));
        self.decoder = Some(Decompress::new(false));
    }

    #[cfg(test)]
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
        let mut chunk = [0; CHUNK];
        loop {
            if self.stream_end {
                return Err(Error::Interrupted);
            }
            if let Some(dec) = &mut self.decoder {
                let before = (dec.total_in(), dec.total_out());
                let status = dec
                    .decompress(&self.raw[self.raw_pos..], &mut chunk, FlushDecompress::None)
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
            let n = self.tls.read(&mut chunk).await?;
            if n == 0 {
                return Err(Error::Interrupted);
            }
            if self.decoder.is_none() {
                self.plain.extend_from_slice(&chunk[..n]);
                return Ok(());
            }
            self.raw.clear();
            self.raw.extend_from_slice(&chunk[..n]);
            self.raw_pos = 0;
        }
    }

    pub(super) async fn line(&mut self) -> Result<Vec<u8>> {
        timeout(IO_TIMEOUT, self.read_line())
            .await
            .map_err(|_| Error::Interrupted)?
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
