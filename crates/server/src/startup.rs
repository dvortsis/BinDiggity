//! A page for browsers that arrive while the application is still starting.
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};

/// A normal start is faster than this. Until then a request waits for the application itself.
const PATIENCE: Duration = Duration::from_secs(10);

/// Colours are the Modern skin's, because the visitor's own skin is not known yet.
/// It reloads by script, because a refresh does nothing at an address with a fragment, and the
/// one-time code comes in one. The page contains nothing foreign, so its nonce is no secret.
const PAGE: &str = "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width\">\
<script nonce=\"starting\">setTimeout(()=>location.reload(),5000)</script>\
<noscript><meta http-equiv=\"refresh\" content=\"5\"></noscript>\
<title>BinDiggity is starting</title>\
<style>:root{color-scheme:light dark;--bg:#f2f3f8;--surface:#fff;--text:#161b30;--muted:#535a6e}\
@media (prefers-color-scheme:dark){:root{--bg:#0e1222;--surface:#171c30;--text:#f3f4fa;--muted:#b4b9cc}}\
body{font:16px/1.5 system-ui,sans-serif;margin:0;padding:15vh 16px 16px;background:var(--bg);color:var(--text)}\
main{max-width:32rem;margin:auto;padding:24px;border-radius:12px;background:var(--surface)}\
h1{margin:0;font-size:1.5rem;line-height:1.2}p{margin:12px 0 0;color:var(--muted)}</style></head>\
<body><main><h1>BinDiggity is starting</h1>\
<p>After an update it may first have to upgrade its catalog. With many millions of articles \
that takes several minutes.</p>\
<p>Please leave it running. This page opens BinDiggity when it is ready.</p></main></body></html>";

/// Answer every request with the page. Runs until it is dropped.
pub(crate) async fn answer_while_starting(listener: &TcpListener) {
    tokio::time::sleep(PATIENCE).await;
    answer(listener).await;
}

async fn answer(listener: &TcpListener) {
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                tokio::spawn(timeout(Duration::from_secs(5), reply(stream)));
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
        }
    }
}

async fn reply(mut stream: TcpStream) -> std::io::Result<()> {
    // Closing a connection with unread data would discard the reply.
    let mut request = [0; 16 * 1024];
    let mut read = 0;
    while read < request.len() && !request[..read].windows(4).any(|w| w == b"\r\n\r\n") {
        match stream.read(&mut request[read..]).await? {
            0 => return Ok(()),
            n => read += n,
        }
    }
    let head = format!(
        "HTTP/1.1 503 Service Unavailable\r\nContent-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\nRetry-After: 5\r\nCache-Control: no-store\r\nConnection: close\r\n\
         Content-Security-Policy: default-src 'none'; script-src 'nonce-starting'; style-src 'unsafe-inline'; frame-ancestors 'none'\r\n\
         X-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\n\r\n",
        PAGE.len()
    );
    stream.write_all(head.as_bytes()).await?;
    if !request.starts_with(b"HEAD ") {
        stream.write_all(PAGE.as_bytes()).await?;
    }
    stream.shutdown().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_browser_gets_the_page_and_the_port_stays_usable() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let ask = async {
            // A browser may open a connection that it does not use.
            let _idle = TcpStream::connect(addr).await.unwrap();
            let mut stream = TcpStream::connect(addr).await.unwrap();
            stream
                .write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n")
                .await
                .unwrap();
            let mut reply = String::new();
            stream.read_to_string(&mut reply).await.unwrap();
            reply
        };
        let reply = tokio::select! {
            reply = ask => reply,
            () = answer(&listener) => unreachable!(),
        };
        assert!(reply.starts_with("HTTP/1.1 503 "), "{reply}");
        assert!(reply.contains("Retry-After: 5\r\n") && reply.ends_with("</html>"));
        assert!(reply.contains("script-src 'nonce-starting'"));
        assert!(reply.contains("<script nonce=\"starting\">setTimeout(()=>location.reload()"));

        let (client, accepted) = tokio::join!(TcpStream::connect(addr), listener.accept());
        client.unwrap();
        accepted.unwrap();
    }
}
