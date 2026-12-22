use bindiggity_engine::{catalog::SqliteCatalog, storage::PrivateRootManager};
use bindiggity_server::{AppState, AuthManager, DeploymentMode, EventBus, MediaRegistry};
use std::{
    env,
    error::Error,
    fs,
    io::{Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

type AppResult<T> = Result<T, Box<dyn Error>>;

fn env_var(primary: &str, legacy: &str) -> Result<String, env::VarError> {
    match env::var(primary) {
        Err(env::VarError::NotPresent) => env::var(legacy),
        value => value,
    }
}

fn env_var_os(primary: &str, legacy: &str) -> Option<std::ffi::OsString> {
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

fn loopback_mode(addr: SocketAddr, root: &Path) -> AppResult<DeploymentMode> {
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

fn public_port() -> AppResult<Option<u16>> {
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

fn open_data_root() -> AppResult<PrivateRootManager> {
    if let Some(path) = env_var_os("BINDIGGITY_DATA_ROOT", "SCHMOOZE_DATA_ROOT") {
        return Ok(PrivateRootManager::open(Path::new(&path))?);
    }
    #[cfg(windows)]
    if let Some(root) = bindiggity_desktop::bootstrap::open_configured_root(
        env::args_os().skip(1).any(|arg| arg == "--pick-root"),
    )? {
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

/// A misspelt value must not silently read as `false` and lock the operator out
/// with an unexplained 403, so anything unrecognised is a startup error.
fn hostname_is_dedicated() -> AppResult<bool> {
    match env_var(
        "BINDIGGITY_HOSTNAME_IS_DEDICATED",
        "SCHMOOZE_HOSTNAME_IS_DEDICATED",
    ) {
        Err(env::VarError::NotPresent) => Ok(false),
        Ok(value) => match value.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" => Ok(true),
            "" | "0" | "false" | "no" => Ok(false),
            _ => Err("BINDIGGITY_HOSTNAME_IS_DEDICATED must be true or false".into()),
        },
        Err(_) => Err("BINDIGGITY_HOSTNAME_IS_DEDICATED must be true or false".into()),
    }
}

/// `--restore-tier-b <snapshot> [--blake3 <digest>]`: replaces the catalog while
/// the application is stopped. The engine lock refuses this if it is running.
fn restore_tier_b() -> AppResult<()> {
    let value = |flag: &str| {
        let mut args = env::args_os().skip(1);
        args.find(|arg| arg == flag).and_then(|_| args.next())
    };
    let snapshot = value("--restore-tier-b")
        .ok_or("usage: bindiggity-app --restore-tier-b <snapshot.sqlite> [--blake3 <digest>]")?;
    let digest = match value("--blake3") {
        Some(digest) => Some(
            digest
                .into_string()
                .map_err(|_| "--blake3 must be a hexadecimal digest")?,
        ),
        None if env::args_os().any(|arg| arg == "--blake3") => {
            return Err("--blake3 needs a digest".into());
        }
        None => None,
    };
    let root = open_data_root()?;
    let done = bindiggity_engine::storage::lifecycle::restore_tier_b_backup(
        &root,
        Path::new(&snapshot),
        digest.as_deref(),
    )?;
    println!(
        "Restored catalog revision {} ({} bytes, BLAKE3 {}).",
        done.catalog_revision, done.byte_size, done.blake3_hex
    );
    if let Some(previous) = done.previous_catalog {
        println!("The replaced catalog was kept in {previous} under the data root.");
    }
    Ok(())
}

fn initialize(addr: SocketAddr) -> AppResult<Arc<AppState>> {
    let root = Arc::new(open_data_root()?);
    #[cfg(not(windows))]
    if let Some(path) = env::var_os("BINDIGGITY_VAULT_KEY_FILE").filter(|p| !p.is_empty()) {
        bindiggity_engine::storage::use_vault_key_file(&root, Path::new(&path))?;
    }
    // Fail startup on an unsafe explicit cold root before anything can be placed there.
    let _storage_roots =
        bindiggity_server::resolve_dual_roots(root.path(), env::var_os("BINDIGGITY_COLD_ROOT"))?;
    let mode = match env_var("BINDIGGITY_MODE", "SCHMOOZE_MODE").as_deref() {
        Ok("loopback") | Err(env::VarError::NotPresent) => loopback_mode(addr, root.path())?,
        Ok("docker") => DeploymentMode::DockerRemote {
            dedicated_hostname: env_var(
                "BINDIGGITY_DEDICATED_HOSTNAME",
                "SCHMOOZE_DEDICATED_HOSTNAME",
            )
            .ok(),
            hostname_is_dedicated: hostname_is_dedicated()?,
            expected_port: public_port()?,
            admin_password_hash: admin_hash()?,
        },
        _ => return Err("BINDIGGITY_MODE must be loopback or docker".into()),
    };
    let catalog_dir = root.path().join("catalog");
    #[cfg(target_os = "linux")]
    let _verified = bindiggity_desktop::container_fs::verify_catalog_directory(&catalog_dir)?;
    let catalog = Arc::new(SqliteCatalog::open(&catalog_dir)?);
    let scratch = root.path().join("scratch");
    let state = AppState::new(
        catalog,
        AuthManager::new(mode),
        EventBus::new(512),
        MediaRegistry::new(),
    )?;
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
    let worker = match env_var_os("BINDIGGITY_MEDIA_WORKER", "SCHMOOZE_MEDIA_WORKER") {
        Some(path) => Some(PathBuf::from(path)),
        None => {
            let exe = env::current_exe()?;
            ["bindiggity-media-worker", "schmooze-media-worker"]
                .iter()
                .map(|name| exe.with_file_name(format!("{name}{}", env::consts::EXE_SUFFIX)))
                .find(|path| path.is_file())
        }
    };
    if let Some(worker) = worker {
        attach_video_tools(&state, &worker, &scratch)?;
        state.attach_thumbnail_decoder(Arc::new(
            bindiggity_desktop::worker_broker::WorkerBroker::new(&worker)?,
        ));
    }
    Ok(state)
}

/// FFmpeg from `BINDIGGITY_FFMPEG`, or else next to the application, with `ffprobe` beside it.
/// Without it the browser still plays what it supports by itself.
fn attach_video_tools(state: &AppState, worker: &Path, scratch: &Path) -> AppResult<()> {
    let ffmpeg = match env::var_os("BINDIGGITY_FFMPEG").filter(|path| !path.is_empty()) {
        Some(path) => PathBuf::from(path),
        None => {
            let bundled =
                env::current_exe()?.with_file_name(format!("ffmpeg{}", env::consts::EXE_SUFFIX));
            if !bundled.is_file() {
                return Ok(());
            }
            bundled
        }
    };
    match bindiggity_desktop::video_tools::VideoTools::new(worker, &ffmpeg, scratch) {
        Ok(tools) => state
            .media_coordinator
            .attach_playback_engine(Arc::new(tools)),
        Err(err) => tracing::warn!(error = %err, "video conversion is not available"),
    }
    Ok(())
}

/// Reads a password from standard input and prints its Argon2id PHC hash, the
/// value expected in the `BINDIGGITY_ADMIN_PASSWORD_HASH_FILE` secret.
fn hash_password_from_stdin() -> AppResult<()> {
    let mut password = String::new();
    std::io::stdin().read_line(&mut password)?;
    let hash = bindiggity_server::hash_admin_password(password.trim_end_matches(['\r', '\n']))?;
    println!("{hash}");
    Ok(())
}

/// Structured logs to stderr. `BINDIGGITY_LOG` takes a level (`warn`, `info`,
/// `debug`) or a full `tracing` filter directive; the default is `info`.
fn init_logging() {
    use tracing_subscriber::EnvFilter;
    let filter = env::var("BINDIGGITY_LOG")
        .ok()
        .and_then(|value| EnvFilter::try_new(value).ok())
        .unwrap_or_else(|| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .try_init();
}

fn main() -> AppResult<()> {
    let has_flag = |flag: &str| env::args_os().skip(1).any(|arg| arg == flag);
    if has_flag("--version") {
        println!("bindiggity-app {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if has_flag("--hash-password") {
        return hash_password_from_stdin();
    }
    if has_flag("--restore-tier-b") {
        init_logging();
        return restore_tier_b();
    }
    let bind: SocketAddr = env_var("BINDIGGITY_BIND", "SCHMOOZE_BIND")
        .unwrap_or_else(|_| "127.0.0.1:8080".into())
        .parse()
        .map_err(|_| "BINDIGGITY_BIND must be an IP address and port, such as 127.0.0.1:8080")?;
    if has_flag("--healthcheck") {
        return healthcheck(bind);
    }
    init_logging();
    let static_dir = env_var_os("BINDIGGITY_STATIC_DIR", "SCHMOOZE_STATIC_DIR").map(PathBuf::from);
    if let Some(dir) = &static_dir
        && !dir.is_dir()
    {
        return Err("BINDIGGITY_STATIC_DIR must be an existing directory".into());
    }
    bindiggity_server::serve_application(bind, static_dir, initialize)
}

fn healthcheck(bind: SocketAddr) -> AppResult<()> {
    let target_ip = if bind.is_ipv6() {
        IpAddr::V6(Ipv6Addr::LOCALHOST)
    } else {
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    };
    let target = SocketAddr::new(target_ip, bind.port());
    let authority = match env_var("BINDIGGITY_MODE", "SCHMOOZE_MODE").as_deref() {
        Ok("loopback") | Err(env::VarError::NotPresent) => if bind.ip().is_unspecified() {
            target
        } else {
            bind
        }
        .to_string(),
        Ok("docker") => {
            let host = bindiggity_server::auth::validate_dedicated_hostname(
                env_var(
                    "BINDIGGITY_DEDICATED_HOSTNAME",
                    "SCHMOOZE_DEDICATED_HOSTNAME",
                )
                .ok()
                .as_deref(),
                hostname_is_dedicated()?,
            )?;
            match public_port()? {
                Some(port) if port != 443 => format!("{host}:{port}"),
                _ => host,
            }
        }
        _ => return Err("BINDIGGITY_MODE must be loopback or docker".into()),
    };
    let timeout = Duration::from_secs(2);
    let mut stream = TcpStream::connect_timeout(&target, timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    write!(
        stream,
        "GET /api/v1/health HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n\r\n"
    )?;
    let mut prefix = [0; 13];
    stream.read_exact(&mut prefix)?;
    match &prefix {
        b"HTTP/1.1 200 " | b"HTTP/1.0 200 " => Ok(()),
        _ => Err("application health check failed".into()),
    }
}
