use schmooze_engine::{catalog::SqliteCatalog, storage::PrivateRootManager};
use schmooze_server::{AppState, AuthManager, DeploymentMode, EventBus, MediaRegistry};
use std::{
    env,
    error::Error,
    fs,
    io::Write,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
};

type AppResult<T> = Result<T, Box<dyn Error>>;

fn admin_hash() -> AppResult<String> {
    if let Some(hash) = env::var_os("SCHMOOZE_ADMIN_PASSWORD_HASH") {
        let hash = hash
            .into_string()
            .map_err(|_| "invalid admin password hash encoding")?;
        schmooze_server::validate_admin_hash(&hash)?;
        return Ok(hash);
    }
    let password = if let Some(path) = env::var_os("SCHMOOZE_ADMIN_PASSWORD_FILE") {
        fs::read_to_string(path)?
            .trim_end_matches(['\r', '\n'])
            .to_owned()
    } else {
        env::var("SCHMOOZE_ADMIN_PASSWORD")
            .map_err(|_| "Docker mode requires an admin password hash, password file or password")?
    };
    Ok(schmooze_server::hash_admin_password(&password)?)
}

fn loopback_mode(addr: SocketAddr, root: &Path) -> AppResult<DeploymentMode> {
    if !addr.ip().is_loopback() {
        return Err("loopback mode requires a loopback bind address".into());
    }
    let nonce = schmooze_server::random_256bit_hex();
    let runtime = root.join("runtime");
    let temporary = runtime.join(format!("bootstrap-{}.tmp", uuid::Uuid::new_v4()));
    let mut options = fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary)?;
    file.write_all(nonce.as_bytes())?;
    drop(file);
    fs::rename(temporary, runtime.join("bootstrap.nonce"))?;
    Ok(DeploymentMode::WindowsLoopback {
        expected_host: addr.to_string(),
        expected_origin: format!("http://{addr}"),
        bootstrap_nonce: nonce,
    })
}

fn initialize(addr: SocketAddr) -> AppResult<Arc<AppState>> {
    let root = env::var_os("SCHMOOZE_DATA_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| "./schmoozenet-data".into());
    let root = Arc::new(PrivateRootManager::open(&root)?);
    let mode = match env::var("SCHMOOZE_MODE").as_deref() {
        Ok("loopback") | Err(env::VarError::NotPresent) => loopback_mode(addr, root.path())?,
        Ok("docker") => DeploymentMode::DockerRemote {
            dedicated_hostname: env::var("SCHMOOZE_DEDICATED_HOSTNAME").ok(),
            hostname_is_dedicated: matches!(
                env::var("SCHMOOZE_HOSTNAME_IS_DEDICATED").as_deref(),
                Ok("1" | "true")
            ),
            expected_port: Some(addr.port()),
            admin_password_hash: admin_hash()?,
        },
        _ => return Err("SCHMOOZE_MODE must be loopback or docker".into()),
    };
    let catalog_dir = root.path().join("catalog");
    #[cfg(target_os = "linux")]
    let _verified = schmooze_desktop::container_fs::verify_catalog_directory(&catalog_dir)?;
    let catalog = Arc::new(SqliteCatalog::open(&catalog_dir)?);
    let state = AppState::new(
        catalog,
        AuthManager::new(mode),
        EventBus::new(512),
        MediaRegistry::new(),
    )?;
    state.attach_storage_and_pools(root, vec![]);
    let worker = match env::var_os("SCHMOOZE_MEDIA_WORKER") {
        Some(path) => Some(PathBuf::from(path)),
        None => {
            let sibling = env::current_exe()?
                .with_file_name(format!("schmooze-media-worker{}", env::consts::EXE_SUFFIX));
            sibling.is_file().then_some(sibling)
        }
    };
    if let Some(worker) = worker {
        state.attach_thumbnail_decoder(Arc::new(
            schmooze_desktop::worker_broker::WorkerBroker::new(&worker)?,
        ));
    }
    Ok(state)
}

fn main() -> AppResult<()> {
    let bind = env::var("SCHMOOZE_BIND")
        .unwrap_or_else(|_| "127.0.0.1:8080".into())
        .parse()?;
    let static_dir = env::var_os("SCHMOOZE_STATIC_DIR").map(PathBuf::from);
    if let Some(dir) = &static_dir
        && !dir.is_dir()
    {
        return Err("SCHMOOZE_STATIC_DIR must be an existing directory".into());
    }
    schmooze_server::serve_application(bind, static_dir, initialize)
}
