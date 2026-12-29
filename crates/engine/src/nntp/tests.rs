use super::*;
use crate::reconstruction::{ExtentMap, YencDecoder, encode_line};
use bindiggity_contracts::ProviderEndpointId;
use bindiggity_nntp_sim::{SimArticle, SimConfig, SimFault, SimGroup, SimServer};
use rustls_pki_types::CertificateDer;
use std::collections::{BTreeMap, HashMap};

#[test]
fn pools_for_post_age_preserves_live_priority_and_falls_back() {
    let pool = |id, fill| {
        Arc::new(
            Pool::with_role(
                Endpoint {
                    id: ProviderEndpointId::new(id).unwrap(),
                    host: "localhost".into(),
                    port: 563,
                    server_name: "localhost".into(),
                    roots: RootCertStore::empty(),
                    credentials: None,
                    compress: false,
                },
                NonZeroUsize::MIN,
                false,
                fill,
            )
            .unwrap(),
        )
    };
    let (primary, fill) = (pool(1, false), pool(2, true));
    assert_eq!((primary.priority(), fill.priority()), (0, 10));
    let dir = crate::catalog::test_support::unique_temp_dir("routing");
    let db = Arc::new(crate::catalog::SqliteCatalog::open(&dir).unwrap());
    let media = crate::media::MediaCoordinator::new(db, 1024, 1024);
    media.replace_pools(vec![primary.clone(), fill.clone()]);
    let mut routing = crate::qol::ProviderRoutingSettings::default();
    routing.overrides.insert(
        1,
        crate::qol::ProviderRoutingOverride {
            priority: Some(20),
            max_retention_days: Some(3),
        },
    );
    media.refresh_routing(&routing);
    let pools = media.pools();
    assert!(Arc::ptr_eq(&pools[0], &fill));
    let ids = |post, on| {
        pools_for_post_age(&pools, post, 5 * 86400, on)
            .iter()
            .map(|p| p.endpoint_id().get())
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(Some(86400), true), [2]);
    assert_eq!(ids(Some(2 * 86400), true), [2, 1]);
    assert_eq!(ids(Some(86400), false), [2, 1]);
    fill.set_max_retention_days(Some(1));
    for date in [Some(86400), None, Some(0), Some(999999)] {
        assert_eq!(ids(date, true), [2, 1]);
    }
    routing.priority_tiers_enabled = false;
    routing.retention_skip_enabled = false;
    media.refresh_routing(&routing);
    assert!(Arc::ptr_eq(&media.pools()[0], &primary));
    assert_eq!(primary.max_retention_days(), None);
}

#[test]
fn overview_reasons_preserve_in_range_numbers_and_opaque_columns() {
    use OverviewUnresolvedReason::*;

    let scope = ScopedArticleNumber {
        endpoint_id: ProviderEndpointId::new(1).unwrap(),
        group_id: GroupId::new(1).unwrap(),
        epoch_id: EpochId::new(1).unwrap(),
        article_number: 1,
    };
    let range = 1..=9;
    let cases: &[(&[u8], _, _)] = &[
        (b"4\tshort", MissingColumns, Some(4)),
        (b"+1", InvalidArticleNumber, None),
        (b"18446744073709551616", InvalidArticleNumber, None),
        (b"10", OutOfRangeArticleNumber, None),
        (b"5\ts\tf\td\t<bad id>\t\t0\t0", InvalidMessageId, Some(5)),
        (b"8\ts\tf\td\t<\xff>\t\t1\t0", InvalidUtf8, Some(8)),
    ];
    let mut chunk = Overview::default();
    for &(line, reason, number) in cases {
        let err = parse_overview(line, scope, &range).unwrap_err();
        assert_eq!(err, reason);
        chunk.record_unresolved(line.to_vec(), err, &range);
        let sample = chunk.unresolved_stats.samples.last().unwrap();
        assert_eq!((sample.reason, sample.article_number), (reason, number));
    }
    assert_eq!(chunk.unresolved_numbers, [4, 5, 8]);
    let row = parse_overview(b"3\t\xff\tf\td\t<id>\t\t0\t1\tXref: extra", scope, &range).unwrap();
    assert_eq!(row.subject, [0xff]);
    assert_eq!((row.bytes, row.lines), (Some(0), Some(1)));

    // F-013: the counts are advisory, so an unusable one never costs the article.
    for (counts, expected) in [
        (&b"\t-1\t0"[..], (None, Some(0))),
        (b"\t1\t", (Some(1), None)),
        (b"\t\t", (None, None)),
        (b"\t12k\tn/a", (None, None)),
        (b"\t18446744073709551616\t2", (None, Some(2))),
        (b"\t7", (Some(7), None)),
        (b"", (None, None)),
    ] {
        let line = [b"6\ts\tf\td\t<id>\t", counts].concat();
        let row = parse_overview(&line, scope, &range).unwrap();
        assert_eq!((row.bytes, row.lines), expected, "{counts:?}");
    }
}

#[test]
fn overview_samples_bound_and_redact_field_contents() {
    let line = b"1\tAUTHINFO PASS hunter2\tAuthorization: Bearer token\x01".repeat(120);
    let mut chunk = Overview::default();
    for _ in 0..20 {
        chunk.record_unresolved(
            line.clone(),
            OverviewUnresolvedReason::InvalidMessageId,
            &(1..=9),
        );
    }
    let stats = &chunk.unresolved_stats;
    assert_eq!(stats.total, 20);
    assert_eq!(stats.samples.len(), 16);
    let preview = &stats.samples[0].preview;
    assert!(preview.starts_with(r"*\t*\t*\x01"));
    assert!(preview.len() <= 160);
    assert!(preview.bytes().all(|b| b.is_ascii_graphic()));
    for secret in [
        "AUTHINFO",
        "PASS",
        "hunter2",
        "Authorization",
        "Bearer",
        "token",
    ] {
        assert!(!preview.contains(secret));
    }
}

// A missing final dot lets the test hold a real TLS read pending until cancellation.
async fn scripted_overview(rows: String) -> (Client, GroupInfo, tokio::task::JoinHandle<()>) {
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut endpoint = endpoint_from_sim(1, listener.local_addr().unwrap(), cert.cert.der(), false);
    endpoint.credentials = None;
    let acceptor = tls_acceptor(&cert);
    let server = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut wire = acceptor.accept(tcp).await.unwrap();
        wire.write_all(b"200 ready\r\n").await.unwrap();
        for (command, reply) in [
            (
                "CAPABILITIES\r\n",
                "101 capabilities\r\nVERSION 2\r\nOVER\r\n.\r\n",
            ),
            ("GROUP alt.test\r\n", "211 9 1 9 alt.test\r\n"),
            ("OVER 1-9\r\n", "224 overview\r\n"),
        ] {
            let mut buf = vec![0; command.len()];
            wire.read_exact(&mut buf).await.unwrap();
            assert_eq!(buf, command.as_bytes());
            wire.write_all(reply.as_bytes()).await.unwrap();
        }
        wire.write_all(rows.as_bytes()).await.unwrap();
        wire.flush().await.unwrap();
        let _ = wire.read_u8().await;
    });
    let pool = Pool::new(endpoint, NonZeroUsize::MIN).unwrap();
    let mut client = pool.acquire().await.unwrap();
    let info = client
        .group(
            "alt.test",
            GroupId::new(1).unwrap(),
            EpochId::new(1).unwrap(),
        )
        .await
        .unwrap();
    (client, info, server)
}

#[tokio::test]
async fn overview_stream_reports_chunk_and_stream_totals() {
    let rows = [
        "1\ts\tf\td\t<one>\t\t1\t2",
        "4\ts\tf\td\tbad\t\t1\t2",
        "2\ts\tf\td\t<two\t\t1\t2",
        "4\ts\tf\td\tbad\t\t1\t2",
        "3\ts\tf\td\t<three>\t\t1\t2\textra",
    ];
    let (mut client, info, server) =
        scripted_overview(format!("{}\r\n.\r\n", rows.join("\r\n"))).await;
    let mut chunks = Vec::new();
    let summary = client
        .overview_stream(info.low, info.high, 2, |chunk| {
            assert_eq!(
                chunk.unresolved_stats.total as usize,
                chunk.unresolved.len()
            );
            chunks.push((
                chunk.records.len(),
                chunk.unresolved.len(),
                chunk.unresolved_numbers,
            ));
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(
        chunks,
        [(1, 1, vec![4]), (0, 2, vec![2, 4]), (1, 0, vec![])]
    );
    assert_eq!(
        summary.total_bytes,
        rows.iter().map(|s| s.len() as u64).sum::<u64>()
    );
    assert_eq!((summary.total_records, summary.total_unresolved), (2, 3));
    assert_eq!(summary.unresolved_numbers, [2, 4]);
    let stats = summary.unresolved_stats;
    assert_eq!(stats.total, 3);
    assert_eq!(
        stats.by_reason[&OverviewUnresolvedReason::InvalidMessageId],
        3
    );
    assert_eq!(
        stats
            .samples
            .iter()
            .map(|s| s.article_number)
            .collect::<Vec<_>>(),
        [Some(4), Some(2), Some(4)]
    );
    assert!(client.ready);
    drop(client);
    server.await.unwrap();
}

#[tokio::test]
async fn overview_callback_errors_retire_mid_block_and_after_the_dot() {
    for chunk_size in [0, 10] {
        let (mut client, info, server) =
            scripted_overview("1\tshort\r\n2\tshort\r\n.\r\n".into()).await;
        let error = client
            .overview_stream(info.low, info.high, chunk_size, |chunk| {
                assert_eq!(chunk.unresolved.len(), if chunk_size == 0 { 1 } else { 2 });
                Err(Error::Configuration)
            })
            .await
            .unwrap_err();
        assert!(matches!(error, Error::Configuration));
        assert!(!client.ready);
        drop(client);
        server.await.unwrap();
    }
}

#[tokio::test]
async fn cancelling_pending_overview_read_retires_session() {
    let (mut client, info, server) = scripted_overview("1\tshort\r\n".into()).await;
    let delivered = tokio::sync::Notify::new();
    tokio::select! {
        result = client.overview_stream(info.low, info.high, 1, |_| {
            delivered.notify_one();
            Ok(())
        }) => panic!("unexpected stream completion: {result:?}"),
        () = delivered.notified() => {}
    }
    assert!(!client.ready);
    let pool = client.pool.clone();
    drop(client);
    assert!(pool.0.idle.lock().unwrap().is_empty());
    server.await.unwrap();
}

#[tokio::test]
async fn unresolved_limit_spans_chunks() {
    let (mut client, info, server) =
        scripted_overview("1\tshort\r\n".repeat(MAX_OVERVIEW_UNRESOLVED + 1) + ".\r\n").await;
    let mut delivered = 0;
    let result = client
        .overview_stream(info.low, info.high, 64, |chunk| {
            assert_eq!(chunk.unresolved_stats.samples.len(), 16);
            delivered += chunk.unresolved.len();
            Ok(())
        })
        .await;
    assert!(matches!(result, Err(Error::Limit)));
    assert_eq!(delivered, MAX_OVERVIEW_UNRESOLVED);
    assert!(!client.ready);
    drop(client);
    server.await.unwrap();
}

#[tokio::test]
async fn directory_commands_validate_wildmats_and_reuse_the_session() {
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut endpoint = endpoint_from_sim(1, listener.local_addr().unwrap(), cert.cert.der(), false);
    endpoint.credentials = None;
    let acceptor = tls_acceptor(&cert);
    let server = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut wire = acceptor.accept(tcp).await.unwrap();
        wire.write_all(b"200 ready\r\n").await.unwrap();
        for (command, reply) in [
            ("CAPABILITIES", "101 capabilities\r\nVERSION 2\r\n.\r\n"),
            (
                "LIST ACTIVE alt.*",
                "215 listing\r\nalt.test 14 9 y\r\nmalformed\r\nalt.empty 0 0 n\r\nalt.expired 99 100 m\r\n.\r\n",
            ),
            (
                "LIST NEWSGROUPS",
                "215 listing\r\nalt.test\t  A test group  \r\n.\r\n",
            ),
            ("LIST NEWSGROUPS alt.*", "501 unsupported\r\n"),
            ("LIST ACTIVE", "215 listing\r\n.\r\n"),
        ] {
            let expected = format!("{command}\r\n");
            let mut bytes = vec![0; expected.len()];
            wire.read_exact(&mut bytes).await.unwrap();
            assert_eq!(bytes, expected.as_bytes());
            wire.write_all(reply.as_bytes()).await.unwrap();
            wire.flush().await.unwrap();
        }
    });
    let pool = Pool::new(endpoint, NonZeroUsize::MIN).unwrap();
    let mut client = pool.acquire().await.unwrap();
    for invalid in ["", "a b", "a\r\nQUIT", &"a".repeat(257)] {
        assert!(matches!(
            client.list_active(Some(invalid)).await,
            Err(Error::Configuration)
        ));
        assert!(matches!(
            client.list_newsgroups(Some(invalid)).await,
            Err(Error::Configuration)
        ));
    }
    let rows = client.list_active(Some("alt.*")).await.unwrap();
    assert_eq!(
        rows.iter()
            .map(|r| (
                &*r.group_name,
                r.high,
                r.low,
                r.estimated_articles,
                &*r.status
            ))
            .collect::<Vec<_>>(),
        [
            ("alt.test", 14, 9, 6, "y"),
            ("alt.empty", 0, 0, 0, "n"),
            ("alt.expired", 99, 100, 0, "m")
        ]
    );
    assert_eq!(
        client.list_newsgroups(None).await.unwrap(),
        [("alt.test".into(), "A test group".into())]
    );
    assert!(
        client
            .list_newsgroups(Some("alt.*"))
            .await
            .unwrap()
            .is_empty()
    );
    drop(client);
    assert!(
        pool.acquire()
            .await
            .unwrap()
            .list_active(None)
            .await
            .unwrap()
            .is_empty()
    );
    server.await.unwrap();
}

#[tokio::test]
async fn xover_420_returns_empty_and_reuses_the_session() {
    check_empty_overview_reply("XOVER", "VERSION 2\r\n").await;
}

#[tokio::test]
async fn over_420_returns_empty_and_reuses_the_session() {
    check_empty_overview_reply("OVER", "VERSION 2\r\nOVER\r\n").await;
}

async fn check_empty_overview_reply(verb: &'static str, capabilities: &'static str) {
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut endpoint = endpoint_from_sim(1, listener.local_addr().unwrap(), cert.cert.der(), false);
    endpoint.credentials = None;
    let acceptor = tls_acceptor(&cert);
    let server = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut wire = acceptor.accept(tcp).await.unwrap();
        wire.write_all(b"200 ready\r\n").await.unwrap();
        let caps = format!("101 capabilities\r\n{capabilities}.\r\n");
        let empty_range = format!("{verb} 10-11");
        let next_range = format!("{verb} 12-12");
        for (command, reply) in [
            ("CAPABILITIES", caps.as_str()),
            ("GROUP alt.test", "211 1 10 12 alt.test\r\n"),
            (empty_range.as_str(), "420 No article(s) selected\r\n"),
            (
                next_range.as_str(),
                "224 overview follows\r\n12\tSubject\tposter@example.org\tFri, 1 May 2026 12:00:00 +0000\t<12@example.org>\t\t100\t2\r\n.\r\n",
            ),
            ("QUIT", "205 closing connection\r\n"),
        ] {
            let expected = format!("{command}\r\n");
            let mut bytes = vec![0; expected.len()];
            wire.read_exact(&mut bytes).await.unwrap();
            assert_eq!(bytes, expected.as_bytes());
            wire.write_all(reply.as_bytes()).await.unwrap();
            wire.flush().await.unwrap();
        }
    });

    let pool = Pool::new(endpoint, NonZeroUsize::MIN).unwrap();
    let mut client = pool.acquire().await.unwrap();
    let group = GroupId::new(1).unwrap();
    let epoch = EpochId::new(1).unwrap();
    let info = client.group("alt.test", group, epoch).await.unwrap();
    let gap_end = ScopedArticleNumber {
        article_number: 11,
        ..info.low
    };
    let empty = client.overview(info.low, gap_end).await.unwrap();
    assert!(empty.records.is_empty());
    assert!(empty.unresolved.is_empty());

    let next = client.overview(info.high, info.high).await.unwrap();
    assert_eq!(next.records.len(), 1);
    assert_eq!(next.records[0].number, info.high);
    assert_eq!(next.records[0].message_id, "<12@example.org>");
    assert!(next.unresolved.is_empty());
    client.quit().await.unwrap();
    server.await.unwrap();
}

#[test]
fn mozilla_roots_and_custom_pem() {
    let roots = default_root_cert_store(None).unwrap();
    assert!(!roots.is_empty());
    assert_eq!(roots.roots, webpki_roots::TLS_SERVER_ROOTS);
    let dir = crate::catalog::test_support::unique_temp_dir("ca");
    let path = dir.join("extra.pem");
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()])
        .unwrap()
        .cert;
    std::fs::write(&path, cert.pem()).unwrap();
    assert_eq!(
        default_root_cert_store(Some(&path)).unwrap().len(),
        roots.len() + 1
    );
    for invalid in [
        "",
        "not PEM",
        "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----",
    ] {
        std::fs::write(&path, invalid).unwrap();
        assert!(matches!(
            default_root_cert_store(Some(&path)),
            Err(Error::Configuration)
        ));
    }
    std::fs::remove_dir_all(dir).unwrap();
    assert!(matches!(
        default_root_cert_store(Some(&path)),
        Err(Error::Configuration)
    ));
}

#[tokio::test]
async fn starttls_refusal_closes_before_authentication() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        stream.write_all(b"200 ready\r\n").await.unwrap();
        let mut command = [0; 10];
        stream.read_exact(&mut command).await.unwrap();
        assert_eq!(&command, b"STARTTLS\r\n");
        stream.write_all(b"580 unavailable\r\n").await.unwrap();
        assert_eq!(stream.read(&mut command).await.unwrap(), 0);
    });
    let pool = Pool::new_with_tls_mode(
        Endpoint {
            id: ProviderEndpointId::new(1).unwrap(),
            host: addr.ip().to_string(),
            port: addr.port(),
            server_name: "localhost".into(),
            roots: default_root_cert_store(None).unwrap(),
            credentials: Some(("user".into(), "secret".into())),
            compress: false,
        },
        NonZeroUsize::MIN,
        true,
    )
    .unwrap();
    assert!(matches!(pool.acquire().await, Err(Error::Tls)));
    server.await.unwrap();
}

fn tls_acceptor(cert: &rcgen::CertifiedKey) -> tokio_rustls::TlsAcceptor {
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![cert.cert.der().clone()],
        rustls_pki_types::PrivatePkcs8KeyDer::from(cert.key_pair.serialize_der()).into(),
    )
    .unwrap();
    tokio_rustls::TlsAcceptor::from(Arc::new(config))
}

#[tokio::test]
async fn starttls_untrusted_certificate_fails_before_authentication() {
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut endpoint = endpoint_from_sim(1, listener.local_addr().unwrap(), cert.cert.der(), false);
    endpoint.roots = default_root_cert_store(None).unwrap();
    let acceptor = tls_acceptor(&cert);
    let server = tokio::spawn(async move {
        let (mut tcp, _) = listener.accept().await.unwrap();
        tcp.write_all(b"200 ready\r\n").await.unwrap();
        let mut command = [0; 10];
        tcp.read_exact(&mut command).await.unwrap();
        assert_eq!(&command, b"STARTTLS\r\n");
        tcp.write_all(b"382 begin TLS\r\n").await.unwrap();
        let err = acceptor
            .accept(&mut tcp)
            .await
            .expect_err("untrusted handshake succeeded");
        assert!(matches!(
            err.get_ref()
                .and_then(|e| e.downcast_ref::<rustls::Error>()),
            Some(rustls::Error::AlertReceived(
                rustls::AlertDescription::UnknownCA
            ))
        ));
        // Only the TLS handshake followed STARTTLS. No plaintext AUTHINFO fallback.
        assert_eq!(tcp.read(&mut command).await.unwrap(), 0);
    });
    let pool = Pool::new_with_tls_mode(endpoint, NonZeroUsize::MIN, true).unwrap();
    timeout(std::time::Duration::from_secs(5), async {
        assert!(matches!(pool.acquire().await, Err(Error::Tls)));
        server.await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn starttls_refreshes_capabilities_inside_verified_tls() {
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut endpoint = endpoint_from_sim(1, listener.local_addr().unwrap(), cert.cert.der(), false);
    endpoint.credentials = None;
    let acceptor = tls_acceptor(&cert);
    let server = tokio::spawn(async move {
        let (mut tcp, _) = listener.accept().await.unwrap();
        tcp.write_all(b"201 ready\r\n").await.unwrap();
        let mut command = [0; 10];
        tcp.read_exact(&mut command).await.unwrap();
        assert_eq!(&command, b"STARTTLS\r\n");
        tcp.write_all(b"382 begin TLS\r\n").await.unwrap();
        let mut tls = acceptor.accept(tcp).await.unwrap();
        let mut command = [0; 14];
        tls.read_exact(&mut command).await.unwrap();
        assert_eq!(&command, b"CAPABILITIES\r\n");
        tls.write_all(b"101 capabilities\r\nVERSION 2\r\n.\r\n")
            .await
            .unwrap();
        tls.flush().await.unwrap();
    });
    let pool = Pool::new_with_tls_mode(endpoint, NonZeroUsize::MIN, true).unwrap();
    let client = timeout(std::time::Duration::from_secs(5), pool.acquire())
        .await
        .unwrap()
        .unwrap();
    assert!(client.capabilities().contains_key("VERSION"));
    server.await.unwrap();
}

fn endpoint_from_sim(
    id: i64,
    addr: std::net::SocketAddr,
    cert_der: &[u8],
    compress: bool,
) -> Endpoint {
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from(cert_der.to_vec())).unwrap();
    Endpoint {
        id: ProviderEndpointId::new(id).unwrap(),
        host: "127.0.0.1".to_string(),
        port: addr.port(),
        server_name: "localhost".to_string(),
        roots,
        credentials: Some(("testuser".to_string(), "testpass".to_string())),
        compress,
    }
}

fn make_yenc_multipart_lines(
    filename: &str,
    part: u64,
    total: u64,
    total_size: usize,
    begin_1based: usize,
    payload_slice: &[u8],
) -> Vec<String> {
    let end_1based = begin_1based + payload_slice.len() - 1;
    let crc = crc32fast::hash(payload_slice);
    let mut lines = vec![
        format!("=ybegin part={part} total={total} line=128 size={total_size} name={filename}"),
        format!("=ypart begin={begin_1based} end={end_1based}"),
    ];
    let encoded = encode_line(payload_slice);
    lines.push(String::from_utf8(encoded).unwrap());
    lines.push(format!(
        "=yend size={} part={part} pcrc32={crc:08x}",
        payload_slice.len()
    ));
    lines
}

#[tokio::test]
async fn tls_compress_over_body_reconstructs_multipart_yenc_and_large_article_ids() {
    // Byte values <= 84 stay strictly 7-bit ASCII under yEnc (+42) for UTF-8 SimArticle lines.
    let full_payload = b"0123456789-ABCDEFGHIJKLMNOPQRST-0123456789-ABCDEFGHIJ".to_vec();
    let split = 28;
    let p1 = &full_payload[..split];
    let p2 = &full_payload[split..];

    let art_id_1 = 5_000_000_001_u64; // > u32::MAX (2^31-1)
    let art_id_2 = 9_007_199_254_740_995_u64; // > JS Number.MAX_SAFE_INTEGER

    let mut articles = BTreeMap::new();
    articles.insert(
        art_id_1,
        SimArticle {
            article_number: art_id_1,
            message_id: "<part1@example.test>".to_string(),
            subject: "Set [1/2]".to_string(),
            from: "poster@example.test".to_string(),
            date: "Sun, 13 Dec 2026 12:00:00 +0000".to_string(),
            declared_bytes: 512,
            raw_body_lines: make_yenc_multipart_lines(
                "sample.bin",
                1,
                2,
                full_payload.len(),
                1,
                p1,
            ),
        },
    );
    articles.insert(
        art_id_2,
        SimArticle {
            article_number: art_id_2,
            message_id: "<part2@example.test>".to_string(),
            subject: "Set [2/2]".to_string(),
            from: "poster@example.test".to_string(),
            date: "Sun, 13 Dec 2026 12:00:01 +0000".to_string(),
            declared_bytes: 512,
            raw_body_lines: make_yenc_multipart_lines(
                "sample.bin",
                2,
                2,
                full_payload.len(),
                split + 1,
                p2,
            ),
        },
    );

    let mut groups = HashMap::new();
    groups.insert(
        "alt.binaries.test".to_string(),
        SimGroup {
            name: "alt.binaries.test".to_string(),
            articles,
        },
    );
    let sim = SimServer::start(SimConfig {
        require_auth: true,
        supports_compress_deflate: true,
        groups,
        ..Default::default()
    })
    .await
    .unwrap();

    let pool = Pool::new(
        endpoint_from_sim(1, sim.addr, &sim.cert_der, true),
        NonZeroUsize::new(2).unwrap(),
    )
    .unwrap();
    let mut client = pool.acquire().await.unwrap();
    assert!(client.session.as_ref().unwrap().wire.compressed());

    let gid = GroupId::new(10).unwrap();
    let eid = EpochId::new(1).unwrap();
    let info = client.group("alt.binaries.test", gid, eid).await.unwrap();
    assert_eq!(info.count, 2);
    assert_eq!(info.low.article_number, art_id_1);
    assert_eq!(info.high.article_number, art_id_2);

    let ov = client.overview(info.low, info.high).await.unwrap();
    assert_eq!(ov.records.len(), 2);
    assert!(ov.unresolved.is_empty());

    let mut map = ExtentMap::new(full_payload.len() as u64);
    for row in &ov.records {
        let block = client
            .body(Selector::MessageId(&row.message_id))
            .await
            .unwrap();
        let (part, decoded) = block
            .decode_yenc(YencDecoder::new(Vec::new()))
            .await
            .unwrap();
        map.insert(0, &row.message_id, &part, &decoded).unwrap();
    }
    assert!(map.is_structurally_complete());
    let mut assembled = Vec::new();
    map.write_variant(0, &mut assembled).unwrap();
    assert_eq!(assembled, full_payload);

    // Verify empty range 423 succeeds as empty Overview rather than error
    let empty_lo = ScopedArticleNumber {
        article_number: 1,
        ..info.low
    };
    let empty_hi = ScopedArticleNumber {
        article_number: 2,
        ..info.low
    };
    let empty_ov = client.overview(empty_lo, empty_hi).await.unwrap();
    assert!(empty_ov.records.is_empty());
    client.quit().await.unwrap();
}

#[tokio::test]
async fn malformed_overview_line_isolated_and_truncated_response_never_completes() {
    let mut articles = BTreeMap::new();
    for i in 1..=3_u64 {
        articles.insert(
            i,
            SimArticle {
                article_number: i,
                message_id: format!("<m{i}@example.test>"),
                subject: format!("item {i}"),
                from: "a@b.test".to_string(),
                date: "Sun, 13 Dec 2026 12:00:00 +0000".to_string(),
                declared_bytes: 100,
                raw_body_lines: vec![".hidden".to_string(), "plain".to_string()],
            },
        );
    }
    let mut groups = HashMap::new();
    groups.insert(
        "alt.binaries.test".to_string(),
        SimGroup {
            name: "alt.binaries.test".to_string(),
            articles: articles.clone(),
        },
    );

    // 1. Malformed line at index 1 isolated while 0 and 2 succeed; also verify single dot-unstuffing
    let sim_bad_line = SimServer::start(SimConfig {
        supports_compress_deflate: false,
        groups: groups.clone(),
        fault: Some(SimFault::InvalidLineInOverviewAtIndex(1)),
        ..Default::default()
    })
    .await
    .unwrap();

    let pool1 = Pool::new(
        endpoint_from_sim(1, sim_bad_line.addr, &sim_bad_line.cert_der, false),
        NonZeroUsize::new(1).unwrap(),
    )
    .unwrap();
    let mut c1 = pool1.acquire().await.unwrap();
    let info1 = c1
        .group(
            "alt.binaries.test",
            GroupId::new(1).unwrap(),
            EpochId::new(1).unwrap(),
        )
        .await
        .unwrap();
    let ov = c1.overview(info1.low, info1.high).await.unwrap();
    assert_eq!(ov.records.len(), 2);
    assert_eq!(ov.unresolved.len(), 1);

    let mut body = c1.body(Selector::Number(info1.low)).await.unwrap();
    let mut lines = Vec::new();
    while let Some(ln) = body.next_line().await.unwrap() {
        lines.push(String::from_utf8(ln).unwrap());
    }
    assert_eq!(lines, vec![".hidden", "plain"]);

    // 2. Truncated multiline before `.` MUST fail with Interrupted (EFM-001)
    let sim_trunc = SimServer::start(SimConfig {
        supports_compress_deflate: false,
        groups,
        fault: Some(SimFault::TruncatedMultilineBeforeDot),
        ..Default::default()
    })
    .await
    .unwrap();
    let pool2 = Pool::new(
        endpoint_from_sim(2, sim_trunc.addr, &sim_trunc.cert_der, false),
        NonZeroUsize::new(1).unwrap(),
    )
    .unwrap();
    let mut c2 = pool2.acquire().await.unwrap();
    let info2 = c2
        .group(
            "alt.binaries.test",
            GroupId::new(1).unwrap(),
            EpochId::new(1).unwrap(),
        )
        .await
        .unwrap();
    let err = c2.overview(info2.low, info2.high).await.unwrap_err();
    assert!(matches!(err, Error::Interrupted));
    assert_eq!(err.failure_class(), FailureClass::TransientRemote);
}

#[tokio::test]
async fn conflicting_fill_provider_payloads_stay_isolated_variants() {
    let primary_bytes = b"AAAAAAAAABBBBBBBBBCCC";
    let fill_bytes = b"DDDDDDDDDEEEEEEEEEFFF";

    let mut g1 = BTreeMap::new();
    g1.insert(
        1,
        SimArticle {
            article_number: 1,
            message_id: "<shared@example.test>".to_string(),
            subject: "conflict".to_string(),
            from: "p@example.test".to_string(),
            date: "Sun, 13 Dec 2026 12:00:00 +0000".to_string(),
            declared_bytes: primary_bytes.len() as u64,
            raw_body_lines: make_yenc_multipart_lines(
                "x.bin",
                1,
                1,
                primary_bytes.len(),
                1,
                primary_bytes,
            ),
        },
    );
    let mut g2 = BTreeMap::new();
    g2.insert(
        1,
        SimArticle {
            article_number: 1,
            message_id: "<shared@example.test>".to_string(),
            subject: "conflict".to_string(),
            from: "p@example.test".to_string(),
            date: "Sun, 13 Dec 2026 12:00:00 +0000".to_string(),
            declared_bytes: fill_bytes.len() as u64,
            raw_body_lines: make_yenc_multipart_lines(
                "x.bin",
                1,
                1,
                fill_bytes.len(),
                1,
                fill_bytes,
            ),
        },
    );

    let mut map1 = HashMap::new();
    map1.insert(
        "alt.binaries.test".to_string(),
        SimGroup {
            name: "alt.binaries.test".to_string(),
            articles: g1,
        },
    );
    let mut map2 = HashMap::new();
    map2.insert(
        "alt.binaries.test".to_string(),
        SimGroup {
            name: "alt.binaries.test".to_string(),
            articles: g2,
        },
    );

    let sim1 = SimServer::start(SimConfig {
        groups: map1,
        ..Default::default()
    })
    .await
    .unwrap();
    let sim2 = SimServer::start(SimConfig {
        groups: map2,
        ..Default::default()
    })
    .await
    .unwrap();

    let p1 = Pool::new(
        endpoint_from_sim(1, sim1.addr, &sim1.cert_der, false),
        NonZeroUsize::new(1).unwrap(),
    )
    .unwrap();
    let p2 = Pool::new(
        endpoint_from_sim(2, sim2.addr, &sim2.cert_der, false),
        NonZeroUsize::new(1).unwrap(),
    )
    .unwrap();

    let mut c1 = p1.acquire().await.unwrap();
    let mut c2 = p2.acquire().await.unwrap();

    let mut dec1 = YencDecoder::new(Vec::new());
    let mut b1 = c1
        .body(Selector::MessageId("<shared@example.test>"))
        .await
        .unwrap();
    while let Some(ln) = b1.next_line().await.unwrap() {
        dec1.push_line(&ln).unwrap();
    }
    let (pt1, data1) = dec1.finish().unwrap();

    let mut dec2 = YencDecoder::new(Vec::new());
    let mut b2 = c2
        .body(Selector::MessageId("<shared@example.test>"))
        .await
        .unwrap();
    while let Some(ln) = b2.next_line().await.unwrap() {
        dec2.push_line(&ln).unwrap();
    }
    let (pt2, data2) = dec2.finish().unwrap();

    let mut extents = ExtentMap::new(primary_bytes.len() as u64);
    let v1 = extents
        .insert(0, "<shared@example.test>", &pt1, &data1)
        .unwrap();
    let v2 = extents
        .insert(0, "<shared@example.test>", &pt2, &data2)
        .unwrap();
    assert_ne!(v1, v2);

    let mut out1 = Vec::new();
    extents.write_variant(v1, &mut out1).unwrap();
    let mut out2 = Vec::new();
    extents.write_variant(v2, &mut out2).unwrap();
    assert_eq!(out1, primary_bytes);
    assert_eq!(out2, fill_bytes);
}

#[tokio::test]
async fn empty_group_overview_succeeds_and_truncated_yenc_body_never_completes() {
    let empty_payload = b"AAAAAAAAAA".to_vec();
    let mut non_empty_articles = BTreeMap::new();
    non_empty_articles.insert(
        1,
        SimArticle {
            article_number: 1,
            message_id: "<yenc1@example.test>".to_string(),
            subject: "Set [1/1]".to_string(),
            from: "p@example.test".to_string(),
            date: "Sun, 13 Dec 2026 12:00:00 +0000".to_string(),
            declared_bytes: empty_payload.len() as u64,
            raw_body_lines: make_yenc_multipart_lines(
                "file.bin",
                1,
                1,
                empty_payload.len(),
                1,
                &empty_payload,
            ),
        },
    );
    let mut groups = HashMap::new();
    groups.insert(
        "alt.binaries.empty".to_string(),
        SimGroup {
            name: "alt.binaries.empty".to_string(),
            articles: BTreeMap::new(),
        },
    );
    groups.insert(
        "alt.binaries.trunc".to_string(),
        SimGroup {
            name: "alt.binaries.trunc".to_string(),
            articles: non_empty_articles,
        },
    );

    let sim_empty = SimServer::start(SimConfig {
        supports_compress_deflate: false,
        groups: groups.clone(),
        ..Default::default()
    })
    .await
    .unwrap();
    let p_empty = Pool::new(
        endpoint_from_sim(1, sim_empty.addr, &sim_empty.cert_der, false),
        NonZeroUsize::new(1).unwrap(),
    )
    .unwrap();
    let mut c_empty = p_empty.acquire().await.unwrap();
    let info = c_empty
        .group(
            "alt.binaries.empty",
            GroupId::new(1).unwrap(),
            EpochId::new(1).unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(info.count, 0);
    assert_eq!(info.low.article_number, 0);
    assert_eq!(info.high.article_number, 0);
    let empty_ov = c_empty.overview(info.low, info.high).await.unwrap();
    assert!(empty_ov.records.is_empty());
    // RFC 3977 §6.1.1.2 also permits empty groups reporting `high = low - 1` (e.g. `1..=0`, `4000..=3999`).
    let empty_1_0 = c_empty
        .overview(
            ScopedArticleNumber {
                article_number: 1,
                ..info.low
            },
            ScopedArticleNumber {
                article_number: 0,
                ..info.low
            },
        )
        .await
        .unwrap();
    assert!(empty_1_0.records.is_empty());
    let empty_4000 = c_empty
        .overview(
            ScopedArticleNumber {
                article_number: 4000,
                ..info.low
            },
            ScopedArticleNumber {
                article_number: 3999,
                ..info.low
            },
        )
        .await
        .unwrap();
    assert!(empty_4000.records.is_empty());
    let bad_rev = c_empty
        .overview(
            ScopedArticleNumber {
                article_number: 4000,
                ..info.low
            },
            ScopedArticleNumber {
                article_number: 3990,
                ..info.low
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(bad_rev, Error::Configuration));
    c_empty.quit().await.unwrap();

    // Truncated yEnc BODY (cut off before `.` terminator) MUST fail as TransientRemote and never complete ExtentMap.
    let sim_trunc = SimServer::start(SimConfig {
        supports_compress_deflate: false,
        groups,
        fault: Some(SimFault::TruncatedMultilineBeforeDot),
        ..Default::default()
    })
    .await
    .unwrap();
    let p_trunc = Pool::new(
        endpoint_from_sim(2, sim_trunc.addr, &sim_trunc.cert_der, false),
        NonZeroUsize::new(1).unwrap(),
    )
    .unwrap();
    let mut c_trunc = p_trunc.acquire().await.unwrap();
    c_trunc
        .group(
            "alt.binaries.trunc",
            GroupId::new(2).unwrap(),
            EpochId::new(1).unwrap(),
        )
        .await
        .unwrap();
    let block = c_trunc
        .body(Selector::MessageId("<yenc1@example.test>"))
        .await
        .unwrap();
    // Truncated `BODY` in SimServer emits an incomplete `partial` line without `.` terminator:
    // `decode_yenc` MUST fail closed and never populate `ExtentMap`.
    let err = block
        .decode_yenc(YencDecoder::new(Vec::new()))
        .await
        .unwrap_err();
    assert_eq!(err.failure_class(), FailureClass::IntegrityOrSecurity);
    drop(c_trunc);
    // And raw line reading across a truncated `BODY` classifies missing `.` EOF as `TransientRemote`.
    let mut c_trunc2 = p_trunc.acquire().await.unwrap();
    c_trunc2
        .group(
            "alt.binaries.trunc",
            GroupId::new(2).unwrap(),
            EpochId::new(1).unwrap(),
        )
        .await
        .unwrap();
    let mut raw_block = c_trunc2
        .body(Selector::MessageId("<yenc1@example.test>"))
        .await
        .unwrap();
    assert_eq!(
        raw_block.next_line().await.unwrap().as_deref(),
        Some(b"partial".as_slice())
    );
    let eof_err = raw_block.next_line().await.unwrap_err();
    assert_eq!(eof_err.failure_class(), FailureClass::TransientRemote);
    let map = ExtentMap::new(empty_payload.len() as u64);
    assert!(!map.is_structurally_complete());
}

fn overview_row(number: u64) -> String {
    format!(
        "{number}\tpost {number}\ta@b\tFri, 1 May 2026 12:00:00 +0000\t<{number}@x>\t\t100\t2\r\n"
    )
}

/// A command and the reply to it.
type Exchange = (&'static str, Option<Vec<u8>>);

/// Serves the scripted exchanges, one list per connection. A reply of `None`
/// closes the connection halfway through it.
async fn scripted_pool(
    capabilities: &'static str,
    sessions: Vec<Vec<Exchange>>,
) -> (Pool, tokio::task::JoinHandle<()>) {
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut endpoint = endpoint_from_sim(1, listener.local_addr().unwrap(), cert.cert.der(), true);
    endpoint.credentials = None;
    let acceptor = tls_acceptor(&cert);
    let server = tokio::spawn(async move {
        for session in sessions {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut wire = acceptor.accept(tcp).await.unwrap();
            wire.write_all(b"200 ready\r\n").await.unwrap();
            let caps = format!("101 capabilities\r\nVERSION 2\r\n{capabilities}.\r\n");
            let greeting = [
                ("CAPABILITIES", Some(caps.into_bytes())),
                ("GROUP alt.test", Some(b"211 3 1 3 alt.test\r\n".to_vec())),
            ];
            for (command, reply) in greeting.into_iter().chain(session) {
                let mut bytes = vec![0; command.len() + 2];
                wire.read_exact(&mut bytes).await.unwrap();
                assert_eq!(String::from_utf8(bytes).unwrap(), format!("{command}\r\n"));
                let Some(reply) = reply else {
                    wire.write_all(b"224 follows\r\n=ybegin line=128 size=-1\r\nabc")
                        .await
                        .unwrap();
                    break;
                };
                wire.write_all(&reply).await.unwrap();
                wire.flush().await.unwrap();
            }
            let _ = wire.shutdown().await;
        }
    });
    (Pool::new(endpoint, NonZeroUsize::MIN).unwrap(), server)
}

async fn grouped(pool: &Pool) -> (Client, GroupInfo) {
    let mut client = pool.acquire().await.unwrap();
    let info = client
        .group("alt.test", GroupId(1), EpochId(1))
        .await
        .unwrap();
    (client, info)
}

fn plain_overview() -> Vec<u8> {
    format!(
        "224 follows\r\n{}.\r\n",
        (1..=3).map(overview_row).collect::<String>()
    )
    .into_bytes()
}

fn compressed_overview(rows: &[u8]) -> Vec<u8> {
    [b"224 follows\r\n", &xzver::tests::pack(rows)[..], b".\r\n"].concat()
}

const OFFERS_XZVER: &str = "OVER\r\nXZVER\r\n";

#[tokio::test]
async fn compressed_overview_gives_the_same_rows_and_keeps_the_session() {
    let rows: String = (1..=3).map(overview_row).collect();
    // A terminator inside the compressed data is not a row either.
    let dotted = format!("{rows}.\r\n");
    let bad_row = rows.replacen("2\tpost", "x\tpost", 1);
    let ok = |rows: &str| Some(compressed_overview(rows.as_bytes()));
    let (pool, server) = scripted_pool(
        OFFERS_XZVER,
        vec![vec![
            ("XZVER 1-3", ok(&rows)),
            ("XZVER 1-3", ok(&dotted)),
            ("XZVER 1-3", ok(&bad_row)),
            ("XZVER 1-3", Some(b"423 empty\r\n".to_vec())),
            ("OVER 1-3", Some(b"423 empty\r\n".to_vec())),
            ("XZVER 1-3", ok(&rows)),
        ]],
    )
    .await;
    let (mut client, info) = grouped(&pool).await;
    for (count, unresolved) in [(3, 0), (3, 0), (2, 1), (0, 0), (3, 0)] {
        let overview = client.overview(info.low, info.high).await.unwrap();
        assert_eq!(overview.records.len(), count);
        assert_eq!(overview.unresolved.len(), unresolved);
    }
    assert_eq!(pool.compressed_overviews(), 4);
    drop(client);
    server.await.unwrap();
}

#[tokio::test]
async fn bad_compressed_overview_falls_back_to_plain_on_the_same_session() {
    let mut damaged = compressed_overview(overview_row(1).as_bytes());
    let at = damaged.len() / 2;
    damaged[at] ^= 1;
    let bomb = compressed_overview(&vec![b'x'; MAX_OVERVIEW_BYTES + 1]);
    for reply in [
        damaged,
        bomb,
        b"224 follows\r\nnot compressed\r\n.\r\n".to_vec(),
        b"500 what?\r\n".to_vec(),
        b"502 not for you\r\n".to_vec(),
    ] {
        let (pool, server) = scripted_pool(
            OFFERS_XZVER,
            vec![vec![
                ("XZVER 1-3", Some(reply)),
                ("OVER 1-3", Some(plain_overview())),
                // Not tried again.
                ("OVER 1-3", Some(plain_overview())),
            ]],
        )
        .await;
        let (mut client, info) = grouped(&pool).await;
        for _ in 0..2 {
            let overview = client.overview(info.low, info.high).await.unwrap();
            assert_eq!(overview.records.len(), 3);
        }
        assert_eq!(pool.compressed_overviews(), 0);
        drop(client);
        server.await.unwrap();
    }
}

#[tokio::test]
async fn compressed_overview_that_keeps_breaking_off_is_given_up() {
    let (pool, server) = scripted_pool(
        OFFERS_XZVER,
        vec![
            vec![("XZVER 1-3", None)],
            vec![("XZVER 1-3", None)],
            vec![("OVER 1-3", Some(plain_overview()))],
        ],
    )
    .await;
    for _ in 0..2 {
        let (mut client, info) = grouped(&pool).await;
        let error = client.overview(info.low, info.high).await.unwrap_err();
        assert!(matches!(error, Error::Interrupted), "{error}");
    }
    let (mut client, info) = grouped(&pool).await;
    let overview = client.overview(info.low, info.high).await.unwrap();
    assert_eq!(overview.records.len(), 3);
    drop(client);
    server.await.unwrap();
}

#[tokio::test]
async fn compressed_overview_is_only_used_when_offered() {
    let script = || vec![vec![("OVER 1-3", Some(plain_overview()))]];
    let (pool, server) = scripted_pool("OVER\r\n", script()).await;
    let (mut client, info) = grouped(&pool).await;
    client.overview(info.low, info.high).await.unwrap();
    drop(client);
    server.await.unwrap();
}

/// Eweka's form: a bare zlib stream with the terminator inside.
fn bare_zlib(rows: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut zlib = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    zlib.write_all(rows).unwrap();
    let mut reply = b"224 Overview Information Follows [COMPRESS=GZIP]\r\n".to_vec();
    reply.extend(zlib.finish().unwrap());
    reply
}

#[tokio::test]
async fn bare_zlib_overview_ends_with_its_stream() {
    let rows: String = (1..=3).map(overview_row).collect();
    let inside = bare_zlib(format!("{rows}.\r\n").as_bytes());
    let outside = [bare_zlib(rows.as_bytes()), b".\r\n".to_vec()].concat();
    let ask = |reply: &[u8]| ("XZVER 1-3", Some(reply.to_vec()));
    let (pool, server) = scripted_pool(
        OFFERS_XZVER,
        vec![vec![
            ask(&inside),
            ask(&inside),
            ask(&bare_zlib(b".\r\n")),
            ask(&outside),
            ask(&inside),
        ]],
    )
    .await;
    let (mut client, info) = grouped(&pool).await;
    // Waiting for anything after the stream would take the 30 s of a read timeout.
    let started = std::time::Instant::now();
    for count in [3, 3, 0, 3, 3] {
        let overview = client.overview(info.low, info.high).await.unwrap();
        assert_eq!(overview.records.len(), count);
    }
    assert!(started.elapsed() < IO_TIMEOUT / 2);
    assert_eq!(pool.compressed_overviews(), 5);
    drop(client);
    server.await.unwrap();
}

#[tokio::test]
async fn broken_bare_zlib_is_replaced_by_plain_on_a_new_session() {
    let mut damaged = bare_zlib(plain_overview().as_slice());
    let at = damaged.len() - 1;
    damaged[at] ^= 1;
    let bomb = bare_zlib(&vec![b'x'; MAX_OVERVIEW_BYTES + 1]);
    for reply in [damaged, bomb] {
        let (pool, server) = scripted_pool(
            OFFERS_XZVER,
            vec![
                vec![("XZVER 1-3", Some(reply))],
                vec![("OVER 1-3", Some(plain_overview()))],
            ],
        )
        .await;
        let (mut client, info) = grouped(&pool).await;
        let error = client.overview(info.low, info.high).await.unwrap_err();
        assert!(matches!(error, Error::Interrupted), "{error}");
        drop(client);
        let (mut client, info) = grouped(&pool).await;
        let overview = client.overview(info.low, info.high).await.unwrap();
        assert_eq!(overview.records.len(), 3);
        drop(client);
        server.await.unwrap();
    }
}

/// Answers one connection for each greeting. After "200" it lists what it can do.
async fn greeting_pool(greetings: &'static [&'static str]) -> Pool {
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut endpoint = endpoint_from_sim(1, listener.local_addr().unwrap(), cert.cert.der(), false);
    endpoint.credentials = None;
    let acceptor = tls_acceptor(&cert);
    tokio::spawn(async move {
        for greeting in greetings {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut wire = acceptor.accept(tcp).await.unwrap();
            wire.write_all(format!("{greeting} hello\r\n").as_bytes())
                .await
                .unwrap();
            if *greeting == "200" {
                let mut command = [0; 14];
                wire.read_exact(&mut command).await.unwrap();
                wire.write_all(b"101 capabilities\r\nVERSION 2\r\n.\r\n")
                    .await
                    .unwrap();
            }
            let _ = wire.shutdown().await;
        }
    });
    Pool::new(endpoint, NonZeroUsize::MIN).unwrap()
}

#[tokio::test]
async fn a_refusal_right_after_the_account_worked_is_a_passing_problem() {
    // A provider still counts the connections that were lost, and says "too many".
    let pool = greeting_pool(&["502", "200", "502"]).await;
    let error = pool.acquire().await.err().unwrap();
    assert!(matches!(error, Error::Status(502)), "{error}");
    assert_eq!(error.failure_class(), FailureClass::UserOrConfigAction);

    let start = Instant::now();
    pool.acquire().await.unwrap().quit().await.unwrap_err();
    assert!(!pool.disrupted_since(start));
    let error = pool.acquire().await.err().unwrap();
    assert!(matches!(error, Error::TurnedAway(502)), "{error}");
    assert_eq!(error.failure_class(), FailureClass::TransientRemote);
    assert!(pool.disrupted_since(start) && !pool.is_unreachable());
}

#[tokio::test]
async fn a_refusal_right_after_a_restart_is_a_passing_problem_too() {
    let pool = greeting_pool(&["502", "400"]).await;
    pool.trust();
    for _ in 0..2 {
        let error = pool.acquire().await.err().unwrap();
        assert!(matches!(error, Error::TurnedAway(_)), "{error}");
    }
}

#[tokio::test]
async fn a_renewed_pool_does_not_wait_for_connections_that_hang() {
    let pool = greeting_pool(&["200", "200"]).await;
    let hanging = pool.acquire().await.unwrap();
    let waiting = pool.clone();
    let mut waiting = tokio::spawn(async move { waiting.acquire().await });
    let soon = Duration::from_millis(200);
    assert!(timeout(soon, &mut waiting).await.is_err(), "one at a time");
    pool.renew();
    let fresh = waiting.await.unwrap().unwrap();
    assert_eq!(pool.load().active, 1);
    // The old one neither frees a place nor is used again.
    drop(hanging);
    assert_eq!(pool.load().active, 1);
    assert!(pool.0.idle.lock().unwrap().is_empty());
    drop(fresh);
    assert_eq!(pool.load().active, 0);
    assert_eq!(pool.0.idle.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn an_outage_is_noticed_once_and_leaves_tuning_alone() {
    let pool = greeting_pool(&["200"]).await;
    drop(pool.acquire().await.unwrap());
    let calm = pool.load().transient_errors;
    pool.drop_idle();
    // Nobody listens any more.
    for _ in 0..5 {
        let error = pool.acquire().await.err().unwrap();
        assert!(matches!(error, Error::Interrupted), "{error}");
    }
    assert!(pool.is_unreachable() && pool.unreachable_since().is_none());
    pool.try_now();
    assert!(pool.probe().await.is_err());
    assert!(pool.unreachable_since().is_some());
    assert_eq!(pool.load().transient_errors, calm);
}

#[test]
fn replies_that_break_off_together_count_once_against_compression() {
    let state = CompressedOverview::default();
    let asked = Instant::now();
    for _ in 0..5 {
        state.broke_off(asked, &"lost");
    }
    assert!(!state.off.load(Ordering::Relaxed));
    state.broke_off(Instant::now(), &"lost");
    assert!(state.off.load(Ordering::Relaxed));
}
