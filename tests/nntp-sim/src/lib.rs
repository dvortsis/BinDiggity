//! Lead-owned independent RFC 3977 / RFC 4643 / RFC 8054 / RFC 8143 NNTP test simulator.
//! Implementation workers MUST NOT modify this crate to fit their code.

use flate2::write::DeflateEncoder;
use flate2::{Compress, Compression, Decompress, FlushCompress, FlushDecompress, Status};
use rcgen::generate_simple_self_signed;
use rustls_pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::server::TlsStream;

#[derive(Clone, Debug)]
pub struct SimArticle {
    pub article_number: u64,
    pub message_id: String,
    pub subject: String,
    pub from: String,
    pub date: String,
    pub declared_bytes: u64,
    pub raw_body_lines: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SimFault {
    TruncatedMultilineBeforeDot,
    InvalidLineInOverviewAtIndex(usize),
    DropConnectionOnCommand(String),
}

#[derive(Clone, Debug)]
pub struct SimGroup {
    pub name: String,
    pub articles: BTreeMap<u64, SimArticle>,
}

#[derive(Clone, Debug)]
pub struct SimConfig {
    pub require_auth: bool,
    pub expected_user: String,
    pub expected_pass: String,
    pub supports_compress_deflate: bool,
    pub groups: HashMap<String, SimGroup>,
    pub fault: Option<SimFault>,
}

impl Default for SimConfig {
    fn default() -> Self {
        Self {
            require_auth: false,
            expected_user: "testuser".to_string(),
            expected_pass: "testpass".to_string(),
            supports_compress_deflate: true,
            groups: HashMap::new(),
            fault: None,
        }
    }
}

pub struct SimHandle {
    pub addr: SocketAddr,
    pub cert_der: Vec<u8>,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

impl Drop for SimHandle {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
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

pub struct SimServer;

impl SimServer {
    pub async fn start(config: SimConfig) -> Result<SimHandle, String> {
        let cert =
            generate_simple_self_signed(vec!["localhost".to_string(), "127.0.0.1".to_string()])
                .map_err(|e| format!("rcgen failed: {e}"))?;
        let cert_der = cert.cert.der().to_vec();
        let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(cert.key_pair.serialize_der()));

        #[allow(deprecated)]
        let ring_provider = tokio_rustls::rustls::crypto::ring::default_provider();
        let tls_cfg =
            tokio_rustls::rustls::ServerConfig::builder_with_provider(Arc::new(ring_provider))
                .with_safe_default_protocol_versions()
                .map_err(|e| format!("rustls versions: {e}"))?
                .with_no_client_auth()
                .with_single_cert(vec![CertificateDer::from(cert_der.clone())], key_der)
                .map_err(|e| format!("rustls ServerConfig failed: {e}"))?;

        let acceptor = TlsAcceptor::from(Arc::new(tls_cfg));
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| format!("bind failed: {e}"))?;
        let addr = listener
            .local_addr()
            .map_err(|e| format!("local_addr: {e}"))?;

        let shared_cfg = Arc::new(config);
        let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();

        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => break,
                    accept_res = listener.accept() => {
                        let Ok((tcp, _)) = accept_res else { break };
                        let acc = acceptor.clone();
                        let cfg = shared_cfg.clone();
                        tokio::spawn(async move {
                            if let Ok(tls) = acc.accept(tcp).await {
                                let _ = handle_client(tls, cfg).await;
                            }
                        });
                    }
                }
            }
        });

        Ok(SimHandle {
            addr,
            cert_der,
            shutdown_tx: Some(shutdown_tx),
        })
    }
}

struct SessionStream {
    tls: TlsStream<TcpStream>,
    deflate_active: bool,
    compressor: Compress,
    decompressor: Decompress,
    read_plain_buf: Vec<u8>,
    raw_in_buf: Vec<u8>,
}

impl SessionStream {
    fn new(tls: TlsStream<TcpStream>) -> Self {
        Self {
            tls,
            deflate_active: false,
            compressor: Compress::new(Compression::default(), false),
            decompressor: Decompress::new(false),
            read_plain_buf: Vec::new(),
            raw_in_buf: Vec::new(),
        }
    }

    async fn write_bytes(&mut self, data: &[u8]) -> std::io::Result<()> {
        if !self.deflate_active {
            self.tls.write_all(data).await?;
            self.tls.flush().await?;
            return Ok(());
        }
        let mut out = vec![0u8; data.len() + 128];
        let mut offset = 0usize;
        loop {
            let before_in = self.compressor.total_in();
            let before_out = self.compressor.total_out();
            let status = self
                .compressor
                .compress(&data[offset..], &mut out, FlushCompress::Sync)
                .map_err(std::io::Error::other)?;
            let consumed = (self.compressor.total_in() - before_in) as usize;
            let produced = (self.compressor.total_out() - before_out) as usize;
            offset += consumed;
            if produced > 0 {
                self.tls.write_all(&out[..produced]).await?;
            }
            if offset >= data.len() && (status == Status::Ok || produced < out.len()) {
                break;
            }
        }
        self.tls.flush().await?;
        Ok(())
    }

    async fn read_line_crlf(&mut self) -> std::io::Result<Option<String>> {
        loop {
            if let Some(pos) = self.read_plain_buf.windows(2).position(|w| w == b"\r\n") {
                let line_bytes: Vec<u8> = self.read_plain_buf.drain(..pos + 2).collect();
                let s = String::from_utf8_lossy(&line_bytes[..pos]).into_owned();
                return Ok(Some(s));
            }
            let mut tmp = [0u8; 4096];
            let n = self.tls.read(&mut tmp).await?;
            if n == 0 {
                return Ok(None);
            }
            if !self.deflate_active {
                self.read_plain_buf.extend_from_slice(&tmp[..n]);
            } else {
                self.raw_in_buf.extend_from_slice(&tmp[..n]);
                loop {
                    let mut out = [0u8; 8192];
                    let before_in = self.decompressor.total_in();
                    let before_out = self.decompressor.total_out();
                    let status = self
                        .decompressor
                        .decompress(&self.raw_in_buf, &mut out, FlushDecompress::Sync)
                        .map_err(std::io::Error::other)?;
                    let consumed = (self.decompressor.total_in() - before_in) as usize;
                    let produced = (self.decompressor.total_out() - before_out) as usize;
                    self.raw_in_buf.drain(..consumed);
                    self.read_plain_buf.extend_from_slice(&out[..produced]);
                    if consumed == 0 && produced == 0 {
                        break;
                    }
                    if status == Status::StreamEnd || self.raw_in_buf.is_empty() {
                        break;
                    }
                }
            }
        }
    }
}

async fn handle_client(tls: TlsStream<TcpStream>, cfg: Arc<SimConfig>) -> std::io::Result<()> {
    let mut sess = SessionStream::new(tls);
    sess.write_bytes(b"200 bindiggity-nntp-sim ready\r\n")
        .await?;

    let mut authenticated = !cfg.require_auth;
    let mut pending_user: Option<String> = None;
    let mut selected_group: Option<String> = None;

    while let Some(line) = sess.read_line_crlf().await? {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.splitn(2, ' ');
        let cmd = parts.next().unwrap_or("").to_ascii_uppercase();
        let arg = parts.next().unwrap_or("").trim();

        if let Some(SimFault::DropConnectionOnCommand(ref target)) = cfg.fault
            && cmd.eq_ignore_ascii_case(target)
        {
            return Ok(());
        }

        match cmd.as_str() {
            "CAPABILITIES" => {
                let mut caps = vec![
                    "VERSION 2".to_string(),
                    "READER".to_string(),
                    "OVER".to_string(),
                ];
                if !authenticated {
                    caps.push("AUTHINFO USER".to_string());
                }
                if cfg.supports_compress_deflate {
                    caps.push("COMPRESS DEFLATE".to_string());
                }
                let mut buf = b"101 Capability list:\r\n".to_vec();
                buf.extend_from_slice(&format_multiline_dot_stuffed(&caps));
                sess.write_bytes(&buf).await?;
            }
            "MODE" if arg.eq_ignore_ascii_case("READER") => {
                sess.write_bytes(b"200 Posting prohibited\r\n").await?;
            }
            "AUTHINFO" => {
                let mut sub = arg.splitn(2, ' ');
                let subcmd = sub.next().unwrap_or("").to_ascii_uppercase();
                let val = sub.next().unwrap_or("");
                match subcmd.as_str() {
                    "USER" => {
                        pending_user = Some(val.to_string());
                        sess.write_bytes(b"381 Password required\r\n").await?;
                    }
                    "PASS" => {
                        if pending_user.as_deref() == Some(cfg.expected_user.as_str())
                            && val == cfg.expected_pass
                        {
                            authenticated = true;
                            sess.write_bytes(b"281 Authentication accepted\r\n").await?;
                        } else {
                            sess.write_bytes(b"481 Authentication rejected\r\n").await?;
                        }
                    }
                    _ => sess.write_bytes(b"501 Syntax error\r\n").await?,
                }
            }
            "COMPRESS" if arg.eq_ignore_ascii_case("DEFLATE") => {
                if !cfg.supports_compress_deflate {
                    sess.write_bytes(b"503 Compression not supported\r\n")
                        .await?;
                } else {
                    sess.write_bytes(b"206 Compression active\r\n").await?;
                    sess.deflate_active = true;
                }
            }
            "QUIT" => {
                sess.write_bytes(b"205 Closing connection\r\n").await?;
                break;
            }
            _ if !authenticated => {
                sess.write_bytes(b"480 Authentication required\r\n").await?;
            }
            "GROUP" => {
                if let Some(grp) = cfg.groups.get(arg) {
                    selected_group = Some(arg.to_string());
                    let count = grp.articles.len();
                    let low = grp.articles.keys().next().copied().unwrap_or(0);
                    let high = grp.articles.keys().next_back().copied().unwrap_or(0);
                    let resp = format!("211 {count} {low} {high} {arg}\r\n");
                    sess.write_bytes(resp.as_bytes()).await?;
                } else {
                    sess.write_bytes(b"411 No such newsgroup\r\n").await?;
                }
            }
            "OVER" | "XOVER" => {
                let Some(ref gname) = selected_group else {
                    sess.write_bytes(b"412 No newsgroup selected\r\n").await?;
                    continue;
                };
                let grp = &cfg.groups[gname];
                let (lo, hi) = parse_range(arg);
                let mut rows: Vec<String> = Vec::new();
                for (idx, (&num, art)) in grp.articles.range(lo..=hi).enumerate() {
                    if let Some(SimFault::InvalidLineInOverviewAtIndex(bad_idx)) = cfg.fault
                        && idx == bad_idx
                    {
                        rows.push("MALFORMED_OVERVIEW_LINE_NO_TABS".to_string());
                        continue;
                    }
                    let line_cnt = art.raw_body_lines.len();
                    rows.push(format!(
                        "{num}\t{}\t{}\t{}\t{}\t\t{}\t{line_cnt}",
                        art.subject, art.from, art.date, art.message_id, art.declared_bytes
                    ));
                }
                if rows.is_empty() {
                    sess.write_bytes(b"423 No articles in that range\r\n")
                        .await?;
                } else if matches!(cfg.fault, Some(SimFault::TruncatedMultilineBeforeDot)) {
                    let mut buf = b"224 Overview information follows\r\n".to_vec();
                    buf.extend_from_slice(rows[0].as_bytes());
                    buf.extend_from_slice(b"\r\n");
                    sess.write_bytes(&buf).await?;
                    return Ok(());
                } else {
                    let mut buf = b"224 Overview information follows\r\n".to_vec();
                    buf.extend_from_slice(&format_multiline_dot_stuffed(&rows));
                    sess.write_bytes(&buf).await?;
                }
            }
            "BODY" | "ARTICLE" | "STAT" => {
                let found = lookup_article(&cfg, selected_group.as_deref(), arg);
                let Some(art) = found else {
                    let code = if arg.starts_with('<') {
                        "430 No such article\r\n"
                    } else {
                        "423 No such article number\r\n"
                    };
                    sess.write_bytes(code.as_bytes()).await?;
                    continue;
                };
                match cmd.as_str() {
                    "STAT" => {
                        let resp = format!("223 {} {}\r\n", art.article_number, art.message_id);
                        sess.write_bytes(resp.as_bytes()).await?;
                    }
                    "BODY" => {
                        if matches!(cfg.fault, Some(SimFault::TruncatedMultilineBeforeDot)) {
                            let hdr = format!(
                                "222 {} {}\r\npartial\r\n",
                                art.article_number, art.message_id
                            );
                            sess.write_bytes(hdr.as_bytes()).await?;
                            return Ok(());
                        }
                        let mut buf = format!("222 {} {}\r\n", art.article_number, art.message_id)
                            .into_bytes();
                        buf.extend_from_slice(&format_multiline_dot_stuffed(&art.raw_body_lines));
                        sess.write_bytes(&buf).await?;
                    }
                    "ARTICLE" => {
                        let mut lines = vec![
                            format!("From: {}", art.from),
                            format!("Subject: {}", art.subject),
                            format!("Date: {}", art.date),
                            format!("Message-ID: {}", art.message_id),
                            String::new(),
                        ];
                        lines.extend(art.raw_body_lines.clone());
                        let mut buf = format!("220 {} {}\r\n", art.article_number, art.message_id)
                            .into_bytes();
                        buf.extend_from_slice(&format_multiline_dot_stuffed(&lines));
                        sess.write_bytes(&buf).await?;
                    }
                    _ => {}
                }
            }
            _ => {
                sess.write_bytes(b"500 Unknown command\r\n").await?;
            }
        }
    }
    Ok(())
}

fn parse_range(arg: &str) -> (u64, u64) {
    if let Some((a, b)) = arg.split_once('-') {
        let lo = a.trim().parse::<u64>().unwrap_or(0);
        let hi = if b.trim().is_empty() {
            u64::MAX
        } else {
            b.trim().parse::<u64>().unwrap_or(lo)
        };
        (lo, hi)
    } else {
        let single = arg.trim().parse::<u64>().unwrap_or(0);
        (single, single)
    }
}

fn lookup_article<'a>(
    cfg: &'a SimConfig,
    selected_group: Option<&str>,
    arg: &str,
) -> Option<&'a SimArticle> {
    if arg.starts_with('<') {
        for grp in cfg.groups.values() {
            for art in grp.articles.values() {
                if art.message_id == arg {
                    return Some(art);
                }
            }
        }
        None
    } else if let Ok(num) = arg.parse::<u64>() {
        let gname = selected_group?;
        cfg.groups.get(gname)?.articles.get(&num)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls_pki_types::ServerName;
    use std::sync::Arc;
    use tokio_rustls::TlsConnector;

    #[test]
    fn dot_stuffing_preserves_leading_dots() {
        let formatted = format_multiline_dot_stuffed(&[".hidden".to_string(), "ok".to_string()]);
        assert_eq!(formatted, b"..hidden\r\nok\r\n.\r\n");
    }

    #[tokio::test]
    async fn tls_sim_server_serves_greeting_and_quit() {
        let sim = SimServer::start(SimConfig::default()).await.unwrap();

        let mut roots = tokio_rustls::rustls::RootCertStore::empty();
        roots
            .add(CertificateDer::from(sim.cert_der.clone()))
            .unwrap();
        #[allow(deprecated)]
        let ring_provider = tokio_rustls::rustls::crypto::ring::default_provider();
        let client_cfg =
            tokio_rustls::rustls::ClientConfig::builder_with_provider(Arc::new(ring_provider))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_root_certificates(roots)
                .with_no_client_auth();

        let connector = TlsConnector::from(Arc::new(client_cfg));
        let tcp = TcpStream::connect(sim.addr).await.unwrap();
        let mut tls = connector
            .connect(ServerName::try_from("localhost").unwrap(), tcp)
            .await
            .unwrap();

        let mut buf = [0u8; 256];
        let n = tls.read(&mut buf).await.unwrap();
        let greeting = String::from_utf8_lossy(&buf[..n]);
        assert!(greeting.starts_with("200 "), "greeting={greeting}");

        tls.write_all(b"QUIT\r\n").await.unwrap();
        tls.flush().await.unwrap();
        let n2 = tls.read(&mut buf).await.unwrap();
        let bye = String::from_utf8_lossy(&buf[..n2]);
        assert!(bye.starts_with("205 "), "bye={bye}");
    }
}
