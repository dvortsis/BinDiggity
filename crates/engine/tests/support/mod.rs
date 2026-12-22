//! A TLS NNTP server that makes article bodies up on the fly, so tests can serve files of
//! any size without holding them, plus the catalog rows that describe those files.
#![allow(dead_code)]

use bindiggity_contracts::{FileId, ProviderEndpointId};
use bindiggity_engine::nntp::{Endpoint, Pool};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio_rustls::rustls;

pub type BodyFn = dyn Fn(&str) -> Option<Vec<u8>> + Send + Sync;

pub struct Server {
    pub port: u16,
    pub cert: Vec<u8>,
    pub stats: Arc<Stats>,
    task: tokio::task::JoinHandle<()>,
}

#[derive(Default)]
pub struct Stats {
    pub bodies: AtomicUsize,
    pub connections: AtomicUsize,
    /// Every requested message-ID with the number of requests.
    pub requests: Mutex<HashMap<String, usize>>,
    /// Closes the connection instead of answering once this many bodies were sent.
    pub drop_after: AtomicUsize,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Server {
    /// `body` returns a complete dot-stuffed article body without the terminator.
    pub async fn start(delay: Duration, body: Arc<BodyFn>) -> Self {
        let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        let der = cert.cert.der().to_vec();
        let key = rustls::pki_types::PrivatePkcs8KeyDer::from(cert.key_pair.serialize_der());
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![der.clone().into()], key.into())
        .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let stats = Arc::new(Stats {
            drop_after: AtomicUsize::new(usize::MAX),
            ..Default::default()
        });
        let shared = stats.clone();
        let task = tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let (acceptor, body, stats) = (acceptor.clone(), body.clone(), shared.clone());
                tokio::spawn(async move {
                    let Ok(tls) = acceptor.accept(tcp).await else {
                        return;
                    };
                    stats.connections.fetch_add(1, Ordering::SeqCst);
                    let (read, mut write) = tokio::io::split(tls);
                    let mut lines = BufReader::new(read).lines();
                    let _ = write.write_all(b"200 ready\r\n").await;
                    let _ = write.flush().await;
                    while let Ok(Some(line)) = lines.next_line().await {
                        let reply = match line.split_once(' ') {
                            None if line == "CAPABILITIES" => {
                                b"101 list\r\nVERSION 2\r\nREADER\r\n.\r\n".to_vec()
                            }
                            Some(("BODY" | "ARTICLE", id)) => {
                                *stats
                                    .requests
                                    .lock()
                                    .unwrap()
                                    .entry(id.to_owned())
                                    .or_default() += 1;
                                if stats.bodies.load(Ordering::SeqCst)
                                    >= stats.drop_after.load(Ordering::SeqCst)
                                {
                                    return;
                                }
                                tokio::time::sleep(delay).await;
                                match body(id) {
                                    Some(data) => {
                                        stats.bodies.fetch_add(1, Ordering::SeqCst);
                                        let code = if line.starts_with("BODY") { 222 } else { 220 };
                                        let head = format!("{code} 0 {id}\r\n");
                                        if write.write_all(head.as_bytes()).await.is_err()
                                            || write.write_all(&data).await.is_err()
                                        {
                                            return;
                                        }
                                        b".\r\n".to_vec()
                                    }
                                    None => b"430 no such article\r\n".to_vec(),
                                }
                            }
                            _ => b"500 unknown\r\n".to_vec(),
                        };
                        if write.write_all(&reply).await.is_err() || write.flush().await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        Self {
            port,
            cert: der,
            stats,
            task,
        }
    }

    pub fn pool(&self, id: i64, connections: usize) -> Pool {
        let mut roots = rustls::RootCertStore::empty();
        roots.add(self.cert.clone().into()).unwrap();
        Pool::new(
            Endpoint {
                id: ProviderEndpointId(id),
                host: "127.0.0.1".into(),
                port: self.port,
                server_name: "localhost".into(),
                roots,
                credentials: None,
                compress: false,
            },
            connections.try_into().unwrap(),
        )
        .unwrap()
    }

    pub fn requested(&self) -> HashSet<String> {
        self.stats
            .requests
            .lock()
            .unwrap()
            .keys()
            .cloned()
            .collect()
    }
}

/// A file whose parts share one payload except for their first 16 bytes, which hold the
/// part number. Any part of any file size is therefore cheap to produce and to check.
pub struct Synthetic {
    pub name: String,
    pub size: u64,
    pub part_size: usize,
    payload: Vec<u8>,
    /// Encoded payload after the 16-byte prefix, as yEnc lines.
    encoded: Vec<u8>,
}

fn encode(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() * 2);
    for line in data.chunks(128) {
        let from = out.len();
        for &byte in line {
            let c = byte.wrapping_add(42);
            if matches!(c, 0 | b'\n' | b'\r' | b'=') || (out.len() == from && c == b'.') {
                out.extend_from_slice(&[b'=', c.wrapping_add(64)]);
            } else {
                out.push(c);
            }
        }
        out.extend_from_slice(b"\r\n");
    }
    out
}

impl Synthetic {
    pub fn new(name: &str, size: u64, part_size: usize) -> Arc<Self> {
        let mut x = 0x2545_f491_4f6c_dd1du64;
        let payload: Vec<u8> = (0..part_size - 16)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 24) as u8
            })
            .collect();
        Arc::new(Self {
            name: name.into(),
            size,
            part_size,
            encoded: encode(&payload),
            payload,
        })
    }

    pub fn parts(&self) -> usize {
        self.size.div_ceil(self.part_size as u64) as usize
    }

    pub fn part_len(&self, index: usize) -> usize {
        (self.size - index as u64 * self.part_size as u64).min(self.part_size as u64) as usize
    }

    pub fn data(&self, index: usize) -> Vec<u8> {
        let mut data = format!("{index:016}").into_bytes();
        data.extend_from_slice(&self.payload);
        data.truncate(self.part_len(index));
        data
    }

    pub fn id(&self, index: usize) -> String {
        format!("<{}.{index}@synthetic.test>", self.name)
    }

    pub fn index(&self, id: &str) -> Option<usize> {
        id.strip_prefix(&format!("<{}.", self.name))?
            .strip_suffix("@synthetic.test>")?
            .parse()
            .ok()
            .filter(|&i| i < self.parts())
    }

    pub fn body(&self, index: usize) -> Vec<u8> {
        let len = self.part_len(index);
        let start = index as u64 * self.part_size as u64;
        let mut out = format!(
            "=ybegin part={} total={} line=128 size={} name={}\r\n=ypart begin={} end={}\r\n",
            index + 1,
            self.parts(),
            self.size,
            self.name,
            start + 1,
            start + len as u64
        )
        .into_bytes();
        let prefix = format!("{index:016}").into_bytes();
        let crc = if len == self.part_size {
            out.extend_from_slice(&encode(&prefix));
            out.extend_from_slice(&self.encoded);
            let mut crc = crc32fast::Hasher::new();
            crc.update(&prefix);
            let mut rest = crc32fast::Hasher::new();
            rest.update(&self.payload);
            crc.combine(&rest);
            crc.finalize()
        } else {
            let data = self.data(index);
            out.extend_from_slice(&encode(&data));
            crc32fast::hash(&data)
        };
        out.extend_from_slice(
            format!("=yend size={len} part={} pcrc32={crc:08x}\r\n", index + 1).as_bytes(),
        );
        out
    }

    /// Compares a finished file with the original without loading it.
    pub fn assert_file(&self, path: &Path) {
        use std::io::Read;
        let mut file = std::fs::File::open(path).unwrap();
        assert_eq!(file.metadata().unwrap().len(), self.size);
        let mut buf = vec![0; self.part_size];
        for index in 0..self.parts() {
            let len = self.part_len(index);
            file.read_exact(&mut buf[..len]).unwrap();
            let prefix = format!("{index:016}").into_bytes();
            let cut = len.min(16);
            assert!(
                buf[..cut] == prefix[..cut] && buf[cut..len] == self.payload[..len - cut],
                "part {index} differs"
            );
        }
    }
}

/// A second connection to the catalog under `root`.
pub fn open_db(root: &Path) -> rusqlite::Connection {
    rusqlite::Connection::open(root.join("catalog/catalog.db")).unwrap()
}

/// Registers a file and one article per part, as an NZB import would.
pub fn register(root: &Path, file_id: i64, name: &str, ids: &[(String, u64)]) -> FileId {
    let mut conn = open_db(root);
    let tx = conn.transaction().unwrap();
    tx.execute(
        "INSERT INTO files(file_id,content_type,display_filename,completeness,availability,created_revision)
         VALUES(?1,'archives',?2,'unknown','unknown',1)",
        rusqlite::params![file_id, name],
    )
    .unwrap();
    for (i, (id, bytes)) in ids.iter().enumerate() {
        tx.execute(
            "INSERT INTO articles(message_id,raw_subject,declared_bytes) VALUES(?1,?2,?3)",
            rusqlite::params![id, name, *bytes as i64],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO file_segments(file_id,article_id,part_number,range_start,range_end)
             VALUES(?1,?2,?3,0,0)",
            rusqlite::params![file_id, tx.last_insert_rowid(), i as i64 + 1],
        )
        .unwrap();
    }
    tx.commit().unwrap();
    FileId(file_id)
}

pub fn register_synthetic(root: &Path, file_id: i64, file: &Synthetic) -> FileId {
    let ids: Vec<_> = (0..file.parts())
        .map(|i| (file.id(i), file.part_len(i) as u64))
        .collect();
    register(root, file_id, &file.name, &ids)
}

pub fn temp_root(label: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("bindiggity_{label}_{}", uuid::Uuid::new_v4()))
}

/// A posted file held in memory, split into yEnc articles.
pub struct Posted {
    pub name: String,
    pub data: Vec<u8>,
    pub part_size: usize,
}

impl Posted {
    pub fn new(name: &str, data: Vec<u8>, part_size: usize) -> Self {
        Self {
            name: name.into(),
            data,
            part_size,
        }
    }

    pub fn id(&self, index: usize) -> String {
        format!("<{}.{index}@posted.test>", self.name)
    }

    /// Message-ID and body of every article.
    pub fn articles(&self) -> Vec<(String, Vec<u8>)> {
        let total = self.data.len().div_ceil(self.part_size);
        self.data
            .chunks(self.part_size)
            .enumerate()
            .map(|(index, data)| {
                let start = index * self.part_size;
                let mut body = format!(
                    "=ybegin part={} total={total} line=128 size={} name={}\r\n=ypart begin={} end={}\r\n",
                    index + 1,
                    self.data.len(),
                    self.name,
                    start + 1,
                    start + data.len()
                )
                .into_bytes();
                body.extend_from_slice(&encode(data));
                body.extend_from_slice(
                    format!(
                        "=yend size={} part={} pcrc32={:08x}\r\n",
                        data.len(),
                        index + 1,
                        crc32fast::hash(data)
                    )
                    .as_bytes(),
                );
                (self.id(index), body)
            })
            .collect()
    }

    pub fn register(&self, root: &Path, file_id: i64) -> FileId {
        let ids: Vec<_> = self
            .data
            .chunks(self.part_size)
            .enumerate()
            .map(|(i, data)| (self.id(i), data.len() as u64))
            .collect();
        let id = register(root, file_id, &self.name, &ids);
        let extension = self.name.rsplit('.').next().unwrap().to_lowercase();
        open_db(root)
            .execute(
                "UPDATE files SET extension=?1 WHERE file_id=?2",
                rusqlite::params![extension, file_id],
            )
            .unwrap();
        id
    }
}
