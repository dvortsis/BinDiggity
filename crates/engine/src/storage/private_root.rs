use super::directory::{Directory, OpenMode, allow_existing};
use super::persist;
use super::random_uuid;
use schmooze_contracts::ContractError;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const DIRECTORIES: [&str; 10] = [
    "config",
    "credentials",
    "catalog",
    "cache",
    "staging",
    "downloads",
    "runtime",
    "scratch",
    "logs",
    "backups",
];
const MARKER: &str = ".schmoozenet-root.json";

pub struct PrivateRootManager {
    path: PathBuf,
    uuid: String,
    pub(super) intents: std::sync::Mutex<()>,
    pub(super) directory: Arc<Directory>,
    _lock: File,
    pub(super) runtime: Arc<Directory>,
    pub(super) credentials: std::sync::Mutex<()>,
}

impl PrivateRootManager {
    /// The selected root's parent must already exist.
    pub fn open(path: &Path) -> Result<Self, ContractError> {
        let path = std::path::absolute(path).map_err(persist)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            allow_existing(std::fs::DirBuilder::new().mode(0o700).create(&path))?;
        }
        #[cfg(windows)]
        allow_existing(super::windows_acl::create(&path))?;
        let directory = Arc::new(Directory::open(&path)?);
        verify_private(&directory.file)?;
        let runtime = directory.child("runtime", true)?;
        verify_private(&runtime.file)?;
        let lock = runtime
            .leaf("engine.lock", OpenMode::Lock)?
            .ok_or_else(|| persist("missing lock file"))?;
        verify_private_file(&lock)?;
        // std uses nonblocking flock on Unix and exclusive LockFileEx on Windows.
        lock.try_lock().map_err(|e| {
            ContractError::PrivateRootInvalid(format!("exclusive engine lock: {e}"))
        })?;
        for name in DIRECTORIES {
            let child = directory.child(name, true)?;
            verify_private(&child.file)?;
        }
        // Recover from any crash between linking `.schmoozenet-root.json` and unlinking `.root-*.tmp`
        // so stale temp links never trip `nlink() == 1` on Unix.
        for entry in std::fs::read_dir(&path).map_err(persist)? {
            let entry = entry.map_err(persist)?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if name.starts_with(".root-")
                && name.ends_with(".tmp")
                && entry.file_type().map_err(persist)?.is_file()
            {
                directory.remove(name)?;
            }
        }
        let uuid = match directory.leaf(MARKER, OpenMode::Read)? {
            Some(marker) => {
                verify_private_file(&marker)?;
                let mut data = Vec::new();
                marker.take(4097).read_to_end(&mut data).map_err(persist)?;
                if data.len() > 4096 {
                    return Err(invalid_marker());
                }
                let json: serde_json::Value =
                    serde_json::from_slice(&data).map_err(|_| invalid_marker())?;
                if json["format_version"].as_u64() != Some(1) {
                    return Err(invalid_marker());
                }
                let id = json["root_uuid"].as_str().ok_or_else(invalid_marker)?;
                if id.len() != 36
                    || !id.bytes().enumerate().all(|(i, b)| {
                        if matches!(i, 8 | 13 | 18 | 23) {
                            b == b'-'
                        } else {
                            b.is_ascii_hexdigit()
                        }
                    })
                {
                    return Err(invalid_marker());
                }
                id.to_owned()
            }
            None => {
                let id = random_uuid()?;
                let temporary = format!(".root-{id}.tmp");
                let mut marker = directory
                    .leaf(&temporary, OpenMode::New)?
                    .ok_or_else(invalid_marker)?;
                write!(marker, "{{\"root_uuid\":\"{id}\",\"format_version\":1}}")
                    .map_err(persist)?;
                marker.sync_all().map_err(persist)?;
                drop(marker);
                super::link(&directory, &temporary, &directory, MARKER)?;
                directory.sync()?;
                directory.remove(&temporary)?;
                id
            }
        };
        Ok(Self {
            path,
            uuid,
            directory,
            _lock: lock,
            runtime,
            credentials: Default::default(),
            intents: Default::default(),
        })
    }

    pub fn root_uuid(&self) -> &str {
        &self.uuid
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
}

fn invalid_marker() -> ContractError {
    ContractError::PrivateRootInvalid(
        "invalid private root marker or unsupported format version".into(),
    )
}

pub(super) fn verify_private(file: &File) -> Result<(), ContractError> {
    #[cfg(windows)]
    {
        super::windows_acl::verify(file)
            .map_err(|e| ContractError::PrivateRootInvalid(e.to_string()))
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = file.metadata().map_err(persist)?;
        if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o7777 != 0o700 {
            return Err(ContractError::PrivateRootInvalid(
                "expected owner-only 0700 directory".into(),
            ));
        }
        Ok(())
    }
}

pub(super) fn verify_private_file(file: &File) -> Result<(), ContractError> {
    #[cfg(windows)]
    {
        super::windows_acl::verify(file)
            .map_err(|e| ContractError::PrivateRootInvalid(e.to_string()))
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = file.metadata().map_err(persist)?;
        if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 || meta.nlink() != 1
        {
            return Err(ContractError::PrivateRootInvalid(
                "expected a private regular file with one link".into(),
            ));
        }
        Ok(())
    }
}
