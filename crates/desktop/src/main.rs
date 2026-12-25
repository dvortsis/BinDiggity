use bindiggity_desktop::{
    app::{
        AppResult, deployment_mode, env_var, hostname_is_dedicated, initialize, open_data_root,
        public_port, static_dir,
    },
    logging, self_check,
};
use std::{
    env,
    io::{Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream},
    path::Path,
    time::Duration,
};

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
    let root = open_data_root(has_flag("--pick-root"))?;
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

/// Reads a password from standard input and prints its Argon2id PHC hash, the
/// value expected in the `BINDIGGITY_ADMIN_PASSWORD_HASH_FILE` secret.
fn hash_password_from_stdin() -> AppResult<()> {
    let mut password = String::new();
    std::io::stdin().read_line(&mut password)?;
    let hash = bindiggity_server::hash_admin_password(password.trim_end_matches(['\r', '\n']))?;
    println!("{hash}");
    Ok(())
}

fn has_flag(flag: &str) -> bool {
    env::args_os().skip(1).any(|arg| arg == flag)
}

fn main() -> AppResult<()> {
    if has_flag("--version") {
        println!("bindiggity-app {}", bindiggity_desktop::app::version());
        return Ok(());
    }
    if has_flag("--hash-password") {
        return hash_password_from_stdin();
    }
    if has_flag("--restore-tier-b") {
        logging::to_stderr();
        return restore_tier_b();
    }
    if has_flag("--self-check") {
        logging::to_stderr();
        return self_check::run(&mut std::io::stdout());
    }
    let bind: SocketAddr = env_var("BINDIGGITY_BIND", "SCHMOOZE_BIND")
        .unwrap_or_else(|_| "127.0.0.1:8080".into())
        .parse()
        .map_err(|_| "BINDIGGITY_BIND must be an IP address and port, such as 127.0.0.1:8080")?;
    if has_flag("--healthcheck") {
        return healthcheck(bind);
    }
    logging::to_stderr();
    bindiggity_server::serve_application(bind, static_dir()?, |addr| {
        let root = open_data_root(has_flag("--pick-root"))?;
        // Nothing can be saved any more, so there is nothing to end in order.
        #[cfg(windows)]
        bindiggity_desktop::app::watch_drive(&root, |text| {
            eprintln!("Error: {text}");
            std::process::exit(1);
        })?;
        let mode = deployment_mode(addr, root.path())?;
        initialize(root, mode)
    })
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
