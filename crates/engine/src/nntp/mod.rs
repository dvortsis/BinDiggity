//! TLS-only NNTP reader. Each lease owns its session through the final CRLF.

#[cfg(test)]
mod tests;
mod wire;
use rustls::{ClientConfig, RootCertStore};
use rustls_pki_types::{CertificateDer, ServerName, pem::PemObject};
use schmooze_contracts::{EpochId, FailureClass, GroupId, ProviderEndpointId, ScopedArticleNumber};
use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::ops::RangeInclusive;
use std::path::Path;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::timeout;
use tokio_rustls::TlsConnector;
use wire::{IO_TIMEOUT, Wire};

const MAX_OVERVIEW_BYTES: usize = 32 * 1024 * 1024;
const MAX_OVERVIEW_UNRESOLVED: usize = 1024;
const OVERVIEW_DEADLINE: std::time::Duration = std::time::Duration::from_secs(120);

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("connection interrupted")]
    Interrupted,
    #[error("invalid NNTP response")]
    Protocol,
    #[error("response exceeds resource limit")]
    Limit,
    #[error("invalid endpoint, credentials or command argument")]
    Configuration,
    #[error("TLS peer validation or negotiation failed")]
    Tls,
    #[error("NNTP status {0}")]
    Status(u16),
    #[error("article number scope or identity conflict")]
    EpochConflict,
}

impl From<std::io::Error> for Error {
    fn from(err: std::io::Error) -> Self {
        if err.kind() == std::io::ErrorKind::InvalidData
            && err.get_ref().is_some_and(|e| e.is::<rustls::Error>())
        {
            return Self::Tls;
        }
        Self::Interrupted
    }
}

impl Error {
    pub fn failure_class(&self) -> FailureClass {
        match self {
            Self::Status(423 | 430 | 411) => FailureClass::SourceAbsent,
            Self::Status(480..=483 | 502) | Self::Configuration | Self::Tls => {
                FailureClass::UserOrConfigAction
            }
            Self::Status(500 | 501 | 503) => FailureClass::UnsupportedOrAmbiguous,
            Self::Protocol | Self::EpochConflict => FailureClass::IntegrityOrSecurity,
            Self::Limit => FailureClass::ResourcePressure,
            Self::Interrupted | Self::Status(_) => FailureClass::TransientRemote,
        }
    }
}

pub fn default_root_cert_store(extra_pem_path: Option<&Path>) -> Result<RootCertStore> {
    let mut roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    if let Some(path) = extra_pem_path {
        let initial = roots.len();
        for cert in CertificateDer::pem_file_iter(path).map_err(|_| Error::Configuration)? {
            roots
                .add(cert.map_err(|_| Error::Configuration)?)
                .map_err(|_| Error::Configuration)?;
        }
        if roots.len() == initial {
            return Err(Error::Configuration);
        }
    }
    Ok(roots)
}

pub struct Endpoint {
    pub id: ProviderEndpointId,
    pub host: String,
    pub port: u16,
    pub server_name: String,
    pub roots: RootCertStore,
    pub credentials: Option<(String, String)>,
    pub compress: bool,
}

type Capabilities = BTreeMap<String, Vec<String>>;
struct Session {
    wire: Wire,
    capabilities: Capabilities,
}

struct PoolInner {
    endpoint: Endpoint,
    starttls: bool,
    connector: TlsConnector,
    name: ServerName<'static>,
    permits: Arc<Semaphore>,
    idle: Mutex<Vec<Session>>,
}

#[derive(Clone)]
pub struct Pool(Arc<PoolInner>);

impl Pool {
    pub fn new(endpoint: Endpoint, max_connections: NonZeroUsize) -> Result<Self> {
        Self::new_with_tls_mode(endpoint, max_connections, false)
    }

    pub fn new_with_tls_mode(
        endpoint: Endpoint,
        max_connections: NonZeroUsize,
        starttls: bool,
    ) -> Result<Self> {
        if max_connections.get() > Semaphore::MAX_PERMITS || endpoint.id.get() <= 0 {
            return Err(Error::Configuration);
        }
        let name =
            ServerName::try_from(endpoint.server_name.clone()).map_err(|_| Error::Configuration)?;
        let config = ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .map_err(|_| Error::Configuration)?
        .with_root_certificates(endpoint.roots.clone())
        .with_no_client_auth();
        Ok(Self(Arc::new(PoolInner {
            endpoint,
            starttls,
            connector: TlsConnector::from(Arc::new(config)),
            name,
            permits: Arc::new(Semaphore::new(max_connections.get())),
            idle: Mutex::default(),
        })))
    }

    pub async fn acquire(&self) -> Result<Client> {
        let permit = self
            .0
            .permits
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| Error::Interrupted)?;
        let idle = self.0.idle.lock().expect("idle pool lock").pop();
        let fresh = idle.is_none();
        let session = match idle {
            Some(session) => session,
            None => {
                let endpoint = &self.0.endpoint;
                let mut tcp = timeout(
                    IO_TIMEOUT,
                    TcpStream::connect((endpoint.host.as_str(), endpoint.port)),
                )
                .await
                .map_err(|_| Error::Interrupted)??;
                if self.0.starttls {
                    timeout(IO_TIMEOUT, negotiate_starttls(&mut tcp))
                        .await
                        .map_err(|_| Error::Tls)?
                        .map_err(|_| Error::Tls)?;
                }
                let tls = timeout(
                    IO_TIMEOUT,
                    self.0.connector.connect(self.0.name.clone(), tcp),
                )
                .await
                .map_err(|_| {
                    if self.0.starttls {
                        Error::Tls
                    } else {
                        Error::Interrupted
                    }
                })?
                .map_err(|e| {
                    if self.0.starttls || e.kind() == std::io::ErrorKind::InvalidData {
                        Error::Tls
                    } else {
                        Error::Interrupted
                    }
                })?;
                Session {
                    wire: Wire::new(tls),
                    capabilities: Capabilities::new(),
                }
            }
        };
        let mut client = Client {
            pool: self.clone(),
            session: Some(session),
            _permit: permit,
            ready: !fresh,
            group: None,
        };
        if fresh && let Err(error) = client.initialize().await {
            client.ready = false;
            return Err(error);
        }
        Ok(client)
    }
}

// Only consume the status line. No plaintext buffer crosses the TLS boundary.
async fn plaintext_status(stream: &mut TcpStream) -> Result<u16> {
    let mut line = Vec::new();
    while line.len() < 512 {
        let byte = stream.read_u8().await?;
        line.push(byte);
        if byte == b'\n' {
            let status = line.strip_suffix(b"\r\n").ok_or(Error::Protocol)?;
            if status.iter().any(u8::is_ascii_control) {
                return Err(Error::Protocol);
            }
            return status_code(status);
        }
    }
    Err(Error::Limit)
}

async fn negotiate_starttls(stream: &mut TcpStream) -> Result<()> {
    if !matches!(plaintext_status(stream).await?, 200 | 201) {
        return Err(Error::Tls);
    }
    stream.write_all(b"STARTTLS\r\n").await?;
    if plaintext_status(stream).await? != 382 {
        return Err(Error::Tls);
    }
    Ok(())
}

fn status_code(line: &[u8]) -> Result<u16> {
    let code = line.get(..3).and_then(decimal).ok_or(Error::Protocol)?;
    if !(100..600).contains(&code) || line.get(3).is_some_and(|&b| b != b' ') {
        return Err(Error::Protocol);
    }
    Ok(code as u16)
}

pub struct Client {
    pool: Pool,
    session: Option<Session>,
    _permit: OwnedSemaphorePermit,
    ready: bool,
    group: Option<(GroupId, EpochId)>,
}

impl Drop for Client {
    fn drop(&mut self) {
        if self.ready
            && let Some(session) = self.session.take()
        {
            self.pool
                .0
                .idle
                .lock()
                .expect("idle pool lock")
                .push(session);
        }
    }
}

impl Client {
    fn session(&mut self) -> &mut Session {
        self.session.as_mut().expect("live lease")
    }

    pub fn capabilities(&self) -> &BTreeMap<String, Vec<String>> {
        &self.session.as_ref().expect("live lease").capabilities
    }

    async fn status(&mut self) -> Result<(u16, Vec<u8>)> {
        let line = self.session().wire.line().await?;
        let code = status_code(&line)?;
        Ok((code, line.get(4..).unwrap_or_default().to_vec()))
    }

    async fn command(&mut self, command: &str, expected: &[u16]) -> Result<(u16, Vec<u8>)> {
        if !self.ready {
            return Err(Error::Interrupted);
        }
        if command.len() > 510 || command.bytes().any(|b| b.is_ascii_control()) {
            return Err(Error::Configuration);
        }
        self.ready = false;
        self.session().wire.command(command).await?;
        let (code, detail) = self.status().await?;
        if !expected.contains(&code) {
            // Negative replies are single-line. A 400 closes the session.
            self.ready = code > 400;
            return Err(Error::Status(code));
        }
        Ok((code, detail))
    }

    async fn initialize(&mut self) -> Result<()> {
        if !self.pool.0.starttls {
            let (greeting, _) = self.status().await?;
            if !matches!(greeting, 200 | 201) {
                return Err(Error::Status(greeting));
            }
        }
        self.ready = true;
        let credentials = self.pool.0.endpoint.credentials.clone();
        let must_auth = match self.refresh_capabilities().await {
            Err(Error::Status(480)) if credentials.is_some() => true,
            res => {
                res?;
                false
            }
        };
        let mut mode_pending =
            self.capabilities().contains_key("MODE-READER") || self.capabilities().is_empty();
        if mode_pending && !must_auth {
            match self.mode_reader().await {
                Err(Error::Status(480)) if credentials.is_some() => (),
                res => {
                    res?;
                    mode_pending = false;
                }
            }
        }
        if let Some((user, pass)) = credentials {
            let (code, _) = self
                .command(&format!("AUTHINFO USER {user}"), &[281, 381])
                .await?;
            self.ready = true;
            if code == 381 {
                self.command(&format!("AUTHINFO PASS {pass}"), &[281])
                    .await?;
                self.ready = true;
            }
            self.refresh_capabilities().await?;
            if mode_pending || self.capabilities().contains_key("MODE-READER") {
                self.mode_reader().await?;
            }
        }
        if self.pool.0.endpoint.compress
            && self
                .capabilities()
                .get("COMPRESS")
                .is_some_and(|v| v.iter().any(|s| s == "DEFLATE"))
        {
            self.command("COMPRESS DEFLATE", &[206]).await?;
            self.session().wire.compress();
            self.ready = true;
        }
        Ok(())
    }

    async fn refresh_capabilities(&mut self) -> Result<()> {
        match self.command("CAPABILITIES", &[101]).await {
            Err(Error::Status(500 | 501)) => {
                self.session().capabilities.clear();
                return Ok(());
            }
            result => {
                result?;
            }
        }
        let mut caps = Capabilities::new();
        let mut size = 0;
        let mut block = Block::new(self);
        while let Some(line) = block.next_line().await? {
            size += line.len() + 2;
            if size > 65536 {
                return Err(Error::Limit);
            }
            let mut fields = std::str::from_utf8(&line)
                .map_err(|_| Error::Protocol)?
                .split_ascii_whitespace()
                .map(str::to_ascii_uppercase);
            let name = fields.next().ok_or(Error::Protocol)?;
            caps.insert(name, fields.collect());
        }
        self.session().capabilities = caps;
        Ok(())
    }

    pub async fn mode_reader(&mut self) -> Result<()> {
        match self.command("MODE READER", &[200, 201]).await {
            Err(Error::Status(500 | 501)) if self.capabilities().is_empty() => Ok(()),
            result => {
                result?;
                self.ready = true;
                self.group = None;
                self.refresh_capabilities().await
            }
        }
    }

    pub async fn group(&mut self, name: &str, group: GroupId, epoch: EpochId) -> Result<GroupInfo> {
        if !atom(name) || group.get() <= 0 || epoch.get() <= 0 {
            return Err(Error::Configuration);
        }
        let (_, detail) = self.command(&format!("GROUP {name}"), &[211]).await?;
        let mut fields = detail.split(|&b| b == b' ').filter(|s| !s.is_empty());
        let count = fields.next().and_then(decimal).ok_or(Error::Protocol)?;
        let low = fields.next().and_then(decimal).ok_or(Error::Protocol)?;
        let high = fields.next().and_then(decimal).ok_or(Error::Protocol)?;
        if fields.next() != Some(name.as_bytes()) {
            return Err(Error::EpochConflict);
        }
        self.group = Some((group, epoch));
        self.ready = true;
        Ok(GroupInfo {
            count,
            low: self.number(low)?,
            high: self.number(high)?,
        })
    }

    fn number(&self, article_number: u64) -> Result<ScopedArticleNumber> {
        let (group_id, epoch_id) = self.group.ok_or(Error::EpochConflict)?;
        Ok(ScopedArticleNumber {
            endpoint_id: self.pool.0.endpoint.id,
            group_id,
            epoch_id,
            article_number,
        })
    }

    fn check(&self, n: ScopedArticleNumber) -> Result<u64> {
        if self.number(n.article_number)? != n || n.article_number == 0 {
            return Err(Error::EpochConflict);
        }
        Ok(n.article_number)
    }

    pub async fn overview(
        &mut self,
        first: ScopedArticleNumber,
        last: ScopedArticleNumber,
    ) -> Result<Overview> {
        if self.number(first.article_number)? != first || self.number(last.article_number)? != last
        {
            return Err(Error::EpochConflict);
        }
        // RFC 3977 §6.1.1.2 empty-group bounds: `0..=0` or `high + 1 == low` (e.g. `1..=0`, `4000..=3999`).
        if (first.article_number == 0 && last.article_number == 0)
            || first.article_number.checked_sub(1) == Some(last.article_number)
        {
            return Ok(Overview::default());
        }
        let (lo, hi) = (self.check(first)?, self.check(last)?);
        if lo > hi {
            return Err(Error::Configuration);
        }
        let range = format!("{lo}-{hi}");
        let result = if self.capabilities().contains_key("OVER") {
            self.command(&format!("OVER {range}"), &[224]).await
        } else {
            Err(Error::Status(500))
        };
        match result {
            Err(Error::Status(500 | 501)) => {
                match self.command(&format!("XOVER {range}"), &[224]).await {
                    Err(Error::Status(423)) => return Ok(Overview::default()),
                    res => {
                        res?;
                    }
                }
            }
            Err(Error::Status(423)) => return Ok(Overview::default()),
            res => {
                res?;
            }
        }
        let max_records = usize::try_from(hi - lo + 1)
            .unwrap_or(usize::MAX)
            .saturating_add(MAX_OVERVIEW_UNRESOLVED);
        let mut total_bytes: usize = 0;
        let mut overview = Overview::default();
        let mut block = Block::new(self);
        timeout(OVERVIEW_DEADLINE, async {
            while let Some(line) = block.next_line().await? {
                total_bytes = total_bytes.checked_add(line.len()).ok_or(Error::Limit)?;
                if total_bytes > MAX_OVERVIEW_BYTES
                    || overview.records.len() + overview.unresolved.len() >= max_records
                {
                    return Err(Error::Limit);
                }
                match parse_overview(&line, first, lo..=hi) {
                    Some(row) => overview.records.push(row),
                    None => {
                        if overview.unresolved.len() >= MAX_OVERVIEW_UNRESOLVED {
                            return Err(Error::Limit);
                        }
                        overview.unresolved.push(line);
                    }
                }
            }
            Ok::<_, Error>(())
        })
        .await
        .map_err(|_| Error::Interrupted)??;
        Ok(overview)
    }

    async fn article_command(
        &mut self,
        verb: &str,
        selector: Selector<'_>,
        expected: u16,
    ) -> Result<String> {
        let arg = match selector {
            Selector::Number(n) => self.check(n)?.to_string(),
            Selector::MessageId(id) if message_id(id) => id.to_owned(),
            _ => return Err(Error::Configuration),
        };
        let (_, detail) = self.command(&format!("{verb} {arg}"), &[expected]).await?;
        let mut fields = std::str::from_utf8(&detail)
            .map_err(|_| Error::Protocol)?
            .split_ascii_whitespace();
        let number = fields
            .next()
            .and_then(|s| decimal(s.as_bytes()))
            .ok_or(Error::Protocol)?;
        let id = fields
            .next()
            .filter(|s| message_id(s))
            .ok_or(Error::Protocol)?;
        match selector {
            Selector::Number(n) if number != n.article_number => Err(Error::EpochConflict),
            Selector::MessageId(expected_id) if expected_id != id => Err(Error::EpochConflict),
            _ => Ok(id.to_owned()),
        }
    }

    pub async fn stat(&mut self, selector: Selector<'_>) -> Result<String> {
        let id = self.article_command("STAT", selector, 223).await?;
        self.ready = true;
        Ok(id)
    }

    pub async fn body(&mut self, selector: Selector<'_>) -> Result<Block<'_>> {
        self.article_command("BODY", selector, 222).await?;
        Ok(Block::new(self))
    }

    pub async fn article(&mut self, selector: Selector<'_>) -> Result<Block<'_>> {
        self.article_command("ARTICLE", selector, 220).await?;
        Ok(Block::new(self))
    }

    pub async fn quit(mut self) -> Result<()> {
        let reply = self.command("QUIT", &[205]).await;
        self.ready = false;
        reply.map(|_| ())
    }
}

#[derive(Clone, Copy)]
pub enum Selector<'a> {
    Number(ScopedArticleNumber),
    MessageId(&'a str),
}

pub struct GroupInfo {
    pub count: u64,
    pub low: ScopedArticleNumber,
    pub high: ScopedArticleNumber,
}

#[derive(Debug, Default)]
pub struct Overview {
    pub records: Vec<OverviewRow>,
    pub unresolved: Vec<Vec<u8>>,
}

#[derive(Debug)]
pub struct OverviewRow {
    pub number: ScopedArticleNumber,
    pub subject: Vec<u8>,
    pub from: Vec<u8>,
    pub date: Vec<u8>,
    pub message_id: String,
    pub references: Vec<u8>,
    pub bytes: u64,
    pub lines: u64,
}

fn atom(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_graphic())
}
fn message_id(s: &str) -> bool {
    s.strip_prefix('<')
        .and_then(|s| s.strip_suffix('>'))
        .is_some_and(|s| atom(s) && !s.contains(['<', '>']))
}
fn decimal(s: &[u8]) -> Option<u64> {
    if s.is_empty() || !s.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(s).ok()?.parse().ok()
}
fn parse_overview(
    line: &[u8],
    scope: ScopedArticleNumber,
    range: RangeInclusive<u64>,
) -> Option<OverviewRow> {
    let mut f = line.split(|&b| b == b'\t');
    let n = decimal(f.next()?)?;
    if !range.contains(&n) {
        return None;
    }
    let (subject, from, date) = (f.next()?.to_vec(), f.next()?.to_vec(), f.next()?.to_vec());
    let id = std::str::from_utf8(f.next()?).ok()?;
    if !message_id(id) {
        return None;
    }
    Some(OverviewRow {
        number: ScopedArticleNumber {
            article_number: n,
            ..scope
        },
        subject,
        from,
        date,
        message_id: id.to_owned(),
        references: f.next()?.to_vec(),
        bytes: decimal(f.next()?)?,
        lines: decimal(f.next()?)?,
    })
}

#[derive(Debug, thiserror::Error)]
pub enum YencBlockError {
    #[error(transparent)]
    Transport(#[from] Error),
    #[error(transparent)]
    Decode(#[from] crate::reconstruction::DecodeError),
}

impl YencBlockError {
    pub fn failure_class(&self) -> FailureClass {
        match self {
            Self::Transport(err) => err.failure_class(),
            Self::Decode(_) => FailureClass::IntegrityOrSecurity,
        }
    }
}

pub struct Block<'a> {
    client: &'a mut Client,
    done: bool,
}

impl<'a> Block<'a> {
    fn new(client: &'a mut Client) -> Self {
        Self {
            client,
            done: false,
        }
    }

    /// Drains the entire NNTP multiline block through its terminating `.` before finalizing `YencDecoder`.
    pub async fn decode_yenc<W: std::io::Write>(
        mut self,
        decoder: crate::reconstruction::YencDecoder<W>,
    ) -> std::result::Result<(crate::reconstruction::Part, W), YencBlockError> {
        let mut decoder = decoder;
        while let Some(line) = self.next_line().await? {
            decoder.push_line(&line)?;
        }
        Ok(decoder.finish()?)
    }

    /// Lines exclude CRLF. Dropping or cancelling a partial response retires the session.
    pub async fn next_line(&mut self) -> Result<Option<Vec<u8>>> {
        if self.done {
            return if self.client.ready {
                Ok(None)
            } else {
                Err(Error::Interrupted)
            };
        }
        // A cancelled read may have consumed part of a line. Never resume it.
        self.done = true;
        let mut line = self.client.session().wire.line().await?;
        if line == b"." {
            self.client.ready = true;
            return Ok(None);
        }
        if line.starts_with(b".") {
            if !line.starts_with(b"..") {
                return Err(Error::Protocol);
            }
            line.remove(0);
        }
        self.done = false;
        Ok(Some(line))
    }
}
