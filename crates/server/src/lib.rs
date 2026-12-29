//! Axum HTTP + SSE + RFC 9110 Range server & unified same-origin auth (Phase 1 Integrator).

pub mod about_api;
mod accounts_api;
mod aliases_api;
pub mod api;
pub mod auth;
pub mod automation;
pub mod backups_api;
mod category_api;
pub mod compact_api;
mod connections;
mod content_api;
mod download_queue;
mod failure_text;
mod file_index;
mod group_removal;
mod grouping;
mod library_api;
mod list_jobs_api;
mod passwords_api;
mod playback_api;
mod qol_api;
pub mod range;
mod rejoin;
pub mod retention;
pub mod saved_files_api;
mod schedule_api;
pub mod scheduler;
pub mod sse;
mod startup;
pub mod static_ui;
pub mod storage_locations;
mod storage_sizes;
mod stuck_jobs;
mod thumbnail_api;
pub mod work;
pub mod worker;

pub use api::{AppState, build_router};
pub use auth::{AuthError, AuthManager, DeploymentMode, SessionInfo, random_256bit_hex};
pub use bindiggity_engine::media::{MediaCoordinator, ThumbnailDecoder};
pub use range::MediaRegistry;
pub use sse::EventBus;
pub use static_ui::build_router_with_static_ui;
pub use worker::JobRunner;

pub use bindiggity_engine::storage::DualRootConfig;

/// Resolve the cold root from the `BINDIGGITY_COLD_ROOT` value. Unset or empty (as Unraid passes
/// an unfilled variable) selects `<hot_root>/cold` without touching the filesystem.
pub fn resolve_dual_roots(
    hot_root: &std::path::Path,
    cold_root: Option<std::ffi::OsString>,
) -> Result<DualRootConfig, bindiggity_contracts::ContractError> {
    match cold_root.filter(|value| !value.is_empty()) {
        Some(cold) => bindiggity_engine::storage::validate_cold_root(
            hot_root,
            Some(std::path::Path::new(&cold)),
        ),
        None => Ok(DualRootConfig::default_for(hot_root)),
    }
}

/// Hash a configured Docker password with a fresh salt and the login verifier's algorithm.
pub fn hash_admin_password(password: &str) -> Result<String, &'static str> {
    use argon2::{Argon2, PasswordHasher, password_hash::SaltString};
    if password.is_empty() {
        return Err("empty admin password");
    }
    let salt =
        SaltString::encode_b64(uuid::Uuid::new_v4().as_bytes()).map_err(|_| "invalid salt")?;
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|_| "admin password hashing failed")
}

pub fn validate_admin_hash(hash: &str) -> Result<(), &'static str> {
    let parsed = argon2::PasswordHash::new(hash).map_err(|_| "invalid admin password hash")?;
    if parsed.algorithm != argon2::Algorithm::Argon2id.ident()
        || parsed.hash.is_none()
        || parsed.salt.is_none()
    {
        return Err("expected a salted Argon2id password hash");
    }
    let params = argon2::Params::try_from(&parsed).map_err(|_| "invalid Argon2 parameters")?;
    // Floor: the OWASP minimum for Argon2id, which is also what
    // `--hash-password` produces. A weaker supplied hash is refused at startup.
    if params.m_cost() < MIN_ARGON2_MEMORY_KIB || params.t_cost() < MIN_ARGON2_ITERATIONS {
        return Err(
            "admin password hash is too weak: need Argon2id with m>=19456 KiB and t>=2 (create one with --hash-password)",
        );
    }
    Ok(())
}

const MIN_ARGON2_MEMORY_KIB: u32 = 19_456;
const MIN_ARGON2_ITERATIONS: u32 = 2;

#[cfg(test)]
mod admin_hash_tests {
    use super::*;
    use argon2::{Algorithm, Argon2, Params, PasswordHasher, Version, password_hash::SaltString};

    fn hash_with(m: u32, t: u32) -> String {
        let salt = SaltString::encode_b64(b"0123456789abcdef").unwrap();
        Argon2::new(
            Algorithm::Argon2id,
            Version::V0x13,
            Params::new(m, t, 1, None).unwrap(),
        )
        .hash_password(b"pw", &salt)
        .unwrap()
        .to_string()
    }

    #[test]
    fn generated_hash_meets_the_floor() {
        validate_admin_hash(&hash_admin_password("correct horse").unwrap()).unwrap();
    }

    #[test]
    fn weak_parameters_are_refused_with_a_named_error() {
        for (m, t) in [(4096, 3), (19_456, 1)] {
            let err = validate_admin_hash(&hash_with(m, t)).unwrap_err();
            assert!(err.contains("too weak"), "{err}");
        }
        validate_admin_hash(&hash_with(19_456, 2)).unwrap();
    }

    #[test]
    fn non_argon2id_or_garbage_is_refused() {
        assert!(validate_admin_hash("not-a-hash").is_err());
        assert!(validate_admin_hash("").is_err());
    }
}

/// Ends [`serve_until_stopped`] from another thread. A stop during start-up takes effect
/// once `initialize` has returned.
#[derive(Clone, Default)]
pub struct StopHandle(std::sync::Arc<tokio::sync::Notify>);

impl StopHandle {
    pub fn stop(&self) {
        self.0.notify_one();
    }
}

/// Runs the server. When it has ended, work that still hangs, such as a write to a drive that
/// does not answer, does not keep the process for longer than this.
fn run(
    server: impl Future<Output = Result<(), Box<dyn std::error::Error>>>,
) -> Result<(), Box<dyn std::error::Error>> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let result = runtime.block_on(server);
    runtime.shutdown_timeout(std::time::Duration::from_secs(5));
    result
}

/// Starts background work again when it panics, until the application ends. Dropping this
/// ends the work.
pub(crate) async fn keep_running<F>(
    name: &'static str,
    stopping: &std::sync::atomic::AtomicBool,
    work: impl Fn() -> F,
) where
    F: Future<Output = ()> + Send + 'static,
{
    loop {
        let mut task = tokio::task::JoinSet::new();
        task.spawn(work());
        let ended = task.join_next().await;
        let panicked = matches!(&ended, Some(Err(err)) if err.is_panic());
        if !panicked || stopping.load(std::sync::atomic::Ordering::Acquire) {
            return;
        }
        tracing::error!(
            name,
            "background work ended unexpectedly; starting it again"
        );
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
    }
}

/// Serves until the process is asked to end. Binds first, so that ephemeral ports are
/// included in the same-origin authority.
pub fn serve_application(
    bind: std::net::SocketAddr,
    static_dir: Option<std::path::PathBuf>,
    initialize: impl FnOnce(
        std::net::SocketAddr,
    ) -> Result<std::sync::Arc<AppState>, Box<dyn std::error::Error>>
    + Send
    + 'static,
) -> Result<(), Box<dyn std::error::Error>> {
    run(async move {
        let listener = tokio::net::TcpListener::bind(bind).await?;
        serve(listener, static_dir, initialize, stop_signal()).await
    })
}

/// Serves on a port that the caller has bound, until `stop` is used.
pub fn serve_until_stopped(
    listener: std::net::TcpListener,
    static_dir: Option<std::path::PathBuf>,
    initialize: impl FnOnce(
        std::net::SocketAddr,
    ) -> Result<std::sync::Arc<AppState>, Box<dyn std::error::Error>>
    + Send
    + 'static,
    stop: StopHandle,
) -> Result<(), Box<dyn std::error::Error>> {
    listener.set_nonblocking(true)?;
    run(async move {
        let listener = tokio::net::TcpListener::from_std(listener)?;
        serve(listener, static_dir, initialize, async move {
            stop.0.notified().await;
            Ok(())
        })
        .await
    })
}

async fn stop_signal() -> std::io::Result<()> {
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        tokio::select! {
            result = tokio::signal::ctrl_c() => result,
            _ = term.recv() => Ok(()),
        }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await
}

/// `stop` is first polled when the application is ready, so a signal during start-up still
/// ends the process at once.
async fn serve(
    listener: tokio::net::TcpListener,
    static_dir: Option<std::path::PathBuf>,
    initialize: impl FnOnce(
        std::net::SocketAddr,
    ) -> Result<std::sync::Arc<AppState>, Box<dyn std::error::Error>>
    + Send
    + 'static,
    stop: impl Future<Output = std::io::Result<()>>,
) -> Result<(), Box<dyn std::error::Error>> {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    // Off the async threads, because upgrading a large catalog takes minutes.
    let addr = listener.local_addr()?;
    let starting =
        tokio::task::spawn_blocking(move || initialize(addr).map_err(|err| err.to_string()));
    let state = tokio::select! {
        state = starting => state??,
        () = startup::answer_while_starting(&listener) => unreachable!("it never ends"),
    };
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        address = %listener.local_addr()?,
        "BinDiggity listening"
    );
    api::remove_stored_thumbnails(&state);
    group_removal::resume(&state);
    category_api::resume(&state);
    let router = build_router_with_static_ui(state.clone(), static_dir);
    let stopping = Arc::new(AtomicBool::new(false));
    let runner = state.jobs_runner.spawn_until(stopping.clone());
    let background = tokio::spawn({
        let (state, stopping) = (state.clone(), stopping.clone());
        async move {
            tokio::join!(
                keep_running("scheduler", &stopping, || {
                    scheduler::Scheduler::new(state.clone()).run(stopping.clone())
                }),
                keep_running("prefetch", &stopping, || {
                    let (state, stopping) = (state.clone(), stopping.clone());
                    async move { state.media_coordinator.run_prefetch(&stopping).await }
                }),
                keep_running("content checks", &stopping, || {
                    content_api::run(state.clone(), stopping.clone())
                }),
            );
        }
    });
    let automation = automation::spawn(state.clone(), stopping.clone());
    let full_backups = backups_api::spawn(state.clone(), stopping.clone());
    let retention = retention::spawn(state.clone(), stopping.clone());
    let rejoin = rejoin::spawn(state.clone(), stopping.clone());
    let grouping = grouping::spawn(state.clone(), stopping.clone());
    let file_index = file_index::spawn(state.clone(), stopping.clone());
    let list_jobs = tokio::spawn(list_jobs_api::report(state.clone(), stopping.clone()));
    let (shutdown, signal) = tokio::sync::oneshot::channel::<()>();
    let server = axum::serve(listener, router)
        .with_graceful_shutdown(async {
            let _ = signal.await;
        })
        .into_future();
    tokio::pin!(server);
    let result = tokio::select! {
        result = &mut server => result,
        signal_result = stop => {
            let _ = shutdown.send(());
            // Bound the drain for long-lived SSE clients.
            tokio::time::timeout(std::time::Duration::from_secs(5), &mut server).await.unwrap_or(Ok(())).and(signal_result)
        }
    };
    stopping.store(true, Ordering::Release);
    state.jobs_runner.close();
    state.backups.stop();
    state.compact.stop();
    state.works.stop_all();
    // Hand running jobs back to the queue and cancel them, so the
    // process exits promptly and the interruption does not spend an attempt.
    let runner_state = state.clone();
    let requeued =
        tokio::task::spawn_blocking(move || runner_state.jobs_runner.requeue_for_shutdown());
    match tokio::time::timeout(std::time::Duration::from_secs(8), requeued).await {
        Ok(Ok(Ok(()))) => {}
        Ok(Ok(Err(err))) => {
            tracing::warn!(error = %err, "unable to re-queue running jobs at shutdown");
        }
        // The next start queues the jobs that were left running.
        _ => tracing::warn!("running jobs were not re-queued within 8 s; exiting anyway"),
    }
    state.jobs_runner.notify();
    state.media_coordinator.clear_prefetch();
    match tokio::time::timeout(std::time::Duration::from_secs(8), runner).await {
        Ok(joined) => joined?,
        Err(_) => tracing::warn!("job runner did not stop within 8 s; exiting anyway"),
    }
    if tokio::time::timeout(std::time::Duration::from_secs(2), background)
        .await
        .is_err()
    {
        tracing::warn!("scheduler did not stop within 2 s; exiting anyway");
    }
    let daily_work = async {
        tokio::join!(
            automation, retention, rejoin, grouping, file_index, list_jobs
        )
    };
    if tokio::time::timeout(std::time::Duration::from_secs(5), daily_work)
        .await
        .is_err()
    {
        tracing::warn!("background automation did not stop within 5 s; exiting anyway");
    }
    if tokio::time::timeout(std::time::Duration::from_secs(5), full_backups)
        .await
        .is_err()
    {
        tracing::warn!("the full backup did not stop within 5 s; exiting anyway");
    }
    if !state
        .compact
        .has_ended(std::time::Duration::from_secs(5))
        .await
    {
        tracing::warn!("compacting did not stop within 5 s; the next start finishes or undoes it");
    }
    if !(state.works)
        .have_ended(std::time::Duration::from_secs(3))
        .await
    {
        tracing::warn!("background work did not stop within 3 s; exiting anyway");
    }
    if let Err(err) = state.accounts().save() {
        tracing::warn!(error = %err, "unable to save provider usage at shutdown");
    }
    tracing::info!("shutdown complete");
    Ok(result?)
}

#[cfg(test)]
mod dual_root_tests {
    use super::*;

    #[test]
    fn unset_or_empty_cold_root_selects_the_default() {
        let hot = std::env::temp_dir().join(format!("bindiggity_hot_{}", uuid::Uuid::new_v4()));
        let default = DualRootConfig::default_for(&hot);
        assert_eq!(resolve_dual_roots(&hot, None).unwrap(), default);
        assert_eq!(resolve_dual_roots(&hot, Some("".into())).unwrap(), default);
        assert!(default.cold_is_default && default.cold_root == hot.join("cold"));
        assert!(resolve_dual_roots(&hot, Some(hot.clone().into_os_string())).is_err());
    }
}

#[cfg(test)]
mod background_tests {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };

    #[tokio::test(start_paused = true)]
    async fn background_work_that_panics_starts_again() {
        let (runs, stopping) = (Arc::new(AtomicUsize::new(0)), AtomicBool::new(false));
        super::keep_running("test", &stopping, || {
            let run = runs.fetch_add(1, Ordering::Relaxed);
            async move { assert!(run == 2, "ends well the third time only") }
        })
        .await;
        assert_eq!(runs.load(Ordering::Relaxed), 3);
    }
}
