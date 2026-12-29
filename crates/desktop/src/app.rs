//! Start-up shared by the console application, the self-check and the app window.
use bindiggity_engine::{catalog::SqliteCatalog, storage::PrivateRootManager};
use bindiggity_server::{
    AppState, AuthManager, DeploymentMode, EventBus, MediaRegistry, about_api::Build,
};
use std::{
    env,
    error::Error,
    fs,
    io::Write,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::Instant,
};

pub type AppResult<T> = Result<T, Box<dyn Error>>;

/// The commit that this program was built from, if the build script knew it.
pub fn build() -> Option<Build> {
    Build::parse(env!("BINDIGGITY_BUILD"))
}

/// The version, and the commit when it is known: `0.1.0 (77ffd84, 2026-12-25)`.
pub fn version() -> String {
    let version = env!("CARGO_PKG_VERSION");
    build().map_or_else(
        || version.into(),
        |build| format!("{version} ({})", build.summary()),
    )
}

pub fn env_var(primary: &str, legacy: &str) -> Result<String, env::VarError> {
    match env::var(primary) {
        Err(env::VarError::NotPresent) => env::var(legacy),
        value => value,
    }
}

pub fn env_var_os(primary: &str, legacy: &str) -> Option<std::ffi::OsString> {
    env::var_os(primary).or_else(|| env::var_os(legacy))
}

fn admin_hash() -> AppResult<String> {
    let hash = if let Some(path) = env_var_os(
        "BINDIGGITY_ADMIN_PASSWORD_HASH_FILE",
        "SCHMOOZE_ADMIN_PASSWORD_HASH_FILE",
    ) {
        fs::read_to_string(path)?
            .trim_end_matches(['\r', '\n'])
            .to_owned()
    } else if let Some(path) = env_var_os(
        "BINDIGGITY_ADMIN_PASSWORD_FILE",
        "SCHMOOZE_ADMIN_PASSWORD_FILE",
    ) {
        let password = fs::read_to_string(path)?;
        return Ok(bindiggity_server::hash_admin_password(
            password.trim_end_matches(['\r', '\n']),
        )?);
    } else {
        env_var(
            "BINDIGGITY_ADMIN_PASSWORD_HASH",
            "SCHMOOZE_ADMIN_PASSWORD_HASH",
        )
        .map_err(|_| "Docker mode requires a password hash file, password file or password hash")?
    };
    bindiggity_server::validate_admin_hash(&hash)?;
    Ok(hash)
}

fn write_bootstrap_file(runtime: &Path, name: &str, value: &str) -> AppResult<()> {
    let temporary = runtime.join(format!("bootstrap-{}.tmp", uuid::Uuid::new_v4()));
    let mut options = fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary)?;
    let result = (|| {
        file.write_all(value.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, runtime.join(name))
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    Ok(result?)
}

/// Sign-in with a one-time code, which is left in the private `runtime` folder.
pub fn loopback_mode(addr: SocketAddr, root: &Path) -> AppResult<DeploymentMode> {
    if !addr.ip().is_loopback() {
        return Err("loopback mode requires a loopback bind address".into());
    }
    let nonce = bindiggity_server::random_256bit_hex();
    let origin = format!("http://{addr}");
    let runtime = root.join("runtime");
    write_bootstrap_file(&runtime, "bootstrap.nonce", &nonce)?;
    write_bootstrap_file(&runtime, "bootstrap.url", &origin)?;
    Ok(DeploymentMode::WindowsLoopback {
        expected_host: addr.to_string(),
        expected_origin: origin,
        bootstrap_nonce: nonce,
    })
}

pub fn public_port() -> AppResult<Option<u16>> {
    match env_var("BINDIGGITY_PUBLIC_PORT", "SCHMOOZE_PUBLIC_PORT") {
        Err(env::VarError::NotPresent) => Ok(None),
        // Unraid and Compose pass an unfilled variable as an empty string.
        Ok(value) if value.is_empty() => Ok(None),
        Ok(value) if value.bytes().all(|b| b.is_ascii_digit()) => value
            .parse::<u16>()
            .ok()
            .filter(|&port| port != 0)
            .map(Some)
            .ok_or_else(|| "BINDIGGITY_PUBLIC_PORT must be in 1..=65535".into()),
        _ => Err("BINDIGGITY_PUBLIC_PORT must be in 1..=65535".into()),
    }
}

/// The data folder from the environment, or the one chosen before. `pick` asks for a new one.
pub fn open_data_root(
    #[cfg_attr(not(windows), expect(unused))] pick: bool,
) -> AppResult<PrivateRootManager> {
    if let Some(path) = env_var_os("BINDIGGITY_DATA_ROOT", "SCHMOOZE_DATA_ROOT") {
        return open_root_from_environment(Path::new(&path));
    }
    #[cfg(windows)]
    if let Some(root) = crate::bootstrap::open_configured_root(pick)? {
        return Ok(root);
    }
    let primary = Path::new("./bindiggity-data");
    let legacy = Path::new("./schmoozenet-data");
    let path = if !primary.try_exists()? && legacy.try_exists()? {
        legacy
    } else {
        primary
    };
    Ok(PrivateRootManager::open(path)?)
}

#[cfg(not(windows))]
fn open_root_from_environment(path: &Path) -> AppResult<PrivateRootManager> {
    Ok(PrivateRootManager::open(path)?)
}

/// Nobody can be asked here, so agreeing to a drive without permissions is a setting.
#[cfg(windows)]
fn open_root_from_environment(path: &Path) -> AppResult<PrivateRootManager> {
    const AGREED: &str = "BINDIGGITY_ALLOW_DRIVE_WITHOUT_PERMISSIONS";
    if flag(AGREED, env::var(AGREED))? {
        return Ok(PrivateRootManager::open_without_permissions(path)?);
    }
    PrivateRootManager::open(path).map_err(|err| {
        match bindiggity_engine::storage::Volume::of(path) {
            Ok(volume) if volume.is_usable_without_permissions() => {
                format!("{err}. Set {AGREED}=true to use it anyway").into()
            }
            _ => err.into(),
        }
    })
}

/// Calls `gone` once if the drive of the data folder is dismounted or unplugged. Every later
/// read and write would fail, also after the drive is back.
#[cfg(windows)]
pub fn watch_drive(
    root: &PrivateRootManager,
    gone: impl FnOnce(String) + Send + 'static,
) -> AppResult<Arc<bindiggity_engine::storage::DriveWatch>> {
    use std::time::Duration;
    let watch = Arc::new(root.drive_watch()?);
    let text = format!(
        "The drive with the data folder {} is gone. Mount or connect it again, then start \
         BinDiggity.",
        root.path()
            .display()
            .to_string()
            .trim_start_matches(r"\\?\")
    );
    thread::spawn({
        let watch = watch.clone();
        move || {
            // One failure can be a passing error, so it takes three in a row.
            let mut failures = 0;
            while failures < 3 {
                thread::sleep(Duration::from_secs(2));
                failures = if watch.is_gone() { failures + 1 } else { 0 };
            }
            gone(text);
        }
    });
    Ok(watch)
}

/// A misspelt value must not silently read as `false` and lock the operator out
/// with an unexplained 403, so anything unrecognised is a startup error.
pub fn hostname_is_dedicated() -> AppResult<bool> {
    flag(
        "BINDIGGITY_HOSTNAME_IS_DEDICATED",
        env_var(
            "BINDIGGITY_HOSTNAME_IS_DEDICATED",
            "SCHMOOZE_HOSTNAME_IS_DEDICATED",
        ),
    )
}

fn flag(name: &str, value: Result<String, env::VarError>) -> AppResult<bool> {
    let value = match value {
        Err(env::VarError::NotPresent) => return Ok(false),
        value => value.unwrap_or_else(|_| "?".into()),
    };
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" => Ok(true),
        "" | "0" | "false" | "no" => Ok(false),
        _ => Err(format!("{name} must be true or false").into()),
    }
}

/// How visitors sign in, from `BINDIGGITY_MODE`.
pub fn deployment_mode(addr: SocketAddr, root: &Path) -> AppResult<DeploymentMode> {
    match env_var("BINDIGGITY_MODE", "SCHMOOZE_MODE").as_deref() {
        Ok("loopback") | Err(env::VarError::NotPresent) => loopback_mode(addr, root),
        Ok("docker") => Ok(DeploymentMode::DockerRemote {
            dedicated_hostname: env_var(
                "BINDIGGITY_DEDICATED_HOSTNAME",
                "SCHMOOZE_DEDICATED_HOSTNAME",
            )
            .ok(),
            hostname_is_dedicated: hostname_is_dedicated()?,
            expected_port: public_port()?,
            admin_password_hash: admin_hash()?,
        }),
        _ => Err("BINDIGGITY_MODE must be loopback or docker".into()),
    }
}

/// The interface from `BINDIGGITY_STATIC_DIR`, or else the `ui` folder next to the application.
pub fn static_dir() -> AppResult<Option<PathBuf>> {
    if let Some(dir) = env_var_os("BINDIGGITY_STATIC_DIR", "SCHMOOZE_STATIC_DIR") {
        let dir = PathBuf::from(dir);
        if !dir.is_dir() {
            return Err("BINDIGGITY_STATIC_DIR must be an existing directory".into());
        }
        return Ok(Some(dir));
    }
    let bundled = env::current_exe()?.with_file_name("ui");
    Ok(bundled.join("index.html").is_file().then_some(bundled))
}

/// The media worker from `BINDIGGITY_MEDIA_WORKER`, or else next to the application.
pub fn media_worker() -> AppResult<Option<PathBuf>> {
    if let Some(path) = env_var_os("BINDIGGITY_MEDIA_WORKER", "SCHMOOZE_MEDIA_WORKER") {
        return Ok(Some(PathBuf::from(path)));
    }
    let exe = env::current_exe()?;
    Ok(["bindiggity-media-worker", "schmooze-media-worker"]
        .iter()
        .map(|name| exe.with_file_name(format!("{name}{}", env::consts::EXE_SUFFIX)))
        .find(|path| path.is_file()))
}

/// FFmpeg from `BINDIGGITY_FFMPEG`, or else next to the application, with `ffprobe` beside it.
/// Without it the browser still plays what it supports by itself.
pub fn ffmpeg() -> AppResult<Option<PathBuf>> {
    if let Some(path) = env::var_os("BINDIGGITY_FFMPEG").filter(|path| !path.is_empty()) {
        return Ok(Some(PathBuf::from(path)));
    }
    let bundled = env::current_exe()?.with_file_name(format!("ffmpeg{}", env::consts::EXE_SUFFIX));
    Ok(bundled.is_file().then_some(bundled))
}

/// Opens the catalog and everything that serves it. Upgrading a large catalog takes minutes.
pub fn initialize(root: PrivateRootManager, mode: DeploymentMode) -> AppResult<Arc<AppState>> {
    initialize_host(root, mode, false)
}
pub(crate) fn initialize_host(
    root: PrivateRootManager,
    mode: DeploymentMode,
    _desktop: bool,
) -> AppResult<Arc<AppState>> {
    let started = Instant::now();
    let scratch = root.path().join("scratch");
    let worker = media_worker()?;
    let ffmpeg = if worker.is_some() { ffmpeg()? } else { None };
    // Starting FFmpeg is slow while a virus scanner sees it for the first time, so it is tried
    // while the catalog opens.
    let video_tools = worker.clone().zip(ffmpeg).map(|(worker, ffmpeg)| {
        thread::spawn(move || crate::video_tools::VideoTools::new(&worker, &ffmpeg, &scratch))
    });
    let mut root = Arc::new(root);
    #[cfg(not(windows))]
    if let Some(path) = env::var_os("BINDIGGITY_VAULT_KEY_FILE").filter(|p| !p.is_empty()) {
        bindiggity_engine::storage::use_vault_key_file(&root, Path::new(&path))?;
    }
    // Fail startup on an unsafe explicit cold root before anything can be placed there.
    let _storage_roots =
        bindiggity_server::resolve_dual_roots(root.path(), env::var_os("BINDIGGITY_COLD_ROOT"))?;
    let catalog_dir = root.path().join("catalog");
    #[cfg(target_os = "linux")]
    let _verified = crate::container_fs::verify_catalog_directory(&catalog_dir)?;
    let catalog = Arc::new(SqliteCatalog::open(&catalog_dir)?);
    #[cfg(windows)]
    if _desktop {
        crate::bootstrap::consume_storage(&root, &catalog)?;
    }
    root.apply_locations(&catalog)?;
    let catalog_ms = started.elapsed().as_millis();
    // In this mode only this computer can reach the application, so it is also the one to open
    // files on.
    #[cfg(windows)]
    let own_computer = matches!(mode, DeploymentMode::WindowsLoopback { .. });
    let state = AppState::new(
        catalog,
        AuthManager::new(mode),
        EventBus::new(512),
        MediaRegistry::new(),
    )?;
    if let Some(build) = build() {
        state.attach_build(build);
    }
    state.attach_storage_and_pools(root, vec![])?;
    state.configure_provider_runtime(
        env_var_os("BINDIGGITY_CA_CERT_FILE", "SCHMOOZE_CA_CERT_FILE").map(PathBuf::from),
        env_var_os(
            "BINDIGGITY_PROVIDER_CREDENTIALS_FILE",
            "SCHMOOZE_PROVIDER_CREDENTIALS_FILE",
        )
        .map(PathBuf::from),
    );
    state.reload_provider_pools()?;
    #[cfg(windows)]
    if own_computer {
        state.attach_file_opener(Arc::new(crate::file_opener::WindowsShell));
    }
    let state_ms = started.elapsed().as_millis();
    if let Some(check) = video_tools {
        match check
            .join()
            .map_err(|_| "the check of the video tools panicked")?
        {
            Ok(tools) => state
                .media_coordinator
                .attach_playback_engine(Arc::new(tools)),
            Err(err) => tracing::warn!(error = %err, "video conversion is not available"),
        }
    }
    if let Some(worker) = worker {
        state.attach_thumbnail_decoder(Arc::new(crate::worker_broker::WorkerBroker::new(&worker)?));
    }
    // Where the time went, counted from the beginning.
    tracing::info!(
        catalog_ms,
        state_ms,
        ready_ms = started.elapsed().as_millis(),
        "started"
    );
    Ok(state)
}
