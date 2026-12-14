//! Binary yEnc BODY source for the qualification gate. The independent SimServer
//! supplies TLS, credentials and OVER, but models article body lines as UTF-8.
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use rustls_pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
use std::{
    io::{self, BufRead, BufReader, Write},
    net::SocketAddr,
    sync::Arc,
    time::Duration,
};
use tokio::{net::TcpListener, task::JoinHandle};

// Disposable, loopback-only test identity. Trusted only by this test's custom CA file.
pub const CERT: &str = "-----BEGIN CERTIFICATE-----
MIIBQDCB6KADAgECAgkAvqzpVZ79GPgwCgYIKoZIzj0EAwIwGzEZMBcGA1UEAxMQ
cGhhc2U2LXRlc3Qtb25seTAgFw0yMDAxMDEwMDAwMDBaGA8yMDk5MDEwMTAwMDAw
MFowGzEZMBcGA1UEAxMQcGhhc2U2LXRlc3Qtb25seTBZMBMGByqGSM49AgEGCCqG
SM49AwEHA0IABBIy0KAqxDuqTS9oWpCpFNeX6HyzBHZqsOkuFLOGRBck/Yc97POE
Jq+3GghdYXoUb4RjfYiVtFOfIYvPWugyrGKjEzARMA8GA1UdEQQIMAaHBH8AAAEw
CgYIKoZIzj0EAwIDRwAwRAIgdfbByJ8s8VyjKPF2fsI1MbLXMyYelzhNVWl7PQVn
RNQCIDRnZioXrmMuWpWPokZIjyUdyfN1w2P4a0NSWOPJkkeU
-----END CERTIFICATE-----
";

const KEY: &str = "-----BEGIN PRIVATE KEY-----
MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQg+iez6iQOqPfAtxeP
BsBLqwr1qiRXLGBruTgAcXJHrfihRANCAAQSMtCgKsQ7qk0vaFqQqRTXl+h8swR2
arDpLhSzhkQXJP2HPezzhCavtxoIXWF6FG+EY32IlbRTnyGLz1roMqxi
-----END PRIVATE KEY-----";

fn article_response(png: &[u8]) -> Vec<u8> {
    let size = png.len();
    let mut body =
        format!("222 1 <picture@test>\r\n=ybegin line=128 size={size} name=picture.png\r\n")
            .into_bytes();
    for chunk in png.chunks(64) {
        for (index, byte) in chunk.iter().enumerate() {
            let encoded = byte.wrapping_add(42);
            if matches!(encoded, 0 | b'\r' | b'\n' | b'=') {
                body.extend([b'=', encoded.wrapping_add(64)]);
            } else {
                if index == 0 && encoded == b'.' {
                    body.push(b'.');
                }
                body.push(encoded);
            }
        }
        body.extend(b"\r\n");
    }
    write!(
        body,
        "=yend size={size} crc32={:08x}\r\n.\r\n",
        crc32fast::hash(png)
    )
    .unwrap();
    body
}

fn serve(socket: std::net::TcpStream, config: Arc<ServerConfig>, body: &[u8]) -> io::Result<()> {
    socket.set_nonblocking(false)?;
    socket.set_read_timeout(Some(Duration::from_secs(10)))?;
    socket.set_write_timeout(Some(Duration::from_secs(10)))?;
    let tls = ServerConnection::new(config).unwrap();
    let mut stream = BufReader::new(StreamOwned::new(tls, socket));
    stream.get_mut().write_all(b"200 binary fill ready\r\n")?;
    loop {
        stream.get_mut().flush()?;
        let mut command = String::new();
        if stream.read_line(&mut command)? == 0 {
            break;
        }
        let reply: &[u8] = match command.trim_end() {
            "CAPABILITIES" => b"101 capabilities\r\nVERSION 2\r\nREADER\r\n.\r\n",
            "BODY <picture@test>" => body,
            "QUIT" => {
                stream.get_mut().write_all(b"205 bye\r\n")?;
                stream.get_mut().flush()?;
                break;
            }
            _ => b"500 unexpected command\r\n",
        };
        stream.get_mut().write_all(reply)?;
    }
    Ok(())
}

pub struct BinaryFill {
    pub addr: SocketAddr,
    task: JoinHandle<()>,
}

impl BinaryFill {
    pub async fn start(png: &[u8]) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let config = ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from_pem_slice(CERT.as_bytes()).unwrap()],
            PrivateKeyDer::from_pem_slice(KEY.as_bytes()).unwrap(),
        )
        .unwrap();
        let config = Arc::new(config);
        let body = Arc::new(article_response(png));
        let task = tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let config = config.clone();
                let body = body.clone();
                tokio::task::spawn_blocking(move || serve(socket.into_std()?, config, &body));
            }
        });
        Self { addr, task }
    }
}

impl Drop for BinaryFill {
    fn drop(&mut self) {
        self.task.abort();
    }
}
