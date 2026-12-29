use super::{
    OpenMode, PrivateRootManager, persist, private_root::verify_private_file, random_uuid,
};
use crate::{
    catalog::{ProviderEndpointRow, SqliteCatalog},
    nntp::{Endpoint, Pool, default_root_cert_store},
};
use bindiggity_contracts::{ContractError, ProviderEndpointId};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fmt,
    io::{Read, Write},
    num::NonZeroUsize,
    path::Path,
    sync::Arc,
};
use zeroize::Zeroizing;

const VAULT: &str = "provider_credentials.json";

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderCredentials {
    pub host: String,
    pub port: u16,
    pub tls_mode: String,
    pub username: String,
    pub password: String,
}

impl fmt::Debug for ProviderCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ProviderCredentials([REDACTED])")
    }
}

impl ProviderCredentials {
    fn valid(&self) -> bool {
        let host = self.host.trim();
        !host.is_empty()
            && host.len() <= 253
            && host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-:".contains(&b))
            && rustls_pki_types::ServerName::try_from(host).is_ok()
            && self.port > 0
            && matches!(self.tls_mode.as_str(), "implicit_tls" | "starttls")
            && !self.username.is_empty()
            && !self.password.is_empty()
            && !self.username.contains(['\r', '\n', '\0'])
            && !self.password.contains(['\r', '\n', '\0'])
    }

    pub fn matches_endpoint(&self, row: &ProviderEndpointRow) -> bool {
        self.host.trim().eq_ignore_ascii_case(row.host.trim())
            && self.port == row.port
            && self.tls_mode == row.tls_mode
    }
}

#[derive(Debug, Default)]
pub struct LoadedCredentials {
    pub entries: HashMap<ProviderEndpointId, ProviderCredentials>,
    pub name_entries: HashMap<String, ProviderCredentials>,
    pub credentials_locked: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CredentialFile {
    version: u32,
    entries: HashMap<ProviderEndpointId, ProviderCredentials>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    name_entries: HashMap<String, ProviderCredentials>,
}

impl Default for CredentialFile {
    fn default() -> Self {
        Self {
            version: 1,
            entries: HashMap::new(),
            name_entries: HashMap::new(),
        }
    }
}

fn locked() -> ContractError {
    persist("provider credentials locked")
}

fn parse(bytes: &[u8], external: bool) -> Result<CredentialFile, ContractError> {
    // Serde errors can quote the input. Only expose a fixed message.
    let file: CredentialFile = serde_json::from_slice(bytes).map_err(|_| locked())?;
    if file.version != 1
        || (!external && !file.name_entries.is_empty())
        || !file
            .entries
            .values()
            .chain(file.name_entries.values())
            .all(ProviderCredentials::valid)
    {
        return Err(locked());
    }
    Ok(file)
}

#[cfg(windows)]
fn dpapi(
    root: &PrivateRootManager,
    bytes: &[u8],
    encrypt: bool,
) -> Result<Zeroizing<Vec<u8>>, ContractError> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    };
    use zeroize::Zeroize;

    let mut uuid = uuid::Uuid::parse_str(root.root_uuid())
        .map_err(|_| locked())?
        .into_bytes();
    let entropy = CRYPT_INTEGER_BLOB {
        cbData: 16,
        pbData: uuid.as_mut_ptr(),
    };
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len().try_into().map_err(|_| locked())?,
        pbData: bytes.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // The input and entropy outlive the call. DPAPI allocates the output with LocalAlloc.
    let success = unsafe {
        if encrypt {
            CryptProtectData(
                &input,
                null(),
                &entropy,
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                &entropy,
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
    };
    if success == 0 {
        return Err(persist(format!(
            "DPAPI failed: {}",
            std::io::Error::last_os_error()
        )));
    }
    if output.pbData.is_null() {
        return Err(locked());
    }
    unsafe {
        let raw = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let result = Zeroizing::new(raw.to_vec());
        raw.zeroize();
        LocalFree(output.pbData.cast());
        Ok(result)
    }
}

/// Shortest accepted key file, in bytes, after trailing line endings are removed.
#[cfg(not(windows))]
const MIN_KEY_FILE_BYTES: usize = 32;
/// Versioned header of an encrypted vault: magic, 12-byte nonce, then
/// ciphertext and tag. The header and root UUID are authenticated.
#[cfg(not(windows))]
const SEALED_MAGIC: &[u8; 8] = b"BDVAULT1";

/// Key for the at-rest vault, bound to one private root.
#[cfg(not(windows))]
pub(super) struct VaultKey(aws_lc_rs::aead::LessSafeKey);

#[cfg(not(windows))]
impl VaultKey {
    fn derive(secret: &[u8], root_uuid: &str) -> Result<Self, ContractError> {
        let mut material = Zeroizing::new(secret.to_vec());
        material.extend_from_slice(root_uuid.as_bytes());
        let key = Zeroizing::new(blake3::derive_key(
            "BinDiggity 2026-12-22 provider credential vault v1",
            &material,
        ));
        aws_lc_rs::aead::UnboundKey::new(&aws_lc_rs::aead::CHACHA20_POLY1305, key.as_slice())
            .map(|key| Self(aws_lc_rs::aead::LessSafeKey::new(key)))
            .map_err(|_| locked())
    }

    fn aad(root_uuid: &str) -> Vec<u8> {
        [SEALED_MAGIC.as_slice(), root_uuid.as_bytes()].concat()
    }

    fn seal(&self, root_uuid: &str, plain: &[u8]) -> Result<Zeroizing<Vec<u8>>, ContractError> {
        use aws_lc_rs::rand::SecureRandom;
        let mut nonce = [0u8; 12];
        aws_lc_rs::rand::SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| locked())?;
        let mut body = Zeroizing::new(plain.to_vec());
        let tag = self
            .0
            .seal_in_place_separate_tag(
                aws_lc_rs::aead::Nonce::assume_unique_for_key(nonce),
                aws_lc_rs::aead::Aad::from(Self::aad(root_uuid)),
                body.as_mut_slice(),
            )
            .map_err(|_| locked())?;
        Ok(Zeroizing::new(
            [SEALED_MAGIC.as_slice(), &nonce, &body, tag.as_ref()].concat(),
        ))
    }

    fn unseal(&self, root_uuid: &str, sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>, ContractError> {
        let rest = sealed.strip_prefix(SEALED_MAGIC).ok_or_else(locked)?;
        let (nonce, body) = rest.split_at_checked(12).ok_or_else(locked)?;
        let nonce =
            aws_lc_rs::aead::Nonce::try_assume_unique_for_key(nonce).map_err(|_| locked())?;
        let mut body = Zeroizing::new(body.to_vec());
        let len = self
            .0
            .open_in_place(
                nonce,
                aws_lc_rs::aead::Aad::from(Self::aad(root_uuid)),
                body.as_mut_slice(),
            )
            .map_err(|_| locked())?
            .len();
        body.truncate(len);
        Ok(body)
    }
}

/// Encrypts the credential vault with a key file kept outside the private root
/// and re-writes an existing plaintext vault encrypted. Call once at startup.
///
/// Windows seals the vault with DPAPI instead and does not use a key file.
#[cfg(not(windows))]
pub fn use_vault_key_file(root: &PrivateRootManager, path: &Path) -> Result<(), ContractError> {
    let invalid = |why: &str| ContractError::InvalidQuery(format!("vault key file {why}"));
    let real = path
        .canonicalize()
        .map_err(|e| invalid(&format!("cannot be read: {}", e.kind())))?;
    // A key stored beside the vault would be copied with every backup of it.
    let data_root = root.path().canonicalize().map_err(persist)?;
    if real.starts_with(&data_root) {
        return Err(invalid("must be outside the data root"));
    }
    let bytes = Zeroizing::new(
        std::fs::read(&real).map_err(|e| invalid(&format!("cannot be read: {}", e.kind())))?,
    );
    let end = bytes
        .iter()
        .rposition(|b| !matches!(b, b'\r' | b'\n'))
        .map_or(0, |i| i + 1);
    if end < MIN_KEY_FILE_BYTES {
        return Err(invalid("must hold at least 32 bytes"));
    }
    let key = VaultKey::derive(&bytes[..end], root.root_uuid())?;
    root.vault_key
        .set(key)
        .map_err(|_| invalid("was already loaded"))?;

    let _guard = root.credentials.lock().map_err(|_| locked())?;
    let plaintext = raw_vault(root)?.is_some_and(|raw| !raw.starts_with(SEALED_MAGIC));
    // A damaged plaintext vault is left alone; it is reported as locked on load.
    if plaintext && let Ok(vault) = read_vault(root) {
        write_vault(root, &vault)?;
        tracing::info!("provider credential vault is now encrypted");
    }
    Ok(())
}

fn raw_vault(root: &PrivateRootManager) -> Result<Option<Zeroizing<Vec<u8>>>, ContractError> {
    let Some(mut file) = root.runtime.leaf(VAULT, OpenMode::Read)? else {
        return Ok(None);
    };
    verify_private_file(&root.runtime, &file)?;
    let mut bytes = Zeroizing::new(Vec::new());
    file.read_to_end(&mut bytes).map_err(persist)?;
    Ok(Some(bytes))
}

fn read_vault(root: &PrivateRootManager) -> Result<CredentialFile, ContractError> {
    let Some(bytes) = raw_vault(root)? else {
        return Ok(CredentialFile::default());
    };
    #[cfg(windows)]
    let bytes = dpapi(root, &bytes, false)?;
    #[cfg(not(windows))]
    let bytes = if bytes.starts_with(SEALED_MAGIC) {
        let key = root.vault_key.get().ok_or_else(locked)?;
        key.unseal(root.root_uuid(), &bytes)?
    } else {
        bytes
    };
    parse(&bytes, false)
}

pub fn load_credentials(
    root: &PrivateRootManager,
    extra_secret_file: Option<&Path>,
) -> Result<LoadedCredentials, ContractError> {
    let _guard = root.credentials.lock().map_err(|_| locked())?;
    let Ok(vault) = read_vault(root) else {
        // A locked override may shadow any external entry.
        return Ok(LoadedCredentials {
            credentials_locked: true,
            ..Default::default()
        });
    };
    let external = extra_secret_file.map_or_else(
        || Ok(CredentialFile::default()),
        |path| {
            let bytes = Zeroizing::new(std::fs::read(path).map_err(persist)?);
            parse(&bytes, true)
        },
    );
    let credentials_locked = external.is_err();
    let mut merged = external.unwrap_or_default();
    merged.entries.extend(vault.entries);
    Ok(LoadedCredentials {
        entries: merged.entries,
        name_entries: merged.name_entries,
        credentials_locked,
    })
}

fn update(
    root: &PrivateRootManager,
    id: ProviderEndpointId,
    credentials: Option<ProviderCredentials>,
) -> Result<(), ContractError> {
    if id.get() <= 0 {
        return Err(ContractError::InvalidQuery(
            "invalid provider endpoint ID".into(),
        ));
    }
    let _guard = root.credentials.lock().map_err(|_| locked())?;
    let mut vault = read_vault(root)?;
    if let Some(value) = credentials {
        vault.entries.insert(id, value);
    } else if vault.entries.remove(&id).is_none() {
        return Ok(());
    }
    write_vault(root, &vault)
}

/// Replaces the vault atomically. The caller holds the credentials lock.
fn write_vault(root: &PrivateRootManager, vault: &CredentialFile) -> Result<(), ContractError> {
    let bytes = Zeroizing::new(serde_json::to_vec(vault).map_err(|_| locked())?);
    #[cfg(windows)]
    let bytes = dpapi(root, &bytes, true)?;
    #[cfg(not(windows))]
    let bytes = match root.vault_key.get() {
        Some(key) => key.seal(root.root_uuid(), &bytes)?,
        None => {
            tracing::warn!(
                "provider credentials are stored unencrypted; set BINDIGGITY_VAULT_KEY_FILE to encrypt them"
            );
            bytes
        }
    };
    let temp = format!(".providers-{}.tmp", random_uuid()?);
    let mut file = root
        .runtime
        .leaf(&temp, OpenMode::New)?
        .ok_or_else(locked)?;
    let result = (|| {
        verify_private_file(&root.runtime, &file)?;
        file.write_all(&bytes).map_err(persist)?;
        file.sync_all().map_err(persist)?;
        drop(file);
        root.runtime.replace(&temp, VAULT)
    })();
    if result.is_err() {
        let _ = root.runtime.remove(&temp);
    }
    result
}

pub fn set_endpoint_credentials(
    root: &PrivateRootManager,
    endpoint_id: ProviderEndpointId,
    host: &str,
    port: u16,
    tls_mode: &str,
    username: &str,
    password: &str,
) -> Result<(), ContractError> {
    let credentials = ProviderCredentials {
        host: host.trim().to_ascii_lowercase(),
        port,
        tls_mode: tls_mode.to_owned(),
        username: username.into(),
        password: password.into(),
    };
    if !credentials.valid() {
        return Err(ContractError::InvalidQuery(
            "invalid provider credentials".into(),
        ));
    }
    update(root, endpoint_id, Some(credentials))
}

pub fn remove_endpoint_credentials(
    root: &PrivateRootManager,
    endpoint_id: ProviderEndpointId,
) -> Result<(), ContractError> {
    update(root, endpoint_id, None)
}

/// Connection settings that a person wants to try before saving them.
pub struct DraftEndpoint<'a> {
    /// The saved provider being edited, when there is one.
    pub saved: Option<&'a ProviderEndpointRow>,
    pub host: &'a str,
    pub port: u16,
    pub tls_mode: &'a str,
    /// A user name and password that were typed in and are not stored.
    pub entered: Option<(&'a str, &'a str)>,
    /// Whether the saved provider's stored credentials may be used when none were typed in.
    pub use_stored: bool,
}

/// Which credentials a draft test signs in with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DraftCredentials {
    Entered,
    Stored,
    None,
}

/// Builds a single-connection pool for unsaved settings. Nothing is written, and the pool is never
/// given to other work.
///
/// Stored credentials are pinned to the host, port and TLS mode they were saved for, so changing any
/// of those in the draft withholds them instead of sending them to another server.
pub fn build_draft_pool(
    root: &PrivateRootManager,
    extra_ca_pem: Option<&Path>,
    extra_secret_file: Option<&Path>,
    draft: &DraftEndpoint<'_>,
) -> Result<(Pool, DraftCredentials), ContractError> {
    let invalid = |why: &str| ContractError::InvalidQuery(why.into());
    let host = draft.host.trim();
    if draft.port == 0 || !matches!(draft.tls_mode, "implicit_tls" | "starttls") {
        return Err(invalid("invalid provider port or TLS mode"));
    }
    let (credentials, source) = match (draft.entered, draft.saved) {
        (Some((user, pass)), _) => {
            let entered = ProviderCredentials {
                host: host.to_owned(),
                port: draft.port,
                tls_mode: draft.tls_mode.to_owned(),
                username: user.into(),
                password: pass.into(),
            };
            if !entered.valid() {
                return Err(invalid("invalid provider credentials"));
            }
            (
                Some((entered.username, entered.password)),
                DraftCredentials::Entered,
            )
        }
        (None, Some(saved)) if draft.use_stored => {
            let loaded = load_credentials(root, extra_secret_file)?;
            if loaded.credentials_locked {
                return Err(invalid(
                    "stored credentials are locked. Enter the user name and password to test them",
                ));
            }
            let target = ProviderEndpointRow {
                host: host.to_owned(),
                port: draft.port,
                tls_mode: draft.tls_mode.to_owned(),
                ..saved.clone()
            };
            loaded
                .entries
                .get(&saved.endpoint_id)
                .or_else(|| loaded.name_entries.get(&saved.name))
                .filter(|cred| cred.matches_endpoint(&target))
                .map_or((None, DraftCredentials::None), |cred| {
                    (
                        Some((cred.username.clone(), cred.password.clone())),
                        DraftCredentials::Stored,
                    )
                })
        }
        _ => (None, DraftCredentials::None),
    };
    let endpoint = Endpoint {
        // A new provider has no ID yet. This one only names the draft's private usage meter.
        id: draft
            .saved
            .map_or(ProviderEndpointId(i64::MAX), |row| row.endpoint_id),
        server_name: host.to_owned(),
        host: host.to_owned(),
        port: draft.port,
        credentials,
        roots: default_root_cert_store(extra_ca_pem)
            .map_err(|e| ContractError::InvalidQuery(e.to_string()))?,
        compress: true,
    };
    let pool = Pool::new_with_tls_mode(endpoint, NonZeroUsize::MIN, draft.tls_mode == "starttls")
        .map_err(|_| invalid("invalid TLS server name"))?;
    Ok((pool, source))
}

pub struct ProviderPoolBuildResult {
    pub pools: Vec<Arc<Pool>>,
    pub credentials_locked: bool,
    pub endpoints_with_credentials: HashSet<ProviderEndpointId>,
}

pub fn build_provider_pools(
    catalog: &SqliteCatalog,
    root: &PrivateRootManager,
    extra_ca_pem: Option<&Path>,
    extra_secret_file: Option<&Path>,
) -> Result<ProviderPoolBuildResult, ContractError> {
    let mut endpoints = catalog.list_provider_endpoints()?;
    endpoints.sort_by_key(|e| e.role != "primary");
    let loaded = load_credentials(root, extra_secret_file)?;
    let roots = default_root_cert_store(extra_ca_pem)
        .map_err(|e| ContractError::InvalidQuery(e.to_string()))?;
    let (_, limits) = crate::jobs::coordinator::Coordinator(catalog).get_profile()?;
    let mut pools = Vec::new();
    let mut endpoints_with_credentials = HashSet::new();
    for row in endpoints {
        let credentials = loaded
            .entries
            .get(&row.endpoint_id)
            .or_else(|| loaded.name_entries.get(&row.name))
            .filter(|cred| cred.matches_endpoint(&row));
        if credentials.is_some() {
            endpoints_with_credentials.insert(row.endpoint_id);
        }
        let Some(limit) = NonZeroUsize::new(row.max_connections as usize) else {
            continue;
        };
        if row.role == "disabled" {
            continue;
        }
        let endpoint = Endpoint {
            id: row.endpoint_id,
            server_name: row.host.clone(),
            host: row.host,
            port: row.port,
            credentials: credentials.map(|c| (c.username.clone(), c.password.clone())),
            roots: roots.clone(),
            compress: true,
        };
        let pool = Pool::with_role(
            endpoint,
            limit,
            row.tls_mode == "starttls",
            row.role != "primary",
        )
        .map_err(|e| ContractError::InvalidQuery(e.to_string()))?;
        pool.set_connection_limit(limits.max_connections_per_provider as usize);
        pools.push(Arc::new(pool));
    }
    Ok(ProviderPoolBuildResult {
        pools,
        credentials_locked: loaded.credentials_locked,
        endpoints_with_credentials,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{ProviderEndpointInput, test_support::unique_temp_dir};
    use serde_json::json;
    use std::{fs, path::PathBuf};

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            Self(unique_temp_dir("vault"))
        }
        fn root(&self, name: &str) -> PrivateRootManager {
            PrivateRootManager::open(&self.0.join(name)).unwrap()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn round_trip_validation_and_redaction() {
        let fixture = Fixture::new();
        let root = fixture.root("private");
        let id = ProviderEndpointId::new(1).unwrap();
        for (user, pass) in [
            ("", ""),
            ("user", ""),
            ("", "pass"),
            ("bad\ruser", "x"),
            ("x", "bad\npass"),
            ("\0", "x"),
        ] {
            assert!(matches!(
                set_endpoint_credentials(&root, id, "localhost", 563, "implicit_tls", user, pass),
                Err(ContractError::InvalidQuery(_))
            ));
        }
        set_endpoint_credentials(
            &root,
            id,
            " PRIVATE-host ",
            563,
            "implicit_tls",
            "private-user",
            "private-pass",
        )
        .unwrap();
        let loaded = load_credentials(&root, None).unwrap();
        assert!(!loaded.credentials_locked);
        let entry = &loaded.entries[&id];
        assert_eq!(
            (&*entry.host, entry.port, &*entry.tls_mode),
            ("private-host", 563, "implicit_tls")
        );
        assert_eq!(format!("{entry:?}"), "ProviderCredentials([REDACTED])");
        assert_eq!(
            (entry.username.as_str(), entry.password.as_str()),
            ("private-user", "private-pass")
        );
        let debug = format!("{loaded:?}");
        assert!(debug.contains("REDACTED") && !debug.contains("private-"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(root.path().join("runtime").join(VAULT))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
        #[cfg(windows)]
        assert!(
            !fs::read(root.path().join("runtime").join(VAULT))
                .unwrap()
                .windows(8)
                .any(|s| s == b"private-")
        );
        remove_endpoint_credentials(&root, id).unwrap();
        assert!(load_credentials(&root, None).unwrap().entries.is_empty());
    }

    #[test]
    fn external_secrets_are_read_only_and_local_overrides_are_independent() {
        let fixture = Fixture::new();
        let root = fixture.root("private");
        let secret = fixture.0.join("external.json");
        let entry = |user| json!({"host":"localhost","port":563,"tls_mode":"implicit_tls","username":user,"password":"secret"});
        let data = json!({"version":1,"entries":{"1":entry("external"),"2":entry("second")},"name_entries":{"news":entry("named")}}).to_string();
        fs::write(&secret, &data).unwrap();
        let id = ProviderEndpointId::new(1).unwrap();
        set_endpoint_credentials(
            &root,
            id,
            "localhost",
            563,
            "implicit_tls",
            "local",
            "override",
        )
        .unwrap();
        let loaded = load_credentials(&root, Some(&secret)).unwrap();
        assert_eq!(loaded.entries.len(), 2);
        assert_eq!(loaded.entries[&id].username, "local");
        assert_eq!(loaded.name_entries["news"].username, "named");
        let local_only = load_credentials(&root, None).unwrap();
        assert_eq!(local_only.entries.len(), 1);
        assert!(local_only.name_entries.is_empty());
        remove_endpoint_credentials(&root, id).unwrap();
        assert_eq!(
            load_credentials(&root, Some(&secret)).unwrap().entries[&id].username,
            "external"
        );
        assert_eq!(fs::read_to_string(&secret).unwrap(), data);
        fs::write(&secret, b"corrupt").unwrap();
        assert!(
            load_credentials(&root, Some(&secret))
                .unwrap()
                .credentials_locked
        );
    }

    #[test]
    fn damaged_vault_locks_and_preserves_original_bytes() {
        let fixture = Fixture::new();
        let root = fixture.root("private");
        let id = ProviderEndpointId::new(1).unwrap();
        set_endpoint_credentials(&root, id, "localhost", 563, "implicit_tls", "u", "p").unwrap();
        let path = root.path().join("runtime").join(VAULT);
        fs::write(&path, b"corrupt").unwrap();
        let loaded = load_credentials(&root, None).unwrap();
        assert!(loaded.credentials_locked && loaded.entries.is_empty());
        assert!(
            set_endpoint_credentials(&root, id, "localhost", 563, "implicit_tls", "new", "p")
                .is_err()
        );
        assert!(remove_endpoint_credentials(&root, id).is_err());
        assert_eq!(fs::read(path).unwrap(), b"corrupt");
    }

    #[cfg(not(windows))]
    #[test]
    fn key_file_encrypts_migrates_and_locks_without_the_right_key() {
        let fixture = Fixture::new();
        let id = ProviderEndpointId::new(1).unwrap();
        let save = |root: &PrivateRootManager, user: &str| {
            set_endpoint_credentials(
                root,
                id,
                "localhost",
                563,
                "implicit_tls",
                user,
                "s3cret-pw",
            )
        };
        let contains = |hay: &[u8], needle: &[u8]| hay.windows(needle.len()).any(|w| w == needle);
        let key = fixture.0.join("vault.key");
        let vault = fixture.0.join("private/runtime").join(VAULT);

        // An existing plaintext vault is encrypted as soon as a key is supplied.
        let root = fixture.root("private");
        save(&root, "vault-user").unwrap();
        assert!(contains(&fs::read(&vault).unwrap(), b"s3cret-pw"));
        fs::write(&key, "k".repeat(40) + "\n").unwrap();
        use_vault_key_file(&root, &key).unwrap();
        let sealed = fs::read(&vault).unwrap();
        assert!(sealed.starts_with(SEALED_MAGIC));
        assert!(!contains(&sealed, b"s3cret-pw") && !contains(&sealed, b"vault-user"));
        assert_eq!(
            load_credentials(&root, None).unwrap().entries[&id].password,
            "s3cret-pw"
        );
        // A fresh nonce is used for every write.
        save(&root, "vault-user").unwrap();
        assert_ne!(fs::read(&vault).unwrap(), sealed);
        drop(root);

        // No key: locked, and a save must not overwrite the encrypted vault.
        let root = fixture.root("private");
        assert!(load_credentials(&root, None).unwrap().credentials_locked);
        assert!(save(&root, "other").is_err());
        drop(root);

        // Wrong key: locked. Right key without the trailing newline: opens.
        let root = fixture.root("private");
        fs::write(&key, "x".repeat(40)).unwrap();
        use_vault_key_file(&root, &key).unwrap();
        assert!(load_credentials(&root, None).unwrap().credentials_locked);
        drop(root);
        let root = fixture.root("private");
        fs::write(&key, "k".repeat(40)).unwrap();
        use_vault_key_file(&root, &key).unwrap();
        assert_eq!(
            load_credentials(&root, None).unwrap().entries[&id].username,
            "vault-user"
        );

        // The ciphertext is bound to its root, and any change is detected.
        let other = fixture.root("other");
        fs::copy(&vault, other.path().join("runtime").join(VAULT)).unwrap();
        use_vault_key_file(&other, &key).unwrap();
        assert!(load_credentials(&other, None).unwrap().credentials_locked);
        let mut bytes = fs::read(&vault).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        fs::write(&vault, bytes).unwrap();
        assert!(load_credentials(&root, None).unwrap().credentials_locked);
    }

    #[cfg(not(windows))]
    #[test]
    fn unsafe_key_files_are_refused() {
        let fixture = Fixture::new();
        let root = fixture.root("private");
        let short = fixture.0.join("short.key");
        fs::write(&short, "k".repeat(31) + "\r\n").unwrap();
        assert!(use_vault_key_file(&root, &short).is_err());
        assert!(use_vault_key_file(&root, &fixture.0.join("missing")).is_err());
        let inside = root.path().join("config/vault.key");
        fs::write(&inside, "k".repeat(40)).unwrap();
        let err = use_vault_key_file(&root, &inside).unwrap_err().to_string();
        assert!(err.contains("outside the data root"), "{err}");
    }

    #[cfg(windows)]
    #[test]
    fn dpapi_ciphertext_is_bound_to_root_uuid() {
        let fixture = Fixture::new();
        let first = fixture.root("one");
        let second = fixture.root("two");
        let id = ProviderEndpointId::new(1).unwrap();
        set_endpoint_credentials(&first, id, "localhost", 563, "implicit_tls", "u", "p").unwrap();
        fs::copy(
            first.path().join("runtime").join(VAULT),
            second.path().join("runtime").join(VAULT),
        )
        .unwrap();
        assert!(load_credentials(&second, None).unwrap().credentials_locked);
    }

    #[test]
    fn incomplete_external_pins_lock_the_entire_file() {
        let fixture = Fixture::new();
        let root = fixture.root("private");
        let secret = fixture.0.join("external.json");
        let valid = json!({"host":"localhost","port":563,"tls_mode":"implicit_tls","username":"u","password":"p"});
        for field in ["host", "port", "tls_mode"] {
            let mut partial = valid.clone();
            partial.as_object_mut().unwrap().remove(field);
            for file in [
                json!({"version":1,"entries":{"1":partial},"name_entries":{"news":valid}}),
                json!({"version":1,"entries":{"1":valid},"name_entries":{"news":partial}}),
            ] {
                fs::write(&secret, file.to_string()).unwrap();
                let loaded = load_credentials(&root, Some(&secret)).unwrap();
                assert!(loaded.credentials_locked);
                assert!(loaded.entries.is_empty() && loaded.name_entries.is_empty());
            }
        }
    }

    #[derive(Debug, Clone, Copy)]
    enum Source {
        Vault,
        MountedId,
        MountedName,
    }

    fn check_endpoint_pins(source: Source) {
        let fixture = Fixture::new();
        let root = fixture.root("private");
        let catalog = SqliteCatalog::open(&root.path().join("catalog")).unwrap();
        let mut input = ProviderEndpointInput {
            name: "news".into(),
            role: "primary".into(),
            max_connections: 1,
            host: "localhost".into(),
            port: 563,
            tls_mode: "implicit_tls".into(),
        };
        let id = catalog
            .upsert_provider_endpoint(None, &input)
            .unwrap()
            .endpoint_id;
        let secret = fixture.0.join("external.json");
        let pin = json!({"host":" LOCALHOST ","port":563,"tls_mode":"implicit_tls","username":"u","password":"p"});
        if let Source::Vault = source {
            set_endpoint_credentials(&root, id, "localhost", 563, "implicit_tls", "local", "pass")
                .unwrap();
        }
        for (host, port, mode, matches) in [
            ("localhost", 563, "implicit_tls", true),
            ("other.test", 563, "implicit_tls", false),
            ("localhost", 564, "implicit_tls", false),
            ("localhost", 563, "starttls", false),
        ] {
            input.host = host.into();
            input.port = port;
            input.tls_mode = mode.into();
            catalog.upsert_provider_endpoint(Some(id), &input).unwrap();
            // A lower-priority entry that matches the new target must stay shadowed.
            let fallback =
                json!({"host":host,"port":port,"tls_mode":mode,"username":"other","password":"p"});
            let file = match source {
                Source::Vault => {
                    json!({"version":1,"entries":{(id.to_string()):fallback},"name_entries":{"news":fallback}})
                }
                Source::MountedId => {
                    json!({"version":1,"entries":{(id.to_string()):pin},"name_entries":{"news":fallback}})
                }
                Source::MountedName => {
                    json!({"version":1,"entries":{},"name_entries":{"news":pin}})
                }
            };
            fs::write(&secret, file.to_string()).unwrap();
            let built = build_provider_pools(&catalog, &root, None, Some(&secret)).unwrap();
            assert!(!built.credentials_locked);
            assert_eq!(built.pools.len(), 1);
            assert_eq!(
                built.endpoints_with_credentials.contains(&id),
                matches,
                "{source:?} {host} {port} {mode}"
            );
        }
    }

    #[test]
    fn vault_entries_require_matching_endpoint() {
        check_endpoint_pins(Source::Vault);
    }

    #[test]
    fn mounted_entries_require_matching_endpoint() {
        check_endpoint_pins(Source::MountedId);
        check_endpoint_pins(Source::MountedName);
    }

    #[test]
    fn builds_only_enabled_pools_and_matches_secret_by_name() {
        let fixture = Fixture::new();
        let root = fixture.root("private");
        let catalog = SqliteCatalog::open(&root.path().join("catalog")).unwrap();
        let mut ids = vec![];
        for (name, role, count, mode) in [
            ("one", "primary", 2, "implicit_tls"),
            ("two", "fill", 1, "starttls"),
            ("three", "fill", 0, "starttls"),
            ("four", "disabled", 1, "implicit_tls"),
        ] {
            ids.push(
                catalog
                    .upsert_provider_endpoint(
                        None,
                        &ProviderEndpointInput {
                            name: name.into(),
                            role: role.into(),
                            max_connections: count,
                            tls_mode: mode.into(),
                            host: "localhost".into(),
                            port: 563,
                        },
                    )
                    .unwrap()
                    .endpoint_id,
            );
        }
        let secret = fixture.0.join("external.json");
        fs::write(
            &secret,
            br#"{"version":1,"entries":{},"name_entries":{"two":{"host":"localhost","port":563,"tls_mode":"starttls","username":"u","password":"p"}}}"#,
        )
        .unwrap();
        let built = build_provider_pools(&catalog, &root, None, Some(&secret)).unwrap();
        assert_eq!(built.pools.len(), 2);
        assert_eq!(built.endpoints_with_credentials, HashSet::from([ids[1]]));
        assert!(!built.credentials_locked);
        // Startup must still construct active pools if a previous vault cannot be read.
        root.runtime
            .leaf(VAULT, OpenMode::New)
            .unwrap()
            .unwrap()
            .write_all(b"damaged")
            .unwrap();
        let locked = build_provider_pools(&catalog, &root, None, Some(&secret)).unwrap();
        assert!(locked.credentials_locked);
        assert_eq!(locked.pools.len(), 2);
        assert!(locked.endpoints_with_credentials.is_empty());
        let media = crate::media::MediaCoordinator::new(Arc::new(catalog), 1, 1);
        media.attach_storage_and_pools(Arc::new(root), vec![]);
        media.replace_pools(built.pools);
        assert!(media.has_storage_and_pools());
        media.replace_pools(vec![]);
        assert!(!media.has_pools() && media.storage_root().is_some());
    }
}
