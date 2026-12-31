//! Unified same-origin browser authentication, CSRF protection, and stream revocation.

use argon2::{Algorithm, Argon2, PasswordHash, PasswordVerifier};
use axum::http::{HeaderMap, Method, StatusCode, header};
use bindiggity_contracts::FileId;
use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::{Semaphore, watch};
use uuid::Uuid;

pub const LOOPBACK_COOKIE_NAME: &str = "bindiggity_session";
pub const DOCKER_COOKIE_NAME: &str = "__Host-bindiggity_session";
const MAX_CONCURRENT_LOGINS: usize = 4;
/// Failed password logins tolerated inside [`LOGIN_FAILURE_WINDOW`] before
/// further attempts are refused with `429`. The limit is global because the
/// application has a single administrator and a reverse proxy hides client
/// addresses; it caps online guessing at this rate however many clients try.
const MAX_LOGIN_FAILURES: usize = 10;
const LOGIN_FAILURE_WINDOW: Duration = Duration::from_secs(60);
/// Password sessions end after this long without a request, and at this age
/// regardless of use. Loopback sessions are exempt: their one-time bootstrap
/// nonce cannot be replayed, so an expired one could not be replaced.
const SESSION_IDLE_TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const SESSION_MAX_AGE: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// Oldest sessions are evicted beyond this many, bounding the table.
const MAX_SESSIONS: usize = 32;
const LAST_SEEN_GRANULARITY: Duration = Duration::from_secs(60);

#[derive(Clone, Debug)]
pub enum DeploymentMode {
    WindowsLoopback {
        expected_host: String,
        expected_origin: String,
        bootstrap_nonce: String,
    },
    DockerRemote {
        dedicated_hostname: Option<String>,
        hostname_is_dedicated: bool,
        expected_port: Option<u16>,
        admin_password_hash: String,
    },
}

#[derive(Clone, Debug)]
pub struct SessionInfo {
    pub token: String,
    pub csrf_token: String,
}

#[derive(serde::Serialize)]
pub struct AuthStatus {
    pub authenticated: bool,
    pub mode: &'static str,
    pub csrf_token: Option<String>,
}

#[derive(Default)]
struct AuthInner {
    bootstrap_nonce_consumed: bool,
    /// Replaces the one from the start of the application.
    renewed_bootstrap_nonce: Option<String>,
    sessions: HashMap<String, Session>,
    recent_login_failures: Vec<Instant>,
    blocked_files: HashSet<FileId>,
    policy_sync_failed: bool,
    /// Present unless all blocked files are known.
    rules: Option<Arc<RuleCheck>>,
}

/// Asks the rules about one file at a time.
struct RuleCheck {
    /// `None` if it can't tell.
    is_blocked: Box<dyn Fn(FileId) -> Option<bool> + Send + Sync>,
    allowed: Mutex<Allowed>,
}

/// Files found not to be blocked, and when. A stream asks for every piece it sends.
#[derive(Default)]
struct Allowed {
    files: HashMap<FileId, Instant>,
    /// Goes up when the rules change, so that an older answer is not kept.
    rules: u64,
}

impl RuleCheck {
    const VALID: Duration = Duration::from_secs(1);

    fn is_blocked(&self, file_id: FileId) -> Option<bool> {
        let lock = || self.allowed.lock().unwrap_or_else(|err| err.into_inner());
        let now = Instant::now();
        let fresh = |at: &Instant| now.saturating_duration_since(*at) < Self::VALID;
        let rules = {
            let allowed = lock();
            if allowed.files.get(&file_id).is_some_and(fresh) {
                return Some(false);
            }
            allowed.rules
        };
        let blocked = (self.is_blocked)(file_id);
        if blocked == Some(false) {
            let mut allowed = lock();
            if allowed.rules == rules {
                allowed.files.retain(|_, at| fresh(at));
                allowed.files.insert(file_id, now);
            }
        }
        blocked
    }

    fn rules_changed(&self) {
        let mut allowed = self.allowed.lock().unwrap_or_else(|err| err.into_inner());
        allowed.files.clear();
        allowed.rules += 1;
    }
}

struct Session {
    info: SessionInfo,
    created: Instant,
    last_seen: Instant,
}

impl Session {
    fn new(info: SessionInfo) -> Self {
        let now = Instant::now();
        Self {
            info,
            created: now,
            last_seen: now,
        }
    }
}

impl AuthInner {
    /// Stores a session, evicting the least recently used ones over the cap.
    /// Returns whether any existing session was evicted.
    fn insert_session(&mut self, info: SessionInfo) -> bool {
        let mut evicted = false;
        while self.sessions.len() >= MAX_SESSIONS {
            let Some(oldest) = self
                .sessions
                .iter()
                .min_by_key(|(_, s)| s.last_seen)
                .map(|(token, _)| token.clone())
            else {
                break;
            };
            self.sessions.remove(&oldest);
            evicted = true;
        }
        self.sessions.insert(info.token.clone(), Session::new(info));
        evicted
    }
}

pub struct AuthManager {
    mode: DeploymentMode,
    inner: RwLock<AuthInner>,
    revocation_gen: AtomicU64,
    revocation_tx: watch::Sender<u64>,
    login_permits: Arc<Semaphore>,
}

#[derive(Clone, Debug)]
pub struct AuthError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
}

impl AuthError {
    fn forbidden(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::FORBIDDEN,
            code,
            message: message.into(),
        }
    }

    fn unauthorized(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::UNAUTHORIZED,
            code,
            message: message.into(),
        }
    }
}

pub fn random_256bit_hex() -> String {
    // 3x UUIDv4 supplies 366 OS CSPRNG bits, compressed via BLAKE3 to a full 256-bit secret.
    let mut hasher = blake3::Hasher::new();
    for _ in 0..3 {
        hasher.update(Uuid::new_v4().as_bytes());
    }
    hasher.finalize().to_hex().to_string()
}

pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn validate_dedicated_hostname(
    hostname: Option<&str>,
    hostname_is_dedicated: bool,
) -> Result<String, &'static str> {
    if !hostname_is_dedicated {
        return Err("dedicated hostname declaration is disabled");
    }
    let Some(raw) = hostname.map(str::trim).filter(|s| !s.is_empty()) else {
        return Err("dedicated hostname is missing");
    };
    if raw.len() > 253
        || raw.bytes().any(|b| b <= 0x20 || b == 0x7f)
        || raw.contains(['/', '\\', '@', ':', '?', '#'])
        || raw.starts_with('.')
        || raw.ends_with('.')
        || raw.eq_ignore_ascii_case("localhost")
        || raw.parse::<IpAddr>().is_ok()
    {
        return Err("dedicated hostname is invalid or non-dedicated");
    }
    Ok(raw.to_ascii_lowercase())
}

impl AuthManager {
    pub fn new(mode: DeploymentMode) -> Arc<Self> {
        let (revocation_tx, _) = watch::channel(0u64);
        Arc::new(Self {
            mode,
            inner: RwLock::new(AuthInner::default()),
            revocation_gen: AtomicU64::new(0),
            revocation_tx,
            login_permits: Arc::new(Semaphore::new(MAX_CONCURRENT_LOGINS)),
        })
    }

    /// Finding every blocked file means reading the whole catalog, which takes minutes for a
    /// large one. So `is_blocked` decides about each file that is asked for. A file counts as
    /// blocked when it answers `None`. [`Self::replace_blocked_files`] ends this.
    pub fn check_each_file(
        &self,
        is_blocked: impl Fn(FileId) -> Option<bool> + Send + Sync + 'static,
    ) {
        let mut inner = self.inner.write().unwrap_or_else(|err| err.into_inner());
        inner.rules = Some(Arc::new(RuleCheck {
            is_blocked: Box::new(is_blocked),
            allowed: Mutex::default(),
        }));
        self.notify_revocation();
    }

    /// Call this once a change of the rules is saved. Running streams check their file again.
    pub fn rules_changed(&self) {
        let inner = self.inner.read().unwrap_or_else(|err| err.into_inner());
        if let Some(rules) = &inner.rules {
            rules.rules_changed();
        }
        self.notify_revocation();
    }

    pub fn mark_policy_sync_failed(&self) {
        let mut inner = self.inner.write().unwrap_or_else(|err| err.into_inner());
        if !inner.policy_sync_failed {
            inner.policy_sync_failed = true;
            self.notify_revocation();
        }
    }

    pub fn apply_blocked_file_delta(&self, added: &[FileId], removed: &[FileId]) {
        if let Ok(mut inner) = self.inner.write() {
            let mut changed = false;
            for id in added {
                changed |= inner.blocked_files.insert(*id);
            }
            for id in removed {
                changed |= inner.blocked_files.remove(id);
            }
            if changed {
                self.notify_revocation();
            }
        }
    }

    pub fn replace_blocked_files(&self, blocked: impl IntoIterator<Item = FileId>) {
        let blocked = blocked.into_iter().collect();
        if let Ok(mut inner) = self.inner.write() {
            if inner.rules.is_some() || inner.policy_sync_failed || inner.blocked_files != blocked {
                inner.blocked_files = blocked;
                inner.policy_sync_failed = false;
                self.notify_revocation();
            }
            inner.rules = None;
        }
    }

    pub fn mode(&self) -> &DeploymentMode {
        &self.mode
    }

    pub fn cookie_name(&self) -> &'static str {
        match self.mode {
            DeploymentMode::WindowsLoopback { .. } => LOOPBACK_COOKIE_NAME,
            DeploymentMode::DockerRemote { .. } => DOCKER_COOKIE_NAME,
        }
    }

    pub fn auth_status(&self, headers: &HeaderMap) -> Result<AuthStatus, AuthError> {
        self.validate_host_and_origin(&Method::GET, headers)?;
        let mode = match self.mode {
            DeploymentMode::WindowsLoopback { .. } => "loopback",
            DeploymentMode::DockerRemote { .. } => "docker",
        };
        let csrf_token = extract_cookie(headers, self.cookie_name())
            .and_then(|cookie| self.live_session(&cookie))
            .map(|session| session.csrf_token);
        Ok(AuthStatus {
            authenticated: csrf_token.is_some(),
            mode,
            csrf_token,
        })
    }

    pub fn revocation_generation(&self) -> u64 {
        self.revocation_gen.load(Ordering::Acquire)
    }

    pub fn bump_revocation_generation(&self) {
        self.revocation_gen.fetch_add(1, Ordering::AcqRel);
    }

    fn notify_revocation(&self) {
        self.bump_revocation_generation();
        self.revocation_tx
            .send_modify(|seq| *seq = seq.wrapping_add(1));
    }

    pub fn subscribe_revocation(&self) -> watch::Receiver<u64> {
        self.revocation_tx.subscribe()
    }

    fn expected_authority(&self) -> Result<(String, String), AuthError> {
        match &self.mode {
            DeploymentMode::WindowsLoopback {
                expected_host,
                expected_origin,
                ..
            } => Ok((expected_host.clone(), expected_origin.clone())),
            DeploymentMode::DockerRemote {
                dedicated_hostname,
                hostname_is_dedicated,
                expected_port,
                ..
            } => {
                let host = validate_dedicated_hostname(
                    dedicated_hostname.as_deref(),
                    *hostname_is_dedicated,
                )
                .map_err(|msg| AuthError::forbidden("dedicated_hostname_required", msg))?;
                let authority = match expected_port {
                    Some(port) if *port != 443 => format!("{host}:{port}"),
                    _ => host,
                };
                let origin = format!("https://{authority}");
                Ok((authority, origin))
            }
        }
    }

    /// Validates `Host` on every request, and `Origin` according to RFC/security boundary rules:
    /// - Mutating methods (`POST`, `PUT`, `PATCH`, `DELETE`) require an exact `Origin` match.
    /// - Safe read-only methods (`GET`, `HEAD`) allow absent `Origin` (non-CORS direct reads)
    ///   while rejecting any foreign `Origin` header if present.
    pub fn validate_host_and_origin(
        &self,
        method: &Method,
        headers: &HeaderMap,
    ) -> Result<(), AuthError> {
        let (expected_host, expected_origin) = self.expected_authority()?;

        let mut host_values = headers.get_all(header::HOST).iter();
        let Some(host_hdr) = host_values.next() else {
            return Err(AuthError::forbidden("missing_host", "Host header required"));
        };
        if host_values.next().is_some() {
            return Err(AuthError::forbidden(
                "ambiguous_host",
                "multiple Host headers",
            ));
        }
        let host_str = host_hdr
            .to_str()
            .map_err(|_| AuthError::forbidden("invalid_host", "non-ASCII Host header"))?;
        if !host_str.eq_ignore_ascii_case(&expected_host) {
            return Err(AuthError::forbidden(
                "host_mismatch",
                "Host does not match configured origin",
            ));
        }

        let is_safe_read = matches!(*method, Method::GET | Method::HEAD);
        let mut origin_values = headers.get_all(header::ORIGIN).iter();
        match (origin_values.next(), origin_values.next()) {
            (Some(_), Some(_)) => Err(AuthError::forbidden(
                "ambiguous_origin",
                "multiple Origin headers",
            )),
            (Some(origin_hdr), None) => {
                let origin_str = origin_hdr
                    .to_str()
                    .map_err(|_| AuthError::forbidden("invalid_origin", "non-ASCII Origin"))?;
                if !origin_str.eq_ignore_ascii_case(&expected_origin) {
                    return Err(AuthError::forbidden(
                        "origin_mismatch",
                        "Origin does not match configured same-origin authority",
                    ));
                }
                Ok(())
            }
            (None, _) => {
                if is_safe_read {
                    Ok(())
                } else {
                    Err(AuthError::forbidden(
                        "missing_origin",
                        "Origin header required for state-changing request",
                    ))
                }
            }
        }
    }

    /// A new one-time code for the app window, whose session ends with its browser process.
    /// Any earlier code stops working. Only code inside this process can ask for one.
    pub fn renew_bootstrap_nonce(&self) -> Option<String> {
        if !matches!(self.mode, DeploymentMode::WindowsLoopback { .. }) {
            return None;
        }
        let nonce = random_256bit_hex();
        let mut inner = self.inner.write().ok()?;
        inner.renewed_bootstrap_nonce = Some(nonce.clone());
        inner.bootstrap_nonce_consumed = false;
        Some(nonce)
    }

    pub fn bootstrap_windows(
        &self,
        headers: &HeaderMap,
        nonce: &str,
    ) -> Result<SessionInfo, AuthError> {
        self.validate_host_and_origin(&Method::POST, headers)?;
        let expected_nonce = match &self.mode {
            DeploymentMode::WindowsLoopback {
                bootstrap_nonce, ..
            } => bootstrap_nonce,
            DeploymentMode::DockerRemote { .. } => {
                return Err(AuthError::forbidden(
                    "unsupported_mode",
                    "loopback bootstrap is only enabled in Windows desktop mode",
                ));
            }
        };

        let mut inner = self
            .inner
            .write()
            .map_err(|_| AuthError::forbidden("auth_lock", "auth state poisoned"))?;
        if inner.bootstrap_nonce_consumed {
            return Err(AuthError::unauthorized(
                "bootstrap_consumed",
                "one-time bootstrap nonce already consumed",
            ));
        }
        let expected_nonce = inner
            .renewed_bootstrap_nonce
            .as_ref()
            .unwrap_or(expected_nonce);
        if !ct_eq(nonce.as_bytes(), expected_nonce.as_bytes()) || expected_nonce.is_empty() {
            return Err(AuthError::unauthorized(
                "invalid_bootstrap_nonce",
                "invalid bootstrap nonce",
            ));
        }
        inner.bootstrap_nonce_consumed = true;
        let session = SessionInfo {
            token: random_256bit_hex(),
            csrf_token: random_256bit_hex(),
        };
        if inner.insert_session(session.clone()) {
            self.notify_revocation();
        }
        Ok(session)
    }

    pub async fn login_docker(
        &self,
        headers: &HeaderMap,
        password: &str,
    ) -> Result<SessionInfo, AuthError> {
        // Check dedicated hostname FIRST so unconfigured/shared hosts fail closed with 403 and zero Set-Cookie.
        let hash = match &self.mode {
            DeploymentMode::DockerRemote {
                dedicated_hostname,
                hostname_is_dedicated,
                admin_password_hash,
                ..
            } => {
                validate_dedicated_hostname(dedicated_hostname.as_deref(), *hostname_is_dedicated)
                    .map_err(|msg| AuthError::forbidden("dedicated_hostname_required", msg))?;
                admin_password_hash.clone()
            }
            DeploymentMode::WindowsLoopback { .. } => {
                return Err(AuthError::forbidden(
                    "unsupported_mode",
                    "password login disabled in Windows loopback mode",
                ));
            }
        };
        self.validate_host_and_origin(&Method::POST, headers)?;

        {
            let mut inner = self
                .inner
                .write()
                .map_err(|_| AuthError::forbidden("auth_lock", "auth state poisoned"))?;
            let now = Instant::now();
            inner
                .recent_login_failures
                .retain(|at| now.duration_since(*at) < LOGIN_FAILURE_WINDOW);
            if inner.recent_login_failures.len() >= MAX_LOGIN_FAILURES {
                return Err(AuthError {
                    status: StatusCode::TOO_MANY_REQUESTS,
                    code: "login_throttled",
                    message: "too many failed login attempts; try again in a minute".into(),
                });
            }
        }

        let _permit = self
            .login_permits
            .clone()
            .try_acquire_owned()
            .map_err(|_| AuthError {
                status: StatusCode::TOO_MANY_REQUESTS,
                code: "login_busy",
                message: "too many concurrent login attempts".into(),
            })?;

        let pw = password.to_owned();
        let valid = tokio::task::spawn_blocking(move || {
            let Ok(parsed) = PasswordHash::new(&hash) else {
                return false;
            };
            if parsed.algorithm != Algorithm::Argon2id.ident() {
                return false;
            }
            Argon2::default()
                .verify_password(pw.as_bytes(), &parsed)
                .is_ok()
        })
        .await
        .unwrap_or(false);

        if !valid {
            if let Ok(mut inner) = self.inner.write() {
                inner.recent_login_failures.push(Instant::now());
            }
            tracing::warn!("failed password login");
            return Err(AuthError::unauthorized(
                "invalid_credentials",
                "invalid credentials",
            ));
        }

        let session = SessionInfo {
            token: random_256bit_hex(),
            csrf_token: random_256bit_hex(),
        };
        let mut inner = self
            .inner
            .write()
            .map_err(|_| AuthError::forbidden("auth_lock", "auth state poisoned"))?;
        inner.recent_login_failures.clear();
        if inner.insert_session(session.clone()) {
            self.notify_revocation();
        }
        tracing::info!("password login succeeded");
        Ok(session)
    }

    /// Whether a stored session has outlived its idle or absolute lifetime.
    fn expired(&self, session: &Session, now: Instant) -> bool {
        matches!(self.mode, DeploymentMode::DockerRemote { .. })
            && (now.duration_since(session.last_seen) >= SESSION_IDLE_TTL
                || now.duration_since(session.created) >= SESSION_MAX_AGE)
    }

    /// Looks a session up by cookie token, dropping it if it has expired and
    /// recording the use otherwise.
    fn live_session(&self, token: &str) -> Option<SessionInfo> {
        self.live_session_at(token, Instant::now())
    }

    fn live_session_at(&self, token: &str, now: Instant) -> Option<SessionInfo> {
        {
            let inner = self.inner.read().ok()?;
            let session = inner.sessions.get(token)?;
            if !self.expired(session, now)
                && now.duration_since(session.last_seen) < LAST_SEEN_GRANULARITY
            {
                return Some(session.info.clone());
            }
        }
        let mut inner = self.inner.write().ok()?;
        let session = inner.sessions.get_mut(token)?;
        if self.expired(session, now) {
            inner.sessions.remove(token);
            self.notify_revocation();
            return None;
        }
        session.last_seen = now;
        Some(session.info.clone())
    }

    pub fn authenticate(
        &self,
        method: &Method,
        headers: &HeaderMap,
    ) -> Result<SessionInfo, AuthError> {
        self.validate_host_and_origin(method, headers)?;
        let token = extract_cookie(headers, self.cookie_name())
            .ok_or_else(|| AuthError::unauthorized("missing_session", "session cookie required"))?;

        let session = self.live_session(&token).ok_or_else(|| {
            AuthError::unauthorized("invalid_session", "session is invalid or revoked")
        })?;

        if !matches!(*method, Method::GET | Method::HEAD) {
            let csrf = headers
                .get("x-csrf-token")
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| {
                    AuthError::forbidden("missing_csrf", "X-CSRF-Token header required")
                })?;
            if !ct_eq(csrf.as_bytes(), session.csrf_token.as_bytes()) {
                return Err(AuthError::forbidden(
                    "csrf_mismatch",
                    "invalid X-CSRF-Token header",
                ));
            }
        }
        Ok(session)
    }

    pub fn logout(&self, token: &str) {
        if let Ok(mut inner) = self.inner.write()
            && inner.sessions.remove(token).is_some()
        {
            self.notify_revocation();
        }
    }

    pub fn block_file(&self, file_id: FileId) {
        if let Ok(mut inner) = self.inner.write() {
            inner.blocked_files.insert(file_id);
            self.notify_revocation();
        }
    }

    pub fn is_session_active(&self, token: &str) -> bool {
        self.inner
            .read()
            .map(|inner| {
                inner
                    .sessions
                    .get(token)
                    .is_some_and(|s| !self.expired(s, Instant::now()))
            })
            .unwrap_or(false)
    }

    pub fn is_session_valid(&self, token: &str) -> bool {
        self.is_session_active(token)
    }

    /// Never invoke the catalog callback from an HTTP body poll.
    pub fn is_file_blocked_in_memory(&self, id: FileId) -> Option<bool> {
        let inner = self.inner.try_read().ok()?;
        if inner.policy_sync_failed {
            return None;
        }
        if inner.blocked_files.contains(&id) {
            return Some(true);
        }
        let Some(rules) = &inner.rules else {
            return Some(false);
        };
        let allowed = rules.allowed.try_lock().ok()?;
        (allowed.files.get(&id)?.elapsed() < RuleCheck::VALID).then_some(false)
    }

    pub fn is_file_blocked(&self, file_id: FileId) -> bool {
        self.rule_on(file_id).unwrap_or(true)
    }

    /// Unlike [`Self::is_file_blocked`], `false` when that is not known. For what must not
    /// happen to any other file, such as deleting its copies.
    pub fn is_known_to_be_blocked(&self, file_id: FileId) -> bool {
        self.rule_on(file_id).unwrap_or(false)
    }

    fn rule_on(&self, file_id: FileId) -> Option<bool> {
        let rules = {
            let inner = self.inner.read().ok()?;
            if inner.policy_sync_failed {
                return None;
            }
            if inner.blocked_files.contains(&file_id) {
                return Some(true);
            }
            inner.rules.clone()
        };
        rules.map_or(Some(false), |rules| rules.is_blocked(file_id))
    }

    pub fn session_set_cookie_header(&self, token: &str) -> String {
        match self.mode {
            DeploymentMode::WindowsLoopback { .. } => {
                format!("{LOOPBACK_COOKIE_NAME}={token}; HttpOnly; SameSite=Strict; Path=/")
            }
            DeploymentMode::DockerRemote { .. } => {
                format!("{DOCKER_COOKIE_NAME}={token}; Secure; HttpOnly; SameSite=Strict; Path=/")
            }
        }
    }

    pub fn clear_cookie_header(&self) -> &'static str {
        match self.mode {
            DeploymentMode::WindowsLoopback { .. } => {
                "bindiggity_session=; Max-Age=0; HttpOnly; SameSite=Strict; Path=/"
            }
            DeploymentMode::DockerRemote { .. } => {
                "__Host-bindiggity_session=; Max-Age=0; Secure; HttpOnly; SameSite=Strict; Path=/"
            }
        }
    }
}

fn extract_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    let mut matched: Option<String> = None;
    for raw in headers.get_all(header::COOKIE) {
        let Ok(raw_str) = raw.to_str() else {
            return None;
        };
        for pair in raw_str.split(';') {
            let trimmed = pair.trim();
            let Some((k, v)) = trimmed.split_once('=') else {
                continue;
            };
            if k.trim() == name {
                let val = v.trim();
                if val.is_empty() || matched.is_some() {
                    return None;
                }
                matched = Some(val.to_owned());
            }
        }
    }
    matched
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_sync_failure_blocks_every_file_until_full_rebuild() {
        let auth = AuthManager::new(DeploymentMode::WindowsLoopback {
            expected_host: "localhost".into(),
            expected_origin: "http://localhost".into(),
            bootstrap_nonce: "test".into(),
        });
        auth.replace_blocked_files([FileId(1)]);
        let revocation = auth.subscribe_revocation();
        auth.mark_policy_sync_failed();
        assert!(revocation.has_changed().unwrap());
        assert!(auth.is_file_blocked(FileId(1)));
        assert!(auth.is_file_blocked(FileId(2)));
        auth.apply_blocked_file_delta(&[FileId(2)], &[FileId(1)]);
        assert!(auth.is_file_blocked(FileId(1)));
        assert!(auth.is_file_blocked(FileId(3)));
        auth.replace_blocked_files([FileId(2)]);
        assert!(!auth.is_file_blocked(FileId(1)));
        assert!(auth.is_file_blocked(FileId(2)));
        assert!(!auth.is_file_blocked(FileId(3)));
    }

    #[test]
    fn each_file_is_checked_until_all_blocked_files_are_known() {
        let auth = docker();
        let rules = Arc::new(Mutex::new((HashSet::from([FileId(1)]), 0)));
        auth.check_each_file({
            let rules = rules.clone();
            move |id| {
                let mut rules = rules.lock().unwrap();
                rules.1 += 1;
                (id != FileId(9)).then(|| rules.0.contains(&id))
            }
        });
        assert!(auth.is_file_blocked(FileId(1)) && !auth.is_file_blocked(FileId(2)));
        // A file that can't be checked is refused, but it is not known to be blocked.
        assert!(auth.is_file_blocked(FileId(9)) && !auth.is_known_to_be_blocked(FileId(9)));
        assert!(auth.is_known_to_be_blocked(FileId(1)));

        let asked = rules.lock().unwrap().1;
        assert_eq!(auth.is_file_blocked_in_memory(FileId(2)), Some(false));
        assert_eq!(auth.is_file_blocked_in_memory(FileId(8)), None);
        assert!(!auth.is_file_blocked(FileId(2)));
        assert_eq!(rules.lock().unwrap().1, asked, "a stream asks all the time");
        rules.lock().unwrap().0.insert(FileId(2));
        let generation = auth.revocation_generation();
        auth.rules_changed();
        assert_ne!(generation, auth.revocation_generation());
        assert_eq!(auth.is_file_blocked_in_memory(FileId(2)), None);
        assert!(auth.is_file_blocked(FileId(2)));

        auth.mark_policy_sync_failed();
        assert!(auth.is_file_blocked(FileId(3)) && !auth.is_known_to_be_blocked(FileId(3)));
        auth.replace_blocked_files([FileId(3)]);
        let asked = rules.lock().unwrap().1;
        let blocked = [1, 2, 3, 9].map(|id| auth.is_file_blocked(FileId(id)));
        assert_eq!(blocked, [false, false, true, false]);
        assert_eq!(rules.lock().unwrap().1, asked);
    }

    #[test]
    fn a_renewed_code_signs_in_once_and_ends_the_earlier_code() {
        let auth = AuthManager::new(DeploymentMode::WindowsLoopback {
            expected_host: "127.0.0.1:1".into(),
            expected_origin: "http://127.0.0.1:1".into(),
            bootstrap_nonce: "first".into(),
        });
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, "127.0.0.1:1".parse().unwrap());
        headers.insert(header::ORIGIN, "http://127.0.0.1:1".parse().unwrap());
        let refused = |code| auth.bootstrap_windows(&headers, code).unwrap_err().code;
        let second = auth.renew_bootstrap_nonce().unwrap();
        assert_eq!(refused("first"), "invalid_bootstrap_nonce");
        auth.bootstrap_windows(&headers, &second).unwrap();
        assert_eq!(refused(&second), "bootstrap_consumed");
        let third = auth.renew_bootstrap_nonce().unwrap();
        assert_eq!(refused(&second), "invalid_bootstrap_nonce");
        auth.bootstrap_windows(&headers, &third).unwrap();
        assert!(docker().renew_bootstrap_nonce().is_none());
    }

    fn docker() -> Arc<AuthManager> {
        AuthManager::new(DeploymentMode::DockerRemote {
            dedicated_hostname: Some("bin.example.test".into()),
            hostname_is_dedicated: true,
            expected_port: None,
            admin_password_hash: "not-a-valid-hash".into(),
        })
    }

    fn login_headers() -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, "bin.example.test".parse().unwrap());
        headers.insert(header::ORIGIN, "https://bin.example.test".parse().unwrap());
        headers
    }

    fn session(n: usize) -> SessionInfo {
        SessionInfo {
            token: format!("token-{n}"),
            csrf_token: format!("csrf-{n}"),
        }
    }

    #[tokio::test]
    async fn repeated_failed_logins_are_throttled_then_released() {
        let auth = docker();
        let headers = login_headers();
        for _ in 0..MAX_LOGIN_FAILURES {
            let err = auth.login_docker(&headers, "wrong").await.unwrap_err();
            assert_eq!(err.status, StatusCode::UNAUTHORIZED);
        }
        let err = auth.login_docker(&headers, "wrong").await.unwrap_err();
        assert_eq!(err.status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(err.code, "login_throttled");

        // Once the failures age out of the window the next attempt is
        // evaluated again instead of being throttled.
        let aged = Instant::now().checked_sub(LOGIN_FAILURE_WINDOW).unwrap();
        auth.inner
            .write()
            .unwrap()
            .recent_login_failures
            .iter_mut()
            .for_each(|at| *at = aged);
        let err = auth.login_docker(&headers, "wrong").await.unwrap_err();
        assert_eq!(err.code, "invalid_credentials");
    }

    // Expiry is tested by moving "now" forward, so the result does not depend
    // on how long the machine has been up.
    #[test]
    fn docker_sessions_expire_when_idle() {
        let auth = docker();
        auth.inner.write().unwrap().insert_session(session(1));
        let revocation = auth.subscribe_revocation();
        let now = Instant::now();
        let almost = now + SESSION_IDLE_TTL - Duration::from_secs(60);
        assert!(auth.live_session_at("token-1", almost).is_some());
        // That use refreshed the idle timer.
        assert!(
            auth.live_session_at("token-1", now + SESSION_IDLE_TTL)
                .is_some()
        );
        assert!(!revocation.has_changed().unwrap());

        let idle = now + SESSION_IDLE_TTL * 2;
        assert!(auth.live_session_at("token-1", idle).is_none());
        assert!(revocation.has_changed().unwrap());
        assert!(
            !auth.is_session_active("token-1"),
            "expired session is removed"
        );
    }

    #[test]
    fn docker_sessions_expire_at_max_age_even_when_used() {
        let auth = docker();
        auth.inner.write().unwrap().insert_session(session(1));
        let start = Instant::now();
        let day = Duration::from_secs(24 * 60 * 60);
        for n in 1..30 {
            assert!(auth.live_session_at("token-1", start + day * n).is_some());
        }
        let past_max = start + SESSION_MAX_AGE + Duration::from_secs(1);
        assert!(auth.live_session_at("token-1", past_max).is_none());
    }

    #[test]
    fn loopback_sessions_do_not_expire() {
        let auth = AuthManager::new(DeploymentMode::WindowsLoopback {
            expected_host: "localhost".into(),
            expected_origin: "http://localhost".into(),
            bootstrap_nonce: "test".into(),
        });
        auth.inner.write().unwrap().insert_session(session(1));
        let later = Instant::now() + SESSION_MAX_AGE * 2;
        assert!(auth.live_session_at("token-1", later).is_some());
    }

    #[test]
    fn session_cap_evicts_the_least_recently_used() {
        let mut inner = AuthInner::default();
        let base = Instant::now();
        for n in 0..MAX_SESSIONS {
            assert!(!inner.insert_session(session(n)));
            inner
                .sessions
                .get_mut(&format!("token-{n}"))
                .unwrap()
                .last_seen = base + Duration::from_secs(n as u64 + 1);
        }
        inner.sessions.get_mut("token-0").unwrap().last_seen = base + Duration::from_secs(10_000);
        assert!(inner.insert_session(session(MAX_SESSIONS)));
        assert_eq!(inner.sessions.len(), MAX_SESSIONS);
        assert!(inner.sessions.contains_key("token-0"), "recently used kept");
        assert!(!inner.sessions.contains_key("token-1"), "oldest evicted");
    }
}
