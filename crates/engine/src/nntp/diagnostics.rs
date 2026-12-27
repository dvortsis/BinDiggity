//! Provider tests that a person starts explicitly. Nothing here runs on a schedule.
//!
//! Both tests use the provider's own pool, so they hold ordinary connection slots, count toward
//! the usage allowance and obey the bandwidth cap. Dropping the future stops the test and
//! releases everything it held. Reports carry stage names, timings and protocol codes only.

use super::{Error, IO_TIMEOUT, Pool, Result, Selector, timeout};
use bindiggity_contracts::{EpochId, FailureClass, GroupId};
use serde::Serialize;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

pub const MAX_THROUGHPUT_BYTES: u64 = 256 * 1024 * 1024;
pub const MAX_THROUGHPUT_SECONDS: u64 = 60;
/// Time allowed to get a connection slot before the test reports the pool as busy.
const SLOT_WAIT: Duration = Duration::from_secs(10);
const STAGE_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StageStatus {
    Passed,
    Failed,
    Skipped,
}

#[derive(Clone, Debug, Serialize)]
pub struct StageReport {
    pub stage: &'static str,
    pub status: StageStatus,
    pub elapsed_ms: u64,
    pub detail: String,
    pub failure_class: Option<FailureClass>,
}

#[derive(Debug, Default, Serialize)]
pub struct ConnectionReport {
    pub stages: Vec<StageReport>,
    pub ok: bool,
    pub capabilities: Vec<String>,
    pub compressed: bool,
}

impl ConnectionReport {
    async fn run<T>(
        &mut self,
        stage: &'static str,
        work: impl Future<Output = Result<T>>,
        detail: impl FnOnce(&T) -> String,
    ) -> Option<T> {
        let started = Instant::now();
        let result = timeout(STAGE_TIMEOUT, work).await;
        let elapsed_ms = started.elapsed().as_millis() as u64;
        let (status, text, failure_class, value) = match result {
            Ok(Ok(value)) => (StageStatus::Passed, detail(&value), None, Some(value)),
            Ok(Err(err)) => (
                StageStatus::Failed,
                explain(&err),
                Some(err.failure_class()),
                None,
            ),
            Err(_) => (
                StageStatus::Failed,
                "No answer within 30 seconds.".to_owned(),
                Some(FailureClass::TransientRemote),
                None,
            ),
        };
        self.stages.push(StageReport {
            stage,
            status,
            elapsed_ms,
            detail: text,
            failure_class,
        });
        value
    }

    fn skip(&mut self, stage: &'static str, detail: &str) {
        self.stages.push(StageReport {
            stage,
            status: StageStatus::Skipped,
            elapsed_ms: 0,
            detail: detail.to_owned(),
            failure_class: None,
        });
    }

    fn finish(mut self) -> Self {
        self.ok = self.stages.iter().all(|s| s.status != StageStatus::Failed);
        self
    }
}

fn explain(err: &Error) -> String {
    match err {
        Error::Status(480..=482) => format!("The provider refused the sign-in ({err})."),
        Error::Status(502) => {
            format!("The provider refused access or its connection limit is reached ({err}).")
        }
        Error::Status(400) => format!("The provider is closing connections ({err})."),
        Error::Status(411) => format!("The provider does not carry this newsgroup ({err})."),
        Error::Status(420 | 423 | 430) => {
            format!("The provider does not have this article ({err}).")
        }
        other => format!("{other}."),
    }
}

/// What the test may ask for after signing in. Both parts are chosen by the user.
#[derive(Default)]
pub struct ConnectionProbe<'a> {
    pub group: Option<(&'a str, GroupId, EpochId)>,
    pub message_id: Option<&'a str>,
}

impl Pool {
    /// Tests each step of a connection on a new session and reports where it stops.
    pub async fn test_connection(&self, probe: ConnectionProbe<'_>) -> ConnectionReport {
        let mut report = ConnectionReport::default();
        let endpoint = &self.0.endpoint;

        let limit = self.connection_limit();
        let Some(slot) = report
            .run(
                "local_limits",
                async {
                    if self.meter().exhausted() {
                        return Err(Error::AllowanceExhausted);
                    }
                    timeout(SLOT_WAIT, self.0.slots.take(self.1))
                        .await
                        .map_err(|_| Error::Limit)
                },
                |_| format!("A connection is free. The limit is {limit}."),
            )
            .await
        else {
            return report.finish();
        };

        let target = (endpoint.host.as_str(), endpoint.port);
        let resolved = report
            .run(
                "dns",
                async {
                    let count = tokio::net::lookup_host(target).await?.count();
                    if count == 0 {
                        return Err(Error::Interrupted);
                    }
                    Ok(count)
                },
                |count| {
                    format!(
                        "Found {count} {}.",
                        if *count == 1 { "address" } else { "addresses" }
                    )
                },
            )
            .await;
        if resolved.is_none() {
            return report.finish();
        }
        let Some(tcp) = report
            .run("connect", self.dial(IO_TIMEOUT), |_| {
                format!("Port {} answered.", endpoint.port)
            })
            .await
        else {
            return report.finish();
        };
        let Some(session) = report
            .run("tls", self.secure(tcp, self.tap()), |_| {
                "The certificate is valid for this host.".to_owned()
            })
            .await
        else {
            return report.finish();
        };

        let mut client = self.client(session, slot, false);
        let signed_in = if endpoint.credentials.is_some() {
            "Signed in."
        } else {
            "Connected without a user name."
        };
        let ready = report
            .run("sign_in", client.initialize(), |_| signed_in.to_owned())
            .await
            .is_some();
        if !ready {
            client.ready = false;
            return report.finish();
        }
        report.capabilities = client.capabilities().keys().cloned().collect();
        report.compressed = client.session().wire.compressed();

        if let Some((name, group_id, epoch_id)) = probe.group {
            let info = report
                .run("group", client.group(name, group_id, epoch_id), |info| {
                    format!("About {} articles available.", info.count)
                })
                .await;
            match info {
                Some(info) if info.count > 0 => {
                    report
                        .run("overview", client.overview(info.high, info.high), |o| {
                            format!("{} header(s) read.", o.records.len() + o.unresolved.len())
                        })
                        .await;
                }
                Some(_) => report.skip("overview", "The newsgroup is empty."),
                None => report.skip("overview", "The newsgroup could not be opened."),
            }
        } else {
            report.skip("group", "No newsgroup was chosen.");
            report.skip("overview", "No newsgroup was chosen.");
        }

        if let Some(message_id) = probe.message_id {
            report
                .run(
                    "body",
                    async {
                        let mut block = client.body(Selector::MessageId(message_id)).await?;
                        let mut bytes = 0u64;
                        while let Some(line) = block.next_line().await? {
                            bytes += line.len() as u64 + 2;
                        }
                        Ok(bytes)
                    },
                    |bytes| format!("{bytes} bytes read. Nothing was saved."),
                )
                .await;
        } else {
            report.skip("body", "No file was chosen.");
        }
        report.finish()
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct ThroughputLimits {
    pub max_bytes: u64,
    pub max_seconds: u64,
    pub connections: usize,
}

#[derive(Debug, Serialize)]
pub struct ThroughputReport {
    pub limits: ThroughputLimits,
    pub received_bytes: u64,
    pub elapsed_ms: u64,
    pub bytes_per_second: u64,
    pub articles_read: usize,
    pub articles_missing: usize,
    /// Which bound ended the test.
    pub ended_by: &'static str,
    /// Local limits that can hold the result below what the provider could deliver.
    pub bandwidth_cap: Option<u64>,
    pub connection_limit: usize,
    pub error: Option<String>,
}

impl Pool {
    /// Reads the given articles and discards them, within every bound in `limits`. Connecting is
    /// not included in the measured time.
    pub async fn test_throughput(
        &self,
        message_ids: &[String],
        limits: ThroughputLimits,
    ) -> Result<ThroughputReport> {
        if message_ids.is_empty() || limits.max_bytes == 0 || limits.max_seconds == 0 {
            return Err(Error::Configuration);
        }
        let limits = ThroughputLimits {
            max_bytes: limits.max_bytes.min(MAX_THROUGHPUT_BYTES),
            max_seconds: limits.max_seconds.min(MAX_THROUGHPUT_SECONDS),
            connections: limits.connections.clamp(1, self.connection_limit()),
        };
        let mut clients = vec![
            timeout(SLOT_WAIT + STAGE_TIMEOUT, self.acquire())
                .await
                .map_err(|_| Error::Limit)??,
        ];
        while clients.len() < limits.connections.min(message_ids.len()) {
            // Other work may hold the rest of the slots. Test with what is free.
            match timeout(Duration::from_secs(5), self.acquire()).await {
                Ok(Ok(client)) => clients.push(client),
                _ => break,
            }
        }
        let limits = ThroughputLimits {
            connections: clients.len(),
            ..limits
        };

        let next = AtomicUsize::new(0);
        let received = AtomicU64::new(0);
        let read = AtomicUsize::new(0);
        let missing = AtomicUsize::new(0);
        let started = Instant::now();
        let readers = clients.into_iter().map(|mut client| {
            let (next, received, read, missing) = (&next, &received, &read, &missing);
            async move {
                while received.load(Ordering::Acquire) < limits.max_bytes {
                    let index = next.fetch_add(1, Ordering::AcqRel);
                    let Some(id) = message_ids.get(index) else {
                        return Ok("files");
                    };
                    let mut block = match client.body(Selector::MessageId(id)).await {
                        Ok(block) => block,
                        Err(err) if err.failure_class() == FailureClass::SourceAbsent => {
                            missing.fetch_add(1, Ordering::AcqRel);
                            continue;
                        }
                        Err(err) => return Err(err),
                    };
                    while let Some(line) = block.next_line().await? {
                        let bytes = line.len() as u64 + 2;
                        if received.fetch_add(bytes, Ordering::AcqRel) + bytes >= limits.max_bytes {
                            // Abandoning the response closes this session.
                            return Ok("bytes");
                        }
                    }
                    read.fetch_add(1, Ordering::AcqRel);
                }
                Ok("bytes")
            }
        });
        let outcome = timeout(Duration::from_secs(limits.max_seconds), join_all(readers)).await;
        let elapsed = started.elapsed();
        let (ended_by, error) = match outcome {
            Err(_) => ("seconds", None),
            Ok(results) => {
                let ended_by = if results.iter().any(|r| matches!(r, Ok("bytes"))) {
                    "bytes"
                } else {
                    "files"
                };
                match results.into_iter().find_map(|r| r.err()) {
                    Some(err) => ("error", Some(explain(&err))),
                    None => (ended_by, None),
                }
            }
        };
        let received_bytes = received.into_inner();
        Ok(ThroughputReport {
            limits,
            received_bytes,
            elapsed_ms: elapsed.as_millis() as u64,
            bytes_per_second: (received_bytes as f64 / elapsed.as_secs_f64().max(0.001)) as u64,
            articles_read: read.into_inner(),
            articles_missing: missing.into_inner(),
            ended_by,
            bandwidth_cap: self.tap().governor.bandwidth(),
            connection_limit: self.connection_limit(),
            error,
        })
    }
}

/// Drives every future on the current task and returns their outputs in order.
async fn join_all<F: Future>(futures: impl Iterator<Item = F>) -> Vec<F::Output> {
    let mut futures: Vec<_> = futures.map(|f| (Box::pin(f), None)).collect();
    std::future::poll_fn(move |cx| {
        let mut pending = false;
        for (future, output) in &mut futures {
            if output.is_none() {
                match future.as_mut().poll(cx) {
                    std::task::Poll::Ready(value) => *output = Some(value),
                    std::task::Poll::Pending => pending = true,
                }
            }
        }
        if pending {
            return std::task::Poll::Pending;
        }
        std::task::Poll::Ready(futures.iter_mut().filter_map(|(_, o)| o.take()).collect())
    })
    .await
}
