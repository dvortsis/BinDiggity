use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Unified failure classification (`EFM-019..023`, §10.4).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureClass {
    TransientRemote,
    SourceAbsent,
    UserOrConfigAction,
    ResourcePressure,
    UnsupportedOrAmbiguous,
    IntegrityOrSecurity,
    InternalPersistence,
    UserCancelled,
}

#[derive(Error, Debug)]
pub enum ContractError {
    #[error("authentication or authorization denied: {0}")]
    Unauthorized(String),
    #[error("mandatory sandbox unavailable: {0}")]
    MandatorySandboxUnavailable(String),
    #[error("private storage root validation failed: {0}")]
    PrivateRootInvalid(String),
    #[error("unsafe filesystem path or redirection detected: {0}")]
    UnsafePathRedirection(String),
    #[error("external file conflict at destination (unowned): {0}")]
    ExternalFileConflict(String),
    #[error("stale selection or policy generation mismatch")]
    StaleRevision,
    #[error("invalid query AST: {0}")]
    InvalidQuery(String),
    #[error("internal persistence error: {0}")]
    Persistence(String),
}
